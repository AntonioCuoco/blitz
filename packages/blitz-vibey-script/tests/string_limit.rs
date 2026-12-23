//! No string gets longer than V8's maximum, whatever the way to build it: the
//! script gets a `RangeError` it can catch, and the process stays (Iris B7,
//! step 2).

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

/// Strings about a quarter and half as long as the limit.
/// They are made from long pieces: these tests also run without optimizations.
const LONG_STRINGS: &str = "const MAX = 2 ** 29 - 24; const quarter = 'x'.padEnd(2 ** 27); const half = 'x'.padEnd(2 ** 28);";

fn doc() -> ScriptDocument {
    ScriptDocument::from_html("<p id=p>text</p>", DocumentConfig::default())
}

/// The value of `code`, as text; it must not throw
fn value(doc: &mut ScriptDocument, code: &str) -> String {
    let shown = doc.eval_value(code).unwrap_or_else(|error| panic!("{code} threw {error}"));
    shown.trim_matches('"').to_string()
}

/// Checks that each of `ways` throws the error V8 throws, and that the page
/// goes on.
fn check_too_long(ways: &[(&str, &str)]) {
    let mut doc = doc();
    doc.eval(LONG_STRINGS);
    for (name, code) in ways {
        let started = std::time::Instant::now();
        let outcome = value(
            &mut doc,
            &format!("(() => {{ try {{ return 'length ' + ({code}).length }} catch (e) {{ return String(e) }} }})()"),
        );
        println!("{name}: {:?}", started.elapsed());
        assert_eq!(outcome, "RangeError: Invalid string length", "{name}");
    }
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    assert_eq!(value(&mut doc, "half.length"), "268435456");
}

#[test]
fn joining_strings_beyond_the_limit_throws() {
    check_too_long(&[
        ("plus", "half + half"),
        ("plus an object", "half + { toString: () => half }"),
        ("an object plus", "[half] + half"),
        ("plus and assign", "(() => { let s = half; s += s; return s })()"),
        ("template", "`${half}-${half}`"),
        ("concat", "half.concat(half)"),
        ("concat of many", "quarter.concat(quarter, quarter, quarter)"),
        ("join", "[half, half].join('')"),
        ("join with a long separator", "[1, 2, 3].join(half)"),
        ("to string", "String([half, half])"),
        ("join of a sparse array", "new Array(2 ** 30).join()"),
        ("join of an endless array", "[].join.call({ length: 2 ** 53 - 1 })"),
        ("toLocaleString", "[half, half].toLocaleString()"),
        ("typed array join", "new Uint8Array(3).join(half)"),
        ("raw", "String.raw({ raw: ['', ''] }, half) + String.raw({ raw: [half, half] })"),
        ("error", "Object.assign(new Error(half), { name: half }).toString()"),
        ("regular expression", "RegExp.prototype.toString.call({ source: half, flags: half })"),
        ("anchor", "''.padEnd(MAX).anchor('a')"),
        ("function name", "Object.defineProperty(() => 0, 'name', { value: ''.padEnd(MAX) }).bind().name"),
        ("getter name", "Object.keys({ get [''.padEnd(MAX)]() {} })"),
        ("symbol", "String(Symbol(''.padEnd(MAX)))"),
        ("tag", "Object.prototype.toString.call({ [Symbol.toStringTag]: ''.padEnd(MAX) })"),
    ]);
}

#[test]
fn stretching_a_string_beyond_the_limit_throws() {
    check_too_long(&[
        ("repeat", "half.repeat(2)"),
        ("repeat of one", "'x'.repeat(MAX + 1)"),
        ("repeat, overflowing", "half.repeat(2 ** 52)"),
        ("padStart", "''.padStart(MAX + 1)"),
        ("padEnd", "half.padEnd(2 ** 29, 'ab')"),
        ("padEnd, enormous", "'x'.padEnd(Infinity)"),
        ("replace", "half.replace('x', half)"),
        ("replace with the match", "half.replace(half, '$&$&')"),
        ("replace with what comes after", "half.replace('x', \"$'$'\")"),
        ("replace with a function", "half.replace('x', () => half)"),
        ("replaceAll", "'xx'.replaceAll('x', half)"),
        ("replaceAll with the match", "half.replaceAll(half, '$&$&')"),
        ("regular expression replace", "'xx'.replace(/x/g, half)"),
        ("regular expression replace with a group", "'x'.padEnd(2 ** 20).replace(/^([^]*)$/, '$1'.padEnd(2 ** 11, '$1'))"),
        ("stringify", "JSON.stringify(new Array(600).fill(JSON.rawJSON('\"' + 'x'.padEnd(2 ** 20) + '\"')))"),
        ("stringify with an indent", "JSON.stringify({ a: new Array(600).fill(JSON.rawJSON('\"' + 'x'.padEnd(2 ** 20) + '\"')) }, null, 10)"),
        ("big integer", "(1n << (2n ** 30n - 2n)).toString(2)"),
    ]);
}

