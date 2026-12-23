//! `<script>` elements inserted by script, and `document.currentScript`.
//!
//! Per the HTML spec, a script element runs once ("already started"): the
//! parser's scripts run from [`ScriptDocument::execute_scripts`](crate::ScriptDocument::execute_scripts);
//! scripts inserted later with DOM methods (`appendChild`, `append`...) are
//! prepared when they become connected to the document; scripts created by
//! `innerHTML` never run. Loaders rely on this: Next.js/Turbopack chunks,
//! Google Tag Manager, jQuery's `getScript`, JSONP.
//!
//! Preparing a script marks it started at once, inside the insertion (Iris
//! B4, step 5): removing it right after does not stop it. Inline classic
//! scripts run right there, as in browsers. The others wait in
//! [`InsertedScripts`](crate::inserted_scripts::InsertedScripts): external
//! sources are fetched without blocking, through
//! [`ScriptFetcher::start_fetch`](crate::ScriptFetcher::start_fetch), and each
//! script later runs as a task of its own, followed by its `load` or `error`
//! event. Scripts that are not async run in insertion order; async ones as
//! soon as their source arrives.
//!
//! Scripts written by `document.write` belong to the parser instead: in
//! browsers they block it. They are fetched at once and run as soon as the
//! parser script that wrote them returns, before the next one.

use blitz_dom::{NodeId, local_name};
use boa_engine::{Context, JsResult, JsValue};
use url::Url;

use super::ScriptRuntime;
use blitz_traits::events::EventState;

use crate::dom::event::create_event;
use crate::fetch::document_may_load;
use crate::inserted_scripts::{ExecutionOrder, PreparedKind, PreparedScript, ScriptReply};
use crate::state::DomCtx;

/// The most inserted scripts run in one poll: the others wait for the next
/// one, so that a page inserting thousands of scripts does not hold back
/// rendering and input.
const MAX_INSERTED_SCRIPTS_PER_ROUND: usize = 64;

/// What kind of script an element holds, from its `type` attribute.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ScriptKind {
    Classic,
    Module,
    /// `<script type="importmap">`
    ImportMap,
    /// Data blocks (`application/ld+json`, templates...): never executed.
    Other,
}

pub(crate) fn script_kind(element: &blitz_dom::ElementData) -> ScriptKind {
    let script_type = element.attr(local_name!("type")).unwrap_or("").trim().to_ascii_lowercase();
    match script_type.as_str() {
        "" | "text/javascript" | "application/javascript" | "application/ecmascript" | "text/ecmascript" => {
            ScriptKind::Classic
        }
        "module" => ScriptKind::Module,
        "importmap" => ScriptKind::ImportMap,
        _ => ScriptKind::Other,
    }
}

/// The `<script>` elements in the subtrees of `roots`, in tree order
fn scripts_in_subtrees(doc: &blitz_dom::BaseDocument, roots: &[NodeId]) -> Vec<NodeId> {
    let mut found = Vec::new();
    for &root in roots {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get_node(id) else { continue };
            if node.element_data().is_some_and(|e| e.name.local == local_name!("script")) {
                found.push(id);
            }
            // Reversed, so that the first child comes off the stack first
            stack.extend(node.children.iter().rev().copied());
        }
    }
    found
}

fn is_connected(doc: &blitz_dom::BaseDocument, mut id: NodeId) -> bool {
    let root = doc.root_node().id;
    loop {
        if id == root {
            return true;
        }
        match doc.get_node(id).and_then(|node| node.parent) {
            Some(parent) => id = parent,
            None => return false,
        }
    }
}

/// Mark every `<script>` in the subtree of `root` as already started (so it
/// never runs): used for the parser's scripts and for `innerHTML`.
pub(crate) fn mark_started(ctx: &DomCtx, root: NodeId) {
    let found = scripts_in_subtrees(&ctx.doc.borrow(), &[root]);
    ctx.state.borrow_mut().started_scripts.extend(found);
}

