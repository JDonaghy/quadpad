//! Pure, display-free pane tree for VS Code-style split editor groups.
//!
//! Mirrors quadraui's `SplitTree` shape (`quadraui/src/primitives/
//! split_tree.rs`) — nested `Horizontal`/`Vertical` splits, each
//! dividing its bounds between a `first` and `second` sub-tree at a
//! `ratio` — but a leaf here is a [`Pane`] holding an ordered list of
//! tab ids and its own active tab, rather than a single `WidgetId`. No
//! quadraui type reaches this module, so it stays testable with no
//! display, the same rule [`crate::persistence`] and [`crate::encoding`]
//! already follow.
//!
//! Unlike quadraui's `SplitTree`, whose pre-order `split_index`
//! addressing is "only stable for a given tree shape" (see that type's
//! own doc), every [`Pane`] here carries a [`PaneId`] that survives
//! [`PaneLayout::split_pane`], [`PaneLayout::move_tab`] and
//! [`PaneLayout::close_tab`] reshaping the tree around it — a caller
//! can hold a `PaneId` across one of those calls and still resolve the
//! same pane afterwards.
//!
//! [`crate::persistence`] saves a [`PaneLayout`] verbatim (it derives
//! `Serialize`/`Deserialize` directly) as part of the persisted index,
//! so a restart restores every pane's tree position, tab list and
//! active tab.
//!
//! `#[allow(dead_code)]`: this slice is the data model and its
//! persistence only — no `QuadpadApp`/`Scratchpad` wiring or quadraui
//! compose-widget rendering yet, so nothing outside this module's own
//! `#[cfg(test)]` block calls most of this API today. A sibling slice
//! wires splitting, dragging and rendering up to it.
#![allow(dead_code)]

use serde::{Deserialize, Serialize};

/// Stable identity for a [`Pane`], independent of its position in the
/// tree — a split, move or close can change pre-order position, but
/// never a pane's id. Never reused within one [`PaneLayout`]'s lifetime,
/// same guarantee [`crate::app::Scratchpad::next_id`] gives tab ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct PaneId(u64);

/// Which axis a [`PaneLayout`] split divides along — same convention as
/// quadraui's `SplitDirection`: `Horizontal` is side-by-side (left and
/// right panes), `Vertical` is stacked (top and bottom panes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SplitDirection {
    Horizontal,
    Vertical,
}

/// One editor group: an ordered list of open tab ids and which of them
/// is active. Never left empty while it still has a sibling in the
/// tree — see [`PaneLayout::close_tab`]'s doc for how an emptied pane is
/// removed, collapsing the split around it, rather than left dangling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pane {
    pub id: PaneId,
    pub tabs: Vec<u64>,
    pub active: usize,
}

impl Pane {
    fn new(id: PaneId, tabs: Vec<u64>, active: usize) -> Self {
        Self { id, tabs, active }
    }

    /// Removes `tab_id` from this pane's tabs, if present. Keeps
    /// whichever tab was active pointed at the same tab unless it was
    /// the one just removed, in which case the active slot falls to
    /// whatever slid into its old position (or the new last tab, if
    /// the removed tab was last). Returns `false`, leaving the pane
    /// unchanged, if `tab_id` wasn't one of its tabs.
    fn remove_tab(&mut self, tab_id: u64) -> bool {
        let Some(pos) = self.tabs.iter().position(|&id| id == tab_id) else {
            return false;
        };
        let active_id = self.tabs.get(self.active).copied();
        self.tabs.remove(pos);
        match active_id {
            Some(id) if id != tab_id => {
                // The removed tab wasn't active — keep the same tab
                // active at its (possibly shifted) new position.
                self.active = self.tabs.iter().position(|&t| t == id).unwrap_or(0);
            }
            _ => self.active = pos.min(self.tabs.len().saturating_sub(1)),
        }
        true
    }

    /// Inserts `tab_id` at `position` (clamped to the list's new
    /// length) and makes it the active tab — the convention for both a
    /// freshly split-off pane and a tab just moved or dropped into an
    /// existing one. `position` names the moved tab's index in the
    /// list *after* insertion — the same `Vec::insert` convention
    /// [`PaneLayout::move_tab`] documents, not the index it held in
    /// whatever list it's coming from.
    fn insert_tab(&mut self, position: usize, tab_id: u64) {
        let at = position.min(self.tabs.len());
        self.tabs.insert(at, tab_id);
        self.active = at;
    }
}

