//! The parts of the HTML event loop processing model that script can observe
//! between two callbacks: the microtask checkpoint, and the "clean up after
//! running script" step that performs one after each callback the engine
//! invokes (Iris B4, step 1; see `Event loop.md` in Iris).
//!
//! Every callback the engine calls on its own (timers, listeners of events the
//! engine dispatches, network responses) goes through [`call_from_engine`].
//! When the callback returns and no other JavaScript is running below it, the
//! microtask queue is drained right away, before the next callback: a promise
//! settled by the first of two `setTimeout(0)`s runs before the second, and a
//! user click runs the microtasks of the first listener before the second
//! listener. Events dispatched by script (`el.click()`, `dispatchEvent`) still
//! run all their listeners first, because the script is below them.
//!
//! `MutationObserver`s are told in a microtask of their own, queued with the
//! promise jobs (Iris B4, step 2): the first mutation that an observer is
//! interested in queues it, so it runs after the jobs queued before that
//! mutation and before those queued after it. The mutation itself only
//! writes to the [`MutationLog`] (the DOM reports it with no context at
//! hand); the job executor reads the log before queueing each job (see
//! [`mutation_observer_microtask_source`]), and the checkpoint once more
//! before draining, for the mutations made after the last job.

use boa_engine::job::{Job, PromiseJob};
use boa_engine::object::JsObject;
use boa_engine::{Context, JsResult, JsValue};

use super::events::report_js_error;
use super::mutations::{MutationLog, flush_mutation_records};
use crate::dom::dom_ctx;
use crate::jobs::HostJobSource;
use crate::state::DomCtx;

/// The most drains in one checkpoint. Another drain is needed only when the
/// last job of a drain made mutations: observers which keep mutating what
/// they observe, without queueing promise jobs, would otherwise never let
/// the checkpoint end.
const MAX_CHECKPOINT_ROUNDS: usize = 64;

/// Whether JavaScript is running right now, i.e. whether the JavaScript
/// execution context stack is not empty. Native functions do not push frames,
/// so inside one called by script the script's frame is still there.
pub(crate) fn javascript_is_running(context: &Context) -> bool {
    context.stack_trace().next().is_some()
}

/// Run JavaScript for the engine (`run`): everything the engine runs goes
/// through here, so that another thread can interrupt it (see
/// [`crate::interruption`]). If it was, the run ends with an error JavaScript
/// did not see, the interruption is recorded for the embedder, and the event
/// loop goes on.
pub(crate) fn run_script<T>(
    ctx: &DomCtx,
    context: &mut Context,
    run: impl FnOnce(&mut Context) -> JsResult<T>,
) -> JsResult<T> {
    let runs = ctx.state.borrow().script_runs.clone();
    runs.enter();
    let result = run(context);
    if let Some(interruption) = runs.leave(result.as_ref().err()) {
        ctx.state.borrow_mut().record_interruption(interruption);
        tidy_up_after_interruption(context);
    }
    result
}

/// An interrupted script does not run its `finally` blocks, not even those of
/// the bootstrap below it: put back what they would have.
fn tidy_up_after_interruption(context: &mut Context) {
    if let Err(error) = crate::dom::call_js_helper("__blitz_script_interrupted", &[], context) {
        log::warn!("after an interrupted script: {error}");
    }
}

/// Call `callback` for the engine, as the HTML standard's "call a user
/// object's operation" does: report an exception it throws, then, if no
/// script is running below it, perform a microtask checkpoint. Returns the
/// callback's result, or `None` if it threw.
pub(crate) fn call_from_engine(
    ctx: &DomCtx,
    context: &mut Context,
    callback: &JsObject,
    this: &JsValue,
    args: &[JsValue],
    description: &str,
) -> Option<JsValue> {
    let result = call_reporting_errors(ctx, context, callback, this, args, description);
    clean_up_after_running_script(ctx, context, description);
    result
}

/// Call `callback`, reporting an exception it throws. Returns the callback's
/// result, or `None` if it threw. The first half of [`call_from_engine`], for
/// callers which have something to do between the call and the checkpoint.
pub(crate) fn call_reporting_errors(
    ctx: &DomCtx,
    context: &mut Context,
    callback: &JsObject,
    this: &JsValue,
    args: &[JsValue],
    description: &str,
) -> Option<JsValue> {
    match run_script(ctx, context, |context| callback.call(this, args, context)) {
        Ok(value) => Some(value),
        Err(error) => {
            report_js_error(ctx, context, description, &error);
            None
        }
    }
}

