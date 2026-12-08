//! Tests for web APIs which frameworks and bundlers rely on: `import.meta`,
//! event construction and dispatch, `performance`, storage, `MutationObserver`,
//! `<link>` load events, `requestIdleCallback` and `WebSocket`.

use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{FetchError, ScriptDocument, ScriptFetcher};
use url::Url;

fn doc_from_html(html: &str) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    doc
}

fn empty_doc() -> ScriptDocument {
    doc_from_html(r#"<html><head></head><body><div id="root">text</div></body></html>"#)
}

/// Evaluate `code`, which reports results with `send(value)`, and return them.
/// Fails on uncaught JavaScript errors.
fn run(doc: &mut ScriptDocument, code: &str) -> Vec<String> {
    doc.eval(&format!(
        "(() => {{ const send = (v) => __blitz_send_message(String(v)); {code} }})()"
    ));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

fn messages(doc: &mut ScriptDocument) -> Vec<String> {
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

// --- import.meta ---

struct ModuleFetcher;

impl ScriptFetcher for ModuleFetcher {
    fn fetch(&self, url: &Url) -> Result<String, FetchError> {
        match url.path() {
            "/app/main.js" => Ok(r#"
                export const url = import.meta.url;
                export const asset = new URL("./logo.svg", import.meta.url).href;
                export const resolved = import.meta.resolve("../lib/util.js");
            "#
            .to_string()),
            _ => Err(FetchError::Io(std::io::Error::from(
                std::io::ErrorKind::NotFound,
            ))),
        }
    }
}

#[test]
fn import_meta_url_and_resolve() {
    let mut doc = ScriptDocument::from_html(
        r#"<html><body>
            <script type="module">
                import { url, asset, resolved } from "./app/main.js";
                for (const value of [url, asset, resolved, import.meta.url]) {
                    __blitz_send_message(value);
                }
            </script>
        </body></html>"#,
        DocumentConfig {
            base_url: Some("http://example.test/index.html".to_string()),
            ..Default::default()
        },
    )
    .with_fetcher(ModuleFetcher);
    doc.execute_scripts();
    assert_eq!(
        messages(&mut doc),
        [
            "http://example.test/app/main.js",
            "http://example.test/app/logo.svg",
            "http://example.test/lib/util.js",
            // Inline modules take the document's URL
            "http://example.test/index.html",
        ]
    );
}

// --- Events ---

#[test]
fn dispatch_event_bubbles_through_ancestors_to_window() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const log = [];
        const parent = document.getElementById("root");
        const child = document.createElement("span");
        parent.appendChild(child);
        child.addEventListener("ping", (e) => log.push("child:" + e.isTrusted + ":" + e.eventPhase));
        parent.addEventListener("ping", (e) =>
            log.push("parent:" + e.detail + ":" + (e.target === child) + ":" + (e.currentTarget === parent)));
        window.addEventListener("ping", () => log.push("window"));
        log.push(child.dispatchEvent(new CustomEvent("ping", { bubbles: true, detail: 7 })));
        // Not bubbling: only the target's listeners run
        log.push(child.dispatchEvent(new Event("ping")));
        send(log.join(","));
        "#,
    );
    assert_eq!(
        out,
        ["child:false:2,parent:7:true:true,window,true,child:false:2,true"]
    );
}

#[test]
fn dispatch_event_reports_cancellation_and_stops_propagation() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const log = [];
        const root = document.getElementById("root");
        const child = document.createElement("b");
        root.appendChild(child);
        child.addEventListener("go", (e) => { e.preventDefault(); e.stopPropagation(); });
        root.addEventListener("go", () => log.push("root reached"));
        const event = new Event("go", { bubbles: true, cancelable: true });
        log.push(child.dispatchEvent(event), event.defaultPrevented, event.currentTarget, event.eventPhase);
        // The propagation flags are cleared, so the event can be dispatched again
        root.dispatchEvent(new Event("go"));
        // `stopImmediatePropagation` skips the remaining listeners on the node
        child.addEventListener("x", (e) => { log.push("first"); e.stopImmediatePropagation(); });
        child.addEventListener("x", () => log.push("second"));
        child.dispatchEvent(new Event("x"));
        send(log.join(","));
        "#,
    );
    assert_eq!(out, ["false,true,,0,root reached,first"]);
}

#[test]
fn dispatch_event_runs_on_handlers_and_skips_window_for_detached_nodes() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const log = [];
        window.addEventListener("click", () => log.push("window"));
        const detached = document.createElement("button");
        detached.onclick = (e) => log.push("onclick:" + (e instanceof MouseEvent) + ":" + e.clientX);
        detached.dispatchEvent(new MouseEvent("click", { bubbles: true, clientX: 5 }));
        send(log.join(","));
        "#,
    );
    assert_eq!(out, ["onclick:true:5"]);
}