/// One node of the pane tree: either a [`Pane`] leaf or a two-way split
/// of `first`/`second` sub-trees along `direction` at `ratio` (fraction
/// of the container given to `first`, `0.0..=1.0` — same convention as
/// quadraui's `SplitTree::Split::ratio`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Node {
    Leaf(Pane),
    Split {
        direction: SplitDirection,
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    fn panes<'a>(&'a self, out: &mut Vec<&'a Pane>) {
        match self {
            Node::Leaf(pane) => out.push(pane),
            Node::Split { first, second, .. } => {
                first.panes(out);
                second.panes(out);
            }
        }
    }

    fn pane(&self, id: PaneId) -> Option<&Pane> {
        match self {
            Node::Leaf(pane) if pane.id == id => Some(pane),
            Node::Leaf(_) => None,
            Node::Split { first, second, .. } => first.pane(id).or_else(|| second.pane(id)),
        }
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        match self {
            Node::Leaf(pane) if pane.id == id => Some(pane),
            Node::Leaf(_) => None,
            Node::Split { first, second, .. } => {
                first.pane_mut(id).or_else(move || second.pane_mut(id))
            }
        }
    }

    fn find_tab(&self, tab_id: u64) -> Option<PaneId> {
        match self {
            Node::Leaf(pane) if pane.tabs.contains(&tab_id) => Some(pane.id),
            Node::Leaf(_) => None,
            Node::Split { first, second, .. } => {
                first.find_tab(tab_id).or_else(|| second.find_tab(tab_id))
            }
        }
    }

    /// Replaces the leaf `target` with a `Split` of `direction` between
    /// it and `new_pane` (taken from the `Option`, which must still be
    /// `Some` — a `None` here is this module's own bug, not a caller
    /// error, hence the `expect`). `new_first` puts `new_pane` on the
    /// `first` (left/top) side. Returns `false`, leaving `new_pane`
    /// untouched in the `Option`, if no leaf is `target`.
    fn split_leaf(
        &mut self,
        target: PaneId,
        new_pane: &mut Option<Pane>,
        direction: SplitDirection,
        new_first: bool,
    ) -> bool {
        match self {
            Node::Leaf(pane) if pane.id == target => {
                let new_pane = new_pane
                    .take()
                    .expect("split_leaf's new_pane must still be Some on its first match");
                let existing = std::mem::replace(pane, Pane::new(target, Vec::new(), 0));
                let (first, second) = if new_first {
                    (Node::Leaf(new_pane), Node::Leaf(existing))
                } else {
                    (Node::Leaf(existing), Node::Leaf(new_pane))
                };
                *self = Node::Split {
                    direction,
                    ratio: 0.5,
                    first: Box::new(first),
                    second: Box::new(second),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.split_leaf(target, new_pane, direction, new_first)
                    || second.split_leaf(target, new_pane, direction, new_first)
            }
        }
    }

    /// Removes the leaf `target`, giving its space to its sibling: the
    /// parent split is replaced by the sibling sub-tree — same
    /// collapse quadraui's `SplitTree::remove_leaf` does for a
    /// `WidgetId` leaf. Returns `false`, leaving the tree unchanged, if
    /// no leaf is `target` or the tree is that one leaf on its own (a
    /// tree never becomes empty by removing its only leaf).
    fn remove_pane(&mut self, target: PaneId) -> bool {
        let Node::Split { first, second, .. } = self else {
            return false;
        };
        let sibling = match (first.as_ref(), second.as_ref()) {
            (Node::Leaf(pane), _) if pane.id == target => Some(std::mem::replace(
                second.as_mut(),
                Node::Leaf(Pane::new(target, Vec::new(), 0)),
            )),
            (_, Node::Leaf(pane)) if pane.id == target => Some(std::mem::replace(
                first.as_mut(),
                Node::Leaf(Pane::new(target, Vec::new(), 0)),
            )),
            _ => None,
        };
        match sibling {
            Some(sibling) => {
                *self = sibling;
                true
            }
            None => first.remove_pane(target) || second.remove_pane(target),
        }
    }
}

/// The pane tree for one window's editor area: a root [`Node`] plus the
/// id to hand the next pane a split creates, so a pane removed and a
/// pane created later within the same run never collide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PaneLayout {
    root: Node,
    next_pane_id: u64,
}