/// The result of a function written in Rust outside Boa is checked as well.
#[test]
fn a_string_of_the_host_beyond_the_limit_throws() {
    check_too_long(&[("decoder", "new TextDecoder().decode(new Uint8Array(2 ** 29))")]);
}

#[test]
fn a_string_as_long_as_the_limit_is_allowed() {
    let mut doc = doc();
    doc.eval(LONG_STRINGS);
    assert_eq!(value(&mut doc, "var longest = half + 'x'.padEnd(2 ** 28 - 24); longest.length === MAX"), "true");
    let plus_one = "(() => { try { return longest + 'x' } catch (e) { return e.name } })()";
    assert_eq!(value(&mut doc, plus_one), "RangeError");
    assert_eq!(value(&mut doc, "(longest + '').length === MAX && [longest].join().length === MAX"), "true");
}

/// The built-ins that changed their way of building the result, on strings of
/// both encodings, with the results of Chrome.
#[test]
fn ordinary_strings_are_built_as_before() {
    let mut doc = doc();
    for (code, expected) in [
        ("['a', null, 'é', undefined, '字', 1].join('-')", "a--é--字-1"),
        ("[[1, [2]], 3] + ''", "1,2,3"),
        ("new Float32Array([1.5, NaN]).join('字')", "1.5字NaN"),
        ("'abc'.padStart(8, '12') + '|' + 'é'.padEnd(6, '字x') + '|' + 'abc'.padEnd(2)", "12121abc|é字x字x字|abc"),
        ("'字é'.repeat(3) + 'x'.repeat(0)", "字é字é字é"),
        ("'aXbX'.replaceAll('X', '[$&$`$\\'$$$1]')", "a[XabX$$1]b[XaXb$$1]"),
        ("'2026-12'.replace(/(?<y>\\d+)-(\\d+)/, '$2/$<y>$3$字')", "12/2026$3$字"),
        ("'a.b'.replace(/./g, c => c + '😀')", "a😀.😀b😀"),
        ("String.raw`\\n${1}é`", "\\\\n1é"),
        ("'a'.concat('é', 1, '字')", "aé1字"),
        ("escape('a é字')", "a%20%E9%u5B57"),
        ("encodeURIComponent('a é😀')", "a%20%C3%A9%F0%9F%98%80"),
        ("RegExp.escape('a-b.字\\n\\ud800')", "\\\\x61\\\\x2db\\\\.字\\\\n\\\\ud800"),
        ("new RegExp('/\\n\\u2028').source", "\\\\/\\\\n\\\\u2028"),
        ("'straße'.toUpperCase() + 'ΐ'.toUpperCase().length + 'İ'.toLowerCase().length", "STRASSE32"),
        ("'\\ufdfa'.normalize('NFKD').length + 'e\\u0301'.normalize()", "18é"),
        ("'x'.anchor('\"é')", "<a name=\\\"&quot;é\\\">x</a>"),
        ("(255n).toString(2) + (255n).toString(36)", "1111111173"),
        ("Object.prototype.toString.call({ [Symbol.toStringTag]: '字' })", "[object 字]"),
        ("Object.getOwnPropertyDescriptor({ get ['a é']() { return 1 } }, 'a é').get.name", "get a é"),
        ("(() => { const s = Symbol('é'); return { [s]() {} }[s].name + String(s) })()", "[é]Symbol(é)"),
        ("[].join.call({ length: 3, 1: 'b' }, '+')", "+b+"),
    ] {
        assert_eq!(value(&mut doc, code), expected, "{code}");
    }
}

#[test]
fn json_is_written_as_before() {
    let mut doc = doc();
    for (code, expected) in [
        ("JSON.stringify({ a: [1, [], {}, null, undefined], b: { c: 'é字' }, d: undefined })", r#"{"a":[1,[],{},null,null],"b":{"c":"é字"}}"#),
        ("JSON.stringify({ a: [1, [2], [], {}], b: {} }, null, 1)", "{\n \"a\": [\n  1,\n  [\n   2\n  ],\n  [],\n  {}\n ],\n \"b\": {}\n}"),
        ("JSON.stringify([[1]], null, '--')", "[\n--[\n----1\n--]\n]"),
        ("JSON.stringify({ x: 1, y: [{ x: 2, z: 3 }] }, ['y', 'x'])", r#"{"y":[{"x":2}],"x":1}"#),
        ("JSON.stringify('\\b\\t\\n\\f\\r\"\\\\\\u0001\\ud800')", r#""\b\t\n\f\r\"\\\u0001\ud800""#),
    ] {
        // Compared inside the page: how a string is shown is not at stake here
        let same = format!("{code} === {}", serde_json::to_string(expected).unwrap());
        assert_eq!(value(&mut doc, &same), "true", "{code}");
    }
    let cycle = "(() => { const a = {}; a.a = [a]; try { JSON.stringify(a) } catch (e) { return e.name + JSON.stringify([1]) } })()";
    assert_eq!(value(&mut doc, cycle), "TypeError[1]");
}
