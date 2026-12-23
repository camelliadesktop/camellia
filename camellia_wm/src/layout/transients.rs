// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.3: transient windows -- modal dialogs -- and the windows they belong
//! to (documentation/s3_file_chooser.md §4.5).
//!
//! A relation, not a layer: a transient is an ordinary floating window that
//! one parent window owns. A parent has at most one transient (one dialog per
//! window, which is what modal means), and a transient may itself have one (a
//! dialog opened from a dialog), so the windows of a parent form a chain:
//! parent, its transient, that transient's transient. The chain is what moves
//! together -- stacking, focus, minimize, workspace -- and its top is the
//! only window of it that takes input.
//!
//! Fuchsia-free and unit-tested off-device, like the rest of
//! [`crate::layout`]. [`super::workspace::Workspace`] owns one per workspace;
//! a chain never spans two.

use std::collections::HashMap;

use super::tiling::TileId;

#[derive(Clone, Debug, Default)]
pub struct Transients {
    /// Transient -> the window it belongs to.
    parent: HashMap<TileId, TileId>,
    /// Parent -> its transient.
    child: HashMap<TileId, TileId>,
}

impl Transients {
    /// Make `child` the transient of `parent`. Refused (`false`) for a parent
    /// that already has one, a child that already belongs to a window, a
    /// window that is its own parent, and a pairing that would close a cycle.
    pub fn set(&mut self, child: &TileId, parent: &TileId) -> bool {
        if child == parent
            || self.child.contains_key(parent)
            || self.parent.contains_key(child)
            || self.root_of(parent) == *child
        {
            return false;
        }
        self.parent.insert(child.clone(), parent.clone());
        self.child.insert(parent.clone(), child.clone());
        true
    }

    /// Forget `id` in both roles. Its transient, if any, becomes an ordinary
    /// window: the window manager asks it to close, which it may take a
    /// moment to do.
    pub fn remove(&mut self, id: &TileId) {
        if let Some(parent) = self.parent.remove(id) {
            self.child.remove(&parent);
        }
        if let Some(child) = self.child.remove(id) {
            self.parent.remove(&child);
        }
    }

    /// The window `child` belongs to.
    pub fn parent_of(&self, child: &TileId) -> Option<&TileId> {
        self.parent.get(child)
    }

    /// `parent`'s transient.
    pub fn child_of(&self, parent: &TileId) -> Option<&TileId> {
        self.child.get(parent)
    }

    pub fn is_transient(&self, id: &TileId) -> bool {
        self.parent.contains_key(id)
    }

    /// The bottom of `id`'s chain: the window that is nobody's transient.
    pub fn root_of(&self, id: &TileId) -> TileId {
        let mut cur = id.clone();
        // Bounded by the relation's size, so a corrupt cycle cannot hang the
        // window manager (`set` refuses one).
        for _ in 0..=self.parent.len() {
            match self.parent.get(&cur) {
                Some(p) => cur = p.clone(),
                None => break,
            }
        }
        cur
    }

    /// Whether `pred` holds for `id` or any window below it in its chain
    /// (its parent, the parent's parent, ... down to the root). Bounded like
    /// `root_of`, and allocation-free: it runs per window per restack.
    pub fn any_in_lineage(&self, id: &TileId, pred: impl Fn(&TileId) -> bool) -> bool {
        let mut cur = id;
        for _ in 0..=self.parent.len() {
            if pred(cur) {
                return true;
            }
            match self.parent.get(cur) {
                Some(p) => cur = p,
                None => return false,
            }
        }
        false
    }

    /// `id` and the transients above it, bottom to top. The last entry is the
    /// window that takes `id`'s input: `id` itself when it has no transient.
    pub fn chain_from(&self, id: &TileId) -> Vec<TileId> {
        let mut chain = vec![id.clone()];
        for _ in 0..self.child.len() {
            match self.child.get(chain.last().expect("never empty")) {
                Some(c) if !chain.contains(c) => chain.push(c.clone()),
                _ => break,
            }
        }
        chain
    }

    /// Where `id`'s input goes: the top of its chain.
    pub fn modal_target(&self, id: &TileId) -> TileId {
        self.chain_from(id).pop().expect("never empty")
    }

    /// Every window that moves with `id`: its chain from the root, bottom to
    /// top.
    pub fn group(&self, id: &TileId) -> Vec<TileId> {
        self.chain_from(&self.root_of(id))
    }

    /// The `(child, parent)` pairs within `ids`, for carrying a chain to
    /// another workspace.
    pub fn pairs_within(&self, ids: &[TileId]) -> Vec<(TileId, TileId)> {
        ids.iter()
            .filter_map(|c| {
                self.parent.get(c).filter(|p| ids.contains(p)).map(|p| (c.clone(), p.clone()))
            })
            .collect()
    }

