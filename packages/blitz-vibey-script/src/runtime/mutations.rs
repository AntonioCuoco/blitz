//! DOM mutation tracking, backing `MutationObserver` and the `load` events of
//! `<link>` elements inserted by script.
//!
//! The document's mutator already reports every mutation to nodes in the
//! document to its devtools provider. A [`MutationTap`] is installed as that
//! provider (forwarding to any provider set before it) and buffers the records
//! in a [`MutationLog`]. Before the next microtask is queued, and at each
//! checkpoint, [`flush_mutation_records`] passes the records to the observers
//! interested in them; if any got one, the mutation observer microtask is
//! queued, which calls them (see [`crate::runtime::event_loop`]).
//!
//! Limitations: records carry no `oldValue`, and mutations inside subtrees
//! which are not in the document are not observed.

use std::sync::{Arc, Mutex};

use blitz_dom::{BaseDocument, NodeId, local_name};
use blitz_traits::devtools::{
    AttributeChanged, CharacterDataChanged, DevtoolsProvider, MutationRecord, NodeInserted,
    NodeRemoved,
};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsResult, JsValue};

use super::events::report_js_error;
use crate::dom::{dom_ctx, js_str, node_or_null, node_wrapper};
use crate::state::DomCtx;

/// Records beyond this many (between two drains) are dropped, bounding memory
/// use if the document is mutated while no script runs
const MAX_BUFFERED_RECORDS: usize = 100_000;

/// `<link rel>` keywords for which a `load` event is fired once the link is
/// inserted by script
const LOADING_LINK_RELS: &[&str] = &["stylesheet", "preload", "modulepreload", "prefetch"];

/// Mutation records buffered for the runtime, each with a sequence number
#[derive(Clone, Default)]
pub(crate) struct MutationLog(Arc<Mutex<Buffer>>);

#[derive(Default)]
struct Buffer {
    records: Vec<(u64, MutationRecord)>,
    /// Sequence number of the next record
    next_seq: u64,
    /// Whether a mutation observer microtask is queued to deliver the
    /// records (the HTML standard's "mutation observer microtask queued")
    observer_microtask_queued: bool,
}

impl MutationLog {
    fn push(&self, records: &[MutationRecord]) {
        let mut buffer = self.0.lock().unwrap();
        for record in records {
            let seq = buffer.next_seq;
            buffer.next_seq += 1;
            if buffer.records.len() < MAX_BUFFERED_RECORDS {
                buffer.records.push((seq, record.clone()));
            }
        }
    }

    fn take(&self) -> Vec<(u64, MutationRecord)> {
        std::mem::take(&mut self.0.lock().unwrap().records)
    }

    /// Mark the mutation observer microtask as queued. Returns `false` if it
    /// already was, and then the caller must not queue another.
    pub(crate) fn mark_observer_microtask_queued(&self) -> bool {
        !std::mem::replace(&mut self.0.lock().unwrap().observer_microtask_queued, true)
    }

    /// The mutation observer microtask is running, or the job queue was
    /// emptied (drained, or dropped when a drain was cut short): a new
    /// record needs a new microtask.
    pub(crate) fn forget_observer_microtask(&self) {
        self.0.lock().unwrap().observer_microtask_queued = false;
    }

    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap().records.is_empty()
    }

    /// The sequence number the next record will get
    pub(crate) fn next_seq(&self) -> u64 {
        self.0.lock().unwrap().next_seq
    }

    /// Every node named by a buffered record: they must stay alive until the
    /// records are delivered.
    pub(crate) fn node_ids(&self) -> Vec<NodeId> {
        let buffer = self.0.lock().unwrap();
        let mut node_ids = Vec::with_capacity(buffer.records.len() * 2);
        for (_, record) in &buffer.records {
            match record {
                MutationRecord::NodeInserted(NodeInserted { parent_id, node_id, .. })
                | MutationRecord::NodeRemoved(NodeRemoved { parent_id, node_id }) => {
                    node_ids.extend([*parent_id, *node_id]);
                }
                MutationRecord::AttributeChanged(AttributeChanged { node_id, .. })
                | MutationRecord::CharacterDataChanged(CharacterDataChanged { node_id, .. }) => {
                    node_ids.push(*node_id);
                }
            }
        }
        node_ids
    }

    /// The nodes inserted by records numbered `seq` or later (still buffered).
    pub(crate) fn inserted_since(&self, seq: u64) -> Vec<NodeId> {
        self.0
            .lock()
            .unwrap()
            .records
            .iter()
            .filter(|(s, _)| *s >= seq)
            .filter_map(|(_, record)| match record {
                MutationRecord::NodeInserted(NodeInserted { node_id, .. }) => Some(*node_id),
                _ => None,
            })
            .collect()
    }
}

