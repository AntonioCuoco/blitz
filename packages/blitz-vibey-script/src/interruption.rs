//! Stopping the running script from another thread (Iris B7, step 1).
//!
//! A page may run a script that never ends (`while (true) {}`), and nothing
//! on the script's own thread can stop it. An [`InterruptHandle`] can, from
//! any other thread: it sets the signal Boa checks at every loop iteration
//! and function call, and the script stops with an error JavaScript cannot
//! catch. The page stays: its event loop goes on with the next task.
//!
//! The signal must stop the script running *now* and never the next one. So
//! the runtime tells [`ScriptRuns`] where each run of scripts starts and
//! ends (see [`run_script`](crate::runtime::event_loop::run_script)), and an
//! interruption that arrives when nothing runs does nothing. During a run the
//! signal stays set until the script at the bottom of the stack has stopped,
//! even if a native function in between swallows the error.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use boa_engine::JsError;
use boa_engine::error::{EngineError, RuntimeLimitError};
use web_time::{Duration, Instant};

/// What the script's thread and the handles share.
#[derive(Default)]
struct SharedRun {
    /// When the outermost run started (`None`: no script is running). The
    /// signal is only set and reset while this is locked, so that it cannot
    /// reach a later run.
    started: Mutex<Option<Instant>>,
    /// The signal Boa checks (see
    /// [`Context::interrupt_signal`](boa_engine::Context::interrupt_signal)).
    signal: Arc<AtomicBool>,
}

impl SharedRun {
    fn lock_started(&self) -> MutexGuard<'_, Option<Instant>> {
        // The value is a plain `Option`: valid even if a holder panicked
        self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Set the signal if a script has been running for at least `limit`.
    fn interrupt_if_running_for(&self, limit: Duration) -> bool {
        let started = self.lock_started();
        let interrupts = started.is_some_and(|started| started.elapsed() >= limit);
        if interrupts {
            self.signal.store(true, Ordering::Relaxed);
        }
        interrupts
    }
}

/// Stops the running script of a [`ScriptDocument`](crate::ScriptDocument),
/// from any thread (see
/// [`ScriptDocument::interrupt_handle`](crate::ScriptDocument::interrupt_handle)).
#[derive(Clone)]
pub struct InterruptHandle(Arc<SharedRun>);

impl InterruptHandle {
    /// Ask the running script to stop. Returns `false`, and does nothing, if
    /// no script is running: the next one is not affected.
    ///
    /// The script stops at its next loop iteration or function call: a single
    /// native operation that takes long (a regular expression that
    /// backtracks forever, a huge `sort`) is not cut short.
    pub fn interrupt(&self) -> bool {
        self.0.interrupt_if_running_for(Duration::ZERO)
    }
}

/// How often [`stop_scripts_running_longer_than`] looks: a twentieth of the
/// limit, within these bounds.
const MIN_TIME_LIMIT_CHECK: Duration = Duration::from_millis(5);
const MAX_TIME_LIMIT_CHECK: Duration = Duration::from_millis(500);

/// How often to look at a script that may run for `limit`.
fn time_limit_check_interval(limit: Duration) -> Duration {
    (limit / 20).clamp(MIN_TIME_LIMIT_CHECK, MAX_TIME_LIMIT_CHECK)
}

/// Interrupt, from a thread of its own, each script that runs for longer than
/// `limit`. The thread ends after the document does. Fails if the thread
/// cannot start.
pub(crate) fn stop_scripts_running_longer_than(limit: Duration, runs: &ScriptRuns) -> std::io::Result<()> {
    let watched: Weak<SharedRun> = Arc::downgrade(&runs.shared);
    std::thread::Builder::new()
        .name("blitz-vibey-script-time-limit".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(time_limit_check_interval(limit));
                let Some(run) = watched.upgrade() else { return };
                run.interrupt_if_running_for(limit);
            }
        })?;
    Ok(())
}

/// Where an interrupted script was
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptedAt {
    /// The script's URL
    pub url: String,
    /// Counted from 1
    pub line: u32,
    /// Counted from 1
    pub column: u32,
}

/// A script that was interrupted (see
/// [`ScriptDocument::take_interruptions`](crate::ScriptDocument::take_interruptions))
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptInterruption {
    /// Where the script was, if known
    pub at: Option<InterruptedAt>,
}

/// Whether `error` is the one that stops an interrupted script.
pub(crate) fn is_interruption(error: &JsError) -> bool {
    matches!(
        error.as_engine(),
        Some(EngineError::RuntimeLimit(RuntimeLimitError::Interrupted))
    )
}

