//! `<script>` elements inserted by script, and `document.currentScript`.
//!
//! Per the HTML spec, a script element runs once ("already started"): the
//! parser's scripts run from [`ScriptDocument::execute_scripts`](crate::ScriptDocument::execute_scripts);
//! scripts inserted later with DOM methods (`appendChild`, `append`...) run
//! when they become connected to the document; scripts created by `innerHTML`
//! never run. Loaders rely on this: Next.js/Turbopack chunks, Google Tag
//! Manager, jQuery's `getScript`, JSONP.
//!
//! Inserted scripts run right after the task that inserted them (at the next
//! microtask checkpoint, see [`ScriptRuntime::run_jobs`]), not synchronously
//! inside `appendChild`; external ones are fetched through the document's
//! [`ScriptFetcher`](crate::ScriptFetcher) and get a `load` or `error` event.

use blitz_dom::{NodeId, local_name};
use url::Url;

use super::ScriptRuntime;
use blitz_traits::events::EventState;

use crate::dom::event::create_event;
use crate::fetch::document_may_load;
use crate::state::DomCtx;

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

/// Mark every `<script>` in the subtree of `root` as already started (so it
/// never runs): used for the parser's scripts and for `innerHTML`.
pub(crate) fn mark_started(ctx: &DomCtx, root: NodeId) {
    let doc = ctx.doc.borrow();
    let mut found = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = doc.get_node(id) else { continue };
        if node.element_data().is_some_and(|e| e.name.local == local_name!("script")) {
            found.push(id);
        }
        stack.extend(node.children.iter().copied());
    }
    drop(doc);
    ctx.state.borrow_mut().started_scripts.extend(found);
}

/// Queue the not-yet-started `<script>` elements in the subtrees of `inserted`
/// that are now connected to the document.
pub(crate) fn queue_inserted_scripts(ctx: &DomCtx, inserted: &[NodeId]) {
    let doc = ctx.doc.borrow();
    let root = doc.root_node().id;
    let connected = |mut id: NodeId| loop {
        if id == root {
            return true;
        }
        match doc.get_node(id).and_then(|n| n.parent) {
            Some(parent) => id = parent,
            None => return false,
        }
    };
    let mut found = Vec::new();
    for &start in inserted {
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get_node(id) else { continue };
            if node.element_data().is_some_and(|e| e.name.local == local_name!("script")) {
                found.push(id);
            }
            stack.extend(node.children.iter().copied());
        }
    }
    found.retain(|id| connected(*id));
    drop(doc);
    let mut state = ctx.state.borrow_mut();
    for id in found {
        if state.started_scripts.insert(id) {
            state.pending_scripts.push(id);
        }
    }
}

/// Run, right away, the inline classic `<script>`s that the insertion which
/// made the records from `seq` on connected to the document. Browsers run
/// such scripts inside `appendChild`; code right after the insertion relies
/// on them (Next.js's `<Script>` sets globals that the next effect uses).
/// External and module scripts still run at the next checkpoint.
pub(crate) fn run_inline_scripts_now(ctx: &DomCtx, seq: u64, context: &mut boa_engine::Context) {
    let inserted = ctx.state.borrow().mutation_log.inserted_since(seq);
    if inserted.is_empty() {
        return;
    }
    let found: Vec<(NodeId, String)> = {
        let doc = ctx.doc.borrow();
        let root = doc.root_node().id;
        let connected = |mut id: NodeId| loop {
            if id == root {
                return true;
            }
            match doc.get_node(id).and_then(|n| n.parent) {
                Some(parent) => id = parent,
                None => return false,
            }
        };
        let state = ctx.state.borrow();
        let mut found = Vec::new();
        for &start in &inserted {
            let mut stack = vec![start];
            while let Some(id) = stack.pop() {
                let Some(node) = doc.get_node(id) else { continue };
                if let Some(element) = node.element_data() {
                    if element.name.local == local_name!("script")
                        && script_kind(element) == ScriptKind::Classic
                        && element.attr(local_name!("src")).is_none()
                        && !state.started_scripts.contains(&id)
                    {
                        let text = node.text_content();
                        if !text.trim().is_empty() && connected(id) {
                            found.push((id, text));
                        }
                    }
                }
                stack.extend(node.children.iter().copied());
            }
        }
        found
    };
    for (id, text) in found {
        if !ctx.state.borrow_mut().started_scripts.insert(id) {
            continue;
        }
        let previous = std::mem::replace(&mut ctx.state.borrow_mut().current_script, Some(id));
        let source = boa_engine::Source::from_reader(text.as_bytes(), Some(std::path::Path::new("<inserted script>")));
        let result = crate::limits::check_source(&text).and_then(|()| context.eval(source));
        ctx.state.borrow_mut().current_script = previous;
        if let Err(error) = result {
            super::events::report_js_error(ctx, context, "<inserted script>", &error);
        }
    }
}

