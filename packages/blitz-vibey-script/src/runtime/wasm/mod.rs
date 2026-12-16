//! `WebAssembly`, run by wasmi (an interpreter in Rust); the JavaScript API
//! is in `bootstrap/wasm.js`.
//!
//! The state belongs to the document ([`WasmPage`], in the runtime state), so
//! closing a document drops its modules and stores. Inside a document, wasm
//! objects live in groups that are freed when JavaScript no longer reaches
//! them: see [`page`]. Memories are copied between wasm and JavaScript at
//! every crossing: see [`memory_sync`].
//!
//! JS functions given as imports become host functions (the JS function is
//! kept by the group's owner, the host function only holds its index).
//! Re-entrancy: while wasm runs, its store is borrowed by the call; host
//! functions note their `Caller` so that JS code they run (which may call
//! wasm of the same group again, or read a memory) uses the store through it.

mod convert;
mod memory_sync;
mod page;

use std::rc::Rc;

use boa_engine::object::builtins::{AlignedVec, JsArray, JsArrayBuffer};
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsValue, js_string};
use wasmi::{AsContextMut, Caller, Extern, ExternType, Func, FuncType, Global, Linker, Memory, MemoryType, Table, TableType, Val, ValType};

use convert::{default_val, from_js, func_handle, func_to_js, kind_name, ref_to_val, results_to_js, to_js, val_to_ref, val_type, val_type_name};
use memory_sync::{sync_from_js, sync_to_js};
pub(crate) use page::WasmPage;
use page::{Group, GroupId, GroupOwner, Handle, Host};

