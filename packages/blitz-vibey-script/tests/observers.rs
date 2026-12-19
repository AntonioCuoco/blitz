//! Tests for observers that do not keep what they observe alive (Iris B3,
//! step 5): `MutationObserver`, `IntersectionObserver`, `ResizeObserver` and
//! `matchMedia` lists. An observed node that is removed and dropped is freed;
//! an observer nobody holds keeps working while its targets live.

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

/// Wait a whole frame, then poll: rendering updates (layout observers,
/// `matchMedia`, animation frame callbacks) run at most once per frame
fn poll_next_frame(doc: &mut ScriptDocument) {
    std::thread::sleep(std::time::Duration::from_millis(17));
    doc.poll(None);
}


fn doc_from_html(html: &str) -> ScriptDocument {
    use blitz_traits::shell::{ColorScheme, Viewport};
    let mut doc = ScriptDocument::from_html(
        html,
        DocumentConfig {
            viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
            ..Default::default()
        },
    )
    .without_timer_thread();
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

/// The messages sent with `__blitz_send_message`, after checking no error
fn messages(doc: &mut ScriptDocument) -> Vec<String> {
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    doc.take_messages()
}

const PAGE: &str = "<html><body style=\"margin: 0\"><div id=\"root\"><p id=\"para\">text</p></div></body></html>";

/// Collect once (the bootstrap's own detached nodes go), and give back the
/// counts to compare with
fn settled_counts(doc: &mut ScriptDocument) -> blitz_vibey_script::MemoryCounts {
    // `document`, `#root` and `#para` (named by mutation records) get
    // wrappers that stay: they are in the page
    eval(
        doc,
        "document.createElement('span'); document.getElementById('root'); document.getElementById('para');",
    );
    // A first turn of the event loop touches the page's own nodes too
    doc.poll(None);
    doc.collect_detached_nodes();
    doc.memory_counts()
}

// --- MutationObserver ---

#[test]
fn an_observed_node_removed_and_dropped_is_freed() {
    let mut doc = doc_from_html(PAGE);
    let before = settled_counts(&mut doc);
    eval(
        &mut doc,
        "for (let i = 0; i < 50; i++) {
             const panel = document.createElement('section');
             panel.innerHTML = '<p>one</p><p>two</p>';
             document.getElementById('root').appendChild(panel);
             new MutationObserver(() => {}).observe(panel, { childList: true, subtree: true });
             panel.firstChild.remove();
             panel.remove();
         }",
    );
    doc.poll(None);
    doc.collect_detached_nodes();
    let after = doc.memory_counts();
    assert_eq!(after.detached_nodes, before.detached_nodes);
    assert_eq!(after.node_wrappers, before.node_wrappers);
}

#[test]
fn an_observer_nobody_holds_keeps_watching_a_node_in_the_page() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "new MutationObserver((records) => {
             for (const r of records) __blitz_send_message(r.type + ':' + r.target.id);
         }).observe(document.getElementById('root'), { attributes: true, subtree: true });",
    );
    doc.collect_detached_nodes();
    eval(&mut doc, "document.getElementById('para').title = 'x';");
    assert_eq!(messages(&mut doc), ["attributes:para"]);
}

#[test]
fn a_held_observer_lets_its_dropped_targets_go_and_keeps_working() {
    let mut doc = doc_from_html(PAGE);
    let before = settled_counts(&mut doc);
    eval(
        &mut doc,
        "globalThis.watcher = new MutationObserver((records) => {
             for (const r of records) __blitz_send_message(r.type + ':' + (r.target.id || r.target.nodeName));
         });
         for (let i = 0; i < 40; i++) {
             const gone = document.createElement('div');
             watcher.observe(gone, { attributes: true });
         }",
    );
    doc.collect_detached_nodes();
    assert_eq!(doc.memory_counts().detached_nodes, before.detached_nodes);
    eval(
        &mut doc,
        "watcher.observe(document.getElementById('para'), { attributes: true });
         document.getElementById('para').title = 'y';",
    );
    assert_eq!(messages(&mut doc), ["attributes:para"]);
    eval(&mut doc, "watcher.disconnect(); document.getElementById('para').title = 'z';");
    assert_eq!(messages(&mut doc), Vec::<String>::new());
}

#[test]
fn a_subtree_observer_sees_a_child_changed_just_before_its_removal() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "new MutationObserver((records) => {
             __blitz_send_message(records.map((r) => r.type).join(','));
         }).observe(document.getElementById('root'), { attributes: true, childList: true, subtree: true });",
    );
    doc.collect_detached_nodes();
    eval(
        &mut doc,
        "const para = document.getElementById('para');
         para.title = 'before';
         para.remove();",
    );
    assert_eq!(messages(&mut doc), ["attributes,childList"]);
}

#[test]
fn observers_are_notified_in_the_order_they_got_their_first_record() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "const root = document.getElementById('root');
         const para = document.getElementById('para');
         new MutationObserver(() => __blitz_send_message('on root')).observe(root, { attributes: true });
         new MutationObserver(() => __blitz_send_message('on para')).observe(para, { attributes: true });
         para.title = 'first';
         root.title = 'second';",
    );
    assert_eq!(messages(&mut doc), ["on para", "on root"]);
}

#[test]
fn observing_again_replaces_the_options_without_a_second_registration() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "globalThis.count = 0;
         const observer = new MutationObserver((records) => { count += records.length; });
         const para = document.getElementById('para');
         observer.observe(para, { attributes: true });
         observer.observe(para, { attributes: true, attributeFilter: ['title'] });
         para.title = 'counted';
         para.lang = 'ignored';",
    );
    assert_eq!(eval(&mut doc, "count"), "1");
}

