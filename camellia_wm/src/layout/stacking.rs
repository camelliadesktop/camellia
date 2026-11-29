// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Stacking-order model (ROADMAP A7): the layer bands that give a
//! floating-first desktop a deterministic z-order.
//!
//! Windows and shell surfaces are partitioned into a small stack of bands,
//! ordered bottom-to-top:
//!
//! ```text
//! Background  <  Bottom  <  App  <  Top  <  Overlay
//! ```
//!
//! App windows (floating and tiled) live in [`Layer::App`]; the four
//! remaining bands are the wlr-layer-shell analog reserved for shell
//! surfaces (SHELL_ARCHITECTURE.md §3b/§3d), which Epic E slots in later.
//! The load-bearing property is that a `Top`/`Overlay` surface always
//! renders above every App window and a `Background`/`Bottom` surface
//! always below it, *regardless of raise* — raise only reorders within a
//! band ([`super::workspace::Workspace::arrange`] sorts by [`Layer::rank`]
//! first, intra-band z second).
//!
//! Like the rest of the layout engine this module is intentionally
//! Fuchsia-free and unit-tested off-device.

#![allow(dead_code)]

/// The stacking band a window or shell surface belongs to. Ordered
/// bottom-to-top by [`Layer::rank`]; a higher rank is closer to the viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Layer {
    /// Wallpaper / desktop background shell surface (below everything).
    Background,
    /// Below app windows but above the background (e.g. a bottom dock).
    Bottom,
    /// Ordinary application windows. The default; app windows never leave
    /// this band, so raise-on-focus is confined here.
    #[default]
    App,
    /// Above app windows (e.g. a top panel).
    Top,
    /// Above everything (e.g. a launcher/notification overlay).
    Overlay,
}

impl Layer {
    /// The band's position in the bottom-to-top stack (`0` = furthest from
    /// the viewer). This is the single source of truth for band ordering;
    /// `arrange` sorts by it before intra-band z.
    pub fn rank(self) -> u8 {
        match self {
            Layer::Background => 0,
            Layer::Bottom => 1,
            Layer::App => 2,
            Layer::Top => 3,
            Layer::Overlay => 4,
        }
    }

    /// G5: whether a surface in this band draws over the app windows -- and
    /// so is consulted *before* them by the pointer hit test -- or under
    /// them. `App` itself answers `false`: a window is not above the windows.
    pub fn is_above_windows(self) -> bool {
        self.rank() > Layer::App.rank()
    }

    /// Parse a wlr-layer-shell-style band name (case-insensitive) for the
    /// future E1 shell-surface registration path. `App` is intentionally
    /// not parseable — it is the default for windows, not a shell band a
    /// surface would request. Unknown values yield `None` (ignored).
    pub fn parse(value: &str) -> Option<Layer> {
        match value.trim().to_ascii_lowercase().as_str() {
            "background" => Some(Layer::Background),
            "bottom" => Some(Layer::Bottom),
            "top" => Some(Layer::Top),
            "overlay" => Some(Layer::Overlay),
            _ => None,
        }
    }

    /// E6: the configuration's name for it (what [`Layer::parse`] reads).
    /// `App` has none: it is the windows' band, never requestable.
    pub fn name(self) -> &'static str {
        match self {
            Layer::Background => "background",
            Layer::Bottom => "bottom",
            Layer::App => "app",
            Layer::Top => "top",
            Layer::Overlay => "overlay",
        }
    }
}

// --- tests -------------------------------------------------------------

/// Reorder `order` so that `raised` sits immediately **after** `over`, moving
/// nothing else.
///
/// D2e: while two tiled windows swap cells they cross each other, and the one
/// the user is carrying must be the one in front. Z-order in this WM is the
/// child order `viewport.rs::layout_tiles` attaches, so "in front" is "later in
/// the list".
///
/// **It is deliberately a *relative* raise, not "move to the end".** The order
/// this operates on is sorted by [`Layer::rank`] first, so appending an App
/// window would put it above a floating window and — once Epic E lands — above
/// a `Top` or `Overlay` shell surface, breaking the one property the bands
/// exist to guarantee. Moving `raised` to just after `over` changes the
/// relative order of exactly that pair and of no other, whatever bands are
/// present, which is asserted by a property test.
///
/// A no-op when either id is absent (a swap partner can be dismissed between
/// the keypress and the layout), when they are equal, or when `raised` already
/// follows `over`.
pub fn raise_over<T: PartialEq + Clone>(order: &mut Vec<T>, raised: &T, over: &T) {
    if raised == over {
        return;
    }
    let (Some(from), Some(to)) =
        (order.iter().position(|x| x == raised), order.iter().position(|x| x == over))
    else {
        return;
    };
    if from > to {
        return;
    }
    // Removing `raised` shifts `over` down by one, so the insertion point is
    // `to` rather than `to + 1`.
    let item = order.remove(from);
    order.insert(to, item);
}

