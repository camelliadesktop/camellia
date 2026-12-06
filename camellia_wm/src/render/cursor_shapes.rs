// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4b — the cursor atlas: GNOME's Adwaita cursors, drawn from SVG.
//!
//! Every shape, and every frame of the two spinners, is one cell of a single
//! atlas image ([`crate::cursor`]). The cells are rasterized from the SVGs in
//! `camellia_wm/cursors/` (GNOME's own art, cut from its sheet unchanged; see
//! that directory's README) with resvg, at the pointer size times the display
//! scale, so the cursor is regenerated -- never stretched -- at every size.
//! A shape change or a spinner frame is then one `SetImageSampleRegion`.
//!
//! The layout half (sizes, the grid, slices, hotspots) is pure and unit-tested
//! off-device. [`CursorArt`] parses the SVGs and [`CursorArt::raster`] draws
//! them into a caller-owned buffer; it runs off the WM's loop (G4b §3.2).
//!
//! Design: [documentation/g4b_app_cursor_shapes.md](../../../documentation/g4b_app_cursor_shapes.md).

use std::collections::HashMap;

use anyhow::{Context as _, Error, anyhow};
use resvg::{tiny_skia, usvg};

use crate::render::hover::CursorShape;

/// The design size of every cursor SVG: GNOME's 24-unit slices.
pub const DESIGN: u32 = 24;

/// The pointer size setting (`input.pointer_size`, G4b §6). Logical sizes,
/// multiplied by the display scale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerSize {
    Small,
    /// Adwaita's own size.
    #[default]
    Regular,
    Large,
    ExtraLarge,
}

impl PointerSize {
    /// The cursor's edge in logical pixels.
    pub fn units(self) -> u32 {
        match self {
            PointerSize::Small => 20,
            PointerSize::Regular => DESIGN,
            PointerSize::Large => 32,
            PointerSize::ExtraLarge => 48,
        }
    }

    pub const ALL: [PointerSize; 4] =
        [PointerSize::Small, PointerSize::Regular, PointerSize::Large, PointerSize::ExtraLarge];

    /// The setting's value: `small`, `regular`, `large`, `extra_large`.
    pub fn name(self) -> &'static str {
        match self {
            PointerSize::Small => "small",
            PointerSize::Regular => "regular",
            PointerSize::Large => "large",
            PointerSize::ExtraLarge => "extra_large",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// One atlas cell's edge in device pixels for `size` at display `scale`.
pub fn cell_px(size: PointerSize, scale: f32) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (size.units() as f32 * scale).round().max(1.0) as u32
}

/// One cell of the atlas: a drawn shape and one of its frames (0 for a still
/// shape).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AtlasKey {
    pub shape: CursorShape,
    pub frame: u32,
}

/// Every cell, in atlas order: each drawn shape, its frames together.
pub fn atlas_keys() -> Vec<AtlasKey> {
    CursorShape::drawn()
        .flat_map(|shape| (0..shape.frames()).map(move |frame| AtlasKey { shape, frame }))
        .collect()
}

/// The file a cell is drawn from: `wait.svg` for frame 0, `wait_0002.svg` for
/// frame 1, ... -- the names `gen_camellia_cursors.py` writes, which are
/// GNOME's slice names.
pub fn file_name(key: AtlasKey) -> String {
    if key.frame == 0 {
        format!("{}.svg", key.shape.name())
    } else {
        format!("{}_{:04}.svg", key.shape.name(), key.frame + 1)
    }
}

/// Each shape's hotspot in the 24-unit design grid (`hotspots.txt`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hotspots(HashMap<CursorShape, (u32, u32)>);

