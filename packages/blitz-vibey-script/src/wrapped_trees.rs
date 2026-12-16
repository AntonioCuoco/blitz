//! Freeing the detached trees whose JavaScript wrappers script no longer holds
//! (Iris B3, step 4; the design is in Iris's "Memoria dei nodi.md", point 3.1).
//!
//! The wrapper cache keeps every wrapper alive, so [`crate::detached`] never
//! frees a detached tree that script once touched. Only Boa's garbage
//! collector knows whether script still holds one of those wrappers, so it is
//! asked, between tasks:
//! 1. every detached tree with wrappers (and not needed by the runtime) gets
//!    an **anchor**, a hidden object holding all the tree's wrappers, and each
//!    wrapper holds the anchor: the wrappers of a tree live or die together,
//!    so a node reached later through its tree (`kept.firstChild`) is still
//!    the same object with the same properties;
//! 2. those wrappers leave the cache, which keeps only weak handles to them;
//! 3. the heap is collected (`boa_gc::force_collect`);
//! 4. the surviving wrappers go back into the cache as strong handles, without
//!    their anchor; the trees of the dead ones are freed.
//!
//! The wrappers are weak only during this call, never while script runs. A
//! cache that stayed weak would lose a tree put back into the document by
//! script if a collection came before the next sweep: its wrappers, and the
//! properties script set on them, would die with the node in the page.
//!
//! The collection costs a pause proportional to the JavaScript heap, so it is
//! scheduled ([`CollectionSchedule`]): only once enough memory may be waiting
//! in detached trees (nodes, and canvas pixels, which weigh far more), and
//! never taking more than a small share of the time.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use blitz_dom::{BaseDocument, NodeId};
use boa_engine::object::{JsObject, WeakJsObject};
use boa_engine::{Finalize, JsData, Trace};
use web_time::Instant;

use crate::detached::{group_root, owners_of_owned_trees, runtime_pinned_nodes};
use crate::dom::set_node_anchor;
use crate::state::{DomCtx, RuntimeState};

/// About how many bytes a detached node takes in Rust (measured in step 0:
/// 3.6 GiB for 1.45 million nodes)
pub(crate) const BYTES_PER_DETACHED_NODE_ESTIMATE: usize = 2_600;

/// How many bytes may have started waiting in detached trees, since the
/// fewest seen after the last collection, before collecting again: about
/// 10 000 nodes, or 400 canvases of 128×128 pixels
pub(crate) const NEW_WAITING_BYTES_BEFORE_COLLECTION: usize = 26 << 20;

/// The shortest time between two collections
pub(crate) const MIN_TIME_BETWEEN_COLLECTIONS: Duration = Duration::from_secs(1);

/// Collections take at most one part in this many of the time: the next
/// collection waits this many times the cost of collecting one batch of
/// [`NEW_WAITING_BYTES_BEFORE_COLLECTION`] (see [`CollectionSchedule::record`])
pub(crate) const COLLECTION_TIME_SHARE_DIVISOR: u32 = 20;

/// The longest time between two collections, when enough bytes wait: a
/// guard, so that one very slow collection cannot stop the next ones for long.
pub(crate) const MAX_TIME_BETWEEN_COLLECTIONS: Duration = Duration::from_secs(5);

/// The native data of an anchor: the wrappers of one detached tree, and the
/// node of each (same order)
#[derive(Trace, Finalize, JsData)]
struct GroupAnchor {
    wrappers: Vec<JsObject>,
    #[unsafe_ignore_trace]
    node_ids: Vec<NodeId>,
}

/// When the next collection is worth its pause
#[derive(Default)]
pub(crate) struct CollectionSchedule {
    last_started_at: Option<Instant>,
    /// What the last collection cost per batch of
    /// [`NEW_WAITING_BYTES_BEFORE_COLLECTION`] it freed
    last_cost_per_batch: Duration,
    /// The fewest bytes seen waiting since the last collection
    fewest_waiting_bytes: usize,
}

/// The bytes which a collection might free, estimated from the counters:
/// detached nodes, the pixels of every canvas and the WebAssembly memories
/// (those still in use only add a steady amount, which the schedule's
/// baseline absorbs)
pub(crate) fn waiting_bytes_estimate(counts: &crate::MemoryCounts) -> usize {
    counts
        .detached_nodes
        .saturating_mul(BYTES_PER_DETACHED_NODE_ESTIMATE)
        .saturating_add(counts.canvas_pixel_bytes)
        .saturating_add(counts.wasm_memory_bytes)
}

impl CollectionSchedule {
    /// Note how many bytes are waiting now (see [`waiting_bytes_estimate`])
    pub(crate) fn note_waiting_bytes(&mut self, waiting_bytes: usize) {
        self.fewest_waiting_bytes = self.fewest_waiting_bytes.min(waiting_bytes);
    }