/// Devtools provider which buffers mutations in a [`MutationLog`], then
/// forwards them to the provider it replaced (if any)
struct MutationTap {
    log: MutationLog,
    next: Option<Arc<dyn DevtoolsProvider>>,
}

impl DevtoolsProvider for MutationTap {
    fn mutations(&self, records: &[MutationRecord]) {
        self.log.push(records);
        if let Some(next) = &self.next {
            next.mutations(records);
        }
    }

    fn document_dropped(&self) {
        if let Some(next) = &self.next {
            next.document_dropped();
        }
    }
}

/// Start recording the document's mutations into `log`
pub(crate) fn install(doc: &mut BaseDocument, log: &MutationLog) {
    let next = doc.devtools_provider().cloned();
    doc.set_devtools_provider(Some(Arc::new(MutationTap {
        log: log.clone(),
        next,
    })));
}

/// `__blitz_observe_mutations()`: called by `MutationObserver.observe`. Turns on
/// delivery of mutation records to JavaScript, and returns the sequence number
/// of the next record (earlier records are not delivered to that observer).
pub(crate) fn enable_delivery(
    _: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let mut state = ctx.state.borrow_mut();
    state.deliver_mutations = true;
    Ok(JsValue::from(state.mutation_log.next_seq() as f64))
}

/// `__blitz_wrapped_ancestors(node)`: the JavaScript wrappers that already
/// exist for `node` and its ancestors, nearest first. Nodes without a wrapper
/// are skipped and none is created: a node script never touched cannot have
/// a `MutationObserver` registered on it. Not a node (or a freed node): `[]`.
pub(crate) fn wrapped_ancestors(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let wrappers: Vec<JsValue> = {
        let doc = ctx.doc.borrow();
        let state = ctx.state.borrow();
        let mut wrappers = Vec::new();
        let mut current = args.first().and_then(crate::dom::node_id_of_value);
        while let Some(node_id) = current {
            let Some(node) = doc.get_node(node_id) else { break };
            if let Some(wrapper) = state.node_wrappers.get(&node_id) {
                wrappers.push(wrapper.clone().into());
            }
            current = node.parent;
        }
        wrappers
    };
    Ok(JsArray::from_iter(wrappers, context).into())
}

/// `__blitz_has_parent(node)`: whether `node` has a parent, without creating
/// a wrapper for it as `parentNode` would. Not a node (or a freed node): false.
pub(crate) fn has_parent(
    _: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let doc = ctx.doc.borrow();
    let has_parent = args
        .first()
        .and_then(crate::dom::node_id_of_value)
        .and_then(|node_id| doc.get_node(node_id))
        .is_some_and(|node| node.parent.is_some());
    Ok(JsValue::from(has_parent))
}

/// Process the mutations made since the last call: queue `load` events for
/// inserted `<link>` elements, prepare inserted `<script>`s, and queue the
/// records with the `MutationObserver`s interested in them
/// (`__blitz_queue_mutation_records` in the bootstrap). Returns `true` if
/// any observer got a record: it must then be told in the mutation observer
/// microtask.
pub(crate) fn flush_mutation_records(ctx: &DomCtx, context: &mut Context) -> bool {
    let records = ctx.state.borrow().mutation_log.take();
    if records.is_empty() {
        return false;
    }
    // Layout observers' targets may have moved or resized
    ctx.state.borrow_mut().rendering.layout_dirty = true;
    queue_link_loads(ctx, &records);
    let inserted: Vec<NodeId> = records
        .iter()
        .filter_map(|(_, record)| match record {
            MutationRecord::NodeInserted(NodeInserted { node_id, .. }) => Some(*node_id),
            _ => None,
        })
        .collect();
    // Scripts connected by an insertion the DOM methods did not prepare
    // themselves (see `runtime/scripts.rs`)
    crate::runtime::scripts::prepare_inserted_scripts(
        ctx,
        &inserted,
        context,
        crate::runtime::scripts::InlineClassicScripts::RunAsTask,
    );
    if !ctx.state.borrow().deliver_mutations {
        return false;
    }

    let raw: Vec<JsValue> = records
        .iter()
        .filter_map(|(seq, record)| raw_record(ctx, *seq, record, context))
        .collect();
    if raw.is_empty() {
        return false;
    }
    let raw = JsArray::from_iter(raw, context);
    match crate::dom::call_js_helper("__blitz_queue_mutation_records", &[raw.into()], context) {
        Ok(queued) => queued.to_boolean(),
        Err(error) => {
            report_js_error(ctx, context, "MutationObserver", &error);
            false
        }
    }
}