/// What to do with an inline classic script found by [`prepare_inserted_scripts`]
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum InlineClassicScripts {
    /// Run it now, inside the insertion, as browsers do
    RunNow,
    /// Queue it as a task: script cannot run where the insertion was noticed
    RunAsTask,
}

/// Prepare the `<script>`s that the insertion which made the mutation
/// records from `seq` on connected to the document. Called by the DOM's
/// insertion methods (`appendChild` and friends) right after inserting:
/// code right after the insertion relies on inline scripts having run
/// (Next.js's `<Script>` sets globals that the next effect uses).
pub(crate) fn prepare_scripts_inserted_since(ctx: &DomCtx, seq: u64, context: &mut Context) {
    let inserted = ctx.state.borrow().mutation_log.inserted_since(seq);
    if !inserted.is_empty() {
        prepare_inserted_scripts(ctx, &inserted, context, InlineClassicScripts::RunNow);
    }
}

/// Prepare the not-yet-started `<script>` elements in the subtrees of
/// `inserted` that are connected to the document (the HTML standard's
/// "prepare the script element", for scripts the parser did not insert).
pub(crate) fn prepare_inserted_scripts(
    ctx: &DomCtx,
    inserted: &[NodeId],
    context: &mut Context,
    inline_classic: InlineClassicScripts,
) {
    let found = scripts_in_subtrees(&ctx.doc.borrow(), inserted);
    for id in found {
        prepare_script(ctx, id, context, inline_classic);
    }
}

/// What [`prepare_script`] reads from a script element
struct ScriptElement {
    kind: ScriptKind,
    src: Option<String>,
    text: String,
    has_async_attribute: bool,
    has_nomodule_attribute: bool,
}

/// The script element `id`, if it is connected and not started yet
fn read_script_to_prepare(ctx: &DomCtx, id: NodeId) -> Option<ScriptElement> {
    if ctx.state.borrow().started_scripts.contains(&id) {
        return None;
    }
    let doc = ctx.doc.borrow();
    let node = doc.get_node(id)?;
    let element = node.element_data()?;
    if !is_connected(&doc, id) {
        return None;
    }
    Some(ScriptElement {
        kind: script_kind(element),
        src: element.attr(local_name!("src")).map(str::to_owned),
        text: node.text_content(),
        has_async_attribute: element.attr(local_name!("async")).is_some(),
        has_nomodule_attribute: element.attr(local_name!("nomodule")).is_some(),
    })
}

/// "Prepare the script element" for one inserted script. Rechecks that it is
/// still connected and not started: a script run before it in the same
/// insertion may have moved it.
fn prepare_script(ctx: &DomCtx, id: NodeId, context: &mut Context, inline_classic: InlineClassicScripts) {
    let Some(script) = read_script_to_prepare(ctx, id) else { return };
    let kind = match script.kind {
        // Data blocks are not started: changing their type and inserting
        // them again may still run them
        ScriptKind::Other => return,
        ScriptKind::Classic => PreparedKind::Classic,
        ScriptKind::Module => PreparedKind::Module,
        ScriptKind::ImportMap => PreparedKind::ImportMap,
    };
    // An empty inline script is not started either
    if script.src.is_none() && script.text.is_empty() {
        return;
    }
    ctx.state.borrow_mut().started_scripts.insert(id);
    if kind == PreparedKind::Classic && script.has_nomodule_attribute {
        return;
    }
    let order = if script.has_async_attribute || !ctx.state.borrow().scripts_not_force_async.contains(&id) {
        ExecutionOrder::AsSoonAsPossible
    } else {
        ExecutionOrder::InOrder
    };
    let written = ctx.state.borrow_mut().written_scripts.remove(&id);
    let prepared = |source| PreparedScript { node: id, kind, url: None, source: Some(source) };
    match (kind, script.src) {
        (PreparedKind::Classic, None) if inline_classic == InlineClassicScripts::RunNow => {
            run_inline_classic_script_now(ctx, id, &script.text, context);
        }
        // An external `async` script written by the parser does not block
        // it: it runs as soon as it arrives, like an inserted one
        (_, src) if written && !(src.is_some() && script.has_async_attribute) => {
            prepare_written_script(ctx, id, kind, src, script.text, context);
        }
        (PreparedKind::Classic | PreparedKind::ImportMap, None) => {
            queue_prepared_script(ctx, prepared(Ok(script.text)), ExecutionOrder::AsSoonAsPossible);
        }
        (PreparedKind::ImportMap, Some(_)) => queue_prepared_script(
            ctx,
            prepared(Err("an import map cannot come from an external file".to_string())),
            ExecutionOrder::AsSoonAsPossible,
        ),
        (PreparedKind::Module, None) => queue_prepared_script(ctx, prepared(Ok(script.text)), order),
        (_, Some(src)) => prepare_external_script(ctx, id, kind, &src, order, context),
    }
}

