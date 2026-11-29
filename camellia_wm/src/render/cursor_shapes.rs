// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4.1 — the cursor shape atlas: pure vector geometry plus its metadata.
//!
//! Every [`CursorShape`] occupies one fixed-size cell of a single-row atlas.
//! The WM rasterizes the whole atlas **once at bring-up** into one Flatland
//! image ([`crate::cursor`]); a runtime shape change is then a single
//! `SetImageSampleRegion` over that image — zero raster, zero allocation.
//!
//! This replaces the design doc's "bake the pixels offline with
//! `gen_cursor_atlas.py`" plan. `camellia_wm` already links tiny-skia for
//! chrome, so describing the shapes as geometry here costs a few milliseconds
//! at start-up instead of ~200 KB of `[u8; N]` literal in the tree, and leaves
//! the shapes theme-able for G3. Rationale in full:
//! [documentation/g4_wm_cursor.md](../../../documentation/g4_wm_cursor.md) §7.5.
//!
//! The layout half of this module is pure and unit-tested off-device; only
//! [`draw_atlas`] touches tiny-skia, and it too is testable (it writes into a
//! caller-owned pixmap).

use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::chrome::Rgba;
use crate::render::color::to_ts_color;
use crate::render::hover::CursorShape;

/// Edge length of one atlas cell, in **design units**. Sized for the tallest
/// shape (the arrow, ~21 px) plus its outline and shadow margin.
///
/// G1: the atlas is baked at `CELL * scale` and the geometry below is drawn
/// through a matching `Transform::from_scale`, so a scaled cursor is
/// *regenerated*, never stretched. Every function here therefore takes the
/// scale; the shape geometry itself stays in cell coordinates, where it is
/// readable and testable.
pub const CELL: u32 = 28;

/// The atlas cell edge, in device pixels, at `scale`.
pub fn cell(scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return CELL;
    }
    (CELL as f32 * scale).round().max(1.0) as u32
}

/// Colours the shapes are drawn with. Held as data so G3's theming pipeline can
/// restyle the atlas without touching geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorStyle {
    /// The body of the cursor.
    pub fill: Rgba,
    /// The contrast ring around the body, so the cursor stays visible over
    /// content of either polarity.
    pub outline: Rgba,
    /// Soft drop shadow, offset down-right.
    pub shadow: Rgba,
}

impl Default for CursorStyle {
    fn default() -> Self {
        Self {
            fill: Rgba::opaque(0x17, 0x17, 0x17),
            outline: Rgba::opaque(0xff, 0xff, 0xff),
            shadow: Rgba { r: 0, g: 0, b: 0, a: 0x45 },
        }
    }
}

/// Outline stroke width, in pixels. Centred on the silhouette, so half of it
/// lands outside — that is the visible white ring.
const OUTLINE_W: f32 = 2.2;
/// Shadow offset, in pixels.
const SHADOW_DX: f32 = 0.8;
const SHADOW_DY: f32 = 1.4;

/// One shape's placement in the atlas, plus its hotspot.
///
/// `x`/`y`/`w`/`h` are the sample region in atlas pixels; `hot_x`/`hot_y` are
/// the hotspot **relative to the slice origin**, i.e. the offset the WM
/// subtracts from the pointer position when translating the cursor transform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapeSlice {
    pub shape: CursorShape,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub hot_x: u32,
    pub hot_y: u32,
}

/// Atlas dimensions: one row of [`cell`]-sized cells, one per shape.
pub fn atlas_size(scale: f32) -> (u32, u32) {
    let c = cell(scale);
    (c * CursorShape::ALL.len() as u32, c)
}

/// Where each shape lives, in atlas order.
pub fn atlas_layout(scale: f32) -> Vec<ShapeSlice> {
    CursorShape::ALL.iter().map(|&shape| slice_for(shape, scale)).collect()
}

