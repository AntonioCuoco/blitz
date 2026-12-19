//! Tests for web APIs which frameworks and bundlers rely on: `import.meta`,
//! event construction and dispatch, `performance`, storage, `MutationObserver`,
//! `<link>` load events, `requestIdleCallback` and `WebSocket`.

use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{FetchError, ScriptDocument, ScriptFetcher};
use url::Url;

/// Wait a whole frame, then poll: rendering updates (layout observers,
/// `matchMedia`, animation frame callbacks) run at most once per frame
fn poll_next_frame(doc: &mut ScriptDocument) {
    std::thread::sleep(std::time::Duration::from_millis(17));
    doc.poll(None);
}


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

// --- location ---

#[test]
fn location_keeps_the_port() {
    let mut doc = ScriptDocument::from_html(
        "<p>loc</p>",
        DocumentConfig {
            base_url: Some("http://127.0.0.1:5402/app?x=1#top".to_string()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        send([location.href, location.host, location.hostname, location.port, location.origin, String(location)]);
        history.pushState(null, "", "/other");
        send([location.href, location.host, location.port, location.origin]);
        "#,
    );
    assert_eq!(
        out,
        [
            "http://127.0.0.1:5402/app?x=1#top,127.0.0.1:5402,127.0.0.1,5402,http://127.0.0.1:5402,http://127.0.0.1:5402/app?x=1#top",
            "http://127.0.0.1:5402/other,127.0.0.1:5402,5402,http://127.0.0.1:5402",
        ]
    );
}

// --- matchMedia ---

fn doc_with_viewport(html: &str, width: u32, height: u32) -> ScriptDocument {
    use blitz_traits::shell::{ColorScheme, Viewport};
    let mut doc = ScriptDocument::from_html(
        html,
        DocumentConfig {
            viewport: Some(Viewport::new(width, height, 1.0, ColorScheme::Light)),
            ..Default::default()
        },
    )
    .without_timer_thread();
    doc.execute_scripts();
    doc
}

fn set_viewport(doc: &mut ScriptDocument, width: u32, height: u32, dark: bool) {
    use blitz_traits::shell::{ColorScheme, Viewport};
    let scheme = if dark {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    };
    doc.inner_mut()
        .set_viewport(Viewport::new(width, height, 1.0, scheme));
}

#[test]
fn match_media_evaluates_queries_against_the_viewport() {
    let mut doc = doc_with_viewport("<p>mq</p>", 800, 600);
    let out = run(
        &mut doc,
        r#"
        const check = (q) => { const l = matchMedia(q); return l.media + "=" + l.matches; };
        send(check(" (MIN-WIDTH:700px) "));
        send(check("(max-width: 500px)"));
        send(check("screen and (orientation: landscape)"));
        send(check("(prefers-color-scheme: dark)"));
        send(check("foo bar baz"));
        send(matchMedia("(min-width: 1px)") instanceof MediaQueryList);
        "#,
    );
    assert_eq!(
        out,
        [
            "(min-width: 700px)=true",
            "(max-width: 500px)=false",
            "screen and (orientation: landscape)=true",
            "(prefers-color-scheme: dark)=false",
            "not all=false",
            "true",
        ]
    );
}

#[test]
fn match_media_fires_change_when_the_viewport_changes() {
    let mut doc = doc_with_viewport("<p>mq</p>", 800, 600);
    run(
        &mut doc,
        r#"
        const wide = matchMedia("(min-width: 700px)");
        wide.addEventListener("change", (e) => __blitz_send_message("wide:" + e.matches + ":" + e.media));
        const dark = matchMedia("(prefers-color-scheme: dark)");
        dark.onchange = (e) => __blitz_send_message("dark:" + e.matches);
        const tall = matchMedia("(min-height: 100px)");
        tall.addListener(() => __blitz_send_message("tall changed"));
        "#,
    );
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), Vec::<String>::new());
    set_viewport(&mut doc, 400, 600, true);
    poll_next_frame(&mut doc);
    assert_eq!(
        messages(&mut doc),
        ["wide:false:(min-width: 700px)", "dark:true"]
    );
}

// --- AbortController, crypto, BroadcastChannel, visibility ---