fn queue_prepared_script(ctx: &DomCtx, script: PreparedScript, order: ExecutionOrder) {
    ctx.state.borrow_mut().inserted_scripts.add(script, order);
}

/// Start fetching the source of an external inserted script. A script that
/// cannot be fetched gets its `error` event as a task of its own, as the
/// standard queues it.
fn prepare_external_script(
    ctx: &DomCtx,
    id: NodeId,
    kind: PreparedKind,
    src: &str,
    order: ExecutionOrder,
    context: &mut Context,
) {
    let failed = |message: String| PreparedScript { node: id, kind, url: None, source: Some(Err(message)) };
    let url = match resolve_script_url(ctx, src) {
        Ok(url) => url,
        Err(message) => return queue_prepared_script(ctx, failed(message), ExecutionOrder::AsSoonAsPossible),
    };
    if url.scheme() == "blob" {
        let source = blob_text(&url, context).ok_or_else(|| format!("failed to fetch script {url}: no such blob"));
        let script = PreparedScript { node: id, kind, url: Some(url), source: Some(source) };
        return queue_prepared_script(ctx, script, order);
    }
    let started = {
        let mut state = ctx.state.borrow_mut();
        match state.fetcher.clone() {
            Some(_) if state.inserted_scripts.is_full() => {
                Err(format!("failed to fetch script {url}: too many inserted scripts are waiting"))
            }
            None => Err(format!("failed to fetch script {url}: no fetcher")),
            Some(fetcher) => {
                let download_id = state.inserted_scripts.start_download(id);
                let reply = ScriptReply::new(download_id, state.inserted_scripts.inbox.clone(), state.net_waker.clone());
                let script = PreparedScript { node: id, kind, url: Some(url.clone()), source: None };
                state.inserted_scripts.add(script, order);
                Ok((fetcher, reply))
            }
        }
    };
    match started {
        // No state borrow here: a fetcher may answer at once
        Ok((fetcher, reply)) => fetcher.borrow().start_fetch(&url, reply),
        Err(message) => queue_prepared_script(ctx, failed(message), ExecutionOrder::AsSoonAsPossible),
    }
}

/// Prepare a script written by `document.write`: fetch its source now, as
/// the parser would, so that it runs before the next parser script.
fn prepare_written_script(
    ctx: &DomCtx,
    id: NodeId,
    kind: PreparedKind,
    src: Option<String>,
    text: String,
    context: &mut Context,
) {
    let (url, source) = match src {
        None => (None, Ok(text)),
        Some(src) => match resolve_script_url(ctx, &src) {
            Err(message) => (None, Err(message)),
            Ok(url) if url.scheme() == "blob" => {
                let source = blob_text(&url, context).ok_or_else(|| format!("failed to fetch script {url}: no such blob"));
                (Some(url), source)
            }
            Ok(url) => {
                let fetcher = ctx.state.borrow().fetcher.clone();
                let source = match fetcher {
                    Some(fetcher) => fetcher.borrow().fetch(&url).map_err(|error| format!("failed to fetch script {url}: {error}")),
                    None => Err(format!("failed to fetch script {url}: no fetcher")),
                };
                (Some(url), source)
            }
        },
    };
    let script = PreparedScript { node: id, kind, url, source: Some(source) };
    ctx.state.borrow_mut().inserted_scripts.add_parser_blocking(script);
}