/// The document's WebAssembly state
fn page_of(context: &mut Context) -> JsResult<Rc<WasmPage>> {
    Ok(crate::dom::dom_ctx(context)?.state.borrow().wasm.clone())
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

/// A number argument as a count or position (negative and NaN become 0)
fn index(args: &[JsValue], i: usize, context: &mut Context) -> JsResult<u64> {
    Ok(arg(args, i).to_number(context)? as u64)
}

/// A handle argument: a number naming a wasm object
fn handle_arg(args: &[JsValue], i: usize, what: &str) -> JsResult<Handle> {
    arg(args, i)
        .as_number()
        .and_then(Handle::from_number)
        .ok_or_else(|| JsNativeError::typ().with_message(format!("not a {what}")).into())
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

/// `[handle, owner]`, for the objects JS makes with a constructor
fn handle_with_owner(handle: Handle, owner: JsObject, context: &mut Context) -> JsValue {
    JsArray::from_iter([handle.to_js(), owner.into()], context).into()
}

// ---------------------------------------------------------------------- calls

/// Call a wasm function of `group` with JS arguments; one result as a value,
/// several as an array.
fn call_func(page: &WasmPage, group: &Group, func: Func, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ty = page.with_store(group, |store| func.ty(&store))?;
    let mut inputs = Vec::with_capacity(ty.params().len());
    for (i, param) in ty.params().iter().enumerate() {
        inputs.push(from_js(page, group, &arg(args, i), *param, context)?);
    }
    let mut outputs: Vec<Val> = ty.results().iter().map(|t| default_val(*t)).collect();
    sync_from_js(page)?;
    let context_pointer = context as *mut Context;
    let previous = page.with_store(group, |mut store| std::mem::replace(&mut store.data_mut().context, context_pointer))?;
    let result = page.with_store(group, |store| func.call(store, &inputs, &mut outputs));
    page.with_store(group, |mut store| store.data_mut().context = previous)?;
    let result = result?;
    sync_to_js(page, context)?;
    if let Err(trap) = result {
        if let Some(js_error) = page.pending_error.borrow_mut().take() {
            return Err(js_error);
        }
        return Err(error("runtime", trap));
    }
    results_to_js(page, group, &outputs, context)
}

/// A host function of `group` that calls the JS function `js_index` of the
/// group's owner with the wasm arguments
fn host_func(store: impl AsContextMut<Data = Host>, group: GroupId, ty: FuncType, js_index: usize) -> Func {
    Func::new(store, ty, move |mut caller: Caller<'_, Host>, params: &[Val], results: &mut [Val]| {
        let context_pointer = caller.data().context;
        if context_pointer.is_null() {
            return Err(wasmi::Error::new("no JavaScript context"));
        }
        // SICUREZZA: set by `call_func` or `instantiate` for the duration of
        // the wasm call that is running this host function, on this thread;
        // the context outlives that call.
        let context = unsafe { &mut *context_pointer };
        let Ok(page) = page_of(context) else {
            return Err(wasmi::Error::new("no WebAssembly state"));
        };
        page.enter_host_call(group, &mut caller);
        let outcome = run_js_import(&page, group, js_index, params, results, context);
        page.leave_host_call();
        outcome.map_err(|error| {
            *page.pending_error.borrow_mut() = Some(error);
            wasmi::Error::new("JavaScript exception")
        })
    })
}

/// Keep `function` with the group's owner, for a host function to call it.
/// Returns its index.
fn keep_js_func(group: &Group, function: JsObject) -> JsResult<usize> {
    let owner = group.owner()?;
    let mut data = owner
        .downcast_mut::<GroupOwner>()
        .ok_or_else(|| JsNativeError::typ().with_message("WebAssembly group owner missing"))?;
    if data.js_funcs.len() >= page::MAX_HANDLES_PER_GROUP {
        return Err(JsNativeError::range().with_message("too many imported functions in one WebAssembly instance").into());
    }
    data.js_funcs.push(function);
    Ok(data.js_funcs.len() - 1)
}

/// A function of `group` standing for the function `handle` of another group,
/// which it calls through `wrapper`, its JS function: a wasmi function cannot
/// leave its store. (So the standing-in function is not the same JS object as
/// `wrapper` when read back from a table.)
fn func_from_other_group(page: &WasmPage, group: &Group, handle: Handle, wrapper: JsObject) -> JsResult<Func> {
    let (other_group, func) = page.func(handle)?;
    let ty = page.with_store(&other_group, |store| func.ty(&store))?;
    let js_index = keep_js_func(group, wrapper)?;
    page.with_store(group, |store| host_func(store, group.id, ty, js_index))
}

/// The body of a host function: call the JS import and convert its result
fn run_js_import(page: &WasmPage, group: GroupId, js_index: usize, params: &[Val], results: &mut [Val], context: &mut Context) -> JsResult<()> {
    let group = page.group(group)?;
    sync_to_js(page, context)?;
    let function = {
        let owner = group.owner()?;
        let data = owner.downcast_ref::<GroupOwner>().and_then(|data| data.js_funcs.get(js_index).cloned());
        data.ok_or_else(|| JsNativeError::typ().with_message("WebAssembly import missing"))?
    };
    let args = params.iter().map(|v| to_js(page, &group, v, context)).collect::<JsResult<Vec<_>>>()?;
    let value = function.call(&JsValue::undefined(), &args, context)?;
    sync_from_js(page)?;
    let types: Vec<ValType> = results.iter().map(Val::ty).collect();
    match types.len() {
        0 => {}
        1 => results[0] = from_js(page, &group, &value, types[0], context)?,
        n => {
            let iterable = value.as_object().ok_or_else(|| JsNativeError::typ().with_message("multi-value results must be iterable"))?;
            let array = JsArray::from_object(iterable.clone())?;
            for (i, ty) in types.iter().enumerate().take(n) {
                results[i] = from_js(page, &group, &array.get(i as u32, context)?, *ty, context)?;
            }
        }
    }
    Ok(())
}

// -------------------------------------------------------------------- natives

/// `__blitz_wasm_validate(buffer)`
pub(super) fn validate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let wasm = bytes(&arg(args, 0))?;
    let page = page_of(context)?;
    Ok(wasmi::Module::validate(&page.engine, &wasm).is_ok().into())
}

/// `__blitz_wasm_compile(buffer, moduleObject)` → module handle, kept while
/// `moduleObject` (the `WebAssembly.Module`) lives
pub(super) fn compile(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let wasm = bytes(&arg(args, 0))?;
    let js_object = arg(args, 1)
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("expected the WebAssembly.Module object"))?;
    let page = page_of(context)?;
    let module = wasmi::Module::new(&page.engine, &wasm).map_err(|e| error("compile", e))?;
    Ok(page.add_module(module, &js_object)?.into())
}

