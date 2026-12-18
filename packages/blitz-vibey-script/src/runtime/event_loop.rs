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

use boa_engine::object::JsObject;
use boa_engine::{Context, JsValue};

use super::events::report_js_error;
use crate::state::DomCtx;

/// The most rounds of "promise jobs, then mutation observers" in one
/// checkpoint: observers which keep mutating what they observe would
/// otherwise never let the checkpoint end.
const MAX_CHECKPOINT_ROUNDS: usize = 64;

/// Whether JavaScript is running right now, i.e. whether the JavaScript
/// execution context stack is not empty. Native functions do not push frames,
/// so inside one called by script the script's frame is still there.
pub(crate) fn javascript_is_running(context: &Context) -> bool {
    context.stack_trace().next().is_some()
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
    let result = match callback.call(this, args, context) {
        Ok(value) => Some(value),
        Err(error) => {
            report_js_error(ctx, context, description, &error);
            None
        }
    };
    if !javascript_is_running(context) {
        perform_microtask_checkpoint(ctx, context, description);
    }
    result
}

/// The HTML standard's microtask checkpoint: run promise jobs (and
/// `queueMicrotask` callbacks) until the queue is empty, deliver the DOM
/// mutations they made to `MutationObserver`s, and repeat while observers
/// queue more. Then let go of the objects `WeakRef.prototype.deref()` kept
/// alive. A checkpoint never starts inside another one.
pub(crate) fn perform_microtask_checkpoint(ctx: &DomCtx, context: &mut Context, description: &str) {
    if std::mem::replace(&mut ctx.state.borrow_mut().performing_microtask_checkpoint, true) {
        return;
    }
    for _ in 0..MAX_CHECKPOINT_ROUNDS {
        if let Err(error) = context.run_jobs() {
            report_js_error(ctx, context, description, &error);
        }
        report_cut_job_chain(ctx, context, description);
        if !super::mutations::process_mutations(ctx, context) {
            break;
        }
    }
    context.clear_kept_objects();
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