/// The URL of an inserted script's `src`, if the document may load it
fn resolve_script_url(ctx: &DomCtx, src: &str) -> Result<Url, String> {
    if src.is_empty() {
        return Err("failed to fetch script: its src attribute is empty".to_string());
    }
    let base = ctx.state.borrow().base_url.clone();
    let url = match &base {
        Some(base) => base.join(src),
        None => Url::parse(src),
    }
    .map_err(|e| format!("could not resolve script URL {src:?}: {e}"))?;
    if !document_may_load(base.as_ref(), &url) {
        return Err(format!("failed to fetch script {url}: not allowed to load local resource"));
    }
    Ok(url)
}

/// Run an inline classic script inside the insertion that connected it
fn run_inline_classic_script_now(ctx: &DomCtx, id: NodeId, text: &str, context: &mut Context) {
    let previous = ctx.state.borrow_mut().current_script.replace(id);
    let name = super::errors::inline_script_name(ctx);
    let source = boa_engine::Source::from_reader(text.as_bytes(), Some(std::path::Path::new(&name)));
    let result = crate::limits::check_source(text)
        .and_then(|()| super::event_loop::run_script(ctx, context, |context| context.eval(source)));
    ctx.state.borrow_mut().current_script = previous;
    if let Err(error) = result {
        super::errors::report_exception(ctx, context, &name, &error, Some(&name));
    }
}

/// The text of a `blob:` URL made by `URL.createObjectURL` in this page.
fn blob_text(url: &Url, context: &mut Context) -> Option<String> {
    let read = context.global_object().get(boa_engine::js_string!("__blitz_blob_text"), context).ok()?;
    let read = read.as_callable()?;
    let text = read.call(&JsValue::undefined(), &[boa_engine::JsString::from(url.as_str()).into()], context).ok()?;
    text.as_string().map(|s| s.to_std_string_escaped())
}

impl ScriptRuntime {
    /// Run a parser script (`run`), then the scripts it wrote with
    /// `document.write`, in the order they were written (with those they
    /// wrote in turn). Meanwhile `document.write` writes.
    pub(crate) fn run_parser_script(&mut self, run: impl FnOnce(&mut Self)) {
        let was_running = std::mem::replace(&mut self.ctx.state.borrow_mut().running_parser_script, true);
        run(self);
        self.run_written_scripts();
        self.ctx.state.borrow_mut().running_parser_script = was_running;
    }

    /// Run the scripts written by `document.write` (at most
    /// [`MAX_INSERTED_SCRIPTS_PER_ROUND`] at once). Returns `true` if any ran.
    fn run_written_scripts(&mut self) -> bool {
        let mut ran = false;
        for _ in 0..MAX_INSERTED_SCRIPTS_PER_ROUND {
            let Some(script) = self.ctx.state.borrow_mut().inserted_scripts.take_parser_blocking() else {
                break;
            };
            let was_running = std::mem::replace(&mut self.ctx.state.borrow_mut().running_parser_script, true);
            self.execute_inserted_script(script);
            self.ctx.state.borrow_mut().running_parser_script = was_running;
            ran = true;
        }
        ran
    }

    /// Run the inserted scripts whose turn has come, each as a task of its
    /// own (at most [`MAX_INSERTED_SCRIPTS_PER_ROUND`]). Returns `true` if
    /// any ran.
    pub(crate) fn run_inserted_scripts(&mut self) -> bool {
        self.ctx.state.borrow_mut().inserted_scripts.receive_downloads();
        // Written scripts left over (the parser is done): they go first
        let mut ran = self.run_written_scripts();
        for _ in 0..MAX_INSERTED_SCRIPTS_PER_ROUND {
            let Some(script) = self.ctx.state.borrow_mut().inserted_scripts.take_ready() else {
                break;
            };
            self.execute_inserted_script(script);
            ran = true;
        }
        ran
    }

