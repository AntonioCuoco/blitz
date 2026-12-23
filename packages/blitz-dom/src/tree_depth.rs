//! How deep the trees of a page may get.
//!
//! Style, layout, paint, cloning and serialization recurse along the tree: a
//! tree deep enough overflows the stack, which ends the process. Whoever lets
//! a page build trees refuses, or flattens, what would go beyond
//! [`MAX_TREE_DEPTH`].
//!
//! Looking only at the ancestors of the place of insertion is not enough: a
//! tree built from the leaves up never has any. Each node therefore keeps a
//! bound on the height of its subtree. It costs nothing to keep: it only grows,
//! and walks up only as far as it does. Removing nodes leaves it too high, so it
//! is measured again before saying no.

use crate::{BaseDocument, NodeId};

/// The most ancestors a node may have.
pub const MAX_TREE_DEPTH: usize = 1024;

impl BaseDocument {
    /// The number of ancestors of `node_id`.
    pub fn node_depth(&self, node_id: NodeId) -> usize {
        let mut depth = 0;
        let mut current = self.nodes[node_id].parent;
        while let Some(parent_id) = current {
            depth += 1;
            current = self.nodes[parent_id].parent;
        }
        depth
    }

    /// Whether `node_id`, with all of its descendants, stays within
    /// [`MAX_TREE_DEPTH`] once it has `depth` ancestors.
    pub fn subtree_fits_at_depth(&self, node_id: NodeId, depth: usize) -> bool {
        let fits = |height: usize| depth.saturating_add(height) <= MAX_TREE_DEPTH;
        if fits(self.nodes[node_id].height_bound.get()) {
            return true;
        }
        let height = self.measure_subtree_height(node_id);
        self.nodes[node_id].height_bound.set(height);
        fits(height)
    }

    /// To be called when `child_ids` become children of `parent_id`.
    pub(crate) fn raise_height_bounds(&self, parent_id: NodeId, child_ids: &[NodeId]) {
        let tallest_child = child_ids
            .iter()
            .map(|id| self.nodes[*id].height_bound.get())
            .max();
        let mut height = tallest_child.map_or(0, |height| height + 1);
        let mut current = Some(parent_id);
        while let Some(node_id) = current {
            let node = &self.nodes[node_id];
            if node.height_bound.get() >= height {
                break;
            }
            node.height_bound.set(height);
            height += 1;
            current = node.parent;
        }
    }

    /// The number of levels below `node_id`.
    fn measure_subtree_height(&self, node_id: NodeId) -> usize {
        let mut tallest = 0;
        let mut to_visit = vec![(node_id, 0)];
        while let Some((id, level)) = to_visit.pop() {
            tallest = tallest.max(level);
            to_visit.extend(self.nodes[id].children.iter().map(|child| (*child, level + 1)));
        }
        tallest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DocumentConfig, qual_name};

    /// `levels` nested elements built from the innermost one, outside of the
    /// document: the outermost and the innermost one.
    fn tree_built_from_the_leaf(document: &mut BaseDocument, levels: usize) -> (NodeId, NodeId) {
        let mut mutator = document.mutate();
        let leaf = mutator.create_element(qual_name!("div", html), Vec::new());
        let mut top = leaf;
        for _ in 1..levels {
            let parent = mutator.create_element(qual_name!("div", html), Vec::new());
            mutator.append_children(parent, &[top]);
            top = parent;
        }
        (top, leaf)
    }

    #[test]
    fn a_tree_built_from_the_leaves_counts_all_of_its_levels() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let (top, leaf) = tree_built_from_the_leaf(&mut document, 100);
        assert_eq!(document.node_depth(leaf), 99);
        assert!(document.subtree_fits_at_depth(top, MAX_TREE_DEPTH - 99));
        assert!(!document.subtree_fits_at_depth(top, MAX_TREE_DEPTH - 98));
        assert!(document.subtree_fits_at_depth(leaf, MAX_TREE_DEPTH));
        assert!(!document.subtree_fits_at_depth(leaf, MAX_TREE_DEPTH + 1));
    }

    #[test]
    fn a_tree_growing_at_the_bottom_is_noticed_at_the_top() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let (top, leaf) = tree_built_from_the_leaf(&mut document, 100);
        let (other_top, _) = tree_built_from_the_leaf(&mut document, 100);
        document.mutate().append_children(leaf, &[other_top]);
        assert!(document.subtree_fits_at_depth(top, MAX_TREE_DEPTH - 199));
        assert!(!document.subtree_fits_at_depth(top, MAX_TREE_DEPTH - 198));
    }

    #[test]
    fn a_tree_that_lost_its_depth_is_measured_again() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let (top, _) = tree_built_from_the_leaf(&mut document, 100);
        let below_top = document.nodes[top].children[0];
        document.mutate().remove_node(below_top);
        assert!(document.subtree_fits_at_depth(top, MAX_TREE_DEPTH));
    }

    #[test]
    fn a_clone_is_as_tall_as_the_original() {
        let mut document = BaseDocument::new(DocumentConfig::default());
        let (top, _) = tree_built_from_the_leaf(&mut document, 100);
        let clone = document.deep_clone_node(top);
        assert!(!document.subtree_fits_at_depth(clone, MAX_TREE_DEPTH - 98));
    }
}
