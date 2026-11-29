// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Binary Space Partition tree for Camellia's dwindle tiling.
//!
//! This is the tiling layer of the layout engine ([`crate::layout`]); a
//! [`super::workspace::Workspace`] pairs one `Bsp` with a
//! [`super::floating::FloatingLayout`] for the tiling + floating hybrid.
//!
//! Every new window splits the currently focused leaf into two halves.
//! The split direction alternates with depth: at the root we cut
//! vertically (left | right), one level down horizontally (top / bottom),
//! and so on. This matches Hyprland's default `dwindle` layout.
//!
//! The module is intentionally Fuchsia-free so it can be exercised with
//! cargo-style unit tests without touching Flatland.

// `move_focus`, `adjust_split`, `focused`, `is_empty` (and their helpers)
// are Phase 4 keybinding APIs. Phase 3 only uses insert/remove/relayout/
// leaves/focus/swap. Tests cover everything so the dead-code warning
// here would just be noise.
#![allow(dead_code)]

use std::fmt;

/// A pixel-coordinate rectangle. `(x, y)` is the top-left; `w` and `h`
/// are positive widths/heights. Camellia uses i32 for the origin (to
/// allow off-screen translations later) and u32 for sizes (Flatland's
/// `SizeU` is also u32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn zero() -> Self {
        Rect { x: 0, y: 0, w: 0, h: 0 }
    }

    fn right(&self) -> i32 {
        self.x + self.w as i32
    }

    fn bottom(&self) -> i32 {
        self.y + self.h as i32
    }
}

/// Stable identifier for a tile. Owning a `String` rather than a small
/// integer keeps debug logs grepable and matches `tiling_wm`'s scheme.
#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct TileId(pub String);

impl fmt::Display for TileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "id={}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    /// Vertical divider; children are left and right.
    Vertical,
    /// Horizontal divider; children are top and bottom.
    Horizontal,
}

impl Split {
    fn opposite(self) -> Self {
        match self {
            Split::Vertical => Split::Horizontal,
            Split::Horizontal => Split::Vertical,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug)]
pub enum Node {
    Leaf { id: TileId, rect: Rect },
    Internal { split: Split, ratio: f32, a: Box<Node>, b: Box<Node>, rect: Rect },
}

impl Node {
    fn rect(&self) -> Rect {
        match self {
            Node::Leaf { rect, .. } => *rect,
            Node::Internal { rect, .. } => *rect,
        }
    }

