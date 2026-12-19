//! The list of active timers (`setTimeout`, `setInterval`), as the HTML
//! standard's "timer initialization steps" keep it (Iris B4, step 3; see `Event loop.md` in Iris).
//!
//! Timers fall due in order of deadline, then of creation ("run steps after a
//! timeout"): two timers with the same deadline run in the order they were
//! set. Each one is a task of its own, taken from the list only when it runs,
//! so a timer cleared by an earlier one never runs. A timer set by a timer
//! callback is one level deeper; from the sixth level down its timeout is at
//! least 4 ms, also for an interval rescheduling itself.

use std::collections::{BTreeSet, HashMap};

use blitz_traits::time::Timestamp;
use boa_engine::object::JsObject;
use boa_engine::{JsString, JsValue};
use web_time::Duration;

/// Above this timer nesting level a timeout is at least
/// [`NESTED_TIMEOUT_MINIMUM`] (the HTML standard's "greater than 5").
const MAX_UNCLAMPED_NESTING_LEVEL: u32 = 5;

/// The shortest timeout of a deeply nested timer.
const NESTED_TIMEOUT_MINIMUM: Duration = Duration::from_millis(4);

/// How often the timers of a hidden page run, at most (as in Chrome for
/// pages in the background).
const HIDDEN_PAGE_TIMER_INTERVAL: Duration = Duration::from_secs(1);

/// What a timer runs: a function, or code to compile as a classic script
/// (`setTimeout("code")`).
#[derive(Clone)]
pub(crate) enum TimerHandler {
    Function(JsObject),
    Code(JsString),
}

/// What kind of timer it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TimerKind {
    Timeout,
    /// Rescheduled after each run with the timeout it was set with.
    Interval,
}

/// One active timer.
struct Timer {
    /// Its place among the timers with the same deadline: timers set later
    /// have a higher sequence number.
    sequence: u64,
    deadline: Timestamp,
    /// The timeout it was set with, before the nesting clamp: an interval
    /// reschedules itself with it.
    timeout: Duration,
    kind: TimerKind,
    /// The timer nesting level of the task that runs it.
    nesting_level: u32,
    handler: TimerHandler,
    args: Vec<JsValue>,
}

/// A timer taken from the list to run now.
pub(crate) struct DueTimer {
    pub id: u32,
    pub sequence: u64,
    pub nesting_level: u32,
    pub handler: TimerHandler,
    pub args: Vec<JsValue>,
}

/// The order of the timers waiting for their deadline: deadline, then
/// sequence number, then id.
type TimerOrderKey = (Timestamp, u64, u32);

#[derive(Default)]
pub(crate) struct TimerQueue {
    /// The last id handed out; ids stay within `1..=i32::MAX`, the positive
    /// values of the WebIDL `long` that `clearTimeout` takes.
    last_id: u32,
    next_sequence: u64,
    /// The active timers by id, including the one running: clearing an
    /// interval inside its own callback stops it.
    active: HashMap<u32, Timer>,
    /// The timers waiting for their deadline, in the order they fall due.
    waiting: BTreeSet<TimerOrderKey>,
    /// The timer nesting level of the timer task whose callback is running,
    /// if one is (the HTML standard's "currently running task is a task that
    /// was created by this algorithm").
    running_task_nesting_level: Option<u32>,
    /// When the last round of timers ran while the page was hidden.
    last_round_while_hidden: Option<Timestamp>,
}

impl TimerQueue {
    /// Add a timer that runs `handler` after `timeout` from `now`, clamped by
    /// the nesting level of the timer task running now, if any. Returns its id.
    pub fn add(
        &mut self,
        now: Timestamp,
        timeout: Duration,
        kind: TimerKind,
        handler: TimerHandler,
        args: Vec<JsValue>,
    ) -> u32 {
        let id = self.unused_id();
        let parent_nesting_level = self.running_task_nesting_level.unwrap_or(0);
        let timer = Timer {
            sequence: 0,
            deadline: now + clamped_timeout(timeout, parent_nesting_level),
            timeout,
            kind,
            nesting_level: parent_nesting_level.saturating_add(1),
            handler,
            args,
        };
        self.schedule(id, timer);
        id
    }

    /// Stop the timer `id` (`clearTimeout`, `clearInterval`). Unknown ids are
    /// ignored, as the standard asks.
    pub fn remove(&mut self, id: u32) {
        if let Some(timer) = self.active.remove(&id) {
            self.waiting.remove(&(timer.deadline, timer.sequence, id));
        }
    }

