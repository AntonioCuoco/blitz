//! The promises rejected without a handler, for the `unhandledrejection` and
//! `rejectionhandled` events (Iris B4, step 6; see `Event loop.md` in Iris).
//!
//! Boa tells the host about them through `HostPromiseRejectionTracker` (see
//! [`PageHooks`]): a promise rejected while it has
//! no handler, and a rejected promise that gets its first handler. The HTML
//! standard keeps two collections: the "about-to-be-notified rejected
//! promises list", which the end of every microtask checkpoint turns into a
//! task firing `unhandledrejection` for those still without a handler, and the
//! "outstanding rejected promises weak set", the promises that event was fired
//! for, so that a handler added later fires `rejectionhandled`. Both events
//! are fired by tasks, queued here in order and run by the event loop.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use boa_engine::Context;
use boa_engine::builtins::promise::{OperationType, Promise};
use boa_engine::context::HostHooks;
use boa_engine::object::builtins::JsPromise;
use boa_engine::object::{JsObject, WeakJsObject};

/// The most promises waiting for the end of the microtask checkpoint. A page
/// that rejects more without handlers in one go gets one message about the
/// extra ones, instead of an unbounded list.
pub(crate) const MAX_ABOUT_TO_BE_NOTIFIED: usize = 10_000;

/// The most promises remembered after their `unhandledrejection`, for a later
/// `rejectionhandled`. Beyond it the oldest are forgotten: a handler added to
/// them much later fires no event.
pub(crate) const MAX_OUTSTANDING_REJECTED_PROMISES: usize = 1024;

/// The most tasks of these events waiting to run. A page that adds late
/// handlers to more promises than this in one go loses the extra
/// `rejectionhandled` events.
pub(crate) const MAX_REJECTION_TASKS: usize = 4096;

/// The page's host hooks: they track the promises rejected without a handler.
#[derive(Default)]
pub(crate) struct PageHooks {
    pub(crate) promise_rejections: Rc<RefCell<PromiseRejections>>,
}

impl HostHooks for PageHooks {
    fn promise_rejection_tracker(
        &self,
        promise: &JsObject<Promise>,
        operation: OperationType,
        _context: &mut Context,
    ) {
        // Nothing holds the list while script runs; never panic if it did
        let Ok(mut rejections) = self.promise_rejections.try_borrow_mut() else {
            return;
        };
        match operation {
            OperationType::Reject => rejections.rejected(promise),
            OperationType::Handle => rejections.handled(promise),
        }
    }
}

/// A task that fires the events of rejected promises at the window.
pub(crate) enum RejectionTask {
    /// Fire `unhandledrejection` for each of these that still has no handler.
    NotifyUnhandled(Vec<JsObject<Promise>>),
    /// Fire `rejectionhandled` for this promise.
    Handled(JsObject<Promise>),
}

/// The rejected promises, as the HTML standard tracks them for one window.
#[derive(Default)]
pub(crate) struct PromiseRejections {
    /// Rejected without a handler since the end of the last checkpoint, in
    /// order of rejection.
    about_to_be_notified: Vec<JsObject<Promise>>,
    /// The members of `about_to_be_notified` which still have no handler.
    still_unhandled: HashSet<JsObject<Promise>>,
    /// The promises `unhandledrejection` was fired for, oldest first. Weak,
    /// as in the standard: a promise nobody can reach any more can never get
    /// a handler.
    outstanding: VecDeque<WeakJsObject<Promise>>,
    tasks: VecDeque<RejectionTask>,
    /// Rejections not tracked because of [`MAX_ABOUT_TO_BE_NOTIFIED`].
    untracked_rejections: usize,
    /// Promises of the engine whose rejection the engine handles itself:
    /// those of loading and evaluating a module, whose errors are reported
    /// as `error` events (see [`Self::handle_in_engine`]).
    handled_by_engine: HashSet<JsObject<Promise>>,
}

impl PromiseRejections {
    /// `HostPromiseRejectionTracker(promise, "reject")`
    pub(crate) fn rejected(&mut self, promise: &JsObject<Promise>) {
        if self.handled_by_engine.contains(promise) {
            return;
        }
        if self.about_to_be_notified.len() >= MAX_ABOUT_TO_BE_NOTIFIED {
            self.untracked_rejections += 1;
            return;
        }
        self.about_to_be_notified.push(promise.clone());
        self.still_unhandled.insert(promise.clone());
    }

