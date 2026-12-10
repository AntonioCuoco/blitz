//! `Worker` and `SharedWorker` (`bootstrap/workers.js`), with scripts from
//! `blob:` URLs (the common way to start a worker without a server).

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<p>x</p>", DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// Run `code`, then let timers run until it sets `window.out`.
fn out(doc: &mut ScriptDocument, code: &str) -> String {
    doc.eval_value(&format!("window.out = undefined; {{ {code} }}")).unwrap_or_else(|e| panic!("{code}: {e}"));
    for _ in 0..400 {
        if doc.eval_value("window.out !== undefined").unwrap() == "true" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        doc.poll(None);
    }
    let value = doc.eval_value("String(window.out)").unwrap();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new(), "{code}");
    value.trim_matches('"').to_string()
}

fn worker(source: &str) -> String {
    format!("const w = new Worker(URL.createObjectURL(new Blob([{source:?}])));")
}

#[test]
fn workers_exchange_messages_in_their_own_scope() {
    let mut d = doc();
    // `onmessage` assigned, structured clones both ways, page-only names hidden.
    assert_eq!(
        out(&mut d, &format!("{} w.onmessage = (e) => {{ out = e.data.join() }}; w.postMessage({{ n: 20 }});",
            worker("onmessage = (e) => postMessage([e.data.n + 1, typeof document, typeof window, self === globalThis, typeof importScripts]);"))),
        "21,undefined,undefined,true,function"
    );
    // A top-level `function onmessage` and `self.addEventListener` both work;
    // `var`s persist between messages.
    assert_eq!(
        out(&mut d, &format!("{} const got = []; w.addEventListener('message', (e) => {{ got.push(e.data); if (got.length === 2) out = got.join() }}); w.postMessage('a'); w.postMessage('b');",
            worker("var count = 0; function onmessage(e) { count++; self.postMessage(e.data + count) }"))),
        "a1,b2"
    );
    assert_eq!(
        out(&mut d, &format!("{} w.onmessage = (e) => {{ out = e.data }}; w.postMessage(5);",
            worker("self.addEventListener('message', (e) => setTimeout(() => postMessage(e.data * 2), 1));"))),
        "10"
    );
}

#[test]
fn worker_errors_and_terminate() {
    let mut d = doc();
    // An exception in the worker is an `error` event at the Worker object.
    assert_eq!(
        out(&mut d, &format!("{} w.onerror = (e) => {{ e.preventDefault(); out = e.message }}; w.postMessage(1);",
            worker("onmessage = () => { throw new Error('rotto') }"))),
        "Uncaught Error: rotto"
    );
    // After terminate() nothing more arrives.
    assert_eq!(
        out(&mut d, &format!("{} let n = 0; w.onmessage = () => n++; w.postMessage(1); w.terminate(); w.postMessage(2); setTimeout(() => {{ out = n }}, 20);",
            worker("onmessage = (e) => postMessage(e.data)"))),
        "0"
    );
    // Cross-origin scripts are refused.
    assert_eq!(out(&mut d, "try { new Worker('https://altro.example/w.js') } catch (e) { out = e.name }"), "SecurityError");
}

#[test]
fn shared_workers_connect_ports() {
    let mut d = doc();
    assert_eq!(
        out(&mut d, "const url = URL.createObjectURL(new Blob([\"let clients = 0; onconnect = (e) => { clients++; const port = e.ports[0]; port.onmessage = (m) => port.postMessage(m.data + ':' + clients) }\"])); \
                     const a = new SharedWorker(url), b = new SharedWorker(url); const got = []; \
                     for (const s of [a, b]) { s.port.onmessage = (e) => { got.push(e.data); if (got.length === 2) out = got.sort().join() }; s.port.start(); } \
                     setTimeout(() => { a.port.postMessage('a'); b.port.postMessage('b') }, 5);"),
        "a:2,b:2"
    );
}
