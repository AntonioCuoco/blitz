//! No recursion uses up the stack, whatever recurses: the script gets the
//! `RangeError` of V8, which it can catch, and the process stays (Iris B7,
//! step 3).

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    ScriptDocument::from_html("<p id=p>text</p>", DocumentConfig::default())
}

/// Runs `test` with the stack Iris gives to a page: a layout as deep as the
/// limit needs more than the 2 MB of the thread of a test.
fn with_the_stack_of_a_page(test: fn()) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

/// The value of `code`, as text; it must not throw
fn value(doc: &mut ScriptDocument, code: &str) -> String {
    let shown = doc.eval_value(code).unwrap_or_else(|error| panic!("{code} threw {error}"));
    shown.trim_matches('"').to_string()
}

/// What `code` gives, or the error it throws
fn outcome(doc: &mut ScriptDocument, code: &str) -> String {
    value(
        doc,
        &format!("(() => {{ try {{ return 'no error: ' + String({code}) }} catch (e) {{ return String(e) }} }})()"),
    )
}

/// Checks that each of `ways` runs out of stack as in V8, after `setup`, and
/// that the page goes on.
fn check_stack_overflow(setup: &str, ways: &[&str]) {
    let mut doc = doc();
    doc.eval(setup);
    for code in ways {
        assert_eq!(outcome(&mut doc, code), "RangeError: Maximum call stack size exceeded", "{code}");
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(value(&mut doc, "document.getElementById('p').textContent"), "text");
}

#[test]
fn functions_calling_themselves() {
    check_stack_overflow(
        "function f() { return f() + 1 } const o = { get x() { return this.x }, set y(v) { this.y = v } };
         class A { constructor() { return new this.constructor() } }",
        &[
            "f()",
            "o.x",
            "o.y = 1",
            "new A()",
            "(function g() { return [1].map(g) })()",
            "[2, 1].sort(function g() { return [2, 1].sort(g) })",
            "(function g() { return Reflect.apply(g, null, []) })()",
            "'x'.replace('x', function g() { return 'x'.replace('x', g) })",
            "new Proxy({}, { get: (target, key, proxy) => proxy[key] }).x",
        ],
    );
}

#[test]
fn a_proxy_of_a_proxy() {
    check_stack_overflow(
        "let p = {}; for (let i = 0; i < 20000; i++) p = new Proxy(p, {});",
        &[
            "p.x",
            "p.x = 1",
            "'x' in p",
            "delete p.x",
            "Object.keys(p)",
            "Object.getPrototypeOf(p)",
            "Object.setPrototypeOf(p, null)",
            "Object.isExtensible(p)",
            "Object.preventExtensions(p)",
            "Object.defineProperty(p, 'x', {})",
            "Object.getOwnPropertyDescriptor(p, 'x')",
        ],
    );
}

#[test]
fn nested_values() {
    with_the_stack_of_a_page(|| {
        check_stack_overflow(
            "let array = [1], object = {}, map = new Map(), iterator = [1].values();
             for (let i = 0; i < 100000; i++) {
                 array = [array]; object = { object }; map = new Map([[1, map]]); iterator = iterator.map(x => x);
             }",
            &[
                "array.flat(Infinity)",
                "array.join()",
                "String(array)",
                "array.toLocaleString()",
                "JSON.stringify(array)",
                "JSON.stringify({ toJSON: () => object })",
                "JSON.parse('1', function () { this[''] = array; return array.flat(Infinity) })",
                "structuredClone(object)",
                "structuredClone(map)",
                "postMessage(object, '*')",
                "iterator.next()",
            ],
        );
    });
}

/// These chains are walked by a loop, as long as they are.
#[test]
fn long_chains_that_need_no_stack() {
    let mut doc = doc();
    doc.eval(
        "let bound = function () { return 1 }, proxy = function () { return 2 }, list = [];
         for (let i = 0; i < 20000; i++) { bound = bound.bind(null); proxy = new Proxy(proxy, {}); list = new Proxy(list, {}); }",
    );
    assert_eq!(value(&mut doc, "bound() + ' ' + typeof new bound()"), "1 object");
    assert_eq!(value(&mut doc, "proxy() + ' ' + Array.isArray(list)"), "2 true");
    assert_eq!(value(&mut doc, "typeof Reflect.construct(Object, [], bound)"), "object");
    // The name stops growing: with 20000 times "bound " each function would hold its own long copy
    assert_eq!(value(&mut doc, "bound.name.length < 10000 && bound.name.startsWith('bound bound ')"), "true");
    assert_eq!(value(&mut doc, "(function f() {}).bind().bind().name"), "bound bound f");
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
}

/// A deep recursion that ends is no error.
#[test]
fn recursions_within_the_limit_work() {
    with_the_stack_of_a_page(|| {
        let mut doc = doc();
        assert_eq!(value(&mut doc, "(function f(n) { return n ? 1 + f(n - 1) : 0 })(400)"), "400");
        assert_eq!(
            value(&mut doc, "let a = 1; for (let i = 0; i < 300; i++) a = [a]; JSON.stringify(a).length + ' ' + a.flat(Infinity).length"),
            "601 1"
        );
    });
}

/// What catches the error runs with little stack left, and still may ask for
/// the parser and for a layout.
#[test]
fn a_handler_at_the_bottom_of_the_stack_can_still_work() {
    with_the_stack_of_a_page(|| {
        let mut doc = doc();
        doc.eval(
            "var results = null;
             function dive() {
                 try { return dive() } catch (e) {
                     results ??= [eval('[[[[1]]]]').flat(9).length, document.body.offsetHeight >= 0, new RegExp('(((a)))').test('a')].join();
                 }
             }
             dive();",
        );
        assert_eq!(value(&mut doc, "results"), "1,true,true");
    });
}

#[test]
fn trees_built_from_the_leaves_have_a_depth_limit() {
    with_the_stack_of_a_page(|| {
        let mut doc = doc();
        doc.eval(
            "function tall(levels) {
                 let node = document.createElement('div');
                 for (let i = 1; i < levels; i++) { const parent = document.createElement('div'); parent.appendChild(node); node = parent; }
                 return node;
             }
             function fragment(node) { const f = document.createDocumentFragment(); f.append(node); return f; }
             function innermost(node) { while (node.firstElementChild) node = node.firstElementChild; return node; }",
        );
        let refused = "HierarchyRequestError: the tree would be nested too deeply";
        for code in [
            "tall(5000)",
            "document.body.appendChild(tall(1024))",
            "document.body.append(tall(1024))",
            "document.body.insertBefore(tall(1024), null)",
            "document.body.append(fragment(tall(1024)))",
            "innermost(tall(600)).append(tall(600))",
            "(() => { const t = tall(600); innermost(t).append(t.cloneNode(true)) })()",
        ] {
            assert_eq!(outcome(&mut doc, code), refused, "{code}");
        }
        assert_eq!(outcome(&mut doc, "document.body.appendChild(tall(900)).nodeName"), "no error: DIV");
        assert_eq!(value(&mut doc, "document.body.offsetHeight >= 0"), "true");
        assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    });
}