    /// `HostPromiseRejectionTracker(promise, "handle")`
    pub(crate) fn handled(&mut self, promise: &JsObject<Promise>) {
        // Handled before anyone was told: nobody will be
        if self.still_unhandled.remove(promise) {
            return;
        }
        let was_outstanding = self.forget_outstanding(promise);
        if was_outstanding && self.tasks.len() < MAX_REJECTION_TASKS {
            self.tasks.push_back(RejectionTask::Handled(promise.clone()));
        }
    }

    /// The engine handles the rejection of `promise` itself, until
    /// [`Self::done_handling_in_engine`]: it never fires
    /// `unhandledrejection`, also if it was rejected already.
    pub(crate) fn handle_in_engine(&mut self, promise: &JsObject<Promise>) {
        self.still_unhandled.remove(promise);
        self.handled_by_engine.insert(promise.clone());
    }

    /// The end of [`Self::handle_in_engine`].
    pub(crate) fn done_handling_in_engine(&mut self, promise: &JsObject<Promise>) {
        self.handled_by_engine.remove(promise);
    }

    /// The end of a microtask checkpoint ("notify about rejected promises"):
    /// the promises rejected since the last one that still have no handler
    /// go to a task that fires `unhandledrejection` for them. Returns how many
    /// rejections were not tracked since the last call.
    pub(crate) fn queue_notification(&mut self) -> usize {
        let untracked = std::mem::take(&mut self.untracked_rejections);
        if self.about_to_be_notified.is_empty() {
            return untracked;
        }
        let still_unhandled = std::mem::take(&mut self.still_unhandled);
        let promises: Vec<_> = std::mem::take(&mut self.about_to_be_notified)
            .into_iter()
            .filter(|promise| still_unhandled.contains(promise))
            .collect();
        if !promises.is_empty() {
            if self.tasks.len() < MAX_REJECTION_TASKS {
                self.tasks.push_back(RejectionTask::NotifyUnhandled(promises));
            } else {
                return untracked + promises.len();
            }
        }
        untracked
    }

    /// After `unhandledrejection` was fired for `promise` and it still has no
    /// handler: a handler added later fires `rejectionhandled`.
    pub(crate) fn remember_outstanding(&mut self, promise: &JsObject<Promise>) {
        self.outstanding.retain(WeakJsObject::is_alive);
        if self.outstanding.len() >= MAX_OUTSTANDING_REJECTED_PROMISES {
            self.outstanding.pop_front();
        }
        self.outstanding.push_back(promise.downgrade());
    }

    /// Remove `promise` from the outstanding promises; `true` if it was one.
    fn forget_outstanding(&mut self, promise: &JsObject<Promise>) -> bool {
        let position = self.outstanding.iter().position(|weak| {
            weak.upgrade()
                .is_some_and(|outstanding| outstanding == *promise)
        });
        position.and_then(|index| self.outstanding.remove(index)).is_some()
    }

    /// The next task to run, in the order they were queued.
    pub(crate) fn take_task(&mut self) -> Option<RejectionTask> {
        self.tasks.pop_front()
    }

    /// How many tasks wait.
    pub(crate) fn waiting_tasks(&self) -> usize {
        self.tasks.len()
    }
}