/// D2c: hold a previously observed bottom-to-top order over a fresh one.
///
/// **A transition must not change a window's z.** The global tiling toggle
/// re-derives the whole stacking order — leaving floating mode restores the
/// floating stack, entering it adopts the BSP tree's leaf order — and
/// `layout_tiles` applied that on the animation's *first* frame, so occluded
/// windows jumped forward and only then travelled to their new rects. Pinning
/// the old order for the duration means the animation starts from the scene the
/// user was looking at, and the new order takes effect when the windows have
/// finished moving (by which time, in tiling mode, nothing overlaps).
///
/// `pin` maps a window to the slot it held in the previous layout. Windows it
/// does not name keep their relative order and sort **after** the pinned ones —
/// they are new, and had no place in the old scene to be held at. The sort is
/// stable, so within either group nothing moves.
///
/// An empty `pin` is a no-op, which is what makes this safe to call
/// unconditionally.
pub fn apply_z_pin<T: std::hash::Hash + Eq>(
    order: &mut [T],
    pin: &std::collections::HashMap<T, usize>,
) {
    if pin.is_empty() {
        return;
    }
    order.sort_by_key(|id| pin.get(id).copied().unwrap_or(usize::MAX));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_order_bottom_to_top() {
        assert!(Layer::Background.rank() < Layer::Bottom.rank());
        assert!(Layer::Bottom.rank() < Layer::App.rank());
        assert!(Layer::App.rank() < Layer::Top.rank());
        assert!(Layer::Top.rank() < Layer::Overlay.rank());
    }

    #[test]
    fn default_layer_is_app() {
        assert_eq!(Layer::default(), Layer::App);
    }

    #[test]
    fn ord_matches_rank() {
        // The derived Ord follows declaration order, which must agree with
        // rank() so either can be used to sort bands.
        let mut bands =
            vec![Layer::Overlay, Layer::App, Layer::Background, Layer::Top, Layer::Bottom];
        bands.sort();
        assert_eq!(
            bands,
            vec![Layer::Background, Layer::Bottom, Layer::App, Layer::Top, Layer::Overlay]
        );
    }

    #[test]
    fn parse_accepts_shell_bands_case_insensitively() {
        assert_eq!(Layer::parse("background"), Some(Layer::Background));
        assert_eq!(Layer::parse("Bottom"), Some(Layer::Bottom));
        assert_eq!(Layer::parse("  TOP "), Some(Layer::Top));
        assert_eq!(Layer::parse("overlay"), Some(Layer::Overlay));
    }

    #[test]
    fn parse_rejects_app_and_unknown() {
        // `App` is the window default, not a requestable shell band.
        assert_eq!(Layer::parse("app"), None);
        assert_eq!(Layer::parse("garbage"), None);
        assert_eq!(Layer::parse(""), None);
    }

    // --- D2e: `raise_over` ---------------------------------------------

    /// §7.1 — the whole contract, over every arrangement of a small order:
    /// `raised` ends up after `over`, and **the relative order of every other
    /// pair is unchanged**. That second half is what protects the bands: an
    /// implementation that moved `raised` to the end would satisfy the first
    /// half and fail this.
    #[test]
    fn raise_over_puts_one_after_the_other_and_moves_nothing_else() {
        let base = vec!["a", "b", "c", "d", "e"];
        for i in 0..base.len() {
            for j in 0..base.len() {
                if i == j {
                    continue;
                }
                let mut order = base.clone();
                let (raised, over) = (base[i], base[j]);
                raise_over(&mut order, &raised, &over);

                // The set is preserved.
                let mut sorted = order.clone();
                sorted.sort();
                let mut expect = base.clone();
                expect.sort();
                assert_eq!(sorted, expect, "raise_over lost or duplicated an element");

                // The requirement.
                let pr = order.iter().position(|x| *x == raised).unwrap();
                let po = order.iter().position(|x| *x == over).unwrap();
                assert!(pr > po, "{raised} not raised over {over}: {order:?}");

                // And nothing else moved relative to anything else.
                for x in &base {
                    for y in &base {
                        if *x == raised || *y == raised || x == y {
                            continue;
                        }
                        let bx = base.iter().position(|b| b == x).unwrap();
                        let by = base.iter().position(|b| b == y).unwrap();
                        let ox = order.iter().position(|o| o == x).unwrap();
                        let oy = order.iter().position(|o| o == y).unwrap();
                        assert_eq!(
                            bx < by,
                            ox < oy,
                            "{x}/{y} order changed by raising {raised} over {over}: {order:?}"
                        );
                    }
                }
            }
        }
    }

    /// §7.2 — the no-ops. The absent case is the one that matters in practice:
    /// a swap partner can be dismissed between the keypress and the layout.
    #[test]
    fn raise_over_is_a_no_op_when_it_has_nothing_to_do() {
        let base = vec!["a", "b", "c"];

        // Already above.
        let mut order = base.clone();
        raise_over(&mut order, &"c", &"a");
        assert_eq!(order, base);

        // Same element.
        let mut order = base.clone();
        raise_over(&mut order, &"b", &"b");
        assert_eq!(order, base);

        // Either id absent.
        let mut order = base.clone();
        raise_over(&mut order, &"z", &"a");
        assert_eq!(order, base);
        let mut order = base.clone();
        raise_over(&mut order, &"a", &"z");
        assert_eq!(order, base);

        // An empty order.
        let mut order: Vec<&str> = Vec::new();
        raise_over(&mut order, &"a", &"b");
        assert!(order.is_empty());
    }

    /// §7.3 — **the A7 guarantee**, stated directly. Whatever two App windows
    /// do to each other, neither can end up above a `Top`-band surface.
    #[test]
    fn raise_over_cannot_lift_an_app_window_past_a_shell_band() {
        // Bottom-to-top, as `layout_tiles` attaches: two App windows, then a
        // panel in the Top band.
        let banded = vec![("app_a", Layer::App), ("app_b", Layer::App), ("panel", Layer::Top)];
        for (raised, over) in [("app_a", "app_b"), ("app_b", "app_a")] {
            let mut order: Vec<&str> = banded.iter().map(|(id, _)| *id).collect();
            raise_over(&mut order, &raised, &over);
            let panel = order.iter().position(|x| *x == "panel").unwrap();
            for (id, layer) in &banded {
                if *layer == Layer::App {
                    let at = order.iter().position(|x| x == id).unwrap();
                    assert!(at < panel, "{id} rose above the Top band: {order:?}");
                }
            }
        }
    }
}

