//! Runtime construction, script evaluation, and microtask execution.
//!
//! API installation lives in `bootstrap`; event dispatch, timers, module
//! loading, and window/CSS/fetch bindings have separate implementations.

use std::cell::RefCell;
use std::rc::Rc;

use blitz_dom::BaseDocument;
use boa_engine::{Context, Finalize, JsResult, Source, Trace};
use boa_runtime::Console;
use boa_runtime::console::{ConsoleState, Logger};
use url::Url;

use crate::fetch::ScriptFetcher;
use crate::state::{ConsoleLevel, DomCtx, ReadyState};
use bootstrap::{BOOTSTRAP_JS, GEOMETRY_JS};
use modules::BlitzModuleLoader;

pub(crate) mod bootstrap;
pub(crate) mod canvas;
mod compression;
pub(crate) mod wasm;
mod css;
pub(crate) mod errors;
pub(crate) mod event_loop;
mod events;
mod fetch;
mod modules;
pub(crate) mod mutations;
mod network;
pub(crate) mod scripts;
pub(crate) mod rendering;
mod timers;
mod window;

/// Console logger which records console output for the embedder (see
/// [`ScriptDocument::take_console_messages`](crate::ScriptDocument::take_console_messages)),
/// keeping stdout/stderr clean. Messages are also logged via the `log` crate at
/// `debug` level (target `js_console`).
#[derive(Debug, Trace, Finalize)]
struct EmbedderLogger;

impl EmbedderLogger {
    fn record(level: ConsoleLevel, msg: String, context: &mut Context) {
        log::debug!(target: "js_console", "{msg}");
        if let Ok(ctx) = crate::dom::dom_ctx(context) {
            ctx.state.borrow_mut().record_console(level, msg);
        }
    }
}

impl Logger for EmbedderLogger {
    fn log(&self, msg: String, _state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        Self::record(ConsoleLevel::Log, msg, context);
        Ok(())
    }

    fn info(&self, msg: String, _state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        Self::record(ConsoleLevel::Info, msg, context);
        Ok(())
    }

    fn warn(&self, msg: String, _state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        Self::record(ConsoleLevel::Warn, msg, context);
        Ok(())
    }

    fn error(&self, msg: String, _state: &ConsoleState, context: &mut Context) -> JsResult<()> {
        Self::record(ConsoleLevel::Error, msg, context);
        Ok(())
    }
}

pub(crate) struct ScriptRuntime {
    pub context: Context,
    pub ctx: DomCtx,
    module_loader: Rc<BlitzModuleLoader>,
}

impl ScriptRuntime {
    pub fn new(
        doc: Rc<RefCell<BaseDocument>>,
        base_url: Option<&Url>,
        fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    ) -> Self {
        let module_loader = Rc::new(BlitzModuleLoader::new(
            Rc::clone(&fetcher),
            base_url.cloned(),
        ));
        // The job queue, with its drain budget (see [`crate::jobs`])
        let jobs = Rc::new(crate::jobs::BudgetJobExecutor::new());
        let ctx = DomCtx::new(doc, jobs.clone());
        jobs.set_host_job_source(event_loop::mutation_observer_microtask_source(
            ctx.state.borrow().mutation_log.clone(),
        ));
        {
            let mut state = ctx.state.borrow_mut();
            state.base_url = base_url.cloned();
            state.document_url = base_url.cloned();
            state.fetcher = Some(fetcher);
        }
        // Share the runtime's clock with boa so that `Date` observes the same
        // (possibly virtual) time as timers
        let clock = ctx.state.borrow().clock.clone();
        let mut context = Context::builder()
            .job_executor(jobs.clone())
            .host_hooks(Rc::new(crate::limits::PageHooks {
                promise_rejections: Rc::clone(&ctx.state.borrow().promise_rejections),
            }))
            .module_loader(module_loader.clone())
            .clock(Rc::new(crate::clock::BoaClockAdapter::new(clock)))
            .build()
            .expect("failed to build JS context");
        context.insert_data(ctx.clone());

        Console::register_with_logger(EmbedderLogger, &mut context)
            .expect("failed to register console");

        // Register boa_runtime's web-API extensions: atob/btoa, TextEncoder/
        // TextDecoder, structuredClone, queueMicrotask and URL.
        //
        // Deliberately NOT registered:
        // - TimeoutExtension: blitz-vibey-script has its own setTimeout/setInterval/
        //   requestAnimationFrame implementation integrated with the document's
        //   event loop and timer thread
        // - FetchExtension/AbortControllerExtension: fetch should go through
        //   the embedder's net provider, not an internal HTTP client
        boa_runtime::register_extensions(
            (
                boa_runtime::extensions::Base64Extension,
                boa_runtime::extensions::EncodingExtension,
                boa_runtime::extensions::StructuredCloneExtension,
                boa_runtime::extensions::MicrotaskExtension,
                boa_runtime::extensions::UrlExtension,
            ),
            None,
            &mut context,
        )
        .expect("failed to register boa_runtime extensions");

        crate::dom::init_protos(&ctx, &mut context);

        bootstrap::register_globals(&ctx, base_url, &mut context);

        ctx.state.borrow_mut().script_runs = Rc::new(crate::interruption::ScriptRuns::with_signal(
            context.interrupt_signal(),
        ));

        let mut runtime = Self {
            context,
            ctx,
            module_loader,
        };

        // Install JavaScript APIs after the native bindings.
        runtime.eval_internal(BOOTSTRAP_JS, "<blitz-bootstrap>");
        runtime.eval_internal(GEOMETRY_JS, "<blitz-geometry>");

        runtime
    }

