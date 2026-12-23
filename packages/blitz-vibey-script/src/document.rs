//! [`ScriptDocument`]: a [`Document`] implementation with JavaScript support

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Waker};

use blitz_dom::{BaseDocument, DocGuard, DocGuardMut, Document, DocumentConfig, EventDriver};
use blitz_html::{DocumentHtmlParser, HtmlProvider};
use blitz_traits::events::{DomEvent, UiEvent};
use blitz_traits::time::Timestamp;
use url::Url;
use web_time::Instant;

use crate::event_handler::ScriptEventHandler;
use crate::fetch::{DefaultScriptFetcher, FetchError, ScriptFetcher, document_may_load};
use crate::interruption::{InterruptHandle, ScriptInterruption};
use crate::network::ScriptNetwork;
use crate::runtime::ScriptRuntime;
use crate::state::ConsoleMessage;

/// A `<script>` element found in the document
struct PendingScript {
    node_id: blitz_dom::NodeId,
    /// `<script type="importmap">`: registered, not executed.
    is_import_map: bool,
    src: Option<String>,
    inline_text: String,
    is_module: bool,
}

/// A [`Document`] which executes the JavaScript contained in the document's
/// `<script>` tags, exposing DOM APIs backed by `blitz-dom` to the scripts.
///
/// Construct with [`ScriptDocument::from_html`], then call
/// [`execute_scripts`](ScriptDocument::execute_scripts) (this also happens
/// automatically on the first [`poll`](Document::poll)). UI events pushed via
/// [`handle_ui_event`](Document::handle_ui_event) are dispatched to JavaScript
/// event listeners before Blitz's default actions run.
pub struct ScriptDocument {
    inner: Rc<RefCell<BaseDocument>>,
    runtime: ScriptRuntime,
    base_url: Option<Url>,
    /// Shared with the module loader registered on the Boa context
    fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    scripts_executed: bool,
    /// Set once `DOMContentLoaded` has fired, until the window's `load`
    /// event fires: it waits for the scripts inserted meanwhile, as fetching
    /// a script delays the load event in browsers
    load_event_waiting: bool,

    // Timer wakeups: a background thread which wakes the event loop (via the
    // `Waker` passed to `poll`) when the next JS timer is due.
    waker: Arc<Mutex<Option<Waker>>>,
    timer_thread: Option<Sender<Instant>>,
    timer_thread_enabled: bool,

    /// When detached trees were last freed (see [`Self::free_detached_nodes`])
    last_detached_sweep: Option<Instant>,
    /// When the JavaScript heap is next collected to free the detached trees
    /// script no longer holds (see [`Self::collect_detached_nodes`])
    collection_schedule: crate::wrapped_trees::CollectionSchedule,
    /// The line of the HTML on which each `<script>` of the parser starts,
    /// for the lines of the errors of inline scripts
    script_start_lines: blitz_html::ScriptStartLines,
}

/// How often [`poll`](Document::poll) frees unreachable detached trees: often
/// enough that a page replacing its content every frame stays flat, rarely
/// enough that the scan of the node tree costs little.
const DETACHED_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

impl ScriptDocument {
    /// Parse HTML into a [`ScriptDocument`].
    ///
    /// Note: this does *not* execute any scripts yet. Call
    /// [`execute_scripts`](Self::execute_scripts) to do so (or rely on the
    /// first `poll` doing it automatically).
    pub fn from_html(html: &str, mut config: DocumentConfig) -> Self {
        if config.html_parser_provider.is_none() {
            config.html_parser_provider = Some(Arc::new(HtmlProvider));
        }

        // The document's own URL (`location`): a `<base href>` in the HTML
        // changes the base URL used to resolve resources, not the location.
        let document_url = config.base_url.as_deref().and_then(|u| Url::parse(u).ok());
        let mut doc = BaseDocument::new(config);
        let mut mutr = doc.mutate();
        let script_start_lines = DocumentHtmlParser::parse_into_mutator_with_script_lines(&mut mutr, html);
        drop(mutr);

        let resource_base = Some(doc.base_url().clone()).filter(|url| url.scheme() != "data");
        let mut document = Self::from_base_document_at(doc, document_url.or_else(|| resource_base.clone()));
        document.script_start_lines = script_start_lines;
        if let Some(base) = resource_base {
            document.base_url = Some(base.clone());
            document.runtime.ctx.state.borrow_mut().base_url = Some(base);
        }
        document
    }

