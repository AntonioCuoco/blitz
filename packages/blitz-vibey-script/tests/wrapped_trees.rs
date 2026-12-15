//! Tests for freeing the detached trees whose wrappers script no longer holds
//! (Iris B3, step 4): everything that holds a tree keeps it whole, with the
//! same objects and their properties; what does not hold it lets it go.

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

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

const PAGE: &str = "<html><body><div id=\"root\"></div></body></html>";

/// Script that builds a removed `<section>` with a paragraph and a bold child,
/// each with a property of its own, and leaves it in `globalThis.tree` (the
/// caller decides what keeps it, then drops `tree`)
const BUILD_TREE: &str = "
    globalThis.tree = document.createElement('section');
    tree.innerHTML = '<p>one <b>two</b></p>';
    tree.mine = 'section';
    tree.firstChild.mine = 'p';
    tree.querySelector('b').mine = 'b';
    document.getElementById('root').appendChild(tree);
    tree.remove();";

/// Check that the tree built by [`BUILD_TREE`] and now reachable as `found`
/// (a JavaScript expression for the section) is whole
fn assert_tree_whole(doc: &mut ScriptDocument, found: &str) {
    let shown = eval(
        doc,
        &format!(
            "const s = {found};
             [s.mine, s.firstChild.mine, s.querySelector('b').mine,
              s.querySelector('b').parentNode === s.firstChild, s.textContent].join('|')"
        ),
    );
    assert_eq!(shown, "section|p|b|true|one two");
}

/// Collect after dropping `tree`, and check the detached nodes are still there
fn collect_and_expect_kept(doc: &mut ScriptDocument) {
    // First what was already unreachable (the bootstrap's own detached nodes)
    doc.collect_detached_nodes();
    eval(doc, "delete globalThis.tree;");
    let detached_before = doc.memory_counts().detached_nodes;
    doc.collect_detached_nodes();
    assert_eq!(doc.memory_counts().detached_nodes, detached_before);
}

#[test]
fn a_tree_held_by_a_variable_stays_whole() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.kept = tree;");
    collect_and_expect_kept(&mut doc);
    assert_tree_whole(&mut doc, "kept");
}

#[test]
fn a_tree_held_by_a_closure_stays_whole() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.give = ((held) => () => held)(tree);");
    collect_and_expect_kept(&mut doc);
    assert_tree_whole(&mut doc, "give()");
}

#[test]
fn a_tree_held_by_a_pending_timer_stays_whole() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "((held) => setTimeout(() => { globalThis.back = held; }, 0))(tree);");
    collect_and_expect_kept(&mut doc);
    std::thread::sleep(std::time::Duration::from_millis(20));
    doc.poll(None);
    assert_tree_whole(&mut doc, "back");
}

#[test]
fn a_tree_held_by_a_promise_stays_whole() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.promised = Promise.resolve(tree);");
    collect_and_expect_kept(&mut doc);
    eval(&mut doc, "promised.then((s) => { globalThis.back = s; });");
    assert_tree_whole(&mut doc, "back");
}

#[test]
fn a_tree_held_by_a_map_stays_whole() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.table = new Map([['key', tree]]);");
    collect_and_expect_kept(&mut doc);
    assert_tree_whole(&mut doc, "table.get('key')");
}

#[test]
fn a_held_grandchild_keeps_its_ancestors_and_their_properties() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.bold = tree.querySelector('b');");
    collect_and_expect_kept(&mut doc);
    assert_tree_whole(&mut doc, "bold.parentNode.parentNode");
}

#[test]
fn a_tree_put_back_in_the_page_keeps_its_properties_without_references() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.kept = tree;");
    collect_and_expect_kept(&mut doc);
    // Back in the page, and no variable holds it any more
    eval(
        &mut doc,
        "kept.id = 'back';
         document.getElementById('root').appendChild(kept);
         delete globalThis.kept;",
    );
    doc.collect_detached_nodes();
    assert_tree_whole(&mut doc, "document.getElementById('back')");
}

#[test]
fn a_tree_removed_put_back_and_removed_again_stays_the_same() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "globalThis.kept = tree; globalThis.first = kept.firstChild;");
    for _ in 0..3 {
        collect_and_expect_kept(&mut doc);
        eval(&mut doc, "document.getElementById('root').appendChild(kept);");
        doc.collect_detached_nodes();
        eval(&mut doc, "kept.remove();");
    }
    collect_and_expect_kept(&mut doc);
    assert_eq!(eval(&mut doc, "kept.firstChild === first"), "true");
    assert_tree_whole(&mut doc, "kept");
}

#[test]
fn a_tree_merged_into_a_held_tree_before_the_collection_stays_whole() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    // Only the outer tree is held; the section reaches it as a child
    eval(
        &mut doc,
        "globalThis.outer = document.createElement('article');
         outer.appendChild(tree);",
    );
    collect_and_expect_kept(&mut doc);
    assert_tree_whole(&mut doc, "outer.firstChild");
}

