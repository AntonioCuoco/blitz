//! Shared state accessible from both the Rust side (`ScriptDocument`) and the
//! JavaScript side (native functions registered with the Boa `Context`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use blitz_dom::{BaseDocument, NodeId};
use boa_engine::object::JsObject;
use boa_engine::{Finalize, JsData, Trace};
use url::Url;

use crate::clock::ScriptClock;
use crate::fetch::ScriptFetcher;
use crate::network::{NetInbox, ScriptNetwork, SharedWaker};
use crate::timers::TimerQueue;

/// Prototype objects for the DOM wrapper classes
pub(crate) struct DomProtos {
    pub node: JsObject,
    pub element: JsObject,
    pub character_data: JsObject,
    pub document: JsObject,
    pub event: JsObject,
    pub style: JsObject,
    pub computed_style: JsObject,
}

/// The document's `readyState`
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReadyState {
    #[default]
    Loading,
    Interactive,
    Complete,
}

impl ReadyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Interactive => "interactive",
            Self::Complete => "complete",
        }
    }
}

/// The document's time origin as wall-clock time (`performance.now()` is
/// measured from the document's own [`time_origin`](blitz_dom::BaseDocument::time_origin))
pub(crate) struct TimeOrigin {
    /// The origin in milliseconds since the Unix epoch (`performance.timeOrigin`)
    pub unix_millis: f64,
}

impl Default for TimeOrigin {
    fn default() -> Self {
        let unix_millis = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        Self { unix_millis }
    }
}

/// An event listener registered via `addEventListener`.
///
/// Traced, because the listeners of a node live inside its wrapper (see
/// [`NodeRef`](crate::dom::NodeRef)): the garbage collector must see them.
#[derive(Clone, Trace, Finalize)]
pub(crate) struct Listener {
    pub callback: JsObject,
    pub capture: bool,
    pub once: bool,
}

pub(crate) type ListenerMap = HashMap<String, Vec<Listener>>;