    /// Wrap an already-parsed [`BaseDocument`] in a [`ScriptDocument`] without
    /// reparsing the HTML.
    ///
    /// The base URL for resolving external script sources is taken from the
    /// document ([`BaseDocument::base_url`]).
    ///
    /// Note: for `innerHTML` support the document must have been created with
    /// an HTML parser provider (e.g. `blitz_html::HtmlProvider`) set in its
    /// [`DocumentConfig`].
    pub fn from_base_document(doc: BaseDocument) -> Self {
        // The default base url (set when `DocumentConfig.base_url` is `None`) is a
        // meaningless data url. Treat it as "no base url".
        let base_url = Some(doc.base_url().clone()).filter(|url| url.scheme() != "data");
        Self::from_base_document_at(doc, base_url)
    }

    /// Like [`from_base_document`](Self::from_base_document), with the
    /// document's own URL (`location`) given separately from its base URL.
    fn from_base_document_at(doc: BaseDocument, base_url: Option<Url>) -> Self {

        let inner = Rc::new(RefCell::new(doc));
        let fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>> =
            Rc::new(RefCell::new(Box::new(DefaultScriptFetcher)));
        let runtime = ScriptRuntime::new(Rc::clone(&inner), base_url.as_ref(), Rc::clone(&fetcher));
        // Network responses wake the event loop like timers do
        let waker = Arc::new(Mutex::new(None));
        runtime.ctx.state.borrow_mut().net_waker = Arc::clone(&waker);
        // Record the document's mutations for `MutationObserver` and `<link>`
        // load events
        crate::runtime::mutations::install(
            &mut inner.borrow_mut(),
            &runtime.ctx.state.borrow().mutation_log,
        );

        Self {
            inner,
            runtime,
            base_url,
            fetcher,
            scripts_executed: false,
            load_event_waiting: false,
            waker,
            timer_thread: None,
            timer_thread_enabled: true,
            last_detached_sweep: None,
            collection_schedule: Default::default(),
            script_start_lines: Default::default(),
        }
    }

    /// Give the line of the HTML on which each `<script>` starts, for a
    /// document parsed by the embedder (see
    /// [`blitz_html::HtmlDocument::from_html_with_script_lines`]): the lines
    /// of the errors of its inline scripts then count from the start of the
    /// document, as in browsers. [`from_html`](Self::from_html) does it
    /// already.
    pub fn with_script_start_lines(mut self, script_start_lines: blitz_html::ScriptStartLines) -> Self {
        self.script_start_lines = script_start_lines;
        self
    }

    /// Disable the background timer thread which wakes the event loop (via the
    /// `Waker` passed to `poll`) when the next JS timer is due.
    ///
    /// Useful for embedders which drive timers manually by polling
    /// [`next_timer_deadline`](Self::next_timer_deadline) and calling
    /// [`poll`](Document::poll), and therefore don't need wakeups.
    pub fn without_timer_thread(mut self) -> Self {
        self.timer_thread_enabled = false;
        self
    }

    /// Switch the document's clock (which drives JS timer deadlines and
    /// `Date`) to virtual time: time stops at the document's current frame time
    /// and only advances via
    /// [`advance_clock_to`](Self::advance_clock_to).
    ///
    /// Intended for embedders which drive timers manually by polling
    /// [`next_timer_deadline`](Self::next_timer_deadline) and calling
    /// [`poll`](Document::poll): instead of sleeping until the
    /// next deadline they can jump the clock straight to it, preserving timer
    /// ordering without wall-clock waiting. Should be combined with
    /// [`without_timer_thread`](Self::without_timer_thread) (the timer thread
    /// sleeps in real time).
    pub fn with_virtual_time(self) -> Self {
        let now = self.inner().frame_time();
        self.runtime.ctx.state.borrow().clock.make_virtual(now);
        self
    }