#[test]
fn abort_controller_and_signal() {
    let mut doc = ScriptDocument::from_html("<p>abort</p>", DocumentConfig::default())
        .without_timer_thread()
        .with_virtual_time();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const controller = new AbortController();
        const { signal } = controller;
        let events = 0;
        signal.addEventListener("abort", () => events++);
        send([signal.aborted, signal.reason]);
        controller.abort("why");
        controller.abort("again");
        send([signal.aborted, signal.reason, events]);
        try { signal.throwIfAborted(); } catch (e) { send("thrown:" + e); }
        send(AbortSignal.abort().reason.name);
        try { new AbortSignal(); } catch (e) { send(e.name); }
        fetch("data:text/plain,x", { signal }).catch((e) => send("fetch:" + e));
        const any = AbortSignal.any([new AbortController().signal, AbortSignal.abort("first")]);
        send("any:" + any.reason);
        window.timed = AbortSignal.timeout(100);
        timed.onabort = () => send("timeout:" + timed.reason.name);
        "#,
    );
    assert_eq!(
        out,
        [
            "false,",
            "true,why,1",
            "thrown:why",
            "AbortError",
            "TypeError",
            "any:first",
            "fetch:why",
        ]
    );
    let deadline = doc.next_timer_deadline().unwrap();
    doc.advance_clock_to(deadline);
    doc.poll(None);
    assert_eq!(messages(&mut doc), ["timeout:TimeoutError"]);
}

#[test]
fn crypto_random_values_and_uuid() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const bytes = new Uint8Array(32);
        send([crypto.getRandomValues(bytes) === bytes, bytes.some((b) => b !== 0)]);
        const words = crypto.getRandomValues(new Uint32Array(4));
        send(words.some((w) => w > 255));
        for (const bad of [() => crypto.getRandomValues(new Float32Array(2)), () => crypto.getRandomValues(new Uint8Array(65537))]) {
            try { bad(); } catch (e) { send(e.name); }
        }
        const uuid = crypto.randomUUID();
        send(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid) && uuid !== crypto.randomUUID());
        "#,
    );
    assert_eq!(
        out,
        [
            "true,true",
            "true",
            "TypeMismatchError",
            "QuotaExceededError",
            "true"
        ]
    );
}

#[test]
fn broadcast_channel_delivers_to_other_channels_with_the_same_name() {
    let mut doc =
        ScriptDocument::from_html("<p>bc</p>", DocumentConfig::default()).without_timer_thread();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const a = new BroadcastChannel("x");
        const b = new BroadcastChannel("x");
        const other = new BroadcastChannel("y");
        a.onmessage = () => send("sender received its own message");
        b.onmessage = (e) => send("b:" + e.data.n + ":" + (e instanceof MessageEvent));
        other.onmessage = () => send("wrong channel");
        const payload = { n: 1 };
        a.postMessage(payload);
        payload.n = 2;
        a.close();
        try { a.postMessage(3); } catch (e) { send(e.name); }
        send("sent");
        "#,
    );
    assert_eq!(out, ["InvalidStateError", "sent"]);
    doc.poll(None);
    assert_eq!(messages(&mut doc), ["b:1:true"]);
}

#[test]
fn document_visibility_and_navigator() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        send([document.visibilityState, document.hidden, document.hasFocus()]);
        send([navigator.language, navigator.languages.length, navigator.onLine]);
        "#,
    );
    assert_eq!(out, ["visible,false,true", "en-US,2,true"]);
}

// --- IntersectionObserver and ResizeObserver ---

#[test]
fn intersection_observer_follows_layout_and_scrolling() {
    let mut doc = doc_with_viewport(
        r#"<html><body style="margin: 0">
            <div id="a" style="height: 100px"></div>
            <div id="b" style="height: 100px; margin-top: 2000px"></div>
        </body></html>"#,
        800,
        600,
    );
    run(
        &mut doc,
        r#"
        const observer = new IntersectionObserver((entries) => {
            for (const e of entries) {
                __blitz_send_message(e.target.id + ":" + e.isIntersecting + ":" + e.intersectionRatio);
            }
        });
        observer.observe(document.getElementById("a"));
        observer.observe(document.getElementById("b"));
        "#,
    );
    // Observing schedules an update, so the embedder is asked to poll now
    assert!(doc.next_timer_deadline().is_some());
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), ["a:true:1", "b:false:0"]);
    // Nothing changed: no new notifications
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), Vec::<String>::new());
    // Scroll to the bottom: `a` leaves, `b` enters
    doc.inner_mut()
        .set_viewport_scroll(blitz_dom::Point { x: 0.0, y: 1600.0 });
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), ["a:false:0", "b:true:1"]);
}

