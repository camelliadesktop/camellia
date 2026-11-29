// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C3 + C5 — the nine-patch arithmetic, shared by the drop shadow and the
//! accent border ring.
//!
//! Flatland has no nine-slice primitive, but it has `SetImageSampleRegion` +
//! `SetImageDestinationSize`, so a small pre-rendered texture can be stretched
//! around a window of any size: four corners sampled 1:1 and four one-pixel
//! strips stretched along one axis each. This module is the **single
//! implementation** of that arithmetic (C5 §7.1) — it was extracted from C3
//! rather than copied, so the two consumers cannot drift apart and C3's
//! property test covers both.
//!
//! One field separates them:
//!
//! - **C3's shadow** is `outset = margin`: a ring of pixels *outside* the
//!   window, reaching `radius` inward so there is shadow behind a rounded
//!   corner.
//! - **C5's ring** is `outset = 0`: a band *inside* the window rect, filling
//!   the gutter a floating window already reserves.
//!
//! Everything here is pure. The sample rects in particular are worth testing
//! off device: `SetImageSampleRegion` **errors** if a rect leaves the image
//! (`flatland.fidl:888-905`), so an off-by-one is a channel teardown, not a
//! visual smear.

use crate::layout::Rect;

/// The eight ring slices, in a fixed order. Index order is the order
/// [`slices`] returns and the order the Flatland adapters create their images
/// in, so a slice's index is stable for the lifetime of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SlicePos {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl SlicePos {
    pub const ALL: [SlicePos; 8] = [
        SlicePos::TopLeft,
        SlicePos::Top,
        SlicePos::TopRight,
        SlicePos::Left,
        SlicePos::Right,
        SlicePos::BottomLeft,
        SlicePos::Bottom,
        SlicePos::BottomRight,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).expect("ALL is exhaustive")
    }
}

/// One nine-patch slice: where to sample the shared texture, and where to put
/// it in the patch root's **local** coordinate space.
///
/// `dest` is local on purpose — it depends only on the window's size, never on
/// its position, which is what makes a move one `SetTranslation` on the parent
/// instead of eight on the children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    pub pos: SlicePos,
    pub sample: Rect,
    pub dest: Rect,
}

/// A nine-patch's shape parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NineSlice {
    /// How far the patch extends **outward** from the window rect, in
    /// physical pixels. C3's blur margin; 0 for C5's inward ring.
    pub outset: u32,
    /// C2's corner radius: the shape baked into the texture.
    pub radius: u32,
    /// How far the **corner** slices reach *inward* from the rect's edge.
    ///
    /// At least `radius`, which is what puts shadow behind a rounded corner
    /// and gives the ring its corner arc. For a shadow it is also at least
    /// the vertical offset: the bottom band has to reach `outset + offset_y`
    /// back up to the window's edge (§12.1), and it cannot be taller than the
    /// corner cell it sits beside. With `radius = 12` the cell had room; with
    /// a theme's `radius = 2` it did not, and the bottom row of the shadow
    /// started three pixels below the window -- a strip of desktop between a
    /// window and its own shadow, found under a light theme where the two are
    /// the same colour and the gap reads as the ring floating.
    pub inward: u32,
    /// Whether the four **straight-edge** slices reach `radius` inward too.
    ///
    /// True for C5's ring, whose entire body is inside the rect. **False for
    /// C3's shadow**, and that is not a tidiness point: an edge slice
    /// inherited the corner cell's `outset + radius` thickness, so the shadow
    /// reached `radius` inside the window along its whole perimeter. A window
    /// is opaque right up to its boundary on a straight edge, so that ink is
    /// invisible -- until the content is **translucent**, which is exactly
    /// what D2's fade makes it. The symptom was a dark rectangle inset by
    /// `radius`, on every window and every popup, for the length of every
    /// fade-in and fade-out.
    ///
    /// It cannot be derived from `outset`: the ring has `outset = 0` and
    /// *must* keep its inward reach, so deriving it would delete the ring.
    pub edge_reaches_inward: bool,
}

