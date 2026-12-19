//! The map of animation frame callbacks (`requestAnimationFrame`), as the
//! HTML standard keeps it (Iris B4, step 4; see `Event loop.md` in Iris).
//!
//! The callbacks have ids of their own, unrelated to timer ids: clearing a
//! timer never cancels a callback, nor the other way round. A rendering
//! update runs the callbacks registered before it started, in the order they
//! were registered; those registered meanwhile wait for the next one.

use boa_engine::object::JsObject;

#[derive(Default)]
pub(crate) struct AnimationFrameCallbacks {
    /// The last id handed out; ids stay within `1..=i32::MAX`, the positive
    /// values of the WebIDL `long` that `cancelAnimationFrame` takes.
    last_id: u32,
    /// The callbacks waiting for a rendering update, in the order they were
    /// registered.
    waiting: Vec<(u32, JsObject)>,
}

impl AnimationFrameCallbacks {
    /// Register `callback` for the next rendering update. Returns its id.
    pub fn add(&mut self, callback: JsObject) -> u32 {
        loop {
            self.last_id = if self.last_id >= i32::MAX as u32 { 1 } else { self.last_id + 1 };
            if !self.waiting.iter().any(|(id, _)| *id == self.last_id) {
                break;
            }
        }
        self.waiting.push((self.last_id, callback));
        self.last_id
    }

    /// Cancel the callback `id` (`cancelAnimationFrame`). Unknown ids are
    /// ignored, as the standard asks.
    pub fn cancel(&mut self, id: u32) {
        self.waiting.retain(|(waiting_id, _)| *waiting_id != id);
    }

    /// Whether any callback waits for a rendering update.
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// The ids of the callbacks registered so far: the ones a rendering
    /// update starting now runs.
    pub fn ids(&self) -> Vec<u32> {
        self.waiting.iter().map(|(id, _)| *id).collect()
    }

    /// Take the callback `id` to run it, unless an earlier callback of the
    /// same rendering update cancelled it.
    pub fn take(&mut self, id: u32) -> Option<JsObject> {
        let index = self.waiting.iter().position(|(waiting_id, _)| *waiting_id == id)?;
        Some(self.waiting.remove(index).1)
    }

    #[cfg(test)]
    fn set_last_id(&mut self, last_id: u32) {
        self.last_id = last_id;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boa_engine::Context;
    use boa_engine::object::ObjectInitializer;

    fn some_object(context: &mut Context) -> JsObject {
        ObjectInitializer::new(context).build()
    }

    #[test]
    fn ids_start_at_one_and_follow_the_registration_order() {
        let mut context = Context::default();
        let mut callbacks = AnimationFrameCallbacks::default();
        let first = callbacks.add(some_object(&mut context));
        let second = callbacks.add(some_object(&mut context));
        assert_eq!((first, second), (1, 2));
        assert_eq!(callbacks.ids(), vec![1, 2]);
    }

    #[test]
    fn a_cancelled_callback_is_not_taken() {
        let mut context = Context::default();
        let mut callbacks = AnimationFrameCallbacks::default();
        let first = callbacks.add(some_object(&mut context));
        let second = callbacks.add(some_object(&mut context));
        let ids = callbacks.ids();
        assert!(callbacks.take(ids[0]).is_some());
        callbacks.cancel(second);
        assert!(callbacks.take(ids[1]).is_none());
        assert!(callbacks.is_empty());
        // Cancelling what already ran, or never existed, does nothing
        callbacks.cancel(first);
        callbacks.cancel(12345);
    }

    #[test]
    fn callbacks_added_after_the_snapshot_wait_for_the_next_update() {
        let mut context = Context::default();
        let mut callbacks = AnimationFrameCallbacks::default();
        callbacks.add(some_object(&mut context));
        let ids = callbacks.ids();
        let nested = callbacks.add(some_object(&mut context));
        for id in ids {
            callbacks.take(id);
        }
        assert_eq!(callbacks.ids(), vec![nested]);
    }

    #[test]
    fn ids_wrap_around_without_reusing_a_waiting_one() {
        let mut context = Context::default();
        let mut callbacks = AnimationFrameCallbacks::default();
        callbacks.set_last_id(i32::MAX as u32 - 1);
        assert_eq!(callbacks.add(some_object(&mut context)), i32::MAX as u32);
        assert_eq!(callbacks.add(some_object(&mut context)), 1);
        callbacks.set_last_id(i32::MAX as u32);
        assert_eq!(callbacks.add(some_object(&mut context)), 2);
    }
}
