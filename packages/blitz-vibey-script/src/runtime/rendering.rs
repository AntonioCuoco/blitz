//! The "update the rendering" step of the event loop (Iris B4, step 4; see
//! `Event loop.md` in Iris), as far as script can observe it.
//!
//! A rendering update runs at most once per frame (every 16 ms on the
//! document clock), and only when something wants one: animation frame
//! callbacks, layout observers whose targets may have moved, or a viewport
//! that changed. It runs the standard's steps in the standard's order:
//! `resize` at the window, the events Blitz queued (`scroll`), `matchMedia`
//! changes, the animation frame callbacks (all with the same time, a
//! microtask checkpoint after each), then `ResizeObserver`s (deeper and
//! deeper, as the standard's depth limit asks) and `IntersectionObserver`s,
//! one callback at a time. Style and layout are resolved on demand by the
//! observers' measurements, and by the embedder before it paints.
//!
//! A hidden page (its window minimized) gets no rendering updates, and its
//! timers run at most once a second (see `runtime/timers.rs`).

use blitz_traits::shell::ColorScheme;
use blitz_traits::time::Timestamp;
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsError, JsNativeError, JsResult, JsString, JsValue};
use web_time::Duration;

use super::ScriptRuntime;
use super::event_loop::{call_from_engine, run_script};
use super::events::report_js_error;
use crate::dom::{dom_ctx, js_str, to_rust_string};

/// The time between two rendering updates: a 60 Hz display.
pub(crate) const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);

/// The most `ResizeObserver` rounds in one rendering update. Each round only
/// looks at targets deeper than the shallowest of the round before, so the
/// rounds end by themselves; the cap bounds the work on a very deep tree.
const MAX_RESIZE_OBSERVER_ROUNDS: usize = 256;

/// The error reported when `ResizeObserver`s left notifications for the next
/// rendering update (the message browsers use).
const RESIZE_OBSERVER_LOOP_MESSAGE: &str =
    "ResizeObserver loop completed with undelivered notifications.";

/// Everything about the viewport that media queries or layout observers can
/// observe, compared between rendering updates
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ViewportSignature {
    size: (u32, u32),
    scale: u32,
    zoom: u32,
    dark: bool,
    scroll: (u64, u64),
}

/// How the viewport changed since the last rendering update.
#[derive(Clone, Copy, Default)]
pub(crate) struct ViewportChange {
    /// The size changed: `resize` at the window.
    size: bool,
    /// Anything changed: media queries and layout observers look again.
    any: bool,
}

/// Script-observable rendering state
#[derive(Default)]
pub(crate) struct RenderingState {
    /// The viewport at the previous rendering update
    last_viewport: Option<ViewportSignature>,
    /// Whether script holds `MediaQueryList`s (from `matchMedia`)
    pub media_queries: bool,
    /// Whether script has `IntersectionObserver`s / `ResizeObserver`s
    pub layout_observers: bool,
    /// Whether layout observers need to measure their targets again
    pub layout_dirty: bool,
    /// When the last rendering update ran
    last_update: Option<Timestamp>,
    /// Whether the page is hidden (its window minimized): no rendering
    /// updates, `document.visibilityState` is `"hidden"`
    pub page_hidden: bool,
}

impl RenderingState {
    /// Whether a rendering update has something to do, given the viewport
    /// now and whether animation frame callbacks wait.
    fn wanted(&self, viewport: ViewportSignature, animation_frames_waiting: bool) -> bool {
        !self.page_hidden
            && (animation_frames_waiting
                || (self.layout_observers && self.layout_dirty)
                || self.last_viewport.is_some_and(|last| last != viewport))
    }

    /// The earliest time the next rendering update may run: one frame after
    /// the last one.
    fn next_update_time(&self, now: Timestamp) -> Timestamp {
        self.last_update.map_or(now, |last| last + FRAME_INTERVAL)
    }
}

/// The viewport of `ctx`'s document, as media queries and observers see it.
fn viewport_signature(doc: &blitz_dom::BaseDocument) -> ViewportSignature {
    let viewport = doc.viewport();
    let scroll = doc.viewport_scroll();
    ViewportSignature {
        size: viewport.window_size,
        scale: viewport.hidpi_scale.to_bits(),
        zoom: viewport.zoom.to_bits(),
        dark: matches!(viewport.color_scheme, ColorScheme::Dark),
        scroll: (scroll.x.to_bits(), scroll.y.to_bits()),
    }
}

impl ScriptRuntime {
    /// When the next rendering update should run, if one is wanted (the time
    /// may have passed already: then it is due now).
    pub(crate) fn next_rendering_update(&self) -> Option<Timestamp> {
        let viewport = viewport_signature(&self.ctx.doc.borrow());
        let state = self.ctx.state.borrow();
        state
            .rendering
            .wanted(viewport, !state.animation_frames.is_empty())
            .then(|| state.rendering.next_update_time(state.clock.now()))
    }

