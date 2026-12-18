//! Tests for the microtask checkpoint after each callback the engine calls
//! (Iris B4, step 1): the microtasks of one task run before the next task,
//! and those of one listener of a user event before the next listener, while
//! events dispatched by script run all their listeners first.
//!
//! And for the mutation observer microtask (Iris B4, step 2): it is queued
//! with the promise jobs at the first mutation, so observers hear about a
//! mutation in order with the promises queued before and after it.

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

/// Run `code` in a timer, as a task of its own, and give back `log`
fn run_in_a_task(doc: &mut ScriptDocument, code: &str) -> String {
    eval(doc, &format!("globalThis.log = []; setTimeout(() => {{ {code} }}, 0);"));
    run_due_timers(doc);
    eval(doc, "log.join(',')")
}

#[test]
fn the_observer_runs_where_the_first_mutation_queued_it() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         new MutationObserver(() => log.push('observer')).observe(node, { attributes: true });
         Promise.resolve().then(() => log.push('promise 1'));
         node.setAttribute('data-a', '1');
         queueMicrotask(() => log.push('microtask 2'));
         Promise.resolve().then(() => log.push('promise 3'));",
    );
    assert_eq!(log, "promise 1,observer,microtask 2,promise 3");
}

#[test]
fn two_mutations_give_one_observer_call_at_the_first() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         new MutationObserver((records) => log.push('observer with ' + records.length)).observe(node, { attributes: true });
         node.setAttribute('data-a', '1');
         Promise.resolve().then(() => log.push('promise'));
         node.setAttribute('data-b', '2');",
    );
    assert_eq!(log, "observer with 2,promise");
}

#[test]
fn promises_of_the_observer_queue_after_those_already_queued() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         new MutationObserver(() => {
             log.push('observer');
             Promise.resolve().then(() => log.push('promise of the observer'));
         }).observe(node, { attributes: true });
         node.setAttribute('data-a', '1');
         Promise.resolve().then(() => {
             log.push('promise 1');
             Promise.resolve().then(() => log.push('nested promise 1'));
         });",
    );
    assert_eq!(log, "observer,promise 1,promise of the observer,nested promise 1");
}

#[test]
fn a_mutation_in_a_promise_queues_the_observer_after_the_promises_already_queued() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         new MutationObserver(() => log.push('observer')).observe(node, { childList: true });
         Promise.resolve().then(() => { log.push('promise 1'); node.append(document.createElement('span')); });
         Promise.resolve().then(() => log.push('promise 2'));",
    );
    assert_eq!(log, "promise 1,promise 2,observer");
}

#[test]
fn a_mutation_made_by_the_last_microtask_still_reaches_the_observer() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         new MutationObserver(() => log.push('observer')).observe(node, { attributes: true });
         Promise.resolve().then(() => { node.setAttribute('data-a', '1'); log.push('promise'); });
         setTimeout(() => log.push('next task'), 0);",
    );
    // The second timer was set from the first, so it is not due yet
    run_due_timers(&mut doc);
    assert_eq!(log, "promise,observer");
    assert_eq!(eval(&mut doc, "log.join(',')"), "promise,observer,next task");
}

#[test]
fn the_click_bossfight_matches_the_standard() {
    // Jake Archibald's "Tasks, microtasks, queues and schedules", also WPT's
    // task_microtask_ordering: el.click() from script
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const outer = document.getElementById('outer');
         const inner = document.getElementById('btn');
         new MutationObserver(() => log.push('mutate')).observe(outer, { attributes: true });
         const listener = () => {
             log.push('click');
             Promise.resolve().then(() => log.push('promise'));
             outer.setAttribute('data-random', String(Math.random()));
         };
         inner.addEventListener('click', listener);
         outer.addEventListener('click', listener);
         inner.click();
         log.push('done');",
    );
    assert_eq!(log, "click,click,done,promise,mutate,promise");
}

