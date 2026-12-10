//! A job executor with a budget.
//!
//! Boa's [`SimpleJobExecutor`] drains the job queue until it is empty. A page
//! whose promise callbacks keep queueing new ones (`function f() {
//! Promise.resolve().then(f) } f()`) never empties it: draining never returns
//! and the embedder's event loop hangs. Browsers keep running microtasks too,
//! but their UI stays responsive and offers to stop the page.
//!
//! [`BudgetJobExecutor`] wraps the simple executor and watches the jobs being
//! queued while it drains. Once a single drain has run for longer than
//! [`MAX_DRAIN`], it trips the executor's cancellation token: the pending jobs
//! are dropped, the drain returns, and an error is reported to the page's
//! console. The page keeps running (timers, events), minus the runaway chain.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use boa_engine::job::{Job, JobExecutor, SimpleJobExecutor};
use boa_engine::{Context, JsResult};
use web_time::{Duration, Instant};

/// The longest a single drain of the job queue may run.
pub(crate) const MAX_DRAIN: Duration = Duration::from_secs(8);

pub(crate) struct BudgetJobExecutor {
    inner: Rc<SimpleJobExecutor>,
    /// When the current drain started (`None` outside of a drain).
    started: Cell<Option<Instant>>,
    /// Whether the last drain was cut short.
    tripped: Cell<bool>,
}

impl BudgetJobExecutor {
    pub(crate) fn new() -> Self {
        let inner = Rc::new(SimpleJobExecutor::new());
        Self {
            inner,
            started: Cell::new(None),
            tripped: Cell::new(false),
        }
    }

    /// Whether the last drain was cut short (and resets the flag).
    pub(crate) fn take_tripped(&self) -> bool {
        self.tripped.replace(false)
    }
}

impl JobExecutor for BudgetJobExecutor {
    fn enqueue_job(self: Rc<Self>, job: Job, context: &mut Context) {
        if let Some(started) = self.started.get()
            && started.elapsed() > MAX_DRAIN
            && !self.tripped.get()
        {
            self.inner
                .get_cancellation_token()
                .store(true, Ordering::Relaxed);
            self.tripped.set(true);
        }
        self.inner.clone().enqueue_job(job, context);
    }

    fn run_jobs(self: Rc<Self>, context: &mut Context) -> JsResult<()> {
        let outer = self.started.get().is_none();
        if outer {
            self.started.set(Some(Instant::now()));
        }
        let result = self.inner.clone().run_jobs(context);
        if outer {
            self.started.set(None);
        }
        result
    }
}
