// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C2 — the window-control glyphs (minimize / maximize / restore / close) and
//! their placement in the title strip.
//!
//! The goal is that a Camellia-decorated (SSD) window and a libcosmic CSD
//! window show the *same* buttons, so the desktop reads as one thing. The
//! shapes are therefore transcribed from the cosmic-icons symbolic set
//! Camellia already vendors (`camellia_icons/icons/window-*-symbolic.svg`,
//! CC-BY-SA-4.0), in that set's 16-unit design box, and scaled to whatever
//! size the theme asks for.
//!
//! **Why transcribe rather than rasterize the SVG.** Loading the assets would
//! mean adding `resvg` as a direct third-party dep and a `/icons` route to the
//! WM's manifest. That is the same trade G4.1 already made for the cursor
//! atlas and declined ([g4_wm_cursor.md](../../../documentation/g4_wm_cursor.md)
//! §7.5): the WM already links tiny-skia, each glyph is two primitives, and
//! the WM's dependency floor — cosmic-text and nothing else that draws (K2b) —
//! is worth more than the last half pixel of fidelity. Geometry also stays
//! resolution-independent for G1 and theme-able for G3.
//!
//! Layout ([`control_layout`]) is pure and separately tested; only
//! [`draw_control`] touches tiny-skia, and it writes into a caller-owned
//! pixmap. Design:
//! [documentation/c2_rounded_corners.md](../../../documentation/c2_rounded_corners.md) §8.3.

use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::chrome::Rgba;
use crate::layout::Rect;
use crate::render::color::to_ts_color;
use crate::render::hover::ChromeMetrics;

/// The design box the transcribed path data is expressed in. Every coordinate
/// below is in these units and scaled by `size / DESIGN_BOX` at draw time.
const DESIGN_BOX: f32 = 16.0;

/// The three buttons a title bar carries, in libcosmic's left-to-right order
/// (`widget/header_bar.rs::window_controls`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WindowControl {
    Minimize,
    Maximize,
    Close,
}

impl WindowControl {
    /// Left to right, as drawn. Close is outermost, nearest the window corner.
    pub const ALL: [WindowControl; 3] =
        [WindowControl::Minimize, WindowControl::Maximize, WindowControl::Close];
}

/// The glyph to draw. Distinct from [`WindowControl`] because the maximize
/// button shows two different icons depending on the window's A6 state, the
/// same way libcosmic swaps `window-maximize-symbolic` for
/// `window-restore-symbolic` when `maximized` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlIcon {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// The icon a control shows. `maximized` covers maximized *and* fullscreen and
/// snapped states — anything a click on this button would restore.
pub fn icon_for(control: WindowControl, maximized: bool) -> ControlIcon {
    match control {
        WindowControl::Minimize => ControlIcon::Minimize,
        WindowControl::Maximize => {
            if maximized {
                ControlIcon::Restore
            } else {
                ControlIcon::Maximize
            }
        }
        WindowControl::Close => ControlIcon::Close,
    }
}

/// One placed control: which button it is, and the square it occupies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlSlot {
    pub control: WindowControl,
    pub rect: Rect,
}

/// A placed control row: at most [`WindowControl::ALL`] entries, held inline.
///
/// A fixed-capacity type rather than a `Vec` because **D3a made this a
/// per-frame call** — the header's geometry path asks for the reserved width on
/// every layout pass for every window, and the render loop is required to be
/// free of heap allocation (DEVELOPMENT_RECIPE, "no allocation storms").
///
/// It derefs to `[ControlSlot]`, so it reads exactly like the `Vec` it
/// replaced: `len`, `is_empty`, `first`, `windows`, indexing and `&row`
/// iteration all work unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlRow {
    slots: [ControlSlot; WindowControl::ALL.len()],
    len: usize,
}

/// Placeholder occupying an unused slot. Never observable: [`ControlRow`]
/// derefs to `slots[..len]`, so nothing past `len` can be read.
const UNPLACED: ControlSlot =
    ControlSlot { control: WindowControl::Close, rect: Rect { x: 0, y: 0, w: 0, h: 0 } };