    /// Evaluate a script, logging (but not propagating) any uncaught errors,
    /// then drain the microtask queue.
    pub fn eval(&mut self, code: &str, description: &str) {
        self.eval_internal(code, description);
        self.perform_microtask_checkpoint(description);
    }

    /// Evaluate code and return its completion value formatted for display (or
    /// the thrown error), then drain the microtask queue. Errors are returned,
    /// not recorded as uncaught.
    pub fn eval_value(&mut self, code: &str) -> Result<String, String> {
        let evaluated = crate::limits::check_source(code).and_then(|()| {
            event_loop::run_script(&self.ctx, &mut self.context, |context| {
                context.eval(Source::from_bytes(code))
            })
        });
        let result = match evaluated {
            Ok(value) => Ok(value.display().to_string()),
            Err(error) => Err(match error.try_native(&mut self.context) {
                Ok(native) => native.to_string(),
                Err(_) => error.to_string(),
            }),
        };
        self.perform_microtask_checkpoint("<console>");
        result
    }

    /// Register an import map (the text of a `<script type="importmap">`).
    pub(crate) fn add_import_map(&mut self, json: &str) {
        let base = self.ctx.state.borrow().base_url.clone();
        let Some(base) = base else { return };
        if let Err(message) = self.module_loader.add_import_map(json, &base) {
            self.ctx.state.borrow_mut().record_error(message);
        }
    }

    pub(crate) fn eval_internal(&mut self, code: &str, description: &str) {
        // The description (the script's URL, or "<inline script>") names the
        // source in error stacks, which otherwise say "unknown".
        let source = Source::from_reader(code.as_bytes(), Some(std::path::Path::new(description)));
        // A classic script of another origin: its errors are muted
        errors::remember_if_muted(&self.ctx, description);
        let evaluated = crate::limits::check_source(code)
            .and_then(|()| event_loop::run_script(&self.ctx, &mut self.context, |context| context.eval(source)));
        if let Err(error) = evaluated {
            errors::report_exception(&self.ctx, &mut self.context, description, &error, Some(description));
        }
    }

    /// A microtask checkpoint (see
    /// [`event_loop::perform_microtask_checkpoint`]). The `<script>`s a task
    /// inserts are tasks of their own (see `runtime/scripts.rs`).
    pub fn perform_microtask_checkpoint(&mut self, description: &str) {
        event_loop::perform_microtask_checkpoint(&self.ctx, &mut self.context, description);
    }

    /// Let go of the objects `WeakRef.prototype.deref()` kept alive, as at the
    /// end of every microtask checkpoint in the HTML standard. Boa does it only
    /// after a round with jobs: without this, a target read through a
    /// `WeakRef` in a task without promise jobs would stay alive until some
    /// later task queued one.
    pub fn clear_kept_objects(&mut self) {
        self.context.clear_kept_objects();
    }

    /// Set the value exposed as `document.readyState`
    pub fn set_ready_state(&mut self, ready_state: ReadyState) {
        self.ctx.state.borrow_mut().ready_state = ready_state;
    }
}
