//! Recursive split-pane group layout tree and tab docking zones.

/// Unique identifier for a pane group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PaneId(pub u64);

/// Unique identifier for a tab inside a pane group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

/// Orientation of a split node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAxis {
    /// Left / Right side-by-side split.
    Horizontal,
    /// Top / Bottom stacked split.
    Vertical,
}

/// Five docking targets shown when dragging a folder tab over a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockZone {
    /// Split above the target pane.
    Top,
    /// Split below the target pane.
    Bottom,
    /// Split to the left of the target pane.
    Left,
    /// Split to the right of the target pane.
    Right,
    /// Merge into the target pane's tab bar.
    Center,
}

/// Recursive binary tree of pane groups.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutNode {
    /// A single pane group holding a list of tabs.
    Leaf(PaneId),
    /// A split dividing space between two subtrees.
    Split {
        /// Stable identifier for resizing.
        id: u64,
        /// Horizontal (side-by-side) or Vertical (top/bottom).
        axis: SplitAxis,
        /// Fraction of space given to `first` (`0.15..=0.85`).
        ratio: f32,
        /// Left or Top child.
        first: Box<Self>,
        /// Right or Bottom child.
        second: Box<Self>,
    },
}

impl LayoutNode {
    /// Splits `target` leaf into a `Split` containing `target` and `new_pane`.
    ///
    /// If `new_first` is `true`, `new_pane` is placed in `first` (`Top` / `Left`);
    /// otherwise `new_pane` is placed in `second` (`Bottom` / `Right`).
    pub fn split_leaf(
        &mut self,
        target: PaneId,
        axis: SplitAxis,
        new_pane: PaneId,
        new_first: bool,
        split_id: u64,
    ) -> bool {
        match self {
            Self::Leaf(id) if *id == target => {
                let target_node = Box::new(Self::Leaf(target));
                let new_node = Box::new(Self::Leaf(new_pane));
                let (first, second) = if new_first {
                    (new_node, target_node)
                } else {
                    (target_node, new_node)
                };
                *self = Self::Split {
                    id: split_id,
                    axis,
                    ratio: 0.5,
                    first,
                    second,
                };
                true
            }
            Self::Leaf(_) => false,
            Self::Split { first, second, .. } => {
                first.split_leaf(target, axis, new_pane, new_first, split_id)
                    || second.split_leaf(target, axis, new_pane, new_first, split_id)
            }
        }
    }

    /// Wraps the entire root layout in a new `Split` with `new_pane` on an outer window edge.
    pub fn split_root(
        &mut self,
        axis: SplitAxis,
        new_pane: PaneId,
        new_first: bool,
        split_id: u64,
    ) {
        let placeholder = Self::Leaf(new_pane);
        let existing = std::mem::replace(self, placeholder);
        let new_leaf = Box::new(Self::Leaf(new_pane));
        let old_box = Box::new(existing);
        let (first, second) = if new_first {
            (new_leaf, old_box)
        } else {
            (old_box, new_leaf)
        };
        *self = Self::Split {
            id: split_id,
            axis,
            ratio: 0.5,
            first,
            second,
        };
    }

    /// Removes `target` leaf and collapses its parent split by promoting the sibling.
    /// Returns `false` if `target` was the only leaf or not found.
    pub fn remove_leaf(&mut self, target: PaneId) -> bool {
        let Self::Split { first, second, .. } = self else {
            return false;
        };

        if matches!(first.as_ref(), Self::Leaf(id) if *id == target) {
            let sibling = std::mem::replace(second.as_mut(), Self::Leaf(target));
            *self = sibling;
            return true;
        }
        if matches!(second.as_ref(), Self::Leaf(id) if *id == target) {
            let sibling = std::mem::replace(first.as_mut(), Self::Leaf(target));
            *self = sibling;
            return true;
        }

        first.remove_leaf(target) || second.remove_leaf(target)
    }

    /// Updates the split ratio for `split_id`, clamped to `0.15..=0.85`.
    pub fn set_ratio(&mut self, split_id: u64, ratio: f32) -> bool {
        match self {
            Self::Leaf(_) => false,
            Self::Split {
                id,
                ratio: cur,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    *cur = ratio.clamp(0.15, 0.85);
                    return true;
                }
                first.set_ratio(split_id, ratio) || second.set_ratio(split_id, ratio)
            }
        }
    }

    /// Collects all leaf `PaneId`s in left-to-right / top-to-bottom order.
    pub fn leaves(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, out: &mut Vec<PaneId>) {
        match self {
            Self::Leaf(id) => out.push(*id),
            Self::Split { first, second, .. } => {
                first.collect_leaves(out);
                second.collect_leaves(out);
            }
        }
    }

    /// Returns the number of pane groups in the tree.
    pub fn pane_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    /// Returns `(split_id, ratio, target_is_first)` for the `Split` node directly containing `Leaf(target)`.
    pub fn find_parent_split(&self, target: PaneId) -> Option<(u64, f32, bool)> {
        match self {
            Self::Leaf(_) => None,
            Self::Split {
                id,
                ratio,
                first,
                second,
                ..
            } => {
                if matches!(first.as_ref(), Self::Leaf(p) if *p == target) {
                    return Some((*id, *ratio, true));
                }
                if matches!(second.as_ref(), Self::Leaf(p) if *p == target) {
                    return Some((*id, *ratio, false));
                }
                first
                    .find_parent_split(target)
                    .or_else(|| second.find_parent_split(target))
            }
        }
    }

    /// Returns whether `target` exists in the tree.
    pub fn contains(&self, target: PaneId) -> bool {
        match self {
            Self::Leaf(id) => *id == target,
            Self::Split { first, second, .. } => first.contains(target) || second.contains(target),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_resize_and_collapse() {
        let p1 = PaneId(1);
        let p2 = PaneId(2);
        let p3 = PaneId(3);
        let mut tree = LayoutNode::Leaf(p1);
        assert_eq!(tree.pane_count(), 1);

        assert!(tree.split_leaf(p1, SplitAxis::Horizontal, p2, false, 10));
        assert_eq!(tree.leaves(), vec![p1, p2]);

        assert!(tree.split_leaf(p2, SplitAxis::Vertical, p3, true, 11));
        assert_eq!(tree.leaves(), vec![p1, p3, p2]);

        assert!(tree.set_ratio(11, 0.99));
        if let LayoutNode::Split { second, .. } = &tree
            && let LayoutNode::Split { ratio, .. } = second.as_ref()
        {
            assert!((*ratio - 0.85).abs() < 1e-5);
        } else {
            panic!("expected nested split");
        }

        // Remove p3 -> p2 promoted back
        assert!(tree.remove_leaf(p3));
        assert_eq!(tree.leaves(), vec![p1, p2]);

        // Remove p1 -> p2 becomes root
        assert!(tree.remove_leaf(p1));
        assert_eq!(tree, LayoutNode::Leaf(p2));
        assert!(!tree.remove_leaf(p2));

        // Global outer root split
        tree.split_leaf(p2, SplitAxis::Horizontal, p1, false, 12);
        tree.split_root(SplitAxis::Vertical, p3, true, 13);
        assert_eq!(tree.leaves(), vec![p3, p2, p1]);
        assert_eq!(tree.find_parent_split(p3), Some((13, 0.5, true)));
        assert_eq!(tree.find_parent_split(p1), Some((12, 0.5, false)));
    }
}
