//! `WebAssembly`, run by wasmi (an interpreter in Rust); the JavaScript API
//! is in `bootstrap/wasm.js`.
//!
//! Modules, memories, tables, globals and functions live in one wasmi store
//! per thread and are handed to JavaScript as numeric handles. JS functions
//! given as imports become host functions (the JS function is kept in a list
//! here, the host function only holds its index).
//!
//! Memory: Boa's `ArrayBuffer` cannot point into wasmi's memory, so each
//! memory that JavaScript has looked at (`memory.buffer`) is copied across
//! whenever execution crosses between JS and wasm: JS → wasm before a call,
//! wasm → JS after it (and around calls from wasm into JS imports). Results
//! are the same as sharing; it costs a copy per crossing.
//!
//! Re-entrancy: while wasm runs, the store is borrowed by the call; host
//! functions get it back through their `Caller`, and a pointer to that caller
//! (`CURRENT`) lets JS code they run (which may call wasm again or read a
//! memory) use it.

use std::cell::{Cell, RefCell};

use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsValue, js_string};
use wasmi::{AsContextMut, Caller, Engine, Extern, ExternType, Func, Global, Linker, Memory, MemoryType, Module, Nullable, Ref, Store, StoreContextMut, Table, TableType, Val, ValType};

/// Data of the store: the JS context, valid during a call from JS.
struct Host {
    context: *mut Context,
}

struct MemoryEntry {
    memory: Memory,
    /// The `ArrayBuffer` JavaScript sees, once it asked for it.
    buffer: Option<JsArrayBuffer>,
}

#[derive(Default)]
struct Handles {
    modules: Vec<Module>,
    funcs: Vec<Func>,
    memories: Vec<MemoryEntry>,
    tables: Vec<Table>,
    globals: Vec<Global>,
    /// JS functions imported by modules.
    js_funcs: Vec<JsObject>,
    /// Values held by `externref`s.
    externs: Vec<JsValue>,
}

thread_local! {
    static ENGINE: Engine = Engine::default();
    static STORE: RefCell<Option<Store<Host>>> = const { RefCell::new(None) };
    static HANDLES: RefCell<Handles> = RefCell::new(Handles::default());
    /// The `Caller` of the host function running now, if any.
    static CURRENT: Cell<*mut ()> = const { Cell::new(std::ptr::null_mut()) };
    /// A JS exception thrown by an import, to rethrow after the wasm call unwinds.
    static PENDING: RefCell<Option<JsError>> = const { RefCell::new(None) };
}