    /// The current time according to the document's clock (virtual or real)
    pub fn clock_now(&self) -> Timestamp {
        self.runtime.ctx.state.borrow().clock.now()
    }

    /// Advance a virtual clock to `deadline` (never backwards). Does nothing
    /// unless [`with_virtual_time`](Self::with_virtual_time) was used.
    pub fn advance_clock_to(&mut self, deadline: Timestamp) {
        self.runtime.ctx.state.borrow().clock.advance_to(deadline);
    }

    /// Override the [`ScriptFetcher`] used to load external (`src="..."`) scripts
    /// and ES module imports. The default fetcher supports `file:` and `data:` URLs.
    pub fn with_fetcher(self, fetcher: impl ScriptFetcher) -> Self {
        *self.fetcher.borrow_mut() = Box::new(fetcher);
        self
    }

    /// Provide the network used by `fetch()` and `XMLHttpRequest` for
    /// asynchronous requests of any method. Without one, both only support
    /// GET (and HEAD) requests, made synchronously through the
    /// [`ScriptFetcher`]. Synchronous `XMLHttpRequest`s always go through the
    /// fetcher.
    ///
    /// Responses are delivered to JavaScript by [`poll`](Document::poll); the
    /// `Waker` passed to `poll` is woken when one arrives.
    pub fn with_network(self, network: impl ScriptNetwork) -> Self {
        self.runtime.ctx.state.borrow_mut().network = Some(Rc::new(network));
        self
    }

    /// The number of requests waiting for the network: `fetch()`,
    /// `XMLHttpRequest`, and the sources of scripts inserted by script.
    /// Embedders which drive the document manually should keep polling while
    /// this is non-zero.
    pub fn network_requests_in_flight(&self) -> usize {
        self.runtime.network_requests_in_flight()
    }

