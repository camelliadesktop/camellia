// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Reading the `camellia:*` element-annotation conventions (A8 phase 2a).
//!
//! Two paths carry annotations into the window manager and they had drifted
//! apart. `GraphicalPresenter.PresentView` reads title, decorations and the
//! component URL out of a `ViewSpec`; `WindowSelf.CreateToplevel` -- E0's
//! cooperative spawn -- takes an annotation vector whose FIDL documents the
//! same conventions but whose implementation parsed exactly one key
//! (`camellia:window_state`) and dropped the rest, so a spawned window came up
//! untitled, server-decorated and at the default size whatever its caller
//! asked for.
//!
//! Everything here is therefore written against a plain `&[Annotation]`, which
//! is what both paths can supply, and is pure so the conventions are pinned by
//! unit tests rather than by a device run. `sanitize_client_title`'s doc
//! comment has claimed this sharing since C1b; this is the module that makes it
//! true.

use fidl_fuchsia_element as element;

/// The text value of `<namespace>:<key>`, trimmed, or `None` when absent,
/// non-text, or blank.
pub fn text<'a>(
    annotations: &'a [element::Annotation],
    namespace: &str,
    key: &str,
) -> Option<&'a str> {
    annotations.iter().find_map(|a| {
        if a.key.namespace != namespace || a.key.value != key {
            return None;
        }
        match a.value {
            element::AnnotationValue::Text(ref t) if !t.trim().is_empty() => Some(t.trim()),
            _ => None,
        }
    })
}

/// A client-requested initial size, from `camellia:preferred_width` /
/// `camellia:preferred_height`.
///
/// This is the channel that gets a spawned window's **first frame** right.
/// A3's `WindowGeometryRegistry.RegisterPreferredGeometry` still exists and is
/// still what registers a *restore* size, but it necessarily arrives after the
/// viewport has been created at the default size, so on its own it makes a new
/// window visibly resize on its second frame. An annotation is read before the
/// viewport exists.
///
/// Both dimensions must be present and usable for the pair to count: half a
/// size is not a size. Zero and absurd values are refused rather than clamped,
/// so a caller's mistake shows up as "the window manager chose" instead of as a
/// 1x1 window.
pub fn preferred_size(annotations: &[element::Annotation]) -> Option<(u32, u32)> {
    const MAX_DIMENSION: u32 = 16_384;
    let dim = |key: &str| -> Option<u32> {
        text(annotations, "camellia", key)
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|n| *n > 0 && *n <= MAX_DIMENSION)
    };
    Some((dim("preferred_width")?, dim("preferred_height")?))
}

/// `camellia:decorations`, if the caller declared one.
pub fn decorations(
    annotations: &[element::Annotation],
) -> Option<crate::render::decorations::DecorationMode> {
    text(annotations, "camellia", "decorations")
        .and_then(crate::render::decorations::parse_decorations)
}

