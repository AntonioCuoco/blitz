//! Freeing detached DOM trees that nothing can reach any more (Iris B3, step 2;
//! the design is in Iris's "Memoria dei nodi.md").
//!
//! Script removals (`removeChild`, `remove`, `innerHTML`, `replaceChildren`, …)
//! only detach nodes from their parent: without this module every removed node
//! stayed in memory until the page was closed.
//!
//! A detached tree is freed as a whole when none of its nodes is "pinned":
//! - a node with a JavaScript wrapper (script may still hold it; step 4 of the
//!   design will let unreachable wrappers go too);
//! - a node the runtime still needs: a `<script>` waiting to run or running,
//!   a `<link>` waiting for its `load` event, a node named by a mutation
//!   record not yet delivered to `MutationObserver`s.
//!
//! Trees owned through a link other than parent/child (the contents of a
//! `<template>`, pseudo-elements, anonymous blocks) are never freed on their
//! own: they go with their owner.

use std::collections::HashSet;

use blitz_dom::{BaseDocument, NodeData, NodeId};

use crate::state::{DomCtx, RuntimeState};

/// The most nodes freed by one call (a huge tree is still freed whole, the
/// following trees wait for the next call), so that a page which drops a lot
/// at once is never stuck in one long pause.
pub(crate) const MAX_NODES_FREED_PER_SWEEP: usize = 100_000;

/// Free the detached trees that no wrapper and no runtime bookkeeping can
/// reach. Returns how many nodes were freed.
///
/// Must only run between tasks: no JavaScript on the stack and no event being
/// dispatched. Does nothing while the document has events queued, since their
/// targets are node ids.
pub(crate) fn free_unreachable_detached_trees(ctx: &DomCtx) -> usize {
    let mut doc = ctx.doc.borrow_mut();
    if doc.has_pending_events() {
        return 0;
    }
    let doomed_tops = {
        let state = ctx.state.borrow();
        unreachable_detached_tops(&doc, &pinned_nodes(&state))
    };
    if doomed_tops.is_empty() {
        return 0;
    }
    let mut freed = Vec::new();
    {
        let mut mutator = doc.mutate();
        for top in doomed_tops {
            if freed.len() >= MAX_NODES_FREED_PER_SWEEP {
                break;
            }
            mutator.remove_and_drop_node_with(top, &mut |node_id| freed.push(node_id));
        }
    }
    drop(doc);
    forget_freed_nodes(&mut ctx.state.borrow_mut(), &freed);
    freed.len()
}

/// The nodes that keep their whole tree alive (see the module docs)
fn pinned_nodes(state: &RuntimeState) -> Vec<NodeId> {
    let mut pinned: Vec<NodeId> = state.node_wrappers.keys().copied().collect();
    pinned.extend(state.node_listeners.keys().copied());
    pinned.extend(state.pending_scripts.iter().copied());
    pinned.extend(state.current_script);
    pinned.extend(state.pending_link_loads.iter().copied());
    pinned.extend(state.mutation_log.node_ids());
    pinned
}

/// The roots of the detached trees which contain no pinned node and are not
/// owned by another node
fn unreachable_detached_tops(doc: &BaseDocument, pinned: &[NodeId]) -> Vec<NodeId> {
    let document_root = doc.root_node().id;
    let mut owned = HashSet::new();
    let mut tops = Vec::new();
    for (node_id, node) in doc.tree().iter() {
        if let Some(element) = node.element_data() {
            owned.extend(element.template_contents);
            owned.extend(element.before);
            owned.extend(element.after);
        }
        owned.extend(node.anonymous_blocks.iter().copied());
        let is_layout_block = matches!(node.data, NodeData::AnonymousBlock(_));
        if node.parent.is_none() && node_id != document_root && !is_layout_block {
            tops.push(node_id);
        }
    }
    let alive_tops: HashSet<NodeId> = pinned
        .iter()
        .filter_map(|&node_id| top_of_tree(doc, node_id))
        .collect();
    tops.retain(|top| !owned.contains(top) && !alive_tops.contains(top));
    tops
}

/// The root of the tree containing `node_id` (`None` if the node is gone)
fn top_of_tree(doc: &BaseDocument, node_id: NodeId) -> Option<NodeId> {
    let mut node = doc.get_node(node_id)?;
    while let Some(parent_id) = node.parent {
        node = doc.get_node(parent_id)?;
    }
    Some(node.id)
}

/// Drop the runtime's per-node entries for freed nodes, so that no table grows
/// with the nodes freed
fn forget_freed_nodes(state: &mut RuntimeState, freed: &[NodeId]) {
    for node_id in freed {
        state.started_scripts.remove(node_id);
        state.canvases.forget(*node_id);
        state.node_listeners.remove(node_id);
        state.node_wrappers.remove(node_id);
    }
}