    fn set_rect(&mut self, r: Rect) {
        match self {
            Node::Leaf { rect, .. } => *rect = r,
            Node::Internal { rect, .. } => *rect = r,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Bsp {
    root: Option<Node>,
    focused: Option<TileId>,
}

impl Bsp {
    pub fn new() -> Self {
        Bsp { root: None, focused: None }
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn focused(&self) -> Option<&TileId> {
        self.focused.as_ref()
    }

    /// Insert a new tile. If empty, the new tile becomes the root and
    /// claims focus. Otherwise the focused leaf (or, if no focus, the
    /// first leaf) is split into an Internal node whose `a` is the old
    /// leaf and `b` is the new leaf. The split direction is the
    /// opposite of the leaf's containing Internal; at the root we
    /// default to Vertical so the first split is left|right.
    pub fn insert(&mut self, new_id: TileId) {
        if self.root.is_none() {
            self.root = Some(Node::Leaf { id: new_id.clone(), rect: Rect::zero() });
            self.focused = Some(new_id);
            return;
        }
        let target_id =
            self.focused.clone().or_else(|| first_leaf_id(self.root.as_ref().unwrap()).cloned());
        let target_id = match target_id {
            Some(id) => id,
            None => return,
        };
        let root = self.root.take().unwrap();
        let (new_root, inserted) =
            insert_into(root, &target_id, &new_id, /*parent_split=*/ None);
        self.root = Some(new_root);
        if inserted {
            self.focused = Some(new_id);
        }
    }

    /// Remove the leaf with the given id. The leaf's sibling collapses
    /// upward into the parent's slot. If the removed leaf was focused,
    /// focus moves to the first leaf of the sibling subtree.
    pub fn remove(&mut self, id: &TileId) {
        let root = match self.root.take() {
            Some(r) => r,
            None => return,
        };
        let (new_root, removed) = remove_from(root, id);
        self.root = new_root;
        if removed && self.focused.as_ref() == Some(id) {
            self.focused = self.root.as_ref().and_then(first_leaf_id).cloned();
        }
    }

    /// Walk the tree and assign each node's rect by splitting the root
    /// rect according to each Internal's split direction and ratio.
    pub fn relayout(&mut self, root_rect: Rect) {
        if let Some(root) = self.root.as_mut() {
            assign_rects(root, root_rect);
        }
    }

    /// Iterate all leaves in tree order (left-to-right depth-first).
    /// Returns owned `TileId`s so the caller can release the borrow.
    pub fn leaves(&self) -> Vec<(TileId, Rect)> {
        let mut out = Vec::new();
        if let Some(root) = self.root.as_ref() {
            collect_leaves(root, &mut out);
        }
        out
    }

    pub fn focus(&mut self, id: TileId) {
        if self.root.as_ref().is_some_and(|r| contains_id(r, &id)) {
            self.focused = Some(id);
        }
    }

    /// Return the rect most recently assigned to the leaf `id` by
    /// [`Bsp::relayout`], if that leaf exists. Used by
    /// [`super::workspace::Workspace::toggle_float`] to pull a tile out
    /// of the tree at its current on-screen position.
    pub fn leaf_rect(&self, id: &TileId) -> Option<Rect> {
        self.root.as_ref().and_then(|r| find_leaf_rect(r, id))
    }

    /// True if a leaf with this id exists anywhere in the tree.
    pub fn contains(&self, id: &TileId) -> bool {
        self.root.as_ref().is_some_and(|r| contains_id(r, id))
    }

    pub fn move_focus(&mut self, dir: Dir) {
        let focused = match self.focused.clone() {
            Some(id) => id,
            None => return,
        };
        let root = match self.root.as_ref() {
            Some(r) => r,
            None => return,
        };
        let focus_rect = match find_leaf_rect(root, &focused) {
            Some(r) => r,
            None => return,
        };
        let mut best: Option<(TileId, i32)> = None;
        for (id, rect) in self.leaves() {
            if id == focused {
                continue;
            }
            if let Some(d) = adjacency_distance(focus_rect, rect, dir) {
                if best.as_ref().map_or(true, |(_, bd)| d < *bd) {
                    best = Some((id, d));
                }
            }
        }
        if let Some((id, _)) = best {
            self.focused = Some(id);
        }
    }

    /// Exchange the `TileId` payloads of the two leaves. Rects are not
    /// changed (call `relayout` to re-derive them from the tree).
    pub fn swap(&mut self, a: &TileId, b: &TileId) {
        if a == b {
            return;
        }
        if let Some(root) = self.root.as_mut() {
            swap_leaves(root, a, b);
        }
    }

    /// Adjust the ratio of the Internal node whose `a` subtree contains
    /// the focused leaf (or whose `b` subtree does — we move "outward"
    /// in either case by adding delta). Ratio is clamped to [0.05, 0.95].
    pub fn adjust_split(&mut self, delta: f32) {
        let focused = match self.focused.as_ref() {
            Some(id) => id.clone(),
            None => return,
        };
        if let Some(root) = self.root.as_mut() {
            let _ = adjust_split_for(root, &focused, delta);
        }
    }
}

// --- internal helpers --------------------------------------------------

fn first_leaf_id(node: &Node) -> Option<&TileId> {
    match node {
        Node::Leaf { id, .. } => Some(id),
        Node::Internal { a, .. } => first_leaf_id(a),
    }
}

fn contains_id(node: &Node, id: &TileId) -> bool {
    match node {
        Node::Leaf { id: n, .. } => n == id,
        Node::Internal { a, b, .. } => contains_id(a, id) || contains_id(b, id),
    }
}

/// Walk `node`, find the leaf whose id == `target`, and replace it with
/// an Internal whose `a` is the old leaf and `b` is a new leaf with
/// `new_id`. Split direction is opposite of `parent_split` (or
/// Vertical if the leaf is the root).
///
/// Returns `(new_node, did_insert)`.
fn insert_into(
    node: Node,
    target: &TileId,
    new_id: &TileId,
    parent_split: Option<Split>,
) -> (Node, bool) {
    match node {
        Node::Leaf { id, rect } => {
            if &id == target {
                let split = parent_split.map(Split::opposite).unwrap_or(Split::Vertical);
                let new_node = Node::Internal {
                    split,
                    ratio: 0.5,
                    a: Box::new(Node::Leaf { id, rect }),
                    b: Box::new(Node::Leaf { id: new_id.clone(), rect: Rect::zero() }),
                    rect,
                };
                (new_node, true)
            } else {
                (Node::Leaf { id, rect }, false)
            }
        }
        Node::Internal { split, ratio, a, b, rect } => {
            let (new_a, did_a) = insert_into(*a, target, new_id, Some(split));
            if did_a {
                return (Node::Internal { split, ratio, a: Box::new(new_a), b, rect }, true);
            }
            let (new_b, did_b) = insert_into(*b, target, new_id, Some(split));
            (Node::Internal { split, ratio, a: Box::new(new_a), b: Box::new(new_b), rect }, did_b)
        }
    }
}

/// Remove the leaf with the given id. Returns `(maybe_root, removed)`.
fn remove_from(node: Node, target: &TileId) -> (Option<Node>, bool) {
    match node {
        Node::Leaf { id, rect } => {
            if &id == target {
                (None, true)
            } else {
                (Some(Node::Leaf { id, rect }), false)
            }
        }
        Node::Internal { split, ratio, a, b, rect } => {
            // Sibling-collapse fast paths.
            if let Node::Leaf { id: ref ai, .. } = *a {
                if ai == target {
                    return (Some(*b), true);
                }
            }
            if let Node::Leaf { id: ref bi, .. } = *b {
                if bi == target {
                    return (Some(*a), true);
                }
            }
            // Recurse into a first.
            let (new_a, did_a) = remove_from(*a, target);
            let new_a = new_a.expect("Internal subtree of >=2 leaves cannot become None");
            if did_a {
                return (Some(Node::Internal { split, ratio, a: Box::new(new_a), b, rect }), true);
            }
            // Not in a; try b.
            let (new_b, did_b) = remove_from(*b, target);
            let new_b = new_b.expect("Internal subtree of >=2 leaves cannot become None");
            (
                Some(Node::Internal { split, ratio, a: Box::new(new_a), b: Box::new(new_b), rect }),
                did_b,
            )
        }
    }
}

fn assign_rects(node: &mut Node, rect: Rect) {
    node.set_rect(rect);
    if let Node::Internal { split, ratio, a, b, .. } = node {
        let (ra, rb) = split_rect(rect, *split, *ratio);
        assign_rects(a, ra);
        assign_rects(b, rb);
    }
}

fn split_rect(r: Rect, split: Split, ratio: f32) -> (Rect, Rect) {
    let ratio = ratio.clamp(0.05, 0.95);
    match split {
        Split::Vertical => {
            let aw = ((r.w as f32) * ratio).round() as u32;
            let aw = aw.clamp(1, r.w.saturating_sub(1).max(1));
            let bw = r.w.saturating_sub(aw);
            (
                Rect { x: r.x, y: r.y, w: aw, h: r.h },
                Rect { x: r.x + aw as i32, y: r.y, w: bw, h: r.h },
            )
        }
        Split::Horizontal => {
            let ah = ((r.h as f32) * ratio).round() as u32;
            let ah = ah.clamp(1, r.h.saturating_sub(1).max(1));
            let bh = r.h.saturating_sub(ah);
            (
                Rect { x: r.x, y: r.y, w: r.w, h: ah },
                Rect { x: r.x, y: r.y + ah as i32, w: r.w, h: bh },
            )
        }
    }
}

fn collect_leaves(node: &Node, out: &mut Vec<(TileId, Rect)>) {
    match node {
        Node::Leaf { id, rect } => out.push((id.clone(), *rect)),
        Node::Internal { a, b, .. } => {
            collect_leaves(a, out);
            collect_leaves(b, out);
        }
    }
}

fn find_leaf_rect(node: &Node, id: &TileId) -> Option<Rect> {
    match node {
        Node::Leaf { id: n, rect } => (n == id).then_some(*rect),
        Node::Internal { a, b, .. } => find_leaf_rect(a, id).or_else(|| find_leaf_rect(b, id)),
    }
}

/// Returns a distance metric if `candidate` is adjacent to `focus` in
/// the given direction. Lower is closer. `None` if not adjacent.
fn adjacency_distance(focus: Rect, candidate: Rect, dir: Dir) -> Option<i32> {
    match dir {
        Dir::Left => {
            if candidate.right() == focus.x && overlaps_y(focus, candidate) {
                Some((mid_y(focus) - mid_y(candidate)).abs())
            } else {
                None
            }
        }
        Dir::Right => {
            if candidate.x == focus.right() && overlaps_y(focus, candidate) {
                Some((mid_y(focus) - mid_y(candidate)).abs())
            } else {
                None
            }
        }
        Dir::Up => {
            if candidate.bottom() == focus.y && overlaps_x(focus, candidate) {
                Some((mid_x(focus) - mid_x(candidate)).abs())
            } else {
                None
            }
        }
        Dir::Down => {
            if candidate.y == focus.bottom() && overlaps_x(focus, candidate) {
                Some((mid_x(focus) - mid_x(candidate)).abs())
            } else {
                None
            }
        }
    }
}

fn overlaps_x(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right()
}

fn overlaps_y(a: Rect, b: Rect) -> bool {
    a.y < b.bottom() && b.y < a.bottom()
}

fn mid_x(r: Rect) -> i32 {
    r.x + (r.w as i32) / 2
}

fn mid_y(r: Rect) -> i32 {
    r.y + (r.h as i32) / 2
}

fn swap_leaves(node: &mut Node, a: &TileId, b: &TileId) {
    // Rust's borrow checker won't let us mutably borrow two leaves of
    // the same tree at once, so we do a three-step rename via a
    // sentinel that callers cannot construct (NUL-prefixed string).
    if !contains_id(node, a) || !contains_id(node, b) {
        return;
    }
    let sentinel = TileId(String::from("\0camellia_swap_tmp"));
    rename_leaf(node, a, &sentinel);
    rename_leaf(node, b, a);
    rename_leaf(node, &sentinel, b);
}

fn rename_leaf(node: &mut Node, from: &TileId, to: &TileId) {
    match node {
        Node::Leaf { id, .. } => {
            if id == from {
                *id = to.clone();
            }
        }
        Node::Internal { a, b, .. } => {
            rename_leaf(a, from, to);
            rename_leaf(b, from, to);
        }
    }
}

/// Returns `Some(())` if the focused leaf was found and its containing
/// Internal had its ratio nudged by `delta`. The ratio is interpreted
/// such that increasing it grows the `a` side; the `outward` direction
/// (relative to focused leaf) makes the focused leaf larger.
fn adjust_split_for(node: &mut Node, focused: &TileId, delta: f32) -> Option<bool> {
    // Returns Some(is_in_a_subtree) when the focused leaf is found in
    // this subtree. Caller (the parent Internal) uses this flag to
    // decide which way to nudge `ratio`.
    match node {
        Node::Leaf { id, .. } => (id == focused).then_some(true),
        Node::Internal { ratio, a, b, .. } => {
            if let Some(in_a) = adjust_split_for(a, focused, delta) {
                // First Internal *above* the focused leaf adjusts its
                // own ratio; deeper Internals just propagate up via
                // returning Some(_).
                if in_a {
                    *ratio = (*ratio + delta).clamp(0.05, 0.95);
                }
                // Once we've nudged, propagate the leaf-side info up.
                // For nodes higher up we won't nudge again because we
                // only nudge when the *child* returned Some(true) for
                // a Leaf, and that only happens at the parent Internal
                // of the leaf.
                return Some(false);
            }
            if let Some(in_b) = adjust_split_for(b, focused, delta) {
                if in_b {
                    *ratio = (*ratio - delta).clamp(0.05, 0.95);
                }
                return Some(false);
            }
            None
        }
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn root_rect() -> Rect {
        Rect { x: 0, y: 0, w: 1000, h: 800 }
    }

    fn leaf_ids(bsp: &Bsp) -> Vec<String> {
        bsp.leaves().into_iter().map(|(TileId(s), _)| s).collect()
    }

    #[test]
    fn empty_bsp_has_no_leaves() {
        let bsp = Bsp::new();
        assert!(bsp.is_empty());
        assert!(bsp.leaves().is_empty());
        assert!(bsp.focused().is_none());
    }

    #[test]
    fn insert_one_makes_single_leaf() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.relayout(root_rect());
        assert_eq!(leaf_ids(&bsp), vec!["a"]);
        assert_eq!(bsp.focused(), Some(&tid("a")));
        assert_eq!(bsp.leaves()[0].1, root_rect());
    }

    #[test]
    fn insert_two_splits_root_vertically() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.relayout(root_rect());
        let leaves = bsp.leaves();
        assert_eq!(leaves.len(), 2);
        assert_eq!(leaves[0].0, tid("a"));
        assert_eq!(leaves[1].0, tid("b"));
        // Vertical split at 0.5 of 1000 → 500 / 500
        assert_eq!(leaves[0].1, Rect { x: 0, y: 0, w: 500, h: 800 });
        assert_eq!(leaves[1].1, Rect { x: 500, y: 0, w: 500, h: 800 });
        assert_eq!(bsp.focused(), Some(&tid("b")));
    }

    #[test]
    fn insert_three_dwindles_right() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.insert(tid("c"));
        bsp.relayout(root_rect());
        // Focused was 'b' after step 2. Step 3 splits 'b' horizontally.
        let leaves = bsp.leaves();
        assert_eq!(leaves.len(), 3);
        let by_id: std::collections::HashMap<_, _> =
            leaves.iter().map(|(id, r)| (id.0.clone(), *r)).collect();
        assert_eq!(by_id["a"], Rect { x: 0, y: 0, w: 500, h: 800 });
        assert_eq!(by_id["b"], Rect { x: 500, y: 0, w: 500, h: 400 });
        assert_eq!(by_id["c"], Rect { x: 500, y: 400, w: 500, h: 400 });
        assert_eq!(bsp.focused(), Some(&tid("c")));
    }

    #[test]
    fn insert_four_alternates_split_direction() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.insert(tid("c"));
        bsp.insert(tid("d"));
        bsp.relayout(root_rect());
        // After c the right column is split horizontally with c on bottom.
        // Inserting d focused on c splits c vertically (opposite of horizontal).
        let by_id: std::collections::HashMap<_, _> =
            bsp.leaves().into_iter().map(|(id, r)| (id.0, r)).collect();
        assert_eq!(by_id["a"], Rect { x: 0, y: 0, w: 500, h: 800 });
        assert_eq!(by_id["b"], Rect { x: 500, y: 0, w: 500, h: 400 });
        // c was 500..1000 x 400..800; split vertically gives:
        assert_eq!(by_id["c"], Rect { x: 500, y: 400, w: 250, h: 400 });
        assert_eq!(by_id["d"], Rect { x: 750, y: 400, w: 250, h: 400 });
    }

    #[test]
    fn remove_only_leaf_empties_tree() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.remove(&tid("a"));
        assert!(bsp.is_empty());
        assert!(bsp.focused().is_none());
    }