    /// The sequence number the next timer will get: timers set from here on
    /// are not in a round of timers started now (see [`Self::take_next_due`]).
    pub fn sequence_mark(&self) -> u64 {
        self.next_sequence
    }

    /// The deadline of the timer which is due soonest (if any)
    pub fn next_deadline(&self) -> Option<Timestamp> {
        self.waiting.first().map(|(deadline, _, _)| *deadline)
    }

    /// When the next round of timers may run: at the soonest deadline, but
    /// on a hidden page no sooner than a second after the last round.
    pub fn next_round(&self, page_hidden: bool) -> Option<Timestamp> {
        let deadline = self.next_deadline()?;
        match self.last_round_while_hidden {
            Some(last) if page_hidden => Some(deadline.max(last + HIDDEN_PAGE_TIMER_INTERVAL)),
            _ => Some(deadline),
        }
    }

    /// A round of timers ran at `now`.
    pub fn note_round(&mut self, now: Timestamp, page_hidden: bool) {
        self.last_round_while_hidden = page_hidden.then_some(now);
    }

    /// Take the timer that is due first at `now`, if it was set before
    /// `sequence_mark`. It stays active while it runs; call
    /// [`Self::finish`] when it has.
    pub fn take_next_due(&mut self, now: Timestamp, sequence_mark: u64) -> Option<DueTimer> {
        let &(deadline, sequence, id) = self.waiting.first()?;
        // Timers set during the round come after every timer due before it
        // (their key is larger), so stopping at the first is enough.
        if deadline > now || sequence >= sequence_mark {
            return None;
        }
        self.waiting.pop_first();
        let timer = self.active.get(&id)?;
        Some(DueTimer {
            id,
            sequence,
            nesting_level: timer.nesting_level,
            handler: timer.handler.clone(),
            args: timer.args.clone(),
        })
    }

    /// The timer task `timer` starts (`Some`) or stops (`None`) running its
    /// callback: timers set meanwhile take their nesting level from it.
    pub fn set_running_task(&mut self, timer: Option<&DueTimer>) {
        self.running_task_nesting_level = timer.map(|timer| timer.nesting_level);
    }

    /// The timer `timer` has run: an interval is set again, unless its
    /// callback cleared it; any other timer is no longer active.
    pub fn finish(&mut self, timer: &DueTimer, now: Timestamp) {
        let still_active = self
            .active
            .get(&timer.id)
            .is_some_and(|active| active.sequence == timer.sequence);
        if !still_active {
            return;
        }
        let Some(mut ran) = self.active.remove(&timer.id) else { return };
        if ran.kind != TimerKind::Interval {
            return;
        }
        // Like browsers, the next run keeps the beat of the deadlines and
        // skips the ones already missed: a slow callback does not make the
        // interval run several times in a row.
        let interval = clamped_timeout(ran.timeout, ran.nesting_level);
        ran.deadline = next_interval_deadline(ran.deadline, interval, now);
        ran.nesting_level = ran.nesting_level.saturating_add(1);
        self.schedule(timer.id, ran);
    }

    /// Put `timer` in the list under `id`, after every timer already there
    /// with the same deadline.
    fn schedule(&mut self, id: u32, mut timer: Timer) {
        timer.sequence = self.next_sequence;
        self.next_sequence += 1;
        self.waiting.insert((timer.deadline, timer.sequence, id));
        self.active.insert(id, timer);
    }

    /// An id in `1..=i32::MAX` that no active timer has.
    fn unused_id(&mut self) -> u32 {
        loop {
            self.last_id = if self.last_id >= i32::MAX as u32 { 1 } else { self.last_id + 1 };
            if !self.active.contains_key(&self.last_id) {
                return self.last_id;
            }
        }
    }
}

/// The timeout of a timer set at `nesting_level`: from the sixth level down
/// it is at least 4 ms.
fn clamped_timeout(timeout: Duration, nesting_level: u32) -> Duration {
    if nesting_level > MAX_UNCLAMPED_NESTING_LEVEL {
        timeout.max(NESTED_TIMEOUT_MINIMUM)
    } else {
        timeout
    }
}

/// The first deadline after `now` on the beat of `deadline` plus whole
/// `interval`s, or `now` for a zero interval.
fn next_interval_deadline(deadline: Timestamp, interval: Duration, now: Timestamp) -> Timestamp {
    if interval.is_zero() {
        return now.max(deadline);
    }
    let behind = now - deadline;
    let missed_beats = behind.as_nanos() / interval.as_nanos();
    let beats = u32::try_from(missed_beats.saturating_add(1)).unwrap_or(u32::MAX);
    deadline + interval.saturating_mul(beats)
}