    /// Execute the document's `<script>` elements in document order, then fire
    /// the `DOMContentLoaded` and `load` events. If the scripts inserted
    /// other scripts which are still downloading or waiting for their turn,
    /// `load` (and `document.readyState` becoming `"complete"`) waits for
    /// them: a later [`poll`](Document::poll) fires it.
    ///
    /// Does nothing if scripts have already been executed.
    pub fn execute_scripts(&mut self) {
        if self.scripts_executed {
            return;
        }
        self.scripts_executed = true;

        // The parser's scripts run here, once; never again if re-inserted.
        let root = self.inner.borrow().root_node().id;
        crate::runtime::scripts::mark_started(&self.runtime.ctx, root);

        for script in self.collect_scripts() {
            if script.is_import_map {
                self.runtime.add_import_map(&script.inline_text);
                continue;
            }
            // HTML named element access: elements with ids are exposed as globals
            self.runtime.sync_named_element_globals();
            let (code, url) = match script.src {
                Some(src) => {
                    let Some(url) = self.resolve_script_url(&src) else {
                        self.record_error(format!("could not resolve script URL {src:?}"));
                        continue;
                    };
                    if !document_may_load(self.base_url.as_ref(), &url) {
                        self.record_error(format!(
                            "failed to fetch script {url}: {}",
                            FetchError::Forbidden(url.clone())
                        ));
                        continue;
                    }
                    let fetch_result = self.fetcher.borrow().fetch(&url);
                    let code = match fetch_result {
                        Ok(code) => code,
                        Err(error) => {
                            self.record_error(format!("failed to fetch script {url}: {error}"));
                            continue;
                        }
                    };
                    (code, Some(url))
                }
                None => {
                    let start_line = self.script_start_lines.get(&script.node_id).copied();
                    (crate::runtime::errors::inline_script_at_its_line(script.inline_text, start_line), None)
                }
            };

            if script.is_module {
                // Inline modules resolve imports against the document base URL
                let module_url = url.or_else(|| self.base_url.clone());
                self.runtime.run_parser_script(|runtime| runtime.eval_module(&code, module_url.as_ref()));
            } else {
                let description = match &url {
                    Some(url) => url.to_string(),
                    None => crate::runtime::errors::inline_script_name(&self.runtime.ctx),
                };
                let previous = self.runtime.set_current_script(Some(script.node_id));
                self.runtime.run_parser_script(|runtime| runtime.eval(&code, &description));
                self.runtime.set_current_script(previous);
            }
        }

        self.runtime
            .set_ready_state(crate::state::ReadyState::Interactive);
        // `DOMContentLoaded` and `load` are tasks queued at the end of
        // parsing: the `unhandledrejection` tasks the scripts queued come first
        self.runtime.run_promise_rejection_tasks();
        self.runtime.dispatch_document_event("DOMContentLoaded");
        self.runtime.run_promise_rejection_tasks();
        self.load_event_waiting = true;
        self.fire_load_event_when_ready();

        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Fire the window's `load` event if it waits and no inserted script
    /// does. Returns `true` if it fired.
    fn fire_load_event_when_ready(&mut self) -> bool {
        if !self.load_event_waiting || self.runtime.inserted_scripts_waiting() {
            return false;
        }
        self.load_event_waiting = false;
        self.runtime
            .set_ready_state(crate::state::ReadyState::Complete);
        self.runtime.install_body_onload_attribute();
        self.runtime.dispatch_window_event("load");
        true
    }

    /// The resolved URLs of the document's external (`<script src="...">`) scripts,
    /// in document order, omitting those the document may not load
    /// (see [`document_may_load`]).
    ///
    /// The [`ScriptFetcher`] API is synchronous, so embedders with asynchronous
    /// networking can use this to prefetch script sources before calling
    /// [`execute_scripts`](Self::execute_scripts), and then serve them from memory
    /// via a custom fetcher (see [`with_fetcher`](Self::with_fetcher)).
    pub fn external_script_urls(&self) -> Vec<Url> {
        self.collect_scripts()
            .iter()
            .filter_map(|script| script.src.as_deref())
            .filter_map(|src| self.resolve_script_url(src))
            .filter(|url| document_may_load(self.base_url.as_ref(), url))
            .collect()
    }

    /// Resolve a script `src` attribute against the document's base URL
    fn resolve_script_url(&self, src: &str) -> Option<Url> {
        match &self.base_url {
            Some(base) => base.join(src).ok(),
            None => Url::parse(src).ok(),
        }
    }

    /// Evaluate arbitrary JavaScript code in the document's script context
    pub fn eval(&mut self, code: &str) {
        self.runtime.sync_named_element_globals();
        self.runtime.eval(code, "<eval>");
        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Drain messages sent from JavaScript via the global
    /// `__blitz_send_message(message)` native function.
    ///
    /// This provides a simple JS -> embedder communication channel (used, for
    /// example, by the WPT runner to collect testharness.js results).
    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().outbound_messages)
    }

