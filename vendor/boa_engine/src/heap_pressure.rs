//! Iris patch: collections which know how much memory is really in use.
//!
//! `boa_gc` decides when to collect from the size of its boxes alone. What
//! hangs from them (the elements of an array, the bytes of an `ArrayBuffer`, a
//! long string, the table of a map) is not counted, so a script which drops
//! big arrays piles up gigabytes of garbage behind a few bytes of boxes, until
//! an allocation is refused and the process ends.
//!
//! The embedder knows better: its global allocator can count every byte. It
//! gives a function returning that number ([`set_memory_in_use_source`]), and
//! the heap is collected when the memory grew enough since the last time.
//! Without a source nothing changes.

use std::cell::Cell;
use std::sync::OnceLock;

/// The least growth worth a collection.
const MIN_GROWTH: usize = 64 << 20;

static MEMORY_IN_USE: OnceLock<fn() -> usize> = OnceLock::new();

thread_local! {
    /// The collections of this thread's heap.
    static SCHEDULE: Cell<Schedule> = const { Cell::new(Schedule { due_at: MIN_GROWTH }) };
}

/// Tell the engine how to know the bytes the process has in use now. The
/// function is called for every new object: it must be very cheap, and must not
/// use the engine. Returns `false`, and changes nothing, if there is already a
/// source.
pub fn set_memory_in_use_source(memory_in_use: fn() -> usize) -> bool {
    MEMORY_IN_USE.set(memory_in_use).is_ok()
}

/// When the memory in use is worth a collection.
#[derive(Clone, Copy, Debug)]
struct Schedule {
    due_at: usize,
}

impl Schedule {
    /// The next collection, when `in_use` bytes are not garbage. The growth is
    /// a share of them, so that all the collections of a heap which only grows
    /// cost in proportion to its final size, and not to its square.
    fn after_collection(in_use: usize) -> Self {
        Self {
            due_at: in_use.saturating_add((in_use / 2).max(MIN_GROWTH)),
        }
    }

    /// Whether a collection is worth it now. If the memory fell a lot since the
    /// last one (a big image was freed) the next one is brought forward: only
    /// when it is more than twice too far, or a page which keeps taking and
    /// giving back a big block would collect every time.
    fn is_due(&mut self, in_use: usize) -> bool {
        if in_use >= self.due_at {
            return true;
        }
        let from_here = Self::after_collection(in_use);
        if self.due_at / 2 > from_here.due_at {
            *self = from_here;
        }
        false
    }
}

/// Collect the heap if the memory in use grew enough. To be called where
/// `Gc::new` is about to be called, which may collect as well: whatever is safe
/// there is safe here.
#[inline]
pub(crate) fn collect_if_due() {
    let Some(memory_in_use) = MEMORY_IN_USE.get() else {
        return;
    };
    let is_due = SCHEDULE.with(|schedule| {
        let mut updated = schedule.get();
        let is_due = updated.is_due(memory_in_use());
        schedule.set(updated);
        is_due
    });
    if is_due {
        collect_and_plan_the_next(*memory_in_use);
    }
}

#[cold]
#[inline(never)]
fn collect_and_plan_the_next(memory_in_use: fn() -> usize) {
    boa_gc::force_collect();
    SCHEDULE.with(|schedule| schedule.set(Schedule::after_collection(memory_in_use())));
}

/// Try `allocate`; if there is no memory, free the garbage and try once more.
pub(crate) fn collect_and_retry<T, E>(
    mut allocate: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    allocate().or_else(|_| {
        boa_gc::force_collect();
        allocate()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: usize = 1 << 20;

    #[test]
    fn the_first_collection_waits_for_the_least_growth() {
        let mut schedule = Schedule { due_at: MIN_GROWTH };
        assert!(!schedule.is_due(MIN_GROWTH - 1));
        assert!(schedule.is_due(MIN_GROWTH));
    }

    #[test]
    fn the_growth_is_a_share_of_the_memory_in_use() {
        assert_eq!(Schedule::after_collection(0).due_at, 64 * MB);
        assert_eq!(Schedule::after_collection(100 * MB).due_at, 164 * MB);
        assert_eq!(Schedule::after_collection(1000 * MB).due_at, 1500 * MB);
        assert_eq!(Schedule::after_collection(usize::MAX).due_at, usize::MAX);
    }

    #[test]
    fn a_heap_which_only_grows_collects_few_times() {
        let mut schedule = Schedule { due_at: MIN_GROWTH };
        let mut collections = 0;
        for in_use in (0..4096).map(|megabytes| megabytes * MB) {
            if schedule.is_due(in_use) {
                collections += 1;
                schedule = Schedule::after_collection(in_use);
            }
        }
        assert!((5..=12).contains(&collections), "{collections}");
    }

    #[test]
    fn a_big_block_given_back_brings_the_next_collection_forward() {
        let mut schedule = Schedule::after_collection(2000 * MB);
        assert!(!schedule.is_due(50 * MB));
        assert_eq!(schedule.due_at, 114 * MB);
    }

    #[test]
    fn a_block_taken_and_given_back_again_and_again_collects_once() {
        let mut schedule = Schedule::after_collection(50 * MB);
        let mut collections = 0;
        for in_use in [150 * MB, 50 * MB].into_iter().cycle().take(100) {
            if schedule.is_due(in_use) {
                collections += 1;
                schedule = Schedule::after_collection(in_use);
            }
        }
        assert_eq!(collections, 1);
    }

    #[test]
    fn a_refused_allocation_is_tried_twice_at_most() {
        let mut attempts = 0;
        let second = collect_and_retry(|| {
            attempts += 1;
            if attempts == 2 { Ok(attempts) } else { Err("full") }
        });
        assert_eq!(second, Ok(2));

        attempts = 0;
        let refused: Result<(), _> = collect_and_retry(|| {
            attempts += 1;
            Err("full")
        });
        assert_eq!((refused, attempts), (Err("full"), 2));
    }
}
