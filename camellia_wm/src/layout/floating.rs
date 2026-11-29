// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Free-placement (floating) layer of Camellia's layout engine.
//!
//! Where [`super::tiling`] partitions the screen with no overlap, the
//! floating layer holds windows at arbitrary positions with an explicit
//! z-order (higher `z` is closer to the viewer / drawn last). It is the
//! COSMIC/Hyprland "floating" half of the tiling + floating hybrid and,
//! like the tiling layer, is intentionally Fuchsia-free so it can be
//! unit-tested off-device.

// Several accessors (resize, move_by, raise) are driven by the
// interactive grab machine in Milestone 3; tests exercise them so the
// dead-code warning here would just be noise until then.
#![allow(dead_code)]

use super::tiling::{Rect, TileId};

/// A single floating window: its id, its current rect, and its stacking
/// order. `z` is monotonically assigned so the most recently raised
/// window sorts last (topmost).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FloatingWindow {
    pub id: TileId,
    pub rect: Rect,
    pub z: u32,
}

#[derive(Clone, Debug, Default)]
pub struct FloatingLayout {
    windows: Vec<FloatingWindow>,
    /// Next z value to hand out. Always greater than every live `z`.
    next_z: u32,
}

impl FloatingLayout {
    pub fn new() -> Self {
        FloatingLayout { windows: Vec::new(), next_z: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    pub fn contains(&self, id: &TileId) -> bool {
        self.windows.iter().any(|w| &w.id == id)
    }

    /// Insert a window at `rect`, placed on top of the stack. If the id
    /// already floats, its rect is updated and it is raised instead.
    pub fn insert(&mut self, id: TileId, rect: Rect) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.rect = rect;
            let z = self.next_z;
            self.next_z += 1;
            w.z = z;
            return;
        }
        let z = self.next_z;
        self.next_z += 1;
        self.windows.push(FloatingWindow { id, rect, z });
    }

    /// Remove the window, returning its last rect if it was present.
    pub fn remove(&mut self, id: &TileId) -> Option<Rect> {
        if let Some(i) = self.windows.iter().position(|w| &w.id == id) {
            Some(self.windows.remove(i).rect)
        } else {
            None
        }
    }

    pub fn rect(&self, id: &TileId) -> Option<Rect> {
        self.windows.iter().find(|w| &w.id == id).map(|w| w.rect)
    }

    pub fn get(&self, id: &TileId) -> Option<&FloatingWindow> {
        self.windows.iter().find(|w| &w.id == id)
    }

    /// Replace a window's rect outright (used by the resize grab).
    pub fn set_rect(&mut self, id: &TileId, rect: Rect) {
        if let Some(w) = self.windows.iter_mut().find(|w| &w.id == id) {
            w.rect = rect;
        }
    }

    /// Translate a window by `(dx, dy)` (used by the move grab). Size is
    /// unchanged.
    pub fn move_by(&mut self, id: &TileId, dx: i32, dy: i32) {
        if let Some(w) = self.windows.iter_mut().find(|w| &w.id == id) {
            w.rect.x += dx;
            w.rect.y += dy;
        }
    }

    /// Grow/shrink a window by `(dw, dh)`, keeping the top-left anchored
    /// and never collapsing below 1x1.
    pub fn resize_by(&mut self, id: &TileId, dw: i32, dh: i32) {
        if let Some(w) = self.windows.iter_mut().find(|w| &w.id == id) {
            w.rect.w = (w.rect.w as i32 + dw).max(1) as u32;
            w.rect.h = (w.rect.h as i32 + dh).max(1) as u32;
        }
    }

    /// Bring `id` to the top of the stack (highest z).
    pub fn raise(&mut self, id: &TileId) {
        if let Some(w) = self.windows.iter_mut().find(|w| &w.id == id) {
            let z = self.next_z;
            self.next_z += 1;
            w.z = z;
        }
    }

