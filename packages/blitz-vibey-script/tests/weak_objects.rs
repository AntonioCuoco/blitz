//! Tests for the weak object handles added to Boa (`JsObject::downgrade`,
//! `WeakJsObject`, see vendor/boa_engine/PATCH.md). Iris B3, step 1.

use boa_engine::object::JsObject;
use boa_engine::{Context, JsValue, Source, js_string};

fn global_object(context: &mut Context, name: &str) -> JsObject {
    context
        .global_object()
        .get(js_string!(name), context)
        .expect("global lookup")
        .as_object()
        .expect("an object")
        .clone()
}

#[test]
fn an_object_held_only_weakly_is_collected() {
    let _context = Context::default();
    let object = JsObject::with_null_proto();
    let weak = object.downgrade();
    assert!(weak.is_alive());
    drop(object);
    boa_gc::force_collect();
    assert!(!weak.is_alive());
    assert!(weak.upgrade().is_none());
}

#[test]
fn an_object_held_by_rust_survives_and_keeps_its_identity() {
    let _context = Context::default();
    let object = JsObject::with_null_proto();
    let weak = object.downgrade();
    boa_gc::force_collect();
    let upgraded = weak.upgrade().expect("still held by Rust");
    assert!(JsObject::equals(&upgraded, &object));
}

#[test]
fn an_object_held_by_javascript_survives_until_released() {
    let mut context = Context::default();
    context
        .eval(Source::from_bytes("globalThis.kept = { marker: 42 };"))
        .expect("script runs");
    let weak = global_object(&mut context, "kept").downgrade();
    boa_gc::force_collect();
    let upgraded = weak.upgrade().expect("still held by JavaScript");
    let marker = upgraded.get(js_string!("marker"), &mut context).expect("property");
    assert_eq!(marker, JsValue::new(42));
    drop(upgraded);

    context.eval(Source::from_bytes("delete globalThis.kept;")).expect("script runs");
    boa_gc::force_collect();
    assert!(weak.upgrade().is_none(), "released by JavaScript");
}

#[test]
fn a_cycle_held_only_weakly_is_collected() {
    let mut context = Context::default();
    let first = JsObject::with_null_proto();
    let second = JsObject::with_null_proto();
    first
        .set(js_string!("other"), second.clone(), false, &mut context)
        .expect("set");
    second
        .set(js_string!("other"), first.clone(), false, &mut context)
        .expect("set");
    let weak_first = first.downgrade();
    let weak_second = second.downgrade();
    drop((first, second));
    boa_gc::force_collect();
    assert!(!weak_first.is_alive());
    assert!(!weak_second.is_alive());
}

#[test]
fn a_weak_handle_does_not_keep_alive_what_its_object_references() {
    let mut context = Context::default();
    let holder = JsObject::with_null_proto();
    let inner = JsObject::with_null_proto();
    holder
        .set(js_string!("inner"), inner.clone(), false, &mut context)
        .expect("set");
    let weak_holder = holder.downgrade();
    let weak_inner = inner.downgrade();
    drop((holder, inner));
    boa_gc::force_collect();
    assert!(!weak_holder.is_alive());
    assert!(!weak_inner.is_alive());
}
