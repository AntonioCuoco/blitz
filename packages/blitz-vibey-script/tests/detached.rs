//! Tests for freeing unreachable detached trees (Iris B3, step 2):
//! what must go, and above all what must stay.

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

#[test]
fn replaced_inner_html_is_freed() {
    let mut doc = doc_from_html(PAGE);
    doc.free_detached_nodes();
    let before = doc.memory_counts();
    eval(
        &mut doc,
        "const root = document.getElementById('root');
         for (let round = 0; round < 50; round++) {
             let items = '';
             for (let i = 0; i < 20; i++) items += `<li>${round}-${i}<b>!</b></li>`;
             root.innerHTML = items;
         }",
    );
    assert!(doc.memory_counts().detached_nodes > before.detached_nodes + 1000);
    let freed = doc.free_detached_nodes();
    // Each item is 4 nodes: `<li>`, its text, `<b>` and the text in it.
    assert!(freed >= 49 * 20 * 4, "freed {freed}");
    let after = doc.memory_counts();
    assert_eq!(after.detached_nodes, before.detached_nodes);
    assert_eq!(after.attached_nodes, before.attached_nodes + 20 * 4);
}

#[test]
fn a_removed_node_held_by_script_keeps_its_subtree() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.kept = document.createElement('section');
         kept.innerHTML = '<p>one <b>two</b></p>';
         kept.mine = 'expando';
         document.getElementById('root').appendChild(kept);
         kept.remove();",
    );
    doc.free_detached_nodes();
    assert_eq!(eval(&mut doc, "kept.textContent + '|' + kept.mine"), "one two|expando");
    assert_eq!(eval(&mut doc, "kept.querySelector('b').textContent"), "two");
}

#[test]
fn a_held_child_keeps_its_untouched_ancestors() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "const root = document.getElementById('root');
         root.innerHTML = '<article><div><span>deep</span></div></article>';
         globalThis.span = root.querySelector('span');
         root.innerHTML = '';",
    );
    doc.free_detached_nodes();
    assert_eq!(
        eval(&mut doc, "span.parentNode.parentNode.tagName + '|' + span.textContent"),
        "ARTICLE|deep"
    );
}

#[test]
fn template_contents_are_never_freed_on_their_own() {
    let mut doc = doc_from_html(
        "<html><body><template id=\"t\"><p>inside</p></template></body></html>",
    );
    doc.free_detached_nodes();
    assert_eq!(
        eval(&mut doc, "document.getElementById('t').content.textContent"),
        "inside"
    );
}

#[test]
fn records_not_yet_delivered_keep_their_nodes() {
    let mut doc = doc_from_html(
        "<html><body><div id=\"root\"><p>gone</p></div><script>
           globalThis.seen = [];
           new MutationObserver((records) => {
             for (const record of records)
               for (const node of record.removedNodes) seen.push(node.textContent);
           }).observe(document.getElementById('root'), { childList: true });
         </script></body></html>",
    );
    // The embedder removes the paragraph: its record waits for the next turn.
    {
        let mut inner = doc.inner_mut();
        let paragraph = inner.query_selector("#root > p").unwrap().unwrap();
        inner.mutate().remove_node(paragraph);
    }
    doc.free_detached_nodes();
    doc.poll(None);
    assert_eq!(eval(&mut doc, "seen.join(',')"), "gone");
}

#[test]
fn freeing_twice_is_harmless_and_frees_nothing_new() {
    let mut doc = doc_from_html(PAGE);
    eval(&mut doc, "document.getElementById('root').innerHTML = '<p>a</p><p>b</p>';");
    eval(&mut doc, "document.getElementById('root').innerHTML = '';");
    assert_eq!(doc.free_detached_nodes(), 4);
    assert_eq!(doc.free_detached_nodes(), 0);
}

#[test]
fn the_page_keeps_working_after_freeing() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "const root = document.getElementById('root');
         root.innerHTML = '<ul><li>1</li><li>2</li></ul>';
         root.innerHTML = '<ol><li>3</li></ol>';",
    );
    doc.free_detached_nodes();
    assert_eq!(
        eval(
            &mut doc,
            "document.getElementById('root').insertAdjacentHTML('beforeend', '<p>4</p>');
             [...document.querySelectorAll('li, p')].map((n) => n.textContent).join(',')",
        ),
        "3,4"
    );
}

#[test]
fn poll_frees_on_its_own() {
    let mut doc = doc_from_html(PAGE);
    doc.poll(None);
    let before = doc.memory_counts();
    eval(&mut doc, "document.getElementById('root').innerHTML = '<p>x</p>';");
    eval(&mut doc, "document.getElementById('root').innerHTML = '';");
    std::thread::sleep(std::time::Duration::from_millis(300));
    doc.poll(None);
    assert_eq!(doc.memory_counts().detached_nodes, before.detached_nodes);
}