/// The page's own code that was running when `error` was thrown: the innermost
/// frame which is not of the engine's scripts.
fn interrupted_at(error: &JsError) -> Option<InterruptedAt> {
    error
        .source_positions()
        .into_iter()
        .find(|position| !position.path.starts_with(crate::runtime::errors::ENGINE_SCRIPT_PREFIX))
        .map(|position| InterruptedAt {
            url: position.path,
            line: position.line,
            column: position.column,
        })
}

/// The runs of scripts of a document. A run is everything from the engine
/// entering JavaScript to JavaScript having returned to it: a script, a
/// callback with what it calls, or a microtask checkpoint with all its jobs.
/// Runs nest (a script dispatches an event, whose listener is called by the
/// engine); only the outermost one starts and ends the clock.
#[derive(Default)]
pub(crate) struct ScriptRuns {
    shared: Arc<SharedRun>,
    depth: Cell<usize>,
    /// Where the outermost run was interrupted, from the first error seen
    interrupted_at: RefCell<Option<InterruptedAt>>,
}

impl ScriptRuns {
    /// The runs of the scripts of a context whose interrupt signal is `signal`.
    pub fn with_signal(signal: Arc<AtomicBool>) -> Self {
        let shared = SharedRun { started: Mutex::new(None), signal };
        Self { shared: Arc::new(shared), ..Self::default() }
    }

    pub fn handle(&self) -> InterruptHandle {
        InterruptHandle(Arc::clone(&self.shared))
    }

    /// A run starts (inside the current one, if any).
    pub fn enter(&self) {
        let depth = self.depth.get();
        self.depth.set(depth + 1);
        if depth == 0 {
            *self.shared.lock_started() = Some(Instant::now());
        }
    }

    /// The run entered last ends, with `error` if it threw. When the
    /// outermost one ends after an interruption, the signal is reset and the
    /// interruption is returned.
    pub fn leave(&self, error: Option<&JsError>) -> Option<ScriptInterruption> {
        if let Some(error) = error.filter(|error| is_interruption(error)) {
            let mut at = self.interrupted_at.borrow_mut();
            if at.is_none() {
                *at = interrupted_at(error);
            }
        }
        let depth = self.depth.get().saturating_sub(1);
        self.depth.set(depth);
        if depth > 0 {
            return None;
        }
        let interrupted = {
            let mut started = self.shared.lock_started();
            *started = None;
            self.shared.signal.swap(false, Ordering::Relaxed)
        };
        let at = self.interrupted_at.take();
        interrupted.then_some(ScriptInterruption { at })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal_is_set(runs: &ScriptRuns) -> bool {
        runs.shared.signal.load(Ordering::Relaxed)
    }

    #[test]
    fn an_interruption_reaches_only_the_run_it_was_asked_during() {
        let runs = ScriptRuns::default();
        let handle = runs.handle();
        assert!(!handle.interrupt(), "nothing is running");
        assert!(!signal_is_set(&runs));

        runs.enter();
        runs.enter();
        assert!(handle.interrupt());
        assert!(handle.interrupt(), "asking twice is asking once");
        assert_eq!(runs.leave(None), None, "the outer run goes on being stopped");
        assert!(signal_is_set(&runs));
        assert_eq!(runs.leave(None), Some(ScriptInterruption { at: None }));

        runs.enter();
        assert!(!signal_is_set(&runs));
        assert_eq!(runs.leave(None), None);
        assert!(!handle.interrupt());
    }

    #[test]
    fn a_run_is_only_interrupted_past_its_limit() {
        let runs = ScriptRuns::default();
        let hour = Duration::from_secs(3600);
        assert!(!runs.shared.interrupt_if_running_for(Duration::ZERO));
        runs.enter();
        assert!(!runs.shared.interrupt_if_running_for(hour));
        assert!(!signal_is_set(&runs));
        assert!(runs.shared.interrupt_if_running_for(Duration::ZERO));
        assert!(signal_is_set(&runs));
    }

    #[test]
    fn the_time_limit_is_checked_neither_too_often_nor_too_rarely() {
        assert_eq!(time_limit_check_interval(Duration::ZERO), MIN_TIME_LIMIT_CHECK);
        assert_eq!(time_limit_check_interval(Duration::from_secs(1)), Duration::from_millis(50));
        assert_eq!(time_limit_check_interval(Duration::from_secs(3600)), MAX_TIME_LIMIT_CHECK);
    }
}
