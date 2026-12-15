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
//! scheduled ([`CollectionSchedule`]): only once enough new detached nodes
//! wait, and never taking more than a small share of the time.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use blitz_dom::{BaseDocument, NodeId};
use boa_engine::object::{JsObject, WeakJsObject};
use boa_engine::{Finalize, JsData, Trace};
use web_time::Instant;

use crate::detached::{group_root, owners_of_owned_trees, runtime_pinned_nodes};
use crate::dom::set_node_anchor;
use crate::state::{DomCtx, RuntimeState};

/// How many detached nodes must have appeared since the fewest seen after the
/// last collection before collecting again (about 26 MiB of nodes in Rust)
pub(crate) const NEW_DETACHED_NODES_BEFORE_COLLECTION: usize = 10_000;

/// The shortest time between two collections
pub(crate) const MIN_TIME_BETWEEN_COLLECTIONS: Duration = Duration::from_secs(1);

/// Collections take at most one part in this many of the time: after a
/// collection lasting `d`, the next waits at least `d` times this
pub(crate) const COLLECTION_TIME_SHARE_DIVISOR: u32 = 20;

/// The native data of an anchor: the wrappers of one detached tree
#[derive(Trace, Finalize, JsData)]
struct GroupAnchor {
    wrappers: Vec<JsObject>,
}

/// When the next collection is worth its pause
#[derive(Default)]
pub(crate) struct CollectionSchedule {
    last_started_at: Option<Instant>,
    last_duration: Duration,
    /// The fewest detached nodes seen since the last collection
    fewest_detached_nodes: usize,
}

impl CollectionSchedule {
    /// Note how many detached nodes the document has now
    pub(crate) fn note_detached_nodes(&mut self, detached_nodes: usize) {
        self.fewest_detached_nodes = self.fewest_detached_nodes.min(detached_nodes);
    }

    /// Whether to collect now, with `detached_nodes` detached nodes waiting
    pub(crate) fn is_due(&self, detached_nodes: usize, now: Instant) -> bool {
        let enough_new_nodes = detached_nodes
            >= self
                .fewest_detached_nodes
                .saturating_add(NEW_DETACHED_NODES_BEFORE_COLLECTION);
        let Some(last_started_at) = self.last_started_at else {
            return enough_new_nodes;
        };
        let pause = MIN_TIME_BETWEEN_COLLECTIONS
            .max(self.last_duration.saturating_mul(COLLECTION_TIME_SHARE_DIVISOR));
        enough_new_nodes && now.saturating_duration_since(last_started_at) >= pause
    }

    /// Remember a collection which ran from `started_at` to `finished_at` and
    /// left `detached_nodes` detached nodes
    pub(crate) fn record(&mut self, started_at: Instant, finished_at: Instant, detached_nodes: usize) {
        self.last_started_at = Some(started_at);
        self.last_duration = finished_at.saturating_duration_since(started_at);
        self.fewest_detached_nodes = detached_nodes;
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
        return 0;
    }
    let weak_wrappers = anchor_and_weaken(&mut ctx.state.borrow_mut(), groups);
    boa_gc::force_collect();
    let dead_wrappers = restore_survivors(&mut ctx.state.borrow_mut(), weak_wrappers);
    if dead_wrappers == 0 {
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
/// Returns weak handles to them: once this returns, only the anchors (held by
/// the wrappers themselves) and script keep them alive.
fn anchor_and_weaken(
    state: &mut RuntimeState,
    groups: Vec<Vec<NodeId>>,
) -> Vec<(NodeId, WeakJsObject)> {
    let mut weak_wrappers = Vec::new();
    for members in groups {
        let wrappers: Vec<(NodeId, JsObject)> = members
            .into_iter()
            .filter_map(|node_id| {
                let wrapper = state.node_wrappers.remove(&node_id)?;
                Some((node_id, wrapper))
            })
            .collect();
        let anchor = JsObject::from_proto_and_data(
            None,
            GroupAnchor {
                wrappers: wrappers.iter().map(|(_, wrapper)| wrapper.clone()).collect(),
            },
        );
        for (node_id, wrapper) in &wrappers {
            set_node_anchor(wrapper, Some(anchor.clone()));
            weak_wrappers.push((*node_id, wrapper.downgrade()));
        }
    }
    weak_wrappers
}

/// Put the wrappers that survived the collection back into the cache, without
/// their anchor. Returns how many died.
fn restore_survivors(state: &mut RuntimeState, weak_wrappers: Vec<(NodeId, WeakJsObject)>) -> usize {
    let mut dead_wrappers = 0;
    for (node_id, weak_wrapper) in weak_wrappers {
        match weak_wrapper.upgrade() {
            Some(wrapper) => {
                set_node_anchor(&wrapper, None);
                state.node_wrappers.insert(node_id, wrapper);
            }
            None => dead_wrappers += 1,
        }
    }
    dead_wrappers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_waits_for_enough_new_detached_nodes() {
        let schedule = CollectionSchedule::default();
        let now = Instant::now();
        assert!(!schedule.is_due(NEW_DETACHED_NODES_BEFORE_COLLECTION - 1, now));
        assert!(schedule.is_due(NEW_DETACHED_NODES_BEFORE_COLLECTION, now));
    }

    #[test]
    fn a_collection_counts_from_the_fewest_detached_nodes_seen() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        schedule.record(start, start, 50_000);
        let later = start + Duration::from_secs(60);
        assert!(!schedule.is_due(55_000, later), "only 5 000 new nodes");
        schedule.note_detached_nodes(1_000);
        assert!(schedule.is_due(11_000, later));
    }

    #[test]
    fn collections_are_spaced_by_their_own_cost() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        let many = 1_000_000;
        schedule.record(start, start + Duration::from_millis(10), 0);
        assert!(!schedule.is_due(many, start + Duration::from_millis(999)));
        assert!(schedule.is_due(many, start + MIN_TIME_BETWEEN_COLLECTIONS));

        schedule.record(start, start + Duration::from_millis(200), 0);
        let pause = Duration::from_millis(200) * COLLECTION_TIME_SHARE_DIVISOR;
        assert!(!schedule.is_due(many, start + pause - Duration::from_millis(1)));
        assert!(schedule.is_due(many, start + pause));
    }

    #[test]
    fn a_slow_collection_delays_the_next_one_a_lot() {
        let mut schedule = CollectionSchedule::default();
        let start = Instant::now();
        schedule.record(start, start + Duration::from_secs(1000), 0);
        assert!(!schedule.is_due(usize::MAX, start + Duration::from_secs(3600)));
    }
}
