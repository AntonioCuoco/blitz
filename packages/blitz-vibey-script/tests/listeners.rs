//! Tests for node listeners kept inside the node's wrapper (Iris B3, step 3):
//! delivery must behave exactly as before, and the listeners must survive the
//! garbage collector now that they are no longer roots of their own.

use blitz_dom::{Document, DocumentConfig};
use blitz_traits::events::{DomEvent, EventDispatchSource};
use blitz_vibey_script::ScriptDocument;
use keyboard_types::Modifiers;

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

const PAGE: &str = "<html><body><div id=\"outer\"><button id=\"btn\">go</button></div></body></html>";

#[test]
fn listeners_run_in_registration_order_then_the_handler() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const btn = document.getElementById('btn');
         btn.onclick = () => log.push('handler');
         btn.addEventListener('click', () => log.push('first'));
         btn.addEventListener('click', () => log.push('second'));
         document.getElementById('outer').addEventListener('click', () => log.push('outer'));",
    );
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "log.join(',')"), "first,second,handler,outer");
}

#[test]
fn a_once_listener_runs_a_single_time() {
    let mut doc = doc_from_html(PAGE);
    let listening_before = doc.memory_counts().nodes_with_listeners;
    eval(
        &mut doc,
        "globalThis.count = 0;
         document.getElementById('btn').addEventListener('click', () => count++, { once: true });",
    );
    click(&mut doc, "#btn");
    click(&mut doc, "#btn");
    eval(&mut doc, "document.getElementById('btn').dispatchEvent(new Event('click'))");
    assert_eq!(eval(&mut doc, "count"), "1");
    assert_eq!(doc.memory_counts().nodes_with_listeners, listening_before);
}

#[test]
fn capture_tells_listeners_apart_when_adding_and_removing() {
    let mut doc = doc_from_html(PAGE);
    let listening_before = doc.memory_counts().nodes_with_listeners;
    eval(
        &mut doc,
        "globalThis.count = 0;
         globalThis.btn = document.getElementById('btn');
         globalThis.listener = () => count++;
         btn.addEventListener('click', listener);
         btn.addEventListener('click', listener);
         btn.addEventListener('click', listener, true);
         btn.addEventListener('click', listener, { capture: true });",
    );
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "count"), "2", "one listener per capture flag");
    eval(&mut doc, "btn.removeEventListener('click', listener, { capture: true })");
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "count"), "3");
    eval(&mut doc, "btn.removeEventListener('click', listener)");
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "count"), "3");
    assert_eq!(doc.memory_counts().nodes_with_listeners, listening_before);
}

#[test]
fn a_listener_can_remove_itself_and_add_others_during_dispatch() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const btn = document.getElementById('btn');
         const late = () => log.push('late');
         const self = () => {
             log.push('self');
             btn.removeEventListener('click', self);
             btn.addEventListener('click', late);
         };
         btn.addEventListener('click', self);",
    );
    click(&mut doc, "#btn");
    // A listener added during the dispatch waits for the next one
    assert_eq!(eval(&mut doc, "log.join(',')"), "self");
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "log.join(',')"), "self,late");
}

#[test]
fn stop_immediate_propagation_skips_the_remaining_listeners() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.log = [];
         const btn = document.getElementById('btn');
         btn.addEventListener('click', e => { log.push('a'); e.stopImmediatePropagation(); });
         btn.addEventListener('click', () => log.push('b'));
         document.getElementById('outer').addEventListener('click', () => log.push('outer'));",
    );
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "log.join(',')"), "a");
}

#[test]
fn listeners_survive_the_garbage_collector_without_script_references() {
    let mut doc = doc_from_html(PAGE);
    // No variable keeps the wrapper or the closure: only the wrapper cache does
    eval(
        &mut doc,
        "globalThis.count = 0;
         document.getElementById('btn').addEventListener('click', () => count++);",
    );
    boa_gc::force_collect();
    click(&mut doc, "#btn");
    boa_gc::force_collect();
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "count"), "2");
}

#[test]
fn a_detached_node_keeps_its_listeners_when_put_back() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.count = 0;
         globalThis.kept = document.getElementById('btn');
         kept.addEventListener('click', () => count++);
         kept.remove();",
    );
    doc.free_detached_nodes();
    boa_gc::force_collect();
    eval(&mut doc, "document.getElementById('outer').appendChild(kept)");
    click(&mut doc, "#btn");
    assert_eq!(eval(&mut doc, "count"), "1");
}

#[test]
fn a_listener_on_something_that_is_not_a_node_is_refused() {
    let mut doc = doc_from_html(PAGE);
    let result = doc.eval_value(
        "try { Node.prototype.addEventListener.call({}, 'click', () => {}); 'accepted' }
         catch (error) { error instanceof TypeError ? 'refused' : 'other' }",
    );
    assert_eq!(result.unwrap().trim_matches('"'), "refused");
    // The style object of a node carries the node id, but is not the node
    let result = doc.eval_value(
        "try { Node.prototype.addEventListener.call(document.body.style, 'click', () => {}); 'accepted' }
         catch (error) { error instanceof TypeError ? 'refused' : 'other' }",
    );
    assert_eq!(result.unwrap().trim_matches('"'), "refused");
    let result = doc.eval_value(
        "try { Node.prototype.removeEventListener.call(42, 'click', () => {}); 'accepted' }
         catch (error) { error instanceof TypeError ? 'refused' : 'other' }",
    );
    assert_eq!(result.unwrap().trim_matches('"'), "refused");
}

#[test]
fn hostile_listener_arguments_are_ignored() {
    let mut doc = doc_from_html(PAGE);
    let listening_before = doc.memory_counts().nodes_with_listeners;
    eval(
        &mut doc,
        "const btn = document.getElementById('btn');
         btn.addEventListener('click', null);
         btn.addEventListener('click', {});
         btn.addEventListener('click', 'alert(1)');
         btn.removeEventListener('click', () => {});
         btn.removeEventListener('never-added', null);",
    );
    click(&mut doc, "#btn");
    assert_eq!(doc.memory_counts().nodes_with_listeners, listening_before);
}
