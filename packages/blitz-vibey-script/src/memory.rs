//! Counters of what a page keeps in memory: DOM nodes, their JavaScript
//! wrappers and the native resources attached to them.
//!
//! They exist to measure memory growth over time (Iris B3/A7, "Memoria dei
//! nodi.md"): a page that keeps removing and re-creating nodes must stay flat.

use blitz_dom::{BaseDocument, NodeData};

use crate::state::RuntimeState;

/// A snapshot of what the page keeps in memory (see
/// [`ScriptDocument::memory_counts`](crate::ScriptDocument::memory_counts)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryCounts {
    /// All nodes stored by the document, attached or not
    pub live_nodes: usize,
    /// Nodes connected to the document
    pub attached_nodes: usize,
    /// Nodes not connected to the document (removed by script, or created
    /// and never inserted), excluding layout blocks
    pub detached_nodes: usize,
    /// Anonymous blocks created by layout
    pub layout_blocks: usize,
    /// Nodes with a cached JavaScript wrapper
    pub node_wrappers: usize,
    /// Nodes with at least one `addEventListener` listener
    pub nodes_with_listeners: usize,
    /// `<canvas>` elements with 2D pixels
    pub canvases: usize,
    /// The bytes taken by the pixels of those canvases
    pub canvas_pixel_bytes: usize,
    /// WebAssembly modules whose `WebAssembly.Module` is alive
    pub wasm_modules: usize,
    /// WebAssembly stores alive: one per group of instances that live and die
    /// together, plus the page's own
    pub wasm_stores: usize,
    /// WebAssembly memories alive
    pub wasm_memories: usize,
    /// The bytes of those memories
    pub wasm_memory_bytes: usize,
}

/// Count the nodes of `doc` and the per-node entries of `state`
pub(crate) fn count(doc: &BaseDocument, state: &RuntimeState) -> MemoryCounts {
    let mut counts = MemoryCounts::default();
    for (_, node) in doc.tree().iter() {
        counts.live_nodes += 1;
        if matches!(node.data, NodeData::AnonymousBlock(_)) {
            counts.layout_blocks += 1;
        } else if node.flags.is_in_document() {
            counts.attached_nodes += 1;
        } else {
            counts.detached_nodes += 1;
        }
    }
    counts.node_wrappers = state.node_wrappers.len();
    counts.nodes_with_listeners = state
        .node_wrappers
        .values()
        .filter(|wrapper| crate::dom::has_node_listeners(wrapper))
        .count();
    counts.canvases = state.canvases.len();
    counts.canvas_pixel_bytes = state.canvases.pixel_bytes();
    let wasm = state.wasm.counts();
    counts.wasm_modules = wasm.modules;
    counts.wasm_stores = wasm.groups;
    counts.wasm_memories = wasm.memories;
    counts.wasm_memory_bytes = wasm.memory_bytes;
    counts
}
