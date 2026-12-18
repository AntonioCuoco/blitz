//! A job executor with a budget.
//!
//! Boa's [`SimpleJobExecutor`] drains the job queue until it is empty. A page
//! whose promise callbacks keep queueing new ones (`function f() {
//! Promise.resolve().then(f) } f()`) never empties it: draining never returns
//! and the embedder's event loop hangs. Browsers keep running microtasks too,
//! but their UI stays responsive and offers to stop the page.
//!
//! [`BudgetJobExecutor`] wraps the simple executor and watches the jobs being
//! queued while it drains. A drain that has run for longer than [`MAX_DRAIN`]
//! *and* queued at least [`RUNAWAY_JOBS`] jobs is a runaway chain (one queues
//! tens of thousands in that time, even in a debug build). A drain that is
//! merely slow is real work and goes on: a big site evaluating its modules
//! inside promise jobs (archive.org queued 552 jobs in 8 s, dropbox.com 3).
//! Only past [`MAX_DRAIN_HARD`] is any drain cut, so that the embedder never
//! hangs. Cutting trips the executor's cancellation token: the pending jobs
//! are dropped, the drain returns, and an error goes to the page's console
//! with the number of jobs and the functions that queued the last one (when
//! a script did). The page keeps running (timers, events), minus the chain.
//!
//! The executor also asks a host job source (see
//! [`BudgetJobExecutor::set_host_job_source`]) before queueing each job: the
//! runtime uses it for the mutation observer microtask, which the HTML
//! standard queues at the time of the first mutation, so that it runs in
//! order with the promise jobs queued before and after that mutation.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;

use boa_engine::job::{Job, JobExecutor, SimpleJobExecutor};
use boa_engine::{Context, JsResult};
use web_time::{Duration, Instant};

/// After this long, a drain that queued [`RUNAWAY_JOBS`] jobs is cut short.
pub(crate) const MAX_DRAIN: Duration = Duration::from_secs(8);

/// How many queued jobs make a long drain a runaway chain.
pub(crate) const RUNAWAY_JOBS: u64 = 20_000;

/// The longest any drain may run, however few jobs it queued.
pub(crate) const MAX_DRAIN_HARD: Duration = Duration::from_secs(60);

/// Whether a drain that has run for `elapsed` and queued `queued` jobs must
/// be cut short.
fn runaway(elapsed: Duration, queued: u64) -> bool {
    (elapsed > MAX_DRAIN && queued >= RUNAWAY_JOBS) || elapsed > MAX_DRAIN_HARD
}

pub(crate) struct BudgetJobExecutor {
    inner: Rc<SimpleJobExecutor>,
    /// When the current drain started (`None` outside of a drain).
    started: Cell<Option<Instant>>,
    /// Whether the last drain was cut short.
    tripped: Cell<bool>,
    /// Where the job that tripped the budget was queued from.
    culprit: RefCell<String>,
    /// Jobs queued during the current drain: millions mean a loop, a few
    /// thousand mean slow but finite work.
    queued: Cell<u64>,
    /// Asked before each job is queued, for a job of the host's that must
    /// come first (see [`Self::set_host_job_source`]).
    host_job_source: RefCell<Option<HostJobSource>>,
}

/// A job the host has waiting, if any (see
/// [`BudgetJobExecutor::set_host_job_source`]).
pub(crate) type HostJobSource = Box<dyn Fn(&mut Context) -> Option<Job>>;

impl BudgetJobExecutor {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(SimpleJobExecutor::new());
        Self {
            inner,
            started: Cell::new(None),
            tripped: Cell::new(false),
            culprit: RefCell::new(String::new()),
            queued: Cell::new(0),
            host_job_source: RefCell::new(None),
        }
    }

    /// Set what to ask, before each job is queued, for a job of the host's
    /// that is already due and must be queued first.
    pub(crate) fn set_host_job_source(&self, source: HostJobSource) {
        *self.host_job_source.borrow_mut() = Some(source);
    }

    /// Queue the host's waiting job, if it has one (see
    /// [`Self::set_host_job_source`]).
    pub(crate) fn queue_host_job(&self, context: &mut Context) {
        // The source may run JavaScript, which may queue jobs and so come
        // back here: the borrow is shared, so that is allowed
        let job = self.host_job_source.borrow().as_ref().and_then(|source| source(context));
        if let Some(job) = job {
            self.count_queued_job(context);
            self.inner.clone().enqueue_job(job, context);
        }
    }

    /// Count a job queued during a drain, and cut the drain short if it has
    /// become a runaway chain.
    fn count_queued_job(&self, context: &mut Context) {
        self.queued.set(self.queued.get() + 1);
        if let Some(started) = self.started.get()
            && runaway(started.elapsed(), self.queued.get())
            && !self.tripped.get()
        {
            self.inner
                .get_cancellation_token()
                .store(true, Ordering::Relaxed);
            self.tripped.set(true);
            *self.culprit.borrow_mut() = queued_from(context);
        }
    }

    /// If the last drain was cut short, where the last job was queued from
    /// (and resets the flag).
    pub(crate) fn take_tripped(&self) -> Option<Tripped> {
        self.tripped.replace(false).then(|| Tripped {
            queued_from: self.culprit.take(),
            queued: self.queued.get(),
        })
    }
}

impl JobExecutor for BudgetJobExecutor {
    fn enqueue_job(self: Rc<Self>, job: Job, context: &mut Context) {
        self.queue_host_job(context);
        self.count_queued_job(context);
        self.inner.clone().enqueue_job(job, context);
    }

    fn run_jobs(self: Rc<Self>, context: &mut Context) -> JsResult<()> {
        let outer = self.started.get().is_none();
        if outer {
            self.started.set(Some(Instant::now()));
            self.queued.set(0);
        }
        let result = self.inner.clone().run_jobs(context);
        if outer {
            self.started.set(None);
        }
        result
    }
}

/// Why a drain was cut short.
pub(crate) struct Tripped {
    /// The JavaScript frames that queued the last job (empty when it was
    /// queued by the engine itself, e.g. to resume an `await`).
    pub queued_from: String,
    /// How many jobs the drain had queued.
    pub queued: u64,
}

/// The innermost JavaScript frames running now: `name (path:line:column)`,
/// innermost first.
fn queued_from(context: &Context) -> String {
    let frames: Vec<String> = context
        .stack_trace()
        .take(4)
        .map(|frame| {
            let location = frame.position();
            let name = location.function_name.to_std_string_escaped();
            let name = if name.is_empty() { "<anonymous>".to_owned() } else { name };
            match location.position {
                Some(p) => format!("{name} ({}:{}:{})", location.path, p.line_number(), p.column_number()),
                None => format!("{name} ({})", location.path),
            }
        })
        .collect();
    frames.join(" < ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_drains_with_many_jobs_or_endless_ones_are_runaway() {
        let s = Duration::from_secs;
        // Quick drains are never cut.
        assert!(!runaway(s(1), 10_000_000));
        // Slow but finite work, like a big site evaluating its modules.
        assert!(!runaway(s(12), 552));
        assert!(!runaway(s(30), 3));
        // A chain that keeps queueing.
        assert!(runaway(s(9), RUNAWAY_JOBS));
        // Anything past the hard limit.
        assert!(runaway(s(61), 1));
    }
}