/// The promise object of a [`JsPromise`].
pub(crate) fn promise_object(promise: &JsPromise) -> Option<JsObject<Promise>> {
    JsObject::from(promise.clone()).downcast::<Promise>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use boa_engine::{Context, Source};

    fn rejected_promise(context: &mut Context) -> JsObject<Promise> {
        let value = context
            .eval(Source::from_bytes("Promise.reject(1)"))
            .expect("the script runs");
        let object = value.as_object().expect("a promise is an object");
        object.downcast::<Promise>().unwrap_or_else(|_| panic!("not a promise"))
    }

    #[test]
    fn a_promise_handled_before_the_checkpoint_ends_queues_nothing() {
        let mut context = Context::default();
        let promise = rejected_promise(&mut context);
        let mut rejections = PromiseRejections::default();
        rejections.rejected(&promise);
        rejections.handled(&promise);
        assert_eq!(rejections.queue_notification(), 0);
        assert!(rejections.take_task().is_none());
    }

    #[test]
    fn unhandled_promises_are_notified_in_one_task_in_order() {
        let mut context = Context::default();
        let first = rejected_promise(&mut context);
        let handled = rejected_promise(&mut context);
        let second = rejected_promise(&mut context);
        let mut rejections = PromiseRejections::default();
        rejections.rejected(&first);
        rejections.rejected(&handled);
        rejections.rejected(&second);
        rejections.handled(&handled);
        rejections.queue_notification();
        let Some(RejectionTask::NotifyUnhandled(promises)) = rejections.take_task() else {
            panic!("expected one notification task");
        };
        assert!(promises == vec![first, second]);
        assert!(rejections.take_task().is_none());
        // The list starts again empty
        rejections.queue_notification();
        assert!(rejections.take_task().is_none());
    }

    #[test]
    fn a_late_handler_on_an_outstanding_promise_queues_rejectionhandled_once() {
        let mut context = Context::default();
        let promise = rejected_promise(&mut context);
        let never_notified = rejected_promise(&mut context);
        let mut rejections = PromiseRejections::default();
        rejections.remember_outstanding(&promise);
        rejections.handled(&never_notified);
        assert!(rejections.take_task().is_none());
        rejections.handled(&promise);
        assert!(matches!(rejections.take_task(), Some(RejectionTask::Handled(p)) if p == promise));
        rejections.handled(&promise);
        assert!(rejections.take_task().is_none());
    }

    #[test]
    fn rejections_past_the_cap_are_counted_not_kept() {
        let mut context = Context::default();
        let promise = rejected_promise(&mut context);
        let mut rejections = PromiseRejections::default();
        for _ in 0..MAX_ABOUT_TO_BE_NOTIFIED + 3 {
            rejections.rejected(&promise);
        }
        assert_eq!(rejections.about_to_be_notified.len(), MAX_ABOUT_TO_BE_NOTIFIED);
        assert_eq!(rejections.queue_notification(), 3);
        assert_eq!(rejections.queue_notification(), 0);
    }

    #[test]
    fn promises_handled_by_the_engine_are_never_notified() {
        let mut context = Context::default();
        let before = rejected_promise(&mut context);
        let after = rejected_promise(&mut context);
        let mut rejections = PromiseRejections::default();
        rejections.rejected(&before);
        rejections.handle_in_engine(&before);
        rejections.handle_in_engine(&after);
        rejections.rejected(&after);
        rejections.queue_notification();
        assert!(rejections.take_task().is_none());
        rejections.done_handling_in_engine(&before);
        rejections.done_handling_in_engine(&after);
        assert!(rejections.handled_by_engine.is_empty());
    }

    #[test]
    fn outstanding_promises_are_capped_oldest_first() {
        let mut context = Context::default();
        let oldest = rejected_promise(&mut context);
        let mut rejections = PromiseRejections::default();
        rejections.remember_outstanding(&oldest);
        let mut kept = Vec::new();
        for _ in 0..MAX_OUTSTANDING_REJECTED_PROMISES {
            let promise = rejected_promise(&mut context);
            rejections.remember_outstanding(&promise);
            kept.push(promise);
        }
        assert_eq!(rejections.outstanding.len(), MAX_OUTSTANDING_REJECTED_PROMISES);
        rejections.handled(&oldest);
        assert!(rejections.take_task().is_none(), "the oldest was forgotten");
        rejections.handled(&kept[0]);
        assert!(rejections.take_task().is_some());
    }

    #[test]
    fn tasks_past_the_cap_are_dropped() {
        let mut context = Context::default();
        let mut rejections = PromiseRejections::default();
        for _ in 0..MAX_REJECTION_TASKS {
            let promise = rejected_promise(&mut context);
            rejections.rejected(&promise);
            rejections.queue_notification();
        }
        assert_eq!(rejections.waiting_tasks(), MAX_REJECTION_TASKS);
        let extra = rejected_promise(&mut context);
        rejections.rejected(&extra);
        assert_eq!(rejections.queue_notification(), 1, "the extra one is reported as untracked");
        assert_eq!(rejections.waiting_tasks(), MAX_REJECTION_TASKS);
    }
}