impl NineSlice {
    /// C5's accent ring: no outset, and the straight edges are the ring.
    pub fn ring(radius: u32) -> Self {
        Self { outset: 0, radius, inward: radius, edge_reaches_inward: true }
    }

    /// C3's drop shadow: `outset` outside the rect, reaching inward at the
    /// **corners only**.
    ///
    /// C18: the reach is `radius + outset`, so that **every seam lands where
    /// the blur has converged**. A corner slice meets a stretched band at its
    /// inner edge, and the band repeats one converged texel; for the two to
    /// agree, the corner's inner column (row) must see a straight edge across
    /// the blur's whole `outset` support -- past the arc (`radius`), then a
    /// full support beyond it. C3 reached only `radius` (or `offset_y`): the
    /// corner's inner column was still in the blur's falloff from the side
    /// edge, lighter than the band, and showed as a step where the bottom band
    /// met each bottom corner -- worst at the bottom, where the offset makes
    /// the ink strongest. The extra reach is free inside the window: the
    /// texture is transparent under the caster (C3 §12.2). `offset_y` stays a
    /// floor so the bottom row can always climb back to the window's edge.
    pub fn shadow(outset: u32, radius: u32, offset_y: i32) -> Self {
        let inward = (radius + outset).max(offset_y.max(0) as u32);
        Self { outset, radius, inward, edge_reaches_inward: false }
    }

    /// `true` when this patch has no pixels at all.
    pub fn is_empty(self) -> bool {
        self.outset == 0 && self.inward == 0
    }

    /// Corner extent: outward by `outset`, inward by `inward`.
    pub fn corner(self) -> u32 {
        self.outset + self.inward
    }

    /// Straight-edge thickness: the full corner extent for a patch drawn
    /// inside the rect, and the outset alone for one drawn outside it.
    pub fn edge(self) -> u32 {
        if self.edge_reaches_inward { self.corner() } else { self.outset }
    }

    /// Side of the **reference window** baked into the texture.
    ///
    /// It is `2 * corner + 1`, not the smallest well-formed rounded rect, and
    /// for C3 the difference is not cosmetic: the blur reaches `outset` in
    /// from every edge, so a reference window that is merely `2 * radius + 1`
    /// wide has its own centre washed out by its opposite side, and the ring's
    /// inner boundary comes out translucent instead of solid. At this size the
    /// centre is `corner` from each edge, which exceeds the blur support, so
    /// the middle is exactly opaque and the one-pixel strip the stretched
    /// slices sample carries the converged straight-edge profile.
    pub fn reference_window(self) -> u32 {
        self.corner() * 2 + 1
    }

    /// Edge length of the square texture: the reference window plus the outset
    /// on each side.
    pub fn texture_size(self) -> u32 {
        self.reference_window() + self.outset * 2
    }

    /// Index of the one-pixel straight-edge strip the stretched slices sample:
    /// the texture's exact centre.
    pub fn mid_texel(self) -> u32 {
        self.outset + self.corner()
    }
}

