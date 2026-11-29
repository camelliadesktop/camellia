// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C2 — rounded window corners: the alpha mask and the per-corner policy.
//!
//! Flatland's `SetClipBoundary` is rectangle-only, so there is no compositor
//! rounded clip and rounding has to come from alpha in the pixels themselves
//! (design decision 1). This module is the **one authoring point** for that
//! alpha: the title tile (C2) mirrors the mask into its top corners today, and
//! C5's ring tile and C3's shadow 9-slice consume the same mask so the three
//! cannot drift apart.
//!
//! Everything here is pure. [`apply_rounding`] writes into a caller-owned
//! pixmap and touches no Flatland state, so the whole module is unit-testable
//! off-device. Design:
//! [documentation/c2_rounded_corners.md](../../../documentation/c2_rounded_corners.md).

use tiny_skia::PixmapMut;

use crate::layout::{Rect, WindowMode, WindowState};

/// Coverage for one corner quadrant: `radius x radius` bytes, row-major, laid
/// out for the **top-left** corner (index `(x, y)` is the pixel `x` from the
/// left edge and `y` down from the top). The other three corners are this one
/// mirrored, which is why only one is ever generated.
///
/// A radius of 0 yields an empty mask, and every consumer treats that as "no
/// rounding" rather than as a degenerate case to guard against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CornerMask {
    radius: u32,
    alpha: Vec<u8>,
}

impl CornerMask {
    pub fn radius(&self) -> u32 {
        self.radius
    }

    pub fn is_empty(&self) -> bool {
        self.radius == 0
    }

    /// Coverage at `(x, y)` in top-left quadrant coordinates. Out-of-range
    /// coordinates read as fully opaque: outside the quadrant the shape is the
    /// rect itself, so "not in the mask" means "not cut away".
    pub fn alpha_at(&self, x: u32, y: u32) -> u8 {
        if x >= self.radius || y >= self.radius {
            return 255;
        }
        self.alpha[(y * self.radius + x) as usize]
    }
}

/// Upper bound on the theme's corner radius, so surfaces that bake the radius
/// into a shared texture (C3's shadow, C5's ring) can size their buffer once at
/// bring-up and re-draw in place on a theme reload.
pub const MAX_CORNER_RADIUS: u32 = 32;

/// Build the quadrant mask for `radius`, in physical pixels.
///
/// Coverage is the standard analytic approximation — the signed distance from
/// the arc, clamped to one pixel of feather:
///
/// ```text
/// coverage(x, y) = clamp(radius + 0.5 - hypot(radius - (x + 0.5), radius - (y + 0.5)), 0, 1)
/// ```
///
/// It is monotonic along any ray out of the arc centre (asserted by a test),
/// which is what stops the arc from showing rings, and it is cheap enough to
/// regenerate whenever the radius or the device pixel ratio changes rather
/// than bitmap-scaling an existing mask (decision 3).
pub fn quadrant_mask(radius: u32) -> CornerMask {
    if radius == 0 {
        return CornerMask { radius: 0, alpha: Vec::new() };
    }
    let r = radius as f32;
    let mut alpha = Vec::with_capacity((radius * radius) as usize);
    for y in 0..radius {
        for x in 0..radius {
            let dx = r - (x as f32 + 0.5);
            let dy = r - (y as f32 + 0.5);
            let coverage = (r + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
            alpha.push((coverage * 255.0).round() as u8);
        }
    }
    CornerMask { radius, alpha }
}

/// The radius to generate for a logical `radius` at `scale` (G1's device pixel
/// ratio). Kept here so HiDPI is one call rather than a multiplication
/// scattered over the consumers — and so it is never a bitmap scale.
pub fn scaled_radius(radius: u32, scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return radius;
    }
    (radius as f32 * scale).round().max(0.0) as u32
}

/// Which of a window's four corners are rounded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CornerRounding {
    pub tl: bool,
    pub tr: bool,
    pub bl: bool,
    pub br: bool,
}

impl CornerRounding {
    pub const ALL: Self = Self { tl: true, tr: true, bl: true, br: true };
    pub const NONE: Self = Self { tl: false, tr: false, bl: false, br: false };

    pub fn any(self) -> bool {
        self.tl || self.tr || self.bl || self.br
    }
}