    /// Topmost floating window containing `(x, y)`, or `None`. Iterates
    /// from the top of the stack down so the visually-frontmost window
    /// wins an overlap.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<TileId> {
        self.top_to_bottom().into_iter().find(|w| rect_contains(w.rect, x, y)).map(|w| w.id)
    }

    /// Clamp every floating window so it stays within `bounds` (e.g. the
    /// screen). Windows larger than `bounds` are shrunk to fit.
    pub fn clamp_all(&mut self, bounds: Rect) {
        self.clamp_all_except(bounds, |_| false);
    }

    /// Clamp every window `skip` does not exempt.
    ///
    /// A6's **managed** windows are exempt: their rect is authored by the state
    /// machine from the work area *and* the display, and clamping it afterwards
    /// against the work area alone is a second authority for the same property
    /// (the D2 §8.1 hazard). It is not academic — it is what shrank a
    /// fullscreen window back to the work area the moment E1 gave the work area
    /// a strut, since `fullscreen_rect` is the display and the clamp bound is
    /// not.
    pub fn clamp_all_except(&mut self, bounds: Rect, skip: impl Fn(&TileId) -> bool) {
        for w in self.windows.iter_mut() {
            if skip(&w.id) {
                continue;
            }
            w.rect = clamp_rect(w.rect, bounds);
        }
    }

    /// Windows sorted bottom-to-top (paint order: first is drawn first).
    pub fn bottom_to_top(&self) -> Vec<FloatingWindow> {
        let mut v = self.windows.clone();
        v.sort_by_key(|w| w.z);
        v
    }

    /// Windows sorted top-to-bottom (hit-test order: first is frontmost).
    pub fn top_to_bottom(&self) -> Vec<FloatingWindow> {
        let mut v = self.windows.clone();
        v.sort_by(|a, b| b.z.cmp(&a.z));
        v
    }
}

fn rect_contains(r: Rect, x: f32, y: f32) -> bool {
    let xi = x as i32;
    let yi = y as i32;
    xi >= r.x && xi < r.x + r.w as i32 && yi >= r.y && yi < r.y + r.h as i32
}

/// Clamp `r` to lie inside `b`, shrinking it if larger than `b`.
/// Where a cascaded window should actually open (A8 phase 2a).
///
/// Steps down-right from its anchor by a **constant** `step`, and when it runs
/// out of room starts a fresh run from the work area's own corner. Skips any
/// origin that duplicates an existing window's, or whose rectangle would
/// completely hide one.
///
/// Four rules, each of which the previous version needed and lacked:
///
/// * **Overlap is fine.** Floating windows overlap constantly and a cascade is
///   *made* of overlap; refusing it would scatter windows across the desktop.
/// * **Total occlusion is not.** A window with no visible pixel cannot be
///   clicked and reads as one that never opened. A2 never met this because it
///   placed every window at one default size; a spawned window carries its
///   caller's requested size and is routinely larger than its anchor.
/// * **Running out of room means starting a new run, not stopping.** A large
///   window has very little slack — 1229x922 in 1920x1080 leaves ~158 px
///   vertically, three steps — after which a stepping walk clamps every
///   candidate to the same origin and hands back a position already in use.
/// * **The step stays constant — always exactly `step`.** An earlier fix
///   wrapped x and y independently with `rem_euclid`, but their slacks differ
///   by about 4x for a large window, so the vertical wrapped every few steps
///   while the horizontal kept advancing: the cascade visibly jumped forward
///   and half-way back, with a rhythm that depended on where the anchor sat.
///   Restarting at the corner keeps every gap the same size wherever it began.
///
/// Bounded: returns its first candidate if none is clean, because on a crowded
/// desktop no origin may satisfy every rule and a placed window beats a hung
/// compositor.
pub(crate) fn cascade_origin(
    anchor: Rect,
    size: (u32, u32),
    occupied: &[Rect],
    bounds: Rect,
    step: i32,
) -> (i32, i32) {
    const MAX_CANDIDATES: usize = 24;
    let (w, h) = size;
    let last_x = bounds.x + (bounds.w as i32 - w as i32).max(0);
    let last_y = bounds.y + (bounds.h as i32 - h as i32).max(0);

    // Candidates, in order, always exactly one `step` apart:
    //   1. down-right from the anchor, while the window still fits;
    //   2. then from the work area's corner, for the same reason a paper
    //      cascade starts a new pile when it reaches the edge of the desk.
    //
    // Phase 2 exists because a large window has very little slack -- 1229x922
    // in 1920x1080 leaves ~158 px vertically, three steps -- after which every
    // further candidate clamps to the same origin and the walk hands back a
    // position already in use. That was the "new windows land exactly on top
    // of each other" report.
    let mut candidates: Vec<(i32, i32)> = Vec::new();
    for i in 1..=MAX_CANDIDATES as i32 {
        let (x, y) = (anchor.x + step * i, anchor.y + step * i);
        if x > last_x || y > last_y {
            break;
        }
        candidates.push((x, y));
    }
    for j in 0..=MAX_CANDIDATES as i32 {
        if candidates.len() >= MAX_CANDIDATES {
            break;
        }
        let (x, y) = (bounds.x + step * j, bounds.y + step * j);
        if x > last_x || y > last_y {
            break;
        }
        candidates.push((x, y));
    }

    let covers = |c: &Rect, o: &Rect| {
        c.x <= o.x
            && c.y <= o.y
            && c.x + c.w as i32 >= o.x + o.w as i32
            && c.y + c.h as i32 >= o.y + o.h as i32
    };
    for &(x, y) in &candidates {
        let candidate = Rect { x, y, w, h };
        let bad = occupied.iter().any(|o| (x == o.x && y == o.y) || covers(&candidate, o));
        if !bad {
            return (x, y);
        }
    }
    candidates.first().copied().unwrap_or_else(|| (anchor.x.min(last_x), anchor.y.min(last_y)))
}