impl PaneLayout {
    /// A single pane holding every tab in `tabs`, with `active` (an
    /// index into `tabs`) as its active tab — the starting shape before
    /// any split has happened.
    pub fn new(tabs: Vec<u64>, active: usize) -> Self {
        Self {
            root: Node::Leaf(Pane::new(PaneId(0), tabs, active)),
            next_pane_id: 1,
        }
    }

    fn alloc_pane_id(&mut self) -> PaneId {
        let id = PaneId(self.next_pane_id);
        self.next_pane_id += 1;
        id
    }

    /// Every pane, pre-order (left-to-right / top-to-bottom) — the same
    /// traversal order quadraui's `SplitTree::leaf_ids` uses.
    pub fn panes(&self) -> Vec<&Pane> {
        let mut out = Vec::new();
        self.root.panes(&mut out);
        out
    }

    /// How many panes are currently open.
    pub fn pane_count(&self) -> usize {
        self.panes().len()
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.root.pane(id)
    }

    /// The pane currently holding `tab_id`, if it's open anywhere in
    /// this layout.
    pub fn find_tab(&self, tab_id: u64) -> Option<PaneId> {
        self.root.find_tab(tab_id)
    }

    /// Splits `pane` along `direction`, moving `tab_id` — which must be
    /// one of `pane`'s own tabs — into a brand new sibling pane.
    /// `new_first` puts the new pane on the `first` (left/top) side of
    /// the split, `pane`'s remaining tabs on the other. Returns the new
    /// pane's id, or `None` — leaving the layout unchanged — if `pane`
    /// doesn't exist, doesn't hold `tab_id`, or holds only that one tab
    /// (splitting it would leave its own leaf empty, the dangling-leaf
    /// case [`Self::close_tab`] exists to avoid, not create).
    pub fn split_pane(
        &mut self,
        pane: PaneId,
        tab_id: u64,
        direction: SplitDirection,
        new_first: bool,
    ) -> Option<PaneId> {
        {
            let source = self.root.pane_mut(pane)?;
            if source.tabs.len() < 2 || !source.tabs.contains(&tab_id) {
                return None;
            }
            source.remove_tab(tab_id);
        }
        let new_id = self.alloc_pane_id();
        let mut new_pane = Some(Pane::new(new_id, vec![tab_id], 0));
        let replaced = self
            .root
            .split_leaf(pane, &mut new_pane, direction, new_first);
        debug_assert!(
            replaced,
            "pane resolved just above must still be a leaf at the same id"
        );
        Some(new_id)
    }

    /// Moves `tab_id` out of whichever pane currently holds it and
    /// inserts it into `target`'s tab list at `position` — the index it
    /// ends up at in the resulting list, `Vec::insert`'s own convention,
    /// clamped to the list's new length — making it `target`'s active
    /// tab. Reorders within the same pane when `target` is the tab's
    /// current pane, merges into an existing different pane otherwise. If
    /// removing it empties its old pane, that pane is removed and the
    /// split tree around it collapses, same as [`Self::close_tab`].
    /// Returns `false` — leaving the layout unchanged — if `tab_id`
    /// isn't open anywhere, or `target` doesn't exist.
    pub fn move_tab(&mut self, tab_id: u64, target: PaneId, position: usize) -> bool {
        let Some(source_id) = self.find_tab(tab_id) else {
            return false;
        };
        if self.root.pane(target).is_none() {
            return false;
        }

        if source_id == target {
            let pane = self
                .root
                .pane_mut(target)
                .expect("existence checked just above");
            pane.remove_tab(tab_id);
            pane.insert_tab(position, tab_id);
            return true;
        }

        {
            let source = self
                .root
                .pane_mut(source_id)
                .expect("found by find_tab just above");
            source.remove_tab(tab_id);
        }
        let source_emptied = self
            .root
            .pane(source_id)
            .is_some_and(|pane| pane.tabs.is_empty());
        if source_emptied {
            self.root.remove_pane(source_id);
        }
        let target_pane = self
            .root
            .pane_mut(target)
            .expect("checked above, and distinct from the (possibly now removed) source");
        target_pane.insert_tab(position, tab_id);
        true
    }

