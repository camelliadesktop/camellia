// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A set of workspaces (virtual desktops) — ROADMAP A9.
//!
//! [`WorkspaceSet`] holds `N` independent [`Workspace`]s and an active
//! index. It **`Deref`s to the active workspace**, so every existing
//! `self.model.*` call in `wm.rs` keeps operating on the active workspace
//! unchanged; only genuinely multi-workspace behavior (switching, moving a
//! window between workspaces, and the all-workspaces `remove`/`contains`/
//! `set_gaps`) is defined here.
//!
//! Like the rest of [`crate::layout`], this module is Fuchsia-free and
//! fully unit-tested off-device. `wm.rs` owns showing the active workspace
//! and parking the rest off-screen on Flatland.

#![allow(dead_code)]

use std::ops::{Deref, DerefMut};

use super::tiling::TileId;
use super::workspace::Workspace;

/// A fixed set of workspaces with one active at a time.
#[derive(Clone, Debug)]
pub struct WorkspaceSet {
    workspaces: Vec<Workspace>,
    active: usize,
}

impl WorkspaceSet {
    /// Create `count` (>= 1) empty workspaces, workspace 0 active.
    pub fn new(count: usize) -> Self {
        let count = count.max(1);
        WorkspaceSet { workspaces: (0..count).map(|_| Workspace::new()).collect(), active: 0 }
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn count(&self) -> usize {
        self.workspaces.len()
    }

    /// The workspace at `index`, for read-only walks over *all* workspaces
    /// (the `Deref` only ever reaches the active one). Used by the E0
    /// snapshot, which must report windows parked on inactive workspaces.
    pub fn workspace(&self, index: usize) -> Option<&Workspace> {
        self.workspaces.get(index)
    }

    /// The index of the workspace holding `id`, if any.
    pub fn workspace_of(&self, id: &TileId) -> Option<usize> {
        self.workspaces.iter().position(|w| w.contains(id))
    }

    /// Grow to `count` workspaces; shrink only by dropping **empty,
    /// non-active** trailing workspaces (so a live config reload can raise
    /// the count without ever destroying windows). New workspaces inherit
    /// the current gaps.
    pub fn set_count(&mut self, count: usize) {
        let count = count.max(1);
        let (inner, outer) = self.gaps();
        while self.workspaces.len() < count {
            let mut ws = Workspace::new();
            ws.set_gaps(inner, outer);
            self.workspaces.push(ws);
        }
        while self.workspaces.len() > count {
            let last = self.workspaces.len() - 1;
            if last == self.active || !self.workspaces[last].is_empty() {
                break;
            }
            self.workspaces.pop();
        }
        if self.active >= self.workspaces.len() {
            self.active = self.workspaces.len() - 1;
        }
    }

    /// Switch the active workspace. No-op (returns `false`) for the current
    /// index or an out-of-range one.
    pub fn switch_to(&mut self, index: usize) -> bool {
        if index >= self.workspaces.len() || index == self.active {
            return false;
        }
        self.active = index;
        true
    }

    /// Move `id` (which must live in the active workspace) to `target`,
    /// preserving its mode/geometry/A6 state. Focus falls to a survivor in
    /// the source and the window becomes focused in the target. No-op
    /// (returns `false`) for the current/out-of-range target or an unknown
    /// window.
    ///
    /// S3.3: a window moves with its dialogs (and a dialog with its window),
    /// bottom to top, so the chain keeps its stacking and the top of it is
    /// focused in the target.
    pub fn move_window_to(&mut self, id: &TileId, target: usize) -> bool {
        if target >= self.workspaces.len() || target == self.active {
            return false;
        }
        let source = &mut self.workspaces[self.active];
        if !source.contains(id) {
            return false;
        }
        let group = source.transient_group(id);
        let pairs = source.transients().pairs_within(&group);
        let extracted: Vec<_> = group.iter().filter_map(|m| source.extract(m)).collect();
        let dest = &mut self.workspaces[target];
        for window in extracted {
            dest.inject(window);
        }
        for (child, parent) in pairs {
            dest.set_transient(&child, &parent);
        }
        true
    }

    // --- all-workspaces overrides (shadow the deref'd Workspace methods) --

    /// Remove `id` from whichever workspace holds it (a client can die while
    /// on an inactive workspace).
    pub fn remove(&mut self, id: &TileId) {
        for w in &mut self.workspaces {
            if w.contains(id) {
                w.remove(id);
                return;
            }
        }
    }

    // --- S3.3: transients, wherever the chain is --------------------------

    fn holding(&self, id: &TileId) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.contains(id))
    }

    /// Make `child` a transient of `parent`, in the workspace holding both.
    pub fn set_transient(&mut self, child: &TileId, parent: &TileId) -> bool {
        match self.workspaces.iter_mut().find(|w| w.contains(parent)) {
            Some(w) => w.set_transient(child, parent),
            None => false,
        }
    }

    pub fn transient_parent(&self, child: &TileId) -> Option<TileId> {
        self.holding(child)?.transient_parent(child).cloned()
    }

    pub fn transient_child(&self, parent: &TileId) -> Option<TileId> {
        self.holding(parent)?.transient_child(parent).cloned()
    }

    /// Where `id`'s input goes: the top of its chain.
    pub fn modal_target(&self, id: &TileId) -> TileId {
        self.holding(id).map_or_else(|| id.clone(), |w| w.modal_target(id))
    }

    /// `id`'s chain, bottom to top (just `id` outside any chain).
    pub fn transient_group(&self, id: &TileId) -> Vec<TileId> {
        self.holding(id).map_or_else(|| vec![id.clone()], |w| w.transient_group(id))
    }

    /// Unlink `id` from its chain without removing it: a window starting to
    /// close stops being a dialog or a dialog's owner at once, so focus does
    /// not bounce back to it during its fade.
    pub fn forget_transient(&mut self, id: &TileId) {
        if let Some(w) = self.workspaces.iter_mut().find(|w| w.contains(id)) {
            w.forget_transient(id);
        }
    }

    /// Whether `id` is present in **any** workspace (gates the insert path).
    pub fn contains(&self, id: &TileId) -> bool {
        self.workspaces.iter().any(|w| w.contains(id))
    }

    /// Apply gaps to every workspace.
    pub fn set_gaps(&mut self, inner_gap: u32, outer_gap: u32) {
        for w in &mut self.workspaces {
            w.set_gaps(inner_gap, outer_gap);
        }
    }

    /// The current gaps (read from the active workspace; all share them).
    fn gaps(&self) -> (u32, u32) {
        self.workspaces[self.active].gaps()
    }
}