/// `__blitz_wasm_module_imports(module)` → `[[module, name, kind], ...]`
pub(super) fn module_imports(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let module = page_of(context)?.module(&arg(args, 0))?;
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
    let module = page_of(context)?.module(&arg(args, 0))?;
    let rows: Vec<JsValue> = module
        .exports()
        .map(|export| JsArray::from_iter([js_string!(export.name()).into(), js_string!(kind_name(export.ty())).into()], context).into())
        .collect();
    Ok(JsArray::from_iter(rows, context).into())
}

/// `__blitz_wasm_custom_sections(module, name)` → `[ArrayBuffer, ...]`
pub(super) fn custom_sections(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let module = page_of(context)?.module(&arg(args, 0))?;
    let name = arg(args, 1).to_string(context)?.to_std_string_lossy();
    let mut out = Vec::new();
    for section in module.custom_sections().filter(|s| s.name() == name) {
        out.push(JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, section.data()), context)?.into());
    }
    Ok(JsArray::from_iter(out, context).into())
}

/// An import as given by script, sorted out
enum ImportValue {
    /// A function exported by a wasm instance
    WasmFunc(Handle, JsObject),
    /// Any other callable
    JsFunc(JsObject),
    Memory(Handle),
    Table(Handle),
    Global(Handle),
    /// A number for a global import, which becomes a constant global
    GlobalValue(JsValue),
}

impl ImportValue {
    /// The group a memory, table or global import ties the instance to
    fn tied_group(&self) -> Option<GroupId> {
        match self {
            Self::Memory(handle) | Self::Table(handle) | Self::Global(handle) => Some(handle.group),
            _ => None,
        }
    }
}

/// The values given for the imports of `module`, in order, sorted out
fn read_imports(module: &wasmi::Module, provided: &JsValue, context: &mut Context) -> JsResult<Vec<ImportValue>> {
    let provided = provided.as_object().map(|o| JsArray::from_object(o.clone())).transpose()?;
    let mut values = Vec::new();
    for (i, import) in module.imports().enumerate() {
        let value = match &provided {
            Some(list) => match list.get(i as u32, context)?.as_object() {
                Some(row) => row.get(2, context)?,
                None => JsValue::undefined(),
            },
            None => JsValue::undefined(),
        };
        let link_error = |what: &str| error("link", format!("import {:?} {:?}: {what}", import.module(), import.name()));
        values.push(match import.ty() {
            ExternType::Func(_) => {
                let function = value.as_object().filter(|o| o.is_callable()).ok_or_else(|| link_error("function import requires a callable"))?;
                match func_handle(&value, context)? {
                    Some(handle) => ImportValue::WasmFunc(handle, function),
                    None => ImportValue::JsFunc(function),
                }
            }
            ExternType::Memory(_) => ImportValue::Memory(object_handle(&value, "memory", context)?.ok_or_else(|| link_error("memory import must be a WebAssembly.Memory object"))?),
            ExternType::Table(_) => ImportValue::Table(object_handle(&value, "table", context)?.ok_or_else(|| link_error("table import requires a WebAssembly.Table"))?),
            ExternType::Global(_) => match object_handle(&value, "global", context)? {
                Some(handle) => ImportValue::Global(handle),
                None if value.is_number() || value.is_bigint() => ImportValue::GlobalValue(value),
                None => return Err(link_error("global import must be a number, valid Wasm reference, or WebAssembly.Global object")),
            },
        });
    }
    Ok(values)
}

/// The group a new instance goes into: the one its memory, table and global
/// imports belong to, or a new one. Imports from two groups cannot be linked:
/// a wasmi object cannot leave its store.
fn group_for_instance(page: &WasmPage, imports: &[ImportValue]) -> JsResult<(Rc<Group>, JsObject)> {
    let mut tied: Option<GroupId> = None;
    for group in imports.iter().filter_map(ImportValue::tied_group) {
        if tied.is_some_and(|first| first != group) {
            return Err(error(
                "link",
                "the memories, tables and globals imported come from different WebAssembly instances, which Iris cannot link together",
            ));
        }
        tied = Some(group);
    }
    match tied {
        Some(id) => {
            let group = page.group(id)?;
            let owner = group.owner()?;
            Ok((group, owner))
        }
        None => page.new_group(),
    }
}