/// The slice for one shape. Total — every [`CursorShape`] has a cell.
pub fn slice_for(shape: CursorShape, scale: f32) -> ShapeSlice {
    let (hot_x, hot_y) = hotspot(shape);
    let c = cell(scale);
    // The hotspot scales with the cell, and is clamped inside it: a scaled
    // atlas with an unscaled hotspot is a plausible bug with a three-pixel
    // symptom, and the cursor would point next to what it is over.
    let s = c as f32 / CELL as f32;
    ShapeSlice {
        shape,
        x: c * shape.index() as u32,
        y: 0,
        w: c,
        h: c,
        hot_x: ((hot_x as f32 * s).round() as u32).min(c.saturating_sub(1)),
        hot_y: ((hot_y as f32 * s).round() as u32).min(c.saturating_sub(1)),
    }
}

/// The hotspot inside a cell. The arrow points from its tip; the bidirectional
/// and omnidirectional shapes act from their centre; the I-beam from its
/// middle; the hand from its fingertip.
fn hotspot(shape: CursorShape) -> (u32, u32) {
    let c = CELL / 2;
    match shape {
        CursorShape::Arrow => (MARGIN as u32, MARGIN as u32),
        CursorShape::Hand => (c - 3, MARGIN as u32),
        CursorShape::ResizeH
        | CursorShape::ResizeV
        | CursorShape::ResizeNwse
        | CursorShape::ResizeNesw
        | CursorShape::Move
        | CursorShape::Text => (c, c),
    }
}

/// Blank border inside each cell, leaving room for the outline stroke and the
/// shadow so neighbouring cells never bleed into one another's sample region.
const MARGIN: f32 = 3.0;

// --- geometry ----------------------------------------------------------

/// The silhouette of one shape, in cell-local coordinates (origin at the
/// cell's top-left, extent [`CELL`] x [`CELL`]). Returned as closed polylines
/// so the caller can fill and stroke the same path.
///
/// Kept separate from rasterization so the geometry is inspectable by unit
/// tests without a pixmap.
pub fn shape_polygons(shape: CursorShape) -> Vec<Vec<(f32, f32)>> {
    let c = CELL as f32 / 2.0;
    let lo = MARGIN;
    let hi = CELL as f32 - MARGIN;
    let span = hi - c - 0.5;
    match shape {
        // Modern Adwaita dark `left_ptr`: crisp top-left tip, sleek right wing,
        // subtle concave shoulder, and a tapered stem with a rounded base.
        CursorShape::Arrow => vec![vec![
            (lo + 0.5, lo),
            (lo + 12.2, lo + 11.7),
            (lo + 7.4, lo + 12.2),
            (lo + 10.0, lo + 18.4),
            (lo + 9.4, lo + 19.6),
            (lo + 7.9, lo + 20.1),
            (lo + 6.9, lo + 19.3),
            (lo + 4.5, lo + 13.4),
            (lo + 0.5, lo + 16.4),
        ]],
        CursorShape::ResizeH => vec![double_arrow(c, c, span, 0.0)],
        CursorShape::ResizeV => vec![double_arrow(c, c, 0.0, span)],
        // Diagonals: the same double arrow, rotated 45 degrees about the
        // cell centre. NWSE runs top-left to bottom-right.
        CursorShape::ResizeNwse => {
            vec![rotate_about(&double_arrow(c, c, span, 0.0), c, c, 45.0)]
        }
        CursorShape::ResizeNesw => {
            vec![rotate_about(&double_arrow(c, c, span, 0.0), c, c, -45.0)]
        }
        // Four-way move: the horizontal and vertical double arrows, composited
        // as one unioned shape (all shadows, then outlines, then fills).
        CursorShape::Move => vec![double_arrow(c, c, span, 0.0), double_arrow(c, c, 0.0, span)],
        // Adwaita I-beam: slim vertical stem with flared serifs top and bottom.
        CursorShape::Text => {
            let half_w = 3.4;
            let stem = 0.9;
            vec![vec![
                (c - half_w, lo),
                (c + half_w, lo),
                (c + half_w, lo + 1.4),
                (c + stem + 0.7, lo + 1.7),
                (c + stem, lo + 2.5),
                (c + stem, hi - 2.5),
                (c + stem + 0.7, hi - 1.7),
                (c + half_w, hi - 1.4),
                (c + half_w, hi),
                (c - half_w, hi),
                (c - half_w, hi - 1.4),
                (c - stem - 0.7, hi - 1.7),
                (c - stem, hi - 2.5),
                (c - stem, lo + 2.5),
                (c - stem - 0.7, lo + 1.7),
                (c - half_w, lo + 1.4),
            ]]
        }
        // Adwaita-inspired pointing hand: rounded fingertip on the index
        // finger, stepped curled fingers, rounded palm, and angled thumb.
        CursorShape::Hand => {
            let fx = c - 3.0; // index finger centre-line
            vec![vec![
                (fx - 1.2, lo + 0.6),
                (fx, lo),
                (fx + 1.2, lo + 0.6),
                (fx + 1.6, lo + 1.8),
                (fx + 1.6, lo + 8.6),
                (fx + 3.0, lo + 8.0),
                (fx + 4.3, lo + 8.7),
                (fx + 5.7, lo + 8.6),
                (fx + 7.0, lo + 9.5),
                (fx + 8.0, lo + 10.6),
                (fx + 8.3, lo + 15.8),
                (fx + 7.2, lo + 19.2),
                (fx + 5.6, hi - 0.4),
                (fx - 0.6, hi - 0.4),
                (fx - 2.4, lo + 18.6),
                (fx - 4.5, lo + 14.4),
                (fx - 5.2, lo + 12.2),
                (fx - 4.4, lo + 10.8),
                (fx - 3.0, lo + 10.8),
                (fx - 1.6, lo + 12.2),
                (fx - 1.6, lo + 1.8),
            ]]
        }
    }
}

