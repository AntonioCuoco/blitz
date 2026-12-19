//! Freeing detached DOM trees that nothing can reach any more (Iris B3, step 2;
//! the design is in Iris's "Memoria dei nodi.md").
//!
//! Script removals (`removeChild`, `remove`, `innerHTML`, `replaceChildren`, …)
//! only detach nodes from their parent: without this module every removed node
//! stayed in memory until the page was closed.
//!
//! A detached tree is freed as a whole when none of its nodes is "pinned":
//! - a node with a JavaScript wrapper in the cache (script may still hold it,
//!   and the wrapper holds the node's listeners). Whether script really still
//!   holds the wrappers of a detached tree is found out by
//!   [`crate::wrapped_trees`], which drops the dead ones from the cache;
//! - a node the runtime still needs: a `<script>` waiting to run or running,
//!   a `<link>` waiting for its `load` event, a node named by a mutation
//!   record not yet delivered to `MutationObserver`s.
//!
//! Trees owned through a link other than parent/child (the contents of a
//! `<template>`, pseudo-elements, anonymous blocks) are never freed on their
//! own: they go with their owner.

use std::collections::{HashMap, HashSet};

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
        let mut pinned = runtime_pinned_nodes(&state);
        pinned.extend(state.node_wrappers.keys().copied());
        unreachable_detached_tops(&doc, &pinned)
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

/// The nodes the runtime itself still needs, which keep their whole tree
/// alive whatever script holds (wrappers are not included)
pub(crate) fn runtime_pinned_nodes(state: &RuntimeState) -> Vec<NodeId> {
    let mut pinned: Vec<NodeId> = state.inserted_scripts.nodes().collect();
    pinned.extend(state.current_script);
    pinned.extend(state.pending_link_loads.iter().copied());
    pinned.extend(state.mutation_log.node_ids());
    pinned
}

/// For every tree owned by a node through a link other than parent/child
/// (`<template>` contents, pseudo-elements, anonymous blocks): its root, and
/// the node owning it
pub(crate) fn owners_of_owned_trees(doc: &BaseDocument) -> HashMap<NodeId, NodeId> {
    let mut owners = HashMap::new();
    for (node_id, node) in doc.tree().iter() {
        if let Some(element) = node.element_data() {
            for owned in [element.template_contents, element.before, element.after]
                .into_iter()
                .flatten()
            {
                owners.insert(owned, node_id);
            }
        }
        for &block in &node.anonymous_blocks {
            owners.insert(block, node_id);
        }
    }
    owners
}

/// The roots of the detached trees which contain no pinned node and are not
/// owned by another node
fn unreachable_detached_tops(doc: &BaseDocument, pinned: &[NodeId]) -> Vec<NodeId> {
    let document_root = doc.root_node().id;
    let owners = owners_of_owned_trees(doc);
    let alive_tops: HashSet<NodeId> = pinned
        .iter()
        .filter_map(|&node_id| top_of_tree(doc, node_id))
        .collect();
    doc.tree()
        .iter()
        .filter(|(node_id, node)| {
            node.parent.is_none()
                && *node_id != document_root
                && !matches!(node.data, NodeData::AnonymousBlock(_))
                && !owners.contains_key(node_id)
                && !alive_tops.contains(node_id)
        })
        .map(|(node_id, _)| node_id)
        .collect()
}

/// The root of the tree containing `node_id` (`None` if the node is gone)
pub(crate) fn top_of_tree(doc: &BaseDocument, node_id: NodeId) -> Option<NodeId> {
    let mut node = doc.get_node(node_id)?;
    while let Some(parent_id) = node.parent {
        node = doc.get_node(parent_id)?;
    }
    Some(node.id)
}

/// The root of the tree containing `node_id`, following owned trees up to
/// their owner's tree: everything script can reach from the node lives below
/// it. `None` if the node is gone, or if the owner links loop (only a broken
/// tree could do that).
pub(crate) fn group_root(
    doc: &BaseDocument,
    owners: &HashMap<NodeId, NodeId>,
    node_id: NodeId,
) -> Option<NodeId> {
    let mut top = top_of_tree(doc, node_id)?;
    // Each owner link leads to another tree, so there are at most as many
    // links to follow as there are owned trees.
    for _ in 0..=owners.len() {
        match owners.get(&top) {
            Some(&owner) => top = top_of_tree(doc, owner)?,
            None => return Some(top),
        }
    }
    None
}

/// Drop the runtime's per-node entries for freed nodes, so that no table grows
/// with the nodes freed
fn forget_freed_nodes(state: &mut RuntimeState, freed: &[NodeId]) {
    for node_id in freed {
        state.started_scripts.remove(node_id);
        state.scripts_not_force_async.remove(node_id);
        state.written_scripts.remove(node_id);
        state.canvases.forget(*node_id);
        state.node_wrappers.remove(node_id);
    }
}