/// The wasm item for one import, in `group`'s store
fn link_item(page: &WasmPage, group: &Group, import: &wasmi::ImportType<'_>, value: ImportValue, context: &mut Context) -> JsResult<Extern> {
    let js_function = |function: JsObject| -> JsResult<Extern> {
        let ExternType::Func(ty) = import.ty() else {
            return Err(error("link", "a function given for an import that is not one"));
        };
        let js_index = keep_js_func(group, function)?;
        page.with_store(group, |store| Extern::Func(host_func(store, group.id, ty.clone(), js_index)))
    };
    Ok(match value {
        ImportValue::WasmFunc(handle, _) if handle.group == group.id => Extern::Func(page.func(handle)?.1),
        // A function of another group is called through its JS wrapper
        ImportValue::WasmFunc(_, function) | ImportValue::JsFunc(function) => js_function(function)?,
        ImportValue::Memory(handle) => Extern::Memory(page.memory(handle)?.1),
        ImportValue::Table(handle) => Extern::Table(page.table(handle)?.1),
        ImportValue::Global(handle) => Extern::Global(page.global(handle)?.1),
        ImportValue::GlobalValue(value) => {
            let ExternType::Global(ty) = import.ty() else {
                return Err(error("link", "a value given for an import that is not a global"));
            };
            let val = from_js(page, group, &value, ty.content(), context)?;
            Extern::Global(page.with_store(group, |store| Global::new(store, val, wasmi::Mutability::Const))?)
        }
    })
}

/// `__blitz_wasm_instantiate(module, imports)`: `imports` is
/// `[[module, name, value], ...]` for each import of the module, where a
/// function is a JS function (or a wasm function wrapper) and memories,
/// tables and globals are their `WebAssembly.*` objects. Returns
/// `[owner, [[name, kind, handleOrFunction], ...]]`.
pub(super) fn instantiate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let module = page.module(&arg(args, 0))?;
    let imports = read_imports(&module, &arg(args, 1), context)?;
    let (group, owner) = group_for_instance(&page, &imports)?;
    let mut linker: Linker<Host> = Linker::new(&page.engine);
    for (import, value) in module.imports().zip(imports) {
        let item = link_item(&page, &group, &import, value, context)?;
        linker.define(import.module(), import.name(), item).map_err(|e| error("link", e))?;
    }
    sync_from_js(&page)?;
    let context_pointer = context as *mut Context;
    let previous = page.with_store(&group, |mut store| std::mem::replace(&mut store.data_mut().context, context_pointer))?;
    let instance = page.with_store(&group, |store| linker.instantiate_and_start(store, &module));
    page.with_store(&group, |mut store| store.data_mut().context = previous)?;
    let instance = match instance? {
        Ok(instance) => instance,
        Err(e) => {
            if let Some(js_error) = page.pending_error.borrow_mut().take() {
                return Err(js_error);
            }
            let text = e.to_string();
            let kind = if text.contains("trap") || text.contains("unreachable") { "runtime" } else { "link" };
            return Err(error(kind, text));
        }
    };
    let exports: Vec<(String, Extern)> = page.with_store(&group, |store| instance.exports(&store).map(|e| (e.name().to_string(), e.into_extern())).collect())?;
    let mut rows = Vec::new();
    for (name, item) in exports {
        let (kind, value): (&str, JsValue) = match item {
            Extern::Func(func) => ("function", func_to_js(&page, &group, func, context)?),
            Extern::Memory(memory) => ("memory", page.add_memory(&group, memory)?.to_js()),
            Extern::Table(table) => ("table", page.add_table(&group, table)?.to_js()),
            Extern::Global(global) => ("global", page.add_global(&group, global)?.to_js()),
        };
        rows.push(JsArray::from_iter([js_string!(name.as_str()).into(), js_string!(kind).into(), value], context).into());
    }
    sync_to_js(&page, context)?;
    let rows: JsValue = JsArray::from_iter(rows, context).into();
    Ok(JsArray::from_iter([owner.into(), rows], context).into())
}

/// The handle inside a `WebAssembly.Memory`/`Table`/`Global` object
fn object_handle(value: &JsValue, kind: &str, context: &mut Context) -> JsResult<Option<Handle>> {
    let Some(object) = value.as_object() else { return Ok(None) };
    let get = context.global_object().get(js_string!("__blitz_wasm_object_handle"), context)?;
    let Some(get) = get.as_callable() else { return Ok(None) };
    let handle = get.call(&JsValue::undefined(), &[object.clone().into(), js_string!(kind).into()], context)?;
    Ok(handle.as_number().and_then(Handle::from_number))
}

