//! `structuredClone` of Boa's runtime recurses into nested values without
//! looking at the stack: a `Map` in a `Map` in a `Map`... ended the process.
//! What is nested too deeply is refused first, with the error of V8.

use std::collections::HashSet;

use boa_engine::object::JsObject;
use boa_engine::object::builtins::{JsMap, JsSet};
use boa_engine::{Context, JsNativeError, JsResult, JsValue};

/// The deepest nesting of a value that is cloned, stored or posted.
const MAX_CLONE_DEPTH: usize = 5000;

/// `__blitz_check_clone_depth(value)`: throws if `value` is nested too deeply.
pub(crate) fn check_clone_depth(
    _: &JsValue,
    args: &[JsValue],
    _: &mut Context,
) -> JsResult<JsValue> {
    if args.first().is_some_and(|value| is_nested_deeper_than(value, MAX_CLONE_DEPTH)) {
        return Err(JsNativeError::range()
            .with_message("Maximum call stack size exceeded")
            .into());
    }
    Ok(JsValue::undefined())
}

/// Whether a clone of `value` would recurse more than `max_depth` times. The
/// objects are visited in the order of the clone, each one once, without
/// recursion and without running any script (getters and proxies).
fn is_nested_deeper_than(value: &JsValue, max_depth: usize) -> bool {
    let mut to_visit: Vec<(JsObject, usize)> =
        value.as_object().map(|object| (object, 1)).into_iter().collect();
    let mut visited = HashSet::new();
    while let Some((object, depth)) = to_visit.pop() {
        if !visited.insert(object.clone()) {
            continue;
        }
        if depth > max_depth {
            return true;
        }
        let inside = objects_inside(&object).into_iter().rev();
        to_visit.extend(inside.map(|object| (object, depth + 1)));
    }
    false
}

/// The objects `object` holds: values of its data properties, entries of a
/// `Map`, elements of a `Set`.
fn objects_inside(object: &JsObject) -> Vec<JsObject> {
    let mut inside = Vec::new();
    {
        let borrowed = object.borrow();
        let properties = borrowed.properties();
        let indexed = properties.index_property_values();
        let named = borrowed.shape().keys();
        inside.extend(indexed.filter_map(|property| property.value()?.as_object()));
        inside.extend(named.iter().filter_map(|key| properties.get(key)?.value()?.as_object()));
    }
    // The callbacks never fail
    if let Ok(map) = JsMap::from_object(object.clone()) {
        let _ = map.for_each_native(|key, value| {
            inside.extend(key.as_object());
            inside.extend(value.as_object());
            Ok(())
        });
    }
    if let Ok(set) = JsSet::from_object(object.clone()) {
        let _ = set.for_each_native(|value| {
            inside.extend(value.as_object());
            Ok(())
        });
    }
    inside
}