    /// Removes `tab_id` from wherever it's open. If that empties the
    /// pane, the pane itself is removed and the split tree around it
    /// collapses — the parent split's slot is taken over by its other
    /// child — so no empty leaf is ever left dangling in the tree,
    /// unless the emptied pane is the layout's only pane, in which case
    /// there is nothing to collapse into and it's left empty. Returns
    /// `false` if `tab_id` isn't open anywhere.
    pub fn close_tab(&mut self, tab_id: u64) -> bool {
        let Some(pane_id) = self.find_tab(tab_id) else {
            return false;
        };
        let pane = self
            .root
            .pane_mut(pane_id)
            .expect("found by find_tab just above");
        pane.remove_tab(tab_id);
        let emptied = pane.tabs.is_empty();
        if emptied && self.pane_count() > 1 {
            self.root.remove_pane(pane_id);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(layout: &PaneLayout) -> Vec<PaneId> {
        layout.panes().iter().map(|p| p.id).collect()
    }

    #[test]
    fn a_fresh_layout_is_one_pane_holding_every_tab() {
        let layout = PaneLayout::new(vec![1, 2, 3], 1);
        assert_eq!(layout.pane_count(), 1);
        let pane = &layout.panes()[0];
        assert_eq!(pane.tabs, vec![1, 2, 3]);
        assert_eq!(pane.active, 1);
        assert_eq!(layout.find_tab(2), Some(pane.id));
        assert_eq!(layout.find_tab(99), None);
    }

    #[test]
    fn split_pane_moves_one_tab_into_a_new_sibling_pane() {
        let mut layout = PaneLayout::new(vec![1, 2, 3], 0);
        let root = layout.panes()[0].id;

        let new_id = layout
            .split_pane(root, 2, SplitDirection::Horizontal, true)
            .expect("root holds 3 tabs and tab 2, splitting must succeed");

        assert_eq!(layout.pane_count(), 2);
        // new_first: true puts the new pane first in pre-order.
        assert_eq!(ids(&layout), vec![new_id, root]);

        let new_pane = layout.pane(new_id).unwrap();
        assert_eq!(new_pane.tabs, vec![2]);
        assert_eq!(new_pane.active, 0);

        let old_pane = layout.pane(root).unwrap();
        assert_eq!(
            old_pane.tabs,
            vec![1, 3],
            "the moved tab is gone from its old pane"
        );
    }

    #[test]
    fn split_pane_new_first_false_puts_the_new_pane_second() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        let root = layout.panes()[0].id;
        let new_id = layout
            .split_pane(root, 2, SplitDirection::Vertical, false)
            .unwrap();
        assert_eq!(ids(&layout), vec![root, new_id]);
    }

    #[test]
    fn split_pane_refuses_a_pane_with_only_that_one_tab() {
        let mut layout = PaneLayout::new(vec![1], 0);
        let root = layout.panes()[0].id;
        assert_eq!(
            layout.split_pane(root, 1, SplitDirection::Horizontal, true),
            None,
            "splitting a single-tab pane would leave an empty leaf behind"
        );
        assert_eq!(layout.pane_count(), 1);
    }

    #[test]
    fn split_pane_refuses_a_tab_not_in_that_pane() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        let root = layout.panes()[0].id;
        assert_eq!(
            layout.split_pane(root, 99, SplitDirection::Horizontal, true),
            None
        );
        assert_eq!(layout.pane_count(), 1);
    }