impl ScriptRuntime {
    /// Run the inserted scripts queued by [`queue_inserted_scripts`], in
    /// insertion order. Returns `true` if any ran.
    pub(crate) fn run_pending_scripts(&mut self) -> bool {
        let pending = std::mem::take(&mut self.ctx.state.borrow_mut().pending_scripts);
        let mut ran = false;
        for id in pending {
            let (kind, src, text) = {
                let doc = self.ctx.doc.borrow();
                let Some(node) = doc.get_node(id) else { continue };
                let Some(element) = node.element_data() else { continue };
                (script_kind(element), element.attr(local_name!("src")).map(str::to_owned), node.text_content())
            };
            if kind == ScriptKind::Other {
                continue;
            }
            if kind == ScriptKind::ImportMap {
                // Import maps are inline only.
                self.add_import_map(&text);
                continue;
            }
            let (code, url) = match src {
                Some(src) => match self.fetch_script(&src) {
                    Ok((code, url)) => (code, Some(url)),
                    Err(error) => {
                        self.ctx.state.borrow_mut().record_error(error);
                        self.fire_simple_event(id, "error");
                        ran = true;
                        continue;
                    }
                },
                None if text.trim().is_empty() => continue,
                None => (text, None),
            };
            let external = url.is_some();
            match kind {
                ScriptKind::Module => {
                    let base = url.or_else(|| self.ctx.state.borrow().base_url.clone());
                    self.eval_module(&code, base.as_ref());
                }
                _ => {
                    let description = url.as_ref().map(Url::as_str).unwrap_or("<inserted script>").to_string();
                    let previous = self.set_current_script(Some(id));
                    self.eval_internal(&code, &description);
                    self.set_current_script(previous);
                }
            }
            if external {
                self.fire_simple_event(id, "load");
            }
            ran = true;
        }
        ran
    }

    /// Set the script exposed as `document.currentScript`, returning the previous one.
    pub(crate) fn set_current_script(&mut self, script: Option<NodeId>) -> Option<NodeId> {
        std::mem::replace(&mut self.ctx.state.borrow_mut().current_script, script)
    }

    fn fetch_script(&mut self, src: &str) -> Result<(String, Url), String> {
        let (base, fetcher) = {
            let state = self.ctx.state.borrow();
            (state.base_url.clone(), state.fetcher.clone())
        };
        let url = match &base {
            Some(base) => base.join(src),
            None => Url::parse(src),
        }
        .map_err(|e| format!("could not resolve script URL {src:?}: {e}"))?;
        if !document_may_load(base.as_ref(), &url) {
            return Err(format!("failed to fetch script {url}: not allowed to load local resource"));
        }
        if url.scheme() == "blob" {
            return self.blob_text(&url).map(|code| (code, url.clone())).ok_or_else(|| format!("failed to fetch script {url}: no such blob"));
        }
        let fetcher = fetcher.ok_or_else(|| format!("failed to fetch script {url}: no fetcher"))?;
        let code = fetcher.borrow().fetch(&url).map_err(|e| format!("failed to fetch script {url}: {e}"))?;
        Ok((code, url))
    }

    /// The text of a `blob:` URL made by `URL.createObjectURL` in this page.
    fn blob_text(&mut self, url: &Url) -> Option<String> {
        let context = &mut self.context;
        let read = context.global_object().get(boa_engine::js_string!("__blitz_blob_text"), context).ok()?;
        let read = read.as_callable()?;
        let text = read.call(&boa_engine::JsValue::undefined(), &[boa_engine::JsString::from(url.as_str()).into()], context).ok()?;
        text.as_string().map(|s| s.to_std_string_escaped())
    }

    /// Dispatch a non-bubbling `load`/`error` event at a script element.
    fn fire_simple_event(&mut self, target: NodeId, name: &str) {
        let mut event_state = EventState::default();
        let name_owned = name.to_string();
        self.dispatch_event_inner(
            &[target],
            name,
            false,
            move |ctx, target, context| create_event(ctx, &name_owned, false, false, target, context),
            &mut event_state,
        );
    }
}