/// Each `innerHTML` on the innermost element adds its own depth.
#[test]
fn repeated_inner_html_does_not_go_deeper_than_the_limit() {
    with_the_stack_of_a_page(|| {
        let mut doc = doc();
        doc.eval(
            "var node = document.body, refusals = 0;
             for (let i = 0; i < 10; i++) {
                 try { node.innerHTML = '<div>'.repeat(400) + 'end' }
                 catch (e) { refusals += e.name === 'HierarchyRequestError' }
                 while (node.firstElementChild) node = node.firstElementChild;
             }
             var depth = 0;
             for (let n = node; n.parentNode; n = n.parentNode) depth++;",
        );
        assert_eq!(value(&mut doc, "depth + ' ' + (refusals > 0)"), "1024 true");
        assert_eq!(value(&mut doc, "document.body.textContent.endsWith('end') && document.body.offsetHeight >= 0"), "true");
        assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    });
}

/// Each way of nesting code: `n` times the first text, a middle, `n` times the
/// last one.
const NESTED_CODE: &[(&str, &str, &str)] = &[
    ("(", "1", ")"),
    ("[", "1", "]"),
    ("{", "1", "}"),
    ("x={a:", "1", "}"),
    ("(function(){", "1", "})"),
    ("(class{a(){", "1", "}})"),
    ("(class extends ", "Object", "{})"),
    ("function f(){", "", "}"),
    ("`${", "1", "}`"),
    ("Object(", "1", ")"),
    ("a[", "1", "]"),
    ("!", "1", ""),
    ("typeof ", "1", ""),
    ("- ", "1", ""),
    ("new ", "Object", ""),
    ("x=>", "1", ""),
    ("async x=>", "1", ""),
    ("a=", "1", ""),
    ("1**", "1", ""),
    ("1?", "1", ":1"),
    ("0?1:", "1", ""),
    ("if(0);else ", ";", ""),
    ("if(1)", ";", ""),
    ("while(0)", ";", ""),
    ("for(;0;)", ";", ""),
    ("do ", ";", "while(0);"),
    ("try{", "", "}catch{}"),
    ("switch(1){case 1:", "", "}"),
    ("with({})", ";", ""),
    // Read by a loop, and yet each operator adds a level to the tree
    ("", "1", "+1"),
    ("", "1", ",1"),
    ("", "1", "&&1"),
    ("", "1", "||1"),
    ("", "1", "??1"),
    ("", "1", "|1"),
    ("", "1", "==1"),
    ("", "1", "<1"),
    ("", "a", ".a"),
    ("", "a", "[0]"),
    ("", "a", "()"),
    ("", "a", "``"),
    ("", "a", "().a"),
];