    /// Drain uncaught JavaScript errors (from script loading/evaluation, event
    /// listeners, timer callbacks and promise jobs).
    ///
    /// Errors are captured rather than printed: it is up to the embedder to
    /// drain them and decide how to surface them (log, record as test
    /// failures, ...). At most 256 errors are retained between drains. When the
    /// `tracing` feature is enabled errors are additionally logged via
    /// `tracing::error!`.
    pub fn take_js_errors(&mut self) -> Vec<String> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().uncaught_errors)
    }

    /// Drain the messages the page's JavaScript wrote to the console
    /// (`console.log`, `console.warn`...). At most 1000 are kept between drains.
    pub fn take_console_messages(&mut self) -> Vec<ConsoleMessage> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().console_messages)
    }

    /// The fake and partial APIs the page used since it was loaded, the most
    /// used first (see [`COMPAT_REGISTRY`](crate::COMPAT_REGISTRY)). The counts
    /// are not reset by this call.
    pub fn compat_report(&self) -> Vec<crate::CompatUse> {
        crate::compat::report(&self.runtime.ctx.state.borrow())
    }

    /// Free now the detached trees that nothing can reach any more: removed
    /// nodes that no script holds and the runtime no longer needs. Returns how
    /// many nodes were freed. [`poll`](Document::poll) does this on its own,
    /// at most every 250 ms.
    ///
    /// Trees script once touched are only freed when the JavaScript heap is
    /// collected, which this does when enough of them wait and the last
    /// collection is far enough behind (see [`Self::collect_detached_nodes`]).
    pub fn free_detached_nodes(&mut self) -> usize {
        self.last_detached_sweep = Some(Instant::now());
        let freed = crate::detached::free_unreachable_detached_trees(&self.runtime.ctx);
        self.free_dead_wasm_stores();
        let waiting_bytes = crate::wrapped_trees::waiting_bytes_estimate(&self.memory_counts());
        self.collection_schedule.note_waiting_bytes(waiting_bytes);
        if self.collection_schedule.is_due(waiting_bytes, Instant::now()) {
            freed + self.collect_detached_nodes()
        } else {
            freed
        }
    }

    /// Collect the JavaScript heap now and free every detached tree that
    /// nothing reaches, including those whose wrappers script dropped, and the
    /// WebAssembly stores and modules script dropped. Returns how many nodes
    /// were freed. Costs a pause proportional to the JavaScript heap:
    /// [`free_detached_nodes`](Self::free_detached_nodes) calls it only when it
    /// is worth it.
    pub fn collect_detached_nodes(&mut self) -> usize {
        let started_at = Instant::now();
        let waiting_before = crate::wrapped_trees::waiting_bytes_estimate(&self.memory_counts());
        // Between tasks nothing may stay alive just because a `WeakRef` was read
        self.runtime.clear_kept_objects();
        let ctx = &self.runtime.ctx;
        let freed = crate::detached::free_unreachable_detached_trees(ctx)
            + crate::wrapped_trees::free_trees_script_no_longer_holds(ctx);
        self.free_dead_wasm_stores();
        let waiting_bytes = crate::wrapped_trees::waiting_bytes_estimate(&self.memory_counts());
        self.collection_schedule.record(
            started_at,
            Instant::now(),
            waiting_before.saturating_sub(waiting_bytes),
            waiting_bytes,
        );
        freed
    }

    /// Drop the WebAssembly stores and modules whose JavaScript objects were
    /// collected (cheap: it only looks at weak handles)
    fn free_dead_wasm_stores(&self) -> usize {
        let wasm = self.runtime.ctx.state.borrow().wasm.clone();
        wasm.free_dead()
    }

    /// What the page keeps in memory now: nodes (attached and detached),
    /// JavaScript wrappers, listeners, canvases and WebAssembly handles
    pub fn memory_counts(&self) -> crate::MemoryCounts {
        crate::memory::count(&self.inner.borrow(), &self.runtime.ctx.state.borrow())
    }

    /// Evaluate code typed in a console: returns the completion value
    /// formatted for display, or the error it threw (which is not recorded as
    /// an uncaught error).
    pub fn eval_value(&mut self, code: &str) -> Result<String, String> {
        self.runtime.sync_named_element_globals();
        let result = self.runtime.eval_value(code);
        self.request_redraw();
        self.arm_timer_thread();
        result
    }

    /// Record an error for collection via [`take_js_errors`](Self::take_js_errors)
    fn record_error(&mut self, message: String) {
        #[cfg(feature = "tracing")]
        tracing::error!("blitz-vibey-script: {message}");
        self.runtime.ctx.state.borrow_mut().record_error(message);
    }

    /// What stops the running script from another thread: a script which never
    /// ends (`while (true) {}`) cannot be stopped from its own. JavaScript
    /// cannot catch the interruption; the event loop goes on with the next
    /// task, and [`take_interruptions`](Self::take_interruptions) tells of it.
    pub fn interrupt_handle(&self) -> InterruptHandle {
        self.runtime.ctx.state.borrow().script_runs.handle()
    }

    /// Interrupt every script which runs for longer than `limit`, for
    /// embedders without a user who can decide (see
    /// [`interrupt_handle`](Self::interrupt_handle)). Counted from when the
    /// engine enters JavaScript to when it is back: one script, one callback
    /// or one round of microtasks. Fails if the thread that watches the time
    /// cannot start.
    pub fn stop_scripts_running_longer_than(&self, limit: std::time::Duration) -> std::io::Result<()> {
        crate::interruption::stop_scripts_running_longer_than(limit, &self.runtime.ctx.state.borrow().script_runs)
    }

    /// Drain the scripts that were interrupted (see
    /// [`interrupt_handle`](Self::interrupt_handle)). At most 256 are kept
    /// between drains.
    pub fn take_interruptions(&mut self) -> Vec<ScriptInterruption> {
        std::mem::take(&mut self.runtime.ctx.state.borrow_mut().interruptions)
    }

    /// Boa's runtime limits for this document's JavaScript: loop iterations,
    /// recursion depth and VM stack size.
    ///
    /// Embedders that run untrusted pages can bound the time a script takes
    /// with [`interrupt_handle`](Self::interrupt_handle) or
    /// [`stop_scripts_running_longer_than`](Self::stop_scripts_running_longer_than):
    /// a count of iterations says little about it.
    /// Exceeding a limit throws an error that JavaScript cannot catch. The
    /// script stops, and the error is reported through
    /// [`take_js_errors`](Self::take_js_errors).
    pub fn runtime_limits_mut(&mut self) -> &mut boa_engine::vm::RuntimeLimits {
        self.runtime.context.runtime_limits_mut()
    }

    /// The user's preferred languages, most preferred first (e.g. `["it-IT",
    /// "it", "en"]`), exposed as `navigator.language`/`navigator.languages`.
    /// Should match the `Accept-Language` the network sends.
    pub fn set_languages(&mut self, languages: &[&str]) {
        self.runtime.ctx.state.borrow_mut().languages = languages.iter().map(|l| l.to_string()).collect();
    }

    /// The deadline of the soonest pending JS timer (if any).
    ///
    /// Embedders which drive the document manually (rather than through an
    /// event loop `Waker`) can sleep until this deadline and then call
    /// [`poll`](Document::poll) to run due timers.
    pub fn next_timer_deadline(&self) -> Option<Timestamp> {
        self.runtime.next_timer_deadline()
    }

    /// The HTML standard's "update the rendering" (Iris B4, step 4): the
    /// rendering steps script can observe, in the standard's order (see
    /// `runtime/rendering.rs`). [`poll`](Document::poll) runs it once per
    /// frame when something wants it; an embedder may also call it itself.
    /// Returns `true` if any JavaScript was run.
    pub fn update_the_rendering(&mut self) -> bool {
        let now = self.clock_now();
        let change = self.runtime.start_rendering_update(now);
        let mut ran = self.runtime.run_resize_steps(change);
        // `scroll` and the other events Blitz queued
        ran |= self.dispatch_pending_events();
        ran |= self.runtime.evaluate_media_queries(change);
        // CSS animation and transition events: Blitz does not fire them yet
        ran |= self.runtime.run_animation_frame_callbacks(now);
        // Style and layout: resolved on demand by the observers below, and
        // by the embedder before it paints
        ran |= self.runtime.update_layout_observers();
        if ran {
            // The `<script>`s the callbacks inserted (see `runtime/scripts.rs`)
            self.runtime.perform_microtask_checkpoint("rendering update");
        }
        ran
    }

    /// Show or hide the page (its window minimized or restored). A hidden
    /// page gets no rendering updates, its timers run at most once a
    /// second, and `document.visibilityState` says `"hidden"`; a change
    /// fires `visibilitychange` at the document.
    pub fn set_page_visible(&mut self, visible: bool) {
        let changed = {
            let mut state = self.runtime.ctx.state.borrow_mut();
            std::mem::replace(&mut state.rendering.page_hidden, !visible) == visible
        };
        if changed {
            self.runtime.dispatch_document_event("visibilitychange");
        }
    }

    /// Whether the page is shown (see [`Self::set_page_visible`]).
    pub fn page_visible(&self) -> bool {
        !self.runtime.ctx.state.borrow().rendering.page_hidden
    }

    /// Dispatch the events queued on the document by scripts (e.g. focus
    /// events from `element.focus()`) or by Blitz (`scroll`). Returns `true`
    /// if there were any.
    fn dispatch_pending_events(&mut self) -> bool {
        if !self.inner.borrow().has_pending_events() {
            return false;
        }
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        EventDriver::new(&mut self.inner, handler).flush_pending_events();
        true
    }

    /// Dispatch a synthetic DOM event (e.g. a click created with
    /// [`Node::synthetic_click_event`](blitz_dom::Node::synthetic_click_event))
    /// through the document's event driver. The event is exposed to JavaScript
    /// event listeners, and Blitz's default actions run unless prevented.
    pub fn dispatch_dom_event(&mut self, event: DomEvent) {
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        let mut driver = EventDriver::new(&mut self.inner, handler);
        driver.handle_dom_event(event);

        self.request_redraw();
        self.arm_timer_thread();
    }

    /// Find `<script>` elements in document order
    fn collect_scripts(&self) -> Vec<PendingScript> {
        let doc = self.inner.borrow();
        let mut scripts = Vec::new();
        let mut stack = vec![doc.root_node().id];

        while let Some(node_id) = stack.pop() {
            let Some(node) = doc.get_node(node_id) else {
                continue;
            };

            if let Some(element) = node.element_data() {
                if element.name.local == blitz_dom::local_name!("script") {
                    // Skip non-JavaScript script types (e.g. JSON data blocks)
                    let script_type = element
                        .attr(blitz_dom::local_name!("type"))
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    let is_js = matches!(
                        script_type.as_str(),
                        "" | "text/javascript" | "application/javascript" | "module" | "importmap"
                    );
                    if is_js {
                        scripts.push(PendingScript {
                            node_id,
                            is_import_map: script_type == "importmap",
                            src: element
                                .attr(blitz_dom::local_name!("src"))
                                .map(str::to_string),
                            inline_text: node.text_content(),
                            is_module: script_type == "module",
                        });
                    }
                    continue;
                }
            }

            stack.extend(node.children.iter().rev().copied());
        }

        scripts
    }

    fn request_redraw(&self) {
        self.inner.borrow().shell_provider.request_redraw();
    }

    /// Ensure the timer thread is armed to wake the event loop when the next
    /// JS timer is due.
    fn arm_timer_thread(&mut self) {
        if !self.timer_thread_enabled {
            return;
        }
        let Some(deadline) = self.runtime.next_timer_deadline() else {
            return;
        };
        let deadline = Instant::now() + (deadline - self.clock_now());

        let sender = self.timer_thread.get_or_insert_with(|| {
            let (tx, rx) = channel::<Instant>();
            let waker = Arc::clone(&self.waker);
            std::thread::Builder::new()
                .name("blitz-vibey-script-timers".to_string())
                .spawn(move || timer_thread_main(rx, waker))
                .expect("failed to spawn timer thread");
            tx
        });

        // If the thread has exited (channel disconnected) drop the sender so a
        // new thread is spawned next time.
        if sender.send(deadline).is_err() {
            self.timer_thread = None;
        }
    }
}