impl Hotspots {
    /// Parse `hotspots.txt`: `name x y` per line, `#` comments. Every drawn
    /// shape must be present.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let by_name: HashMap<&str, CursorShape> =
            CursorShape::drawn().map(|s| (s.name(), s)).collect();
        let mut out = HashMap::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let mut it = line.split_whitespace();
            let (Some(name), Some(x), Some(y), None) = (it.next(), it.next(), it.next(), it.next())
            else {
                return Err(anyhow!("hotspots.txt: bad line {line:?}"));
            };
            let Some(shape) = by_name.get(name) else {
                return Err(anyhow!("hotspots.txt: unknown shape {name:?}"));
            };
            let (x, y): (u32, u32) = (x.parse()?, y.parse()?);
            if x >= DESIGN || y >= DESIGN {
                return Err(anyhow!("hotspots.txt: {name} hotspot ({x}, {y}) is off the cell"));
            }
            out.insert(*shape, (x, y));
        }
        if let Some(missing) = CursorShape::drawn().find(|s| !out.contains_key(s)) {
            return Err(anyhow!("hotspots.txt: no hotspot for {}", missing.name()));
        }
        Ok(Self(out))
    }

    /// The hotspot of `shape` (its artwork's), in design units.
    pub fn of(&self, shape: CursorShape) -> (u32, u32) {
        self.0.get(&shape.art()).copied().unwrap_or((0, 0))
    }
}

/// One cell's placement in the atlas, plus its hotspot.
///
/// `x`/`y`/`w`/`h` are the sample region in atlas pixels; `hot_x`/`hot_y` are
/// the hotspot **relative to the slice origin**, the offset the WM subtracts
/// from the pointer position when placing the cursor transform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShapeSlice {
    pub shape: CursorShape,
    pub frame: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub hot_x: u32,
    pub hot_y: u32,
}

/// The atlas grid: [`atlas_keys`] laid out row by row in square cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtlasLayout {
    pub cell: u32,
    pub cols: u32,
    pub rows: u32,
    index: HashMap<AtlasKey, u32>,
    hotspots: Hotspots,
}

impl AtlasLayout {
    pub fn new(cell: u32, hotspots: Hotspots) -> Self {
        let keys = atlas_keys();
        let n = keys.len() as u32;
        // Near-square, so neither edge approaches an image-size limit at the
        // largest pointer on a 2x display.
        let cols = (n as f32).sqrt().ceil() as u32;
        let rows = n.div_ceil(cols);
        let index = keys.into_iter().enumerate().map(|(i, k)| (k, i as u32)).collect();
        Self { cell: cell.max(1), cols, rows, index, hotspots }
    }

    /// The atlas image's size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.cols * self.cell, self.rows * self.cell)
    }

    /// The slice for `shape` at `frame`. Total: an alias uses its artwork, a
    /// frame past a shape's last wraps, and a still shape ignores the frame.
    pub fn slice(&self, shape: CursorShape, frame: u32) -> ShapeSlice {
        let art = shape.art();
        let frame = frame % art.frames();
        let i = self.index.get(&AtlasKey { shape: art, frame }).copied().unwrap_or(0);
        let c = self.cell;
        let (hx, hy) = self.hotspots.of(art);
        // The hotspot scales with the cell and stays inside it: an unscaled
        // hotspot on a scaled atlas would point a few pixels off.
        let to_px = |v: u32| ((v as f32 * c as f32 / DESIGN as f32).round() as u32).min(c - 1);
        ShapeSlice {
            shape,
            frame,
            x: (i % self.cols) * c,
            y: (i / self.cols) * c,
            w: c,
            h: c,
            hot_x: to_px(hx),
            hot_y: to_px(hy),
        }
    }

    /// Every cell's slice, in atlas order.
    pub fn slices(&self) -> Vec<ShapeSlice> {
        atlas_keys().into_iter().map(|k| self.slice(k.shape, k.frame)).collect()
    }
}

/// G4b: atlas rebuilds for pointer-size changes, one at a time, the newest
/// wanted size winning. Pure; [`crate::cursor::Cursor`] drives it.
///
/// - Only one rebuild runs: each allocates a buffer and draws 152 SVGs, so a
///   user cycling sizes must not start one per click.
/// - A rebuild that finishes for a size no longer wanted is dropped, and the
///   wanted one (if it is not the one shown) starts next.
/// - A failed rebuild forgets the request, so asking for that size again
///   retries rather than being taken as already done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rebuilds {
    shown: PointerSize,
    wanted: PointerSize,
    in_flight: Option<PointerSize>,
}

