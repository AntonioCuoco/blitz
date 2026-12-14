//! Tests for `ScriptDocument::memory_counts` (Iris B3, step 0)

use blitz_dom::DocumentConfig;
use blitz_vibey_script::{MemoryCounts, ScriptDocument};

fn doc_from_html(html: &str) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html(html, DocumentConfig::default());
    doc.execute_scripts();
    doc
}

fn counts_after(doc: &mut ScriptDocument, code: &str) -> MemoryCounts {
    doc.eval(code);
    let errors = doc.take_js_errors();
    assert!(errors.is_empty(), "unexpected JS errors: {errors:?}");
    doc.memory_counts()
}

const PAGE: &str = "<html><body><div id=\"root\"></div></body></html>";

#[test]
fn every_node_is_counted_once() {
    let doc = doc_from_html(PAGE);
    let counts = doc.memory_counts();
    assert_eq!(
        counts.live_nodes,
        counts.attached_nodes + counts.detached_nodes + counts.layout_blocks
    );
    assert!(counts.attached_nodes >= 4, "html, head, body, div: {counts:?}");
}

#[test]
fn an_inserted_node_is_attached() {
    let mut doc = doc_from_html(PAGE);
    let before = doc.memory_counts();
    let after = counts_after(
        &mut doc,
        "document.getElementById('root').appendChild(document.createElement('p'));",
    );
    assert_eq!(after.attached_nodes, before.attached_nodes + 1);
    assert_eq!(after.detached_nodes, before.detached_nodes);
}

#[test]
fn a_removed_node_held_by_script_is_detached() {
    let mut doc = doc_from_html(PAGE);
    let before = doc.memory_counts();
    let after = counts_after(
        &mut doc,
        "globalThis.kept = document.createElement('p');
         document.getElementById('root').appendChild(kept);
         kept.remove();",
    );
    assert_eq!(after.attached_nodes, before.attached_nodes);
    assert_eq!(after.detached_nodes, before.detached_nodes + 1);
}

#[test]
fn wrappers_and_listeners_are_counted() {
    let mut doc = doc_from_html(PAGE);
    let before = doc.memory_counts();
    let after = counts_after(
        &mut doc,
        "const root = document.getElementById('root');
         root.addEventListener('click', () => {});",
    );
    assert!(after.node_wrappers > before.node_wrappers);
    assert_eq!(after.nodes_with_listeners, before.nodes_with_listeners + 1);
}

#[test]
fn a_drawn_canvas_is_counted() {
    let mut doc = doc_from_html(PAGE);
    let before = doc.memory_counts();
    let after = counts_after(
        &mut doc,
        "const canvas = document.createElement('canvas');
         document.body.appendChild(canvas);
         canvas.getContext('2d').fillRect(0, 0, 10, 10);",
    );
    assert_eq!(after.canvases, before.canvases + 1);
}