#[test]
fn window_dispatch_event_runs_listeners_and_handler() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const log = [];
        addEventListener("popstate", (e) => log.push("listener:" + e.state + ":" + (e.target === window)));
        window.onpopstate = (e) => log.push("handler");
        log.push(window.dispatchEvent(new PopStateEvent("popstate", { state: 3 })));
        send(log.join(","));
        "#,
    );
    assert_eq!(out, ["listener:3:true,handler,true"]);
}

#[test]
fn event_constructors_and_interfaces() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        class MyEvent extends Event {
            constructor() { super("mine", { bubbles: true }); this.extra = 1; }
        }
        const mine = new MyEvent();
        send([mine instanceof MyEvent, mine instanceof Event, mine.type, mine.bubbles, mine.extra]);
        const key = new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true });
        send([key instanceof UIEvent, key.key, key.ctrlKey, key.shiftKey, key.cancelable]);
        const legacy = document.createEvent("CustomEvent");
        legacy.initCustomEvent("old", true, false, "d");
        send([legacy.type, legacy.bubbles, legacy.detail, legacy instanceof CustomEvent]);
        const errors = [];
        for (const make of [() => new Event(), () => Event("x"), () => document.createEvent("Nope")]) {
            try { make(); } catch (e) { errors.push(e.name); }
        }
        send(errors);
        send([document.body instanceof EventTarget, Event.AT_TARGET]);
        "#,
    );
    assert_eq!(
        out,
        [
            "true,true,mine,true,1",
            "true,Enter,true,false,false",
            "old,true,d,true",
            "TypeError,TypeError,NotSupportedError",
            "true,2",
        ]
    );
}

#[test]
fn event_target_for_script_objects() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        class Emitter extends EventTarget {}
        const emitter = new Emitter();
        const log = [];
        emitter.addEventListener("tick", (e) => log.push("once:" + (e.target === emitter)), { once: true });
        emitter.addEventListener("tick", { handleEvent: (e) => log.push("object") });
        emitter.ontick = () => log.push("handler");
        emitter.dispatchEvent(new Event("tick"));
        emitter.dispatchEvent(new Event("tick"));
        send(log.join(","));
        "#,
    );
    assert_eq!(out, ["once:true,object,handler,object,handler"]);
}

// --- performance ---

#[test]
fn performance_follows_the_document_clock() {
    let mut doc = ScriptDocument::from_html("<p>time</p>", DocumentConfig::default())
        .without_timer_thread()
        .with_virtual_time();
    doc.execute_scripts();
    run(
        &mut doc,
        "window.start = performance.now(); performance.mark('a');",
    );
    let later = doc.clock_now() + Duration::from_millis(250);
    doc.advance_clock_to(later);
    let out = run(
        &mut doc,
        r#"
        send(Math.round(performance.now() - start));
        const measure = performance.measure("span", "a");
        send([measure.entryType, Math.round(measure.duration)]);
        send(performance.getEntriesByType("mark").map((e) => e.name));
        send(Math.abs(performance.timeOrigin - Date.now()) < 60000);
        performance.clearMarks();
        send(performance.getEntries().length);
        "#,
    );
    assert_eq!(out, ["250", "measure,250", "a", "true", "1"]);
}

// --- Storage ---

#[test]
fn local_and_session_storage() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        localStorage.setItem("theme", "dark");
        localStorage.count = 3;
        send([localStorage.getItem("theme"), localStorage.theme, localStorage.getItem("count"), localStorage.length]);
        send([Object.keys(localStorage).sort(), "theme" in localStorage, localStorage.getItem("missing")]);
        localStorage.removeItem("theme");
        delete localStorage.count;
        send([localStorage.length, sessionStorage.length, localStorage instanceof Storage]);
        sessionStorage.setItem("getItem", "shadow");
        send([typeof sessionStorage.getItem, sessionStorage.getItem("getItem")]);
        "#,
    );
    assert_eq!(
        out,
        [
            "dark,dark,3,2",
            "count,theme,true,",
            "0,0,true",
            "function,shadow"
        ]
    );
}

// --- MutationObserver ---