/// S3.3: a transient's rect -- `size` centred on its parent, clamped to the
/// work area (s3_file_chooser.md §4.5). A dialog larger than the work area is
/// shrunk to it, like any window; one whose parent sits near an edge slides
/// back on screen rather than hanging off it.
pub(crate) fn centered_on(parent: Rect, size: (u32, u32), work: Rect) -> Rect {
    let (w, h) = size;
    let x = parent.x + (parent.w as i32 - w as i32) / 2;
    let y = parent.y + (parent.h as i32 - h as i32) / 2;
    clamp_rect(Rect { x, y, w, h }, work)
}

pub(crate) fn clamp_rect(r: Rect, b: Rect) -> Rect {
    let w = r.w.min(b.w).max(1);
    let h = r.h.min(b.h).max(1);
    let max_x = (b.x + b.w as i32 - w as i32).max(b.x);
    let max_y = (b.y + b.h as i32 - h as i32).max(b.y);
    let x = r.x.clamp(b.x, max_x);
    let y = r.y.clamp(b.y, max_y);
    Rect { x, y, w, h }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn a_transient_is_centred_on_its_parent_and_kept_on_screen() {
        let work = r(0, 40, 1920, 1040);
        assert_eq!(centered_on(r(100, 100, 800, 600), (400, 300), work), r(300, 250, 400, 300));
        // Larger than its parent: still centred on it.
        assert_eq!(centered_on(r(500, 300, 200, 100), (400, 300), work), r(400, 200, 400, 300));
        // Near the top-left corner: slid back into the work area.
        assert_eq!(centered_on(r(0, 40, 200, 100), (400, 300), work), r(0, 40, 400, 300));
        // Larger than the work area: shrunk to it.
        assert_eq!(centered_on(r(0, 40, 1920, 1040), (4000, 3000), work), work);
    }

    #[test]
    fn empty_layout_has_no_windows() {
        let f = FloatingLayout::new();
        assert!(f.is_empty());
        assert_eq!(f.len(), 0);
        assert!(f.hit_test(10.0, 10.0).is_none());
    }

    #[test]
    fn insert_assigns_increasing_z() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(0, 0, 100, 100));
        f.insert(tid("b"), r(0, 0, 100, 100));
        let order: Vec<_> = f.bottom_to_top().into_iter().map(|w| w.id.0).collect();
        assert_eq!(order, vec!["a", "b"]);
    }

    #[test]
    fn hit_test_returns_topmost_on_overlap() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(0, 0, 100, 100));
        f.insert(tid("b"), r(50, 50, 100, 100));
        // Overlap region (60,60) is covered by both; b is on top.
        assert_eq!(f.hit_test(60.0, 60.0), Some(tid("b")));
        // Only a covers (10,10).
        assert_eq!(f.hit_test(10.0, 10.0), Some(tid("a")));
        // Neither covers (500,500).
        assert_eq!(f.hit_test(500.0, 500.0), None);
    }

    #[test]
    fn raise_brings_window_to_top() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(0, 0, 100, 100));
        f.insert(tid("b"), r(0, 0, 100, 100));
        f.raise(&tid("a"));
        let order: Vec<_> = f.bottom_to_top().into_iter().map(|w| w.id.0).collect();
        assert_eq!(order, vec!["b", "a"]);
        // Overlap now resolves to a.
        assert_eq!(f.hit_test(10.0, 10.0), Some(tid("a")));
    }

    #[test]
    fn move_by_translates_without_resizing() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(10, 10, 100, 80));
        f.move_by(&tid("a"), 5, -3);
        assert_eq!(f.rect(&tid("a")), Some(r(15, 7, 100, 80)));
    }

    #[test]
    fn resize_by_keeps_min_one_pixel() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(0, 0, 100, 100));
        f.resize_by(&tid("a"), 20, 30);
        assert_eq!(f.rect(&tid("a")), Some(r(0, 0, 120, 130)));
        f.resize_by(&tid("a"), -1000, -1000);
        assert_eq!(f.rect(&tid("a")), Some(r(0, 0, 1, 1)));
    }

    #[test]
    fn remove_returns_last_rect() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(3, 4, 50, 60));
        assert_eq!(f.remove(&tid("a")), Some(r(3, 4, 50, 60)));
        assert!(f.is_empty());
        assert_eq!(f.remove(&tid("a")), None);
    }

    #[test]
    fn insert_existing_id_updates_and_raises() {
        let mut f = FloatingLayout::new();
        f.insert(tid("a"), r(0, 0, 100, 100));
        f.insert(tid("b"), r(0, 0, 100, 100));
        // Re-insert a with a new rect; it should move to top, not duplicate.
        f.insert(tid("a"), r(200, 200, 50, 50));
        assert_eq!(f.len(), 2);
        assert_eq!(f.rect(&tid("a")), Some(r(200, 200, 50, 50)));
        let order: Vec<_> = f.bottom_to_top().into_iter().map(|w| w.id.0).collect();
        assert_eq!(order, vec!["b", "a"]);
    }

    #[test]
    fn clamp_all_pins_windows_inside_bounds() {
        let mut f = FloatingLayout::new();
        let screen = r(0, 0, 800, 600);
        // Off the right/bottom edge.
        f.insert(tid("a"), r(900, 700, 100, 100));
        // Larger than the screen.
        f.insert(tid("b"), r(-50, -50, 1000, 1000));
        f.clamp_all(screen);
        let a = f.rect(&tid("a")).unwrap();
        assert_eq!(a, r(700, 500, 100, 100));
        let b = f.rect(&tid("b")).unwrap();
        assert_eq!(b, r(0, 0, 800, 600));
    }
}