impl Default for ControlRow {
    fn default() -> Self {
        Self { slots: [UNPLACED; WindowControl::ALL.len()], len: 0 }
    }
}

impl ControlRow {
    fn push(&mut self, slot: ControlSlot) {
        if self.len < self.slots.len() {
            self.slots[self.len] = slot;
            self.len += 1;
        }
    }

    fn reverse(&mut self) {
        self.slots[..self.len].reverse();
    }
}

impl std::ops::Deref for ControlRow {
    type Target = [ControlSlot];

    fn deref(&self) -> &[ControlSlot] {
        &self.slots[..self.len]
    }
}

impl<'a> IntoIterator for &'a ControlRow {
    type Item = &'a ControlSlot;
    type IntoIter = std::slice::Iter<'a, ControlSlot>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for ControlRow {
    type Item = ControlSlot;
    type IntoIter = std::iter::Take<std::array::IntoIter<ControlSlot, 3>>;

    fn into_iter(self) -> Self::IntoIter {
        self.slots.into_iter().take(self.len)
    }
}

/// Place the window controls inside the title strip `strip`.
///
/// Laid out right-to-left from the strip's right edge — close outermost, then
/// maximize, then minimize — each `close_button_size` square, inset
/// `close_button_inset` from the right and top, with `control_spacing` between
/// buttons.
///
/// Returns **only the controls that fit**, still in left-to-right order: a
/// narrow window drops minimize first, then maximize, and finally close,
/// rather than drawing buttons over its own title or off the end of the strip.
/// The caller draws and hit-tests the same list, so what is visible and what
/// is clickable cannot disagree.
pub fn control_layout(strip: Rect, m: ChromeMetrics) -> ControlRow {
    let size = m.close_button_size;
    // Measured from **inside** the accent ring, not from the raw strip edge, so
    // the buttons keep their breathing room whatever the ring width is — and so
    // there is a visible gap between the ring and the close button rather than
    // the two touching.
    let edge = m.ring_width + m.close_button_inset;
    let spacing = m.control_spacing;
    if size == 0 || strip.h < size || strip.w < size + edge * 2 {
        return ControlRow::default();
    }
    // Vertically centred in the strip. Centring rather than top-insetting is
    // what keeps the row correct when the title bar height changes, which is a
    // live-reloadable theme value.
    let y = strip.y + ((strip.h - size) / 2) as i32;
    // Walk outward from the right edge, dropping any button whose left edge
    // would cross the strip's own left inset.
    let mut slots = ControlRow::default();
    let mut x = strip.x + strip.w as i32 - edge as i32 - size as i32;
    for control in WindowControl::ALL.iter().rev() {
        if x < strip.x + edge as i32 {
            break;
        }
        slots.push(ControlSlot { control: *control, rect: Rect { x, y, w: size, h: size } });
        x -= (size + spacing) as i32;
    }
    slots.reverse();
    slots
}

/// The **glyph** box inside a control's button: `control_icon_size` square,
/// centred.
///
/// libcosmic draws a 16 px icon inside a 32 px button (`.padding(8)`), so the
/// two sizes are genuinely separate things — the button is the hit target and
/// the highlight area, the glyph is the ink. Collapsing them makes the icon
/// grow with the click target, which is what made our controls stop matching
/// a CSD app's.
pub fn icon_rect(button: Rect, m: ChromeMetrics) -> Rect {
    let size = m.control_icon_size.min(button.w).min(button.h);
    Rect {
        x: button.x + ((button.w - size) / 2) as i32,
        y: button.y + ((button.h - size) / 2) as i32,
        w: size,
        h: size,
    }
}

/// The width the controls reserve at the right end of `strip`, measured from
/// its right edge — what the title text must stop short of. Zero when no
/// control fits.
pub fn controls_reserved_width(strip: Rect, m: ChromeMetrics) -> u32 {
    match control_layout(strip, m).first() {
        Some(first) => (strip.x + strip.w as i32 - first.rect.x).max(0) as u32,
        None => 0,
    }
}

