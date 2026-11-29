// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Click timing: double-click detection, and the drag threshold that keeps a
//! click from being read as the start of a drag.
//!
//! Both are pure, because both are about *time and distance between two
//! events* and nothing else — no Flatland, no model. `wm.rs` supplies the
//! timestamps (monotonic nanoseconds, the same clock the pointer pump stamps
//! samples with) and acts on the answers.

use crate::layout::TileId;

/// Tunables, from `[input]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClickConfig {
    /// Two presses closer together than this are a double-click.
    pub double_click_ms: i64,
    /// ...but only if the second lands within this many pixels of the first.
    /// A press, a drag away, and a press back is two clicks, not a double.
    pub double_click_slop_px: i32,
    /// How far the pointer must travel from a press before it counts as a
    /// drag. Below it, the press is still a candidate click.
    pub drag_slop_px: i32,
}

impl ClickConfig {
    /// The defaults, as a const so `wm.rs`'s serde defaults can name *these*
    /// numbers rather than repeating them. A packaged config still overrides
    /// them, which is why the two must not drift.
    pub const DEFAULT: Self =
        Self { double_click_ms: 400, double_click_slop_px: 6, drag_slop_px: 4 };
}

impl Default for ClickConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One recorded press.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Press {
    target: TileId,
    t_ns: i64,
    x: i32,
    y: i32,
}

/// Tracks consecutive presses on one target.
#[derive(Clone, Debug, Default)]
pub struct DoubleClickTracker {
    last: Option<Press>,
}

impl DoubleClickTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a press and report whether it completes a double-click.
    ///
    /// Consuming the state on a hit is what keeps a **triple** click from
    /// reading as two double-clicks: the third press starts a fresh pair
    /// rather than pairing with the second. That is the classic bug in this
    /// three-line function, and the reason it is not written inline.
    pub fn press(&mut self, target: &TileId, t_ns: i64, x: i32, y: i32, cfg: ClickConfig) -> bool {
        let is_double = match &self.last {
            Some(prev) => {
                prev.target == *target
                    && t_ns.saturating_sub(prev.t_ns) <= cfg.double_click_ms * 1_000_000
                    && within(prev.x, prev.y, x, y, cfg.double_click_slop_px)
            }
            None => false,
        };
        self.last =
            if is_double { None } else { Some(Press { target: target.clone(), t_ns, x, y }) };
        is_double
    }

    /// Forget any pending press — a window going away, or a gesture that has
    /// resolved into something other than a click.
    pub fn forget(&mut self, target: &TileId) {
        if self.last.as_ref().is_some_and(|p| p.target == *target) {
            self.last = None;
        }
    }
}

/// Whether the pointer has travelled far enough from `(px, py)` to call this a
/// drag rather than a click still in progress.
pub fn is_drag(px: i32, py: i32, x: i32, y: i32, cfg: ClickConfig) -> bool {
    !within(px, py, x, y, cfg.drag_slop_px)
}

fn within(ax: i32, ay: i32, bx: i32, by: i32, slop: i32) -> bool {
    (ax - bx).abs() <= slop && (ay - by).abs() <= slop
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    const MS: i64 = 1_000_000;

    #[test]
    fn two_quick_presses_in_the_same_place_are_a_double_click() {
        let cfg = ClickConfig::default();
        let mut t = DoubleClickTracker::new();
        assert!(!t.press(&tid("a"), 0, 100, 10, cfg), "the first press is never a double");
        assert!(t.press(&tid("a"), 200 * MS, 101, 11, cfg));
    }

    #[test]
    fn a_slow_second_press_is_two_single_clicks() {
        let cfg = ClickConfig::default();
        let mut t = DoubleClickTracker::new();
        t.press(&tid("a"), 0, 100, 10, cfg);
        assert!(!t.press(&tid("a"), 401 * MS, 100, 10, cfg));
        // ...and it becomes the new first press, so a quick third pairs with it.
        assert!(t.press(&tid("a"), 500 * MS, 100, 10, cfg));
    }

    #[test]
    fn a_second_press_far_away_is_not_a_double_click() {
        let cfg = ClickConfig::default();
        let mut t = DoubleClickTracker::new();
        t.press(&tid("a"), 0, 100, 10, cfg);
        assert!(!t.press(&tid("a"), 100 * MS, 140, 10, cfg));
    }

    #[test]
    fn presses_on_different_windows_never_pair() {
        let cfg = ClickConfig::default();
        let mut t = DoubleClickTracker::new();
        t.press(&tid("a"), 0, 100, 10, cfg);
        assert!(!t.press(&tid("b"), 100 * MS, 100, 10, cfg));
    }

    /// The classic bug: a triple click must be one double plus one single, not
    /// two doubles. Toggling maximize twice in a row would look like nothing
    /// happened at all, which is the worst kind of failure to diagnose.
    #[test]
    fn a_triple_click_fires_once() {
        let cfg = ClickConfig::default();
        let mut t = DoubleClickTracker::new();
        assert!(!t.press(&tid("a"), 0, 100, 10, cfg));
        assert!(t.press(&tid("a"), 100 * MS, 100, 10, cfg), "second press doubles");
        assert!(!t.press(&tid("a"), 200 * MS, 100, 10, cfg), "third press must not double again");
        assert!(t.press(&tid("a"), 300 * MS, 100, 10, cfg), "fourth pairs with the third");
    }

    #[test]
    fn forget_drops_only_the_named_window() {
        let cfg = ClickConfig::default();
        let mut t = DoubleClickTracker::new();
        t.press(&tid("a"), 0, 100, 10, cfg);
        t.forget(&tid("b"));
        assert!(t.press(&tid("a"), 100 * MS, 100, 10, cfg), "b's forget must not touch a");
        t.press(&tid("a"), 200 * MS, 100, 10, cfg);
        t.forget(&tid("a"));
        assert!(!t.press(&tid("a"), 250 * MS, 100, 10, cfg));
    }

    #[test]
    fn the_drag_threshold_separates_a_click_from_a_drag() {
        let cfg = ClickConfig::default();
        // Hand tremor inside the slop is still a click.
        assert!(!is_drag(100, 100, 103, 97, cfg));
        assert!(!is_drag(100, 100, 104, 104, cfg));
        // Past it, in either axis, it is a drag.
        assert!(is_drag(100, 100, 105, 100, cfg));
        assert!(is_drag(100, 100, 100, 91, cfg));
    }
}