impl Rebuilds {
    pub fn new(shown: PointerSize) -> Self {
        Self { shown, wanted: shown, in_flight: None }
    }

    pub fn shown(&self) -> PointerSize {
        self.shown
    }

    /// The configuration asks for `size`. Returns the size to start drawing
    /// now, if any.
    pub fn want(&mut self, size: PointerSize) -> Option<PointerSize> {
        self.wanted = size;
        self.next()
    }

    /// The rebuild for `size` ended, drawn (`ok`) or not. Returns whether to
    /// swap it in, and the size to start drawing next, if any.
    pub fn finished(&mut self, size: PointerSize, ok: bool) -> (bool, Option<PointerSize>) {
        self.in_flight = None;
        let swap = ok && size == self.wanted;
        if swap {
            self.shown = size;
        } else if !ok && size == self.wanted {
            self.wanted = self.shown;
        }
        (swap, self.next())
    }

    fn next(&mut self) -> Option<PointerSize> {
        if self.in_flight.is_some() || self.wanted == self.shown {
            return None;
        }
        self.in_flight = Some(self.wanted);
        self.in_flight
    }
}

/// The parsed cursor artwork: one SVG tree per atlas cell, and the hotspots.
/// Parsed once; drawn again only when the pointer size changes.
pub struct CursorArt {
    trees: Vec<(AtlasKey, usvg::Tree)>,
    pub hotspots: Hotspots,
}

impl CursorArt {
    /// The packaged artwork, `/pkg/data/cursors/`.
    pub const DIR: &'static str = "/pkg/data/cursors";

    /// Load from a directory laid out as `camellia_wm/cursors/`.
    pub fn load_dir(dir: &str) -> Result<Self, Error> {
        Self::load(|name| {
            let path = format!("{dir}/{name}");
            std::fs::read(&path).with_context(|| format!("reading {path}"))
        })
    }