/// The control at `(x, y)`, if any. The single hit truth for the buttons —
/// [`crate::render::hover`] calls this rather than re-deriving the boxes.
pub fn control_at(strip: Rect, m: ChromeMetrics, x: i32, y: i32) -> Option<WindowControl> {
    control_layout(strip, m)
        .into_iter()
        .find(|s| crate::render::hover::rect_contains(s.rect, x, y))
        .map(|s| s.control)
}

/// Draw `icon` centred in `rect`, in `color`.
///
/// The glyph is authored in a 16-unit box and scaled to `rect`, so this is
/// crisp at any size and at any G1 device pixel ratio. Colour goes through
/// [`to_ts_color`] — C0 decision 7, and the exact step B6's QA found missing
/// in the grayscale text blit.
pub fn draw_control(pix: &mut PixmapMut<'_>, icon: ControlIcon, rect: Rect, color: Rgba) {
    let side = rect.w.min(rect.h) as f32;
    if side <= 0.0 {
        return;
    }
    let scale = side / DESIGN_BOX;
    // Centre the design box in the (possibly non-square) rect.
    let tx = rect.x as f32 + (rect.w as f32 - side) / 2.0;
    let ty = rect.y as f32 + (rect.h as f32 - side) / 2.0;
    let transform = Transform::from_translate(tx, ty).pre_scale(scale, scale);

    let (r, g, b) = to_ts_color(color);
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, color.a);
    paint.anti_alias = true;

    match icon {
        ControlIcon::Minimize => {
            // `M4 10V12H12V10H4Z` — one bar, no anti-aliasing needed but the
            // shared paint keeps it consistent under a fractional scale.
            let mut pb = PathBuilder::new();
            pb.push_rect(tiny_skia::Rect::from_ltrb(4.0, 10.0, 12.0, 12.0).unwrap());
            if let Some(path) = pb.finish() {
                pix.fill_path(&path, &paint, FillRule::Winding, transform, None);
            }
        }
        ControlIcon::Close => {
            // Two round-capped strokes. The SVG expresses the same silhouette
            // as an outlined path; stroking it keeps the caps exact at any
            // scale instead of baking them into coordinates.
            let stroke = Stroke {
                width: 2.0,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            for (x0, y0, x1, y1) in [(5.0, 5.0, 11.0, 11.0), (11.0, 5.0, 5.0, 11.0)] {
                let mut pb = PathBuilder::new();
                pb.move_to(x0, y0);
                pb.line_to(x1, y1);
                if let Some(path) = pb.finish() {
                    pix.stroke_path(&path, &paint, &stroke, transform, None);
                }
            }
        }
        ControlIcon::Maximize => {
            // Arrowheads at the bottom-left and top-right corners, tails
            // pointing inward: the "expand" pair.
            draw_arrow(pix, &paint, transform, (4.0, 12.0), (8.0, 12.0), (4.0, 8.0));
            draw_arrow(pix, &paint, transform, (12.0, 4.0), (8.0, 4.0), (12.0, 8.0));
        }
        ControlIcon::Restore => {
            // The same pair reflected: arrowheads meeting at the centre with
            // tails pointing out to the corners.
            draw_arrow(pix, &paint, transform, (8.0, 8.0), (4.0, 8.0), (8.0, 12.0));
            draw_arrow(pix, &paint, transform, (8.0, 8.0), (12.0, 8.0), (8.0, 4.0));
        }
    }
}

/// Tail length and width of an arrow's stem, in design units — measured off
/// the cosmic-icons path data (the stem's two edges sit +/-0.67 either side of
/// the hypotenuse midpoint and reach 1.86 units out, with a round cap).
const TAIL_LEN: f32 = 1.86;
const TAIL_WIDTH: f32 = 1.34;