    /// Whether a rendering update is due now.
    pub(crate) fn rendering_update_due(&self) -> bool {
        // The time first, then the clock: on a real clock the other order
        // would read a later "now" than the one the time was computed from
        let Some(time) = self.next_rendering_update() else { return false };
        time <= self.ctx.state.borrow().clock.now()
    }

    /// Remember the viewport the first time round, so that the first change
    /// after it is seen even if no rendering update ran in between.
    pub(crate) fn remember_first_viewport(&mut self) {
        if self.ctx.state.borrow().rendering.last_viewport.is_some() {
            return;
        }
        let viewport = viewport_signature(&self.ctx.doc.borrow());
        self.ctx.state.borrow_mut().rendering.last_viewport = Some(viewport);
    }

    /// Start a rendering update at `now`: note its time, and how the viewport
    /// changed since the last one (layout observers look again if it did).
    pub(crate) fn start_rendering_update(&mut self, now: Timestamp) -> ViewportChange {
        let viewport = viewport_signature(&self.ctx.doc.borrow());
        let mut state = self.ctx.state.borrow_mut();
        let rendering = &mut state.rendering;
        rendering.last_update = Some(now);
        let change = match rendering.last_viewport.replace(viewport) {
            Some(last) if last != viewport => ViewportChange { size: last.size != viewport.size, any: true },
            _ => ViewportChange::default(),
        };
        if change.any {
            rendering.layout_dirty = true;
        }
        change
    }

    /// The standard's "run the resize steps": `resize` at the window if the
    /// viewport changed size.
    pub(crate) fn run_resize_steps(&mut self, change: ViewportChange) -> bool {
        change.size && self.dispatch_window_event("resize")
    }

    /// The standard's "evaluate media queries and report changes".
    ///
    /// The `change` events are dispatched by the bootstrap, all in one call:
    /// the microtasks of one listener still run after all of them.
    pub(crate) fn evaluate_media_queries(&mut self, change: ViewportChange) -> bool {
        if !change.any || !self.ctx.state.borrow().rendering.media_queries {
            return false;
        }
        self.call_rendering_helper("__blitz_media_changed");
        true
    }

    /// The standard's "run the animation frame callbacks": the callbacks
    /// registered before now, in order, all given the same time, each with a
    /// microtask checkpoint after it. A callback cancelled by an earlier one
    /// does not run; those registered meanwhile wait for the next update.
    pub(crate) fn run_animation_frame_callbacks(&mut self, now: Timestamp) -> bool {
        let ids = self.ctx.state.borrow().animation_frames.ids();
        if ids.is_empty() {
            return false;
        }
        let time_ms = (now - self.ctx.doc.borrow().time_origin()).as_secs_f64() * 1000.0;
        let time = JsValue::from(time_ms);
        for id in ids {
            let Some(callback) = self.ctx.state.borrow_mut().animation_frames.take(id) else {
                continue;
            };
            call_from_engine(
                &self.ctx,
                &mut self.context,
                &callback,
                &JsValue::undefined(),
                std::slice::from_ref(&time),
                "requestAnimationFrame callback",
            );
        }
        true
    }

    /// The `ResizeObserver` and `IntersectionObserver` steps, if their
    /// targets may have moved since they last looked.
    pub(crate) fn update_layout_observers(&mut self) -> bool {
        let run = {
            let mut state = self.ctx.state.borrow_mut();
            let rendering = &mut state.rendering;
            let run = rendering.layout_observers && rendering.layout_dirty;
            rendering.layout_dirty = false;
            run
        };
        if !run {
            return false;
        }
        self.run_resize_observers();
        let notifications = self.call_rendering_helper("__blitz_gather_intersection_observations");
        self.deliver_notifications(&notifications);
        true
    }

    /// The standard's `ResizeObserver` loop: deliver the size changes of the
    /// targets deeper than the shallowest target of the round before, until
    /// there are none; changes left for the next update are reported as an
    /// error, as browsers do.
    fn run_resize_observers(&mut self) {
        let mut depth = 0.0;
        for _ in 0..MAX_RESIZE_OBSERVER_ROUNDS {
            let gathered = self.call_rendering_helper_with("__blitz_gather_resize_observations", &[JsValue::from(depth)]);
            let notifications = self.array_item(&gathered, 0);
            let shallowest = self.array_item(&gathered, 1).as_number().unwrap_or(f64::INFINITY);
            let skipped = self.array_item(&gathered, 2).to_boolean();
            if !self.deliver_notifications(&notifications) {
                if skipped {
                    let message = JsValue::from(JsString::from(RESIZE_OBSERVER_LOOP_MESSAGE));
                    report_js_error(&self.ctx, &mut self.context, "ResizeObserver", &JsError::from_opaque(message));
                }
                return;
            }
            depth = shallowest;
        }
    }