/// Per-corner rounding for a window in `state`, laid out as `mode`.
///
/// **The rule changed on 2026-08-29, by request: a maximized or snapped window
/// keeps all four corners rounded.** What C2 originally shipped was *a corner
/// is square when both of its adjacent edges are flush against a boundary*,
/// which squared a maximized window entirely and left a left half-snap with two
/// rounded right-hand corners. That is a defensible rule and it is not the one
/// wanted: maximizing and snapping are still *windowing*, and a window that
/// stops looking like a window when you snap it reads as a different object
/// rather than the same one moved.
///
/// So the flush test now applies to **fullscreen alone**, where it means
/// something else entirely: a fullscreen window is claiming the whole display,
/// and rounding it would show four notches of desktop through the corners of
/// what is meant to be an unbroken image. That is the one case where square is
/// the *content's* requirement rather than a stylistic reading of adjacency.
///
/// Tiled windows keep all four corners, as they always have: they are laid out
/// flush against each other, not against the work area, and squaring them would
/// need the tiling engine's neighbour information, which is C5's problem (the
/// ring is what makes tiled adjacency visible) and not this task's.
pub fn rounding_for(state: WindowState, mode: WindowMode) -> CornerRounding {
    let _ = mode;
    let (left, right, top, bottom) = flush_edges(state);
    CornerRounding {
        tl: !(left && top),
        tr: !(right && top),
        bl: !(left && bottom),
        br: !(right && bottom),
    }
}

/// C18: the corners a window's **ring** rounds. A server-decorated window's
/// bottom corners are square: its client draws square content (it is not a
/// libcosmic app rounding itself, C9), Flatland cannot clip that content to a
/// curve, and a rounded ring over a square corner leaves the content showing
/// past the arc -- the "black dot". The top stays rounded, where the WM's own
/// title tile is masked; a client-decorated window keeps whatever
/// [`rounding_for`] says.
pub fn ring_rounding_for(
    state: WindowState,
    mode: WindowMode,
    decoration: crate::render::decorations::DecorationMode,
) -> CornerRounding {
    let mut r = rounding_for(state, mode);
    if decoration == crate::render::decorations::DecorationMode::Ssd {
        r.bl = false;
        r.br = false;
    }
    r
}

/// Which edges of a window in `state` sit flush against a boundary, as
/// `(left, right, top, bottom)`.
fn flush_edges(state: WindowState) -> (bool, bool, bool, bool) {
    match state {
        // The only state that squares its corners. See `rounding_for`: this is
        // about the content owning the display, not about edge adjacency.
        WindowState::Fullscreen => (true, true, true, true),
        // A minimized window is off-screen; nothing is drawn, so the answer is
        // arbitrary. "Not flush" keeps it identical to the Normal state it
        // will be restored into, so a restore never changes the raster twice.
        //
        // Maximized and Snapped are here for the same reason they are drawn
        // rounded: they are windows, flush against the work area or not.
        WindowState::Normal
        | WindowState::Minimized
        | WindowState::Maximized
        | WindowState::Snapped(..) => (false, false, false, false),
    }
}

/// Multiply `mask` into the alpha of the four corners of `rect` within `pix`.
///
/// tiny-skia pixmaps are **premultiplied**, so every channel is scaled, not
/// just alpha (the C0 premultiply rule — stated here once so no consumer
/// re-derives it). `rect` is in pixmap coordinates and is clipped to the
/// pixmap; corners whose quadrant does not fit inside `rect` are skipped
/// rather than overlapping each other, which is what keeps a titlebar shorter
/// than the radius from eating itself.
///
/// This runs on an already-drawn region, so it composes with anything: a flat
/// fill, a gradient, or C5's ring, without any of them knowing the radius.
pub fn apply_rounding(
    pix: &mut PixmapMut<'_>,
    rect: Rect,
    mask: &CornerMask,
    rounding: CornerRounding,
) {
    if mask.is_empty() || !rounding.any() {
        return;
    }
    let r = mask.radius();
    // Every *enabled* quadrant must fit without touching another one, else two
    // masks would multiply into the same pixel and leave it darker than either
    // asked for. The budget is counted per enabled row/column rather than as a
    // flat `2r`, because the common caller is a title strip that rounds its top
    // corners only — a 28 px strip has room for one 12 px quadrant but not two.
    let need_w = if rounding.tl || rounding.bl { r } else { 0 }
        + if rounding.tr || rounding.br { r } else { 0 };
    let need_h = if rounding.tl || rounding.tr { r } else { 0 }
        + if rounding.bl || rounding.br { r } else { 0 };
    if rect.w < need_w || rect.h < need_h {
        return;
    }
    let pw = pix.width();
    let ph = pix.height();
    let right = rect.x + rect.w as i32;
    let bottom = rect.y + rect.h as i32;

    for (enabled, ox, oy, flip_x, flip_y) in [
        (rounding.tl, rect.x, rect.y, false, false),
        (rounding.tr, right - r as i32, rect.y, true, false),
        (rounding.bl, rect.x, bottom - r as i32, false, true),
        (rounding.br, right - r as i32, bottom - r as i32, true, true),
    ] {
        if !enabled {
            continue;
        }
        for qy in 0..r {
            for qx in 0..r {
                let px = ox + if flip_x { (r - 1 - qx) as i32 } else { qx as i32 };
                let py = oy + if flip_y { (r - 1 - qy) as i32 } else { qy as i32 };
                if px < 0 || py < 0 || px as u32 >= pw || py as u32 >= ph {
                    continue;
                }
                let coverage = mask.alpha_at(qx, qy);
                if coverage == 255 {
                    continue;
                }
                scale_pixel(pix, px as u32, py as u32, coverage);
            }
        }
    }
}

