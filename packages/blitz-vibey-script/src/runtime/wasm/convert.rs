//! Values between JavaScript and WebAssembly. Functions and `externref`s
//! belong to a group (see [`super::page`]): converting them needs it.

use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsNativeError, JsResult, JsValue, js_string};
use wasmi::{ExternType, Func, Nullable, Ref, Val, ValType};

use super::page::{Group, GroupOwner, Handle, WasmPage};

pub(super) fn kind_name(ty: &ExternType) -> &'static str {
    match ty {
        ExternType::Func(_) => "function",
        ExternType::Memory(_) => "memory",
        ExternType::Table(_) => "table",
        ExternType::Global(_) => "global",
    }
}

pub(super) fn val_type_name(ty: ValType) -> &'static str {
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

pub(super) fn val_type(name: &str) -> JsResult<ValType> {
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

pub(super) fn default_val(ty: ValType) -> Val {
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

pub(super) fn val_to_ref(value: Val) -> Ref {
    match value {
        Val::FuncRef(f) => Ref::Func(f),
        Val::ExternRef(e) => Ref::Extern(e),
        _ => Ref::Func(Nullable::Null),
    }
}

pub(super) fn ref_to_val(value: Ref) -> Val {
    match value {
        Ref::Func(f) => Val::FuncRef(f),
        Ref::Extern(e) => Val::ExternRef(e),
    }
}

/// A wasm function of `group` as JS: the wrapper `wasm.js` keeps for its
/// handle, tied to the group's owner
pub(super) fn func_to_js(page: &WasmPage, group: &Group, func: Func, context: &mut Context) -> JsResult<JsValue> {
    let handle = page.add_func(group, func)?;
    let owner = group.owner()?;
    let wrap = context.global_object().get(js_string!("__blitz_wasm_func"), context)?;
    let wrap = wrap.as_callable().ok_or_else(|| JsNativeError::typ().with_message("wasm bootstrap missing"))?;
    wrap.call(&JsValue::undefined(), &[handle.to_js(), owner.into()], context)
}

/// The handle of a wasm function wrapper, if `value` is one
pub(super) fn func_handle(value: &JsValue, context: &mut Context) -> JsResult<Option<Handle>> {
    let Some(object) = value.as_object() else { return Ok(None) };
    let handle = object.get(js_string!("__blitzWasmHandle"), context)?;
    Ok(handle.as_number().and_then(Handle::from_number))
}

pub(super) fn to_js(page: &WasmPage, group: &Group, value: &Val, context: &mut Context) -> JsResult<JsValue> {
    Ok(match value {
        Val::I32(v) => JsValue::from(*v),
        Val::I64(v) => JsValue::from(boa_engine::JsBigInt::new(*v)),
        Val::F32(v) => JsValue::from(f64::from(f32::from(*v))),
        Val::F64(v) => JsValue::from(f64::from(*v)),
        Val::V128(_) => return Err(JsNativeError::typ().with_message("type incompatibility when transforming from/to JS").into()),
        Val::FuncRef(Nullable::Null) | Val::ExternRef(Nullable::Null) => JsValue::null(),
        Val::FuncRef(Nullable::Val(func)) => func_to_js(page, group, *func, context)?,
        Val::ExternRef(Nullable::Val(extern_ref)) => {
            let index = page.with_store(group, |store| extern_ref.data(&store).downcast_ref::<usize>().copied())?;
            let owner = group.owner()?;
            let held = owner.downcast_ref::<GroupOwner>().and_then(|data| index.and_then(|i| data.externs.get(i).cloned()));
            held.unwrap_or_default()
        }
    })
}

pub(super) fn from_js(page: &WasmPage, group: &Group, value: &JsValue, ty: ValType, context: &mut Context) -> JsResult<Val> {
    Ok(match ty {
        ValType::I32 => Val::I32(value.to_i32(context)?),
        ValType::I64 => Val::I64(value.to_big_int64(context)?),
        ValType::F32 => Val::F32((value.to_number(context)? as f32).into()),
        ValType::F64 => Val::F64(value.to_number(context)?.into()),
        ValType::V128 => return Err(JsNativeError::typ().with_message("type incompatibility when transforming from/to JS").into()),
        ValType::FuncRef => {
            if value.is_null() {
                return Ok(Val::FuncRef(Nullable::Null));
            }
            let handle = func_handle(value, context)?
                .ok_or_else(|| JsNativeError::typ().with_message("WebAssembly function expected (only exported wasm functions can go in a funcref)"))?;
            if handle.group != group.id {
                let wrapper = value.as_object().ok_or_else(|| JsNativeError::typ().with_message("WebAssembly function expected"))?;
                return Ok(Val::FuncRef(Nullable::Val(super::func_from_other_group(page, group, handle, wrapper)?)));
            }
            Val::FuncRef(Nullable::Val(page.func(handle)?.1))
        }
        ValType::ExternRef => {
            if value.is_null() {
                return Ok(Val::ExternRef(Nullable::Null));
            }
            let owner = group.owner()?;
            let index = {
                let mut data = owner
                    .downcast_mut::<GroupOwner>()
                    .ok_or_else(|| JsNativeError::typ().with_message("WebAssembly group owner missing"))?;
                if data.externs.len() >= super::page::MAX_HANDLES_PER_GROUP {
                    return Err(JsNativeError::range().with_message("too many externref values in one instance").into());
                }
                data.externs.push(value.clone());
                data.externs.len() - 1
            };
            Val::ExternRef(Nullable::Val(page.with_store(group, |store| wasmi::ExternRef::new(store, index))?))
        }
    })
}

/// Several results as a JS array, one as a value, none as `undefined`
pub(super) fn results_to_js(page: &WasmPage, group: &Group, outputs: &[Val], context: &mut Context) -> JsResult<JsValue> {
    match outputs {
        [] => Ok(JsValue::undefined()),
        [one] => to_js(page, group, one, context),
        many => {
            let values = many.iter().map(|v| to_js(page, group, v, context)).collect::<JsResult<Vec<_>>>()?;
            Ok(JsArray::from_iter(values, context).into())
        }
    }
}
