//! Tests for freeing WebAssembly (Iris B3, step 6): the stores of instances
//! script let go are freed, what script still reaches stays and keeps
//! working, and closing a document takes its wasm with it.

use blitz_dom::DocumentConfig;
use blitz_vibey_script::ScriptDocument;

fn doc() -> ScriptDocument {
    let mut doc = ScriptDocument::from_html("<p>x</p>", DocumentConfig::default());
    doc.execute_scripts();
    doc
}

/// `wat` as a JS expression: a Uint8Array of the module's bytes
fn bytes(wat: &str) -> String {
    let binary = wat::parse_str(wat).expect("valid wat");
    format!("new Uint8Array([{}])", binary.iter().map(u8::to_string).collect::<Vec<_>>().join(","))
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

/// A module exporting a memory of one page (64 KiB) and a function
const WITH_MEMORY: &str = r#"(module
    (memory (export "mem") 1)
    (func (export "read") (result i32) i32.const 0 i32.load8_u))"#;

/// A module importing a memory and a JS function
const IMPORTS_MEMORY: &str = r#"(module
    (import "env" "mem" (memory 1))
    (import "env" "tell" (func $tell (param i32)))
    (func (export "first") (result i32) i32.const 0 i32.load8_u)
    (func (export "report") i32.const 0 i32.load8_u call $tell))"#;

/// A module exporting a mutable global
const WITH_GLOBAL: &str = r#"(module (global (export "g") (mut i32) (i32.const 1)))"#;

/// A module importing a memory and a mutable global
const IMPORTS_BOTH: &str = r#"(module
    (import "env" "mem" (memory 1))
    (import "env" "g" (global (mut i32))))"#;

/// A module importing a function and calling it
const CALLS_IMPORT: &str = r#"(module
    (import "env" "f" (func $f (result i32)))
    (func (export "twice") (result i32) call $f call $f i32.add))"#;

fn define_modules(doc: &mut ScriptDocument) {
    eval(
        doc,
        &format!(
            "globalThis.withMemory = new WebAssembly.Module({});
             globalThis.importsMemory = new WebAssembly.Module({});
             globalThis.withGlobal = new WebAssembly.Module({});
             globalThis.importsBoth = new WebAssembly.Module({});
             globalThis.callsImport = new WebAssembly.Module({});",
            bytes(WITH_MEMORY),
            bytes(IMPORTS_MEMORY),
            bytes(WITH_GLOBAL),
            bytes(IMPORTS_BOTH),
            bytes(CALLS_IMPORT)
        ),
    );
}

#[test]
fn an_instance_let_go_frees_its_store_and_memory() {
    let mut doc = doc();
    define_modules(&mut doc);
    let before = doc.memory_counts();
    eval(&mut doc, "for (let i = 0; i < 20; i++) new WebAssembly.Instance(withMemory).exports.read();");
    let during = doc.memory_counts();
    assert_eq!(during.wasm_stores, before.wasm_stores + 20);
    assert_eq!(during.wasm_memory_bytes, before.wasm_memory_bytes + 20 * 65_536);
    doc.collect_detached_nodes();
    let after = doc.memory_counts();
    assert_eq!(after.wasm_stores, before.wasm_stores);
    assert_eq!(after.wasm_memories, before.wasm_memories);
    assert_eq!(after.wasm_memory_bytes, before.wasm_memory_bytes);
}

#[test]
fn what_script_still_reaches_stays_and_works() {
    let mut doc = doc();
    define_modules(&mut doc);
    eval(
        &mut doc,
        "globalThis.keptMemory = new WebAssembly.Instance(withMemory).exports.mem;
         globalThis.keptFunction = new WebAssembly.Instance(withMemory).exports.read;
         globalThis.keptInstance = new WebAssembly.Instance(withMemory);
         new Uint8Array(keptMemory.buffer)[0] = 42;",
    );
    doc.collect_detached_nodes();
    assert_eq!(
        eval(&mut doc, "[new Uint8Array(keptMemory.buffer)[0], keptFunction(), keptInstance.exports.read()].join(',')"),
        "42,0,0"
    );
}

#[test]
fn instances_sharing_a_memory_stay_while_one_of_them_lives() {
    let mut doc = doc();
    define_modules(&mut doc);
    eval(
        &mut doc,
        "globalThis.seen = [];
         {
             const first = new WebAssembly.Instance(withMemory);
             new Uint8Array(first.exports.mem.buffer)[0] = 7;
             globalThis.second = new WebAssembly.Instance(importsMemory, {
                 env: { mem: first.exports.mem, tell: (v) => seen.push(v) },
             });
         }",
    );
    let shared = doc.memory_counts();
    doc.collect_detached_nodes();
    assert_eq!(doc.memory_counts().wasm_stores, shared.wasm_stores, "one group, still reached");
    assert_eq!(eval(&mut doc, "second.exports.report(); second.exports.first() + ':' + seen.join()"), "7:7");
    eval(&mut doc, "delete globalThis.second;");
    doc.collect_detached_nodes();
    assert_eq!(doc.memory_counts().wasm_stores, shared.wasm_stores - 1);
}