/// State owned by the script runtime but shared (via `Rc`) with the native
/// functions exposed to JavaScript.
///
/// Note: this struct stores Boa GC handles (`JsObject`s) in ordinary Rust
/// collections. That is sound because Boa GC handles held outside of the GC
/// heap act as roots (they keep their referents alive).
#[derive(Default)]
pub(crate) struct RuntimeState {
    /// Prototypes for DOM wrapper objects. Set once during runtime initialisation.
    pub protos: Option<DomProtos>,
    /// Cache of JS wrapper objects, keyed by node id.
    ///
    /// DOM wrappers must be cached so that a given DOM node is always represented
    /// by the *same* JS object: scripts rely on object identity (`===`) and on
    /// expando properties persisting across accesses.
    ///
    /// The wrapper also holds the node's `addEventListener` listeners (see
    /// [`NodeRef`](crate::dom::NodeRef)), so a node with listeners always has
    /// a wrapper here.
    pub node_wrappers: HashMap<NodeId, JsObject>,
    /// The document's single JS Selection wrapper.
    pub selection: Option<JsObject>,
    /// Event listeners registered on `window`.
    pub window_listeners: ListenerMap,
    /// Pending timers (`setTimeout`/`setInterval`)
    pub timers: TimerQueue,
    /// The callbacks waiting for the next rendering update
    /// (`requestAnimationFrame`)
    pub animation_frames: crate::animation_frames::AnimationFrameCallbacks,
    /// The clock driving timer deadlines and `Date`
    pub clock: ScriptClock,
    /// The pixels of `<canvas>` elements with a 2D context
    pub canvases: crate::runtime::canvas::Canvases,
    /// The document's WebAssembly modules and stores (see
    /// [`crate::runtime::wasm`]); shared, so that wasm calls never hold a
    /// borrow of this state
    pub wasm: Rc<crate::runtime::wasm::WasmPage>,
    /// The time origin for `performance.now()`
    pub time_origin: TimeOrigin,
    /// DOM mutations made since they were last processed, shared with the
    /// document (see [`crate::runtime::mutations`])
    pub mutation_log: crate::runtime::mutations::MutationLog,
    /// Whether a `MutationObserver` has ever observed a node, so that mutation
    /// records need to be delivered to JavaScript
    pub deliver_mutations: bool,
    /// What script can observe of rendering: media queries and layout
    /// observers (see [`crate::runtime::rendering`])
    pub rendering: crate::runtime::rendering::RenderingState,
    /// `<link>` elements inserted by script, whose `load` event is still due
    pub pending_link_loads: Vec<NodeId>,
    /// Messages sent from JavaScript to the embedder via the
    /// `__blitz_send_message` native function. Drained with
    /// [`ScriptDocument::take_messages`](crate::ScriptDocument::take_messages).
    pub outbound_messages: Vec<String>,
    /// The value exposed as `document.readyState`
    pub ready_state: ReadyState,
    /// `<script>` elements that already ran or must never run (see
    /// [`crate::runtime::scripts`]).
    pub started_scripts: HashSet<NodeId>,
    /// Inserted `<script>` elements waiting for their source or their turn
    /// (see [`crate::inserted_scripts`]).
    pub inserted_scripts: crate::inserted_scripts::InsertedScripts,
    /// The `<script>` elements whose "force async" flag is off: set by
    /// `script.async = false`, and for scripts made by
    /// `createContextualFragment`. An inserted external script runs in
    /// insertion order only if this is off and it has no `async` attribute.
    /// Scripts made by `document.createElement` start with the flag on.
    pub scripts_not_force_async: HashSet<NodeId>,
    /// The `<script>` elements written by `document.write` and not prepared
    /// yet: like the parser's own, they block it (see
    /// [`crate::runtime::scripts`])
    pub written_scripts: HashSet<NodeId>,
    /// Whether a parser script (or a script it wrote) is running: only then
    /// does `document.write` write, as in Chrome
    pub running_parser_script: bool,
    /// The classic script running now, exposed as `document.currentScript`.
    pub current_script: Option<NodeId>,
    /// `navigator.languages`, most preferred first (empty: `en-US`, `en`).
    /// Set by the embedder with [`ScriptDocument::set_languages`](crate::ScriptDocument::set_languages).
    pub languages: Vec<String>,
    /// Uncaught JavaScript errors (from script loading/evaluation, event
    /// listeners, timer callbacks and promise jobs). Drained with
    /// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
    pub uncaught_errors: Vec<String>,
    /// The runs of scripts, which another thread can interrupt (see
    /// [`crate::interruption`])
    pub script_runs: Rc<crate::interruption::ScriptRuns>,
    /// The scripts interrupted. Drained with
    /// [`ScriptDocument::take_interruptions`](crate::ScriptDocument::take_interruptions).
    pub interruptions: Vec<crate::interruption::ScriptInterruption>,
    /// `console.log`/`info`/`warn`/`error` output. Drained with
    /// [`ScriptDocument::take_console_messages`](crate::ScriptDocument::take_console_messages).
    pub console_messages: Vec<ConsoleMessage>,
    /// Set while a window `error` event is being dispatched for an uncaught
    /// exception, so that exceptions thrown by `error` handlers themselves are
    /// only recorded and not re-dispatched
    pub dispatching_error_event: bool,
    /// The promises rejected without a handler, shared with the host hooks
    /// that Boa tells (see [`crate::promise_rejections`])
    pub promise_rejections: Rc<RefCell<crate::promise_rejections::PromiseRejections>>,
    /// The URLs of the classic scripts of another origin that ran: their
    /// errors reach the page as `"Script error."`, without details (see
    /// [`crate::runtime::errors`])
    pub muted_script_urls: HashSet<String>,
    /// Set when more scripts than [`crate::runtime::errors::MAX_MUTED_SCRIPT_URLS`]
    /// were muted: then every script of another origin is
    pub muted_script_urls_overflowed: bool,
    /// Set while a microtask checkpoint runs, so that a callback inside it
    /// cannot start another one (the HTML standard's "performing a microtask
    /// checkpoint" flag)
    pub performing_microtask_checkpoint: bool,
    /// The document base URL, against which `fetch()` URLs are resolved
    pub base_url: Option<Url>,
    /// The document's own URL (`location`): the file named by the errors of
    /// its inline scripts, and the origin scripts are compared with
    pub document_url: Option<Url>,
    /// Fetcher backing `fetch()` (shared with `<script src>` and module loading)
    pub fetcher: Option<Rc<RefCell<Box<dyn ScriptFetcher>>>>,
    /// The embedder's network for asynchronous `fetch()` and `XMLHttpRequest`
    pub network: Option<Rc<dyn ScriptNetwork>>,
    /// Responses answered by the network, waiting to be delivered to JavaScript
    pub net_inbox: NetInbox,
    /// Woken when a response arrives (shared with the document)
    pub net_waker: SharedWaker,
    /// Requests started and neither answered nor aborted
    pub net_in_flight: HashSet<u64>,
    /// The id of the last request started
    pub last_net_id: u64,
    /// How many times the page used each API of the compat registry, in the
    /// order of [`crate::compat::REGISTRY`] (empty until the first use)
    pub compat_counts: Vec<u32>,
}