/// A double-headed arrow centred at `(cx, cy)`, reaching `(±ax, ±ay)` from the
/// centre. Exactly one of `ax`/`ay` is non-zero for the axis-aligned shapes.
fn double_arrow(cx: f32, cy: f32, ax: f32, ay: f32) -> Vec<(f32, f32)> {
    // Unit vector along the arrow, and its perpendicular.
    let len = (ax * ax + ay * ay).sqrt();
    let (ux, uy) = (ax / len, ay / len);
    let (px, py) = (-uy, ux);
    let head = 4.6; // length of each arrowhead
    let half_head = 3.8; // half-width of each arrowhead
    let half_bar = 1.4; // half-width of the shaft

    // Points are laid out from the +u tip, around the +p side, to the -u tip,
    // and back along the -p side.
    let at =
        |along: f32, across: f32| (cx + ux * along + px * across, cy + uy * along + py * across);
    vec![
        at(len, 0.0),
        at(len - head, half_head),
        at(len - head, half_bar),
        at(-(len - head), half_bar),
        at(-(len - head), half_head),
        at(-len, 0.0),
        at(-(len - head), -half_head),
        at(-(len - head), -half_bar),
        at(len - head, -half_bar),
        at(len - head, -half_head),
    ]
}

/// Rotate a polygon `degrees` about `(cx, cy)`.
fn rotate_about(poly: &[(f32, f32)], cx: f32, cy: f32, degrees: f32) -> Vec<(f32, f32)> {
    let r = degrees.to_radians();
    let (s, c) = (r.sin(), r.cos());
    poly.iter()
        .map(|&(x, y)| {
            let (dx, dy) = (x - cx, y - cy);
            (cx + dx * c - dy * s, cy + dx * s + dy * c)
        })
        .collect()
}

// --- rasterization -----------------------------------------------------