#[test]
fn an_import_that_closes_over_its_instance_does_not_keep_it() {
    let mut doc = doc();
    define_modules(&mut doc);
    let before = doc.memory_counts();
    eval(
        &mut doc,
        "for (let i = 0; i < 10; i++) {
             let instance;
             instance = new WebAssembly.Instance(callsImport, { env: { f: () => instance.exports.twice.length + 1 } });
             instance.exports.twice();
         }",
    );
    doc.collect_detached_nodes();
    assert_eq!(doc.memory_counts().wasm_stores, before.wasm_stores);
}

#[test]
fn functions_cross_between_groups_through_javascript() {
    let mut doc = doc();
    define_modules(&mut doc);
    let shown = eval(
        &mut doc,
        &format!(
            "const source = new WebAssembly.Instance(new WebAssembly.Module({}));
             const user = new WebAssembly.Instance(callsImport, {{ env: {{ f: source.exports.five }} }});
             const table = new WebAssembly.Table({{ element: 'anyfunc', initial: 1 }});
             table.set(0, source.exports.five);
             [user.exports.twice(), table.get(0)()].join(',')",
            bytes(r#"(module (func (export "five") (result i32) i32.const 5))"#)
        ),
    );
    assert_eq!(shown, "10,5");
}

#[test]
fn imports_from_two_instances_cannot_be_linked() {
    let mut doc = doc();
    define_modules(&mut doc);
    let shown = eval(
        &mut doc,
        "try {
             new WebAssembly.Instance(importsBoth, { env: {
                 mem: new WebAssembly.Instance(withMemory).exports.mem,
                 g: new WebAssembly.Instance(withGlobal).exports.g,
             } });
             'linked'
         } catch (error) { error.name }",
    );
    assert_eq!(shown, "LinkError");
}

#[test]
fn objects_made_by_script_link_together() {
    let mut doc = doc();
    define_modules(&mut doc);
    let shown = eval(
        &mut doc,
        "const mem = new WebAssembly.Memory({ initial: 1 });
         const g = new WebAssembly.Global({ value: 'i32', mutable: true }, 3);
         new Uint8Array(mem.buffer)[0] = 9;
         const linked = new WebAssembly.Instance(importsBoth, { env: { mem, g } });
         typeof linked.exports + ':' + new Uint8Array(mem.buffer)[0]",
    );
    assert_eq!(shown, "object:9");
}

#[test]
fn modules_let_go_are_freed() {
    let mut doc = doc();
    let before = doc.memory_counts();
    eval(
        &mut doc,
        &format!("for (let i = 0; i < 30; i++) new WebAssembly.Module({});", bytes(WITH_MEMORY)),
    );
    assert_eq!(doc.memory_counts().wasm_modules, before.wasm_modules + 30);
    doc.collect_detached_nodes();
    assert_eq!(doc.memory_counts().wasm_modules, before.wasm_modules);
}

#[test]
fn many_instances_let_go_are_collected_by_the_normal_sweep_by_their_memory() {
    let mut doc = doc();
    define_modules(&mut doc);
    doc.collect_detached_nodes();
    let before = doc.memory_counts();
    // 450 × 64 KiB: more than the 26 MiB that call for a collection
    eval(&mut doc, "for (let i = 0; i < 450; i++) new WebAssembly.Instance(withMemory);");
    doc.free_detached_nodes();
    // What is left waits below the 26 MiB that call for a collection (Boa's
    // own collector may already have run during the loop, and the sweep
    // frees what it found dead)
    let after = doc.memory_counts();
    assert!(after.wasm_memory_bytes - before.wasm_memory_bytes < 26 << 20, "{after:?}");
    assert!(after.wasm_stores < before.wasm_stores + 450, "{after:?}");
}

#[test]
fn a_new_document_starts_without_the_wasm_of_the_last_one() {
    let first_counts = {
        let mut first = doc();
        define_modules(&mut first);
        eval(&mut first, "globalThis.kept = new WebAssembly.Instance(withMemory);");
        first.memory_counts()
    };
    assert!(first_counts.wasm_stores >= 1 && first_counts.wasm_modules >= 5);
    let second = doc();
    let counts = second.memory_counts();
    assert_eq!((counts.wasm_stores, counts.wasm_modules, counts.wasm_memories), (0, 0, 0));
}

#[test]
fn made_up_handles_are_refused() {
    let mut doc = doc();
    let shown = eval(
        &mut doc,
        "const results = [];
         const attempt = (f) => { try { f(); results.push('accepted'); } catch (e) { results.push(e.name); } };
         attempt(() => __blitz_wasm_call(1e300, []));
         attempt(() => __blitz_wasm_call(-1, []));
         attempt(() => __blitz_wasm_call('x', []));
         attempt(() => __blitz_wasm_call(123456789, []));
         attempt(() => __blitz_wasm_memory_buffer(16777217));
         attempt(() => __blitz_wasm_table_get(NaN, 0));
         attempt(() => __blitz_wasm_global_get({}));
         attempt(() => __blitz_wasm_instantiate(99999, []));
         attempt(() => __blitz_wasm_module_exports(0.5));
         attempt(() => __blitz_wasm_compile(new ArrayBuffer(8)));
         results.join(',')",
    );
    let names: Vec<&str> = shown.split(',').collect();
    assert_eq!(names.len(), 10, "{shown}");
    assert!(names.iter().all(|name| *name != "accepted"), "{shown}");
}