    /// Call each of `notifications` (an array of functions, one per observer
    /// with something to report) as a callback of its own. Returns whether
    /// there were any.
    fn deliver_notifications(&mut self, notifications: &JsValue) -> bool {
        let Some(list) = notifications.as_object().and_then(|object| JsArray::from_object(object).ok()) else {
            return false;
        };
        let length = list.length(&mut self.context).unwrap_or(0);
        for index in 0..length {
            let Ok(notification) = list.get(index, &mut self.context) else { continue };
            let Some(callback) = notification.as_object().filter(|object| object.is_callable()) else {
                continue;
            };
            call_from_engine(&self.ctx, &mut self.context, &callback, &JsValue::undefined(), &[], "observer callback");
        }
        length > 0
    }

    fn array_item(&mut self, array: &JsValue, index: u32) -> JsValue {
        array
            .as_object()
            .and_then(|object| object.get(index, &mut self.context).ok())
            .unwrap_or_default()
    }

    fn call_rendering_helper(&mut self, helper: &str) -> JsValue {
        self.call_rendering_helper_with(helper, &[])
    }

    /// Call a bootstrap helper of the rendering update, reporting its errors.
    fn call_rendering_helper_with(&mut self, helper: &str, args: &[JsValue]) -> JsValue {
        let called = run_script(&self.ctx, &mut self.context, |context| {
            crate::dom::call_js_helper(helper, args, context)
        });
        match called {
            Ok(value) => value,
            Err(error) => {
                report_js_error(&self.ctx, &mut self.context, helper, &error);
                JsValue::undefined()
            }
        }
    }
}

/// `__blitz_match_media(query)`: evaluate a media query list against the
/// document's device. Returns `[matches, serializedQuery]`.
pub(super) fn match_media(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let query = to_rust_string(args.first().unwrap_or(&JsValue::undefined()), context)?;
    let (matches, serialized) = ctx.doc.borrow_mut().evaluate_media_query(&query);
    ctx.state.borrow_mut().rendering.media_queries = true;
    Ok(JsArray::from_iter([JsValue::from(matches), js_str(&serialized)], context).into())
}

/// `__blitz_observe_layout()`: called when an `IntersectionObserver` or
/// `ResizeObserver` starts observing. Schedules a rendering update.
pub(super) fn observe_layout(
    _: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut state = ctx.state.borrow_mut();
    state.rendering.layout_observers = true;
    state.rendering.layout_dirty = true;
    Ok(JsValue::undefined())
}

/// `__blitz_page_hidden()`: whether the page is hidden, for
/// `document.visibilityState` and `document.hidden`.
pub(super) fn page_hidden(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    Ok(JsValue::from(ctx.state.borrow().rendering.page_hidden))
}

/// `requestAnimationFrame(callback)`: register `callback` for the next
/// rendering update. Returns its id (ids of their own, not timer ids).
pub(super) fn request_animation_frame(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let Some(callback) = args
        .first()
        .and_then(|value| value.as_object())
        .filter(|object| object.is_callable())
    else {
        return Err(JsNativeError::typ()
            .with_message("requestAnimationFrame: parameter 1 is not of type 'Function'")
            .into());
    };
    let id = ctx.state.borrow_mut().animation_frames.add(callback);
    Ok(JsValue::from(id))
}

/// `cancelAnimationFrame(id)`: the id is converted as a WebIDL `long`;
/// unknown ids are ignored.
pub(super) fn cancel_animation_frame(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let id = match args.first() {
        Some(value) => value.to_i32(context)?,
        None => return Ok(JsValue::undefined()),
    };
    if let Some(id) = crate::timers::positive_id_from_webidl_long(id) {
        ctx.state.borrow_mut().animation_frames.cancel(id);
    }
    Ok(JsValue::undefined())
}

/// `__blitz_random_bytes(length)`: `length` cryptographically secure random
/// bytes, backing `crypto.getRandomValues` and `crypto.randomUUID`
pub(super) fn random_bytes(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let length = args
        .first()
        .cloned()
        .unwrap_or_default()
        .to_length(context)?
        .min(65536) as usize;
    let mut bytes = vec![0u8; length];
    getrandom::fill(&mut bytes).map_err(|error| {
        boa_engine::JsNativeError::error().with_message(format!("no source of randomness: {error}"))
    })?;
    Ok(JsArray::from_iter(bytes.into_iter().map(JsValue::from), context).into())
}
