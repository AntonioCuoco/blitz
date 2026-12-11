//! The registry of fake and partial web APIs.
//!
//! Some APIs exist only so that sites do not crash (`'WebSocket' in window` is
//! true, but a socket never connects), others work only in part. Every such
//! API is listed in [`REGISTRY`], and every use of it by the page is counted
//! (`compatUse("id")` in the bootstrap, [`record`] from Rust). The embedder
//! reads the counts with
//! [`ScriptDocument::compat_report`](crate::ScriptDocument::compat_report):
//! the APIs used most are the ones to make real first.
//!
//! An API leaves the registry when it is real and tested.

use boa_engine::{Context, JsResult, JsValue};

use crate::state::RuntimeState;

/// How far an API in the [`REGISTRY`] is from the real thing
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CompatStatus {
    /// It works, but only in part (see the entry's note)
    Partial,
    /// It exists but does nothing useful (answers "no", never completes...)
    Fake,
}

/// An API that is not yet real
#[derive(Debug, PartialEq, Eq)]
pub struct CompatEntry {
    /// What the page uses, as it is written in JavaScript (`"WebSocket"`,
    /// `"element.animate"`)
    pub id: &'static str,
    pub status: CompatStatus,
    /// What is missing, in a few words
    pub note: &'static str,
}

/// How many times the page used an API of the [`REGISTRY`]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompatUse {
    pub id: &'static str,
    pub status: CompatStatus,
    pub note: &'static str,
    pub count: u32,
}

const fn fake(id: &'static str, note: &'static str) -> CompatEntry {
    CompatEntry { id, status: CompatStatus::Fake, note }
}

const fn partial(id: &'static str, note: &'static str) -> CompatEntry {
    CompatEntry { id, status: CompatStatus::Partial, note }
}

/// Every fake or partial API, grouped by area
pub const REGISTRY: &[CompatEntry] = &[
    // Network
    fake("WebSocket", "never connects: stays CONNECTING"),
    // Animation and rendering
    partial("element.animate", "no interpolation: jumps to the last keyframe when it ends"),
    partial("getAnimations", "only animations started with animate(); none for the document"),
    fake("document.fonts", "always reports every font as loaded"),
    fake("PerformanceObserver", "never receives entries"),
    partial("document.startViewTransition", "runs the update at once, without a transition"),
    // Editing
    fake("document.execCommand", "does nothing (also queryCommandSupported/State)"),
    partial("getSelection", "not tied to Range objects; no text editing"),
    // DOM
    partial("element.attachShadow", "no encapsulation: page selectors see inside, slotted children are not placed in slots"),
    fake("iframe.contentWindow", "contentWindow and contentDocument are always null"),
    partial("popover", "an attribute, not the :popover-open state; no top layer, no light dismiss"),
    partial("dialog.showModal", "only sets `open`: no top layer, ::backdrop or focus trap"),
    fake("HTMLMediaElement", "<video>/<audio> cannot play: play() rejects, canPlayType says no"),
    // Storage
    partial("document.cookie", "a jar of its own, separate from the network cookies"),
    partial("localStorage", "kept in memory: lost when the page goes away"),
    partial("indexedDB", "kept in memory: lost when the page goes away"),
    fake("navigator.storage", "quota and usage are made up; persist() is always false"),
    // Permissions and devices
    fake("navigator.permissions", "always answers \"prompt\""),
    fake("navigator.clipboard", "writing pretends to succeed, reading is refused"),
    fake("navigator.geolocation", "always denied"),
    fake("navigator.mediaDevices", "no devices; camera, microphone and screen are denied"),
    fake("element.requestFullscreen", "always refused"),
    fake("element.requestPointerLock", "always refused"),
    partial("element.setPointerCapture", "remembered, but events are not redirected"),
    // Window
    fake("window.alert", "shows nothing"),
    fake("window.confirm", "shows nothing, answers false"),
    fake("window.prompt", "shows nothing, answers null"),
    fake("window.print", "does nothing"),
    partial("window.open", "navigates this window instead of opening a new one; returns null"),
    fake("history.go", "go/back/forward do nothing; popstate is never fired"),
    // Workers and messaging
    partial("Worker", "runs on the page's thread; module workers cannot import"),
    partial("SharedWorker", "shared only within this page, on its thread"),
    partial("BroadcastChannel", "messages reach only this page"),
    // Scheduling and security
    partial("scheduler.postTask", "priorities are ignored"),
    partial("trustedTypes", "policies pass values through; nothing is enforced"),
    partial("crypto.subtle", "only digest (SHA-1, SHA-256); the rest rejects"),
];

