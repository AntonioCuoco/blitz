//! The JavaScript heap is collected when the memory of the process grows,
//! whatever takes it (Iris B7, step 5). Here the memory is a number that the
//! test decides: one test only, because the source is one per process.

use std::sync::atomic::{AtomicUsize, Ordering};

use blitz_vibey_script::set_memory_in_use_source;
use boa_engine::Context;
use boa_engine::object::{JsObject, WeakJsObject};

const MB: usize = 1 << 20;

static MEMORY_IN_USE: AtomicUsize = AtomicUsize::new(0);

fn memory_in_use() -> usize {
    MEMORY_IN_USE.load(Ordering::Relaxed)
}

/// An object that nothing holds, not collected yet.
fn dropped_object() -> WeakJsObject {
    JsObject::with_null_proto().downgrade()
}

/// Whether creating an object, with this memory in use, frees `garbage`.
fn is_collected_at(garbage: &WeakJsObject, in_use: usize) -> bool {
    MEMORY_IN_USE.store(in_use, Ordering::Relaxed);
    let _new_object = JsObject::with_null_proto();
    !garbage.is_alive()
}

#[test]
fn garbage_is_collected_when_the_memory_in_use_grows() {
    let _context = Context::default();
    let garbage = dropped_object();
    assert!(
        !is_collected_at(&garbage, 4096 * MB),
        "without a source, the memory in use is unknown"
    );

    MEMORY_IN_USE.store(0, Ordering::Relaxed);
    assert!(set_memory_in_use_source(memory_in_use));
    assert!(!set_memory_in_use_source(|| 0), "the first source stays");

    let kept = JsObject::with_null_proto();
    let kept_weakly = kept.downgrade();
    assert!(!is_collected_at(&garbage, 63 * MB));
    assert!(is_collected_at(&garbage, 64 * MB));
    assert!(kept_weakly.is_alive(), "it is not garbage");

    // 64 MB are still in use: the next collection is 64 MB further.
    let garbage = dropped_object();
    assert!(!is_collected_at(&garbage, 127 * MB));
    assert!(is_collected_at(&garbage, 128 * MB));
}