    #[test]
    fn split_pane_refuses_an_unknown_pane_id() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        assert_eq!(
            layout.split_pane(PaneId(404), 1, SplitDirection::Horizontal, true),
            None
        );
    }

    #[test]
    fn move_tab_reorders_within_the_same_pane() {
        let mut layout = PaneLayout::new(vec![1, 2, 3], 0);
        let root = layout.panes()[0].id;
        // `position` names the moved tab's index in the *resulting*
        // list (after it's removed from its old slot) — like
        // `Vec::remove` followed by `Vec::insert(position, _)`.
        assert!(layout.move_tab(1, root, 2));
        let pane = layout.pane(root).unwrap();
        assert_eq!(pane.tabs, vec![2, 3, 1]);
        assert_eq!(
            pane.active, 2,
            "the moved tab becomes active at its new slot"
        );
    }

    #[test]
    fn move_tab_merges_into_a_different_existing_pane() {
        let mut layout = PaneLayout::new(vec![1, 2, 3], 0);
        let root = layout.panes()[0].id;
        let right = layout
            .split_pane(root, 3, SplitDirection::Horizontal, false)
            .unwrap();

        assert!(layout.move_tab(2, right, 0));

        assert_eq!(layout.pane(root).unwrap().tabs, vec![1]);
        let right_pane = layout.pane(right).unwrap();
        assert_eq!(right_pane.tabs, vec![2, 3]);
        assert_eq!(right_pane.active, 0);
        // Only two panes still exist — a merge never spawns a new one.
        assert_eq!(layout.pane_count(), 2);
    }

    #[test]
    fn move_tab_emptying_its_source_pane_collapses_the_split() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        let root = layout.panes()[0].id;
        let right = layout
            .split_pane(root, 2, SplitDirection::Horizontal, false)
            .unwrap();
        assert_eq!(layout.pane_count(), 2);

        // Move the right pane's only tab back into the left pane —
        // empties the right pane, which must disappear rather than
        // linger as a dangling empty leaf.
        assert!(layout.move_tab(2, root, 1));

        assert_eq!(layout.pane_count(), 1);
        assert_eq!(layout.pane(root).unwrap().tabs, vec![1, 2]);
        assert_eq!(layout.pane(right), None, "the emptied pane is gone");
    }

    #[test]
    fn move_tab_refuses_an_unknown_tab_or_target() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        let root = layout.panes()[0].id;
        assert!(!layout.move_tab(99, root, 0));
        assert!(!layout.move_tab(1, PaneId(404), 0));
    }

    #[test]
    fn close_tab_removes_it_from_its_pane() {
        let mut layout = PaneLayout::new(vec![1, 2, 3], 2);
        assert!(layout.close_tab(2));
        let pane = &layout.panes()[0];
        assert_eq!(pane.tabs, vec![1, 3]);
        assert_eq!(pane.active, 1, "tab 3 was active, now at the shifted slot");
    }

    #[test]
    fn close_tab_removing_the_last_tab_of_a_pane_collapses_the_split() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        let root = layout.panes()[0].id;
        let right = layout
            .split_pane(root, 2, SplitDirection::Horizontal, false)
            .unwrap();
        assert_eq!(layout.pane_count(), 2);

        assert!(layout.close_tab(2));

        assert_eq!(
            layout.pane_count(),
            1,
            "closing the right pane's only tab must remove the now-empty pane"
        );
        assert_eq!(layout.pane(root).unwrap().tabs, vec![1]);
        assert_eq!(layout.pane(right), None);
    }

    #[test]
    fn close_tab_leaving_the_layouts_only_pane_empty_does_not_panic() {
        let mut layout = PaneLayout::new(vec![1], 0);
        assert!(layout.close_tab(1));
        assert_eq!(layout.pane_count(), 1, "nothing to collapse into");
        assert!(layout.panes()[0].tabs.is_empty());
    }

    #[test]
    fn close_tab_refuses_a_tab_not_open_anywhere() {
        let mut layout = PaneLayout::new(vec![1, 2], 0);
        assert!(!layout.close_tab(99));
        assert_eq!(layout.panes()[0].tabs, vec![1, 2]);
    }

    #[test]
    fn nested_splits_collapse_back_to_a_single_pane_through_repeated_closes() {
        // Build a 3-pane tree by splitting the root pane twice: first
        // off tab 2 into `a`, then off tab 3 (still in the root pane)
        // into `b` — Split(H, a, Split(V, b, root)).
        let mut layout = PaneLayout::new(vec![1, 2, 3], 0);
        let root = layout.panes()[0].id;
        let a = layout
            .split_pane(root, 2, SplitDirection::Horizontal, true)
            .unwrap();
        let b = layout
            .split_pane(root, 3, SplitDirection::Vertical, true)
            .unwrap();
        assert_eq!(layout.pane_count(), 3);
        assert_eq!(ids(&layout), vec![a, b, root]);

        assert!(layout.close_tab(3)); // empties b
        assert_eq!(layout.pane_count(), 2);
        assert_eq!(ids(&layout), vec![a, root]);

        assert!(layout.close_tab(2)); // empties a
        assert_eq!(layout.pane_count(), 1);
        assert_eq!(ids(&layout), vec![root]);
        assert_eq!(layout.panes()[0].tabs, vec![1]);
    }

    #[test]
    fn layout_round_trips_through_json() {
        let mut layout = PaneLayout::new(vec![1, 2, 3], 0);
        let root = layout.panes()[0].id;
        layout
            .split_pane(root, 2, SplitDirection::Vertical, false)
            .unwrap();

        let json = serde_json::to_string(&layout).unwrap();
        let restored: PaneLayout = serde_json::from_str(&json).unwrap();
        assert_eq!(restored, layout);
    }
}
