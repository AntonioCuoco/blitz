//! Timer bindings and delivery of due callbacks.

use blitz_traits::time::Timestamp;
use boa_engine::object::JsObject;
use boa_engine::{Context, JsResult, JsValue};
use web_time::Duration;

use super::ScriptRuntime;
use super::event_loop::call_from_engine;
use crate::dom::dom_ctx;

impl ScriptRuntime {
    /// The deadline of the soonest pending timer (if any)
    /// (or now, if `<link>` `load` events, a rendering update or network
    /// responses are due)
    pub fn next_timer_deadline(&self) -> Option<Timestamp> {
        let state = self.ctx.state.borrow();
        if !state.pending_link_loads.is_empty()
            || state.rendering.update_due()
            || !state.net_inbox.lock().unwrap().is_empty()
        {
            return Some(state.clock.now());
        }
        state.timers.next_deadline()
    }

    /// Run all timers that are currently due. Returns `true` if any JavaScript was run.
    pub fn run_due_timers(&mut self) -> bool {
        let due = {
            let mut state = self.ctx.state.borrow_mut();
            let now = state.clock.now();
            state.timers.take_due(now)
        };
        if due.is_empty() {
            return false;
        }
        // Each timer is a task of its own: its microtasks run before the
        // next timer (the checkpoint inside `call_from_engine`)
        for timer in due {
            call_from_engine(
                &self.ctx,
                &mut self.context,
                &timer.callback,
                &JsValue::undefined(),
                &timer.args,
                "timer callback",
            );
        }
        // The `<script>`s the timers inserted (see `runtime/scripts.rs`)
        self.perform_microtask_checkpoint("timer microtasks");
        true
    }
}

fn timer_args(
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<Option<(JsObject, Duration, Vec<JsValue>)>> {
    let Some(callback) = args
        .first()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(None);
    };
    let delay_ms = match args.get(1) {
        Some(value) => value.to_number(context)?,
        None => 0.0,
    };
    let delay_ms = if delay_ms.is_finite() && delay_ms > 0.0 {
        delay_ms
    } else {
        0.0
    };
    let rest: Vec<JsValue> = args.iter().skip(2).cloned().collect();
    Ok(Some((
        callback,
        Duration::from_secs_f64(delay_ms / 1000.0),
        rest,
    )))
}

pub(super) fn set_timeout(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some((callback, delay, rest)) = timer_args(args, context)? else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, delay, None, callback, rest);
    Ok(JsValue::from(id as f64))
}

pub(super) fn set_interval(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some((callback, delay, rest)) = timer_args(args, context)? else {
        return Ok(JsValue::from(0));
    };
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(now, delay, Some(delay), callback, rest);
    Ok(JsValue::from(id as f64))
}

pub(super) fn request_animation_frame(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(callback) = args
        .first()
        .and_then(|value| value.as_object())
        .filter(|obj| obj.is_callable())
    else {
        return Ok(JsValue::from(0));
    };
    // Approximate the next frame as ~16ms away
    let timestamp = JsValue::from(16.0);
    let mut state = ctx.state.borrow_mut();
    let now = state.clock.now();
    let id = state.timers.add(
        now,
        Duration::from_millis(16),
        None,
        callback,
        vec![timestamp],
    );
    Ok(JsValue::from(id as f64))
}

pub(super) fn clear_timer(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = match args.first() {
        Some(value) => value.to_number(context)?,
        None => return Ok(JsValue::undefined()),
    };
    if id.is_finite() && id >= 0.0 {
        ctx.state.borrow_mut().timers.remove(id as u64);
    }
    Ok(JsValue::undefined())
}