#[cfg(test)]
mod z_pin_tests {
    use super::*;
    use std::collections::HashMap;

    fn pin(pairs: &[(&str, usize)]) -> HashMap<String, usize> {
        pairs.iter().map(|(n, z)| (n.to_string(), *z)).collect()
    }

    fn order(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn an_empty_pin_changes_nothing() {
        let mut o = order(&["a", "b", "c"]);
        apply_z_pin(&mut o, &HashMap::new());
        assert_eq!(o, order(&["a", "b", "c"]));
    }

    #[test]
    fn the_pinned_order_wins_over_the_layouts_own() {
        // The layout wants c, a, b (a BSP leaf order, say); the user was
        // looking at a, b, c.
        let mut o = order(&["c", "a", "b"]);
        apply_z_pin(&mut o, &pin(&[("a", 0), ("b", 1), ("c", 2)]));
        assert_eq!(o, order(&["a", "b", "c"]));
    }

    #[test]
    fn an_unpinned_window_sorts_last_and_keeps_its_relative_order() {
        // Two windows opened since the pin was taken: they had no place in the
        // old scene, so they go on top, in the order the layout gave them.
        let mut o = order(&["new2", "b", "new1", "a"]);
        apply_z_pin(&mut o, &pin(&[("a", 0), ("b", 1)]));
        assert_eq!(o, order(&["a", "b", "new2", "new1"]));
    }

    #[test]
    fn a_pin_naming_a_closed_window_is_harmless() {
        let mut o = order(&["b", "a"]);
        apply_z_pin(&mut o, &pin(&[("a", 0), ("gone", 1), ("b", 2)]));
        assert_eq!(o, order(&["a", "b"]));
    }
    #[test]
    fn above_windows_is_the_top_two_bands() {
        assert!(!Layer::Background.is_above_windows());
        assert!(!Layer::Bottom.is_above_windows());
        assert!(!Layer::App.is_above_windows());
        assert!(Layer::Top.is_above_windows());
        assert!(Layer::Overlay.is_above_windows());
    }
}