#[cfg(test)]
mod cascade_tests {
    use super::*;

    const BOUNDS: Rect = Rect { x: 0, y: 0, w: 1920, h: 1080 };
    const STEP: i32 = 30;

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    /// The defect: a spawned window carries its caller's requested size and is
    /// routinely larger than the window it cascades from, so a fixed offset
    /// hides that window completely.
    #[test]
    fn a_larger_window_does_not_bury_its_anchor() {
        let anchor = r(200, 200, 400, 300);
        let (x, y) = cascade_origin(anchor, (900, 700), &[anchor], BOUNDS, STEP);
        let placed = Rect { x, y, w: 900, h: 700 };
        let covers = placed.x <= anchor.x
            && placed.y <= anchor.y
            && placed.x + placed.w as i32 >= anchor.x + anchor.w as i32
            && placed.y + placed.h as i32 >= anchor.y + anchor.h as i32;
        assert!(!covers, "placed at {placed:?} still hides its anchor {anchor:?}");
    }

    /// ...and it must not bury some *other* window either, not just the anchor.
    #[test]
    fn it_avoids_burying_any_window_not_only_the_anchor() {
        let anchor = r(100, 100, 400, 300);
        let bystander = r(140, 140, 200, 150);
        let (x, y) = cascade_origin(anchor, (900, 700), &[anchor, bystander], BOUNDS, STEP);
        for other in [anchor, bystander] {
            let covers = x <= other.x
                && y <= other.y
                && x + 900 >= other.x + other.w as i32
                && y + 700 >= other.y + other.h as i32;
            assert!(!covers, "buried {other:?} at ({x}, {y})");
        }
    }