/// The HTML standard's "clean up after running script": once no script is
/// running, perform a microtask checkpoint.
pub(crate) fn clean_up_after_running_script(ctx: &DomCtx, context: &mut Context, description: &str) {
    if !javascript_is_running(context) {
        perform_microtask_checkpoint(ctx, context, description);
    }
}

/// The HTML standard's microtask checkpoint: run the microtasks (promise
/// jobs, `queueMicrotask` callbacks and the mutation observer microtask)
/// until the queue is empty. Then let go of the objects
/// `WeakRef.prototype.deref()` kept alive, and queue the task that tells
/// the page about the promises rejected without a handler. A checkpoint
/// never starts inside another one.
pub(crate) fn perform_microtask_checkpoint(ctx: &DomCtx, context: &mut Context, description: &str) {
    if std::mem::replace(&mut ctx.state.borrow_mut().performing_microtask_checkpoint, true) {
        return;
    }
    let mutation_log = ctx.state.borrow().mutation_log.clone();
    for _ in 0..MAX_CHECKPOINT_ROUNDS {
        // Interrupting a round drops the jobs left, like cutting it short
        let round = run_script(ctx, context, |context| {
            // The mutations made since the last job was queued
            ctx.jobs.queue_host_job(context);
            context.run_jobs()
        });
        if let Err(error) = round {
            report_js_error(ctx, context, description, &error);
        }
        report_cut_job_chain(ctx, context, description);
        // The queue is empty now, also when a drain was cut short or stopped
        // by an error, which drop the jobs left
        mutation_log.forget_observer_microtask();
        if mutation_log.is_empty() {
            break;
        }
    }
    context.clear_kept_objects();
    super::errors::notify_about_rejected_promises(ctx);
    ctx.state.borrow_mut().performing_microtask_checkpoint = false;
}

/// If the job executor cut a chain of promise callbacks that kept queueing
/// more (see [`crate::jobs`]), tell the page why its callbacks stopped.
fn report_cut_job_chain(ctx: &DomCtx, context: &mut Context, description: &str) {
    let Some(tripped) = ctx.jobs.take_tripped() else { return };
    let mut message = format!(
        "promise callbacks kept queueing more promise callbacks for too long: the pending ones were dropped ({} queued)",
        tripped.queued
    );
    if !tripped.queued_from.is_empty() {
        message.push_str("; last queued by ");
        message.push_str(&tripped.queued_from);
    }
    let error = boa_engine::JsError::from_opaque(JsValue::from(boa_engine::JsString::from(message)));
    report_js_error(ctx, context, description, &error);
}

/// What the job executor asks before queueing each job (see
/// [`BudgetJobExecutor::set_host_job_source`](crate::jobs::BudgetJobExecutor::set_host_job_source)):
/// the records of the mutations made since the last job go to the observers
/// interested in them, and if any got one and the mutation observer
/// microtask is not queued yet, that microtask (the HTML standard's "queue a
/// mutation record" and "queue a mutation observer microtask", done late but
/// before anything else is queued, so in the same order).
pub(crate) fn mutation_observer_microtask_source(mutation_log: MutationLog) -> HostJobSource {
    Box::new(move |context| {
        if mutation_log.is_empty() {
            return None;
        }
        let ctx = dom_ctx(context).ok()?;
        let observers_got_records = flush_mutation_records(&ctx, context);
        (observers_got_records && mutation_log.mark_observer_microtask_queued())
            .then(|| Job::PromiseJob(PromiseJob::new(run_mutation_observer_microtask)))
    })
}

/// The mutation observer microtask: the records of the mutations made since
/// it was queued go to their observers too, then every observer with records
/// is called. It never fails, because a failed job makes Boa drop every job
/// queued after it; errors of the observers are reported here.
fn run_mutation_observer_microtask(context: &mut Context) -> JsResult<JsValue> {
    let Ok(ctx) = dom_ctx(context) else {
        return Ok(JsValue::undefined());
    };
    flush_mutation_records(&ctx, context);
    // Records made by the observers' callbacks need a new microtask
    ctx.state.borrow().mutation_log.forget_observer_microtask();
    if let Err(error) = crate::dom::call_js_helper("__blitz_notify_mutation_observers", &[], context) {
        report_js_error(&ctx, context, "MutationObserver", &error);
    }
    Ok(JsValue::undefined())
}
