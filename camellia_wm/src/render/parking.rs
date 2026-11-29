// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B12a -- which window frames should be attached to the scene graph.
//!
//! Parking a window used to mean translating it off-screen, which keeps its
//! subtree in Scenic's **global topology** and so keeps its client's
//! `ParentViewportStatus` at `CONNECTED_TO_DISPLAY` (`link_system.cc:216-229`
//! computes the status as exactly that reachability). A client therefore could
//! not tell it was hidden, and kept rasterizing and presenting at full rate.
//! Cutting the frame's edge to `viewports_transform` is the only lever Flatland
//! offers that changes the answer.
//!
//! The whole of the decision is here, and it is pure, because two things make
//! it easy to get subtly wrong on a live desktop:
//!
//! - **The two sets are not complements.** A window is *attached* if the layout
//!   is placing it or a park-deferring transition is keeping it on screen; it is
//!   *detached* if it is not on screen at all, which additionally excludes a
//!   window fading out on close. A window in neither set -- a **minimized**
//!   window being closed, which `defers_teardown` while having nothing on
//!   screen -- keeps the attachment it has. Attaching it would reconnect a
//!   client for the length of an animation nobody can see.
//! - **A `RemoveChild` naming a child that is not attached closes the entire
//!   Flatland session** (D5 SS9.1 paid for that once). So the plan must never
//!   propose a detach for a frame that has no edge, and the caller relies on
//!   every window in the z-order reorder's list being attached before the
//!   reorder runs -- which holds because that list *is* the attach set.
//!
//! Design: [documentation/b12a_parked_window_detach.md](../../../../documentation/b12a_parked_window_detach.md).

use std::collections::HashSet;

use crate::layout::TileId;

/// The edges to cut and to make this frame.
///
/// Disjoint by construction: the attach set is a subset of the on-screen set,
/// and a detach is proposed only for frames outside the on-screen set.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AttachmentPlan {
    pub attach: Vec<TileId>,
    pub detach: Vec<TileId>,
}

