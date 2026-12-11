//! The registry of fake and partial APIs: every use by the page is counted
//! and reported by `ScriptDocument::compat_report`.

use std::collections::BTreeMap;

use blitz_dom::DocumentConfig;
use blitz_vibey_script::{COMPAT_REGISTRY, CompatStatus, ScriptDocument};

fn config() -> DocumentConfig {
    DocumentConfig {
        base_url: Some("https://example.test/page.html".to_string()),
        ..Default::default()
    }
}

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(
        r#"<html><body><div id="d"></div><dialog id="dlg"></dialog><video id="v"></video><iframe id="f"></iframe></body></html>"#,
        config(),
    );
    doc.execute_scripts();
    doc
}

fn counts(doc: &ScriptDocument) -> BTreeMap<&'static str, u32> {
    doc.compat_report().into_iter().map(|u| (u.id, u.count)).collect()
}

fn run(doc: &mut ScriptDocument, code: &str) {
    doc.eval(code);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
}

#[test]
fn a_fresh_page_uses_nothing() {
    let doc = doc();
    assert_eq!(doc.compat_report(), Vec::new());
}

/// Each line uses one API of the registry once: together they cover it all.
#[test]
fn every_registered_api_is_counted() {
    let mut doc = doc();
    let quiet = "const quiet = (p) => p && p.catch && p.catch(() => {});";
    let uses = [
        ("WebSocket", "new WebSocket('wss://example.com/')"),
        ("element.animate", "d.animate([{ opacity: 0 }], 10)"),
        ("getAnimations", "d.getAnimations()"),
        ("document.fonts", "document.fonts.ready"),
        ("PerformanceObserver", "new PerformanceObserver(() => {})"),
        ("document.startViewTransition", "document.startViewTransition(() => {})"),
        ("document.execCommand", "document.execCommand('bold')"),
        ("getSelection", "getSelection()"),
        ("element.attachShadow", "document.createElement('x-host').attachShadow({ mode: 'open' })"),
        ("iframe.contentWindow", "f.contentWindow"),
        ("popover", "d.togglePopover()"),
        ("dialog.showModal", "dlg.showModal()"),
        ("HTMLMediaElement", "quiet(v.play())"),
        ("document.cookie", "document.cookie = 'a=1'"),
        ("localStorage", "localStorage.setItem('k', 'v')"),
        ("indexedDB", "indexedDB.open('db')"),
        ("navigator.storage", "quiet(navigator.storage.estimate())"),
        ("navigator.permissions", "quiet(navigator.permissions.query({ name: 'camera' }))"),
        ("navigator.clipboard", "quiet(navigator.clipboard.readText())"),
        ("navigator.geolocation", "navigator.geolocation.getCurrentPosition(() => {})"),
        ("navigator.mediaDevices", "quiet(navigator.mediaDevices.getUserMedia({ video: true }))"),
        ("element.requestFullscreen", "quiet(d.requestFullscreen())"),
        ("element.requestPointerLock", "quiet(d.requestPointerLock())"),
        ("element.setPointerCapture", "d.setPointerCapture(1)"),
        ("window.alert", "alert('x')"),
        ("window.confirm", "confirm('x')"),
        ("window.prompt", "prompt('x')"),
        ("window.print", "print()"),
        ("window.open", "open()"),
        ("history.go", "history.back()"),
        ("Worker", "new Worker(URL.createObjectURL(new Blob(['1'])))"),
        ("SharedWorker", "new SharedWorker(URL.createObjectURL(new Blob(['1'])))"),
        ("BroadcastChannel", "new BroadcastChannel('c')"),
        ("scheduler.postTask", "scheduler.postTask(() => {})"),
        ("trustedTypes", "trustedTypes.createPolicy('p', {})"),
        ("crypto.subtle", "quiet(crypto.subtle.importKey())"),
    ];
    let mut expected = BTreeMap::new();
    for (id, code) in uses {
        let before = counts(&doc).get(id).copied().unwrap_or(0);
        run(&mut doc, &format!("{{ {quiet} {code}; }}"));
        let after = counts(&doc).get(id).copied().unwrap_or(0);
        assert_eq!(after, before + 1, "`{code}` should count one use of {id}");
        expected.insert(id, after);
    }
    let all: Vec<_> = COMPAT_REGISTRY.iter().map(|e| e.id).collect();
    let mut covered: Vec<_> = expected.keys().copied().collect();
    covered.sort();
    let mut all_sorted = all.clone();
    all_sorted.sort();
    assert_eq!(covered, all_sorted, "the test must use every API of the registry");
    // Nothing else was counted along the way.
    assert_eq!(counts(&doc), expected);
}

#[test]
fn the_report_is_ordered_by_use() {
    let mut doc = doc();
    run(&mut doc, "for (let i = 0; i < 3; i++) document.cookie; new WebSocket('wss://example.com/');");
    let report = doc.compat_report();
    assert_eq!(report.len(), 2);
    assert_eq!((report[0].id, report[0].count, report[0].status), ("document.cookie", 3, CompatStatus::Partial));
    assert_eq!((report[1].id, report[1].count, report[1].status), ("WebSocket", 1, CompatStatus::Fake));
    assert!(!report[1].note.is_empty());
    // Reading the report does not reset it.
    assert_eq!(doc.compat_report(), report);
}

/// Real APIs next to the fake ones are not counted.
#[test]
fn real_apis_are_not_counted() {
    let mut doc = doc();
    run(
        &mut doc,
        r#"
            sessionStorage.setItem("k", "v");
            sessionStorage.getItem("k");
            dlg.show();
            document.createElement("div").load?.();
            document.title = "x";
            history.pushState(null, "", "?a");
            document.getElementById("d").getBoundingClientRect();
        "#,
    );
    assert_eq!(doc.compat_report(), Vec::new());
}

/// Uses by scripts in the page (not only from the embedder) are counted.
#[test]
fn page_scripts_are_counted() {
    let mut doc = ScriptDocument::from_html(
        r#"<html><body><script>
            if ("WebSocket" in window) { try { new WebSocket("wss://example.com/live"); } catch (e) {} }
            localStorage.theme = "dark";
            localStorage.theme;
        </script></body></html>"#,
        config(),
    );
    doc.execute_scripts();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let counts = counts(&doc);
    assert_eq!(counts.get("WebSocket"), Some(&1));
    // Setting and reading an item as a property: two uses.
    assert_eq!(counts.get("localStorage"), Some(&2));
}