impl Deref for WorkspaceSet {
    type Target = Workspace;
    fn deref(&self) -> &Workspace {
        &self.workspaces[self.active]
    }
}

impl DerefMut for WorkspaceSet {
    fn deref_mut(&mut self) -> &mut Workspace {
        &mut self.workspaces[self.active]
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::states::WindowState;
    use crate::layout::tiling::Rect;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn root() -> Rect {
        Rect { x: 0, y: 0, w: 1000, h: 800 }
    }

    #[test]
    fn new_builds_n_workspaces_active_zero() {
        let set = WorkspaceSet::new(4);
        assert_eq!(set.count(), 4);
        assert_eq!(set.active_index(), 0);
        // Never fewer than one.
        assert_eq!(WorkspaceSet::new(0).count(), 1);
    }

    #[test]
    fn insert_lands_in_active_and_switch_changes_visible_set() {
        let mut set = WorkspaceSet::new(3);
        set.insert(tid("a"), root()); // deref → active (0)
        set.switch_to(1);
        set.insert(tid("b"), root());
        // Active (1) shows only b.
        assert!(set.contains(&tid("a")));
        assert!(set.contains(&tid("b")));
        assert_eq!(set.workspace_of(&tid("a")), Some(0));
        assert_eq!(set.workspace_of(&tid("b")), Some(1));
        let active_ids: Vec<_> = set.leaves().into_iter().map(|(id, _)| id).collect();
        assert_eq!(active_ids, vec![tid("b")]);
        set.switch_to(0);
        let active_ids: Vec<_> = set.leaves().into_iter().map(|(id, _)| id).collect();
        assert_eq!(active_ids, vec![tid("a")]);
    }

    #[test]
    fn switch_to_is_noop_for_current_or_out_of_range() {
        let mut set = WorkspaceSet::new(2);
        assert!(!set.switch_to(0)); // already active
        assert!(!set.switch_to(5)); // out of range
        assert!(set.switch_to(1));
        assert_eq!(set.active_index(), 1);
    }

    #[test]
    fn contains_and_remove_span_all_workspaces() {
        let mut set = WorkspaceSet::new(2);
        set.switch_to(1);
        set.insert(tid("x"), root());
        set.switch_to(0);
        // x lives on the inactive workspace 1.
        assert!(set.contains(&tid("x")));
        set.remove(&tid("x")); // removes from wherever it is
        assert!(!set.contains(&tid("x")));
    }

    #[test]
    fn move_window_preserves_geometry_and_state() {
        let mut set = WorkspaceSet::new(2);
        set.insert(tid("a"), root());
        let rect = Rect { x: 120, y: 90, w: 300, h: 250 };
        set.set_floating_rect(&tid("a"), rect);
        let work = Rect { x: 0, y: 0, w: 1000, h: 800 };
        set.snap(&tid("a"), crate::layout::SnapEdge::Left, work, root());
        let snapped = set.floating_rect(&tid("a")).unwrap();

        assert!(set.move_window_to(&tid("a"), 1));
        // Gone from source, focus cleared there.
        assert!(!set.contains_active(&tid("a")));
        // Present on the target with identical rect + state + restore.
        set.switch_to(1);
        assert_eq!(set.floating_rect(&tid("a")), Some(snapped));
        assert_eq!(
            set.state_of(&tid("a")),
            WindowState::Snapped(crate::layout::SnapEdge::Left, crate::layout::SnapFraction::Half)
        );
        assert_eq!(set.focused(), Some(&tid("a")));
        // Restoring returns the pre-snap rect (restore rect survived the move).
        set.restore(&tid("a"), work, root());
        assert_eq!(set.floating_rect(&tid("a")), Some(rect));
    }

    #[test]
    fn move_window_is_noop_for_current_or_unknown() {
        let mut set = WorkspaceSet::new(2);
        set.insert(tid("a"), root());
        assert!(!set.move_window_to(&tid("a"), 0)); // same workspace
        assert!(!set.move_window_to(&tid("ghost"), 1)); // unknown
        assert!(!set.move_window_to(&tid("a"), 9)); // out of range
        assert!(set.move_window_to(&tid("a"), 1));
    }

    #[test]
    fn minimized_window_on_inactive_workspace_is_locatable() {
        // Regression: Mod+Shift+M (restore_last) must find a window minimized
        // on another workspace via workspace_of, because is_minimized derefs
        // to the ACTIVE workspace only and would report false for it.
        let mut set = WorkspaceSet::new(2);
        set.insert(tid("a"), root());
        let work = root();
        set.minimize(&tid("a"), work, root());
        assert!(set.is_minimized(&tid("a"))); // active (0) sees it minimized
        set.switch_to(1);
        // From the active (empty) workspace 1, the deref'd is_minimized is
        // false, but the window is still located on workspace 0 and present.
        assert!(!set.is_minimized(&tid("a")));
        assert_eq!(set.workspace_of(&tid("a")), Some(0));
        assert!(set.contains(&tid("a")));
    }

    #[test]
    fn set_count_grows_and_refuses_to_drop_nonempty_or_active() {
        let mut set = WorkspaceSet::new(2);
        set.set_count(4);
        assert_eq!(set.count(), 4);
        // Put a window on workspace 3, then try to shrink to 2 — blocked at 3.
        set.switch_to(3);
        set.insert(tid("z"), root());
        set.switch_to(0);
        set.set_count(2);
        assert_eq!(set.count(), 4); // cannot drop the non-empty workspace 3
        // Remove it, then shrink succeeds.
        set.remove(&tid("z"));
        set.set_count(2);
        assert_eq!(set.count(), 2);
    }

    #[test]
    fn set_gaps_applies_to_all_workspaces() {
        let mut set = WorkspaceSet::new(2);
        set.set_gaps(10, 15);
        set.set_count(3); // new workspace inherits gaps
        // Tiled layout on the new workspace reflects the gaps.
        set.switch_to(2);
        set.insert(tid("a"), root());
        set.toggle_float(&tid("a")); // → tiled
        set.insert(tid("b"), root());
        set.toggle_float(&tid("b"));
        let placements = set.arrange(root());
        // Outer gap 15 means the first tile starts inset, not at x=0.
        assert_eq!(placements[0].rect.x, 15);
    }

    // Test-only helper: is `id` in the *active* workspace?
    #[test]
    fn a_window_moves_with_its_dialog() {
        let mut set = WorkspaceSet::new(2);
        let screen = root();
        set.insert(tid("p"), screen);
        set.insert(tid("d"), screen);
        assert!(set.set_transient(&tid("d"), &tid("p")));
        // Moving the dialog (the focused window) takes its window too.
        assert!(set.move_window_to(&tid("d"), 1));
        assert_eq!(set.workspace_of(&tid("p")), Some(1));
        assert_eq!(set.workspace_of(&tid("d")), Some(1));
        let target = set.workspace(1).unwrap();
        assert_eq!(target.transient_parent(&tid("d")), Some(&tid("p")));
        assert_eq!(target.focused(), Some(&tid("d")));
    }

    impl WorkspaceSet {
        fn contains_active(&self, id: &TileId) -> bool {
            self.workspaces[self.active].contains(id)
        }
    }
}