/// Draw the whole atlas into `pix`, which must be at least [`atlas_size`].
///
/// Each shape is drawn shadow → outline → fill, so the outline reads as a ring
/// around the body. Anti-aliased; tiny-skia writes premultiplied pixels, which
/// is what Flatland's `SrcOver` blend wants, and colours go through
/// [`to_ts_color`] for the B8G8R8A8 channel order (C0 decision 7).
pub fn draw_atlas(pix: &mut PixmapMut<'_>, style: CursorStyle, scale: f32) {
    // The cell may not be exactly `CELL * scale` after rounding, so the
    // geometry is scaled by the ratio the layout actually used rather than by
    // the requested factor -- otherwise a shape could overrun its own cell.
    let s = cell(scale) as f32 / CELL as f32;
    for slice in atlas_layout(scale) {
        let ox = slice.x as f32;
        let oy = slice.y as f32;
        let paths: Vec<tiny_skia::Path> = shape_polygons(slice.shape)
            .into_iter()
            .filter_map(|poly| {
                let scaled: Vec<(f32, f32)> = poly.iter().map(|&(x, y)| (x * s, y * s)).collect();
                build_path(&scaled, ox, oy)
            })
            .collect();
        // Draw all shadows, then all outlines, then all fills so multi-polygon
        // shapes (such as `Move`) composite as one seamless silhouette without
        // internal outline seams.
        let shadow_xform = Transform::from_translate(SHADOW_DX * s, SHADOW_DY * s);
        for path in &paths {
            fill_path(pix, path, style.shadow, shadow_xform);
        }
        let stroke = Stroke {
            width: OUTLINE_W * s,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        let outline_paint = paint_for(style.outline);
        for path in &paths {
            pix.stroke_path(path, &outline_paint, &stroke, Transform::identity(), None);
        }
        let fill_paint = paint_for(style.fill);
        for path in &paths {
            pix.fill_path(path, &fill_paint, FillRule::Winding, Transform::identity(), None);
        }
    }
}

fn build_path(poly: &[(f32, f32)], ox: f32, oy: f32) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let (x0, y0) = *poly.first()?;
    pb.move_to(ox + x0, oy + y0);
    for &(x, y) in &poly[1..] {
        pb.line_to(ox + x, oy + y);
    }
    pb.close();
    pb.finish()
}

fn paint_for(c: Rgba) -> Paint<'static> {
    let (r, g, b) = to_ts_color(c);
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, c.a);
    paint.anti_alias = true;
    paint
}

