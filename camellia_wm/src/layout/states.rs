// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Window-state model (ROADMAP A6): the pure geometry + state machine for
//! minimize / maximize / fullscreen / restore and Win11-style edge-snap.
//!
//! These are all floating-first WM constructs — Fuchsia has no platform
//! primitive for any of them (SHELL_ARCHITECTURE.md §3g). This module is
//! intentionally Fuchsia-free so every transition and every computed rect
//! is unit-tested off-device; [`super::workspace::Workspace`] owns the
//! per-window state maps and drives it, and `wm.rs` applies the resulting
//! rects (and the minimize hide) to Flatland.

#![allow(dead_code)]

use super::tiling::Rect;

/// Which screen edge an edge-snap pins the window to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapEdge {
    Left,
    Right,
    Top,
    Bottom,
}

/// The fraction of the work area an edge-snap occupies. Repeatedly
/// snapping to the same edge cycles half → third → two-thirds (so a bare
/// `Mod+arrow` gives a half and `Mod+arrow`-again — the roadmap's
/// "double-arrow" — gives a third), matching Win11's FancyZones feel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SnapFraction {
    Half,
    Third,
    TwoThirds,
}

impl SnapFraction {
    /// The next fraction in the cycle when the user snaps the same
    /// direction again.
    pub fn next(self) -> Self {
        match self {
            SnapFraction::Half => SnapFraction::Third,
            SnapFraction::Third => SnapFraction::TwoThirds,
            SnapFraction::TwoThirds => SnapFraction::Half,
        }
    }

    /// The portion of `total` this fraction spans. `TwoThirds` is defined
    /// as `total - total/3` so that a Left/Third and a Right/TwoThirds
    /// (or vice-versa) tile the work area exactly with no seam or overlap.
    fn span(self, total: u32) -> u32 {
        match self {
            SnapFraction::Half => total / 2,
            SnapFraction::Third => total / 3,
            SnapFraction::TwoThirds => total - total / 3,
        }
    }
}

/// The state of a single window. `Normal` is the default free-floating
/// state; the rest override the window's on-screen rect (and, for
/// `Minimized`, hide it entirely).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowState {
    Normal,
    Minimized,
    Maximized,
    Fullscreen,
    Snapped(SnapEdge, SnapFraction),
}

impl Default for WindowState {
    fn default() -> Self {
        WindowState::Normal
    }
}

impl WindowState {
    /// Whether this state overrides the window's geometry (everything but
    /// `Normal`). `Minimized` counts — its restore rect must be preserved.
    pub fn is_managed(self) -> bool {
        !matches!(self, WindowState::Normal)
    }

    pub fn is_minimized(self) -> bool {
        matches!(self, WindowState::Minimized)
    }
}

/// The rect a maximized window occupies: the entire work area (screen
/// minus struts). `work_area` is `wm.rs`'s `root_rect()`.
pub fn maximized_rect(work_area: Rect) -> Rect {
    work_area
}

/// The rect a fullscreen window occupies: the entire display, ignoring
/// struts. `display` is the raw logical screen size.
pub fn fullscreen_rect(display: Rect) -> Rect {
    display
}

/// The rect an edge-snapped window occupies within `work_area`.
pub fn snap_rect(work_area: Rect, edge: SnapEdge, fraction: SnapFraction) -> Rect {
    match edge {
        SnapEdge::Left => {
            let w = fraction.span(work_area.w).max(1);
            Rect { x: work_area.x, y: work_area.y, w, h: work_area.h }
        }
        SnapEdge::Right => {
            let w = fraction.span(work_area.w).max(1);
            Rect {
                x: work_area.x + work_area.w as i32 - w as i32,
                y: work_area.y,
                w,
                h: work_area.h,
            }
        }
        SnapEdge::Top => {
            let h = fraction.span(work_area.h).max(1);
            Rect { x: work_area.x, y: work_area.y, w: work_area.w, h }
        }
        SnapEdge::Bottom => {
            let h = fraction.span(work_area.h).max(1);
            Rect {
                x: work_area.x,
                y: work_area.y + work_area.h as i32 - h as i32,
                w: work_area.w,
                h,
            }
        }
    }
}