/// The timeout argument of `setTimeout` and `setInterval`, already converted
/// as a WebIDL `long` (wrapping modulo 2^32): negative values mean zero.
pub(crate) fn timeout_from_webidl_long(timeout_ms: i32) -> Duration {
    Duration::from_millis(u64::try_from(timeout_ms).unwrap_or(0))
}

/// The id argument of `clearTimeout`, `clearInterval` and
/// `cancelAnimationFrame`, already converted as a WebIDL `long`: ids are
/// positive, anything else names nothing.
pub(crate) fn positive_id_from_webidl_long(id: i32) -> Option<u32> {
    u32::try_from(id).ok().filter(|id| *id > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_ms(ms: u64) -> Timestamp {
        Timestamp::from_duration(Duration::from_millis(ms))
    }

    fn ms_since_origin(timestamp: Timestamp) -> u64 {
        timestamp.since_origin().as_millis() as u64
    }

    fn code(text: &str) -> TimerHandler {
        TimerHandler::Code(JsString::from(text))
    }

    fn add_timeout(queue: &mut TimerQueue, now_ms: u64, timeout_ms: u64) -> u32 {
        queue.add(at_ms(now_ms), Duration::from_millis(timeout_ms), TimerKind::Timeout, code(""), Vec::new())
    }

    /// Run every timer due at `now_ms` and set before the round; give their ids.
    fn run_round(queue: &mut TimerQueue, now_ms: u64) -> Vec<u32> {
        let mark = queue.sequence_mark();
        let mut ran = Vec::new();
        while let Some(timer) = queue.take_next_due(at_ms(now_ms), mark) {
            ran.push(timer.id);
            queue.finish(&timer, at_ms(now_ms));
        }
        ran
    }

    #[test]
    fn timers_with_the_same_deadline_run_in_the_order_they_were_set() {
        let mut queue = TimerQueue::default();
        let mut expected: Vec<u32> = (0..20).map(|_| add_timeout(&mut queue, 5, 0)).collect();
        // A later timer which falls due earlier runs first
        let earlier = add_timeout(&mut queue, 0, 1);
        expected.insert(0, earlier);
        assert_eq!(run_round(&mut queue, 5), expected);
    }

    #[test]
    fn a_timer_cleared_before_its_turn_does_not_run() {
        let mut queue = TimerQueue::default();
        let first = add_timeout(&mut queue, 0, 0);
        let second = add_timeout(&mut queue, 0, 0);
        let mark = queue.sequence_mark();
        let running = queue.take_next_due(at_ms(0), mark).unwrap();
        assert_eq!(running.id, first);
        queue.remove(second);
        queue.finish(&running, at_ms(0));
        assert!(queue.take_next_due(at_ms(0), mark).is_none());
        assert_eq!(queue.next_deadline(), None);
    }

    #[test]
    fn timers_set_during_a_round_wait_for_the_next_round() {
        let mut queue = TimerQueue::default();
        add_timeout(&mut queue, 0, 0);
        let mark = queue.sequence_mark();
        let running = queue.take_next_due(at_ms(0), mark).unwrap();
        let nested = add_timeout(&mut queue, 0, 0);
        queue.finish(&running, at_ms(0));
        assert!(queue.take_next_due(at_ms(0), mark).is_none());
        assert_eq!(run_round(&mut queue, 0), vec![nested]);
    }

    #[test]
    fn the_sixth_nested_timer_waits_at_least_four_ms() {
        let mut queue = TimerQueue::default();
        add_timeout(&mut queue, 0, 0);
        let mut now_ms = 0;
        let mut waits_ms = Vec::new();
        for _ in 0..8 {
            let running = queue.take_next_due(at_ms(now_ms), queue.sequence_mark()).unwrap();
            queue.set_running_task(Some(&running));
            add_timeout(&mut queue, now_ms, 0);
            queue.set_running_task(None);
            queue.finish(&running, at_ms(now_ms));
            let next_ms = ms_since_origin(queue.next_deadline().unwrap());
            waits_ms.push(next_ms - now_ms);
            now_ms = next_ms;
        }
        // Timers set by the tasks at levels 1 to 5 are not clamped; from the
        // task at level 6 on they are
        assert_eq!(waits_ms, vec![0, 0, 0, 0, 0, 4, 4, 4]);
    }

    #[test]
    fn a_hidden_page_runs_its_timers_at_most_once_a_second() {
        let mut queue = TimerQueue::default();
        add_timeout(&mut queue, 0, 10);
        assert_eq!(queue.next_round(true), Some(at_ms(10)));
        run_round(&mut queue, 10);
        queue.note_round(at_ms(10), true);
        add_timeout(&mut queue, 10, 10);
        assert_eq!(queue.next_round(true), Some(at_ms(1010)));
        // Visible again: the deadline counts
        assert_eq!(queue.next_round(false), Some(at_ms(20)));
        queue.note_round(at_ms(20), false);
        assert_eq!(queue.next_round(true), Some(at_ms(20)));
    }

    #[test]
    fn an_interval_keeps_its_id_and_its_beat() {
        let mut queue = TimerQueue::default();
        let id = queue.add(at_ms(0), Duration::from_millis(10), TimerKind::Interval, code(""), Vec::new());
        assert_eq!(run_round(&mut queue, 10), vec![id]);
        assert_eq!(queue.next_deadline(), Some(at_ms(20)));
        // A late run (35 ms) skips the missed beat at 30 and keeps the beat
        assert_eq!(run_round(&mut queue, 35), vec![id]);
        assert_eq!(queue.next_deadline(), Some(at_ms(40)));
    }

    #[test]
    fn an_interval_cleared_by_its_own_callback_stops() {
        let mut queue = TimerQueue::default();
        let id = queue.add(at_ms(0), Duration::from_millis(10), TimerKind::Interval, code(""), Vec::new());
        let running = queue.take_next_due(at_ms(10), queue.sequence_mark()).unwrap();
        queue.remove(id);
        queue.finish(&running, at_ms(10));
        assert_eq!(queue.next_deadline(), None);
    }

    #[test]
    fn a_zero_interval_is_clamped_once_nested_deep_enough() {
        let mut queue = TimerQueue::default();
        queue.add(at_ms(0), Duration::ZERO, TimerKind::Interval, code(""), Vec::new());
        let mut now_ms = 0;
        let mut waits_ms = Vec::new();
        for _ in 0..8 {
            assert_eq!(run_round(&mut queue, now_ms).len(), 1);
            let next_ms = ms_since_origin(queue.next_deadline().unwrap());
            waits_ms.push(next_ms - now_ms);
            now_ms = next_ms;
        }
        assert_eq!(waits_ms, vec![0, 0, 0, 0, 0, 4, 4, 4]);
    }

    #[test]
    fn ids_are_positive_and_wrap_around_without_reusing_an_active_one() {
        let mut queue = TimerQueue { last_id: i32::MAX as u32 - 1, ..TimerQueue::default() };
        assert_eq!(add_timeout(&mut queue, 0, 100), i32::MAX as u32);
        assert_eq!(add_timeout(&mut queue, 0, 100), 1);
        queue.last_id = i32::MAX as u32;
        // 1 is taken, so the next one is 2
        assert_eq!(add_timeout(&mut queue, 0, 100), 2);
    }

    #[test]
    fn negative_timeouts_mean_zero() {
        assert_eq!(timeout_from_webidl_long(-5), Duration::ZERO);
        assert_eq!(timeout_from_webidl_long(i32::MIN), Duration::ZERO);
        assert_eq!(timeout_from_webidl_long(0), Duration::ZERO);
        assert_eq!(timeout_from_webidl_long(1), Duration::from_millis(1));
        assert_eq!(timeout_from_webidl_long(i32::MAX), Duration::from_millis(i32::MAX as u64));
    }

    #[test]
    fn ids_that_are_not_positive_name_no_timer() {
        assert_eq!(positive_id_from_webidl_long(0), None);
        assert_eq!(positive_id_from_webidl_long(-1), None);
        assert_eq!(positive_id_from_webidl_long(i32::MIN), None);
        assert_eq!(positive_id_from_webidl_long(7), Some(7));
    }

    #[test]
    fn the_next_interval_deadline_skips_missed_beats() {
        let ten = Duration::from_millis(10);
        assert_eq!(next_interval_deadline(at_ms(10), ten, at_ms(10)), at_ms(20));
        assert_eq!(next_interval_deadline(at_ms(10), ten, at_ms(19)), at_ms(20));
        assert_eq!(next_interval_deadline(at_ms(10), ten, at_ms(20)), at_ms(30));
        assert_eq!(next_interval_deadline(at_ms(10), ten, at_ms(1_000_000)), at_ms(1_000_010));
        assert_eq!(next_interval_deadline(at_ms(10), Duration::ZERO, at_ms(15)), at_ms(15));
    }
}