    /// Whether an inserted script waits for its source or its turn: the
    /// document's `load` event waits for it
    pub(crate) fn inserted_scripts_waiting(&self) -> bool {
        !self.ctx.state.borrow().inserted_scripts.is_empty()
    }

    /// "Execute the script element": run it, then fire `load` if it came
    /// from a file, or fire `error` if its source could not be fetched. Each
    /// callback is followed by a microtask checkpoint.
    fn execute_inserted_script(&mut self, script: PreparedScript) {
        let code = match script.source {
            Some(Ok(code)) => code,
            Some(Err(message)) => {
                self.ctx.state.borrow_mut().record_error(message);
                self.fire_simple_event(script.node, "error");
                return;
            }
            None => return,
        };
        match script.kind {
            PreparedKind::ImportMap => self.add_import_map(&code),
            PreparedKind::Module => {
                let base = script.url.clone().or_else(|| self.ctx.state.borrow().base_url.clone());
                self.eval_module(&code, base.as_ref());
            }
            PreparedKind::Classic => {
                let description = match &script.url {
                    Some(url) => url.to_string(),
                    None => super::errors::inline_script_name(&self.ctx),
                };
                let previous = self.set_current_script(Some(script.node));
                self.eval_internal(&code, &description);
                self.set_current_script(previous);
                self.perform_microtask_checkpoint(&description);
            }
        }
        if script.url.is_some() {
            self.fire_simple_event(script.node, "load");
        }
    }

    /// Set the script exposed as `document.currentScript`, returning the previous one.
    pub(crate) fn set_current_script(&mut self, script: Option<NodeId>) -> Option<NodeId> {
        std::mem::replace(&mut self.ctx.state.borrow_mut().current_script, script)
    }

    /// Dispatch a non-bubbling `load`/`error` event at a script element, with
    /// a microtask checkpoint after its listeners
    fn fire_simple_event(&mut self, target: NodeId, name: &str) {
        let mut event_state = EventState::default();
        let name_owned = name.to_string();
        let ran = self.dispatch_event_inner(
            &[target],
            name,
            false,
            move |ctx, target, context| create_event(ctx, &name_owned, false, false, target, context),
            &mut event_state,
        );
        if ran {
            self.perform_microtask_checkpoint(name);
        }
    }
}

/// `__blitz_running_parser_script()`: whether `document.write` may write now
pub(super) fn running_parser_script(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = crate::dom::dom_ctx(context)?;
    Ok(ctx.state.borrow().running_parser_script.into())
}

/// `__blitz_mark_written_script(script)`: note a script made by
/// `document.write`, which blocks the parser when it is prepared
pub(super) fn mark_written_script(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = crate::dom::dom_ctx(context)?;
    if let Some(node_id) = args.first().and_then(crate::dom::node_id_of_value) {
        ctx.state.borrow_mut().written_scripts.insert(node_id);
    }
    Ok(JsValue::undefined())
}

/// `__blitz_script_force_async(script)`: the script's "force async" flag
/// (see [`crate::state::RuntimeState::scripts_not_force_async`])
pub(super) fn script_force_async(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = crate::dom::dom_ctx(context)?;
    let Some(node_id) = args.first().and_then(crate::dom::node_id_of_value) else {
        return Ok(false.into());
    };
    Ok((!ctx.state.borrow().scripts_not_force_async.contains(&node_id)).into())
}

/// `__blitz_set_script_force_async(script, on)`: set the script's "force
/// async" flag (`script.async = …` turns it off)
pub(super) fn set_script_force_async(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = crate::dom::dom_ctx(context)?;
    let Some(node_id) = args.first().and_then(crate::dom::node_id_of_value) else {
        return Ok(JsValue::undefined());
    };
    let on = args.get(1).is_some_and(JsValue::to_boolean);
    let mut state = ctx.state.borrow_mut();
    if on {
        state.scripts_not_force_async.remove(&node_id);
    } else {
        state.scripts_not_force_async.insert(node_id);
    }
    Ok(JsValue::undefined())
}
