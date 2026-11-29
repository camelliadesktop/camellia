// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C8 -- the hover chip behind a window control: the pure half.
//!
//! libcosmic paints a `Button::HeaderBar` control as a 32 px pill
//! (`radius_xl`) filled with `icon_button.hover` while the pointer is over
//! it (`theme/style/button.rs`, the `Icon` family). This module draws that
//! shape once into a shared texture and says where each window's three chips
//! go -- from **the same `control_layout` list** that draws the glyphs and
//! hit-tests the buttons, so a control the strip has shed has no chip by
//! construction.
//!
//! Design: [documentation/c8_control_hover_highlight.md](../../../documentation/c8_control_hover_highlight.md).

use tiny_skia::PixmapMut;

use crate::chrome::Rgba;
use crate::layout::Rect;
use crate::render::color::to_ts_color;
use crate::render::control_icons::{self, ControlRow};
use crate::render::corners::MAX_CORNER_RADIUS;
use crate::render::decorations::DecorationMode;
use crate::render::hover::{self, ChromeMetrics};

/// Upper bound on a chip's edge, so the shared texture is sized once at
/// bring-up: libcosmic's 32 at G1's largest sensible scale (3.0).
pub const MAX_CHIP_PX: u32 = 96;

/// What one chip looks like: a `size`-square rounded rect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipStyle {
    /// The button's edge (`close_button_size`, already scaled).
    pub size: u32,
    /// The theme's `radius_xl`, before clamping; [`ChipStyle::radius`] is
    /// what is drawn.
    pub radius: u32,
    /// `icon_button.hover`, alpha included -- the alpha is the whole opacity.
    pub colour: Rgba,
}

impl ChipStyle {
    /// The radius actually drawn: half the edge makes a circle, and C2's
    /// quadrant mask has a ceiling of its own.
    pub fn radius(&self) -> u32 {
        self.radius.min(self.size / 2).min(MAX_CORNER_RADIUS)
    }

    /// A chip that cannot be drawn (no size, or a fully transparent colour)
    /// is skipped rather than allocated for.
    pub fn is_empty(&self) -> bool {
        self.size == 0 || self.colour.a == 0
    }
}