#[test]
fn hostile_mutation_observer_calls_are_refused() {
    let mut doc = doc_from_html(PAGE);
    let shown = eval(
        &mut doc,
        "const results = [];
         const attempt = (f) => { try { f(); results.push('accepted'); } catch (e) { results.push(e.name); } };
         const observer = new MutationObserver(() => {});
         attempt(() => observer.observe({}, { childList: true }));
         attempt(() => observer.observe(null, { childList: true }));
         attempt(() => observer.observe(document.body, {}));
         attempt(() => new MutationObserver('not a function'));
         attempt(() => observer.disconnect());
         attempt(() => observer.disconnect());
         results.join(',')",
    );
    assert_eq!(shown, "TypeError,TypeError,TypeError,TypeError,accepted,accepted");
}

// --- IntersectionObserver and ResizeObserver ---

#[test]
fn layout_observers_nobody_holds_keep_working_on_targets_in_the_page() {
    let mut doc = doc_from_html(
        "<html><body style=\"margin: 0\"><div id=\"box\" style=\"width: 100px; height: 50px\"></div></body></html>",
    );
    eval(
        &mut doc,
        "new ResizeObserver((entries) => {
             for (const e of entries) __blitz_send_message('size:' + e.contentRect.width);
         }).observe(document.getElementById('box'));
         new IntersectionObserver((entries) => {
             for (const e of entries) __blitz_send_message('seen:' + e.isIntersecting);
         }).observe(document.getElementById('box'));",
    );
    doc.collect_detached_nodes();
    poll_next_frame(&mut doc);
    let mut first = messages(&mut doc);
    first.sort();
    assert_eq!(first, ["seen:true", "size:100"]);
    eval(&mut doc, "document.getElementById('box').style.width = '200px';");
    doc.collect_detached_nodes();
    poll_next_frame(&mut doc);
    assert_eq!(messages(&mut doc), ["size:200"]);
}

#[test]
fn layout_observed_targets_removed_and_dropped_are_freed() {
    let mut doc = doc_from_html(PAGE);
    let before = settled_counts(&mut doc);
    eval(
        &mut doc,
        "globalThis.sizes = new ResizeObserver(() => {});
         for (let i = 0; i < 30; i++) {
             const card = document.createElement('div');
             card.innerHTML = '<b>card</b>';
             document.getElementById('root').appendChild(card);
             sizes.observe(card);
             new IntersectionObserver(() => {}).observe(card);
             card.remove();
         }",
    );
    doc.poll(None);
    doc.collect_detached_nodes();
    let after = doc.memory_counts();
    assert_eq!(after.detached_nodes, before.detached_nodes);
    assert_eq!(after.node_wrappers, before.node_wrappers);
    // The held observer still works on a new target
    eval(&mut doc, "sizes.observe(document.getElementById('para')); sizes.unobserve(document.body);");
    doc.poll(None);
    assert_eq!(messages(&mut doc), Vec::<String>::new());
}

// --- matchMedia ---

#[test]
fn a_listened_media_list_nobody_holds_still_fires() {
    use blitz_traits::shell::{ColorScheme, Viewport};
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "matchMedia('(min-width: 700px)').addListener((e) => __blitz_send_message('wide:' + e.matches));
         matchMedia('(prefers-color-scheme: dark)').onchange = (e) => __blitz_send_message('dark:' + e.matches);
         const quiet = matchMedia('(min-height: 100px)');
         const heard = () => __blitz_send_message('never');
         quiet.addEventListener('change', heard);
         quiet.removeEventListener('change', heard);
         for (let i = 0; i < 100; i++) matchMedia('(min-width: ' + i + 'px)');",
    );
    // The lists take their first state
    poll_next_frame(&mut doc);
    doc.collect_detached_nodes();
    doc.inner_mut()
        .set_viewport(Viewport::new(400, 50, 1.0, ColorScheme::Dark));
    poll_next_frame(&mut doc);
    let mut fired = messages(&mut doc);
    fired.sort();
    assert_eq!(fired, ["dark:true", "wide:false"]);
}

#[test]
fn delivering_a_record_creates_no_wrapper_for_the_ancestors() {
    let mut doc = doc_from_html(PAGE);
    eval(
        &mut doc,
        "document.getElementById('root').innerHTML = '<div><div><div><b>deep</b></div></div></div>';
         globalThis.deep = document.querySelector('#root b');
         globalThis.records = 0;
         new MutationObserver((list) => { records += list.length; })
             .observe(document.body, { attributes: true, subtree: true });",
    );
    let wrappers_before = doc.memory_counts().node_wrappers;
    eval(&mut doc, "deep.title = 'changed';");
    assert_eq!(eval(&mut doc, "records"), "1");
    assert_eq!(doc.memory_counts().node_wrappers, wrappers_before);
}

#[test]
fn the_ancestor_helpers_refuse_what_is_not_a_node() {
    let mut doc = doc_from_html(PAGE);
    let shown = eval(
        &mut doc,
        "[__blitz_wrapped_ancestors({}).length, __blitz_wrapped_ancestors(42).length,
          __blitz_wrapped_ancestors().length, __blitz_has_parent(null), __blitz_has_parent('x'),
          __blitz_has_parent(document.getElementById('para')), __blitz_has_parent(document),
          __blitz_wrapped_ancestors(document.getElementById('para')).length].join(',')",
    );
    // At least `#para` (touched by the call itself) and `document` have
    // wrappers by now
    let parts: Vec<&str> = shown.split(',').collect();
    assert_eq!(&parts[..7], ["0", "0", "0", "false", "false", "true", "false"]);
    assert!(parts[7].parse::<usize>().unwrap() >= 2, "{shown}");
}