#[test]
fn intersection_observer_reports_partial_ratios_and_thresholds() {
    let mut doc = doc_with_viewport(
        r#"<html><body style="margin: 0">
            <div id="half" style="height: 200px; margin-top: 500px"></div>
        </body></html>"#,
        800,
        600,
    );
    run(
        &mut doc,
        r#"
        new IntersectionObserver((entries) => {
            for (const e of entries) __blitz_send_message(e.intersectionRatio + ":" + e.intersectionRect.height);
        }, { threshold: [0, 0.5, 1] }).observe(document.getElementById("half"));
        "#,
    );
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), ["0.5:100"]);
}

#[test]
fn resize_observer_reports_box_sizes_when_they_change() {
    let mut doc = doc_with_viewport(
        r#"<html><body style="margin: 0">
            <div id="box" style="width: 100px; height: 50px; padding: 10px; border: 2px solid black"></div>
        </body></html>"#,
        800,
        600,
    );
    run(
        &mut doc,
        r#"
        new ResizeObserver((entries) => {
            for (const e of entries) {
                const border = e.borderBoxSize[0];
                __blitz_send_message([e.contentRect.width, e.contentRect.height, e.contentRect.x,
                    border.inlineSize, border.blockSize].join(","));
            }
        }).observe(document.getElementById("box"));
        "#,
    );
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), ["100,50,10,124,74"]);
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), Vec::<String>::new());
    run(
        &mut doc,
        r#"document.getElementById("box").style.width = "200px";"#,
    );
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), ["200,50,10,224,74"]);
}

// --- Reflected attributes ---

#[test]
fn reflected_attributes() {
    let mut doc = ScriptDocument::from_html(
        "<p>attrs</p>",
        DocumentConfig {
            base_url: Some("http://example.test/dir/page.html".to_string()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const link = document.createElement("link");
        link.rel = "modulepreload";
        link.crossOrigin = "";
        send([link.getAttribute("rel"), link.rel, link.relList.contains("modulepreload"), link.crossOrigin]);
        send([document.createElement("link").crossOrigin, link.relList.supports("modulepreload")]);
        const script = document.createElement("script");
        script.async = true;
        script.src = "../js/app.js";
        send([script.hasAttribute("async"), script.async, script.defer, script.src, script.getAttribute("src")]);
        script.async = false;
        send(script.hasAttribute("async"));
        send([document.createElement("div").tabIndex, document.createElement("button").tabIndex,
              document.createElement("input").maxLength]);
        const label = document.createElement("label");
        label.htmlFor = "email";
        label.title = "Email";
        send([label.getAttribute("for"), label.title, document.createElement("img").src]);
        "#,
    );
    assert_eq!(
        out,
        [
            "modulepreload,modulepreload,true,anonymous",
            ",true",
            "true,true,false,http://example.test/js/app.js,../js/app.js",
            "false",
            "-1,0,-1",
            "email,Email,",
        ]
    );
}

// --- Smaller DOM APIs ---

#[test]
fn insert_adjacent_and_toggle_attribute() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const root = document.getElementById("root");
        const tag = (name) => document.createElement(name);
        root.insertAdjacentElement("beforebegin", tag("header"));
        root.insertAdjacentElement("afterend", tag("footer"));
        root.insertAdjacentElement("afterbegin", tag("b"));
        root.insertAdjacentText("beforeend", "!");
        root.insertAdjacentHTML("beforeend", "<i>a</i><u>b</u>");
        send([...document.body.children].map((e) => e.tagName));
        send(root.innerHTML);
        try { root.insertAdjacentElement("middle", tag("p")); } catch (e) { send(e.name); }
        send(tag("p").insertAdjacentElement("beforebegin", tag("p")));
        send([root.toggleAttribute("hidden"), root.hasAttribute("hidden"), root.toggleAttribute("hidden"),
              root.toggleAttribute("x", true), root.toggleAttribute("x", true), root.hasAttributes()]);
        "#,
    );
    assert_eq!(
        out,
        [
            "HEADER,DIV,FOOTER",
            "<b></b>text!<i>a</i><u>b</u>",
            "SyntaxError",
            "null",
            "true,true,false,true,true,true",
        ]
    );
}