/// `__blitz_flush_mutation_records()`: called by
/// `MutationObserver.takeRecords`, which must see the records of every
/// mutation made so far. Queues the mutation observer microtask too, if the
/// records need it: nothing was queued since they were made, so it takes the
/// place the standard gives it.
pub(crate) fn flush_records_for_take(
    _: &JsValue,
    _: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    ctx.jobs.queue_host_job(context);
    Ok(JsValue::undefined())
}

/// A mutation record as passed to `__blitz_queue_mutation_records`:
/// `[seq, type, target, node, attributeName, previousSibling, removed]`.
/// Returns `None` for records about nodes which no longer exist and which
/// script never saw (no observer can tell them apart).
fn raw_record(
    ctx: &DomCtx,
    seq: u64,
    record: &MutationRecord,
    context: &mut Context,
) -> Option<JsValue> {
    // Only hand out wrappers for nodes that still exist (or that script already
    // holds): a wrapper for a dropped node would be cached under an id which
    // may be reused by a later node
    let known = |node_id: NodeId| {
        ctx.doc.borrow().get_node(node_id).is_some()
            || ctx.state.borrow().node_wrappers.contains_key(&node_id)
    };
    let null = JsValue::null;
    let fields: [JsValue; 7] = match record {
        MutationRecord::NodeInserted(NodeInserted {
            parent_id,
            node_id,
            previous_sibling_id,
        }) => {
            if !known(*parent_id) || !known(*node_id) {
                return None;
            }
            [
                JsValue::from(seq as f64),
                js_str("childList"),
                node_wrapper(ctx, *parent_id, context).into(),
                node_wrapper(ctx, *node_id, context).into(),
                null(),
                node_or_null(ctx, previous_sibling_id.filter(|id| known(*id)), context),
                JsValue::from(false),
            ]
        }
        MutationRecord::NodeRemoved(NodeRemoved { parent_id, node_id }) => {
            if !known(*parent_id) || !known(*node_id) {
                return None;
            }
            [
                JsValue::from(seq as f64),
                js_str("childList"),
                node_wrapper(ctx, *parent_id, context).into(),
                node_wrapper(ctx, *node_id, context).into(),
                null(),
                null(),
                JsValue::from(true),
            ]
        }
        MutationRecord::AttributeChanged(AttributeChanged { node_id, name }) => {
            if !known(*node_id) {
                return None;
            }
            [
                JsValue::from(seq as f64),
                js_str("attributes"),
                node_wrapper(ctx, *node_id, context).into(),
                null(),
                js_str(name),
                null(),
                JsValue::from(false),
            ]
        }
        MutationRecord::CharacterDataChanged(CharacterDataChanged { node_id }) => {
            if !known(*node_id) {
                return None;
            }
            [
                JsValue::from(seq as f64),
                js_str("characterData"),
                node_wrapper(ctx, *node_id, context).into(),
                null(),
                null(),
                null(),
                JsValue::from(false),
            ]
        }
    };
    Some(JsArray::from_iter(fields, context).into())
}

/// Queue a `load` event for each loading `<link>` element (see
/// [`LOADING_LINK_RELS`]) in the subtrees inserted by `records`
fn queue_link_loads(ctx: &DomCtx, records: &[(u64, MutationRecord)]) {
    let doc = ctx.doc.borrow();
    let mut found = Vec::new();
    for (_, record) in records {
        let MutationRecord::NodeInserted(NodeInserted { node_id, .. }) = record else {
            continue;
        };
        let mut stack = vec![*node_id];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            if let Some(element) = node.element_data() {
                if element.name.local == local_name!("link") && is_loading_link(element) {
                    found.push(id);
                }
            }
            stack.extend(node.children.iter().copied());
        }
    }
    drop(doc);
    if found.is_empty() {
        return;
    }
    let mut state = ctx.state.borrow_mut();
    for id in found {
        if !state.pending_link_loads.contains(&id) {
            state.pending_link_loads.push(id);
        }
    }
}

fn is_loading_link(element: &blitz_dom::ElementData) -> bool {
    element.attr(local_name!("href")).is_some()
        && element.attr(local_name!("rel")).is_some_and(|rel| {
            rel.split_ascii_whitespace().any(|keyword| {
                LOADING_LINK_RELS
                    .iter()
                    .any(|rel| keyword.eq_ignore_ascii_case(rel))
            })
        })
}