/// Maximum number of console messages kept between drains (the oldest are dropped)
const MAX_CONSOLE_MESSAGES: usize = 1000;

/// The severity of a [`ConsoleMessage`]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConsoleLevel {
    /// `console.log` and `console.debug`
    Log,
    Info,
    Warn,
    Error,
}

/// A message written by the page's JavaScript to the console
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleMessage {
    pub level: ConsoleLevel,
    pub text: String,
}

/// Maximum number of errors stored in [`RuntimeState::uncaught_errors`] between
/// drains, so that memory use is bounded for embedders which never drain them
const MAX_STORED_ERRORS: usize = 256;

impl RuntimeState {
    /// Record an error for the embedder to collect via
    /// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
    /// Errors beyond [`MAX_STORED_ERRORS`] are dropped (with a marker) until the
    /// stored errors are drained.
    pub fn record_error(&mut self, message: String) {
        use std::cmp::Ordering;
        match self.uncaught_errors.len().cmp(&MAX_STORED_ERRORS) {
            Ordering::Less => self.uncaught_errors.push(message),
            Ordering::Equal => self
                .uncaught_errors
                .push("(further errors suppressed)".to_string()),
            Ordering::Greater => {}
        }
    }

    /// Record that a script was interrupted, for the embedder. At most
    /// [`MAX_STORED_ERRORS`] are kept between drains.
    pub fn record_interruption(&mut self, interruption: crate::interruption::ScriptInterruption) {
        if self.interruptions.len() < MAX_STORED_ERRORS {
            self.interruptions.push(interruption);
        }
    }

    /// Record a console message for the embedder (see [`ConsoleMessage`])
    pub fn record_console(&mut self, level: ConsoleLevel, text: String) {
        if self.console_messages.len() >= MAX_CONSOLE_MESSAGES {
            self.console_messages.remove(0);
        }
        self.console_messages.push(ConsoleMessage { level, text });
    }

    pub fn protos(&self) -> &DomProtos {
        self.protos
            .as_ref()
            .expect("DOM prototypes not initialised")
    }
}

/// Cloneable handle to the document and the runtime state. This is stored as
/// host-defined data on the Boa [`Context`](boa_engine::Context) so that native
/// functions can access the DOM.
#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct DomCtx {
    #[unsafe_ignore_trace]
    pub doc: Rc<RefCell<BaseDocument>>,
    #[unsafe_ignore_trace]
    pub state: Rc<RefCell<RuntimeState>>,
    /// The job queue, with its drain budget, so that a microtask checkpoint
    /// can run from anywhere the context is (see
    /// [`perform_microtask_checkpoint`](crate::runtime::event_loop::perform_microtask_checkpoint))
    #[unsafe_ignore_trace]
    pub jobs: Rc<crate::jobs::BudgetJobExecutor>,
}

impl DomCtx {
    pub fn new(doc: Rc<RefCell<BaseDocument>>, jobs: Rc<crate::jobs::BudgetJobExecutor>) -> Self {
        // Start the script clock at the document's frame time, so that timers and `Date`
        // run on the same timeline as the document's animations
        let state = RuntimeState {
            clock: ScriptClock::new(doc.borrow().frame_time()),
            ..Default::default()
        };
        Self {
            doc,
            state: Rc::new(RefCell::new(state)),
            jobs,
        }
    }
}
