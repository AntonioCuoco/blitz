//! Tests for the microtask checkpoint after each callback the engine calls
//! (Iris B4, step 1): the microtasks of one task run before the next task,
//! and those of one listener of a user event before the next listener, while
//! events dispatched by script run all their listeners first.

use std::time::Duration;

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::events::{DomEvent, EventDispatchSource};
use blitz_vibey_script::ScriptDocument;
use keyboard_types::Modifiers;

const PAGE: &str = "<html><body><div id=\"outer\"><button id=\"btn\">go</button></div></body></html>";

fn doc_from_html(html: &str) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// Run `code`, check it threw nothing, and give back its result as text
/// (strings without their quotes)
fn eval(doc: &mut ScriptDocument, code: &str) -> String {
    let result = doc.eval_value(code);
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "unexpected JS errors: {errors:?}");
    let shown = result.unwrap_or_else(|error| panic!("{code} threw {error}"));
    shown.trim_matches('"').to_string()
}

/// Let the timers set by the page fall due, then run them in one poll
fn run_due_timers(doc: &mut ScriptDocument) {
    std::thread::sleep(Duration::from_millis(20));
    doc.poll(None);
}

/// A click from the user agent (the Rust dispatch path) on the node `selector`
fn click(doc: &mut ScriptDocument, selector: &str) {
    let now = doc.clock_now();
    let event = {
        let inner = doc.inner();
        let node_id = inner.query_selector(selector).unwrap().unwrap();
        DomEvent::new(
            node_id,
            inner
                .get_node(node_id)
                .unwrap()
                .synthetic_click_event(Modifiers::empty()),
            EventDispatchSource::UserAgent,
            now,
        )
    };
    doc.dispatch_dom_event(event);
}

#[test]
fn the_microtasks_of_a_timer_run_before_the_next_timer() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => {
             log.push('timer 1');
             Promise.resolve().then(() => log.push('promise 1'));
             queueMicrotask(() => log.push('microtask 1'));
         }, 0);
         setTimeout(() => log.push('timer 2'), 0);",
    );
    run_due_timers(&mut doc);
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "timer 1,promise 1,microtask 1,timer 2"
    );
}

#[test]
fn a_timer_that_throws_still_has_its_microtasks_run_before_the_next_timer() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => {
             Promise.resolve().then(() => log.push('promise 1'));
             throw new Error('timer 1 failed');
         }, 0);
         setTimeout(() => log.push('timer 2'), 0);",
    );
    run_due_timers(&mut doc);
    assert_eq!(doc.take_js_errors().len(), 1);
    assert_eq!(eval(&mut doc, "log.join(',')"), "promise 1,timer 2");
}

#[test]
fn mutation_observers_hear_a_timer_before_the_next_timer() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const target = document.getElementById('outer');
         new MutationObserver(() => log.push('observer')).observe(target, { attributes: true });
         setTimeout(() => { target.setAttribute('data-step', '1'); log.push('timer 1'); }, 0);
         setTimeout(() => log.push('timer 2'), 0);",
    );
    run_due_timers(&mut doc);
    assert_eq!(eval(&mut doc, "log.join(',')"), "timer 1,observer,timer 2");
}

#[test]
fn the_microtasks_of_a_user_click_listener_run_before_the_next_listener() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const btn = document.getElementById('btn');
         btn.addEventListener('click', () => {
             log.push('listener 1');
             Promise.resolve().then(() => log.push('promise 1'));
         });
         btn.addEventListener('click', () => log.push('listener 2'));
         document.getElementById('outer').addEventListener('click', () => {
             log.push('outer');
             Promise.resolve().then(() => log.push('promise outer'));
         });
         window.addEventListener('click', () => log.push('window'));",
    );
    click(&mut doc, "#btn");
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "listener 1,promise 1,listener 2,outer,promise outer,window"
    );
}

#[test]
fn a_click_from_script_runs_every_listener_before_the_microtasks() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const btn = document.getElementById('btn');
         btn.addEventListener('click', () => {
             log.push('listener 1');
             Promise.resolve().then(() => log.push('promise 1'));
         });
         btn.addEventListener('click', () => log.push('listener 2'));
         btn.click();
         log.push('after click()');",
    );
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "listener 1,listener 2,after click(),promise 1"
    );
}

#[test]
fn dispatch_event_from_a_timer_runs_every_listener_before_the_microtasks() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const btn = document.getElementById('btn');
         btn.addEventListener('ping', () => {
             log.push('listener 1');
             Promise.resolve().then(() => log.push('promise 1'));
         });
         btn.addEventListener('ping', () => log.push('listener 2'));
         setTimeout(() => {
             btn.dispatchEvent(new Event('ping'));
             log.push('after dispatchEvent');
         }, 0);",
    );
    run_due_timers(&mut doc);
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "listener 1,listener 2,after dispatchEvent,promise 1"
    );
}

#[test]
fn the_microtasks_of_an_error_listener_run_before_the_next_timer() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         window.addEventListener('error', (event) => {
             event.preventDefault();
             log.push('error listener');
             Promise.resolve().then(() => log.push('promise in listener'));
         });
         setTimeout(() => { throw new Error('timer 1 failed'); }, 0);
         setTimeout(() => log.push('timer 2'), 0);",
    );
    run_due_timers(&mut doc);
    doc.take_js_errors();
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "error listener,promise in listener,timer 2"
    );
}

#[test]
fn microtasks_that_queue_more_microtasks_finish_in_the_same_checkpoint() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => {
             let depth = 0;
             const again = () => { depth += 1; if (depth < 100) queueMicrotask(again); else log.push('depth ' + depth); };
             queueMicrotask(again);
         }, 0);
         setTimeout(() => log.push('timer 2'), 0);",
    );
    run_due_timers(&mut doc);
    assert_eq!(eval(&mut doc, "log.join(',')"), "depth 100,timer 2");
}