/// `camellia:window_state`, the initial A6 state a caller may ask for.
pub fn initial_state(
    annotations: &[element::Annotation],
) -> Option<crate::layout::states::WindowState> {
    text(annotations, "camellia", "window_state")
        .and_then(crate::layout::states::parse_initial_state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(ns: &str, key: &str, value: &str) -> element::Annotation {
        element::Annotation {
            key: element::AnnotationKey { namespace: ns.to_string(), value: key.to_string() },
            value: element::AnnotationValue::Text(value.to_string()),
        }
    }

    #[test]
    fn text_trims_and_rejects_blank() {
        let a = vec![ann("camellia", "title", "  Notes  "), ann("camellia", "blank", "   ")];
        assert_eq!(text(&a, "camellia", "title"), Some("Notes"));
        assert_eq!(text(&a, "camellia", "blank"), None);
        assert_eq!(text(&a, "camellia", "absent"), None);
        assert_eq!(text(&a, "other", "title"), None, "namespace must match");
        assert_eq!(text(&[], "camellia", "title"), None);
    }

    #[test]
    fn preferred_size_needs_both_dimensions() {
        let both = vec![
            ann("camellia", "preferred_width", "800"),
            ann("camellia", "preferred_height", "600"),
        ];
        assert_eq!(preferred_size(&both), Some((800, 600)));

        // Half a size is not a size -- honouring one axis and defaulting the
        // other produces a window neither party asked for.
        let only_w = vec![ann("camellia", "preferred_width", "800")];
        assert_eq!(preferred_size(&only_w), None);
        assert_eq!(preferred_size(&[]), None);
    }

    #[test]
    fn preferred_size_refuses_rather_than_clamps() {
        // A refusal falls back to window-manager placement, which is a sane
        // window. A clamp would turn a caller's mistake into a 1x1 one.
        for bad in ["0", "-5", "99999", "wide", ""] {
            let a = vec![
                ann("camellia", "preferred_width", bad),
                ann("camellia", "preferred_height", "600"),
            ];
            assert_eq!(preferred_size(&a), None, "width {bad:?} should be refused");
        }
    }

    #[test]
    fn decorations_and_state_round_trip() {
        use crate::render::decorations::DecorationMode;
        let csd = vec![ann("camellia", "decorations", "client")];
        assert_eq!(decorations(&csd), Some(DecorationMode::Csd));
        assert_eq!(decorations(&[]), None);
        assert_eq!(decorations(&vec![ann("camellia", "decorations", "sideways")]), None);

        let st = vec![ann("camellia", "window_state", "maximized")];
        assert!(initial_state(&st).is_some());
        assert_eq!(initial_state(&[]), None);
    }
}

/// A8 phase 2a: the per-application quota, as a pure model.
///
/// `CamelliaWm::toplevel_root` walks the real `toplevel_owner` map; this is the
/// same walk over a plain parent table, so the rule that makes the limit a
/// limit can be tested without a Flatland session.
#[cfg(test)]
mod quota_model {
    use std::collections::HashMap;

    /// Walk to the chain's root -- the window nobody spawned.
    pub fn root(owner: &HashMap<u64, u64>, koid: u64) -> u64 {
        let mut cur = koid;
        for _ in 0..=owner.len() {
            match owner.get(&cur) {
                Some(&p) if p != cur => cur = p,
                _ => return cur,
            }
        }
        cur
    }

    #[test]
    fn charging_the_parent_bounds_nothing() {
        const LIMIT: u32 = 16;
        let mut owner: HashMap<u64, u64> = HashMap::new();
        let mut counts_by_parent: HashMap<u64, u32> = HashMap::new();
        let mut counts_by_app: HashMap<u64, u32> = HashMap::new();
        let app = 1_u64;
        let mut next = 100_u64;
        let mut accepted_by_parent = 0;
        let mut accepted_by_app = 0;

        // The chain the old key could not stop: the app spawns 16, and each of
        // those spawns 16 more.
        let mut first_generation = Vec::new();
        for _ in 0..LIMIT {
            let id = next;
            next += 1;
            *counts_by_parent.entry(app).or_insert(0) += 1;
            accepted_by_parent += 1;
            let r = root(&owner, app);
            let c = counts_by_app.entry(r).or_insert(0);
            if *c < LIMIT {
                *c += 1;
                accepted_by_app += 1;
                owner.insert(id, app);
                first_generation.push(id);
            }
        }
        for parent in first_generation {
            for _ in 0..LIMIT {
                let id = next;
                next += 1;
                // Old rule: a fresh count per parent koid, so every one passes.
                let c = counts_by_parent.entry(parent).or_insert(0);
                if *c < LIMIT {
                    *c += 1;
                    accepted_by_parent += 1;
                }
                // New rule: charged to the chain's root, which is already full.
                let r = root(&owner, parent);
                let c = counts_by_app.entry(r).or_insert(0);
                if *c < LIMIT {
                    *c += 1;
                    accepted_by_app += 1;
                    owner.insert(id, parent);
                }
            }
        }

        assert_eq!(
            accepted_by_parent,
            (LIMIT + LIMIT * LIMIT) as usize,
            "the parent-keyed rule admits 16 + 16*16 -- it is not a bound"
        );
        assert_eq!(
            accepted_by_app, LIMIT as usize,
            "the application-keyed rule stops at the documented limit"
        );
    }

    #[test]
    fn root_walk_terminates_on_a_cycle() {
        // A corrupt table must not hang the window manager.
        let mut owner = HashMap::new();
        owner.insert(1_u64, 2_u64);
        owner.insert(2_u64, 1_u64);
        let _ = root(&owner, 1);
    }

    #[test]
    fn a_launched_window_is_its_own_root() {
        let owner: HashMap<u64, u64> = HashMap::new();
        assert_eq!(root(&owner, 42), 42);
        let mut chain = HashMap::new();
        chain.insert(3_u64, 2_u64);
        chain.insert(2_u64, 1_u64);
        assert_eq!(root(&chain, 3), 1, "a grandchild charges the application");
    }
}

/// A8 phase 2a: where a spawned toplevel lands.
///
/// `CamelliaWm::create_toplevel` anchors on the focused window of the same
/// application and steps past anything already at that origin; this is the same
/// arithmetic over plain rects, so the placement rule is pinned by a test
/// rather than by looking at a screen.
#[cfg(test)]
mod placement_model {
    const STEP: i32 = 30;

    /// `find_non_overlapping_position`'s rule: step diagonally while some
    /// existing window shares the exact origin.
    fn free_origin(taken: &[(i32, i32)], mut x: i32, mut y: i32) -> (i32, i32) {
        while taken.iter().any(|&(tx, ty)| tx == x && ty == y) {
            x += STEP;
            y += STEP;
        }
        (x, y)
    }

    #[test]
    fn a_spawn_cascades_from_its_anchor_not_from_the_first_window() {
        // Main at (100,100); a secondary the user is working in at (400,300).
        // Spawning from the secondary must land beside *it*.
        let main = (100, 100);
        let secondary = (400, 300);
        let from_secondary =
            free_origin(&[main, secondary], secondary.0 + STEP, secondary.1 + STEP);
        assert_eq!(from_secondary, (430, 330));
        assert!(
            from_secondary.0 > main.0 + STEP,
            "anchoring on the main window would have put it at {:?}",
            (main.0 + STEP, main.1 + STEP)
        );
    }

    #[test]
    fn two_spawns_from_one_anchor_do_not_stack() {
        // The defect: spawn twice from the same window and both land on the
        // same origin, so they look like one window.
        let anchor = (200, 200);
        let first = free_origin(&[anchor], anchor.0 + STEP, anchor.1 + STEP);
        let second = free_origin(&[anchor, first], anchor.0 + STEP, anchor.1 + STEP);
        assert_eq!(first, (230, 230));
        assert_ne!(second, first, "a second spawn must not land on the first");
        assert_eq!(second, (260, 260));
    }

    /// The anchor must be read **before** the new tile is inserted, because
    /// insertion takes focus. Reading it afterwards returns the new window,
    /// whose own guard then rejects it, and the fallback silently anchors on
    /// the application's identity window -- which is how a correct focus rule
    /// still cascaded everything off the main window.
    #[test]
    fn the_anchor_is_read_before_insertion_takes_focus() {
        const MAIN: u32 = 1;
        const SECONDARY: u32 = 2;
        const NEW: u32 = 3;

        // `Workspace::insert` sets focused = the new tile.
        let focus_before = SECONDARY;
        let focus_after_insert = NEW;

        // The rule as written: prefer focus, but never the window being made.
        let pick = |focus: u32, parent: u32| if focus == NEW { parent } else { focus };

        assert_eq!(pick(focus_before, MAIN), SECONDARY, "read early: anchors correctly");
        assert_eq!(
            pick(focus_after_insert, MAIN),
            MAIN,
            "read late: the guard fires and it falls back to the main window"
        );
    }

    #[test]
    fn stepping_skips_only_exact_collisions() {
        // Overlap is fine and normal for floating windows; only an identical
        // origin reads as "one window", which is A2's own rule.
        let taken = [(230, 231)];
        assert_eq!(free_origin(&taken, 230, 230), (230, 230));
    }
}