/// Run `f` with the store: the running host function's caller, or the
/// thread's store.
fn with_store<R>(f: impl FnOnce(StoreContextMut<'_, Host>) -> R) -> R {
    let current = CURRENT.with(Cell::get);
    if !current.is_null() {
        // SAFETY: CURRENT points to the `Caller` of the host function on the
        // stack below us; it is reset before that function returns, and only
        // this thread runs wasm.
        let caller = unsafe { &mut *(current as *mut Caller<'_, Host>) };
        return f(caller.as_context_mut());
    }
    STORE.with(|store| {
        let mut store = store.borrow_mut();
        let store = store.get_or_insert_with(|| ENGINE.with(|engine| Store::new(engine, Host { context: std::ptr::null_mut() })));
        f(store.as_context_mut())
    })
}

/// How many modules and memories this thread's wasm store holds
pub(crate) fn handle_counts() -> (usize, usize) {
    handles(|h| (h.modules.len(), h.memories.len()))
}

fn handles<R>(f: impl FnOnce(&mut Handles) -> R) -> R {
    HANDLES.with(|h| f(&mut h.borrow_mut()))
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

fn index(args: &[JsValue], i: usize, context: &mut Context) -> JsResult<usize> {
    Ok(arg(args, i).to_number(context)? as usize)
}

/// Errors the JS side turns into `WebAssembly.CompileError`, `LinkError` or `RuntimeError`.
fn error(kind: &str, message: impl std::fmt::Display) -> JsError {
    JsNativeError::error().with_message(format!("__wasm_{kind}__:{message}")).into()
}

fn bytes(value: &JsValue) -> JsResult<Vec<u8>> {
    let object = value.as_object().ok_or_else(|| JsNativeError::typ().with_message("expected an ArrayBuffer"))?;
    let buffer = JsArrayBuffer::from_object(object.clone())?;
    Ok(buffer.data().map(|d| d.to_vec()).unwrap_or_default())
}

fn kind_name(ty: &ExternType) -> &'static str {
    match ty {
        ExternType::Func(_) => "function",
        ExternType::Memory(_) => "memory",
        ExternType::Table(_) => "table",
        ExternType::Global(_) => "global",
    }
}

// ------------------------------------------------------------ value conversion

fn val_type_name(ty: ValType) -> &'static str {
    match ty {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
        ValType::V128 => "v128",
        ValType::FuncRef => "anyfunc",
        ValType::ExternRef => "externref",
    }
}

fn val_type(name: &str) -> JsResult<ValType> {
    Ok(match name {
        "i32" => ValType::I32,
        "i64" => ValType::I64,
        "f32" => ValType::F32,
        "f64" => ValType::F64,
        "anyfunc" | "funcref" => ValType::FuncRef,
        "externref" => ValType::ExternRef,
        other => return Err(JsNativeError::typ().with_message(format!("invalid value type '{other}'")).into()),
    })
}

/// A wasm function as JS: the wrapper `wasm.js` keeps for its handle.
fn func_to_js(func: Func, context: &mut Context) -> JsResult<JsValue> {
    let handle = handles(|h| {
        h.funcs.push(func);
        h.funcs.len() - 1
    });
    let wrap = context.global_object().get(js_string!("__blitz_wasm_func"), context)?;
    let wrap = wrap.as_callable().ok_or_else(|| JsNativeError::typ().with_message("wasm bootstrap missing"))?;
    wrap.call(&JsValue::undefined(), &[JsValue::from(handle as f64)], context)
}

fn to_js(value: &Val, context: &mut Context) -> JsResult<JsValue> {
    Ok(match value {
        Val::I32(v) => JsValue::from(*v),
        Val::I64(v) => JsValue::from(boa_engine::JsBigInt::new(*v)),
        Val::F32(v) => JsValue::from(f64::from(f32::from(*v))),
        Val::F64(v) => JsValue::from(f64::from(*v)),
        Val::V128(_) => return Err(JsNativeError::typ().with_message("type incompatibility when transforming from/to JS").into()),
        Val::FuncRef(Nullable::Null) | Val::ExternRef(Nullable::Null) => JsValue::null(),
        Val::FuncRef(Nullable::Val(func)) => func_to_js(*func, context)?,
        Val::ExternRef(Nullable::Val(extern_ref)) => {
            let index = with_store(|store| extern_ref.data(&store).downcast_ref::<usize>().copied());
            index.and_then(|i| handles(|h| h.externs.get(i).cloned())).unwrap_or_default()
        }
    })
}

/// The handle of a wasm function wrapper, if `value` is one.
fn func_handle(value: &JsValue, context: &mut Context) -> JsResult<Option<usize>> {
    let Some(object) = value.as_object() else { return Ok(None) };
    let handle = object.get(js_string!("__blitzWasmHandle"), context)?;
    Ok(if handle.is_undefined() { None } else { Some(handle.to_number(context)? as usize) })
}

fn from_js(value: &JsValue, ty: ValType, context: &mut Context) -> JsResult<Val> {
    Ok(match ty {
        ValType::I32 => Val::I32(value.to_i32(context)?),
        ValType::I64 => Val::I64(value.to_big_int64(context)?),
        ValType::F32 => Val::F32((value.to_number(context)? as f32).into()),
        ValType::F64 => Val::F64(value.to_number(context)?.into()),
        ValType::V128 => return Err(JsNativeError::typ().with_message("type incompatibility when transforming from/to JS").into()),
        ValType::FuncRef => {
            if value.is_null() {
                Val::FuncRef(Nullable::Null)
            } else {
                let handle = func_handle(value, context)?
                    .ok_or_else(|| JsNativeError::typ().with_message("WebAssembly function expected (only exported wasm functions can go in a funcref)"))?;
                let func = handles(|h| h.funcs.get(handle).copied()).ok_or_else(|| JsNativeError::typ().with_message("unknown wasm function"))?;
                Val::FuncRef(Nullable::Val(func))
            }
        }
        ValType::ExternRef => {
            if value.is_null() {
                Val::ExternRef(Nullable::Null)
            } else {
                let index = handles(|h| {
                    h.externs.push(value.clone());
                    h.externs.len() - 1
                });
                Val::ExternRef(Nullable::Val(with_store(|store| wasmi::ExternRef::new(store, index))))
            }
        }
    })
}

fn default_val(ty: ValType) -> Val {
    match ty {
        ValType::I32 => Val::I32(0),
        ValType::I64 => Val::I64(0),
        ValType::F32 => Val::F32(0f32.into()),
        ValType::F64 => Val::F64(0f64.into()),
        ValType::V128 => Val::V128(wasmi::V128::from(0u128)),
        ValType::FuncRef => Val::FuncRef(Nullable::Null),
        ValType::ExternRef => Val::ExternRef(Nullable::Null),
    }
}

// ---------------------------------------------------------------- memory sync

/// wasm memory → the `ArrayBuffer`s JS holds (a new one if the size changed;
/// the old one is detached, as after `grow` in browsers).
fn sync_to_js(context: &mut Context) -> JsResult<()> {
    let entries: Vec<(usize, Memory, JsArrayBuffer)> =
        handles(|h| h.memories.iter().enumerate().filter_map(|(i, m)| m.buffer.clone().map(|b| (i, m.memory, b))).collect());
    for (i, memory, buffer) in entries {
        let data = with_store(|store| memory.data(&store).to_vec());
        if buffer.byte_length() == data.len() {
            if let Some(mut target) = buffer.data_mut() {
                target.copy_from_slice(&data);
                continue;
            }
        }
        let _ = buffer.detach(&JsValue::undefined());
        let fresh = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &data), context)?;
        handles(|h| h.memories[i].buffer = Some(fresh));
    }
    Ok(())
}