/// Background thread which wakes the event loop when JS timers are due
fn timer_thread_main(rx: Receiver<Instant>, waker: Arc<Mutex<Option<Waker>>>) {
    let mut deadline: Option<Instant> = None;

    loop {
        match deadline {
            None => match rx.recv() {
                Ok(new_deadline) => deadline = Some(new_deadline),
                Err(_) => return,
            },
            Some(current) => {
                let now = Instant::now();
                if current <= now {
                    if let Some(waker) = waker.lock().unwrap().as_ref() {
                        waker.wake_by_ref();
                    }
                    deadline = None;
                    continue;
                }
                match rx.recv_timeout(current - now) {
                    Ok(new_deadline) => deadline = Some(new_deadline.min(current)),
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(waker) = waker.lock().unwrap().as_ref() {
                            waker.wake_by_ref();
                        }
                        deadline = None;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }
}

impl Document for ScriptDocument {
    fn inner(&self) -> DocGuard<'_> {
        DocGuard::RefCell(self.inner.borrow())
    }

    fn inner_mut(&mut self) -> DocGuardMut<'_> {
        DocGuardMut::RefCell(self.inner.borrow_mut())
    }

    fn handle_ui_event(&mut self, event: UiEvent) {
        let handler = ScriptEventHandler {
            runtime: &mut self.runtime,
        };
        let mut driver = EventDriver::new(&mut self.inner, handler);
        driver.handle_ui_event(event);

        // JS may have mutated the DOM or scheduled timers
        self.request_redraw();
        self.arm_timer_thread();
    }

    fn poll(&mut self, task_context: Option<TaskContext>) -> bool {
        // Store the waker so the timer thread can wake the event loop
        if let Some(cx) = &task_context {
            let mut waker = self.waker.lock().unwrap();
            let stale = waker
                .as_ref()
                .map(|old| !old.will_wake(cx.waker()))
                .unwrap_or(true);
            if stale {
                *waker = Some(cx.waker().clone());
            }
        }

        // Free what was removed in earlier tasks. At the start of the turn: no
        // script is running, and the embedder has had the chance to lay the
        // document out since, so layout no longer refers to the removed nodes.
        let sweep_due = self
            .last_detached_sweep
            .is_none_or(|last| last.elapsed() >= DETACHED_SWEEP_INTERVAL);
        if sweep_due {
            self.free_detached_nodes();
        }

        self.runtime.remember_first_viewport();

        // Execute scripts on first poll if they haven't been run explicitly
        let mut ran = false;
        if !self.scripts_executed {
            self.execute_scripts();
            ran = true;
        }

        ran |= self.runtime.deliver_network_responses();
        // Inserted scripts whose source arrived, each a task of its own
        ran |= self.runtime.run_inserted_scripts();
        // `unhandledrejection` and `rejectionhandled`, from the tasks queued
        // by the microtask checkpoints so far
        ran |= self.runtime.run_promise_rejection_tasks();
        ran |= self.fire_load_event_when_ready();
        ran |= self.runtime.run_due_timers();
        ran |= self.runtime.run_promise_rejection_tasks();
        // Canvas pixels drawn by scripts become visible
        ran |= crate::runtime::canvas::flush(&self.runtime.ctx);
        ran |= self.runtime.fire_link_loads();

        // Deliver mutations made outside of script (e.g. by the embedder) to
        // `MutationObserver`s
        if !self.runtime.ctx.state.borrow().mutation_log.is_empty() {
            self.runtime.perform_microtask_checkpoint("mutation observers");
        }

        // At most once per frame, when something wants it
        if self.runtime.rendering_update_due() {
            ran |= self.update_the_rendering();
        }

        // Dispatch events queued on the document by scripts (e.g. focus events from
        // `element.focus()`) or by the embedder since it was last driven
        ran |= self.dispatch_pending_events();

        self.arm_timer_thread();
        ran
    }
}