    #[test]
    fn remove_sibling_collapses_to_root() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.remove(&tid("a"));
        bsp.relayout(root_rect());
        let leaves = bsp.leaves();
        assert_eq!(leaves.len(), 1);
        assert_eq!(leaves[0].0, tid("b"));
        assert_eq!(leaves[0].1, root_rect());
    }

    #[test]
    fn remove_deep_leaf_collapses_sibling_upward() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.insert(tid("c"));
        bsp.remove(&tid("c"));
        bsp.relayout(root_rect());
        // Should be back to the 2-leaf vertical split.
        let leaves = bsp.leaves();
        assert_eq!(leaves.len(), 2);
        assert_eq!(leaves[0].0, tid("a"));
        assert_eq!(leaves[1].0, tid("b"));
        assert_eq!(leaves[0].1, Rect { x: 0, y: 0, w: 500, h: 800 });
        assert_eq!(leaves[1].1, Rect { x: 500, y: 0, w: 500, h: 800 });
    }

    #[test]
    fn remove_focused_moves_focus() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        assert_eq!(bsp.focused(), Some(&tid("b")));
        bsp.remove(&tid("b"));
        // Focus should land on 'a'.
        assert_eq!(bsp.focused(), Some(&tid("a")));
    }

    #[test]
    fn remove_nonfocused_keeps_focus() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.remove(&tid("a"));
        assert_eq!(bsp.focused(), Some(&tid("b")));
    }

    #[test]
    fn remove_missing_id_is_noop() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.remove(&tid("zzz"));
        assert_eq!(leaf_ids(&bsp), vec!["a"]);
    }

    #[test]
    fn relayout_partitions_root() {
        let mut bsp = Bsp::new();
        for c in ["a", "b", "c", "d", "e"] {
            bsp.insert(tid(c));
        }
        bsp.relayout(root_rect());
        let leaves = bsp.leaves();
        assert_eq!(leaves.len(), 5);
        let total: u64 = leaves.iter().map(|(_, r)| r.w as u64 * r.h as u64).sum();
        assert_eq!(total, root_rect().w as u64 * root_rect().h as u64);
    }

    #[test]
    fn swap_exchanges_two_leaves() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.relayout(root_rect());
        let before: std::collections::HashMap<_, _> =
            bsp.leaves().into_iter().map(|(id, r)| (id.0, r)).collect();
        bsp.swap(&tid("a"), &tid("b"));
        bsp.relayout(root_rect());
        let after: std::collections::HashMap<_, _> =
            bsp.leaves().into_iter().map(|(id, r)| (id.0, r)).collect();
        // a's old rect now belongs to b, and vice versa.
        assert_eq!(after["a"], before["b"]);
        assert_eq!(after["b"], before["a"]);
    }

    #[test]
    fn swap_same_id_is_noop() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.swap(&tid("a"), &tid("a"));
        assert_eq!(leaf_ids(&bsp), vec!["a"]);
    }

    #[test]
    fn focus_only_accepts_present_ids() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.focus(tid("not_present"));
        assert_eq!(bsp.focused(), Some(&tid("b")));
        bsp.focus(tid("a"));
        assert_eq!(bsp.focused(), Some(&tid("a")));
    }

    #[test]
    fn move_focus_walks_left_right() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.relayout(root_rect());
        // Focus is on b (right). Move left → a.
        bsp.move_focus(Dir::Left);
        assert_eq!(bsp.focused(), Some(&tid("a")));
        bsp.move_focus(Dir::Right);
        assert_eq!(bsp.focused(), Some(&tid("b")));
        // No further right neighbor.
        bsp.move_focus(Dir::Right);
        assert_eq!(bsp.focused(), Some(&tid("b")));
    }

    #[test]
    fn move_focus_walks_up_down_in_dwindle() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.insert(tid("c"));
        bsp.relayout(root_rect());
        // c is bottom-right, b is top-right.
        assert_eq!(bsp.focused(), Some(&tid("c")));
        bsp.move_focus(Dir::Up);
        assert_eq!(bsp.focused(), Some(&tid("b")));
        bsp.move_focus(Dir::Down);
        assert_eq!(bsp.focused(), Some(&tid("c")));
        bsp.move_focus(Dir::Left);
        assert_eq!(bsp.focused(), Some(&tid("a")));
    }

    #[test]
    fn adjust_split_grows_focused_leaf() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.relayout(root_rect());
        // Focused is b (the `b` child of the root split). delta nudges
        // ratio downward (a smaller), so b grows.
        bsp.adjust_split(0.1);
        bsp.relayout(root_rect());
        let by_id: std::collections::HashMap<_, _> =
            bsp.leaves().into_iter().map(|(id, r)| (id.0, r.w)).collect();
        assert!(by_id["b"] > 500, "expected b to grow above 500, got {}", by_id["b"]);
        assert!(by_id["a"] < 500, "expected a to shrink below 500, got {}", by_id["a"]);
    }

    #[test]
    fn adjust_split_clamps_at_bounds() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        for _ in 0..100 {
            bsp.adjust_split(1.0);
        }
        bsp.relayout(root_rect());
        let by_id: std::collections::HashMap<_, _> =
            bsp.leaves().into_iter().map(|(id, r)| (id.0, r.w)).collect();
        // Ratio was clamped, so the split should still produce
        // non-degenerate widths.
        assert!(by_id["a"] >= 1);
        assert!(by_id["b"] >= 1);
        assert_eq!(by_id["a"] + by_id["b"], 1000);
    }

    #[test]
    fn relayout_handles_tall_root() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.relayout(Rect { x: 100, y: 50, w: 200, h: 400 });
        let by_id: std::collections::HashMap<_, _> =
            bsp.leaves().into_iter().map(|(id, r)| (id.0, r)).collect();
        // First split is Vertical → side-by-side.
        assert_eq!(by_id["a"], Rect { x: 100, y: 50, w: 100, h: 400 });
        assert_eq!(by_id["b"], Rect { x: 200, y: 50, w: 100, h: 400 });
    }

    #[test]
    fn many_inserts_preserve_leaf_count() {
        let mut bsp = Bsp::new();
        for i in 0..20 {
            bsp.insert(tid(&format!("t{i}")));
        }
        bsp.relayout(root_rect());
        assert_eq!(bsp.leaves().len(), 20);
    }

    #[test]
    fn insert_with_no_focus_targets_first_leaf() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        // Manually drop focus.
        bsp.focused = None;
        bsp.insert(tid("c"));
        // Should have split 'a' (first leaf).
        bsp.relayout(root_rect());
        assert_eq!(bsp.leaves().len(), 3);
        let ids: Vec<_> = bsp.leaves().into_iter().map(|(id, _)| id.0).collect();
        // Tree order is left-DFS. Expect a, c (or a's split children) before b.
        assert!(ids.contains(&"a".to_string()));
        assert!(ids.contains(&"b".to_string()));
        assert!(ids.contains(&"c".to_string()));
    }

    #[test]
    fn focused_persists_across_remove_of_other() {
        let mut bsp = Bsp::new();
        bsp.insert(tid("a"));
        bsp.insert(tid("b"));
        bsp.insert(tid("c"));
        bsp.focus(tid("a"));
        bsp.remove(&tid("c"));
        assert_eq!(bsp.focused(), Some(&tid("a")));
    }
}