#[test]
fn node_position_and_identity() {
    let mut doc = doc_from_html(
        r#"<html><body><div id="a"><p id="p">one</p></div><div id="b"></div></body></html>"#,
    );
    let out = run(
        &mut doc,
        r#"
        const [a, b, p] = ["a", "b", "p"].map((id) => document.getElementById(id));
        send([a.compareDocumentPosition(b), b.compareDocumentPosition(a), a.compareDocumentPosition(p),
              p.compareDocumentPosition(a), a.compareDocumentPosition(a)]);
        const detached = document.createElement("span");
        send([(a.compareDocumentPosition(detached) & Node.DOCUMENT_POSITION_DISCONNECTED) !== 0,
              detached.getRootNode() === detached, p.getRootNode() === document]);
        send([p.isEqualNode(p.cloneNode(true)), p.isEqualNode(b), p.isSameNode(p)]);
        p.appendChild(document.createTextNode(" two"));
        p.appendChild(document.createTextNode(""));
        p.normalize();
        send([p.childNodes.length, p.firstChild.data]);
        "#,
    );
    assert_eq!(
        out,
        [
            "4,2,20,10,0",
            "true,true,true",
            "true,false,true",
            "1,one two"
        ]
    );
}

#[test]
fn click_toggles_checkboxes_and_can_be_cancelled() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const box = document.createElement("input");
        box.setAttribute("type", "checkbox");
        document.body.appendChild(box);
        const log = [];
        box.addEventListener("click", (e) => log.push("click:" + box.checked));
        box.addEventListener("change", () => log.push("change"));
        box.click();
        send(log.join(",") + ":" + box.checked);
        box.addEventListener("click", (e) => e.preventDefault());
        box.click();
        send(box.checked);
        "#,
    );
    assert_eq!(out, ["click:true,change:true", "true"]);
}

#[test]
fn animate_finishes_and_fills_forwards() {
    let mut doc = ScriptDocument::from_html(
        r#"<html><body><div id="a"></div></body></html>"#,
        DocumentConfig::default(),
    )
    .without_timer_thread()
    .with_virtual_time();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const a = document.getElementById("a");
        window.anim = a.animate([{ opacity: 0 }, { opacity: 0.5 }], { duration: 200, fill: "forwards" });
        anim.finished.then((x) => __blitz_send_message("finished:" + (x === anim) + ":" + a.style.opacity));
        anim.onfinish = () => __blitz_send_message("onfinish");
        send([anim.playState, a.getAnimations().length, a.style.opacity]);
        const cancelled = a.animate({ opacity: [1, 0] }, 1000);
        cancelled.cancel();
        send(cancelled.playState);
        "#,
    );
    assert_eq!(out, ["running,1,", "idle"]);
    let deadline = doc.next_timer_deadline().unwrap();
    doc.advance_clock_to(deadline);
    doc.poll(None);
    assert_eq!(messages(&mut doc), ["onfinish", "finished:true:0.5"]);
}

#[test]
fn text_node_methods() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const text = document.getElementById("root").firstChild;
        text.appendData("ual");
        text.insertData(0, "con");
        send([text.data, text.length, text.substringData(3, 4)]);
        const tail = text.splitText(3);
        send([text.data, tail.data, text.nextSibling === tail, tail.wholeText, text.wholeText]);
        text.replaceData(0, 3, "CON");
        tail.deleteData(0, 1);
        send([text.data, tail.data, text.nextElementSibling]);
        "#,
    );
    assert_eq!(
        out,
        [
            "contextual,10,text",
            "con,textual,true,contextual,contextual",
            "CON,extual,"
        ]
    );
}

#[test]
fn tree_walker_and_node_iterator() {
    let mut doc = doc_from_html(
        r#"<html><body><div id="r"><p>a<b>b</b></p><!--c--><i>d</i></div></body></html>"#,
    );
    let out = run(
        &mut doc,
        r#"
        const root = document.getElementById("r");
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
        const names = [];
        while (walker.nextNode()) names.push(walker.currentNode.tagName);
        send(names);
        const back = [];
        while (walker.previousNode()) back.push(walker.currentNode.tagName ?? walker.currentNode.id);
        send(back);
        const texts = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
            acceptNode: (n) => (n.data === "b" ? NodeFilter.FILTER_SKIP : NodeFilter.FILTER_ACCEPT),
        });
        const found = [];
        while (texts.nextNode()) found.push(texts.currentNode.data);
        send(found);
        const iterator = document.createNodeIterator(root, NodeFilter.SHOW_COMMENT);
        // Blitz keeps no comment text, so compare node types
        send([iterator.nextNode().nodeType, iterator.nextNode()]);
        const w = document.createTreeWalker(root);
        send([w.firstChild().tagName, w.nextSibling().nodeType, w.nextSibling().tagName, w.nextSibling(), w.parentNode() === root]);
        "#,
    );
    assert_eq!(out, ["P,B,I", "B,P,DIV", "a,d", "8,", "P,8,I,,true"]);
}