/// Multiply one premultiplied pixel by `coverage / 255`.
fn scale_pixel(pix: &mut PixmapMut<'_>, x: u32, y: u32, coverage: u8) {
    let w = pix.width();
    let idx = (y * w + x) as usize;
    let px = &mut pix.pixels_mut()[idx];
    let scale = |c: u8| ((c as u32 * coverage as u32 + 127) / 255) as u8;
    // Demote to raw components, scale all four (premultiplied), rebuild. The
    // result stays premultiplied-valid because every channel is scaled by the
    // same factor, so no channel can exceed the new alpha.
    let (r, g, b, a) = (px.red(), px.green(), px.blue(), px.alpha());
    *px = tiny_skia::PremultipliedColorU8::from_rgba(scale(r), scale(g), scale(b), scale(a))
        .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{SnapEdge, SnapFraction};

    fn pixmap(w: u32, h: u32) -> tiny_skia::Pixmap {
        let mut p = tiny_skia::Pixmap::new(w, h).unwrap();
        for px in p.pixels_mut() {
            *px = tiny_skia::PremultipliedColorU8::from_rgba(40, 80, 120, 255).unwrap();
        }
        p
    }

    /// §7.1 — the shape is a disc: opaque well inside the arc, clear well
    /// outside it, and radius 0 is not a special case anyone has to guard.
    #[test]
    fn corners_mask_is_opaque_inside_and_clear_outside() {
        let m = quadrant_mask(12);
        // The quadrant's inner corner (nearest the window centre) is solid.
        assert_eq!(m.alpha_at(11, 11), 255);
        // The outer corner (the window's actual corner pixel) is cut away.
        assert_eq!(m.alpha_at(0, 0), 0);
        // Off the end of the quadrant is not "cut away", it is untouched.
        assert_eq!(m.alpha_at(12, 0), 255);
        assert_eq!(m.alpha_at(0, 12), 255);

        let empty = quadrant_mask(0);
        assert!(empty.is_empty());
        assert_eq!(empty.alpha_at(0, 0), 255);
    }

    /// §7.1 — monotonic across the arc. A non-monotonic ramp shows as a ring
    /// or a notch on the curve, which is the whole quality bar for this task.
    #[test]
    fn corners_mask_is_monotonic_along_the_diagonal() {
        let m = quadrant_mask(16);
        let mut previous = 0u8;
        for i in 0..16 {
            let a = m.alpha_at(i, i);
            assert!(a >= previous, "diagonal dipped at {i}: {previous} -> {a}");
            previous = a;
        }
        // And along a row, moving inward.
        let mut previous = 0u8;
        for x in 0..16 {
            let a = m.alpha_at(x, 3);
            assert!(a >= previous, "row dipped at {x}: {previous} -> {a}");
            previous = a;
        }
    }

    /// The mask is symmetric about its diagonal, which is what makes
    /// mirroring it into the other three corners exact (§7.2) rather than
    /// approximately right.
    #[test]
    fn corners_mask_is_diagonally_symmetric() {
        let m = quadrant_mask(11);
        for y in 0..11 {
            for x in 0..11 {
                assert_eq!(m.alpha_at(x, y), m.alpha_at(y, x), "asymmetry at ({x}, {y})");
            }
        }
    }

    /// §7.3 — a 2x scale must produce the mask for double the radius, not a
    /// stretched copy of the 1x one. Testing it this way is what catches a
    /// bitmap scale sneaking in later.
    #[test]
    fn corners_scaled_radius_regenerates_rather_than_stretches() {
        assert_eq!(scaled_radius(12, 2.0), 24);
        assert_eq!(scaled_radius(12, 1.0), 12);
        assert_eq!(scaled_radius(12, 1.5), 18);
        // Hostile scales fall back to the logical radius rather than to 0.
        assert_eq!(scaled_radius(12, 0.0), 12);
        assert_eq!(scaled_radius(12, f32::NAN), 12);

        assert_eq!(quadrant_mask(scaled_radius(12, 2.0)), quadrant_mask(24));
    }

    /// §7.4 — the per-corner enable, table-driven over the A6 states.
    ///
    /// **Amended 2026-08-29 by request** (see `rounding_for`): maximized and
    /// snapped windows keep all four corners, and **fullscreen is now the only
    /// square state**. Kept table-driven and exhaustive over the states rather
    /// than testing the one that changed, because the point of the table is
    /// that a new `WindowState` cannot be added without deciding this.
    #[test]
    fn corners_only_fullscreen_squares_its_corners() {
        let half = SnapFraction::Half;
        let cases: [(WindowState, CornerRounding); 7] = [
            (WindowState::Normal, CornerRounding::ALL),
            (WindowState::Minimized, CornerRounding::ALL),
            // A window is still a window when it fills the work area.
            (WindowState::Maximized, CornerRounding::ALL),
            (WindowState::Snapped(SnapEdge::Left, half), CornerRounding::ALL),
            (WindowState::Snapped(SnapEdge::Right, half), CornerRounding::ALL),
            (WindowState::Snapped(SnapEdge::Top, half), CornerRounding::ALL),
            // The one exception, and for a different reason: a fullscreen
            // window owns the display, so a rounded corner would show a notch
            // of desktop through what is meant to be an unbroken image.
            (WindowState::Fullscreen, CornerRounding::NONE),
        ];
        for (state, expected) in cases {
            assert_eq!(rounding_for(state, WindowMode::Floating), expected, "state={state:?}");
            assert_eq!(rounding_for(state, WindowMode::Tiled), expected, "tiled state={state:?}");
        }
    }

    /// The pixels actually change, in the right places, and stay
    /// premultiplied-valid (no channel above alpha — the halo/dark-fringe
    /// failure the FEMU QA looks for).
    /// C18: an SSD window's ring is square at the bottom (its content is),
    /// rounded at the top; a CSD window's follows `rounding_for`.
    #[test]
    fn an_ssd_ring_is_square_at_the_bottom() {
        use crate::render::decorations::DecorationMode;
        let ssd = ring_rounding_for(WindowState::Normal, WindowMode::Floating, DecorationMode::Ssd);
        assert_eq!(ssd, CornerRounding { tl: true, tr: true, bl: false, br: false });
        let csd = ring_rounding_for(WindowState::Normal, WindowMode::Floating, DecorationMode::Csd);
        assert_eq!(csd, CornerRounding::ALL);
        let full =
            ring_rounding_for(WindowState::Fullscreen, WindowMode::Floating, DecorationMode::Ssd);
        assert_eq!(full, rounding_for(WindowState::Fullscreen, WindowMode::Floating));
    }

    #[test]
    fn corners_apply_rounding_cuts_only_the_enabled_corners() {
        let mut p = pixmap(40, 40);
        let mut view = p.as_mut();
        let mask = quadrant_mask(8);
        apply_rounding(
            &mut view,
            Rect { x: 0, y: 0, w: 40, h: 40 },
            &mask,
            CornerRounding { tl: true, tr: false, bl: false, br: false },
        );
        let at = |px: &tiny_skia::Pixmap, x: u32, y: u32| px.pixels()[(y * 40 + x) as usize];
        // Top-left corner pixel is gone.
        assert_eq!(at(&p, 0, 0).alpha(), 0);
        // The other three corners are untouched.
        assert_eq!(at(&p, 39, 0).alpha(), 255);
        assert_eq!(at(&p, 0, 39).alpha(), 255);
        assert_eq!(at(&p, 39, 39).alpha(), 255);
        // The interior is untouched.
        assert_eq!(at(&p, 20, 20).alpha(), 255);
        // Every pixel is still a valid premultiplied colour.
        for px in p.pixels() {
            assert!(px.red() <= px.alpha() && px.green() <= px.alpha() && px.blue() <= px.alpha());
        }
    }

    /// A region too small for the quadrants it was asked for is left alone
    /// rather than having a corner cut twice. The budget is per enabled
    /// row/column: the same 40x20 strip is refused for all four corners and
    /// accepted for the top two, which is exactly the titlebar case.
    #[test]
    fn corners_apply_rounding_budgets_per_enabled_corner() {
        let rect = Rect { x: 0, y: 0, w: 40, h: 20 };
        let mask = quadrant_mask(12);

        // All four: needs 24 px of height, has 20 -> refused outright.
        let mut p = pixmap(40, 20);
        apply_rounding(&mut p.as_mut(), rect, &mask, CornerRounding::ALL);
        assert_eq!(p.pixels()[0].alpha(), 255);

        // Top two only: needs 12 px of height and 24 of width -> applied.
        let mut p = pixmap(40, 20);
        apply_rounding(
            &mut p.as_mut(),
            rect,
            &mask,
            CornerRounding { tl: true, tr: true, bl: false, br: false },
        );
        assert_eq!(p.pixels()[0].alpha(), 0);
        assert_eq!(p.pixels()[39].alpha(), 0);
        // and the bottom row is untouched.
        assert_eq!(p.pixels()[(19 * 40) as usize].alpha(), 255);
    }
}