/// Runs `check` for each part of [`NESTED_CODE`], several at a time.
fn for_all_nested_code(check: fn(&mut ScriptDocument, &(&str, &str, &str))) {
    std::thread::scope(|scope| {
        for part in NESTED_CODE.chunks(NESTED_CODE.len().div_ceil(6)) {
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(scope, move || {
                    let mut doc = doc();
                    part.iter().for_each(|code| check(&mut doc, code));
                    assert_eq!(value(&mut doc, "document.getElementById('p').textContent"), "text");
                })
                .unwrap();
        }
    });
}

#[test]
fn code_nested_too_deeply() {
    for_all_nested_code(|doc, (open, middle, close)| {
        let code = format!("'{open}'.repeat(100000) + '{middle}' + '{close}'.repeat(100000)");
        for way in [format!("eval({code})"), format!("new Function({code})")] {
            assert_eq!(outcome(doc, &way), "RangeError: Maximum call stack size exceeded", "{way}");
        }
    });
}

/// The code of real pages is nested much less than this.
#[test]
fn code_nested_within_the_limit() {
    for_all_nested_code(|doc, (open, middle, close)| {
        let code = format!("'{open}'.repeat(50) + '{middle}' + '{close}'.repeat(50)");
        assert_eq!(outcome(doc, &format!("typeof new Function({code})")), "no error: function", "{code}");
    });
}

#[test]
fn code_nested_in_the_parameters_of_a_function_and_in_json() {
    with_the_stack_of_a_page(|| {
        check_stack_overflow(
            "const deep = '['.repeat(100000) + ']'.repeat(100000);",
            &["new Function('a = ' + deep, '')", "JSON.parse(deep)", "JSON.parse(deep, (key, value) => value)", "(0, eval)(deep)",
                "eval('a=' + 'class extends '.repeat(100000))"],
        );
        let mut doc = doc();
        // More than the 128 levels of the library that checks the text
        assert_eq!(value(&mut doc, "JSON.stringify(JSON.parse('['.repeat(150) + ']'.repeat(150))).length"), "300");
        assert_eq!(value(&mut doc, "JSON.parse('[1e999]')[0]"), "Infinity");
    });
}