#[test]
fn mutation_observer_reports_child_list_and_attribute_changes() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        window.log = [];
        const root = document.getElementById("root");
        const describe = (r) => r.type + ":" + (r.addedNodes[0]?.nodeName ?? "")
            + (r.removedNodes[0]?.nodeName ?? "") + (r.attributeName ?? "");
        const observer = new MutationObserver((records, self) => {
            log.push(...records.map(describe), self === observer);
        });
        observer.observe(root, { childList: true, subtree: true, attributeFilter: ["data-x"] });
        const p = document.createElement("p");
        root.appendChild(p);
        p.setAttribute("data-x", "1");
        p.setAttribute("title", "filtered out");
        root.removeChild(p);
        // Records are delivered after the script, not synchronously
        send(log.length);
        "#,
    );
    assert_eq!(out, ["0"]);
    let out = run(&mut doc, "send(log.join(','))");
    assert_eq!(out, ["childList:P,attributes:data-x,childList:P,true"]);
}

#[test]
fn mutation_observer_character_data_subtree_and_disconnect() {
    let mut doc = empty_doc();
    run(
        &mut doc,
        r#"
        window.log = [];
        const root = document.getElementById("root");
        // Made before observing: not reported
        root.setAttribute("data-before", "1");
        window.observer = new MutationObserver((records) => {
            log.push(...records.map((r) => r.type + ":" + (r.target.nodeName)));
        });
        observer.observe(document.body, { characterData: true, subtree: true });
        root.firstChild.nodeValue = "changed";
        root.setAttribute("data-ignored", "1");
        "#,
    );
    run(
        &mut doc,
        r#"
        observer.disconnect();
        document.getElementById("root").firstChild.nodeValue = "again";
        "#,
    );
    let out = run(&mut doc, "send(log.join(','))");
    assert_eq!(out, ["characterData:#text"]);
}

#[test]
fn mutation_observer_callbacks_can_mutate_further() {
    let mut doc = empty_doc();
    run(
        &mut doc,
        r#"
        window.count = 0;
        const root = document.getElementById("root");
        new MutationObserver((records) => {
            count += records.length;
            // React to the first insertion with another one (observed in turn)
            if (root.children.length === 1) root.appendChild(document.createElement("i"));
        }).observe(root, { childList: true });
        root.appendChild(document.createElement("b"));
        "#,
    );
    let out = run(
        &mut doc,
        "send(count + ':' + document.getElementById('root').children.length)",
    );
    assert_eq!(out, ["2:2"]);
}

// --- <link> load events ---

#[test]
fn inserted_stylesheet_links_fire_load() {
    let mut doc = ScriptDocument::from_html(
        "<html><head></head><body></body></html>",
        DocumentConfig::default(),
    )
    .without_timer_thread();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const add = (rel) => {
            const link = document.createElement("link");
            link.setAttribute("rel", rel);
            link.setAttribute("href", "data:text/css,");
            link.addEventListener("load", (e) => send(rel + " listener:" + (e.target === link)));
            link.onload = () => send(rel + " onload");
            document.head.appendChild(link);
        };
        add("stylesheet");
        add("icon");
        send("inserted");
        "#,
    );
    // The event fires on the next poll, which the embedder is told is due now
    assert_eq!(out, ["inserted"]);
    assert!(doc.next_timer_deadline().is_some());
    doc.poll(None);
    assert_eq!(
        messages(&mut doc),
        ["stylesheet listener:true", "stylesheet onload"]
    );
    assert!(doc.next_timer_deadline().is_none());
}

// --- requestIdleCallback and WebSocket ---

#[test]
fn request_idle_callback_runs_later() {
    let mut doc = ScriptDocument::from_html("<p>idle</p>", DocumentConfig::default())
        .without_timer_thread()
        .with_virtual_time();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        requestIdleCallback((deadline) => send("idle:" + deadline.didTimeout + ":" + (deadline.timeRemaining() > 0)));
        const cancelled = requestIdleCallback(() => send("cancelled ran"));
        cancelIdleCallback(cancelled);
        send("queued");
        "#,
    );
    assert_eq!(out, ["queued"]);
    let deadline = doc.next_timer_deadline().unwrap();
    doc.advance_clock_to(deadline);
    doc.poll(None);
    assert_eq!(messages(&mut doc), ["idle:false:true"]);
}

#[test]
fn web_socket_stays_connecting() {
    let mut doc = ScriptDocument::from_html(
        "<p>ws</p>",
        DocumentConfig {
            base_url: Some("http://localhost:5173/".to_string()),
            ..Default::default()
        },
    )
    .without_timer_thread();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const ws = new WebSocket("/hmr");
        send([ws.url, ws.readyState, ws instanceof EventTarget]);
        try { ws.send("x"); } catch (e) { send(e.name); }
        ws.addEventListener("close", (e) => send("close:" + e.code + ":" + ws.readyState));
        ws.close(1000);
        "#,
    );
    assert_eq!(out, ["ws://localhost:5173/hmr,0,true", "InvalidStateError"]);
    doc.poll(None);
    assert_eq!(messages(&mut doc), ["close:1000:3"]);
}
