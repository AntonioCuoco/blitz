//! A direct `eval` finds the names of the code around it, wherever it is
//! written, and the variables it creates belong to the running call only
//! (Iris B7, step 4). Each of these used to panic, or to read the wrong value.

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    ScriptDocument::from_html("", DocumentConfig::default())
}

/// `code` as a program of its own: what it declares with `let`, `const` and
/// `class` does not stay in the page, where the next case runs.
fn separate_program(code: &str) -> String {
    format!("(0, eval)({code:?})")
}

/// Runs each `(name, code, expected value)`.
fn check_values(cases: &[(&str, &str, &str)]) {
    let mut doc = doc();
    for (name, code, expected) in cases {
        let shown = doc
            .eval_value(&separate_program(code))
            .unwrap_or_else(|error| panic!("{name} threw {error}"));
        assert_eq!(shown.trim_matches('"'), *expected, "{name}");
    }
}

/// Runs each `(name, code, expected error)`.
fn check_errors(cases: &[(&str, &str, &str)]) {
    let mut doc = doc();
    for (name, code, expected) in cases {
        let error = match doc.eval_value(&separate_program(code)) {
            Ok(value) => panic!("{name} did not throw, it gave {value}"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains(expected), "{name}: {error}");
    }
}

#[test]
fn an_eval_adds_variables_to_the_running_call_only() {
    check_values(&[
        (
            "call before the variable (test262 regress-554955-2)",
            "function f(s) { eval(s); return a => { with ({}) {}; eval(a); return b } }
             var b = 1, g1 = f(''), g2 = f('var b = 2'); g1('') + ',' + g2('')",
            "1,2",
        ),
        (
            "call after the variable",
            "function f(s) { eval(s); return b } var b = 1; f('var b = 2') + ',' + f('')",
            "2,1",
        ),
        (
            "call with another variable",
            "function f(s) { eval(s); return b + ',' + typeof c } var b = 1; f('var b = 2') + ',' + f('var c = 3')",
            "2,undefined,1,number",
        ),
        (
            "assignment in a later call",
            "function f(s) { eval(s); b = 5 } var b = 1; f('var b = 2'); let before = b; f(''); before + ',' + b",
            "1,5",
        ),
        (
            "function declared by eval",
            "function h() { return 1 } function f(s) { eval(s); return h() }
             f('function h() { return 2 }') + ',' + f('{ function h() { return 3 } }') + ',' + f('')",
            "2,3,1",
        ),
        (
            "variable over a constant of the outer function",
            "(function () { const k = 1; function f(s) { eval(s); return k } return f('var k = 2; k = 3') + ',' + f('') })()",
            "3,1",
        ),
        (
            "deleted in one call only",
            "function f(s) { eval('var b = 2'); eval(s); return b } var b = 1; f('delete b') + ',' + f('')",
            "1,2",
        ),
        (
            "generator, arrow function and parameters",
            "var b = 1; function* g(s) { eval(s); yield b } const arrow = s => { eval(s); return (() => b)() };
             function p(s, x = eval(s), read = () => b) { return read() }
             [g, arrow, p].map(f => ['var b = 2', ''].map(s => f === g ? f(s).next().value : f(s)).join()).join()",
            "2,1,2,1,2,1",
        ),
        (
            "recursion",
            "function f(n) { eval('var v' + n + ' = n'); return n ? f(n - 1) : typeof v1 + v0 } f(1)",
            "undefined0",
        ),
        (
            "function inside, with an eval of its own",
            "function f(s) { eval(s); return { set: t => eval(t), get: () => b } }
             var b = 1, x = f('var b = 2'), y = f('var b = 2'); x.set('b = 9'); x.get() + ',' + y.get() + ',' + b",
            "9,2,1",
        ),
        (
            "functions made by eval, and evals after them",
            "function f(n) { eval('var a = n; var g = () => a++ + late'); eval('var late = 10'); return g }
             const x = f(2), y = f(3); x(); x() + ',' + y()",
            "13,13",
        ),
    ]);
}

#[test]
fn a_constant_hidden_in_one_call_stays_constant_in_the_others() {
    check_errors(&[
        (
            "assignment",
            "(function () { const k = 1; function f(s) { eval(s) } f('var k = 2; k = 3'); f('k = 4') })()",
            "TypeError",
        ),
        ("missing name", "function f(s) { eval(s); return zz } f('var zz = 2'); f('')", "ReferenceError"),
        ("block variable", "(function (s) { { let z = 0; eval(s) } })('var z = 2')", "SyntaxError"),
    ]);
}

#[test]
fn an_eval_in_a_method_reads_the_names_around_it() {
    check_values(&[
        ("object method", "(function (x) { return { m() { return eval('x') } } })(7).m()", "7"),
        ("object getter", "(function (x) { return { get m() { return eval('x') } } })(7).m", "7"),
        ("object setter", "let x = 0; { let o = { set m(v) { eval('x = v') } }; o.m = 7 } x", "7"),
        ("parameter of a method", "(function (x) { return { m(y = eval('x')) { return y } } })(7).m()", "7"),
        ("method in a method", "(function (x) { return { m() { return { n: () => eval('x') } } } })(7).m().n()", "7"),
        ("class method", "(function (x) { return new class { m() { return eval('x') } } })(7).m()", "7"),
        ("private method", "(function (x) { return new class { #p() { return eval('x') } m() { return this.#p() } } })(7).m()", "7"),
        ("static getter", "(function (x) { return class { static get m() { return eval('x') } } })(7).m", "7"),
        ("generator method", "(function (x) { return { *m() { yield eval('x') } } })(7).m().next().value", "7"),
        (
            "block, switch, catch and loop",
            "const made = []; { let a = 1; made.push({ m() { return eval('a') } }) }
             switch (0) { default: let b = 2; made.push({ m() { return eval('b') } }) }
             try { throw 3 } catch (c) { made.push({ m() { return eval('c') } }) }
             for (const d of [4]) made.push({ m() { return eval('d') } });
             made.map(o => o.m()).join()",
            "1,2,3,4",
        ),
    ]);
}

#[test]
fn an_eval_in_a_field_or_a_static_block_reads_the_names_around_the_class() {
    check_values(&[
        ("field", "(function (x) { return new class { v = eval('x') } })(7).v", "7"),
        ("private field", "(function (x) { return new class { #v = eval('x'); get() { return this.#v } } })(7).get()", "7"),
        ("static field", "(function (x) { return class { static v = eval('x') } })(7).v", "7"),
        ("private static field", "(function (x) { return class { static #v = eval('x'); static get() { return this.#v } } })(7).get()", "7"),
        ("static block", "(function (x) { return class { static { this.v = eval('x') } } })(7).v", "7"),
        ("assignment", "(function (x) { new class { v = eval('x = 8') }; return x })(7)", "8"),
        ("classes in classes", "(function (x) { return class { static A = class { static v = eval('x') } } })(7).A.v", "7"),
        (
            "name of the class (test262 fields-static-class-name-binding-eval)",
            "{ class C { static now = eval('C'); static later = () => eval('C') }
               const D = C; C = null; String(D.now === D && D.later() === D) }",
            "true",
        ),
        (
            "variable that will hold the class",
            "{ let C = class { static later = () => eval('C') }; String(C.later() === C) }",
            "true",
        ),
    ]);
    check_errors(&[(
        "variable that does not hold the class yet",
        "{ let C = class { static now = eval('C') } }",
        "ReferenceError",
    )]);
}

#[test]
fn the_computed_name_of_a_method_can_contain_functions() {
    check_values(&[
        ("function", "(function (x) { return new class { [(() => x)()]() { return 7 } } })('k').k()", "7"),
        ("eval", "(function (x) { return new class { [eval('x')]() { return 7 } } })('k').k()", "7"),
        ("class", "new class { [(class { static n = 'k' }).n]() { return 7 } }().k()", "7"),
    ]);
}