/// JS `ArrayBuffer`s → wasm memory.
fn sync_from_js() {
    let entries: Vec<(Memory, JsArrayBuffer)> =
        handles(|h| h.memories.iter().filter_map(|m| m.buffer.clone().map(|b| (m.memory, b))).collect());
    for (memory, buffer) in entries {
        let Some(source) = buffer.data().map(|d| d.to_vec()) else { continue };
        with_store(|store| {
            let target = memory.data_mut(store);
            if target.len() == source.len() {
                target.copy_from_slice(&source);
            }
        });
    }
}

// ---------------------------------------------------------------------- calls

/// Call a wasm function with JS arguments; one result as a value, several as
/// an array.
fn call_func(func: Func, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ty = with_store(|store| func.ty(&store));
    let mut inputs = Vec::with_capacity(ty.params().len());
    for (i, param) in ty.params().iter().enumerate() {
        inputs.push(from_js(&arg(args, i), *param, context)?);
    }
    let mut outputs: Vec<Val> = ty.results().iter().map(|t| default_val(*t)).collect();
    sync_from_js();
    let previous = with_store(|mut store| std::mem::replace(&mut store.data_mut().context, context as *mut Context));
    let result = with_store(|store| func.call(store, &inputs, &mut outputs));
    with_store(|mut store| store.data_mut().context = previous);
    sync_to_js(context)?;
    if let Err(trap) = result {
        if let Some(js_error) = PENDING.with(|p| p.borrow_mut().take()) {
            return Err(js_error);
        }
        return Err(error("runtime", trap));
    }
    match outputs.len() {
        0 => Ok(JsValue::undefined()),
        1 => to_js(&outputs[0], context),
        _ => {
            let values = outputs.iter().map(|v| to_js(v, context)).collect::<JsResult<Vec<_>>>()?;
            Ok(JsArray::from_iter(values, context).into())
        }
    }
}