/// `__blitz_wasm_call(func, args)`
pub(super) fn call(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, func) = page.func(handle_arg(args, 0, "WebAssembly function")?)?;
    let list = arg(args, 1);
    let list = list.as_object().map(|o| JsArray::from_object(o.clone())).transpose()?;
    let mut values = Vec::new();
    if let Some(list) = list {
        for i in 0..list.length(context)? {
            values.push(list.get(i as u32, context)?);
        }
    }
    call_func(&page, &group, func, &values, context)
}

/// `__blitz_wasm_func_arity(func)`
pub(super) fn func_arity(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, func) = page.func(handle_arg(args, 0, "WebAssembly function")?)?;
    Ok(page.with_store(&group, |store| func.ty(&store).params().len())?.into())
}

/// `__blitz_wasm_memory_new(initial, maximum)` (maximum < 0: none) → `[handle, owner]`
pub(super) fn memory_new(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let initial = arg(args, 0).to_number(context)? as u32;
    let maximum = arg(args, 1).to_number(context)?;
    let ty = MemoryType::new(initial, (maximum >= 0.0).then_some(maximum as u32));
    let page = page_of(context)?;
    let (group, owner) = page.page_group()?;
    let memory = page.with_store(&group, |store| Memory::new(store, ty))?.map_err(|e| JsNativeError::range().with_message(e.to_string()))?;
    let handle = page.add_memory(&group, memory)?;
    Ok(handle_with_owner(handle, owner, context))
}

/// `__blitz_wasm_memory_buffer(memory)`: the same `ArrayBuffer` until the memory changes size
pub(super) fn memory_buffer(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let handle = handle_arg(args, 0, "memory")?;
    let (group, memory) = page.memory(handle)?;
    let size = page.with_store(&group, |store| memory.data(&store).len())?;
    let existing = group.handles.borrow().memories.get(handle.index).and_then(|entry| entry.buffer.clone());
    if let Some(buffer) = existing.filter(|b| b.byte_length() == size) {
        return Ok(buffer.into());
    }
    let data = page.with_store(&group, |store| memory.data(&store).to_vec())?;
    let buffer = JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, &data), context)?;
    if let Some(entry) = group.handles.borrow_mut().memories.get_mut(handle.index) {
        entry.buffer = Some(buffer.clone());
    }
    Ok(buffer.into())
}

/// `__blitz_wasm_memory_grow(memory, pages)` → old size in pages
pub(super) fn memory_grow(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, memory) = page.memory(handle_arg(args, 0, "memory")?)?;
    let pages = index(args, 1, context)?;
    sync_from_js(&page)?;
    let old = page
        .with_store(&group, |store| memory.grow(store, pages))?
        .map_err(|_| JsNativeError::range().with_message("WebAssembly.Memory.grow(): Maximum memory size exceeded"))?;
    sync_to_js(&page, context)?;
    Ok(JsValue::from(old as f64))
}

/// `__blitz_wasm_table_new(element, initial, maximum, value)` → `[handle, owner]`
pub(super) fn table_new(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let element = val_type(&arg(args, 0).to_string(context)?.to_std_string_lossy())?;
    let initial = arg(args, 1).to_number(context)? as u32;
    let maximum = arg(args, 2).to_number(context)?;
    let page = page_of(context)?;
    let (group, owner) = page.page_group()?;
    let init = val_to_ref(from_js(&page, &group, &arg(args, 3), element, context)?);
    let ref_type = if element == ValType::FuncRef { wasmi::RefType::Func } else { wasmi::RefType::Extern };
    let ty = TableType::new(ref_type, initial, (maximum >= 0.0).then_some(maximum as u32));
    let table = page.with_store(&group, |store| Table::new(store, ty, init))?.map_err(|e| JsNativeError::range().with_message(e.to_string()))?;
    let handle = page.add_table(&group, table)?;
    Ok(handle_with_owner(handle, owner, context))
}

/// The table named by the first argument, with its group
fn table_of(args: &[JsValue], page: &WasmPage) -> JsResult<(Rc<Group>, Table)> {
    page.table(handle_arg(args, 0, "table")?)
}

/// The value type a table holds
fn table_element(page: &WasmPage, group: &Group, table: Table) -> JsResult<ValType> {
    let element = page.with_store(group, |store| table.ty(&store).element())?;
    Ok(if element == wasmi::RefType::Func { ValType::FuncRef } else { ValType::ExternRef })
}