    /// Reorder a bottom-to-top paint list so no transient is below the window
    /// it belongs to: a transient found below its parent moves to just above
    /// it. Everything else keeps its relative order. A window outside the list
    /// (minimized, another band) imposes nothing.
    pub fn lift_above_parents<T>(&self, items: &mut Vec<T>, id_of: impl Fn(&T) -> &TileId) {
        if self.parent.is_empty() {
            return;
        }
        // One pass per possible chain link: a chain of n windows settles in at
        // most n passes, and each pass is a no-op once it has.
        for _ in 0..=self.parent.len() {
            let mut moved = false;
            let mut i = 0;
            while i < items.len() {
                let parent_pos = self
                    .parent
                    .get(id_of(&items[i]))
                    .and_then(|p| items.iter().position(|x| id_of(x) == p));
                if let Some(p) = parent_pos.filter(|p| *p > i) {
                    let item = items.remove(i);
                    // The parent shifted down by one when the item left.
                    items.insert(p, item);
                    moved = true;
                    continue;
                }
                i += 1;
            }
            if !moved {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn ids(v: &[TileId]) -> Vec<&str> {
        v.iter().map(|x| x.0.as_str()).collect()
    }

    #[test]
    fn any_in_lineage_asks_the_window_and_every_parent_but_not_its_dialogs() {
        let mut tr = Transients::default();
        assert!(tr.set(&t("b"), &t("a")));
        assert!(tr.set(&t("c"), &t("b")));
        let asked = |id: &str, hit: &str| tr.any_in_lineage(&t(id), |x| x.0 == hit);
        assert!(asked("c", "c"), "the window itself");
        assert!(asked("c", "b"), "its parent");
        assert!(asked("c", "a"), "its root");
        assert!(!asked("b", "c"), "not its own dialog");
        assert!(!asked("x", "a"), "an unrelated window");
        assert!(asked("x", "x"));
    }

    #[test]
    fn one_transient_per_window_and_no_cycles() {
        let mut tr = Transients::default();
        assert!(tr.set(&t("d"), &t("p")));
        assert!(!tr.set(&t("e"), &t("p")), "a second dialog on one window");
        assert!(!tr.set(&t("d"), &t("q")), "a dialog belongs to one window");
        assert!(!tr.set(&t("p"), &t("p")), "a window is not its own dialog");
        assert!(!tr.set(&t("p"), &t("d")), "a cycle");
        assert!(tr.set(&t("e"), &t("d")), "a dialog of a dialog");
        assert_eq!(tr.parent_of(&t("e")), Some(&t("d")));
        assert_eq!(tr.child_of(&t("p")), Some(&t("d")));
    }

    #[test]
    fn input_goes_to_the_top_of_the_chain() {
        let mut tr = Transients::default();
        tr.set(&t("d"), &t("p"));
        tr.set(&t("e"), &t("d"));
        assert_eq!(tr.modal_target(&t("p")), t("e"));
        assert_eq!(tr.modal_target(&t("d")), t("e"));
        assert_eq!(tr.modal_target(&t("e")), t("e"));
        assert_eq!(tr.modal_target(&t("x")), t("x"), "an unrelated window");
        assert!(tr.child_of(&t("e")).is_none(), "the top of the chain takes input");
        assert_eq!(ids(&tr.group(&t("d"))), ["p", "d", "e"]);
        assert_eq!(tr.root_of(&t("e")), t("p"));
    }

    #[test]
    fn removing_either_end_unlinks_it() {
        let mut tr = Transients::default();
        tr.set(&t("d"), &t("p"));
        tr.remove(&t("d"));
        assert!(tr.parent_of(&t("d")).is_none() && tr.child_of(&t("p")).is_none());
        assert!(tr.set(&t("d2"), &t("p")), "the window can have a new dialog");
        tr.remove(&t("p"));
        assert!(tr.parent_of(&t("d2")).is_none(), "an orphaned dialog is an ordinary window");
    }

    #[test]
    fn a_transient_paints_above_its_parent() {
        let mut tr = Transients::default();
        tr.set(&t("d"), &t("p"));
        // The dialog below its parent, with an unrelated window between.
        let mut order = vec![t("d"), t("x"), t("p"), t("y")];
        tr.lift_above_parents(&mut order, |i| i);
        assert_eq!(ids(&order), ["x", "p", "d", "y"]);
        // Already above: untouched, even if not adjacent.
        let mut order = vec![t("p"), t("x"), t("d")];
        tr.lift_above_parents(&mut order, |i| i);
        assert_eq!(ids(&order), ["p", "x", "d"]);
    }

    #[test]
    fn a_chain_settles_bottom_to_top() {
        let mut tr = Transients::default();
        tr.set(&t("d"), &t("p"));
        tr.set(&t("e"), &t("d"));
        let mut order = vec![t("e"), t("d"), t("p")];
        tr.lift_above_parents(&mut order, |i| i);
        assert_eq!(ids(&order), ["p", "d", "e"]);
        // A parent missing from the list (minimized) imposes nothing.
        let mut order = vec![t("d"), t("x")];
        tr.remove(&t("e"));
        tr.lift_above_parents(&mut order, |i| i);
        assert_eq!(ids(&order), ["d", "x"]);
    }

    #[test]
    fn pairs_within_a_group() {
        let mut tr = Transients::default();
        tr.set(&t("d"), &t("p"));
        tr.set(&t("e"), &t("d"));
        let group = tr.group(&t("e"));
        let mut pairs = tr.pairs_within(&group);
        pairs.sort();
        assert_eq!(pairs, vec![(t("d"), t("p")), (t("e"), t("d"))]);
    }
}