/// Draw one chip into the top-left `size x size` of `pix`, clearing the rest.
/// Premultiplied through the ring's own `shape_alpha` (C2's mask) and blit,
/// so the chip's curve and every other WM curve agree; the colour goes
/// through `to_ts_color` (C0 decision 7) and is scaled by its alpha (C0
/// decision 5).
pub fn draw_chip(pix: &mut PixmapMut<'_>, style: ChipStyle) -> bool {
    for px in pix.pixels_mut() {
        *px = tiny_skia::PremultipliedColorU8::TRANSPARENT;
    }
    let size = style.size;
    if style.is_empty() || pix.width() < size || pix.height() < size {
        return false;
    }
    let alpha = crate::render::ring::shape_alpha(
        size,
        Rect { x: 0, y: 0, w: size, h: size },
        style.radius(),
    );
    let (r, g, b) = to_ts_color(style.colour);
    let buffer_w = pix.width();
    let out = pix.pixels_mut();
    for y in 0..size {
        for x in 0..size {
            let a = alpha[(y * size + x) as usize];
            let a = ((a as u32 * style.colour.a as u32 + 127) / 255) as u8;
            let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            out[(y * buffer_w + x) as usize] =
                tiny_skia::PremultipliedColorU8::from_rgba(m(r), m(g), m(b), a)
                    .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
    }
    true
}

/// Where a window's chips sit, in **frame-local** pixels (C5a: the frame
/// carries the position, so the title strip starts at the origin).
///
/// This *is* `control_layout` over the strip `hover::control_rect` uses, not
/// a second computation of it: the list drawing, hit-testing and the title's
/// reserved width consume is the list the chips consume, which is what makes
/// "a shed button never lights a phantom" a property rather than a rule.
pub fn chip_slots(cell_w: u32, cell_h: u32, m: ChromeMetrics, d: DecorationMode) -> ControlRow {
    let cell = Rect { x: 0, y: 0, w: cell_w, h: cell_h };
    control_icons::control_layout(hover::title_bar_rect(cell, m, d), m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::control_icons::WindowControl;

    fn style(size: u32, radius: u32, a: u8) -> ChipStyle {
        ChipStyle { size, radius, colour: Rgba { r: 0x8b, g: 0x8b, b: 0x8b, a } }
    }

    fn draw(style: ChipStyle) -> tiny_skia::Pixmap {
        let mut p = tiny_skia::Pixmap::new(MAX_CHIP_PX, MAX_CHIP_PX).unwrap();
        assert!(draw_chip(&mut p.as_mut(), style));
        p
    }

    fn alpha_at(p: &tiny_skia::Pixmap, x: u32, y: u32) -> u8 {
        p.pixels()[(y * p.width() + x) as usize].alpha()
    }

    #[test]
    fn a_pill_radius_clamps_to_a_circle() {
        assert_eq!(style(32, 160, 255).radius(), 16, "half the edge: a circle");
        assert_eq!(style(32, 4, 255).radius(), 4, "a small radius is honoured");
        assert_eq!(style(96, 160, 255).radius(), MAX_CORNER_RADIUS, "C2's mask ceiling");
    }

    #[test]
    fn a_circle_is_empty_at_the_corners_and_full_at_the_centre() {
        let p = draw(style(32, 160, 255));
        assert_eq!(alpha_at(&p, 0, 0), 0);
        assert_eq!(alpha_at(&p, 31, 0), 0);
        assert_eq!(alpha_at(&p, 0, 31), 0);
        assert_eq!(alpha_at(&p, 31, 31), 0);
        assert_eq!(alpha_at(&p, 16, 16), 255);
        // The edge midpoints are on the circle's rim: covered, bar the
        // anti-aliasing of the arc's tangent pixel.
        assert!(alpha_at(&p, 16, 0) >= 250, "{}", alpha_at(&p, 16, 0));
        assert!(alpha_at(&p, 0, 16) >= 250, "{}", alpha_at(&p, 0, 16));
        // Outside the chip the texture is clear.
        assert_eq!(alpha_at(&p, 40, 40), 0);
        assert_eq!(alpha_at(&p, 32, 0), 0);
    }

    #[test]
    fn the_colours_alpha_scales_the_whole_chip_and_is_premultiplied() {
        // libcosmic's overlay is a 20% neutral: the chip's own alpha is the
        // opacity, there is no second knob (C8 §2.1).
        let p = draw(style(32, 160, 0x33));
        let px = p.pixels()[(16 * p.width() + 16) as usize];
        assert_eq!(px.alpha(), 0x33);
        // Premultiplied (C0 decision 5): 0x8b * 0x33 / 255 = 0x1c.
        assert_eq!(px.red(), 0x1c);
        assert_eq!(px.green(), 0x1c);
        assert_eq!(px.blue(), 0x1c);
    }

    #[test]
    fn a_transparent_or_sizeless_chip_is_empty() {
        assert!(style(32, 160, 0).is_empty());
        assert!(style(0, 160, 255).is_empty());
        let mut p = tiny_skia::Pixmap::new(8, 8).unwrap();
        assert!(!draw_chip(&mut p.as_mut(), style(32, 160, 255)), "too small a buffer");
        assert!(p.pixels().iter().all(|px| px.alpha() == 0), "and it is cleared");
    }

    /// The load-bearing property (C2 §8.3's shape): a chip lands exactly on
    /// the box the hit test uses, for every control, at every width, and is
    /// absent exactly when the hit test says the control is.
    #[test]
    fn chip_slots_are_the_hit_boxes_at_every_width() {
        let m = ChromeMetrics::default();
        let d = DecorationMode::Ssd;
        for w in 1u32..900 {
            let cell = Rect { x: 0, y: 0, w, h: 300 };
            let slots = chip_slots(w, 300, m, d);
            for control in WindowControl::ALL {
                let expected = hover::control_rect(cell, m, d, control);
                let got = slots.iter().find(|s| s.control == control).map(|s| s.rect);
                assert_eq!(got, expected, "{control:?} at w={w}");
            }
        }
    }

    #[test]
    fn a_narrow_window_sheds_chips_from_the_inside_out() {
        let m = ChromeMetrics::default();
        let d = DecorationMode::Ssd;
        // Wide enough for all three.
        assert_eq!(chip_slots(400, 300, m, d).len(), 3);
        // Too narrow for any.
        assert!(chip_slots(8, 300, m, d).is_empty());
        // Whatever survives at an in-between width, close is the last to go.
        for w in 8u32..400 {
            let slots = chip_slots(w, 300, m, d);
            if !slots.is_empty() {
                assert!(slots.iter().any(|s| s.control == WindowControl::Close), "w={w}");
            }
        }
    }

    #[test]
    fn a_client_decorated_window_has_no_chips() {
        let m = ChromeMetrics::default();
        assert!(chip_slots(800, 600, m, DecorationMode::Csd).is_empty());
        assert!(chip_slots(800, 600, m, DecorationMode::None).is_empty());
    }
}