#[test]
fn document_properties_and_cookies() {
    let mut doc = ScriptDocument::from_html(
        "<html><body><form><input name=q></form><a href=x>x</a><img><script></script></body></html>",
        DocumentConfig {
            base_url: Some("http://localhost:3000/page".to_string()),
            ..Default::default()
        },
    );
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        send([document.URL, document.domain, document.characterSet, document.compatMode,
              document.forms.length, document.links.length, document.images.length, document.scripts.length,
              document.getElementsByName("q").length, document.location === location]);
        document.cookie = "theme=dark; path=/";
        document.cookie = "lang=it";
        document.cookie = "lang=en; max-age=3600";
        send(document.cookie);
        document.cookie = "theme=; expires=Thu, 01 Jan 1970 00:00:00 GMT";
        send(document.cookie);
        send([isSecureContext, origin, screen.width === innerWidth, typeof alert, confirm("ok?")]);
        "#,
    );
    assert_eq!(
        out,
        [
            "http://localhost:3000/page,localhost,UTF-8,CSS1Compat,1,1,1,1,1,true",
            "theme=dark; lang=en",
            "lang=en",
            "true,http://localhost:3000,true,function,false",
        ]
    );
}

#[test]
fn blob_file_reader_and_form_data() {
    let mut doc = ScriptDocument::from_html(
        r#"<html><body><form id="f">
            <input name="user" value="ada">
            <input type="checkbox" name="news" checked>
            <input type="checkbox" name="spam">
            <textarea name="bio">hi</textarea>
        </form></body></html>"#,
        DocumentConfig {
            base_url: Some("http://example.test/".to_string()),
            ..Default::default()
        },
    )
    .without_timer_thread();
    doc.execute_scripts();
    let out = run(
        &mut doc,
        r#"
        const blob = new Blob(["hé", new Uint8Array([33])], { type: "Text/Plain" });
        send([blob.size, blob.type, blob.slice(0, 1).size]);
        blob.text().then((t) => send("text:" + t));
        const file = new File(["x"], "a.txt");
        send([file instanceof Blob, file.name, file.size]);
        const form = new FormData(document.getElementById("f"));
        form.append("extra", "1");
        form.set("user", "grace");
        send([...form].map(([k, v]) => k + "=" + v).join("&"));
        const reader = new FileReader();
        reader.onload = () => send("reader:" + reader.result);
        reader.readAsDataURL(new Blob(["hi"], { type: "text/plain" }));
        const request = new Request("/api", { method: "post", headers: { "X-A": "1" } });
        send([request.url, request.method, request.headers.get("x-a")]);
        "#,
    );
    assert_eq!(
        out,
        [
            "4,text/plain,1",
            "true,a.txt,1",
            "user=grace&news=on&bio=hi&extra=1",
            "http://example.test/api,POST,1",
            "text:hé!",
        ]
    );
    doc.poll(None);
    assert_eq!(messages(&mut doc), ["reader:data:text/plain;base64,aGk="]);
}

#[test]
fn inner_html_follows_html_serialization() {
    let mut doc = empty_doc();
    let out = run(
        &mut doc,
        r#"
        const root = document.getElementById("root");
        root.innerHTML = '<div class="a"></div><br><img src="x.png"><input value="v"><p>t &amp; <b></b></p><svg><circle r="1"></circle></svg>';
        send(root.innerHTML);
        // Serialized markup parses back to the same tree
        const copy = document.createElement("div");
        copy.innerHTML = root.innerHTML;
        send(copy.children.length + ":" + copy.firstElementChild.outerHTML);
        "#,
    );
    assert_eq!(
        out,
        [
            r#"<div class="a"></div><br><img src="x.png"><input value="v"><p>t &amp; <b></b></p><svg><circle r="1" /></svg>"#,
            r#"6:<div class="a"></div>"#,
        ]
    );
}

#[test]
fn form_control_values_before_layout() {
    let mut doc = doc_from_html(
        r#"<html><body>
            <textarea id="t">hello</textarea>
            <input id="c" type="checkbox"><input id="r" type="radio" value="x">
            <select id="s"><option>  First
                option </option><option value="2" selected>Two</option></select>
            <select id="e"><option>Only</option></select>
        </body></html>"#,
    );
    let out = run(
        &mut doc,
        r#"send(["t", "c", "r", "s", "e"].map((id) => document.getElementById(id).value));"#,
    );
    assert_eq!(out, ["hello,on,x,2,Only"]);
}