    /// Load through `read`, which returns a file's bytes by name.
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, Error>) -> Result<Self, Error> {
        let hotspots = Hotspots::parse(std::str::from_utf8(&read("hotspots.txt")?)?)?;
        let opt = usvg::Options::default();
        let mut trees = Vec::new();
        for key in atlas_keys() {
            let name = file_name(key);
            let data = read(&name)?;
            let tree = usvg::Tree::from_data(&data, &opt)
                .map_err(|e| anyhow!("parsing cursor {name}: {e}"))?;
            trees.push((key, tree));
        }
        Ok(Self { trees, hotspots })
    }

    /// Draw every cell into a B8G8R8A8, premultiplied, `stride`-byte-row
    /// buffer laid out by `layout` (Flatland's format: C0 decision 7). Each
    /// cell is drawn into its own cell-sized pixmap first, so nothing -- a
    /// blur, a stroke -- ever bleeds into a neighbour.
    pub fn raster(&self, layout: &AtlasLayout, out: &mut [u8], stride: usize) -> Result<(), Error> {
        let c = layout.cell;
        let (_, height) = layout.size();
        if out.len() < stride * height as usize || stride < (layout.size().0 * 4) as usize {
            return Err(anyhow!("cursor atlas buffer too small"));
        }
        let mut cell =
            tiny_skia::Pixmap::new(c, c).ok_or_else(|| anyhow!("cursor cell pixmap {c}x{c}"))?;
        for (key, tree) in &self.trees {
            cell.fill(tiny_skia::Color::TRANSPARENT);
            let size = tree.size();
            let t =
                tiny_skia::Transform::from_scale(c as f32 / size.width(), c as f32 / size.height());
            resvg::render(tree, t, &mut cell.as_mut());
            let slice = layout.slice(key.shape, key.frame);
            let row_bytes = c as usize * 4;
            let src = cell.data();
            for row in 0..c as usize {
                let dst = (slice.y as usize + row) * stride + slice.x as usize * 4;
                let dst = &mut out[dst..dst + row_bytes];
                dst.copy_from_slice(&src[row * row_bytes..(row + 1) * row_bytes]);
                // tiny-skia is RGBA; Flatland's image is BGRA.
                for px in dst.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
        }
        Ok(())
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [f32; 4] = [1.0, 1.35, 1.5, 2.0];
    const SIZES: [PointerSize; 4] =
        [PointerSize::Small, PointerSize::Regular, PointerSize::Large, PointerSize::ExtraLarge];

    fn hotspots() -> Hotspots {
        Hotspots::parse(include_str!("../../cursors/hotspots.txt")).expect("packaged hotspots")
    }

    /// The packaged artwork, read the way the WM reads it.
    fn art() -> CursorArt {
        CursorArt::load_dir(CursorArt::DIR).expect("the packaged cursors load")
    }

    #[test]
    fn sizes_are_ordered_and_regular_is_adwaitas() {
        assert_eq!(PointerSize::default(), PointerSize::Regular);
        assert_eq!(PointerSize::Regular.units(), DESIGN);
        let units: Vec<u32> = SIZES.iter().map(|s| s.units()).collect();
        assert!(units.windows(2).all(|w| w[0] < w[1]), "{units:?}");
        assert_eq!(cell_px(PointerSize::Regular, 1.35), 32);
        assert_eq!(cell_px(PointerSize::Regular, f32::NAN), 24);
        for s in PointerSize::ALL {
            assert_eq!(PointerSize::from_name(s.name()), Some(s));
        }
        assert_eq!(PointerSize::from_name("huge"), None);
    }

    /// G4b review finding 3: one rebuild at a time, latest wins, a failure
    /// can be retried, and A -> B -> A while B draws does no extra work.
    #[test]
    fn rebuilds_are_serial_latest_wins_and_retryable() {
        use PointerSize::*;
        let mut r = Rebuilds::new(Regular);
        assert_eq!(r.want(Regular), None, "already shown");
        assert_eq!(r.want(Large), Some(Large));
        assert_eq!(r.want(Small), None, "one at a time");
        assert_eq!(r.want(ExtraLarge), None);
        // Large lands, but ExtraLarge is wanted now: drop it, draw ExtraLarge.
        assert_eq!(r.finished(Large, true), (false, Some(ExtraLarge)));
        assert_eq!(r.finished(ExtraLarge, true), (true, None));
        assert_eq!(r.shown(), ExtraLarge);
        // A -> B -> A while B is drawing: B is dropped and A is not redrawn.
        assert_eq!(r.want(Small), Some(Small));
        assert_eq!(r.want(ExtraLarge), None);
        assert_eq!(r.finished(Small, true), (false, None));
        assert_eq!(r.shown(), ExtraLarge);
        // A failure forgets the request, so asking again retries.
        assert_eq!(r.want(Large), Some(Large));
        assert_eq!(r.finished(Large, false), (false, None));
        assert_eq!(r.want(Large), Some(Large), "retried");
        // A failure for a size no longer wanted moves on to the wanted one.
        assert_eq!(r.want(Small), None);
        assert_eq!(r.finished(Large, false), (false, Some(Small)));
    }

    #[test]
    fn the_atlas_has_every_drawn_shape_and_every_frame() {
        let keys = atlas_keys();
        assert_eq!(CursorShape::drawn().count(), 34, "36 shapes less the two aliases");
        assert_eq!(keys.len(), 34 + 2 * 59);
        for shape in CursorShape::ALL {
            let art = shape.art();
            assert!(keys.contains(&AtlasKey { shape: art, frame: 0 }), "{shape:?}");
        }
    }

    /// G4b §14 test 5: cells are disjoint, inside the atlas, and every hotspot
    /// lies in its own cell, at every size and scale.
    #[test]
    fn atlas_layout_is_sound() {
        for size in SIZES {
            for sc in SCALES {
                let layout = AtlasLayout::new(cell_px(size, sc), hotspots());
                let (aw, ah) = layout.size();
                let slices = layout.slices();
                let mut seen = std::collections::HashSet::new();
                for s in &slices {
                    assert!(s.x + s.w <= aw && s.y + s.h <= ah, "{s:?} in {aw}x{ah}");
                    assert!(s.hot_x < s.w && s.hot_y < s.h, "{s:?}");
                    assert!(seen.insert((s.x, s.y)), "two cells at ({}, {})", s.x, s.y);
                }
                assert_eq!(seen.len(), atlas_keys().len());
            }
        }
    }

    #[test]
    fn aliases_and_frames_resolve() {
        let layout = AtlasLayout::new(24, hotspots());
        let arrow = layout.slice(CursorShape::Default, 0);
        let mv = layout.slice(CursorShape::Move, 0);
        assert_eq!((mv.x, mv.y, mv.hot_x, mv.hot_y), (arrow.x, arrow.y, arrow.hot_x, arrow.hot_y));
        let menu = layout.slice(CursorShape::ContextMenu, 0);
        let ask = layout.slice(CursorShape::DndAsk, 0);
        assert_eq!((ask.x, ask.y), (menu.x, menu.y));
        // A still shape ignores the frame; a spinner wraps.
        assert_eq!(layout.slice(CursorShape::Text, 7), layout.slice(CursorShape::Text, 0));
        let w0 = layout.slice(CursorShape::Wait, 0);
        assert_ne!((layout.slice(CursorShape::Wait, 1).x, 0), (w0.x, 1));
        assert_eq!(layout.slice(CursorShape::Wait, 60), w0);
    }

    #[test]
    fn hotspots_are_gnomes() {
        let h = hotspots();
        assert_eq!(h.of(CursorShape::Default), (3, 1));
        assert_eq!(h.of(CursorShape::Text), (11, 12));
        assert_eq!(h.of(CursorShape::Move), (3, 1), "move is the arrow");
        assert!(Hotspots::parse("default 3 1\n").is_err(), "every shape must be present");
        assert!(Hotspots::parse("bogus 1 1\n").is_err());
    }

    /// G4b §14 test 6: every cell rasterizes with ink, and the hotspot lies
    /// within the box of its opaque ink (ink measurement, not "it loaded").
    /// A box, not a pixel: `wait` and `crosshair` act from an empty centre.
    #[test]
    fn every_cell_draws_with_ink_around_its_hotspot() {
        let art = art();
        for size in [PointerSize::Small, PointerSize::ExtraLarge] {
            let layout = AtlasLayout::new(cell_px(size, 1.35), art.hotspots.clone());
            let (w, h) = layout.size();
            let stride = w as usize * 4;
            let mut buf = vec![0u8; stride * h as usize];
            art.raster(&layout, &mut buf, stride).expect("raster");
            let alpha = |x: u32, y: u32| buf[y as usize * stride + x as usize * 4 + 3];
            for s in layout.slices() {
                let ink: Vec<(u32, u32)> = (s.y..s.y + s.h)
                    .flat_map(|y| (s.x..s.x + s.w).map(move |x| (x, y)))
                    .filter(|&(x, y)| alpha(x, y) > 128)
                    .collect();
                assert!(!ink.is_empty(), "{:?} frame {} drew nothing", s.shape, s.frame);
                let x0 = ink.iter().map(|p| p.0).min().unwrap();
                let x1 = ink.iter().map(|p| p.0).max().unwrap();
                let y0 = ink.iter().map(|p| p.1).min().unwrap();
                let y1 = ink.iter().map(|p| p.1).max().unwrap();
                let (hx, hy) = (s.x + s.hot_x, s.y + s.hot_y);
                // Two design units of slack: the hotspot's rounding, and a
                // tip thinner than the opacity threshold (`copy`'s arrow).
                let slack = 2 * s.w.div_ceil(DESIGN);
                assert!(
                    hx + slack >= x0 && hx <= x1 + slack && hy + slack >= y0 && hy <= y1 + slack,
                    "{:?}: hotspot ({hx}, {hy}) outside its ink ({x0}..{x1}, {y0}..{y1})",
                    s.shape
                );
            }
        }
    }
}
