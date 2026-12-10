//! `WebAssembly` (`bootstrap/wasm.js` + `runtime/wasm.rs`, wasmi), with
//! modules written as WebAssembly text.

use blitz_dom::{Document, DocumentConfig};
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<p>x</p>", DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// `wasm` as a JS expression: a Uint8Array of the module's bytes.
fn bytes(wat: &str) -> String {
    let binary = wat::parse_str(wat).expect("valid wat");
    format!("new Uint8Array([{}])", binary.iter().map(u8::to_string).collect::<Vec<_>>().join(","))
}

/// Run `code` (with `bytes` defined), then let tasks run until `out` is set.
fn out(doc: &mut ScriptDocument, wat: &str, code: &str) -> String {
    let code = format!("window.out = undefined; {{ const bytes = {}; {code} }}", bytes(wat));
    doc.eval_value(&code).unwrap_or_else(|e| panic!("{e}"));
    for _ in 0..100 {
        if doc.eval_value("window.out !== undefined").unwrap() == "true" {
            break;
        }
        doc.poll(None);
    }
    let value = doc.eval_value("String(window.out)").unwrap();
    assert_eq!(doc.take_js_errors(), Vec::<String>::new());
    value.trim_matches('"').to_string()
}

const ADD: &str = r#"(module (func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add))"#;

#[test]
fn modules_instances_and_calls() {
    let mut d = doc();
    assert_eq!(
        out(&mut d, ADD, "const m = new WebAssembly.Module(bytes); const i = new WebAssembly.Instance(m); \
            out = [WebAssembly.validate(bytes), WebAssembly.validate(new Uint8Array([1, 2, 3])), i.exports.add(2, 40), i.exports.add.length, \
                   WebAssembly.Module.exports(m).map((x) => x.name + ':' + x.kind).join(), String(i.exports.add(2 ** 31, 0))].join(' ')"),
        "true false 42 2 add:function -2147483648"
    );
    // The promise forms.
    assert_eq!(
        out(&mut d, ADD, "WebAssembly.instantiate(bytes).then(({ module, instance }) => WebAssembly.instantiate(module).then((again) => { out = instance.exports.add(1, 1) + again.exports.add(3, 3) }))"),
        "8"
    );
    assert_eq!(
        out(&mut d, ADD, "WebAssembly.instantiateStreaming(Promise.resolve(new Response(bytes, { headers: { 'content-type': 'application/wasm' } }))).then(({ instance }) => { out = instance.exports.add(20, 22) })"),
        "42"
    );
}

#[test]
fn imports_calls_into_js_and_errors() {
    let mut d = doc();
    let wat = r#"(module
        (import "env" "log" (func $log (param i32)))
        (import "env" "twice" (func $twice (param i32) (result i32)))
        (func (export "run") (param i32) (result i32)
            local.get 0 call $log
            local.get 0 call $twice)
        (func (export "boom") unreachable))"#;
    assert_eq!(
        out(&mut d, wat, "const seen = []; const { instance } = { instance: new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { log: (v) => seen.push(v), twice: (v) => v * 2 } }) }; \
            const r = instance.exports.run(21); let trap; try { instance.exports.boom() } catch (e) { trap = e instanceof WebAssembly.RuntimeError } \
            out = [r, seen.join(), trap].join(' ')"),
        "42 21 true"
    );
    // A JS exception thrown by an import goes through wasm unchanged.
    assert_eq!(
        out(&mut d, wat, "const i = new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { log() { throw new Error('da JS') }, twice: (v) => v } }); \
            try { i.exports.run(1) } catch (e) { out = e.message }"),
        "da JS"
    );
    // Bad bytes and missing imports.
    assert_eq!(
        out(&mut d, wat, "const errors = []; try { new WebAssembly.Module(new Uint8Array([0, 97, 115, 109, 9])) } catch (e) { errors.push(e.name) } \
            try { new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: {} }) } catch (e) { errors.push(e.name) } \
            WebAssembly.compile(new Uint8Array([1])).catch((e) => { errors.push(e instanceof WebAssembly.CompileError); out = errors.join() })"),
        "CompileError,LinkError,true"
    );
}

