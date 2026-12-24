//! `Array.prototype.fill` and the typed `fill` write their elements all at
//! once when nobody can tell the difference (Iris B7, step 5). These are the
//! cases where somebody could, and those where the elements change kind.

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
fn an_array_is_filled_as_if_one_element_at_a_time() {
    check_values(&[
        (
            "numbers",
            r#"new Array(3).fill(1).join();"#,
            "1,1,1",
        ),
        (
            "range",
            r#"[1,2,3,4].fill(9, 1, 3).join();"#,
            "1,9,9,4",
        ),
        (
            "widen float",
            r#"[1,2,3].fill(.5, 1, 2).join();"#,
            "1,0.5,3",
        ),
        (
            "widen object",
            r#"[1,2,3].fill('x', 1, 2).join();"#,
            "1,x,3",
        ),
        (
            "floats to string",
            r#"[1.5,2.5].fill('x', 1).join();"#,
            "1.5,x",
        ),
        (
            "grow the end",
            r#"{ let a = [1,2];
              a.length = 4;
              a.fill(7, 2);
              a.join() + ",length " + a.length }"#,
            "1,2,7,7,length 4",
        ),
        (
            "hole before start",
            r#"{ let a = new Array(4);
              a.fill(7, 2);
              a.join() + (0 in a ? "!" : "") }"#,
            ",,7,7",
        ),
        (
            "hole in the middle",
            r#"{ let a = [1,,3];
              a.fill(5).join() }"#,
            "5,5,5",
        ),
        (
            "frozen, nothing to write",
            r#"Object.freeze([1,2]).fill(3, 2).join();"#,
            "1,2",
        ),
        (
            "not extensible, full",
            r#"Object.preventExtensions([1,2]).fill(4).join();"#,
            "4,4",
        ),
        (
            "setter on Array.prototype",
            r#"{ let seen = 0; Object.defineProperty(Array.prototype, 1, { set(v) { seen = v }, get() { return 2 }, configurable: true });
              let a = new Array(2); a[0] = 1;
              a.fill(7, 1);
              let r = a.join() + ",seen " + seen;
              delete Array.prototype[1]; r }"#,
            "1,2,seen 7",
        ),
        (
            "setter on Object.prototype",
            r#"{ let seen = 0; Object.defineProperty(Object.prototype, 0, { set(v) { seen = v }, configurable: true });
              new Array(1).fill(7);
              delete Object.prototype[0]; seen }"#,
            "7",
        ),
        (
            "subclass with a proxy prototype",
            r#"{ let sets = 0;
              class A extends Array {} Object.setPrototypeOf(A.prototype, new Proxy(Array.prototype, { set(t, k, v, r) { sets++; return Reflect.set(t, k, v, r) } }));
              new A(3).fill(1); sets }"#,
            "3",
        ),
        (
            "length shortened by the argument",
            r#"{ let a = [1,2,3,4];
              a.fill(9, { valueOf() { a.length = 2; return 0 } });
              [a[0], a[1], '', a.length === 4 ? 9 : a.length].join() }"#,
            "9,9,,9",
        ),
        (
            "same object",
            r#"{ let o = {};
              let a = new Array(3).fill(o); a[0] === o && a[2] === o && a.length === 3 }"#,
            "true",
        ),
        (
            "negative zero",
            r#"Object.is([1,2].fill(-0)[1], -0);"#,
            "true",
        ),
        (
            "NaN",
            r#"Number.isNaN(new Array(5).fill(NaN)[4]);"#,
            "true",
        ),
        (
            "array-like",
            r#"{ let o = Array.prototype.fill.call({ length: 3 }, 1);
              [o.length, o[0], o[1], o[2]].join() }"#,
            "3,1,1,1",
        ),
        (
            "keys and length after fill",
            r#"{ let a = new Array(3).fill(0);
              a.length + "," + Object.keys(a) }"#,
            "3,0,1,2",
        ),
        (
            "push after fill",
            r#"{ let a = new Array(2).fill(0);
              a.push('x');
              a.join() }"#,
            "0,0,x",
        ),
    ]);
}

#[test]
fn a_typed_array_is_filled_with_its_own_kind_of_number() {
    check_values(&[
        (
            "typed",
            r#"new Uint8Array(4).fill(7, 1, 3).join();"#,
            "0,7,7,0",
        ),
        (
            "typed all kinds",
            r#"[Int8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array].every(T => new T(20001).fill(3).every(v => v === 3)) ? "3,3,3" : "no";"#,
            "3,3,3",
        ),
        (
            "typed BigInt",
            r#"String(new BigInt64Array(1000).fill(5n)[999]);"#,
            "5",
        ),
        (
            "typed clamped",
            r#"new Uint8ClampedArray(3).fill(1000)[2];"#,
            "255",
        ),
        (
            "typed with offset",
            r#"{ let b = new ArrayBuffer(5);
              new Uint8Array(b, 2, 2).fill(1);
              new Uint8Array(b).join() }"#,
            "0,0,1,1,0",
        ),
        (
            "typed shared",
            r#"new Uint8Array(new SharedArrayBuffer(2)).fill(2).join();"#,
            "2,2",
        ),
        (
            "typed one element and none",
            r#"new Uint16Array(1).fill(6)[0] + "," + new Uint16Array(0).fill(6).length;"#,
            "6,0",
        ),
        (
            "typed tracking resized",
            r#"{ let b = new ArrayBuffer(8, { maxByteLength: 16 });
              let t = new Uint8Array(b);
              t.fill({ valueOf() { b.resize(4); return 1 } });
              t.join() }"#,
            "1,1,1,1",
        ),
    ]);
}

#[test]
fn what_cannot_be_filled_throws() {
    check_errors(&[
        (
            "frozen",
            r#"Object.freeze([1,2]).fill(3);"#,
            "TypeError",
        ),
        (
            "not extensible with holes",
            r#"Object.preventExtensions(new Array(3)).fill(1);"#,
            "TypeError",
        ),
        (
            "too many",
            r#"new Array(4294967295).fill({});"#,
            "RangeError: Invalid array length",
        ),
        (
            "typed resized by the argument",
            r#"{ let b = new ArrayBuffer(8, { maxByteLength: 16 });
              let t = new Uint8Array(b, 0, 8);
              t.fill({ valueOf() { b.resize(4); return 1 } }) }"#,
            "TypeError",
        ),
    ]);
}