fn fill_path(pix: &mut PixmapMut<'_>, path: &tiny_skia::Path, c: Rgba, t: Transform) {
    let paint = paint_for(c);
    pix.fill_path(path, &paint, FillRule::Winding, t, None);
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Pixmap;

    /// G1: every atlas property must hold at every scale, not just at 1.0.
    /// The fractional entries are the interesting ones -- a cell edge that is
    /// not an integer multiple of `CELL` is where a shape can overrun its own
    /// cell.
    const SCALES: [f32; 4] = [1.0, 1.2, 1.5, 2.0];

    /// G4 §6 test 1: every shape has a slice and a hotspot, slices are
    /// disjoint, and every hotspot lies inside its own slice.
    #[test]
    fn atlas_metadata_is_sound() {
        for sc in SCALES {
            let layout = atlas_layout(sc);
            assert_eq!(layout.len(), CursorShape::ALL.len());
            let (aw, ah) = atlas_size(sc);

            for (i, s) in layout.iter().enumerate() {
                assert_eq!(s.shape, CursorShape::ALL[i], "atlas order matches CursorShape::ALL");
                assert_eq!(slice_for(s.shape, sc), *s, "slice_for agrees with the layout");
                // In bounds.
                assert!(
                    s.x + s.w <= aw && s.y + s.h <= ah,
                    "{:?} slice escapes the atlas",
                    s.shape
                );
                // Hotspot inside the slice.
                assert!(
                    s.hot_x < s.w && s.hot_y < s.h,
                    "{:?} hotspot ({}, {}) outside {}x{}",
                    s.shape,
                    s.hot_x,
                    s.hot_y,
                    s.w,
                    s.h
                );
            }
            // Pairwise disjoint.
            for (i, a) in layout.iter().enumerate() {
                for b in &layout[i + 1..] {
                    let disjoint = a.x + a.w <= b.x
                        || b.x + b.w <= a.x
                        || a.y + a.h <= b.y
                        || b.y + b.h <= a.y;
                    assert!(disjoint, "{:?} overlaps {:?}", a.shape, b.shape);
                }
            }
        }
    }

    /// G1: the cell grows with the scale, and the atlas with it.
    #[test]
    fn the_cell_grows_with_the_scale() {
        assert_eq!(cell(1.0), CELL);
        assert_eq!(cell(2.0), CELL * 2);
        assert_eq!(cell(1.5), 42);
        // An unusable factor is the identity, not a panic.
        assert_eq!(cell(0.0), CELL);
        assert_eq!(cell(f32::NAN), CELL);
        assert_eq!(atlas_size(2.0).1, CELL * 2);
    }

    #[test]
    fn every_shape_has_geometry_inside_its_cell() {
        for shape in CursorShape::ALL {
            let polys = shape_polygons(shape);
            assert!(!polys.is_empty(), "{shape:?} has no geometry");
            for poly in polys {
                assert!(poly.len() >= 3, "{shape:?} sub-path is not a polygon");
                for (x, y) in poly {
                    // Leave room for the outline stroke and shadow: geometry
                    // must stay strictly inside the cell with a pixel to spare.
                    assert!(x >= 0.5 && x <= CELL as f32 - 0.5, "{shape:?} x={x} escapes the cell");
                    assert!(y >= 0.5 && y <= CELL as f32 - 0.5, "{shape:?} y={y} escapes the cell");
                }
            }
        }
    }

    /// The rasterized atlas must actually contain ink in every cell, and none
    /// of it may bleed into a neighbouring cell's sample region — a bleed
    /// would show as a sliver of the wrong cursor at the edge of the shape.
    #[test]
    fn raster_fills_every_cell_without_bleeding() {
        for sc in SCALES {
            let (w, h) = atlas_size(sc);
            let mut pixmap = Pixmap::new(w, h).expect("atlas pixmap");
            draw_atlas(&mut pixmap.as_mut(), CursorStyle::default(), sc);
            let px = pixmap.pixels();

            for slice in atlas_layout(sc) {
                let mut ink = 0u32;
                for y in slice.y..slice.y + slice.h {
                    for x in slice.x..slice.x + slice.w {
                        if px[(y * w + x) as usize].alpha() > 0 {
                            ink += 1;
                        }
                    }
                }
                assert!(ink > 20, "{:?} cell is (nearly) empty: {ink} px", slice.shape);
            }
            // The column between two cells belongs to the right-hand cell's
            // sample region; a shape that leaked would put ink at x == slice.x
            // for a shape whose geometry starts at MARGIN.
            for slice in atlas_layout(sc).iter().skip(1) {
                for y in 0..h {
                    let a = px[(y * w + slice.x) as usize].alpha();
                    assert_eq!(a, 0, "{:?} has ink on its first column (bleed)", slice.shape);
                }
            }
        }
    }

    #[test]
    fn arrow_hotspot_lands_on_the_tip() {
        for sc in SCALES {
            let (w, h) = atlas_size(sc);
            let mut pixmap = Pixmap::new(w, h).expect("atlas pixmap");
            draw_atlas(&mut pixmap.as_mut(), CursorStyle::default(), sc);
            let slice = slice_for(CursorShape::Arrow, sc);
            // The tip is the arrow's own corner: there must be ink within a pixel
            // or two of the hotspot, or the cursor would visibly lag the pointer.
            let mut found = false;
            for dy in 0..4u32 {
                for dx in 0..4u32 {
                    let x = slice.x + slice.hot_x + dx;
                    let y = slice.y + slice.hot_y + dy;
                    if pixmap.pixels()[(y * w + x) as usize].alpha() > 0 {
                        found = true;
                    }
                }
            }
            assert!(found, "no ink near the arrow hotspot at scale {sc}");
        }
    }

    #[test]
    fn double_arrow_is_symmetric_about_its_centre() {
        let poly = double_arrow(14.0, 14.0, 10.0, 0.0);
        // Every point has a mirror across the centre.
        for &(x, y) in &poly {
            let (mx, my) = (28.0 - x, 28.0 - y);
            assert!(
                poly.iter().any(|&(px, py)| (px - mx).abs() < 1e-3 && (py - my).abs() < 1e-3),
                "({x}, {y}) has no mirror"
            );
        }
    }

    #[test]
    fn rotate_preserves_distance_from_the_centre() {
        let poly = double_arrow(14.0, 14.0, 10.0, 0.0);
        let rotated = rotate_about(&poly, 14.0, 14.0, 45.0);
        for (a, b) in poly.iter().zip(rotated.iter()) {
            let da = ((a.0 - 14.0).powi(2) + (a.1 - 14.0).powi(2)).sqrt();
            let db = ((b.0 - 14.0).powi(2) + (b.1 - 14.0).powi(2)).sqrt();
            assert!((da - db).abs() < 1e-3);
        }
    }
}