/// A host function that calls the JS function `js_index` with the wasm arguments.
fn host_func(store: StoreContextMut<'_, Host>, ty: wasmi::FuncType, js_index: usize) -> Func {
    Func::new(store, ty, move |mut caller: Caller<'_, Host>, params: &[Val], results: &mut [Val]| {
        let context_ptr = caller.data().context;
        if context_ptr.is_null() {
            return Err(wasmi::Error::new("no JavaScript context"));
        }
        // SAFETY: set by `call_func` for the duration of the wasm call, on this thread.
        let context = unsafe { &mut *context_ptr };
        let previous = CURRENT.with(|c| c.replace(&mut caller as *mut Caller<'_, Host> as *mut ()));
        let outcome = (|| -> JsResult<()> {
            sync_to_js(context)?;
            let function = handles(|h| h.js_funcs[js_index].clone());
            let args = params.iter().map(|v| to_js(v, context)).collect::<JsResult<Vec<_>>>()?;
            let value = function.call(&JsValue::undefined(), &args, context)?;
            sync_from_js();
            let types: Vec<ValType> = results.iter().map(Val::ty).collect();
            match types.len() {
                0 => {}
                1 => results[0] = from_js(&value, types[0], context)?,
                n => {
                    let iterable = value.as_object().ok_or_else(|| JsNativeError::typ().with_message("multi-value results must be iterable"))?;
                    let array = JsArray::from_object(iterable.clone())?;
                    for (i, ty) in types.iter().enumerate().take(n) {
                        results[i] = from_js(&array.get(i as u32, context)?, *ty, context)?;
                    }
                }
            }
            Ok(())
        })();
        CURRENT.with(|c| c.set(previous));
        outcome.map_err(|error| {
            PENDING.with(|p| *p.borrow_mut() = Some(error));
            wasmi::Error::new("JavaScript exception")
        })
    })
}

// -------------------------------------------------------------------- natives

/// `__blitz_wasm_validate(buffer)`
pub(super) fn validate(_: &JsValue, args: &[JsValue], _context: &mut Context) -> JsResult<JsValue> {
    let wasm = bytes(&arg(args, 0))?;
    Ok(ENGINE.with(|engine| Module::validate(engine, &wasm).is_ok()).into())
}

/// `__blitz_wasm_compile(buffer)` → module handle
pub(super) fn compile(_: &JsValue, args: &[JsValue], _context: &mut Context) -> JsResult<JsValue> {
    let wasm = bytes(&arg(args, 0))?;
    let module = ENGINE.with(|engine| Module::new(engine, &wasm)).map_err(|e| error("compile", e))?;
    Ok(handles(|h| {
        h.modules.push(module);
        h.modules.len() - 1
    })
    .into())
}

/// `__blitz_wasm_module_imports(module)` → `[[module, name, kind], ...]`
pub(super) fn module_imports(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let module = handles(|h| h.modules.get(index(args, 0, context).unwrap_or(usize::MAX)).cloned())
        .ok_or_else(|| JsNativeError::typ().with_message("not a module"))?;
    let rows: Vec<JsValue> = module
        .imports()
        .map(|import| {
            JsArray::from_iter(
                [js_string!(import.module()).into(), js_string!(import.name()).into(), js_string!(kind_name(import.ty())).into()],
                context,
            )
            .into()
        })
        .collect();
    Ok(JsArray::from_iter(rows, context).into())
}

/// `__blitz_wasm_module_exports(module)` → `[[name, kind], ...]`
pub(super) fn module_exports(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let module = handles(|h| h.modules.get(index(args, 0, context).unwrap_or(usize::MAX)).cloned())
        .ok_or_else(|| JsNativeError::typ().with_message("not a module"))?;
    let rows: Vec<JsValue> = module
        .exports()
        .map(|export| JsArray::from_iter([js_string!(export.name()).into(), js_string!(kind_name(export.ty())).into()], context).into())
        .collect();
    Ok(JsArray::from_iter(rows, context).into())
}

/// `__blitz_wasm_custom_sections(module, name)` → `[ArrayBuffer, ...]`
pub(super) fn custom_sections(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let module = handles(|h| h.modules.get(index(args, 0, context).unwrap_or(usize::MAX)).cloned())
        .ok_or_else(|| JsNativeError::typ().with_message("not a module"))?;
    let name = arg(args, 1).to_string(context)?.to_std_string_lossy();
    let mut out = Vec::new();
    for section in module.custom_sections().filter(|s| s.name() == name) {
        out.push(JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, section.data()), context)?.into());
    }
    Ok(JsArray::from_iter(out, context).into())
}

