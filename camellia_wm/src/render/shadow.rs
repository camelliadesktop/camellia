// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C3 — soft drop shadows for floating windows: the pure half.
//!
//! Flatland cannot blur (that is H3/W0), so the shadow is a **pre-blurred
//! texture generated once**, sliced nine-patch style with
//! `SetImageSampleRegion` + `SetImageDestinationSize` and stretched to fit each
//! window. Everything after that is transform and property ops: a move is one
//! `SetTranslation`, a focus change is one `SetOpacity`, and nothing is ever
//! re-rasterized.
//!
//! This module owns the arithmetic and the pixels; [`crate::shadow_tile`] owns
//! the Flatland objects. Nothing here touches FIDL, so the slice math — which
//! is the part that can silently smear or tear down a channel — is fully
//! unit-testable off device. Design:
//! [documentation/c3_drop_shadows.md](../../../documentation/c3_drop_shadows.md).

use tiny_skia::PixmapMut;

use crate::chrome::Rgba;
use crate::layout::{Rect, WindowMode, WindowState};
use crate::render::color::to_ts_color;
use crate::render::corners::{self, CornerRounding};
use crate::render::nine_slice::{self, NineSlice};

pub use crate::render::nine_slice::{Slice as ShadowSlice, SlicePos};

/// C3's shape parameters: a blur `margin` outward from the window edge, and
/// C2's corner `radius` inward.
///
/// The slice arithmetic itself lives in [`crate::render::nine_slice`] — one
/// implementation, shared with C5's ring (C5 §7.1). This is the C3-specific
/// half: the blur support that the margin must agree with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowGeometry(NineSlice);

impl ShadowGeometry {
    /// Derive the geometry from a requested margin and C2's radius.
    ///
    /// The margin is rounded **down to a multiple of 3** because the blur is
    /// three box passes (see [`draw_texture`]) whose support is exactly three
    /// times the box radius. Deriving both from the same `b` is what makes the
    /// texture exactly zero at its outer edge rather than carrying a clipped
    /// tail that would show as a seam where two slices meet.
    pub fn new(requested_margin: u32, radius: u32, offset_y: i32) -> Self {
        Self(NineSlice::shadow((requested_margin / 3) * 3, radius, offset_y))
    }

    /// The nine-patch this shadow is sliced with.
    pub fn patch(self) -> NineSlice {
        self.0
    }

    /// Blur extent outward from the window edge. Always a multiple of 3.
    pub fn margin(self) -> u32 {
        self.0.outset
    }

    /// The box-blur radius the three passes use.
    pub fn box_radius(self) -> u32 {
        self.0.outset / 3
    }

    /// `true` when this geometry draws nothing (`shadow_margin = 0`).
    pub fn is_empty(self) -> bool {
        self.0.outset == 0
    }

    pub fn corner(self) -> u32 {
        self.0.corner()
    }

    pub fn reference_window(self) -> u32 {
        self.0.reference_window()
    }

    pub fn texture_size(self) -> u32 {
        self.0.texture_size()
    }

    pub fn mid_texel(self) -> u32 {
        self.0.mid_texel()
    }

    /// C2's corner radius, which the shadow's shape reuses.
    pub fn radius(self) -> u32 {
        self.0.radius
    }
}

/// Upper bounds on the theme's shadow shape.
///
/// They exist because the texture buffer is allocated **once**, for the
/// largest shape the theme is allowed to ask for, so that a live reload can
/// re-blur in place rather than reallocating and re-creating every window's
/// images. C18 raised the margin cap from 48 device px, which clamped even
/// C11's 32 design px at 2.0, to 96, so C18's 40 is honoured up to 2.4. With
/// C18's converged corners (`margin + radius` inward) the buffer is then
/// 641 x 641 x 4, about 1.6 MB, per texture (window and popup).
pub const MAX_SHADOW_MARGIN: u32 = 96;
pub const MAX_SHADOW_RADIUS: u32 = crate::render::corners::MAX_CORNER_RADIUS;

/// The largest geometry the texture buffer is sized for.
pub fn max_geometry() -> ShadowGeometry {
    ShadowGeometry::new(MAX_SHADOW_MARGIN, MAX_SHADOW_RADIUS, 0)
}

/// A theme's requested shape, clamped to what the shared buffer can hold.
pub fn clamp_geometry(margin: u32, radius: u32, offset_y: i32) -> ShadowGeometry {
    // The offset is clamped to the largest radius, so the inward reach it
    // implies never exceeds what the texture was sized for.
    ShadowGeometry::new(
        margin.min(MAX_SHADOW_MARGIN),
        radius.min(MAX_SHADOW_RADIUS),
        offset_y.clamp(0, MAX_SHADOW_RADIUS as i32),
    )
}