/// Parse a `camellia:window_state` annotation value into an initial state.
/// Only the app-suggestible states are accepted; unknown values yield
/// `None` (ignored).
pub fn parse_initial_state(value: &str) -> Option<WindowState> {
    match value.trim().to_ascii_lowercase().as_str() {
        "maximized" | "maximize" => Some(WindowState::Maximized),
        "fullscreen" => Some(WindowState::Fullscreen),
        _ => None,
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect { x: 0, y: 0, w: 1200, h: 900 }
    }

    #[test]
    fn fraction_cycles_half_third_twothirds() {
        assert_eq!(SnapFraction::Half.next(), SnapFraction::Third);
        assert_eq!(SnapFraction::Third.next(), SnapFraction::TwoThirds);
        assert_eq!(SnapFraction::TwoThirds.next(), SnapFraction::Half);
    }

    #[test]
    fn left_half_and_right_half_fill_the_area() {
        let l = snap_rect(area(), SnapEdge::Left, SnapFraction::Half);
        let r = snap_rect(area(), SnapEdge::Right, SnapFraction::Half);
        assert_eq!(l, Rect { x: 0, y: 0, w: 600, h: 900 });
        assert_eq!(r, Rect { x: 600, y: 0, w: 600, h: 900 });
        // Contiguous, no overlap.
        assert_eq!(l.x + l.w as i32, r.x);
    }

    #[test]
    fn left_third_and_right_twothirds_tile_exactly() {
        let l = snap_rect(area(), SnapEdge::Left, SnapFraction::Third);
        let r = snap_rect(area(), SnapEdge::Right, SnapFraction::TwoThirds);
        // 1200/3 = 400; two-thirds = 1200 - 400 = 800.
        assert_eq!(l, Rect { x: 0, y: 0, w: 400, h: 900 });
        assert_eq!(r, Rect { x: 400, y: 0, w: 800, h: 900 });
        assert_eq!(l.x + l.w as i32, r.x);
        assert_eq!(r.x + r.w as i32, area().w as i32);
    }

    #[test]
    fn right_snap_is_pinned_to_the_right_edge() {
        let r = snap_rect(area(), SnapEdge::Right, SnapFraction::Third);
        assert_eq!(r.x + r.w as i32, area().w as i32);
        assert_eq!(r.w, 400);
    }

    #[test]
    fn snap_respects_work_area_origin() {
        // Work area offset by struts (top=40, left=20).
        let wa = Rect { x: 20, y: 40, w: 1000, h: 700 };
        let l = snap_rect(wa, SnapEdge::Left, SnapFraction::Half);
        assert_eq!(l, Rect { x: 20, y: 40, w: 500, h: 700 });
        let bottom = snap_rect(wa, SnapEdge::Bottom, SnapFraction::Half);
        assert_eq!(bottom, Rect { x: 20, y: 40 + 350, w: 1000, h: 350 });
    }

    #[test]
    fn maximize_is_work_area_fullscreen_is_display() {
        let wa = Rect { x: 0, y: 40, w: 1200, h: 860 };
        let disp = Rect { x: 0, y: 0, w: 1200, h: 900 };
        assert_eq!(maximized_rect(wa), wa);
        assert_eq!(fullscreen_rect(disp), disp);
    }

    #[test]
    fn managed_and_minimized_predicates() {
        assert!(!WindowState::Normal.is_managed());
        assert!(WindowState::Maximized.is_managed());
        assert!(WindowState::Minimized.is_managed());
        assert!(WindowState::Minimized.is_minimized());
        assert!(!WindowState::Maximized.is_minimized());
    }

    #[test]
    fn parse_initial_state_accepts_known_values_only() {
        assert_eq!(parse_initial_state("maximized"), Some(WindowState::Maximized));
        assert_eq!(parse_initial_state("Fullscreen"), Some(WindowState::Fullscreen));
        assert_eq!(parse_initial_state("minimized"), None);
        assert_eq!(parse_initial_state("garbage"), None);
    }
}
