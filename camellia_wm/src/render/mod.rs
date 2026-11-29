// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Camellia's chrome rendering engine — the pure, Fuchsia-agnostic core of
//! ROADMAP Epic B tasks **B1–B5** (triple buffering, damage tracking,
//! per-window chrome transforms, present scheduling, and GPU state
//! compositing). Full design:
//! [documentation/b1_b5_chrome_render_engine.md](../../../documentation/b1_b5_chrome_render_engine.md).
//!
//! Like [`crate::layout`], every module here performs **no I/O** and holds no
//! Flatland/FIDL state, so it is fully unit-testable off-device
//! (`fx test camellia_wm_tests`). `chrome.rs` / `wm.rs` own the Flatland
//! proxy and buffers and drive these decision engines:
//!
//! - [`buffer_ring`] — **B1**. Which sysmem buffer to draw into next, and the
//!   in-use / release-fence bookkeeping that keeps the CPU off a buffer Scenic
//!   is still scanning out (kills tearing).
//! - `damage` — **B2**, deleted with the shared chrome surface by B33 (its
//!   only consumer; the header tiles track dirtiness per piece instead).
//! - [`chrome_diff`] — **B3 + B5**. Per-window classification of a layout
//!   change into cheap Flatland transform ops (`SetTranslation` / `SetScale` /
//!   `SetOpacity`) vs. a targeted re-rasterization.
//! - [`present`] — **B4**. Credit-gated, coalescing, vsync-paced present
//!   scheduling (≤1 present/frame, never without a credit).
//! - [`watchdog`] — **B23a**. The present-liveness invariant (dirty + funded +
//!   ungated + undrawn for N frames is always a bug), reported not repaired.
//! - [`corners`] — **C2**. The rounded-corner alpha mask and the per-corner
//!   policy (which corners a window in a given A6 state rounds). One authoring
//!   point, shared with C3's shadow and C5's ring.
//! - [`control_icons`] — **C2**. The libcosmic window-control glyphs
//!   (minimize / maximize / restore / close) and their placement in the title
//!   strip, transcribed from the vendored cosmic-icons symbolic set.
//! - [`shadow`] — **C3**. The pre-blurred drop-shadow texture and the
//!   nine-patch slice arithmetic that stretches it around any window, plus the
//!   state gating and the focus-elevation opacity.
//! - [`nine_slice`] — **C3 + C5**. The one nine-patch implementation: which
//!   region of a small shared texture each of eight slices samples, and where
//!   it lands, for a patch that extends outward (C3's shadow) or inward (C5's
//!   ring).
//! - [`ring`] — **C5**. The accent border ring: the four-band texture, the
//!   per-corner band selection that inherits C2's rounding rule, the gating,
//!   and the two-set opacity that makes a focus change raster-free.
//! - [`decorations`] — **C6**. Who draws a window's titlebar, and the two
//!   numbers that follow: the strip height the client area starts below, and
//!   the band at the top edge that drags the window.
//! - [`header`] — **D3a**. The sliced title bar: the four width-invariant
//!   pieces a header is cut into, their atlas bake, and the sample/destination
//!   arithmetic that re-assembles them at any window width — so a resize
//!   re-crops the header instead of re-drawing it, and stretches nothing but a
//!   column of flat colour.
//! - [`hover`] — **C7**. The single hit truth for WM-owned chrome: what the
//!   pointer is over, the enter/leave stream with hysteresis, and the
//!   `CursorShape` table G4 renders.
//! - [`cursor_shapes`] — **G4.1**. The cursor atlas: vector geometry plus slice
//!   and hotspot metadata, rasterized once at bring-up.
//! - [`animate`] — **D1**. The present-synced tween engine: motion clocked
//!   off Scenic's predicted presentation times, so it is frame-rate
//!   independent, and self-terminating, so an idle WM still presents nothing.
//! - [`resample`] — **D7**. Pointer position at presentation time: a short
//!   history plus clamped interpolation, so a drag samples one uniform time
//!   base instead of the device's irregular cadence.
//! - [`swap_drag`] — **A14**. Dragging a tiled window's header onto another
//!   cell: which cell the pointer is over, where the dragged window visually
//!   is, and which window it must be raised over.
//! - [`title_cache`] — **B6**. The bounded LRU of shaped titles that sits
//!   above cosmic-text's own glyph cache, so steady-state chrome re-rasters
//!   shape nothing.
//! - [`scale`] — **G1**. The desktop's UI scale: the validated factor, the one
//!   design-unit-to-device-pixel conversion `apply_config` performs, and the
//!   content-mode decision for a client that does not scale itself.
//! - [`injection`] — **G4.2**. Where a pointer sample goes (WM chrome vs. a
//!   re-injected child), the press-drag latch, and the injector-device ledger.