/// The nine-patch slices for a window at `rect`, or an empty vec for an empty
/// geometry. Thin adapter over [`nine_slice::slices`].
pub fn slices(rect: Rect, geom: ShadowGeometry, offset_y: i32) -> Vec<ShadowSlice> {
    if geom.is_empty() {
        return Vec::new();
    }
    nine_slice::slices(rect, geom.patch(), offset_y)
}

/// The shadow root's translation for a window at `rect`: the inflated rect's
/// top-left, pushed down by `offset_y`.
///
/// The offset lives here and nowhere else. Translating the whole ring is
/// exactly how an offset shadow behaves — the top band slides under the window
/// and the bottom extends past it — so it costs no extra geometry and no
/// second texture.
pub fn root_translation(rect: Rect, geom: ShadowGeometry, offset_y: i32) -> (i32, i32) {
    let local = local_translation(geom, offset_y);
    (rect.x + local.0, rect.y + local.1)
}

/// The shadow root's offset **inside** its window's C5a frame transform.
///
/// A constant: it depends only on the blur margin and the offset, never on the
/// window, which is what lets the frame carry the position alone.
/// [`root_translation`] is the same point in absolute coordinates and is kept
/// as the definition the C5a behaviour-preservation test pins this against.
pub fn local_translation(geom: ShadowGeometry, offset_y: i32) -> (i32, i32) {
    (-(geom.margin() as i32), -(geom.margin() as i32) + offset_y)
}

/// Whether a window in `state`, laid out as `mode`, casts a shadow.
///
/// Floating windows in `Normal` or `Snapped` do. Tiled windows do not (they
/// are laid out flush against each other), and neither do `Maximized`,
/// `Fullscreen` or `Minimized` — flush against the work area, or not on
/// screen. This is macOS's rule, and it is the one place the answer is
/// decided.
pub fn casts_shadow(state: WindowState, mode: WindowMode) -> bool {
    if mode != WindowMode::Floating {
        return false;
    }
    matches!(state, WindowState::Normal | WindowState::Snapped(_, _))
}

/// The **linear** opacity to apply to a shadow root, from the perceptual theme
/// values. C0 decision 4: `SetOpacity` blends in linear space but a designer
/// writing `shadow_opacity_focused = 0.62` means it perceptually.
///
/// The gap between the two scales is large and worth stating, because it bit
/// this task on device: a perceptual 0.45 is a linear 0.17, which over a dark
/// desktop is a shadow you have to measure to find. The defaults are chosen
/// from the *linear* strength the design asks for (0.35 focused, 0.16
/// unfocused) and expressed perceptually, not the other way round.
pub fn elevation_opacity(focused: bool, perceptual_focused: f32, perceptual_unfocused: f32) -> f32 {
    let p = if focused { perceptual_focused } else { perceptual_unfocused };
    crate::render::color::perceptual_to_linear_alpha(p)
}

