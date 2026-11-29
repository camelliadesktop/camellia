// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C21 -- rounded display corners: the pure half.
//!
//! The display's four corners are rounded and filled black, whatever the
//! mode, as on a MacBook. A rounded clip of the whole scene is not available
//! (Flatland's clip is rectangle-only), so the corners are **covered**: four
//! small images of the inverse of C2's corner mask, opaque black outside the
//! arc and clear inside it. One `2r x 2r` atlas holds the four orientations;
//! each image samples its quadrant and sits in its display corner.
//!
//! [`crate::display_corners`] owns the Flatland objects. Design:
//! [documentation/c19_defaults_round_2.md](../../../documentation/c19_defaults_round_2.md).

use tiny_skia::PixmapMut;

use crate::render::corners;

/// Largest radius, in device pixels, the atlas is allocated for: 32 design
/// pixels at 2.0. A larger request is clamped.
pub const MAX_DISPLAY_CORNER_PX: u32 = 64;

/// One corner: where its quadrant is in the atlas and where it goes on the
/// display, both `(x, y)` with side `radius`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CornerPlacement {
    pub sample: (u32, u32),
    pub dest: (i32, i32),
}

/// The four corners (top-left, top-right, bottom-left, bottom-right) of a
/// `width x height` display at `radius`. Quadrant `(qx, qy)` of the atlas is
/// the corner on that side.
pub fn placements(width: u32, height: u32, radius: u32) -> [CornerPlacement; 4] {
    let r = radius;
    let (w, h) = (width as i32, height as i32);
    let ri = r as i32;
    [
        CornerPlacement { sample: (0, 0), dest: (0, 0) },
        CornerPlacement { sample: (r, 0), dest: (w - ri, 0) },
        CornerPlacement { sample: (0, r), dest: (0, h - ri) },
        CornerPlacement { sample: (r, r), dest: (w - ri, h - ri) },
    ]
}

/// Draw the atlas for `radius` into the top-left `2r x 2r` of `pix` (cleared
/// first): premultiplied black at the alpha C2's mask cuts away, so the arc
/// is the same antialiased curve a window's corner is.
pub fn draw_atlas(pix: &mut PixmapMut<'_>, radius: u32) {
    for px in pix.pixels_mut() {
        *px = tiny_skia::PremultipliedColorU8::TRANSPARENT;
    }
    let r = radius.min(MAX_DISPLAY_CORNER_PX);
    if r == 0 || pix.width() < 2 * r || pix.height() < 2 * r {
        return;
    }
    let mask = corners::quadrant_mask(r);
    let stride = pix.width();
    let pixels = pix.pixels_mut();
    for qy in 0..2 {
        for qx in 0..2 {
            for y in 0..r {
                for x in 0..r {
                    // The mask is the top-left quadrant; mirror it into the
                    // others so each arc bows toward its display corner.
                    let mx = if qx == 0 { x } else { r - 1 - x };
                    let my = if qy == 0 { y } else { r - 1 - y };
                    let a = 255 - mask.alpha_at(mx, my);
                    let (px, py) = (qx * r + x, qy * r + y);
                    pixels[(py * stride + px) as usize] =
                        tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, a).unwrap();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas(r: u32) -> tiny_skia::Pixmap {
        let mut p = tiny_skia::Pixmap::new(2 * r, 2 * r).unwrap();
        draw_atlas(&mut p.as_mut(), r);
        p
    }

    /// Each quadrant is black at its display corner and clear toward the
    /// display's inside, and the four are mirror images.
    #[test]
    fn each_quadrant_is_black_at_its_corner_and_clear_inside() {
        let r = 16;
        let p = atlas(r);
        let a = |x: u32, y: u32| p.pixels()[(y * 2 * r + x) as usize].alpha();
        // The display corner of each quadrant: its outermost texel.
        assert_eq!(a(0, 0), 255);
        assert_eq!(a(2 * r - 1, 0), 255);
        assert_eq!(a(0, 2 * r - 1), 255);
        assert_eq!(a(2 * r - 1, 2 * r - 1), 255);
        // The texel at each quadrant's inner corner is inside the arc.
        assert_eq!(a(r - 1, r - 1), 0);
        assert_eq!(a(r, r - 1), 0);
        assert_eq!(a(r - 1, r), 0);
        assert_eq!(a(r, r), 0);
        for y in 0..r {
            for x in 0..r {
                let tl = a(x, y);
                assert_eq!(tl, a(2 * r - 1 - x, y), "top-right mirrors at ({x}, {y})");
                assert_eq!(tl, a(x, 2 * r - 1 - y), "bottom-left mirrors at ({x}, {y})");
                assert_eq!(tl, a(2 * r - 1 - x, 2 * r - 1 - y), "bottom-right mirrors");
                // Black only: premultiplied colour is zero at every alpha.
                let px = p.pixels()[(y * 2 * r + x) as usize];
                assert_eq!((px.red(), px.green(), px.blue()), (0, 0, 0));
            }
        }
    }

    /// The cover is exactly the complement of a window corner of the same
    /// radius: what C2 cuts away from a window, this paints black.
    #[test]
    fn the_cover_is_the_complement_of_c2s_mask() {
        let r = 12;
        let p = atlas(r);
        let mask = corners::quadrant_mask(r);
        for y in 0..r {
            for x in 0..r {
                let cover = p.pixels()[(y * 2 * r + x) as usize].alpha();
                assert_eq!(cover as u32 + mask.alpha_at(x, y) as u32, 255, "({x}, {y})");
            }
        }
    }

    #[test]
    fn corners_sit_in_the_display_corners() {
        let p = placements(1920, 1080, 16);
        assert_eq!(p[0], CornerPlacement { sample: (0, 0), dest: (0, 0) });
        assert_eq!(p[1], CornerPlacement { sample: (16, 0), dest: (1904, 0) });
        assert_eq!(p[2], CornerPlacement { sample: (0, 16), dest: (0, 1064) });
        assert_eq!(p[3], CornerPlacement { sample: (16, 16), dest: (1904, 1064) });
    }

    #[test]
    fn a_zero_radius_draws_nothing_and_an_oversized_one_is_clamped() {
        let mut p = tiny_skia::Pixmap::new(8, 8).unwrap();
        draw_atlas(&mut p.as_mut(), 0);
        assert!(p.pixels().iter().all(|px| px.alpha() == 0));
        let big = MAX_DISPLAY_CORNER_PX * 2;
        let mut p =
            tiny_skia::Pixmap::new(2 * MAX_DISPLAY_CORNER_PX, 2 * MAX_DISPLAY_CORNER_PX).unwrap();
        draw_atlas(&mut p.as_mut(), big);
        assert_eq!(p.pixels()[0].alpha(), 255, "clamped, still drawn");
    }
}