    /// Whether to collect now, with `waiting_bytes` waiting
    pub(crate) fn is_due(&self, waiting_bytes: usize, now: Instant) -> bool {
        let enough_new_bytes = waiting_bytes
            >= self
                .fewest_waiting_bytes
                .saturating_add(NEW_WAITING_BYTES_BEFORE_COLLECTION);
        let Some(last_started_at) = self.last_started_at else {
            return enough_new_bytes;
        };
        let pause = self
            .last_cost_per_batch
            .saturating_mul(COLLECTION_TIME_SHARE_DIVISOR)
            .clamp(MIN_TIME_BETWEEN_COLLECTIONS, MAX_TIME_BETWEEN_COLLECTIONS);
        enough_new_bytes && now.saturating_duration_since(last_started_at) >= pause
    }

    /// Remember a collection which ran from `started_at` to `finished_at`,
    /// freed about `freed_bytes` and left `waiting_bytes` waiting.
    ///
    /// The pause is based on the cost per batch, not on the whole duration: a
    /// collection lasts longer the more there is to free, so pausing in
    /// proportion to it let even more pile up for the next one, which lasted
    /// longer still (measured: 148, 254, 358, 506 ms… while the page kept
    /// growing). Freeing what a page drops costs the same however it is
    /// spread; only the fixed part (walking the live heap) needs spreading.
    pub(crate) fn record(
        &mut self,
        started_at: Instant,
        finished_at: Instant,
        freed_bytes: usize,
        waiting_bytes: usize,
    ) {
        let duration = finished_at.saturating_duration_since(started_at);
        let batches = (freed_bytes / NEW_WAITING_BYTES_BEFORE_COLLECTION).max(1);
        self.last_started_at = Some(started_at);
        self.last_cost_per_batch = duration / u32::try_from(batches).unwrap_or(u32::MAX);
        self.fewest_waiting_bytes = waiting_bytes;
    }
}

/// Collect the JavaScript heap and free the detached trees whose wrappers
/// script no longer holds (see the module docs). Returns how many nodes were
/// freed.
///
/// Must only run between tasks: no JavaScript on the stack, no event being
/// dispatched and no borrow of a wrapper's data. Does nothing while the
/// document has events queued.
pub(crate) fn free_trees_script_no_longer_holds(ctx: &DomCtx) -> usize {
    let groups = {
        let doc = ctx.doc.borrow();
        if doc.has_pending_events() {
            return 0;
        }
        wrapped_detached_groups(&doc, &ctx.state.borrow())
    };
    if groups.is_empty() {
        // Still collect: WebAssembly stores are freed after a collection too
        boa_gc::force_collect();
        return 0;
    }
    let weak_anchors = anchor_and_weaken(&mut ctx.state.borrow_mut(), groups);
    boa_gc::force_collect();
    let dead_groups = restore_survivors(&mut ctx.state.borrow_mut(), weak_anchors);
    if dead_groups == 0 {
        return 0;
    }
    crate::detached::free_unreachable_detached_trees(ctx)
}

/// The cached wrappers of each detached tree which the runtime does not need,
/// grouped by tree (owned trees, like `<template>` contents, count as part of
/// their owner's tree)
fn wrapped_detached_groups(doc: &BaseDocument, state: &RuntimeState) -> Vec<Vec<NodeId>> {
    let document_root = doc.root_node().id;
    let owners = owners_of_owned_trees(doc);
    let pinned_roots: HashSet<NodeId> = runtime_pinned_nodes(state)
        .into_iter()
        .filter_map(|node_id| group_root(doc, &owners, node_id))
        .collect();
    let mut groups: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    for &node_id in state.node_wrappers.keys() {
        // A wrapper whose node cannot be placed stays strong: in doubt, keep
        let Some(root) = group_root(doc, &owners, node_id) else {
            continue;
        };
        if root != document_root && !pinned_roots.contains(&root) {
            groups.entry(root).or_default().push(node_id);
        }
    }
    groups.into_values().collect()
}

/// Give every group an anchor, and move its wrappers out of the cache.
/// Returns a weak handle to each anchor: once this returns, only the wrappers
/// themselves and script keep an anchor alive, and an anchor keeps all its
/// wrappers alive, so one weak handle per group tells whether the whole group
/// survived. (A weak handle per wrapper would allocate one ephemeron each:
/// enough of them start Boa's own collector in the middle of this loop.)
fn anchor_and_weaken(state: &mut RuntimeState, groups: Vec<Vec<NodeId>>) -> Vec<WeakJsObject> {
    let mut weak_anchors = Vec::with_capacity(groups.len());
    for members in groups {
        let (node_ids, wrappers): (Vec<NodeId>, Vec<JsObject>) = members
            .into_iter()
            .filter_map(|node_id| {
                let wrapper = state.node_wrappers.remove(&node_id)?;
                Some((node_id, wrapper))
            })
            .unzip();
        let anchor = JsObject::from_proto_and_data(None, GroupAnchor { wrappers, node_ids });
        if let Some(group) = anchor.downcast_ref::<GroupAnchor>() {
            for wrapper in &group.wrappers {
                set_node_anchor(wrapper, Some(anchor.clone()));
            }
        }
        weak_anchors.push(anchor.downgrade());
    }
    weak_anchors
}