/// Decide each frame's attachment.
///
/// `frames` is every window frame that exists, with whether it currently has an
/// edge. `attach_set` is the layout's placements plus every park-deferring
/// transition -- exactly the z-order reorder's list. `on_screen` is that plus
/// the teardown-deferring transitions. `awaiting_layout` is every window that
/// has not entered the layout yet (its view has not resolved, or it has no
/// size): it is **always attached**, parked off-screen by translation alone,
/// because Flatland links a viewport only once it is reachable from the root,
/// so a detached one never resolves and the window would wait forever (the
/// 2026-10-23 Settings-window defect). `enabled` is `[layout] detach_parked`;
/// with it off nothing is ever detached and everything is attached, which is
/// the pre-B12a behaviour exactly (parking is then the off-screen translation
/// alone).
pub fn attachment_plan<I>(
    frames: I,
    attach_set: &HashSet<TileId>,
    on_screen: &HashSet<TileId>,
    awaiting_layout: &HashSet<TileId>,
    enabled: bool,
) -> AttachmentPlan
where
    I: IntoIterator<Item = (TileId, bool)>,
{
    let mut plan = AttachmentPlan::default();
    for (id, attached) in frames {
        if !enabled {
            if !attached {
                plan.attach.push(id);
            }
            continue;
        }
        if attach_set.contains(&id) || awaiting_layout.contains(&id) {
            if !attached {
                plan.attach.push(id);
            }
        } else if !on_screen.contains(&id) && attached {
            plan.detach.push(id);
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> HashSet<TileId> {
        names.iter().map(|n| TileId(n.to_string())).collect()
    }

    fn frames(spec: &[(&str, bool)]) -> Vec<(TileId, bool)> {
        spec.iter().map(|(n, a)| (TileId(n.to_string()), *a)).collect()
    }

    fn names(v: &[TileId]) -> Vec<&str> {
        v.iter().map(|t| t.0.as_str()).collect()
    }

    #[test]
    fn a_minimized_window_is_detached_once_its_animation_ends() {
        // Mid-animation: the window has left `placements` but a `Minimizing`
        // transition defers the park, so it is in both sets and stays attached.
        let plan = attachment_plan(
            frames(&[("a", true), ("b", true)]),
            &ids(&["a", "b"]),
            &ids(&["a", "b"]),
            &ids(&[]),
            true,
        );
        assert_eq!(plan, AttachmentPlan::default());

        // Animation complete: `b` is in neither set.
        let plan = attachment_plan(
            frames(&[("a", true), ("b", true)]),
            &ids(&["a"]),
            &ids(&["a"]),
            &ids(&[]),
            true,
        );
        assert_eq!(names(&plan.detach), vec!["b"]);
        assert!(plan.attach.is_empty());
    }

    #[test]
    fn restoring_a_minimized_window_attaches_it() {
        let plan = attachment_plan(
            frames(&[("a", true), ("b", false)]),
            &ids(&["a", "b"]),
            &ids(&["a", "b"]),
            &ids(&[]),
            true,
        );
        assert_eq!(names(&plan.attach), vec!["b"]);
        assert!(plan.detach.is_empty());
    }

    #[test]
    fn a_workspace_switch_swaps_the_two_sets_in_both_directions() {
        // Workspace 1 -> 2, mid-swipe: the leavers have `WorkspaceLeave`, which
        // defers the park, so both halves are attached at once. That is the
        // whole reason D5 needed no change.
        let plan = attachment_plan(
            frames(&[("a", true), ("b", true), ("c", false), ("d", false)]),
            &ids(&["a", "b", "c", "d"]),
            &ids(&["a", "b", "c", "d"]),
            &ids(&[]),
            true,
        );
        assert_eq!(names(&plan.attach), vec!["c", "d"]);
        assert!(plan.detach.is_empty());

        // The swipe finished: only workspace 2 is placed.
        let plan = attachment_plan(
            frames(&[("a", true), ("b", true), ("c", true), ("d", true)]),
            &ids(&["c", "d"]),
            &ids(&["c", "d"]),
            &ids(&[]),
            true,
        );
        assert_eq!(names(&plan.detach), vec!["a", "b"]);

        // ...and back again.
        let plan = attachment_plan(
            frames(&[("a", false), ("b", false), ("c", true), ("d", true)]),
            &ids(&["a", "b", "c", "d"]),
            &ids(&["a", "b", "c", "d"]),
            &ids(&[]),
            true,
        );
        assert_eq!(names(&plan.attach), vec!["a", "b"]);
        assert!(plan.detach.is_empty());
    }

    #[test]
    fn closing_a_parked_window_does_not_reconnect_it() {
        // `b` is minimized (detached) and now closing: `Closing` defers the
        // *teardown*, so it is in `on_screen` but not in the attach set. It must
        // be left alone -- neither attached (its client would wake for an
        // invisible fade) nor detached (there is no edge to cut).
        let plan = attachment_plan(
            frames(&[("a", true), ("b", false)]),
            &ids(&["a"]),
            &ids(&["a", "b"]),
            &ids(&[]),
            true,
        );
        assert_eq!(plan, AttachmentPlan::default());
    }

    #[test]
    fn closing_a_visible_window_keeps_it_attached_for_its_fade() {
        let plan = attachment_plan(
            frames(&[("a", true), ("b", true)]),
            &ids(&["a"]),
            &ids(&["a", "b"]),
            &ids(&[]),
            true,
        );
        assert_eq!(plan, AttachmentPlan::default());
    }

    #[test]
    fn a_window_awaiting_its_first_layout_stays_attached() {
        // The 2026-10-23 defect: Settings opened from the launcher, whose
        // hiding ran a layout pass while the new window's view had not
        // resolved. It was in neither set, so it was detached -- and a detached
        // viewport never links, so its view never resolved, so it never entered
        // the layout. Forever.
        let without = attachment_plan(
            frames(&[("a", true), ("new", true)]),
            &ids(&["a"]),
            &ids(&["a"]),
            &ids(&[]),
            true,
        );
        assert_eq!(names(&without.detach), vec!["new"], "the defect, stated");
        let with = attachment_plan(
            frames(&[("a", true), ("new", true)]),
            &ids(&["a"]),
            &ids(&["a"]),
            &ids(&["new"]),
            true,
        );
        assert_eq!(with, AttachmentPlan::default());
        // And one that was detached before the fix is re-attached.
        let healed = attachment_plan(
            frames(&[("a", true), ("new", false)]),
            &ids(&["a"]),
            &ids(&["a"]),
            &ids(&["new"]),
            true,
        );
        assert_eq!(names(&healed.attach), vec!["new"]);
    }

    #[test]
    fn the_config_flag_off_attaches_everything_and_detaches_nothing() {
        let plan = attachment_plan(
            frames(&[("a", true), ("b", false), ("c", false)]),
            &ids(&["a"]),
            &ids(&["a"]),
            &ids(&[]),
            false,
        );
        assert_eq!(names(&plan.attach), vec!["b", "c"]);
        assert!(plan.detach.is_empty());
    }

    #[test]
    fn the_two_lists_are_always_disjoint_and_the_result_is_the_attach_set() {
        // A deterministic sweep over every (in attach set, in on-screen set,
        // currently attached) combination, applied to a live attachment map.
        // Two invariants: no id is in both lists, and after applying the plan
        // every window in the attach set is attached.
        let all = ["a", "b", "c", "d", "e", "f", "g", "h"];
        for mask in 0u32..(1 << 8) {
            let attached: Vec<(TileId, bool)> = all
                .iter()
                .enumerate()
                .map(|(i, n)| (TileId(n.to_string()), mask >> i & 1 == 1))
                .collect();
            for sel in 0u32..(1 << 8) {
                let attach_set: HashSet<TileId> = all
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| sel >> i & 1 == 1)
                    .map(|(_, n)| TileId(n.to_string()))
                    .collect();
                // `on_screen` is a superset of the attach set; give it two more
                // members so the teardown-deferring case is exercised too.
                let mut on_screen = attach_set.clone();
                on_screen.insert(TileId("a".to_string()));
                on_screen.insert(TileId("h".to_string()));

                let plan =
                    attachment_plan(attached.clone(), &attach_set, &on_screen, &ids(&[]), true);
                for id in &plan.attach {
                    assert!(!plan.detach.contains(id), "{id:?} in both lists");
                }
                let mut state: std::collections::HashMap<TileId, bool> =
                    attached.iter().cloned().collect();
                for id in &plan.attach {
                    state.insert(id.clone(), true);
                }
                for id in &plan.detach {
                    state.insert(id.clone(), false);
                }
                for id in &attach_set {
                    assert!(state[id], "{id:?} in the attach set but not attached");
                }
                for (id, on) in &state {
                    if !on_screen.contains(id) {
                        assert!(!on, "{id:?} is off screen but still attached");
                    }
                }
            }
        }
    }
}