/// Rasterize the shadow texture into the top-left
/// [`ShadowGeometry::texture_size`] square of `pix`, clearing the rest.
///
/// `pix` may be **larger** than the geometry needs: the buffer is allocated
/// once for [`max_geometry`], and drawing at the origin keeps every sample
/// region a smaller shape asks for inside it, so a live theme reload re-blurs
/// in place instead of invalidating every window's images.
///
/// The shape is **C2's rounded rect**, not a re-derivation of one: the
/// reference rect is filled opaque and then cut with `corners::apply_rounding`
/// using C2's own mask, so a window and its shadow cannot disagree about the
/// radius. It is then blurred with three separable box passes (support exactly
/// `3 * box_radius = margin`, hence zero at the texture's edge) and written
/// premultiplied in `color` (C0 decision 5), with the channel order routed
/// through `to_ts_color` (C0 decision 7).
pub fn draw_texture(pix: &mut PixmapMut<'_>, geom: ShadowGeometry, color: Rgba, offset_y: i32) {
    for px in pix.pixels_mut() {
        *px = tiny_skia::PremultipliedColorU8::TRANSPARENT;
    }
    let size = geom.texture_size();
    if geom.is_empty() || pix.width() < size || pix.height() < size {
        return;
    }
    let buffer_w = pix.width();

    // 1. The reference rounded rect, in C2's own terms.
    let mut alpha = vec![0u8; (size * size) as usize];
    let w = geom.reference_window();
    let shape = Rect { x: geom.margin() as i32, y: geom.margin() as i32, w, h: w };
    {
        let mut shape_pix = tiny_skia::Pixmap::new(size, size).expect("texture size is non-zero");
        {
            let mut view = shape_pix.as_mut();
            crate::chrome::fill_rect(&mut view, shape, Rgba::opaque(0xff, 0xff, 0xff));
            corners::apply_rounding(
                &mut view,
                shape,
                &corners::quadrant_mask(geom.radius()),
                CornerRounding::ALL,
            );
        }
        for (dst, px) in alpha.iter_mut().zip(shape_pix.pixels()) {
            *dst = px.alpha();
        }
    }

    // 1b. The **caster**: the same shape, shifted *up* by `offset_y`.
    //
    //     A drop shadow is the blurred silhouette **minus the thing casting
    //     it**, and the caster is not the silhouette: `root_translation`
    //     slides the ring down by `offset_y`, so relative to the texture the
    //     window sits `offset_y` above the shape.
    //
    //     Without this subtraction the texture is **solid inside the
    //     silhouette**, and the four corner slices carry `radius` of that
    //     solid interior inward (C3's own design -- it is what puts shadow
    //     behind a rounded corner). An opaque window hides it; a window mid
    //     **fade** does not, and it showed as a hard-edged square at each
    //     corner for the length of every transition. Square because a slice
    //     destination is a rectangle, so the ink's inner boundary is the
    //     slice's straight edge rather than the arc.
    //
    //     Subtracting the caster rather than the silhouette is what keeps
    //     §12.1's bottom band: the rows between the caster's bottom and the
    //     silhouette's are genuinely un-cast, so they keep full ink, and the
    //     arithmetic lands exactly -- the caster ends at row
    //     `outset + reference_window - offset_y`, which is precisely where the
    //     bottom slice starts sampling.
    let mut caster = vec![0u8; alpha.len()];
    {
        let off = offset_y.max(0) as u32;
        let row = size as usize;
        for y in 0..size {
            let src_y = y + off;
            if src_y < size {
                let (s0, d0) = ((src_y as usize) * row, (y as usize) * row);
                caster[d0..d0 + row].copy_from_slice(&alpha[s0..s0 + row]);
            }
        }
    }

    // 2. Three separable box passes. Support is exactly 3 * b each side, so a
    //    pixel `margin` out from the shape is exactly 0 — no clipped tail, no
    //    seam where two stretched slices meet.
    let b = geom.box_radius();
    let mut scratch = vec![0u8; alpha.len()];
    for _ in 0..3 {
        box_blur_h(&alpha, &mut scratch, size, size, b);
        box_blur_v(&scratch, &mut alpha, size, size, b);
    }

    // 2b. Subtract the caster. Multiplying by its complement rather than
    //     thresholding keeps the arc's antialiasing intact: a half-covered
    //     edge texel keeps half its shadow, so there is no hard alpha step
    //     where the cut meets the blur.
    for (a, c) in alpha.iter_mut().zip(caster.iter()) {
        *a = ((*a as u32 * (255 - *c as u32)) / 255) as u8;
    }

    // 3. Premultiplied output in the display's channel order, into the
    //    buffer's top-left `size` square.
    let (r, g, bl) = to_ts_color(color);
    let out = pix.pixels_mut();
    for y in 0..size {
        for x in 0..size {
            let a = alpha[(y * size + x) as usize];
            let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            out[(y * buffer_w + x) as usize] =
                tiny_skia::PremultipliedColorU8::from_rgba(m(r), m(g), m(bl), a)
                    .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
    }
}

/// One horizontal box pass of radius `radius` (a `2*radius+1` tap mean).
/// Out-of-range taps read as 0, which is what makes the shadow fall off at the
/// texture border instead of smearing the edge pixel outward.
fn box_blur_h(src: &[u8], dst: &mut [u8], w: u32, h: u32, radius: u32) {
    let (w, r) = (w as i32, radius as i32);
    let taps = (2 * r + 1) as u32;
    for y in 0..h as i32 {
        let row = (y * w) as usize;
        // Running sum, seeded for x = 0 and slid one column at a time.
        let mut sum: u32 = 0;
        for x in -r..=r {
            if x >= 0 && x < w {
                sum += src[row + x as usize] as u32;
            }
        }
        for x in 0..w {
            dst[row + x as usize] = ((sum + taps / 2) / taps) as u8;
            let out = x - r;
            let inc = x + r + 1;
            if out >= 0 && out < w {
                sum -= src[row + out as usize] as u32;
            }
            if inc >= 0 && inc < w {
                sum += src[row + inc as usize] as u32;
            }
        }
    }
}

/// One vertical box pass. The transpose of [`box_blur_h`].
fn box_blur_v(src: &[u8], dst: &mut [u8], w: u32, h: u32, radius: u32) {
    let (wi, hi, r) = (w as i32, h as i32, radius as u32 as i32);
    let taps = (2 * r + 1) as u32;
    for x in 0..wi {
        let mut sum: u32 = 0;
        for y in -r..=r {
            if y >= 0 && y < hi {
                sum += src[(y * wi + x) as usize] as u32;
            }
        }
        for y in 0..hi {
            dst[(y * wi + x) as usize] = ((sum + taps / 2) / taps) as u8;
            let out = y - r;
            let inc = y + r + 1;
            if out >= 0 && out < hi {
                sum -= src[(out * wi + x) as usize] as u32;
            }
            if inc >= 0 && inc < hi {
                sum += src[(inc * wi + x) as usize] as u32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{SnapEdge, SnapFraction};

    fn geom() -> ShadowGeometry {
        ShadowGeometry::new(24, 12, 4)
    }

    fn texture_with_offset(geom: ShadowGeometry, offset: i32) -> tiny_skia::Pixmap {
        let s = geom.texture_size();
        let mut p = tiny_skia::Pixmap::new(s, s).unwrap();
        draw_texture(&mut p.as_mut(), geom, Rgba::opaque(0, 0, 0), offset);
        p
    }

    fn texture(geom: ShadowGeometry) -> tiny_skia::Pixmap {
        let s = geom.texture_size();
        let mut p = tiny_skia::Pixmap::new(s, s).unwrap();
        draw_texture(&mut p.as_mut(), geom, Rgba::opaque(0, 0, 0), OFFSET);
        p
    }

    /// The margin is snapped to a multiple of 3 so the blur support and the
    /// slice arithmetic are the same number by construction. If they drift,
    /// the texture stops being zero at its edge and every stretched slice
    /// grows a seam.
    #[test]
    fn shadow_geometry_ties_the_margin_to_the_blur_support() {
        for (requested, want_margin) in [(24u32, 24u32), (25, 24), (26, 24), (27, 27), (2, 0)] {
            let g = ShadowGeometry::new(requested, 12, 4);
            assert_eq!(g.margin(), want_margin, "requested={requested}");
            assert_eq!(g.box_radius() * 3, g.margin());
        }
        assert!(ShadowGeometry::new(0, 12, 4).is_empty());
        // C18: a corner reaches `margin + radius` inward, past the blur.
        assert_eq!(geom().corner(), 60);
        assert_eq!(geom().reference_window(), 121);
        assert_eq!(geom().texture_size(), 169);
        assert_eq!(geom().mid_texel(), 84);
    }

    /// The regression this task fixed, stated as its own claim: **there is no
    /// undarkened gap between the window's bottom edge and the shadow.**
    ///
    /// Measured on device as 4 rows of bare desktop under a popup, which is
    /// exactly `shadow_offset_y`. The tiling test above would not have caught
    /// it — the slices agreed with each other perfectly, and the gap was
    /// between the slices and the *window*.
    #[test]
    fn the_bottom_band_starts_at_the_windows_edge() {
        let g = geom();
        for offset in [0i32, 1, 4, 9] {
            for (w, h) in [(400u32, 300u32), (73, 71), (1919, 1079)] {
                let rect = Rect { x: 0, y: 0, w, h };
                let ss = slices(rect, g, offset);
                let bottom = ss
                    .iter()
                    .find(|s| s.pos == SlicePos::Bottom)
                    .expect("a bottom band exists at these sizes");
                // Window-local: the patch root sits at `-margin`, then the
                // whole ring is pushed down by `offset`.
                let m = g.margin() as i32;
                let top_of_band = bottom.dest.y - m + offset;
                assert_eq!(
                    top_of_band,
                    h as i32,
                    "{w}x{h} offset {offset}: {} rows of gap under the window",
                    top_of_band - h as i32
                );
            }
        }
    }

    /// A non-zero vertical offset, because that is where the bug lived: with
    /// `offset_y = 0` the bottom band needs no slack and the regression this
    /// test now covers is unreachable. The packaged value is 4.
    const OFFSET: i32 = 4;

    /// §7.1 — the eight destinations tile the inflated rect's **outside**
    /// exactly: no gaps, no overlaps, corners unscaled, edges stretched on one
    /// axis only. Run over a spread of sizes rather than one, because the
    /// interesting bugs live at the small end.
    ///
    /// **The covered region is not "everything but the centre hole" any more,
    /// and that is the point of this task rather than a relaxation.** An edge
    /// slice used to inherit the corner cell's `outset + radius` thickness, so
    /// the shadow reached `radius` *inside* the window along its whole
    /// perimeter. That ink is invisible under opaque content and shows through
    /// a **translucent** one -- which is what D2's fade makes every window and
    /// every popup, for the length of every transition. The corners still
    /// reach inward, because that is where the window's own pixels are rounded
    /// away and the shadow is wanted.
    /// C18: the operator's "white dot". The shadow sits `offset` below its
    /// window, so a window's rounded bottom corner begins `offset` rows above
    /// where a top-sized corner slice would start, and the part of its corner
    /// square outside the arc -- where the window's own pixels are rounded
    /// away and only the shadow can be -- had no slice. Every such pixel must
    /// be covered, for offsets below, equal to and above the radius.
    #[test]
    fn a_bottom_corner_has_shadow_everywhere_outside_its_arc() {
        for (margin, radius, offset) in
            [(24u32, 12u32, 4i32), (42, 14, 11), (48, 10, 16), (39, 14, 0)]
        {
            let g = ShadowGeometry::new(margin, radius, offset);
            let (w, h) = (300i32, 200i32);
            let ss = slices(Rect { x: 0, y: 0, w: w as u32, h: h as u32 }, g, offset);
            let m = g.margin() as i32;
            let r = g.radius() as i32;
            let covered = |wx: i32, wy: i32| {
                // Window-local to the shadow root's local space.
                let (x, y) = (wx + m, wy + m - offset);
                ss.iter().any(|s| {
                    x >= s.dest.x
                        && y >= s.dest.y
                        && x < s.dest.x + s.dest.w as i32
                        && y < s.dest.y + s.dest.h as i32
                })
            };
            for (cx, x0) in [(r, 0), (w - r, w - r)] {
                for wy in h - r..h {
                    for wx in x0..x0 + r {
                        let (dx, dy) = ((wx - cx) as f32 + 0.5, (wy - (h - r)) as f32 + 0.5);
                        if dx * dx + dy * dy > (r * r) as f32 {
                            assert!(
                                covered(wx, wy),
                                "margin {margin} radius {radius} offset {offset}: \
                                 ({wx}, {wy}) outside the bottom arc has no shadow slice"
                            );
                        }
                    }
                }
            }
        }
    }

    /// The shadow as Flatland draws it: each slice's sample stretched over its
    /// destination (a one-texel sample repeats; a corner is 1:1), as alpha, in
    /// the root's local space.
    fn compose(ss: &[ShadowSlice], pix: &tiny_skia::Pixmap, total_w: u32, total_h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (total_w * total_h) as usize];
        for sl in ss {
            for yy in 0..sl.dest.h as i32 {
                for xx in 0..sl.dest.w as i32 {
                    let sx = sl.sample.x + if sl.sample.w == 1 { 0 } else { xx };
                    let sy = sl.sample.y + if sl.sample.h == 1 { 0 } else { yy };
                    let a = pix.pixels()[(sy as u32 * pix.width() + sx as u32) as usize].alpha();
                    let (dx, dy) = ((sl.dest.x + xx) as u32, (sl.dest.y + yy) as u32);
                    out[(dy * total_w + dx) as usize] = a;
                }
            }
        }
        out
    }

    /// C18: the operator's "edge on the bottom shadow where it meets the
    /// corner". A stretched band repeats one converged texel, so a corner's
    /// inner column must already equal it -- or the shadow steps where they
    /// meet. Across every seam the composed shadow is continuous: along a seam
    /// the profile runs *parallel* to it, so the two sides must agree to a
    /// level, at every row (column) of the band. C3's corners reached only
    /// `radius` inward and stepped by tens of levels at the bottom.
    #[test]
    fn the_shadow_is_continuous_across_every_seam() {
        for (margin, radius, offset) in
            [(24u32, 12u32, 4i32), (54, 14, 16), (81, 20, 24), (39, 14, 0)]
        {
            let g = ShadowGeometry::new(margin, radius, offset);
            let pix = texture_with_offset(g, offset);
            let (w, h) = (2 * g.corner() + 50, 2 * g.corner() + 40);
            let ss = slices(Rect { x: 0, y: 0, w, h }, g, offset);
            let (tw, th) = (w + g.margin() * 2, h + g.margin() * 2);
            let ink = compose(&ss, &pix, tw, th);
            let at = |x: u32, y: u32| ink[(y * tw + x) as usize] as i32;
            let find = |pos| ss.iter().find(|s| s.pos == pos).copied().unwrap();
            let step = |a: i32, b: i32, what: &str| {
                assert!(
                    (a - b).abs() <= 1,
                    "margin {margin} radius {radius} offset {offset}: {what} steps {a} -> {b}"
                );
            };
            // Vertical seams: corner | top/bottom band, compared across x.
            for band in [SlicePos::Top, SlicePos::Bottom] {
                let b = find(band);
                let (x0, x1) = (b.dest.x as u32, (b.dest.x + b.dest.w as i32) as u32);
                for y in b.dest.y as u32..(b.dest.y + b.dest.h as i32) as u32 {
                    step(at(x0 - 1, y), at(x0, y), &format!("{band:?} left seam at row {y}"));
                    step(at(x1 - 1, y), at(x1, y), &format!("{band:?} right seam at row {y}"));
                }
            }
            // Horizontal seams: corner over / under a side band, across y.
            for band in [SlicePos::Left, SlicePos::Right] {
                let b = find(band);
                let (y0, y1) = (b.dest.y as u32, (b.dest.y + b.dest.h as i32) as u32);
                for x in b.dest.x as u32..(b.dest.x + b.dest.w as i32) as u32 {
                    step(at(x, y0 - 1), at(x, y0), &format!("{band:?} top seam at column {x}"));
                    step(at(x, y1 - 1), at(x, y1), &format!("{band:?} bottom seam at column {x}"));
                }
            }
        }
    }

    #[test]
    fn shadow_slices_tile_the_ring_exactly() {
        let g = geom();
        let pix = texture(g);
        for w in [1u32, 7, 24, 25, 71, 72, 73, 200, 401, 1919] {
            for h in [1u32, 7, 24, 25, 71, 72, 73, 200, 401, 1079] {
                let rect = Rect { x: 13, y: -7, w, h };
                let ss = slices(rect, g, OFFSET);
                let total_w = w + g.margin() * 2;
                let total_h = h + g.margin() * 2;

                // Every sample stays inside the texture. Leaving it is a
                // Flatland channel teardown, not a smear.
                let tex = g.texture_size();
                for s in &ss {
                    assert!(s.sample.x >= 0 && s.sample.y >= 0, "{w}x{h} {s:?}");
                    assert!(
                        s.sample.x as u32 + s.sample.w <= tex
                            && s.sample.y as u32 + s.sample.h <= tex,
                        "{w}x{h} sample leaves the texture: {s:?}"
                    );
                    // Corners are 1:1; edges stretch on exactly one axis.
                    match s.pos {
                        SlicePos::Top | SlicePos::Bottom => {
                            assert_eq!(s.sample.w, 1);
                            assert_eq!(s.sample.h, s.dest.h, "{w}x{h} {s:?} stretched vertically");
                        }
                        SlicePos::Left | SlicePos::Right => {
                            assert_eq!(s.sample.h, 1);
                            assert_eq!(
                                s.sample.w, s.dest.w,
                                "{w}x{h} {s:?} stretched horizontally"
                            );
                        }
                        _ => {
                            assert_eq!((s.sample.w, s.sample.h), (s.dest.w, s.dest.h), "{s:?}");
                        }
                    }
                }

                // Coverage: paint every destination into a grid and require
                // exactly one visit per cell outside the centre hole.
                let mut grid = vec![0u8; (total_w * total_h) as usize];
                for s in &ss {
                    for yy in s.dest.y..s.dest.y + s.dest.h as i32 {
                        for xx in s.dest.x..s.dest.x + s.dest.w as i32 {
                            assert!(
                                xx >= 0
                                    && yy >= 0
                                    && (xx as u32) < total_w
                                    && (yy as u32) < total_h,
                                "{w}x{h} destination leaves the ring: {s:?}"
                            );
                            grid[(yy as u32 * total_w + xx as u32) as usize] += 1;
                        }
                    }
                }
                let cw = g.corner().min(total_w / 2);
                let ch = g.corner().min(total_h / 2);
                // C18: the bottom corners, like the bottom band, absorb
                // `root_translation`'s downward shift.
                let ch_b = (ch + OFFSET as u32).min(total_h - ch);
                let ew = g.patch().edge().min(cw);
                let eh = g.patch().edge().min(ch);
                // The bottom band absorbs `root_translation`'s downward shift,
                // so it is thicker than the other three by exactly the offset.
                let eh_b = (g.patch().edge() + OFFSET as u32).min(ch_b);
                for yy in 0..total_h {
                    for xx in 0..total_w {
                        let in_corner_col = xx < cw || xx >= total_w - cw;
                        let in_corner_row = yy < ch || yy >= total_h - ch_b;
                        let in_edge_band_x = xx < ew || xx >= total_w - ew;
                        let in_edge_band_y = yy < eh || yy >= total_h - eh_b;
                        let covered = (in_corner_col && in_corner_row)
                            || (!in_corner_col && in_edge_band_y)
                            || (!in_corner_row && in_edge_band_x);
                        let n = grid[(yy * total_w + xx) as usize];
                        if covered {
                            assert_eq!(n, 1, "{w}x{h} covered ({xx}, {yy}) {n} times");
                        } else {
                            assert_eq!(n, 0, "{w}x{h} painted inside the window at ({xx}, {yy})");
                        }
                    }
                }

                // The claim that matters on screen: **no shadow ink lands
                // inside the window except within `radius` of a corner** (and
                // the `offset` rows the top band slides under it).
                //
                // C18 made it a claim about *ink* rather than slice extent:
                // the corners now reach `margin + radius` into the window so
                // their seams land where the blur has converged, and what
                // keeps that reach invisible is the caster subtraction
                // leaving the texture transparent there.
                //
                // Only where the patch is unclamped. A window shorter or
                // narrower than two corner cells cannot fit them, so `slices`
                // clamps them -- the documented small-window behaviour.
                let r = g.patch().radius as i32;
                if total_w >= 2 * g.corner() && total_h >= 2 * g.corner() + OFFSET as u32 {
                    let ink = compose(&ss, &pix, total_w, total_h);
                    let m = g.margin() as i32;
                    for yy in 0..total_h as i32 {
                        for xx in 0..total_w as i32 {
                            // Window-local: the root sits at `-margin`, then
                            // `root_translation` pushes it down by the offset.
                            let (wx, wy) = (xx - m, yy - m + OFFSET);
                            let inside = wx >= 0 && wy >= 0 && wx < w as i32 && wy < h as i32;
                            if !inside || ink[(yy as u32 * total_w + xx as u32) as usize] == 0 {
                                continue;
                            }
                            let near_corner_x = wx < r || wx >= w as i32 - r;
                            let near_corner_y = wy < r + OFFSET || wy >= h as i32 - r;
                            let under_top_band = wy < OFFSET;
                            assert!(
                                (near_corner_x && near_corner_y) || under_top_band,
                                "{w}x{h} shadow ink inside the window at ({wx}, {wy})"
                            );
                        }
                    }
                }
            }
        }
        assert!(
            slices(Rect { x: 0, y: 0, w: 400, h: 300 }, ShadowGeometry::new(0, 12, OFFSET), OFFSET)
                .is_empty()
        );
    }

    /// The destination is local and depends only on the size, which is the
    /// property that makes a move one `SetTranslation` instead of eight.
    #[test]
    fn shadow_slice_destinations_ignore_window_position() {
        let g = geom();
        let a = slices(Rect { x: 0, y: 0, w: 400, h: 300 }, g, OFFSET);
        let b = slices(Rect { x: -931, y: 617, w: 400, h: 300 }, g, OFFSET);
        assert_eq!(a, b);
        // ...and the root translation is where the position went.
        assert_eq!(root_translation(Rect { x: 100, y: 50, w: 4, h: 4 }, g, 4), (76, 30));
    }

    /// §7.2 — the texture is symmetric, decays outward, and is **exactly**
    /// zero at its outer edge. The last clause is why the blur is three boxes
    /// rather than a truncated Gaussian: a clipped tail shows as a seam
    /// wherever two stretched slices meet.
    #[test]
    fn shadow_texture_is_symmetric_and_zero_at_the_edge() {
        let g = geom();
        let p = texture(g);
        let s = g.texture_size();
        let a = |x: u32, y: u32| p.pixels()[(y * s + x) as usize].alpha();

        // Zero all the way round the border.
        for i in 0..s {
            assert_eq!(a(i, 0), 0, "top edge at {i}");
            assert_eq!(a(i, s - 1), 0, "bottom edge at {i}");
            assert_eq!(a(0, i), 0, "left edge at {i}");
            assert_eq!(a(s - 1, i), 0, "right edge at {i}");
        }
        // **Transparent in the middle**, which is the §12.2 change: a drop
        // shadow is the blurred silhouette *minus the thing casting it*, and
        // the middle is squarely under the caster. It used to be opaque, and
        // the corner slices carried `radius` of that solid interior inward --
        // invisible under an opaque window, and a hard-edged square at each
        // corner while one faded.
        assert_eq!(a(s / 2, s / 2), 0);

        // Horizontal symmetry survives; **vertical symmetry does not**, and
        // must not: the caster is subtracted `offset_y` above the silhouette,
        // so the texture is deliberately heavier below than above. Checked at
        // a zero offset, where the two become the same claim again.
        for y in 0..s {
            for x in 0..s {
                assert_eq!(a(x, y), a(s - 1 - x, y), "h-asymmetry at ({x}, {y})");
            }
        }
        {
            let flat = texture_with_offset(g, 0);
            let b = |x: u32, y: u32| flat.pixels()[(y * s + x) as usize].alpha();
            for y in 0..s {
                for x in 0..s {
                    assert_eq!(b(x, y), b(x, s - 1 - y), "v-asymmetry at ({x}, {y})");
                }
            }
        }

        // Monotone decay outward from the caster's edge along the horizontal
        // centre line. Inside the caster there is nothing left to decay.
        let mut previous = 255u8;
        for x in (0..g.margin()).rev() {
            let v = a(x, s / 2);
            assert!(v <= previous, "not decaying at x={x}: {previous} -> {v}");
            previous = v;
        }
        assert!(previous < 255);
    }

    /// The offset's asymmetry, stated on its own: an offset shadow keeps the
    /// band between the caster's bottom edge and the silhouette's, and that is
    /// what stops a gap appearing under the window (§12.1).
    #[test]
    fn the_offset_leaves_ink_below_the_caster_and_none_above_it() {
        let g = geom();
        let s = g.texture_size();
        let p = texture(g);
        let a = |x: u32, y: u32| p.pixels()[(y * s + x) as usize].alpha();
        let mid = s / 2;
        let caster_bottom = g.margin() + g.patch().reference_window() - OFFSET as u32;
        // Just below the caster: still inside the silhouette, so real ink.
        // Not 255 -- this is within the blur's support of the silhouette's own
        // bottom edge, so it is already on the falloff.
        assert!(a(mid, caster_bottom + 1) > 100, "no ink below the caster");
        // Inside it: cleared outright.
        assert_eq!(a(mid, caster_bottom - 5), 0);
        assert_eq!(a(mid, mid), 0);
    }

    /// C0 decisions 5 and 7 in one place. Black hides a channel swap
    /// perfectly, so the test uses a colour that does not.
    #[test]
    fn shadow_texture_is_premultiplied_in_the_display_channel_order() {
        let g = ShadowGeometry::new(6, 4, 4);
        let s = g.texture_size();
        let mut p = tiny_skia::Pixmap::new(s, s).unwrap();
        draw_texture(&mut p.as_mut(), g, Rgba::opaque(0xff, 0x00, 0x00), OFFSET);
        // The centre is subtracted now (§12.2), so the channel order is read
        // wherever ink survives: the most opaque texel outside the caster.
        let ink = p
            .pixels()
            .iter()
            .copied()
            .max_by_key(|px| px.alpha())
            .expect("the texture is non-empty");
        // Not necessarily 255: subtracting the caster scales the texels
        // nearest its antialiased boundary, and at this small geometry the
        // blur has not converged before the cut. Substantial ink is the claim.
        assert!(ink.alpha() > 128, "no substantial ink survives: {ink:?}");
        // True red must land in tiny-skia's blue byte, which B8G8R8A8 shows as
        // red (C0 decision 7), premultiplied by the alpha that survived.
        assert_eq!((ink.red(), ink.green(), ink.blue()), (0, 0, ink.alpha()));
        // No channel may exceed alpha anywhere (C0 decision 5).
        for px in p.pixels() {
            assert!(
                px.red() <= px.alpha() && px.green() <= px.alpha() && px.blue() <= px.alpha(),
                "not premultiplied: {px:?}"
            );
        }
    }

    /// §7.3 — the gating table over every A6 state and both modes.
    #[test]
    fn shadow_gating_is_floating_normal_or_snapped() {
        let snapped = WindowState::Snapped(SnapEdge::Left, SnapFraction::Half);
        for (state, want) in [
            (WindowState::Normal, true),
            (snapped, true),
            (WindowState::Maximized, false),
            (WindowState::Fullscreen, false),
            (WindowState::Minimized, false),
        ] {
            assert_eq!(casts_shadow(state, WindowMode::Floating), want, "floating {state:?}");
            // Tiled never casts one, whatever the state.
            assert!(!casts_shadow(state, WindowMode::Tiled), "tiled {state:?}");
        }
    }

    /// Focus elevation is perceptual in the theme and linear on the wire (C0
    /// decision 4), and the focused window is always the darker of the two.
    #[test]
    fn shadow_elevation_opacity_goes_through_the_c0_curve() {
        let focused = elevation_opacity(true, 0.45, 0.25);
        let unfocused = elevation_opacity(false, 0.45, 0.25);
        assert!(focused > unfocused);
        assert_eq!(focused, crate::render::color::perceptual_to_linear_alpha(0.45));
        assert_eq!(unfocused, crate::render::color::perceptual_to_linear_alpha(0.25));
        // Both stay inside the range Flatland accepts, whatever the theme says.
        for p in [-1.0f32, 0.0, 1.0, 2.0, f32::NAN] {
            let v = elevation_opacity(true, p, p);
            assert!((0.0..=1.0).contains(&v), "p={p} produced {v}");
        }
    }
}
