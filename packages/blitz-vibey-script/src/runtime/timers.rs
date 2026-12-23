//! Timer bindings and delivery of due callbacks (Iris B4, step 3; the list
//! itself is in `crate::timers`).

use blitz_traits::time::Timestamp;
use boa_engine::{Context, JsNativeError, JsResult, JsString, JsValue, Source};
use web_time::Duration;

use super::ScriptRuntime;
use super::event_loop::{call_reporting_errors, clean_up_after_running_script, run_script};
use super::events::report_js_error;
use crate::dom::dom_ctx;
use crate::state::DomCtx;
use crate::timers::{
    DueTimer, TimerHandler, TimerKind, positive_id_from_webidl_long, timeout_from_webidl_long,
};

/// The most timers run in one round: a page which sets thousands of timers
/// at once gets them over several rounds, with the rest of the event loop
/// (network responses, events, frames) in between.
const MAX_TIMERS_PER_ROUND: usize = 256;

/// The name errors of `setTimeout("code")` give as their source.
const TIMER_CODE_DESCRIPTION: &str = "<timer code>";

impl ScriptRuntime {
    /// When the event loop next has something to do: the soonest timer
    /// round or rendering update (or now, if `<link>` `load` events, network
    /// responses or inserted scripts are due)
    pub fn next_timer_deadline(&self) -> Option<Timestamp> {
        let timers = {
            let state = self.ctx.state.borrow();
            if !state.pending_link_loads.is_empty()
                || !state.net_inbox.lock().unwrap().is_empty()
                || state.inserted_scripts.has_work_now()
                || state.promise_rejections.borrow().waiting_tasks() > 0
            {
                return Some(state.clock.now());
            }
            state.timers.next_round(state.rendering.page_hidden)
        };
        match (timers, self.next_rendering_update()) {
            (Some(timers), Some(rendering)) => Some(timers.min(rendering)),
            (timers, rendering) => timers.or(rendering),
        }
    }

    /// Run the timers that are due now, in order of deadline and then of
    /// creation, each as a task of its own. Timers set meanwhile wait for the
    /// next round, and so do those past [`MAX_TIMERS_PER_ROUND`]. Returns
    /// `true` if any JavaScript was run.
    pub fn run_due_timers(&mut self) -> bool {
        let (now, sequence_mark, page_hidden) = {
            let state = self.ctx.state.borrow();
            let now = state.clock.now();
            let page_hidden = state.rendering.page_hidden;
            if state.timers.next_round(page_hidden).is_none_or(|round| round > now) {
                return false;
            }
            (now, state.timers.sequence_mark(), page_hidden)
        };
        self.ctx.state.borrow_mut().timers.note_round(now, page_hidden);
        let mut ran = false;
        for _ in 0..MAX_TIMERS_PER_ROUND {
            let Some(timer) = self.ctx.state.borrow_mut().timers.take_next_due(now, sequence_mark) else {
                break;
            };
            run_timer_task(&self.ctx, &mut self.context, &timer);
            ran = true;
        }
        ran
    }
}

/// One timer task: run the handler with the timer's nesting level in force,
/// report what it throws, perform the microtask checkpoint (whose microtasks
/// are tasks of their own, at nesting level 0), then set an interval again.
fn run_timer_task(ctx: &DomCtx, context: &mut Context, timer: &DueTimer) {
    let description = "timer callback";
    ctx.state.borrow_mut().timers.set_running_task(Some(timer));
    match &timer.handler {
        TimerHandler::Function(callback) => {
            call_reporting_errors(ctx, context, callback, &JsValue::undefined(), &timer.args, description);
        }
        TimerHandler::Code(code) => run_timer_code(ctx, context, code),
    }
    ctx.state.borrow_mut().timers.set_running_task(None);
    clean_up_after_running_script(ctx, context, description);
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    state.timers.finish(timer, now);
}

/// Run the code of `setTimeout("code")` as a classic script, reporting its
/// errors (syntax errors too, as the standard does).
fn run_timer_code(ctx: &DomCtx, context: &mut Context, code: &JsString) {
    let text = code.to_std_string_escaped();
    let source = Source::from_reader(text.as_bytes(), Some(std::path::Path::new(TIMER_CODE_DESCRIPTION)));
    let result = crate::limits::check_source(&text)
        .and_then(|()| run_script(ctx, context, |context| context.eval(source)));
    if let Err(error) = result {
        report_js_error(ctx, context, TIMER_CODE_DESCRIPTION, &error);
    }
}

/// The handler argument of `setTimeout` and `setInterval` (the WebIDL
/// `TimerHandler` union): a function, or anything else turned into code.
/// The handler is required.
fn timer_handler(args: &[JsValue], method: &str, context: &mut Context) -> JsResult<TimerHandler> {
    let Some(value) = args.first() else {
        return Err(JsNativeError::typ()
            .with_message(format!("{method}: 1 argument required, but only 0 present"))
            .into());
    };
    if let Some(callback) = value.as_object().filter(|object| object.is_callable()) {
        return Ok(TimerHandler::Function(callback));
    }
    Ok(TimerHandler::Code(value.to_string(context)?))
}

/// The arguments of `setTimeout` and `setInterval`, converted in the order
/// WebIDL converts them: the handler, the timeout (a `long`, so wrapping
/// modulo 2^32, then negative means zero), and the arguments for the handler.
fn timer_args(
    args: &[JsValue],
    method: &str,
    context: &mut Context,
) -> JsResult<(TimerHandler, Duration, Vec<JsValue>)> {
    let handler = timer_handler(args, method, context)?;
    let timeout_ms = match args.get(1) {
        Some(value) => value.to_i32(context)?,
        None => 0,
    };
    let rest: Vec<JsValue> = args.iter().skip(2).cloned().collect();
    Ok((handler, timeout_from_webidl_long(timeout_ms), rest))
}

/// Add a timer of `kind` for the arguments of `setTimeout` or `setInterval`.
fn add_timer(args: &[JsValue], kind: TimerKind, method: &str, context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let (handler, timeout, rest) = timer_args(args, method, context)?;
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, timeout, kind, handler, rest);
    Ok(JsValue::from(id))
}

pub(super) fn set_timeout(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    add_timer(args, TimerKind::Timeout, "setTimeout", context)
}

pub(super) fn set_interval(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    add_timer(args, TimerKind::Interval, "setInterval", context)
}

pub(super) fn clear_timer(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = match args.first() {
        Some(value) => value.to_i32(context)?,
        None => return Ok(JsValue::undefined()),
    };
    if let Some(id) = positive_id_from_webidl_long(id) {
        ctx.state.borrow_mut().timers.remove(id);
    }
    Ok(JsValue::undefined())
}