/// `__blitz_wasm_instantiate(module, imports)`: `imports` is
/// `[[module, name, value], ...]` for each import of the module, where a
/// function is a JS function (or a wasm function wrapper) and memories,
/// tables and globals are `{ kind, handle }` objects. Returns
/// `[[name, kind, handleOrFunction], ...]`.
pub(super) fn instantiate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let module = handles(|h| h.modules.get(index(args, 0, context).unwrap_or(usize::MAX)).cloned())
        .ok_or_else(|| JsNativeError::typ().with_message("not a module"))?;
    let provided = arg(args, 1);
    let provided = provided.as_object().map(|o| JsArray::from_object(o.clone())).transpose()?;
    let mut linker: Linker<Host> = ENGINE.with(Linker::new);
    for (i, import) in module.imports().enumerate() {
        let value = match &provided {
            Some(list) => {
                let row = list.get(i as u32, context)?;
                match row.as_object() {
                    Some(row) => row.get(2, context)?,
                    None => JsValue::undefined(),
                }
            }
            None => JsValue::undefined(),
        };
        let (module_name, name) = (import.module().to_string(), import.name().to_string());
        let link_error = |what: &str| error("link", format!("import {module_name:?} {name:?}: {what}"));
        let item: Extern = match import.ty() {
            ExternType::Func(ty) => {
                if let Some(handle) = func_handle(&value, context)? {
                    Extern::Func(handles(|h| h.funcs[handle]))
                } else {
                    let function = value.as_object().filter(|o| o.is_callable()).ok_or_else(|| link_error("function import requires a callable"))?;
                    let js_index = handles(|h| {
                        h.js_funcs.push(function.clone());
                        h.js_funcs.len() - 1
                    });
                    Extern::Func(with_store(|store| host_func(store, ty.clone(), js_index)))
                }
            }
            ExternType::Memory(_) => {
                let handle = object_handle(&value, "memory", context)?.ok_or_else(|| link_error("memory import must be a WebAssembly.Memory object"))?;
                Extern::Memory(handles(|h| h.memories[handle].memory))
            }
            ExternType::Table(_) => {
                let handle = object_handle(&value, "table", context)?.ok_or_else(|| link_error("table import requires a WebAssembly.Table"))?;
                Extern::Table(handles(|h| h.tables[handle]))
            }
            ExternType::Global(ty) => match object_handle(&value, "global", context)? {
                Some(handle) => Extern::Global(handles(|h| h.globals[handle])),
                None => {
                    if !(value.is_number() || value.is_bigint()) {
                        return Err(link_error("global import must be a number, valid Wasm reference, or WebAssembly.Global object"));
                    }
                    let val = from_js(&value, ty.content(), context)?;
                    Extern::Global(with_store(|store| Global::new(store, val, wasmi::Mutability::Const)))
                }
            },
        };
        linker.define(import.module(), import.name(), item).map_err(|e| error("link", e))?;
    }
    sync_from_js();
    let previous = with_store(|mut store| std::mem::replace(&mut store.data_mut().context, context as *mut Context));
    let instance = with_store(|store| linker.instantiate_and_start(store, &module));
    with_store(|mut store| store.data_mut().context = previous);
    let instance = match instance {
        Ok(instance) => instance,
        Err(e) => {
            if let Some(js_error) = PENDING.with(|p| p.borrow_mut().take()) {
                return Err(js_error);
            }
            let text = e.to_string();
            let kind = if text.contains("trap") || text.contains("unreachable") { "runtime" } else { "link" };
            return Err(error(kind, text));
        }
    };
    let exports: Vec<(String, Extern)> = with_store(|store| instance.exports(&store).map(|e| (e.name().to_string(), e.into_extern())).collect());
    let mut rows = Vec::new();
    for (name, item) in exports {
        let (kind, value): (&str, JsValue) = match item {
            Extern::Func(func) => ("function", func_to_js(func, context)?),
            Extern::Memory(memory) => ("memory", JsValue::from(handles(|h| {
                h.memories.push(MemoryEntry { memory, buffer: None });
                h.memories.len() - 1
            }) as f64)),
            Extern::Table(table) => ("table", JsValue::from(handles(|h| {
                h.tables.push(table);
                h.tables.len() - 1
            }) as f64)),
            Extern::Global(global) => ("global", JsValue::from(handles(|h| {
                h.globals.push(global);
                h.globals.len() - 1
            }) as f64)),
        };
        rows.push(JsArray::from_iter([js_string!(name.as_str()).into(), js_string!(kind).into(), value], context).into());
    }
    sync_to_js(context)?;
    Ok(JsArray::from_iter(rows, context).into())
}

/// The handle inside a `WebAssembly.Memory`/`Table`/`Global` object.
fn object_handle(value: &JsValue, kind: &str, context: &mut Context) -> JsResult<Option<usize>> {
    let Some(object) = value.as_object() else { return Ok(None) };
    let get = context.global_object().get(js_string!("__blitz_wasm_object_handle"), context)?;
    let Some(get) = get.as_callable() else { return Ok(None) };
    let handle = get.call(&JsValue::undefined(), &[object.clone().into(), js_string!(kind).into()], context)?;
    Ok(if handle.is_number() { Some(handle.to_number(context)? as usize) } else { None })
}