#[test]
fn memory_is_shared_both_ways() {
    let mut d = doc();
    let wat = r#"(module
        (memory (export "mem") 1 4)
        (data (i32.const 0) "Iris")
        (func (export "bump") (param i32) local.get 0 local.get 0 i32.load8_u i32.const 1 i32.add i32.store8)
        (func (export "read") (param i32) (result i32) local.get 0 i32.load8_u))"#;
    assert_eq!(
        out(&mut d, wat, "const { exports: e } = new WebAssembly.Instance(new WebAssembly.Module(bytes)); \
            const text = () => new TextDecoder().decode(new Uint8Array(e.mem.buffer, 0, 4)); const first = text(); \
            e.bump(0); const afterWasm = text(); new Uint8Array(e.mem.buffer)[1] = 65; const seenByWasm = e.read(1); \
            const old = e.mem.buffer; const pages = e.mem.grow(1); \
            out = [first, afterWasm, seenByWasm, pages, old.byteLength, e.mem.buffer.byteLength, e.mem instanceof WebAssembly.Memory].join(' ')"),
        "Iris Jris 65 1 0 131072 true"
    );
    // A memory made in JS and imported.
    let wat = r#"(module (import "js" "mem" (memory 1)) (func (export "put") (param i32 i32) local.get 0 local.get 1 i32.store8))"#;
    assert_eq!(
        out(&mut d, wat, "const mem = new WebAssembly.Memory({ initial: 1, maximum: 2 }); const i = new WebAssembly.Instance(new WebAssembly.Module(bytes), { js: { mem } }); \
            i.exports.put(10, 99); out = new Uint8Array(mem.buffer)[10] + ' ' + mem.buffer.byteLength"),
        "99 65536"
    );
}

#[test]
fn tables_globals_and_reentrancy() {
    let mut d = doc();
    let wat = r#"(module
        (import "env" "back" (func $back (result i32)))
        (table (export "tbl") 2 funcref)
        (global (export "counter") (mut i32) (i32.const 5))
        (global (export "big") (mut i64) (i64.const 9007199254740993))
        (func $seven (result i32) i32.const 7)
        (func (export "callBack") (result i32) call $back i32.const 1 i32.add)
        (func (export "inc") (result i32) global.get 0 i32.const 1 i32.add global.set 0 global.get 0)
        (func (export "pick") (param i32) (result i32) local.get 0 call_indirect (result i32))
        (elem (i32.const 0) $seven))"#;
    assert_eq!(
        out(&mut d, wat, "let i; i = new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { back: () => i.exports.inc() * 10 } }); const e = i.exports; \
            const fromTable = e.tbl.get(0)(); e.tbl.set(1, e.inc); const viaIndirect = e.pick(1); \
            const reentrant = e.callBack(); e.counter.value = 100; const afterSet = e.inc(); \
            out = [fromTable, viaIndirect, reentrant, afterSet, e.tbl.length, typeof e.big.value, e.big.value].join(' ')"),
        "7 6 71 101 2 bigint 9007199254740993"
    );
    // Globals and tables made in JS.
    assert_eq!(
        out(&mut d, ADD, "const g = new WebAssembly.Global({ value: 'i32', mutable: true }, 3); g.value = g.value + 1; \
            const t = new WebAssembly.Table({ element: 'anyfunc', initial: 1 }); const add = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.add; t.set(0, add); \
            let err; try { new WebAssembly.Global({ value: 'i32' }, 1).value = 2 } catch (e) { err = e.name } \
            out = [g.value, t.get(0)(5, 6), t.grow(2), t.length, err].join(' ')"),
        "4 11 1 3 TypeError"
    );
}