/// Put the wrappers of the groups that survived the collection back into the
/// cache, without their anchor. Returns how many groups died.
fn restore_survivors(state: &mut RuntimeState, weak_anchors: Vec<WeakJsObject>) -> usize {
    let mut dead_groups = 0;
    for weak_anchor in weak_anchors {
        let Some(anchor) = weak_anchor.upgrade() else {
            dead_groups += 1;
            continue;
        };
        let Some(group) = anchor.downcast_ref::<GroupAnchor>() else {
            continue;
        };
        for (node_id, wrapper) in group.node_ids.iter().zip(&group.wrappers) {
            set_node_anchor(wrapper, None);
            state.node_wrappers.insert(*node_id, wrapper.clone());
        }
    }
    dead_groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_that_freed_a_lot_counts_its_cost_per_batch() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        let many = usize::MAX;
        // 400 ms for 8 batches: 50 ms a batch, so a pause of 1 s, not 8 s
        let eight_batches = 8 * NEW_WAITING_BYTES_BEFORE_COLLECTION;
        schedule.record(start, start + Duration::from_millis(400), eight_batches, 0);
        assert!(schedule.is_due(many, start + Duration::from_secs(1)));
        // The same 400 ms for less than a batch: a pause of 8 s, capped at 5 s
        schedule.record(start, start + Duration::from_millis(400), 1, 0);
        assert!(!schedule.is_due(many, start + Duration::from_secs(4)));
        assert!(schedule.is_due(many, start + MAX_TIME_BETWEEN_COLLECTIONS));
    }

    #[test]
    fn a_collection_waits_for_enough_new_waiting_bytes() {
        let schedule = CollectionSchedule::default();
        let now = Instant::now();
        assert!(!schedule.is_due(NEW_WAITING_BYTES_BEFORE_COLLECTION - 1, now));
        assert!(schedule.is_due(NEW_WAITING_BYTES_BEFORE_COLLECTION, now));
    }

    #[test]
    fn a_collection_counts_from_the_fewest_waiting_bytes_seen() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        let half = NEW_WAITING_BYTES_BEFORE_COLLECTION / 2;
        schedule.record(start, start, 0, 10 * half);
        let later = start + Duration::from_secs(60);
        assert!(!schedule.is_due(11 * half, later), "only half the bytes are new");
        schedule.note_waiting_bytes(half);
        assert!(schedule.is_due(3 * half, later));
    }

    #[test]
    fn canvas_pixels_weigh_in_the_estimate() {
        let nodes_only = crate::MemoryCounts {
            detached_nodes: 100,
            ..Default::default()
        };
        let with_pixels = crate::MemoryCounts {
            canvas_pixel_bytes: 128 * 128 * 4,
            ..nodes_only
        };
        assert_eq!(waiting_bytes_estimate(&nodes_only), 100 * BYTES_PER_DETACHED_NODE_ESTIMATE);
        assert_eq!(
            waiting_bytes_estimate(&with_pixels),
            100 * BYTES_PER_DETACHED_NODE_ESTIMATE + 65_536
        );
        let absurd = crate::MemoryCounts {
            detached_nodes: usize::MAX,
            canvas_pixel_bytes: usize::MAX,
            ..Default::default()
        };
        assert_eq!(waiting_bytes_estimate(&absurd), usize::MAX);
    }

    #[test]
    fn collections_are_spaced_by_their_own_cost() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        let many = usize::MAX;
        schedule.record(start, start + Duration::from_millis(10), 0, 0);
        assert!(!schedule.is_due(many, start + Duration::from_millis(999)));
        assert!(schedule.is_due(many, start + MIN_TIME_BETWEEN_COLLECTIONS));

        schedule.record(start, start + Duration::from_millis(200), 0, 0);
        let pause = Duration::from_millis(200) * COLLECTION_TIME_SHARE_DIVISOR;
        assert!(!schedule.is_due(many, start + pause - Duration::from_millis(1)));
        assert!(schedule.is_due(many, start + pause));
    }

    #[test]
    fn a_slow_collection_never_delays_the_next_one_past_the_longest_pause() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        // 2 s would ask for a 40 s pause
        schedule.record(start, start + Duration::from_secs(2), 0, 0);
        let just_before = start + MAX_TIME_BETWEEN_COLLECTIONS - Duration::from_millis(1);
        assert!(!schedule.is_due(usize::MAX, just_before));
        assert!(schedule.is_due(usize::MAX, start + MAX_TIME_BETWEEN_COLLECTIONS));
    }
}