/// The index of `id` in the [`REGISTRY`]
fn index_of(id: &str) -> Option<usize> {
    REGISTRY.iter().position(|entry| entry.id == id)
}

/// Count one use of the API `id` (an id of the [`REGISTRY`])
pub(crate) fn record(state: &mut RuntimeState, id: &str) {
    let Some(index) = index_of(id) else {
        debug_assert!(false, "`{id}` is not in the compat registry");
        return;
    };
    if state.compat_counts.len() < REGISTRY.len() {
        state.compat_counts.resize(REGISTRY.len(), 0);
    }
    state.compat_counts[index] = state.compat_counts[index].saturating_add(1);
}

/// The APIs of the [`REGISTRY`] the page used, the most used first
pub(crate) fn report(state: &RuntimeState) -> Vec<CompatUse> {
    let mut uses: Vec<CompatUse> = state
        .compat_counts
        .iter()
        .zip(REGISTRY)
        .filter(|(count, _)| **count > 0)
        .map(|(&count, entry)| CompatUse { id: entry.id, status: entry.status, note: entry.note, count })
        .collect();
    uses.sort_by(|a, b| b.count.cmp(&a.count).then(a.id.cmp(b.id)));
    uses
}

/// `__blitz_compat(id)`: count one use of a fake or partial API
pub(crate) fn compat_use(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let id = args.first().cloned().unwrap_or_default().to_string(context)?.to_std_string_lossy();
    let ctx = crate::dom::dom_ctx(context)?;
    record(&mut ctx.state.borrow_mut(), &id);
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The ids passed to `compatUse("...")` in `source`
    fn js_uses(source: &str) -> BTreeSet<&str> {
        source
            .split("compatUse(\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect()
    }

    #[test]
    fn ids_are_unique() {
        let ids: BTreeSet<_> = REGISTRY.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), REGISTRY.len());
    }

    /// Every API counted by the bootstrap is in the registry, and every API of
    /// the registry is counted somewhere: a fake API without a counter would
    /// never show up in the report.
    #[test]
    fn registry_matches_the_counters() {
        let mut used = js_uses(crate::runtime::bootstrap::BOOTSTRAP_JS);
        // Rust counters: `compat::record(.., "id")`
        let rust = include_str!("dom/selection.rs");
        for part in rust.split("compat::record(").skip(1) {
            used.extend(part.split('"').nth(1));
        }
        let registry: BTreeSet<_> = REGISTRY.iter().map(|e| e.id).collect();
        let unknown: Vec<_> = used.difference(&registry).collect();
        assert!(unknown.is_empty(), "counted but not in the registry: {unknown:?}");
        let uncounted: Vec<_> = registry.difference(&used).collect();
        assert!(uncounted.is_empty(), "in the registry but never counted: {uncounted:?}");
    }

    #[test]
    fn report_is_sorted_by_use() {
        let mut state = RuntimeState::default();
        record(&mut state, "WebSocket");
        record(&mut state, "element.animate");
        record(&mut state, "element.animate");
        let report = report(&state);
        assert_eq!(report.len(), 2);
        assert_eq!((report[0].id, report[0].count), ("element.animate", 2));
        assert_eq!((report[1].id, report[1].count), ("WebSocket", 1));
        assert_eq!(report[1].status, CompatStatus::Fake);
    }
}