/// `__blitz_wasm_call(func, args)`
pub(super) fn call(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let handle = index(args, 0, context)?;
    let func = handles(|h| h.funcs.get(handle).copied()).ok_or_else(|| JsNativeError::typ().with_message("unknown wasm function"))?;
    let list = arg(args, 1);
    let list = list.as_object().map(|o| JsArray::from_object(o.clone())).transpose()?;
    let mut values = Vec::new();
    if let Some(list) = list {
        for i in 0..list.length(context)? {
            values.push(list.get(i as u32, context)?);
        }
    }
    call_func(func, &values, context)
}

/// `__blitz_wasm_func_arity(func)`
pub(super) fn func_arity(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let handle = index(args, 0, context)?;
    let func = handles(|h| h.funcs.get(handle).copied()).ok_or_else(|| JsNativeError::typ().with_message("unknown wasm function"))?;
    Ok(with_store(|store| func.ty(&store).params().len()).into())
}

/// `__blitz_wasm_memory_new(initial, maximum)` (maximum < 0: none)
pub(super) fn memory_new(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let initial = arg(args, 0).to_number(context)? as u32;
    let maximum = arg(args, 1).to_number(context)?;
    let ty = MemoryType::new(initial, (maximum >= 0.0).then_some(maximum as u32));
    let memory = with_store(|store| Memory::new(store, ty)).map_err(|e| JsNativeError::range().with_message(e.to_string()))?;
    Ok(handles(|h| {
        h.memories.push(MemoryEntry { memory, buffer: None });
        h.memories.len() - 1
    })
    .into())
}

/// `__blitz_wasm_memory_buffer(memory)`: the same `ArrayBuffer` until the memory changes size.
pub(super) fn memory_buffer(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let handle = index(args, 0, context)?;
    let (memory, buffer) = handles(|h| h.memories.get(handle).map(|m| (m.memory, m.buffer.clone())))
        .ok_or_else(|| JsNativeError::typ().with_message("not a memory"))?;
    let size = with_store(|store| memory.data(&store).len());
    if let Some(buffer) = buffer.filter(|b| b.byte_length() == size) {
        return Ok(buffer.into());
    }
    let data = with_store(|store| memory.data(&store).to_vec());
    let buffer = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &data), context)?;
    handles(|h| h.memories[handle].buffer = Some(buffer.clone()));
    Ok(buffer.into())
}

/// `__blitz_wasm_memory_grow(memory, pages)` → old size in pages
pub(super) fn memory_grow(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let handle = index(args, 0, context)?;
    let pages = arg(args, 1).to_number(context)? as u64;
    let memory = handles(|h| h.memories.get(handle).map(|m| m.memory)).ok_or_else(|| JsNativeError::typ().with_message("not a memory"))?;
    sync_from_js();
    let old = with_store(|store| memory.grow(store, pages)).map_err(|_| JsNativeError::range().with_message("WebAssembly.Memory.grow(): Maximum memory size exceeded"))?;
    sync_to_js(context)?;
    Ok(JsValue::from(old as f64))
}

/// `__blitz_wasm_table_new(element, initial, maximum, value)`
pub(super) fn table_new(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let element = val_type(&arg(args, 0).to_string(context)?.to_std_string_lossy())?;
    let initial = arg(args, 1).to_number(context)? as u32;
    let maximum = arg(args, 2).to_number(context)?;
    let init = from_js(&arg(args, 3), element, context)?;
    let ref_type = if element == ValType::FuncRef { wasmi::RefType::Func } else { wasmi::RefType::Extern };
    let ty = TableType::new(ref_type, initial, (maximum >= 0.0).then_some(maximum as u32));
    let init = val_to_ref(init);
    let table = with_store(|store| Table::new(store, ty, init)).map_err(|e| JsNativeError::range().with_message(e.to_string()))?;
    Ok(handles(|h| {
        h.tables.push(table);
        h.tables.len() - 1
    })
    .into())
}

fn val_to_ref(value: Val) -> Ref {
    match value {
        Val::FuncRef(f) => Ref::Func(f),
        Val::ExternRef(e) => Ref::Extern(e),
        _ => Ref::Func(Nullable::Null),
    }
}

fn ref_to_val(value: Ref) -> Val {
    match value {
        Ref::Func(f) => Val::FuncRef(f),
        Ref::Extern(e) => Val::ExternRef(e),
    }
}

