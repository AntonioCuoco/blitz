//! Stopping the running script from another thread without losing the page
//! (Iris B7, step 1).

use std::time::{Duration, Instant};

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::{InterruptedAt, ScriptDocument};

/// How long the scripts of these tests run before they are interrupted: time
/// for whatever comes before the endless part.
const BEFORE_INTERRUPTING: Duration = Duration::from_millis(150);
/// An endless script that is still running after this was not stopped.
const GIVE_UP_AFTER: Duration = Duration::from_secs(60);

const PAGE_URL: &str = "https://example.com/page.html";

fn doc_from_html(html: &str) -> ScriptDocument {
    let config = DocumentConfig { base_url: Some(PAGE_URL.to_string()), ..Default::default() };
    ScriptDocument::from_html(html, config)
}

fn doc() -> ScriptDocument {
    doc_from_html("<p id=p>text</p>")
}

/// Do `run`, which ends in a script that never does, and interrupt that
/// script from another thread. Checks that exactly one script was
/// interrupted, and that the console got no error from it.
fn interrupting(doc: &mut ScriptDocument, run: impl FnOnce(&mut ScriptDocument)) -> Option<InterruptedAt> {
    let handle = doc.interrupt_handle();
    let interrupter = std::thread::spawn(move || {
        std::thread::sleep(BEFORE_INTERRUPTING);
        let started = Instant::now();
        while !handle.interrupt() {
            assert!(started.elapsed() < GIVE_UP_AFTER, "no script to interrupt");
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    run(doc);
    interrupter.join().unwrap();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    let mut interruptions = doc.take_interruptions();
    assert_eq!(interruptions.len(), 1, "{interruptions:?}");
    interruptions.remove(0).at
}

/// The value of `code`, as text; it must not throw
fn value(doc: &mut ScriptDocument, code: &str) -> String {
    let shown = doc.eval_value(code).unwrap_or_else(|error| panic!("{code} threw {error}"));
    shown.trim_matches('"').to_string()
}

#[test]
fn an_interrupted_loop_leaves_the_page_working() {
    let mut doc = doc();
    let at = interrupting(&mut doc, |doc| {
        doc.eval("var ticked = false; setTimeout(() => { ticked = true }, 0);\nwhile (true) {}");
    });
    assert_eq!(at.map(|at| at.line), Some(2));

    // The timer set before still fires, and new scripts run
    std::thread::sleep(Duration::from_millis(20));
    doc.poll(None);
    assert_eq!(value(&mut doc, "ticked"), "true");
    assert_eq!(value(&mut doc, "let s = 0; for (let i = 0; i < 1000; i++) s += i; s"), "499500");
    assert_eq!(doc.take_interruptions(), Vec::new());
}

#[test]
fn the_script_does_not_see_the_interruption() {
    let mut doc = doc();
    doc.eval("var seen = []; window.onerror = () => { seen.push('onerror') }; \
              window.addEventListener('error', () => seen.push('error event'))");
    interrupting(&mut doc, |doc| {
        doc.eval(
            "try { try { while (true) {} } catch (e) { seen.push('catch') } finally { seen.push('finally') } } \
             catch (e) { seen.push('outer catch') } seen.push('after')",
        );
    });
    assert_eq!(value(&mut doc, "seen.length"), "0");
}

/// Endless work without a loop of its own, or inside native functions that
/// call back into JavaScript.
#[test]
fn every_kind_of_endless_script_stops() {
    let endless = [
        ("calls only", "function f(n) { if (n) { f(n - 1); f(n - 1) } } f(200)"),
        ("array callback", "[1].forEach(() => { for (;;); })"),
        ("sort callback", "[2, 1].sort(() => { do {} while (true) })"),
        ("getter", "({ get x() { while (true) {} } }).x"),
        ("to string", "String({ toString() { while (true) {} } })"),
        ("generator", "function* g() { while (true) yield 1 } for (const x of g()) {}"),
        ("inside a generator", "function* g() { while (true) {} } g().next()"),
        ("async function", "(async () => { while (true) {} })()"),
        ("after an await", "(async () => { await 0; while (true) {} })()"),
        ("endless awaits", "(async () => { while (true) await 0 })()"),
        ("promise chain", "function f() { Promise.resolve().then(f) } f()"),
        ("promise constructor", "new Promise(() => { while (true) {} })"),
        ("then callback", "Promise.resolve().then(() => { while (true) {} })"),
        ("thenable", "Promise.resolve({ then() { while (true) {} } })"),
        ("for of", "for (const x of { [Symbol.iterator]: () => ({ next: () => ({ value: 1, done: false }) }) }) {}"),
        // Neither a loop nor a JavaScript function: only native ones
        ("native iterator", "var self = Object.prototype.valueOf; new Set({ value: 1, next: self, [Symbol.iterator]: self })"),
        ("proxy", "new Proxy({}, { get() { while (true) {} } }).x"),
        ("replace callback", "'a'.replace(/a/, () => { while (true) {} })"),
        ("json reviver", "JSON.parse('[1]', () => { while (true) {} })"),
        ("eval", "eval('while (true) {}')"),
        ("constructor", "class A { constructor() { while (true) {} } } class B extends A {} new B()"),
        ("mutation observer", "new MutationObserver(() => { while (true) {} }).observe(p, { attributes: true }); p.title = 'x'"),
    ];
    // A few at a time: each has a document of its own
    std::thread::scope(|scope| {
        for some in endless.chunks(endless.len().div_ceil(4)) {
            scope.spawn(move || some.iter().for_each(|(name, code)| check_endless_script_stops(name, code)));
        }
    });
}

fn check_endless_script_stops(name: &str, code: &str) {
    let mut doc = doc();
    let started = Instant::now();
    interrupting(&mut doc, |doc| doc.eval(code));
    println!("{name}: stopped after {:?}", started.elapsed());
    assert_eq!(value(&mut doc, "[3, 1, 2].sort((a, b) => a - b).join()"), "1,2,3", "{name}");
    // Microtasks still run
    doc.eval("var v = 0; (async () => { v = await 7 })()");
    assert_eq!(value(&mut doc, "v"), "7", "{name}");
}

/// The error of an interrupted listener is caught by the engine, which calls
/// it: the script that dispatched the event must stop as well.
#[test]
fn the_script_below_an_interrupted_listener_stops_too() {
    let mut doc = doc();
    doc.eval("var reached = []; p.addEventListener('ping', () => { while (true) {} }); \
              p.addEventListener('ping', () => reached.push('second listener'))");
    interrupting(&mut doc, |doc| {
        doc.eval("p.dispatchEvent(new Event('ping')); (() => reached.push('dispatcher'))()");
    });
    assert_eq!(value(&mut doc, "reached.length"), "0");
}

#[test]
fn a_generator_interrupted_halfway_can_be_used_again_without_stopping_the_engine() {
    let mut doc = doc();
    doc.eval("var turns = 0; function* g() { yield 1; while (true) turns++ } var it = g(); it.next()");
    interrupting(&mut doc, |doc| doc.eval("it.next()"));
    // Whatever it answers, the engine is still there
    let _ = doc.eval_value("it.next()");
    let _ = doc.eval_value("it.return(1)");
    doc.take_js_errors();
    assert_eq!(value(&mut doc, "turns > 0"), "true");
}

#[test]
fn a_script_interrupted_while_loading_does_not_stop_the_others() {
    let mut doc = doc_from_html(
        "<script>var ran = ['first']; addEventListener('load', () => ran.push('load'));</script>\n\
         <script>\n  while (true) {}\n</script>\n\
         <script>ran.push('third')</script>",
    );
    let at = interrupting(&mut doc, ScriptDocument::execute_scripts);
    let at = at.expect("where the script was");
    assert_eq!((at.url.as_str(), at.line), (PAGE_URL, 3));
    doc.poll(None);
    assert_eq!(value(&mut doc, "ran.join()"), "first,third,load");
}

#[test]
fn an_interrupted_module_does_not_stop_the_page() {
    let mut doc = doc_from_html(
        "<script type=module>while (true) {}</script><script type=module>globalThis.second = true</script>",
    );
    interrupting(&mut doc, ScriptDocument::execute_scripts);
    assert_eq!(value(&mut doc, "second"), "true");
}

#[test]
fn an_interrupted_timer_does_not_stop_the_next_ones() {
    let mut doc = doc();
    doc.eval("var ran = 0; setTimeout(() => { while (true) {} }, 0); setTimeout('while (true) {}', 0); \
              setTimeout(() => { ran++ }, 0)");
    std::thread::sleep(Duration::from_millis(20));
    let handle = doc.interrupt_handle();
    let interrupter = std::thread::spawn(move || {
        for _ in 0..2 {
            std::thread::sleep(BEFORE_INTERRUPTING);
            assert!(handle.interrupt());
        }
    });
    doc.poll(None);
    interrupter.join().unwrap();
    assert_eq!(doc.take_interruptions().len(), 2);
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(value(&mut doc, "ran"), "1");
}

#[test]
fn an_interrupted_interval_comes_back() {
    let mut doc = doc();
    doc.eval("var turns = 0; setInterval(() => { turns++; while (turns === 1) {} }, 1)");
    std::thread::sleep(Duration::from_millis(20));
    interrupting(&mut doc, |doc| {
        doc.poll(None);
    });
    std::thread::sleep(Duration::from_millis(20));
    doc.poll(None);
    assert_eq!(value(&mut doc, "turns"), "2");
}

#[test]
fn an_interrupted_animation_frame_does_not_stop_the_other_callbacks() {
    let mut doc = doc();
    doc.eval("var ran = 0; requestAnimationFrame(() => { while (true) {} }); requestAnimationFrame(() => { ran++ })");
    interrupting(&mut doc, |doc| {
        doc.update_the_rendering();
    });
    assert_eq!(value(&mut doc, "ran"), "1");
}

#[test]
fn an_interruption_while_nothing_runs_does_not_touch_the_next_script() {
    let mut doc = doc();
    let handle = doc.interrupt_handle();
    assert!(!handle.interrupt());
    assert_eq!(value(&mut doc, "let s = 0; for (let i = 0; i < 1000; i++) s++; s"), "1000");
    assert_eq!(doc.take_interruptions(), Vec::new());
    // Nor after the document is gone
    drop(doc);
    assert!(!handle.interrupt());
}

#[test]
fn a_custom_element_interrupted_in_its_constructor_is_not_returned_by_the_next_one() {
    let mut doc = doc_from_html("<x-slow id=slow></x-slow>");
    interrupting(&mut doc, |doc| {
        doc.eval(
            "class Slow extends HTMLElement { constructor() { while (true) {} super() } } \
             customElements.define('x-slow', Slow)",
        );
    });
    doc.eval("class Quick extends HTMLElement {} customElements.define('x-quick', Quick); var made = new Quick()");
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(value(&mut doc, "made.localName + ' ' + (made === slow)"), "x-quick false");
}

#[test]
fn a_time_limit_interrupts_only_scripts_that_take_longer() {
    let mut doc = doc();
    doc.stop_scripts_running_longer_than(Duration::from_millis(300)).unwrap();
    let start = Instant::now();
    doc.eval("while (true) {}");
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(300), "stopped after {took:?}");
    assert!(took < GIVE_UP_AFTER, "stopped after {took:?}");
    assert_eq!(doc.take_interruptions().len(), 1);
    assert_eq!(value(&mut doc, "1 + 1"), "2");
    assert_eq!(doc.take_interruptions(), Vec::new());
}