/// `__blitz_wasm_table_info(table)` → `[length, element]`
pub(super) fn table_info(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, table) = table_of(args, &page)?;
    let size = page.with_store(&group, |store| table.size(&store))?;
    let element = if table_element(&page, &group, table)? == ValType::FuncRef { "anyfunc" } else { "externref" };
    Ok(JsArray::from_iter([JsValue::from(size as f64), js_string!(element).into()], context).into())
}

/// `__blitz_wasm_table_get(table, index)`
pub(super) fn table_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, table) = table_of(args, &page)?;
    let i = index(args, 1, context)?;
    let value = page
        .with_store(&group, |store| table.get(&store, i))?
        .ok_or_else(|| JsNativeError::range().with_message("WebAssembly.Table.get(): invalid address"))?;
    to_js(&page, &group, &ref_to_val(value), context)
}

/// `__blitz_wasm_table_set(table, index, value)`
pub(super) fn table_set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, table) = table_of(args, &page)?;
    let i = index(args, 1, context)?;
    let ty = table_element(&page, &group, table)?;
    let value = val_to_ref(from_js(&page, &group, &arg(args, 2), ty, context)?);
    page.with_store(&group, |store| table.set(store, i, value))?
        .map_err(|_| JsNativeError::range().with_message("WebAssembly.Table.set(): invalid address"))?;
    Ok(JsValue::undefined())
}

/// `__blitz_wasm_table_grow(table, delta, value)` → old length
pub(super) fn table_grow(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, table) = table_of(args, &page)?;
    let delta = index(args, 1, context)?;
    let ty = table_element(&page, &group, table)?;
    let init = val_to_ref(from_js(&page, &group, &arg(args, 2), ty, context)?);
    let old = page
        .with_store(&group, |store| table.grow(store, delta, init))?
        .map_err(|_| JsNativeError::range().with_message("WebAssembly.Table.grow(): failed to grow table"))?;
    Ok(JsValue::from(old as f64))
}

/// `__blitz_wasm_global_new(type, mutable, value)` → `[handle, owner]`
pub(super) fn global_new(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ty = val_type(&arg(args, 0).to_string(context)?.to_std_string_lossy())?;
    let mutable = arg(args, 1).to_boolean();
    let page = page_of(context)?;
    let (group, owner) = page.page_group()?;
    let value = arg(args, 2);
    let value = if value.is_undefined() { default_val(ty) } else { from_js(&page, &group, &value, ty, context)? };
    let mutability = if mutable { wasmi::Mutability::Var } else { wasmi::Mutability::Const };
    let global = page.with_store(&group, |store| Global::new(store, value, mutability))?;
    let handle = page.add_global(&group, global)?;
    Ok(handle_with_owner(handle, owner, context))
}

/// The global named by the first argument, with its group
fn global_of(args: &[JsValue], page: &WasmPage) -> JsResult<(Rc<Group>, Global)> {
    page.global(handle_arg(args, 0, "global")?)
}

/// `__blitz_wasm_global_info(global)` → `[type, mutable]`
pub(super) fn global_info(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, global) = global_of(args, &page)?;
    let ty = page.with_store(&group, |store| global.ty(&store))?;
    let mutable = ty.mutability() == wasmi::Mutability::Var;
    Ok(JsArray::from_iter([js_string!(val_type_name(ty.content())).into(), mutable.into()], context).into())
}

/// `__blitz_wasm_global_get(global)`
pub(super) fn global_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, global) = global_of(args, &page)?;
    let value = page.with_store(&group, |store| global.get(&store))?;
    to_js(&page, &group, &value, context)
}

/// `__blitz_wasm_global_set(global, value)`
pub(super) fn global_set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let page = page_of(context)?;
    let (group, global) = global_of(args, &page)?;
    let ty = page.with_store(&group, |store| global.ty(&store))?;
    if ty.mutability() != wasmi::Mutability::Var {
        return Err(JsNativeError::typ().with_message("Can't set the value of an immutable global.").into());
    }
    let value = from_js(&page, &group, &arg(args, 1), ty.content(), context)?;
    page.with_store(&group, |store| global.set(store, value))?
        .map_err(|e| JsNativeError::typ().with_message(e.to_string()))?;
    Ok(JsValue::undefined())
}