    /// Ordinary overlap is left alone -- a cascade is *made* of overlap, and
    /// stepping past it would scatter windows across the desktop.
    #[test]
    fn ordinary_overlap_is_not_avoided() {
        let anchor = r(100, 100, 800, 600);
        let (x, y) = cascade_origin(anchor, (800, 600), &[anchor], BOUNDS, STEP);
        assert_eq!((x, y), (130, 130), "a same-size cascade should take the first step");
    }

    /// A2's original rule survives: an identical origin reads as one window
    /// even when neither fully covers the other.
    #[test]
    fn an_identical_origin_still_steps() {
        let anchor = r(100, 100, 400, 300);
        let twin = r(130, 130, 400, 300);
        let (x, y) = cascade_origin(anchor, (400, 300), &[anchor, twin], BOUNDS, STEP);
        assert_ne!((x, y), (130, 130), "must not land exactly on the twin");
    }

    /// The bug the operator actually hit: a window large relative to the work
    /// area has almost no slack, so a saturating walk hands back the *same*
    /// origin for every spawn after the second and they stack exactly.
    ///
    /// 1229x922 in 1920x1080 is ~158 px of vertical slack -- three steps.
    #[test]
    fn a_large_window_wraps_rather_than_piling_at_the_clamp() {
        let anchor = r(110, 72, 864, 672);
        let size = (1229u32, 922u32);
        let mut placed: Vec<Rect> = vec![anchor];
        let mut origins = Vec::new();
        for _ in 0..5 {
            let (x, y) = cascade_origin(anchor, size, &placed, BOUNDS, STEP);
            origins.push((x, y));
            placed.push(Rect { x, y, w: size.0, h: size.1 });
        }
        let unique: std::collections::HashSet<_> = origins.iter().collect();
        assert_eq!(
            unique.len(),
            origins.len(),
            "five spawns produced repeated origins {origins:?}"
        );
        for (x, y) in &origins {
            assert!(
                x + size.0 as i32 <= BOUNDS.w as i32 && y + size.1 as i32 <= BOUNDS.h as i32,
                "({x},{y}) leaves the work area, so the clamp would move it and undo the walk"
            );
        }
    }

    /// The step must be **constant**, wherever the anchor sits.
    ///
    /// The first wrap used `rem_euclid` on x and y separately; their slacks
    /// differ by ~4x for a large window, so the vertical wrapped every few
    /// steps while the horizontal kept advancing, and the cascade jumped
    /// forward and half-way back with a rhythm that depended on the anchor.
    #[test]
    fn every_gap_in_the_sequence_is_one_step() {
        // A size with room to spare: the property under test is the *step*,
        // not what happens when the desktop runs out of distinct origins.
        let size = (600u32, 400u32);
        for anchor in [r(0, 0, 864, 672), r(110, 72, 864, 672), r(400, 100, 864, 672)] {
            let mut placed = vec![anchor];
            let mut seq = Vec::new();
            for _ in 0..6 {
                let (x, y) = cascade_origin(anchor, size, &placed, BOUNDS, STEP);
                seq.push((x, y));
                placed.push(Rect { x, y, w: size.0, h: size.1 });
            }
            for pair in seq.windows(2) {
                let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
                // Either the next step in a run, or the start of a new run at
                // the corner -- never a fractional or backwards nudge.
                let continues = dx == STEP && dy == STEP;
                // The one allowed discontinuity: the walk ran out of room and
                // started again at the work area's corner. Anything else is
                // the ragged rhythm the independent `rem_euclid` wrap produced.
                let restarts = pair[1].0 == BOUNDS.x && pair[1].1 == BOUNDS.y;
                assert!(
                    continues || restarts,
                    "anchor {anchor:?}: {:?} -> {:?} is neither a step nor a corner restart",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    /// A crowded desktop must still produce a window. Bounded walk, no hang.
    #[test]
    fn it_gives_up_rather_than_looping() {
        let anchor = r(0, 0, 10, 10);
        // Every plausible origin is occupied by something this window covers.
        let occupied: Vec<Rect> = (0..40).map(|i| r(i * STEP, i * STEP, 5, 5)).collect();
        let (x, y) = cascade_origin(anchor, (1900, 1000), &occupied, BOUNDS, STEP);
        assert!(x >= 0 && y >= 0, "still returns a usable origin");
        assert!(x <= BOUNDS.w as i32 && y <= BOUNDS.h as i32, "and one inside the work area");
    }
}