fn table_of(args: &[JsValue], context: &mut Context) -> JsResult<Table> {
    let handle = index(args, 0, context)?;
    handles(|h| h.tables.get(handle).copied()).ok_or_else(|| JsNativeError::typ().with_message("not a table").into())
}

/// `__blitz_wasm_table_info(table)` → `[length, element]`
pub(super) fn table_info(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let table = table_of(args, context)?;
    let (size, element) = with_store(|store| (table.size(&store), table.ty(&store).element()));
    let element = if element == wasmi::RefType::Func { "anyfunc" } else { "externref" };
    Ok(JsArray::from_iter([JsValue::from(size as f64), js_string!(element).into()], context).into())
}

/// `__blitz_wasm_table_get(table, index)`
pub(super) fn table_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let table = table_of(args, context)?;
    let i = arg(args, 1).to_number(context)? as u64;
    let value = with_store(|store| table.get(&store, i)).ok_or_else(|| JsNativeError::range().with_message("WebAssembly.Table.get(): invalid address"))?;
    to_js(&ref_to_val(value), context)
}

/// `__blitz_wasm_table_set(table, index, value)`
pub(super) fn table_set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let table = table_of(args, context)?;
    let i = arg(args, 1).to_number(context)? as u64;
    let element = with_store(|store| table.ty(&store).element());
    let ty = if element == wasmi::RefType::Func { ValType::FuncRef } else { ValType::ExternRef };
    let value = val_to_ref(from_js(&arg(args, 2), ty, context)?);
    with_store(|store| table.set(store, i, value)).map_err(|_| JsNativeError::range().with_message("WebAssembly.Table.set(): invalid address"))?;
    Ok(JsValue::undefined())
}

/// `__blitz_wasm_table_grow(table, delta, value)` → old length
pub(super) fn table_grow(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let table = table_of(args, context)?;
    let delta = arg(args, 1).to_number(context)? as u64;
    let element = with_store(|store| table.ty(&store).element());
    let ty = if element == wasmi::RefType::Func { ValType::FuncRef } else { ValType::ExternRef };
    let init = val_to_ref(from_js(&arg(args, 2), ty, context)?);
    let old = with_store(|store| table.grow(store, delta, init)).map_err(|_| JsNativeError::range().with_message("WebAssembly.Table.grow(): failed to grow table"))?;
    Ok(JsValue::from(old as f64))
}

/// `__blitz_wasm_global_new(type, mutable, value)`
pub(super) fn global_new(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ty = val_type(&arg(args, 0).to_string(context)?.to_std_string_lossy())?;
    let mutable = arg(args, 1).to_boolean();
    let value = arg(args, 2);
    let value = if value.is_undefined() { default_val(ty) } else { from_js(&value, ty, context)? };
    let mutability = if mutable { wasmi::Mutability::Var } else { wasmi::Mutability::Const };
    let global = with_store(|store| Global::new(store, value, mutability));
    Ok(handles(|h| {
        h.globals.push(global);
        h.globals.len() - 1
    })
    .into())
}

fn global_of(args: &[JsValue], context: &mut Context) -> JsResult<Global> {
    let handle = index(args, 0, context)?;
    handles(|h| h.globals.get(handle).copied()).ok_or_else(|| JsNativeError::typ().with_message("not a global").into())
}

/// `__blitz_wasm_global_info(global)` → `[type, mutable]`
pub(super) fn global_info(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let global = global_of(args, context)?;
    let ty = with_store(|store| global.ty(&store));
    let mutable = ty.mutability() == wasmi::Mutability::Var;
    Ok(JsArray::from_iter([js_string!(val_type_name(ty.content())).into(), mutable.into()], context).into())
}

/// `__blitz_wasm_global_get(global)`
pub(super) fn global_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let global = global_of(args, context)?;
    let value = with_store(|store| global.get(&store));
    to_js(&value, context)
}

/// `__blitz_wasm_global_set(global, value)`
pub(super) fn global_set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let global = global_of(args, context)?;
    let ty = with_store(|store| global.ty(&store));
    if ty.mutability() != wasmi::Mutability::Var {
        return Err(JsNativeError::typ().with_message("Can't set the value of an immutable global.").into());
    }
    let value = from_js(&arg(args, 1), ty.content(), context)?;
    with_store(|store| global.set(store, value)).map_err(|e| JsNativeError::typ().with_message(e.to_string()))?;
    Ok(JsValue::undefined())
}