/// One arrowhead: the filled triangle `a`,`b`,`c` plus a round-capped tail
/// growing out of the midpoint of the `b`-`c` hypotenuse, away from `a`.
fn draw_arrow(
    pix: &mut PixmapMut<'_>,
    paint: &Paint<'_>,
    transform: Transform,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
) {
    let mut pb = PathBuilder::new();
    pb.move_to(a.0, a.1);
    pb.line_to(b.0, b.1);
    pb.line_to(c.0, c.1);
    pb.close();
    if let Some(path) = pb.finish() {
        pix.fill_path(&path, paint, FillRule::Winding, transform, None);
    }

    // Outward normal of the hypotenuse: the direction from `a` to the midpoint.
    let mid = ((b.0 + c.0) / 2.0, (b.1 + c.1) / 2.0);
    let (dx, dy) = (mid.0 - a.0, mid.1 - a.1);
    let len = dx.hypot(dy);
    if len <= f32::EPSILON {
        return;
    }
    let (nx, ny) = (dx / len, dy / len);
    let stroke = Stroke {
        width: TAIL_WIDTH,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    let mut pb = PathBuilder::new();
    pb.move_to(mid.0, mid.1);
    pb.line_to(mid.0 + nx * TAIL_LEN, mid.1 + ny * TAIL_LEN);
    if let Some(path) = pb.finish() {
        pix.stroke_path(&path, paint, &stroke, transform, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> ChromeMetrics {
        ChromeMetrics::default()
    }

    fn strip(w: u32) -> Rect {
        Rect { x: 100, y: 50, w, h: metrics().title_bar_height }
    }

    /// The controls are inset from **inside** the accent ring on both sides, so
    /// there is a visible gap between the ring and the close button.
    fn edge(m: ChromeMetrics) -> u32 {
        m.ring_width + m.close_button_inset
    }

    /// libcosmic's order, libcosmic's spacing: minimize, maximize, close from
    /// left to right, close nearest the corner, all inside the strip.
    #[test]
    fn control_icons_layout_is_right_aligned_in_cosmic_order() {
        let m = metrics();
        let slots = control_layout(strip(400), m);
        assert_eq!(
            slots.iter().map(|s| s.control).collect::<Vec<_>>(),
            vec![WindowControl::Minimize, WindowControl::Maximize, WindowControl::Close]
        );
        // Strictly left to right, no overlap, uniform gap.
        for pair in slots.windows(2) {
            let gap = pair[1].rect.x - (pair[0].rect.x + pair[0].rect.w as i32);
            assert_eq!(gap, m.control_spacing as i32);
        }
        // Close stops `close_button_inset` short of the accent ring, not of
        // the raw strip edge -- that gap is the point.
        let close = slots.last().unwrap().rect;
        assert_eq!(close.x + close.w as i32, strip(400).x + 400 - edge(m) as i32);
        // ...and the whole row is vertically centred, so it stays right when
        // the title bar height changes.
        let s = strip(400);
        for slot in &slots {
            let above = slot.rect.y - s.y;
            let below = (s.y + s.h as i32) - (slot.rect.y + slot.rect.h as i32);
            assert!((above - below).abs() <= 1, "{slot:?} is not centred in {s:?}");
        }
        // Everything is inside the strip.
        for s in &slots {
            assert!(crate::render::hover::rect_contains_rect(strip(400), s.rect), "{s:?}");
        }
    }

    /// A narrow window drops buttons from the inside out, and never draws one
    /// it cannot fit. Close — the one users reach for — survives longest.
    #[test]
    fn control_icons_layout_drops_buttons_it_cannot_fit() {
        let m = metrics();
        // Room for all three.
        assert_eq!(control_layout(strip(200), m).len(), 3);
        // The narrowest strip that fits one button: an inset each side plus
        // the button itself.
        let one_wide = m.close_button_size + edge(m) * 2;
        let one = control_layout(strip(one_wide), m);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].control, WindowControl::Close);
        // One pixel narrower and nothing fits.
        assert!(control_layout(strip(one_wide - 1), m).is_empty());
        // A strip shorter than the button is refused rather than clipped.
        assert!(control_layout(Rect { x: 0, y: 0, w: 400, h: 4 }, m).is_empty());
    }

    /// Hit-testing and drawing consume one list, so a button that is visible
    /// is clickable and one that was dropped is not.
    #[test]
    fn control_icons_hit_test_matches_the_drawn_layout() {
        let m = metrics();
        let s = strip(400);
        for slot in control_layout(s, m) {
            let cx = slot.rect.x + slot.rect.w as i32 / 2;
            let cy = slot.rect.y + slot.rect.h as i32 / 2;
            assert_eq!(control_at(s, m, cx, cy), Some(slot.control));
        }
        // The title area is not a control.
        assert_eq!(control_at(s, m, s.x + 10, s.y + 14), None);
        // On a strip too narrow for minimize, its old position hits nothing.
        let narrow = strip(m.close_button_size + edge(m) * 2);
        assert_eq!(control_at(narrow, m, narrow.x + 2, narrow.y + 14), None);
    }

    /// The title must stop before the buttons; the reserved width is measured
    /// from the same layout, so it cannot drift from where they are drawn.
    #[test]
    fn control_icons_reserved_width_covers_every_drawn_button() {
        let m = metrics();
        let s = strip(400);
        let reserved = controls_reserved_width(s, m);
        let leftmost = control_layout(s, m)[0].rect.x;
        assert_eq!(s.x + s.w as i32 - reserved as i32, leftmost);
        assert_eq!(controls_reserved_width(strip(m.close_button_size), m), 0);
    }

    /// The maximize button is the only one that changes glyph, and it changes
    /// exactly when a click on it would restore the window.
    #[test]
    fn control_icons_maximize_swaps_to_restore_when_managed() {
        assert_eq!(icon_for(WindowControl::Maximize, false), ControlIcon::Maximize);
        assert_eq!(icon_for(WindowControl::Maximize, true), ControlIcon::Restore);
        assert_eq!(icon_for(WindowControl::Minimize, true), ControlIcon::Minimize);
        assert_eq!(icon_for(WindowControl::Close, true), ControlIcon::Close);
    }

    /// Each glyph actually marks pixels, stays inside its box, and does not
    /// bleed outside it — a stroke width or a design-box scale getting away
    /// from us shows up here rather than on screen.
    #[test]
    fn control_icons_draw_inside_their_box_and_mark_pixels() {
        for icon in
            [ControlIcon::Minimize, ControlIcon::Maximize, ControlIcon::Restore, ControlIcon::Close]
        {
            let mut p = tiny_skia::Pixmap::new(32, 32).unwrap();
            let rect = Rect { x: 8, y: 8, w: 16, h: 16 };
            draw_control(&mut p.as_mut(), icon, rect, Rgba::opaque(0xff, 0xff, 0xff));

            let mut marked = 0usize;
            for y in 0..32u32 {
                for x in 0..32u32 {
                    let a = p.pixels()[(y * 32 + x) as usize].alpha();
                    if a == 0 {
                        continue;
                    }
                    marked += 1;
                    assert!(
                        (8..24).contains(&x) && (8..24).contains(&y),
                        "{icon:?} painted outside its box at ({x}, {y})"
                    );
                }
            }
            assert!(marked > 8, "{icon:?} drew almost nothing ({marked} px)");
        }
    }

    /// C0 decision 7 in the one place C2 could re-introduce the bug B6's QA
    /// found: a control drawn "red" must land in the byte B8G8R8A8 shows as
    /// red, i.e. tiny-skia's blue channel.
    #[test]
    fn control_icons_route_colour_through_the_c0_reorder() {
        let mut p = tiny_skia::Pixmap::new(16, 16).unwrap();
        draw_control(
            &mut p.as_mut(),
            ControlIcon::Minimize,
            Rect { x: 0, y: 0, w: 16, h: 16 },
            Rgba::opaque(0xff, 0x00, 0x00),
        );
        // The minimize bar covers the centre of the box.
        let px = p.pixels()[(11 * 16 + 8) as usize];
        assert_eq!(px.alpha(), 255);
        assert_eq!((px.red(), px.green(), px.blue()), (0, 0, 255));
    }
}