/// The nine-patch slices for a window at `rect`, or an empty vec for an empty
/// geometry.
///
/// The eight destinations tile the whole inflated rect exactly — no gaps, no
/// overlaps — which is asserted over random rects by a property test, because
/// a sample rect that leaves the texture is a Flatland channel teardown rather
/// than a visual smear.
///
/// **Small windows.** When the inflated rect is narrower (or shorter) than two
/// corners, the corner extent is clamped per axis and sampled from its
/// **outer** edge: the outer silhouette is what the eye reads, so the inner
/// half is what gets clipped. The stretched edge slices then have zero extent
/// and are dropped.
pub fn slices(rect: Rect, geom: NineSlice, offset_y: i32) -> Vec<Slice> {
    if geom.is_empty() {
        return Vec::new();
    }
    let c = geom.corner();
    let tex = geom.texture_size();
    let total_w = rect.w + geom.outset * 2;
    let total_h = rect.h + geom.outset * 2;
    // Clamp so two corners always fit; `mid` is whatever is left over.
    let cw = c.min(total_w / 2);
    let ch = c.min(total_h / 2);
    if cw == 0 || ch == 0 {
        return Vec::new();
    }
    // C18: **the bottom corners absorb the offset too.** The window sits
    // `offset_y` above the shadow's bottom, so its rounded bottom corner
    // begins `offset_y` rows above where a corner as tall as the top one would
    // start -- and that strip (inside the window's bounding box, outside its
    // arc) was covered by no slice at all: bare desktop in the corner, the
    // "white dot" a strong light-mode shadow showed. The texture holds the
    // rows: they are its own bottom corner region, down to the caster's arc.
    let off = offset_y.max(0) as u32;
    let ch_b = if geom.edge_reaches_inward { ch } else { (ch + off).min(total_h - ch) };
    let mid_w = total_w - cw * 2;
    let mid_h = total_h - ch - ch_b;
    // Straight-edge thickness. For a shadow this is the outset alone, so the
    // edge slices stop at the rect's boundary instead of reaching `radius`
    // inside it; for a ring it is the whole corner extent and everything below
    // reduces to the original arithmetic exactly (`ew == cw`, `eh == ch`).
    let ew = geom.edge().min(cw);
    let eh = geom.edge().min(ch);
    // **The bottom band absorbs the offset.** `root_translation` shifts the
    // whole ring down by `offset_y`, so a band that merely hugs the inflated
    // rect's bottom starts `offset_y` *below* the window and leaves that many
    // rows of undarkened desktop between the two -- measured at 4 px of bare
    // `#808080` under a popup, with the shadow's strongest falloff pushed past
    // it. The old geometry hid this: the band was `outset + radius` thick and
    // began *above* the window's bottom edge, so it silently had `radius`
    // pixels of slack to spend on the offset. Removing the inward reach
    // (§12) removed the slack with it, which is why one fix produced the
    // other's symptom.
    let eh_b = if geom.edge_reaches_inward { eh } else { (geom.edge() + off).min(ch_b) };

    // Sample origins. The left/top corners keep their outer edge at 0; the
    // right/bottom ones keep theirs at the texture edge, so clamping eats the
    // inner half of the corner rather than the blurred outer falloff.
    let sx_l = 0;
    let sx_r = (tex - cw) as i32;
    let sy_t = 0;
    let sy_b = (tex - ch_b) as i32;
    // The one-pixel straight edge sits at the texture's exact centre, where
    // the blur has converged to the straight-edge profile.
    let mid_x = geom.mid_texel() as i32;
    let mid_y = geom.mid_texel() as i32;

    // Destination origins, in the shadow root's local space.
    let dx_l = 0;
    let dx_m = cw as i32;
    let dx_r = (cw + mid_w) as i32;
    let dy_t = 0;
    let dy_m = ch as i32;
    let dy_b = (ch + mid_h) as i32;

    let mut out: Vec<Slice> = Vec::with_capacity(8);
    let mut push = |pos, sample: Rect, dest: Rect| {
        if dest.w > 0 && dest.h > 0 {
            out.push(Slice { pos, sample, dest });
        }
    };
    push(
        SlicePos::TopLeft,
        Rect { x: sx_l, y: sy_t, w: cw, h: ch },
        Rect { x: dx_l, y: dy_t, w: cw, h: ch },
    );
    push(
        SlicePos::Top,
        Rect { x: mid_x, y: sy_t, w: 1, h: eh },
        Rect { x: dx_m, y: dy_t, w: mid_w, h: eh },
    );
    push(
        SlicePos::TopRight,
        Rect { x: sx_r, y: sy_t, w: cw, h: ch },
        Rect { x: dx_r, y: dy_t, w: cw, h: ch },
    );
    push(
        SlicePos::Left,
        Rect { x: sx_l, y: mid_y, w: ew, h: 1 },
        Rect { x: dx_l, y: dy_m, w: ew, h: mid_h },
    );
    push(
        SlicePos::Right,
        // Both the sample and the destination hug the **outer** edge, which is
        // what `cw - ew` shifts them by: a thinner edge slice loses its inner
        // half, never its outer one.
        Rect { x: (tex - ew) as i32, y: mid_y, w: ew, h: 1 },
        Rect { x: dx_r + (cw - ew) as i32, y: dy_m, w: ew, h: mid_h },
    );
    push(
        SlicePos::BottomLeft,
        Rect { x: sx_l, y: sy_b, w: cw, h: ch_b },
        Rect { x: dx_l, y: dy_b, w: cw, h: ch_b },
    );
    push(
        SlicePos::Bottom,
        // The extra `offset_y` rows come from the reference window's solid
        // interior, above the falloff -- which is right: immediately under an
        // offset shadow's window the ink is at full strength.
        Rect { x: mid_x, y: (tex - eh_b) as i32, w: 1, h: eh_b },
        Rect { x: dx_m, y: dy_b + (ch_b - eh_b) as i32, w: mid_w, h: eh_b },
    );
    push(
        SlicePos::BottomRight,
        Rect { x: sx_r, y: sy_b, w: cw, h: ch_b },
        Rect { x: dx_r, y: dy_b, w: cw, h: ch_b },
    );
    out
}

