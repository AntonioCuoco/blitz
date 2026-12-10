use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc_with_loop_limit(limit: u64) -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<p>limits</p>", DocumentConfig::default());
    doc.runtime_limits_mut().set_loop_iteration_limit(limit);
    doc
}

#[test]
fn loop_iteration_limit_stops_an_infinite_loop() {
    let mut doc = doc_with_loop_limit(10_000);
    doc.eval("while (true) {}");
    let errors = doc.take_js_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("RuntimeLimitError"), "{errors:?}");

    // The document is still usable afterwards.
    doc.eval("__blitz_send_message(String(1 + 1))");
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(doc.take_messages(), vec!["2".to_string()]);
}

#[test]
fn loop_iteration_limit_cannot_be_caught() {
    let mut doc = doc_with_loop_limit(10_000);
    doc.eval("var caught = false; try { while (true) {} } catch (e) { caught = true; }");
    assert_eq!(doc.take_js_errors().len(), 1);
    doc.eval("__blitz_send_message(String(caught))");
    assert_eq!(doc.take_messages(), vec!["false".to_string()]);
}

#[test]
fn loops_below_the_limit_run_normally() {
    let mut doc = doc_with_loop_limit(10_000);
    doc.eval(
        "var s = 0; for (var i = 0; i < 5000; i++) { s += i; } __blitz_send_message(String(s))",
    );
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(doc.take_messages(), vec!["12497500".to_string()]);
}

// === Hostile pages: limits that keep the process alive ===

fn doc() -> ScriptDocument {
    ScriptDocument::from_html(
        "<div id=a><div id=b></div></div>",
        DocumentConfig::default(),
    )
}

#[test]
fn inserting_a_node_into_its_own_subtree_throws() {
    let mut doc = doc();
    doc.eval(
        "const a = document.getElementById('a'), b = document.getElementById('b'); \
         const names = []; \
         for (const f of [() => b.appendChild(a), () => b.append(a), () => a.appendChild(a), \
                          () => b.insertBefore(a, null), () => b.prepend(a), () => b.replaceChildren(a), \
                          () => a.firstChild.before(a), () => b.appendChild(document), \
                          () => document.createTextNode('t').appendChild(b)]) { \
           try { f(); names.push('ok') } catch (e) { names.push(e.name) } \
         } \
         __blitz_send_message(names.join(','))",
    );
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(
        doc.take_messages(),
        vec![["HierarchyRequestError"; 9].join(",")]
    );
    // The tree is unchanged.
    assert_eq!(
        doc.eval_value("document.getElementById('a').parentNode.tagName")
            .unwrap(),
        "\"BODY\""
    );
}

#[test]
fn script_built_trees_have_a_depth_limit() {
    let mut doc = doc();
    doc.eval(
        "let node = document.body, error = null; \
         try { for (let i = 0; i < 5000; i++) node = node.appendChild(document.createElement('div')) } \
         catch (e) { error = e.name } \
         __blitz_send_message(String(error))",
    );
    assert_eq!(
        doc.take_messages(),
        vec!["HierarchyRequestError".to_string()]
    );
}

#[test]
fn deeply_nested_code_is_a_syntax_error() {
    let mut doc = doc();
    let deep = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
    let err = doc.eval_value(&deep).unwrap_err();
    assert!(err.contains("SyntaxError"), "{err}");
    assert_eq!(doc.eval_value("((((1))))").unwrap(), "1");
}

#[test]
fn deep_json_and_huge_strings_throw_instead_of_aborting() {
    let mut doc = doc();
    let out = doc.eval_value(
        "const errors = []; \
         try { JSON.parse('['.repeat(100000)) } catch (e) { errors.push(e.name) } \
         let d = []; for (let i = 0; i < 100000; i++) d = [d]; \
         try { JSON.stringify(d) } catch (e) { errors.push(e.name) } \
         try { 'x'.repeat(2 ** 31) } catch (e) { errors.push(e.name) } \
         try { ''.padStart(2 ** 31) } catch (e) { errors.push(e.name) } \
         const a = {}; a.a = a; try { JSON.stringify(a) } catch (e) { errors.push(e.name) } \
         errors.push(JSON.stringify(JSON.parse('{\"x\":[1,{\"y\":2}]}'))); \
         errors.push('ab'.repeat(2)); \
         errors.join(' ')",
    );
    assert_eq!(
        out.unwrap(),
        "\"SyntaxError RangeError RangeError RangeError TypeError {\\\"x\\\":[1,{\\\"y\\\":2}]} abab\""
    );
}

#[test]
fn endless_promise_chains_are_cut_off() {
    let mut doc = doc();
    let start = std::time::Instant::now();
    doc.eval("globalThis.n = 0; function f() { n++; Promise.resolve().then(f) } f()");
    assert!(start.elapsed() < std::time::Duration::from_secs(15));
    let errors = doc.take_js_errors();
    assert!(
        errors.iter().any(|e| e.contains("promise callbacks")),
        "{errors:?}"
    );
    // The page keeps working.
    assert_eq!(
        doc.eval_value("Promise.resolve(2).then(v => globalThis.v = v); 1")
            .unwrap(),
        "1"
    );
    assert_eq!(doc.eval_value("v").unwrap(), "2");
}

#[test]
fn the_parser_caps_the_tree_depth_like_blink() {
    let html = format!("{}fondo", "<div>".repeat(2000));
    let mut doc = ScriptDocument::from_html(&html, DocumentConfig::default());
    let depth = doc
        .eval_value("let d = 0, n = document.documentElement; while (n.lastElementChild) { n = n.lastElementChild; d++ } d")
        .unwrap();
    // Counted from <html>: the deepest element has 512 ancestors (document,
    // html, body, 509 divs); the remaining divs became its siblings.
    assert_eq!(depth, "511");
    assert_eq!(
        doc.eval_value("document.querySelectorAll('div').length")
            .unwrap(),
        "2000"
    );
    assert_eq!(
        doc.eval_value("document.body.textContent").unwrap(),
        "\"fondo\""
    );
}