#[test]
fn the_user_click_bossfight_matches_the_standard() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const outer = document.getElementById('outer');
         const inner = document.getElementById('btn');
         new MutationObserver(() => log.push('mutate')).observe(outer, { attributes: true });
         const listener = () => {
             log.push('click');
             Promise.resolve().then(() => log.push('promise'));
             outer.setAttribute('data-random', String(Math.random()));
         };
         inner.addEventListener('click', listener);
         outer.addEventListener('click', listener);",
    );
    click(&mut doc, "#btn");
    assert_eq!(
        eval(&mut doc, "log.join(',')"),
        "click,promise,mutate,click,promise,mutate"
    );
}

#[test]
fn an_observer_that_keeps_mutating_what_it_observes_does_not_hang() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         let calls = 0;
         new MutationObserver(() => { calls += 1; node.setAttribute('data-n', String(calls)); }).observe(node, { attributes: true });
         node.setAttribute('data-n', '0');
         setTimeout(() => log.push('calls ' + (calls > 1 ? 'many' : calls)), 0);",
    );
    assert_eq!(log, "");
    run_due_timers(&mut doc);
    assert_eq!(eval(&mut doc, "log.join(',')"), "calls many");
}

#[test]
fn an_observer_that_throws_does_not_drop_the_other_microtasks() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         setTimeout(() => {
             const node = document.getElementById('outer');
             new MutationObserver(() => { log.push('observer'); throw new Error('observer failed'); }).observe(node, { attributes: true });
             node.setAttribute('data-a', '1');
             Promise.resolve().then(() => log.push('promise'));
         }, 0);",
    );
    run_due_timers(&mut doc);
    let errors = doc.take_js_errors();
    assert!(errors.iter().any(|e| e.contains("observer failed")), "{errors:?}");
    assert_eq!(eval(&mut doc, "log.join(',')"), "observer,promise");
}

#[test]
fn mutations_without_observers_change_nothing_in_the_order() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         node.setAttribute('data-a', '1');
         Promise.resolve().then(() => { log.push('promise 1'); node.setAttribute('data-b', '2'); });
         queueMicrotask(() => log.push('microtask 2'));",
    );
    assert_eq!(log, "promise 1,microtask 2");
}

#[test]
fn a_mutation_no_observer_wants_queues_nothing() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.createElement('div');
         document.body.append(node);
         new MutationObserver(() => log.push('observer')).observe(node, { attributes: true });
         Promise.resolve().then(() => log.push('promise 1'));
         node.setAttribute('data-a', '1');
         queueMicrotask(() => log.push('microtask 2'));",
    );
    assert_eq!(log, "promise 1,observer,microtask 2");
}

#[test]
fn take_records_sees_the_mutations_made_so_far() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const node = document.getElementById('outer');
         const observer = new MutationObserver(() => log.push('observer'));
         observer.observe(node, { attributes: true });
         node.setAttribute('data-a', '1');
         node.setAttribute('data-b', '2');
         const records = observer.takeRecords();
         log.push(records.length + ' ' + records.map((r) => r.attributeName).join(' '));
         Promise.resolve().then(() => log.push('promise'));",
    );
    // The records were taken, so the observer has nothing left to hear
    assert_eq!(log, "2 data-a data-b,promise");
}

#[test]
fn records_made_by_one_observer_reach_the_next_in_the_same_microtask() {
    let mut doc = doc_from_html(PAGE);
    let log = run_in_a_task(
        &mut doc,
        "const outer = document.getElementById('outer');
         const btn = document.getElementById('btn');
         new MutationObserver(() => { log.push('first'); btn.setAttribute('data-b', '1'); }).observe(outer, { attributes: true });
         new MutationObserver((records) => log.push('second with ' + records.map((r) => r.attributeName).join(' '))).observe(btn, { attributes: true });
         outer.setAttribute('data-a', '1');
         btn.setAttribute('data-a', '1');",
    );
    assert_eq!(log, "first,second with data-a data-b");
}