/// The shadow root's translation for a window at `rect`: the inflated rect's
/// top-left, pushed down by `offset_y`.
///
/// The offset lives here and nowhere else. Translating the whole ring is
/// exactly how an offset shadow behaves — the top band slides under the window
/// and the bottom extends past it — so it costs no extra geometry and no
/// second texture.
pub fn root_translation(rect: Rect, geom: NineSlice, offset_y: i32) -> (i32, i32) {
    (rect.x - geom.outset as i32, rect.y - geom.outset as i32 + offset_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bug a light theme found (G3, 2026-09-12): with `radius < offset_y`
    /// the bottom row of the shadow started `offset_y - radius` pixels below
    /// the window, because the band could reach no further up than the corner
    /// cell was tall. Under a light theme the window and the desktop are the
    /// same colour, so the gap read as the ring floating above the window.
    #[test]
    fn the_shadows_bottom_row_reaches_the_window_edge_when_the_radius_is_small() {
        let rect = Rect { x: 100, y: 100, w: 400, h: 300 };
        for (radius, offset) in [(2u32, 5i32), (0, 4), (12, 4), (2, 0)] {
            let geom = NineSlice::shadow(27, radius, offset);
            let (_, root_y) = root_translation(rect, geom, offset);
            let all = slices(rect, geom, offset);
            let bottom = all.iter().find(|s| s.pos == SlicePos::Bottom).expect("a bottom band");
            assert_eq!(
                root_y + bottom.dest.y,
                rect.y + rect.h as i32,
                "radius {radius}, offset {offset}: the band must start at the window's edge"
            );
            let corner =
                all.iter().find(|s| s.pos == SlicePos::BottomLeft).expect("a bottom-left corner");
            assert!(
                root_y + corner.dest.y <= rect.y + rect.h as i32,
                "radius {radius}, offset {offset}: the corner cell must not start below the window"
            );
        }
    }

    /// The ring's reach is its radius and nothing else.
    #[test]
    fn a_ring_reaches_exactly_its_radius_inward() {
        assert_eq!(NineSlice::ring(2).corner(), 2);
        // C18: a shadow's corner reaches past the blur, `outset + radius` in.
        assert_eq!(NineSlice::shadow(24, 2, 4).corner(), 50, "24 out, 24 + 2 in");
        assert_eq!(NineSlice::shadow(24, 12, 4).corner(), 60, "24 out, 24 + 12 in");
        assert_eq!(NineSlice::shadow(3, 2, 30).corner(), 33, "3 out, the offset's 30 in");
    }
}
