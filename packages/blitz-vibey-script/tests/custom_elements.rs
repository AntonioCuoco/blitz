//! Tests for custom elements (`customElements`, lifecycle callbacks) and the
//! shadow DOM approximation.

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc_from_html(html: &str) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// Evaluate `code` (which reports with `send(value)`) and return what was
/// sent, including from callbacks run as microtasks. Fails on uncaught errors.
fn run(doc: &mut ScriptDocument, code: &str) -> Vec<String> {
    doc.eval(&format!(
        "(() => {{ const send = (v) => __blitz_send_message(String(v)); globalThis.send = send; {code} }})()"
    ));
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

const COUNTER: &str = r#"
    class XCounter extends HTMLElement {
        static observedAttributes = ["count"];
        constructor() {
            super();
            this.clicks = 0;
            send("constructed " + this.isConnected);
        }
        connectedCallback() { send("connected " + this.id); }
        disconnectedCallback() { send("disconnected " + this.id); }
        attributeChangedCallback(name, oldValue, newValue) {
            send(`changed ${name} ${oldValue} ${newValue}`);
        }
        increment() { return ++this.clicks; }
    }
    globalThis.XCounter = XCounter;
"#;

#[test]
fn define_upgrades_existing_elements() {
    let mut doc = doc_from_html(r#"<x-counter id="a" count="2"></x-counter><x-counter id="b"></x-counter>"#);
    let sent = run(
        &mut doc,
        &format!(
            r#"{COUNTER}
            const before = document.getElementById("a");
            send(typeof before.increment);
            customElements.define("x-counter", XCounter);
            const a = document.getElementById("a");
            send([a === before, a instanceof XCounter, a instanceof HTMLElement, a.increment(), a.tagName].join(" "));
            send(customElements.get("x-counter") === XCounter);
            send(customElements.getName(XCounter));
            "#
        ),
    );
    assert_eq!(
        sent,
        [
            "undefined",
            "constructed true",
            "changed count null 2",
            "connected a",
            "constructed true",
            "connected b",
            "true true true 1 X-COUNTER",
            "true",
            "x-counter",
        ]
    );
}

#[test]
fn lifecycle_callbacks_follow_the_dom() {
    let mut doc = doc_from_html("<div id=root></div>");
    run(&mut doc, &format!("{COUNTER} customElements.define('x-counter', XCounter);"));

    let sent = run(
        &mut doc,
        r#"
        const el = document.createElement("x-counter");
        el.id = "c";
        send("created " + (el instanceof XCounter));
        document.getElementById("root").appendChild(el);
        "#,
    );
    assert_eq!(sent, ["constructed false", "created true", "connected c"]);

    let sent = run(&mut doc, r#"document.getElementById("c").setAttribute("count", "5");"#);
    assert_eq!(sent, ["changed count null 5"]);
    let sent = run(
        &mut doc,
        r#"
        const el = document.getElementById("c");
        el.setAttribute("count", "6");
        el.setAttribute("other", "x");
        "#,
    );
    assert_eq!(sent, ["changed count 5 6"]);

    let sent = run(&mut doc, r#"document.getElementById("c").remove();"#);
    assert_eq!(sent, ["disconnected c"]);

    let sent = run(
        &mut doc,
        r#"
        document.getElementById("root").innerHTML = '<p><x-counter id="d"></x-counter></p>';
        const direct = new XCounter();
        direct.id = "e";
        send(direct.localName + " " + direct.increment());
        document.body.append(direct);
        "#,
    );
    assert_eq!(
        sent,
        ["constructed false", "x-counter 1", "constructed true", "connected d", "connected e"]
    );
}

#[test]
fn define_upgrades_elements_whose_name_is_not_a_valid_selector() {
    // "x-1.5" is a valid custom element name, but not a valid selector
    let mut doc = doc_from_html(r#"<div id="host"></div>"#);
    let sent = run(
        &mut doc,
        r#"
        const waiting = document.createElement("x-1.5");
        document.getElementById("host").appendChild(waiting);
        customElements.define("x-1.5", class extends HTMLElement {
            connectedCallback() { send("connected"); }
        });
        send(customElements.get("x-1.5") !== undefined);
        "#,
    );
    assert_eq!(sent, ["connected", "true"]);
}

#[test]
fn registry_validation_and_when_defined() {
    let mut doc = doc_from_html("<div></div>");
    let sent = run(
        &mut doc,
        r#"
        customElements.whenDefined("late-el").then((c) => send("defined " + c.name));
        for (const name of ["nohyphen", "Upper-case", "font-face"]) {
            try { customElements.define(name, class extends HTMLElement {}); } catch (e) { send(e.name); }
        }
        class LateEl extends HTMLElement {}
        customElements.define("late-el", LateEl);
        try { customElements.define("late-el", class extends HTMLElement {}); } catch (e) { send(e.name); }
        try { customElements.define("other-el", LateEl); } catch (e) { send(e.name); }
        try { new (class Unregistered extends HTMLElement {})(); } catch (e) { send(e.name); }
        send(customElements.get("missing-el"));
        "#,
    );
    assert_eq!(
        sent,
        [
            "SyntaxError",
            "SyntaxError",
            "SyntaxError",
            "NotSupportedError",
            "NotSupportedError",
            "TypeError",
            "undefined",
            "defined LateEl",
        ]
    );
}

#[test]
fn constructor_errors_are_reported_and_leave_the_element() {
    let mut doc = doc_from_html("<bad-el id=b></bad-el>");
    doc.eval(
        r#"
        customElements.define("bad-el", class extends HTMLElement {
            constructor() { super(); throw new Error("boom"); }
        });
        "#,
    );
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("boom"), "{errors:?}");
    let sent = run(&mut doc, "send(document.getElementById('b').localName);");
    assert_eq!(sent, ["bad-el"]);
}

#[test]
fn walking_up_through_slots_reaches_the_document() {
    // The walk of the IntersectionObserver polyfill (`containsDeep`), which
    // spun forever on reddit.com when the shadow root was assigned to a slot
    // of its own tree
    let mut doc = doc_from_html(r#"<div id="host"><p id="light"><span id="inner"></span></p></div>"#);
    let sent = run(
        &mut doc,
        r#"
        const host = document.getElementById("host");
        const root = host.attachShadow({ mode: "open" });
        root.innerHTML = "<section><slot></slot></section>";
        const parentOf = (node) => {
            let parent = node.parentNode;
            if (parent && parent.assignedSlot) parent = parent.assignedSlot.parentNode;
            return parent && parent.nodeType === 11 && parent.host ? parent.host : parent;
        };
        let node = document.getElementById("inner");
        let steps = 0;
        while (node && node !== document && steps < 100) { node = parentOf(node); steps++; }
        send(node === document);
        send(root.assignedSlot);
        send(document.getElementById("light").assignedSlot === root.querySelector("slot"));
        "#,
    );
    assert_eq!(sent, ["true", "null", "true"]);
}

#[test]
fn shadow_roots_render_their_content() {
    let mut doc = doc_from_html(r#"<x-card id="card"><span slot="title">Light</span>text</x-card><div id="plain"></div>"#);
    let sent = run(
        &mut doc,
        r##"
        customElements.define("x-card", class extends HTMLElement {
            constructor() {
                super();
                const root = this.attachShadow({ mode: "open" });
                root.innerHTML = `<style>:host { color: red } :host(.big) h2 { font-size: 30px } ::slotted(span) { color: blue }</style>
                    <h2 id="heading"><slot name="title">Fallback</slot></h2><slot></slot>`;
            }
        });
        const card = document.getElementById("card");
        const root = card.shadowRoot;
        send([root instanceof ShadowRoot, root.host === card, root.mode].join(" "));
        send(root.querySelector("#heading").textContent);
        const [named, unnamed] = root.querySelectorAll("slot");
        send(named.assignedNodes().map((n) => n.textContent).join(","));
        send(unnamed.assignedNodes().map((n) => n.textContent).join(","));
        send(card.querySelector("span").assignedSlot === named);
        try { card.attachShadow({ mode: "open" }); } catch (e) { send(e.name); }
        const closed = document.getElementById("plain").attachShadow({ mode: "closed" });
        send(document.getElementById("plain").shadowRoot + " " + (closed.host.id));
        try { document.createElement("input").attachShadow({ mode: "open" }); } catch (e) { send(e.name); }
        "##,
    );
    assert_eq!(
        sent,
        [
            "true true open",
            "Fallback",
            "Light",
            "text",
            "true",
            "NotSupportedError",
            "null plain",
            "NotSupportedError",
        ]
    );
    // `:host` and `::slotted` were rewritten to match the host
    let sent = run(
        &mut doc,
        "send(document.getElementById('card').shadowRoot.querySelector('style').textContent);",
    );
    assert_eq!(
        sent,
        ["x-card { color: red } x-card.big h2 { font-size: 30px } x-card span { color: blue }"]
    );
}