#[test]
fn template_contents_stay_with_their_template() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.kept = document.createElement('template');
         kept.innerHTML = '<i>inside</i>';
         kept.content.firstChild.mine = 'i';
         kept.content.mine = 'content';",
    );
    doc.collect_detached_nodes();
    assert_eq!(
        eval(&mut doc, "kept.content.mine + '|' + kept.content.firstChild.mine"),
        "content|i"
    );
}

#[test]
fn a_tree_named_by_an_undelivered_record_stays_whole() {
    let mut doc = doc_from_html(
        "<html><body><div id=\"root\"><p>gone <b>bold</b></p></div><script>
           globalThis.seen = [];
           document.querySelector('#root b').mine = 'b';
           new MutationObserver((records) => {
             for (const record of records)
               for (const node of record.removedNodes) seen.push(node.querySelector('b').mine);
           }).observe(document.getElementById('root'), { childList: true });
         </script></body></html>",
    );
    // The embedder removes the paragraph: its record waits for the next turn.
    {
        let mut inner = doc.inner_mut();
        let paragraph = inner.query_selector("#root > p").unwrap().unwrap();
        inner.mutate().remove_node(paragraph);
    }
    doc.collect_detached_nodes();
    doc.poll(None);
    assert_eq!(eval(&mut doc, "seen.join(',')"), "b");
}

#[test]
fn a_dropped_tree_is_freed_with_its_wrappers() {
    let mut doc = doc_from_html(PAGE);
    // `#root` gets a wrapper too, which stays: the node is in the page
    eval(&mut doc, "document.getElementById('root');");
    doc.collect_detached_nodes();
    let before = doc.memory_counts();
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "delete globalThis.tree;");
    let freed = doc.collect_detached_nodes();
    // `<section>`, `<p>`, the two texts and `<b>`
    assert_eq!(freed, 5);
    let after = doc.memory_counts();
    assert_eq!(after.detached_nodes, before.detached_nodes);
    assert_eq!(after.node_wrappers, before.node_wrappers);
}

#[test]
fn a_listener_on_its_own_node_does_not_keep_it() {
    let mut doc = doc_from_html(PAGE);
    doc.collect_detached_nodes();
    let before = doc.memory_counts();
    eval(
        &mut doc,
        "for (let i = 0; i < 100; i++) {
             const button = document.createElement('button');
             button.addEventListener('click', () => button.classList.toggle('on'));
             button.onclick = () => button.remove();
             document.getElementById('root').appendChild(button);
             button.remove();
         }",
    );
    assert_eq!(doc.memory_counts().nodes_with_listeners, before.nodes_with_listeners + 100);
    doc.collect_detached_nodes();
    let after = doc.memory_counts();
    assert_eq!(after.detached_nodes, before.detached_nodes);
    assert_eq!(after.nodes_with_listeners, before.nodes_with_listeners);
}

#[test]
fn the_page_keeps_working_after_a_collection() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, BUILD_TREE);
    eval(&mut doc, "delete globalThis.tree;");
    doc.collect_detached_nodes();
    eval(
        &mut doc,
        "const root = document.getElementById('root');
         root.innerHTML = '<ul><li>a</li><li>b</li></ul>';
         root.querySelector('li').mine = 'first';",
    );
    doc.collect_detached_nodes();
    assert_eq!(
        eval(&mut doc, "document.querySelector('#root li').mine + document.body.textContent"),
        "firstab"
    );
}

#[test]
fn many_dropped_wrapped_nodes_are_collected_by_the_normal_sweep() {
    let mut doc = doc_from_html(PAGE);
    // The `document` wrapper is made by its first use, and stays
    eval(&mut doc, "document.createElement('span');");
    doc.collect_detached_nodes();
    let before = doc.memory_counts();
    eval(
        &mut doc,
        "for (let i = 0; i < 12000; i++) {
             const item = document.createElement('span');
             item.index = i;
         }",
    );
    doc.free_detached_nodes();
    let after = doc.memory_counts();
    assert_eq!(after.detached_nodes, before.detached_nodes);
    assert_eq!(after.node_wrappers, before.node_wrappers);
}

#[test]
fn dropped_canvases_are_collected_by_the_normal_sweep_by_their_weight() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, "document.createElement('span');");
    doc.collect_detached_nodes();
    let before = doc.memory_counts();
    // Too few nodes to matter by themselves, but 450 × 64 KiB of pixels
    eval(
        &mut doc,
        "for (let i = 0; i < 450; i++) {
             const canvas = document.createElement('canvas');
             canvas.width = 128;
             canvas.height = 128;
             canvas.getContext('2d').fillRect(0, 0, 128, 128);
         }",
    );
    assert_eq!(doc.memory_counts().canvases, before.canvases + 450);
    doc.free_detached_nodes();
    let after = doc.memory_counts();
    assert_eq!(after.canvases, before.canvases);
    assert_eq!(after.canvas_pixel_bytes, before.canvas_pixel_bytes);
    assert_eq!(after.detached_nodes, before.detached_nodes);
}