// B1–B5 land incrementally: `present` (B4) is wired into `wm.rs` now; the
// buffer-ring (B1), damage (B2), and chrome-diff (B3/B5) engines are consumed
// as the on-device `chrome.rs` rewiring lands step by step (design §8). Allow
// dead code until each is hooked up, keeping the tested core in-tree meanwhile.
#![allow(dead_code)]

pub mod animate;
pub mod buffer_ring;
pub mod chip;
pub mod chrome_diff;
pub mod clicks;
pub mod color;
pub mod control_icons;
pub mod corners;
pub mod cursor_shapes;
pub mod decorations;
pub mod display_corners;
pub mod focus;
pub mod header;
pub mod hover;
pub mod injection;
pub mod key_forward;
pub mod keyboard_layout;
pub mod metrics;
pub mod nine_slice;
pub mod panel_backdrop;
pub mod parking;
pub mod present;
pub mod resample;
pub mod ring;
pub mod scale;
pub mod shadow;
pub mod swap_drag;
pub mod title_cache;
pub mod title_text;
pub mod transitions;
pub mod watchdog;

use crate::layout::Rect;

/// Geometry helpers on [`Rect`] used across the render engine. Kept here so
/// the render core does not depend on private helpers in `layout::tiling`.
pub(crate) fn rect_right(r: Rect) -> i32 {
    r.x + r.w as i32
}

pub(crate) fn rect_bottom(r: Rect) -> i32 {
    r.y + r.h as i32
}

/// `true` if `r` has zero area (nothing to draw / no damage).
pub(crate) fn rect_is_empty(r: Rect) -> bool {
    r.w == 0 || r.h == 0
}

/// The smallest rect covering both `a` and `b`. Empty rects are treated as
/// "no contribution" so `union(empty, x) == x`.
pub(crate) fn rect_union(a: Rect, b: Rect) -> Rect {
    if rect_is_empty(a) {
        return b;
    }
    if rect_is_empty(b) {
        return a;
    }
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = rect_right(a).max(rect_right(b));
    let bottom = rect_bottom(a).max(rect_bottom(b));
    Rect { x, y, w: (right - x) as u32, h: (bottom - y) as u32 }
}

/// The overlapping area of `a` and `b`, or an empty rect if they are disjoint.
pub(crate) fn rect_intersection(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = rect_right(a).min(rect_right(b));
    let bottom = rect_bottom(a).min(rect_bottom(b));
    if right <= x || bottom <= y {
        return Rect::zero();
    }
    Rect { x, y, w: (right - x) as u32, h: (bottom - y) as u32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_ignores_empty() {
        let a = Rect { x: 5, y: 5, w: 10, h: 10 };
        assert_eq!(rect_union(a, Rect::zero()), a);
        assert_eq!(rect_union(Rect::zero(), a), a);
    }

    #[test]
    fn union_covers_both() {
        let a = Rect { x: 0, y: 0, w: 10, h: 10 };
        let b = Rect { x: 20, y: 5, w: 10, h: 10 };
        // x:0..30, y:0..15
        assert_eq!(rect_union(a, b), Rect { x: 0, y: 0, w: 30, h: 15 });
    }

    #[test]
    fn intersection_overlap_and_disjoint() {
        let a = Rect { x: 0, y: 0, w: 20, h: 20 };
        let b = Rect { x: 10, y: 10, w: 20, h: 20 };
        assert_eq!(rect_intersection(a, b), Rect { x: 10, y: 10, w: 10, h: 10 });
        let c = Rect { x: 100, y: 100, w: 5, h: 5 };
        assert!(rect_is_empty(rect_intersection(a, c)));
    }
}
