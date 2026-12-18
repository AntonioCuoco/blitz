//! The "update the rendering" step of the event loop, as far as script can
//! observe it: `matchMedia` change events, and `IntersectionObserver` /
//! `ResizeObserver` notifications.
//!
//! Each poll compares the viewport (size, scale, color scheme, scroll) with the
//! previous poll. Media query lists are re-evaluated when it changes; layout
//! observers are updated when it changes or the DOM was mutated (which may
//! have moved or resized their targets). The observers themselves live in the
//! bootstrap (`web_apis.js`) and measure targets with `getBoundingClientRect`.

use blitz_traits::shell::ColorScheme;
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsResult, JsValue};

use super::ScriptRuntime;
use super::events::report_js_error;
use crate::dom::{dom_ctx, js_str, to_rust_string};

/// Everything about the viewport that media queries or layout observers can
/// observe, compared between polls
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ViewportSignature {
    size: (u32, u32),
    scale: u32,
    zoom: u32,
    dark: bool,
    scroll: (u64, u64),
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
}

impl RenderingState {
    /// Whether a rendering update is due (so the embedder should poll now)
    pub fn update_due(&self) -> bool {
        self.layout_observers && self.layout_dirty
    }
}

impl ScriptRuntime {
    /// Run the rendering update: fire `matchMedia` change events if the
    /// viewport changed, and update layout observers if the viewport changed
    /// or the DOM was mutated. Returns `true` if any JavaScript was run.
    pub fn update_rendering(&mut self) -> bool {
        let viewport = {
            let doc = self.ctx.doc.borrow();
            let viewport = doc.viewport();
            let scroll = doc.viewport_scroll();
            ViewportSignature {
                size: viewport.window_size,
                scale: viewport.hidpi_scale.to_bits(),
                zoom: viewport.zoom.to_bits(),
                dark: matches!(viewport.color_scheme, ColorScheme::Dark),
                scroll: (scroll.x.to_bits(), scroll.y.to_bits()),
            }
        };
        let (media_changed, run_observers) = {
            let mut state = self.ctx.state.borrow_mut();
            let rendering = &mut state.rendering;
            let changed = rendering
                .last_viewport
                .replace(viewport)
                .is_some_and(|last| last != viewport);
            if changed {
                rendering.layout_dirty = true;
            }
            let run_observers = rendering.update_due();
            if run_observers {
                rendering.layout_dirty = false;
            }
            (changed && rendering.media_queries, run_observers)
        };

        let mut ran = false;
        for (run, helper) in [
            (media_changed, "__blitz_media_changed"),
            (run_observers, "__blitz_update_layout_observers"),
        ] {
            if !run {
                continue;
            }
            ran = true;
            if let Err(error) = crate::dom::call_js_helper(helper, &[], &mut self.context) {
                report_js_error(&self.ctx, &mut self.context, helper, &error);
            }
        }
        if ran {
            self.perform_microtask_checkpoint("rendering update");
        }
        ran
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
