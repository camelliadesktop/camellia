// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C5 — the accent border ring: the pure half.
//!
//! The focused window wears a persistent accent ring and every other window a
//! muted one. This is a Camellia signature visual, not just a focus cue
//! (decision 2026-07-25), so it must be free: a focus change is **two
//! `SetOpacity` calls** and a move is one `SetTranslation`, and nothing ever
//! re-rasterizes.
//!
//! Two mechanisms buy that:
//!
//! - **Two co-located slice sets over one texture.** A colour change would
//!   normally mean a re-raster, so instead both colours are baked and focus
//!   flips their opacity. The two are generated from **one** alpha plane, so
//!   their alpha is byte-identical and the crossfade cannot shimmer.
//! - **Four bands, so C2's per-corner rule is free.** Each of the eight slices
//!   is an independent image, so a corner slice picks a rounded or a square
//!   band from whatever `CornerRounding` it is handed. Which corners those are
//!   is `corners::rounding_for`'s policy and not this module's — since
//!   2026-08-29 only a fullscreen window is square — but the mapping works for
//!   any mix, matching the titlebar, with no extra
//!   geometry.
//!
//! The nine-patch arithmetic itself is [`crate::render::nine_slice`], shared
//! with C3 (C5 §7.1). [`crate::ring_tile`] owns the Flatland objects. Design:
//! [documentation/c5_accent_border_ring.md](../../../documentation/c5_accent_border_ring.md).

use tiny_skia::PixmapMut;

use crate::chrome::Rgba;
use crate::layout::{Rect, WindowMode, WindowState};
use crate::render::color::to_ts_color;
use crate::render::corners::{self, CornerRounding};
use crate::render::nine_slice::{self, NineSlice, Slice, SlicePos};

/// Upper bound on `ring_width`, so the one shared texture can be allocated
/// once at bring-up and re-drawn in place on a theme reload (C3's pattern).
pub const MAX_RING_WIDTH: u32 = 16;

/// The ring's shape: how wide the band is, and C2's corner radius.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingStyle {
    pub width: u32,
    pub radius: u32,
}

impl RingStyle {
    /// Clamp a theme's request to what the shared texture can hold.
    pub fn new(width: u32, radius: u32) -> Self {
        Self { width: width.min(MAX_RING_WIDTH), radius }
    }

    /// The largest shape the texture buffer is sized for.
    pub fn max() -> Self {
        Self { width: MAX_RING_WIDTH, radius: corners::MAX_CORNER_RADIUS }
    }

    /// `true` when the ring draws nothing (`ring_width = 0`).
    pub fn is_empty(self) -> bool {
        self.width == 0
    }

    /// The nine-patch this ring is sliced with.
    ///
    /// `outset` is 0 — unlike C3's shadow the ring lives *inside* the window
    /// rect, in the gutter a floating window already reserves (§8.0a). The
    /// corner extent is at least the ring width, so a theme with
    /// `corner_radius = 0` still has a corner slice big enough to hold the
    /// square outline's corner instead of degenerating to nothing.
    pub fn patch(self) -> NineSlice {
        NineSlice::ring(self.radius.max(self.width).max(1))
    }

    /// Edge length of one band; the texture is four of these stacked.
    pub fn band_size(self) -> u32 {
        self.patch().texture_size()
    }

    /// Dimensions of the whole four-band texture.
    pub fn texture_size(self) -> (u32, u32) {
        let s = self.band_size();
        (s, s * Band::ALL.len() as u32)
    }
}

/// One of the four baked variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    FocusedRound,
    MutedRound,
    FocusedSquare,
    MutedSquare,
}

impl Band {
    pub const ALL: [Band; 4] =
        [Band::FocusedRound, Band::MutedRound, Band::FocusedSquare, Band::MutedSquare];

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|b| *b == self).expect("ALL is exhaustive") as u32
    }

    /// Where this band starts in the texture, in texels.
    pub fn y_offset(self, style: RingStyle) -> u32 {
        self.index() * style.band_size()
    }

    pub fn is_focused(self) -> bool {
        matches!(self, Band::FocusedRound | Band::FocusedSquare)
    }

    pub fn is_square(self) -> bool {
        matches!(self, Band::FocusedSquare | Band::MutedSquare)
    }
}

/// The band one slice samples.
///
/// Corner slices follow C2's per-corner rule; the four stretched strips are
/// identical in both variants, so they always take the rounded band and no
/// caller has to think about it.
pub fn band_for(pos: SlicePos, focused: bool, rounding: CornerRounding) -> Band {
    let rounded = match pos {
        SlicePos::TopLeft => rounding.tl,
        SlicePos::TopRight => rounding.tr,
        SlicePos::BottomLeft => rounding.bl,
        SlicePos::BottomRight => rounding.br,
        // Straight strips: identical in both variants.
        SlicePos::Top | SlicePos::Bottom | SlicePos::Left | SlicePos::Right => true,
    };
    match (focused, rounded) {
        (true, true) => Band::FocusedRound,
        (false, true) => Band::MutedRound,
        (true, false) => Band::FocusedSquare,
        (false, false) => Band::MutedSquare,
    }
}

/// The nine-patch slices for a window at `rect`, with each sample rect already
/// shifted into the band its slice should read.
///
/// `focused` selects the colour pair and `rounding` the corner shape, so the
/// two calls a window makes (one per co-located set) differ only in that flag.
pub fn slices(rect: Rect, style: RingStyle, focused: bool, rounding: CornerRounding) -> Vec<Slice> {
    if style.is_empty() {
        return Vec::new();
    }
    let mut out = nine_slice::slices(rect, style.patch(), 0);
    for s in out.iter_mut() {
        s.sample.y += band_for(s.pos, focused, rounding).y_offset(style) as i32;
    }
    out
}

/// The ring root's offset **inside** its window's C5a frame transform.
///
/// The ring is drawn inward, so it sits exactly on the window's origin — there
/// is no inflation to undo. It is a named function anyway so the call site
/// reads the same as C3's and a future outset has one place to land.
pub fn local_translation() -> (i32, i32) {
    (0, 0)
}

/// Whether a window in `state`, laid out as `mode`, wears a ring.
///
/// Everything does, floating **and** tiled, maximized and snapped included —
/// that is the point of a signature visual rather than a focus cue. The two
/// exceptions are `Fullscreen`, which by definition shows no chrome, and
/// `Minimized`, which is not on screen.
pub fn shows_ring(state: WindowState, mode: WindowMode) -> bool {
    let _ = mode;
    !matches!(state, WindowState::Fullscreen | WindowState::Minimized)
}

/// The opacities for a window's two co-located ring sets, as
/// `(focused_set, muted_set)`.
///
/// Exactly one set is lit, and it is lit **fully**. The pair is always
/// `(1, 0)` or `(0, 1)` — never anything in between.
///
/// That is C4's decision (2026-08-25): **Camellia does not use translucency to
/// mean anything.** An unfocused window says so with the *colour* of its ring,
/// not by fading. The two sets carry different colours, so lighting exactly one
/// of them is what makes the ring change colour, and this "opacity" is set
/// *selection*, not transparency.
///
/// D4's crossfade is unaffected: it tweens between `(1, 0)` and `(0, 1)`, which
/// dissolves one colour into the other. That works precisely because the two
/// bands have byte-identical alpha (§7.2), so nothing shimmers on the way.
pub fn ring_opacity(focused: bool) -> (f32, f32) {
    if focused { (1.0, 0.0) } else { (0.0, 1.0) }
}

/// Draw all four bands into `pix`, which must be at least
/// [`RingStyle::texture_size`].
///
/// The shape is an annulus: the outer rounded rect minus the same rect
/// deflated by `width`, both built by **reusing `corners::apply_rounding`**
/// with C2's own mask, so the ring's curve and the titlebar's curve cannot
/// drift apart. Alpha inside the inner rect is 0 by construction, which is
/// what keeps the ring off client pixels.
///
/// The rounded and square alpha planes are each computed **once** and coloured
/// twice, so the focused and muted bands have byte-identical alpha — the
/// co-location the crossfade depends on.
pub fn draw_bands(pix: &mut PixmapMut<'_>, style: RingStyle, focused: Rgba, muted: Rgba) {
    for px in pix.pixels_mut() {
        *px = tiny_skia::PremultipliedColorU8::TRANSPARENT;
    }
    let (tw, th) = style.texture_size();
    if style.is_empty() || pix.width() < tw || pix.height() < th {
        return;
    }
    let size = style.band_size();
    let rounded = annulus_alpha(size, style.radius, style.width);
    let square = annulus_alpha(size, 0, style.width);
    for band in Band::ALL {
        let alpha = if band.is_square() { &square } else { &rounded };
        let colour = if band.is_focused() { focused } else { muted };
        blit_band(pix, alpha, size, band.y_offset(style), colour);
    }
}

/// The alpha plane of one `size`-square band: a rounded rect of `radius`,
/// minus the same shape deflated by `width`.
fn annulus_alpha(size: u32, radius: u32, width: u32) -> Vec<u8> {
    let outer = shape_alpha(size, Rect { x: 0, y: 0, w: size, h: size }, radius);
    let w = width.min(size / 2);
    let inner_side = size.saturating_sub(w * 2);
    if inner_side == 0 {
        // The band is solid: the ring is as wide as the window is.
        return outer;
    }
    let inner = shape_alpha(
        size,
        Rect { x: w as i32, y: w as i32, w: inner_side, h: inner_side },
        radius.saturating_sub(w),
    );
    outer.iter().zip(inner.iter()).map(|(o, i)| o.saturating_sub(*i)).collect()
}

/// The alpha plane of one rounded rect inside a `size`-square buffer.
pub(crate) fn shape_alpha(size: u32, rect: Rect, radius: u32) -> Vec<u8> {
    let Some(mut p) = tiny_skia::Pixmap::new(size, size) else {
        return vec![0; (size * size) as usize];
    };
    {
        let mut view = p.as_mut();
        crate::chrome::fill_rect(&mut view, rect, Rgba::opaque(0xff, 0xff, 0xff));
        corners::apply_rounding(
            &mut view,
            rect,
            &corners::quadrant_mask(radius),
            CornerRounding::ALL,
        );
    }
    p.pixels().iter().map(|px| px.alpha()).collect()
}

/// Write one band's coloured, premultiplied pixels into the texture.
///
/// Colour goes through `to_ts_color` (C0 decision 7) and every channel is
/// scaled by alpha (C0 decision 5).
fn blit_band(pix: &mut PixmapMut<'_>, alpha: &[u8], size: u32, y_offset: u32, colour: Rgba) {
    let (r, g, b) = to_ts_color(colour);
    let buffer_w = pix.width();
    let out = pix.pixels_mut();
    for y in 0..size {
        for x in 0..size {
            let a = alpha[(y * size + x) as usize];
            // The theme colour's own alpha scales the whole band, so a
            // translucent ring colour works without a second opacity knob.
            let a = ((a as u32 * colour.a as u32 + 127) / 255) as u8;
            let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            out[((y + y_offset) * buffer_w + x) as usize] =
                tiny_skia::PremultipliedColorU8::from_rgba(m(r), m(g), m(b), a)
                    .unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{SnapEdge, SnapFraction};

    fn style() -> RingStyle {
        RingStyle::new(6, 12)
    }

    fn texture(style: RingStyle) -> tiny_skia::Pixmap {
        let (w, h) = style.texture_size();
        let mut p = tiny_skia::Pixmap::new(w, h).unwrap();
        draw_bands(
            &mut p.as_mut(),
            style,
            Rgba::opaque(0xcb, 0xa6, 0xf7),
            Rgba::opaque(0x45, 0x47, 0x5a),
        );
        p
    }

    /// The ring lives inside the window rect (§8.0a), so its patch has no
    /// outset and its corner extent is the radius — but never smaller than the
    /// ring width, or a square theme would degenerate the nine-patch to
    /// nothing.
    #[test]
    fn ring_patch_has_no_outset_and_a_usable_corner() {
        let s = style();
        assert_eq!(s.patch().outset, 0);
        assert_eq!(s.patch().corner(), 12);
        assert_eq!(s.band_size(), 25);
        assert_eq!(s.texture_size(), (25, 100));

        // corner_radius = 0 must still leave room for the square outline.
        let square = RingStyle::new(6, 0);
        assert_eq!(square.patch().corner(), 6);
        assert!(!square.is_empty());
        assert!(RingStyle::new(0, 12).is_empty());
        // A theme cannot ask for more than the shared texture holds.
        assert_eq!(RingStyle::new(999, 12).width, MAX_RING_WIDTH);
    }

    /// §7.2 — the ring never covers client pixels.
    ///
    /// Stated as the property that actually matters rather than as "alpha is 0
    /// more than `width` in from the edge", which is **false**: the band
    /// follows the corner arc, so near a rounded corner it reaches further in
    /// from the straight edges than the width. The empty region is the inner
    /// *rounded* rect, so the invariant is that ring coverage and client
    /// coverage never sum past full anywhere.
    #[test]
    fn ring_texture_is_hollow_inside_the_window_rect() {
        let s = style();
        let p = texture(s);
        let size = s.band_size();
        let (tw, _) = s.texture_size();
        // The client's own coverage: the window rect, deflated by the ring and
        // rounded by what is left of the radius.
        let inner_side = size - s.width * 2;
        let client = shape_alpha(
            size,
            Rect { x: s.width as i32, y: s.width as i32, w: inner_side, h: inner_side },
            s.radius - s.width,
        );

        for band in Band::ALL {
            let off = band.y_offset(s);
            for y in 0..size {
                for x in 0..size {
                    let i = (y * size + x) as usize;
                    let ring = p.pixels()[((y + off) * tw + x) as usize].alpha() as u32;
                    assert!(
                        ring + client[i] as u32 <= 255,
                        "{band:?} overlaps client pixels at ({x}, {y}): \
                         ring {ring} + client {}",
                        client[i]
                    );
                }
            }
            // Dead centre is client, so the ring must be absent there...
            let mid = size / 2;
            assert_eq!(
                p.pixels()[((mid + off) * tw + mid) as usize].alpha(),
                0,
                "{band:?} painted the window centre"
            );
            // ...and it must be solid on the band's straight edges.
            assert_eq!(p.pixels()[(off * tw + mid) as usize].alpha(), 255, "{band:?} top edge");
            assert_eq!(
                p.pixels()[((off + size - 1) * tw + mid) as usize].alpha(),
                255,
                "{band:?} bottom edge"
            );
        }
    }

    /// §7.2 — the two colour variants differ **only** in colour. Byte-identical
    /// alpha is what makes the crossfade a clean dissolve instead of a shimmer,
    /// and it is only guaranteed because one alpha plane is coloured twice.
    #[test]
    fn ring_focused_and_muted_bands_have_identical_alpha() {
        let s = style();
        let p = texture(s);
        let size = s.band_size();
        let (tw, _) = s.texture_size();
        for (a_band, b_band) in
            [(Band::FocusedRound, Band::MutedRound), (Band::FocusedSquare, Band::MutedSquare)]
        {
            let (ao, bo) = (a_band.y_offset(s), b_band.y_offset(s));
            let mut differing_colour = 0;
            for y in 0..size {
                for x in 0..size {
                    let a = p.pixels()[((y + ao) * tw + x) as usize];
                    let b = p.pixels()[((y + bo) * tw + x) as usize];
                    assert_eq!(a.alpha(), b.alpha(), "{a_band:?}/{b_band:?} at ({x}, {y})");
                    if (a.red(), a.green(), a.blue()) != (b.red(), b.green(), b.blue()) {
                        differing_colour += 1;
                    }
                }
            }
            assert!(differing_colour > 0, "{a_band:?}/{b_band:?} are the same colour");
        }
    }

    /// The rounded band is actually rounded and the square band actually
    /// square — the corner texel is the one that tells them apart, and it is
    /// what C2's per-corner rule selects between.
    #[test]
    fn ring_square_band_fills_the_corner_the_rounded_band_cuts() {
        let s = style();
        let p = texture(s);
        let (tw, _) = s.texture_size();
        let at = |band: Band, x: u32, y: u32| {
            p.pixels()[((y + band.y_offset(s)) * tw + x) as usize].alpha()
        };
        assert_eq!(at(Band::FocusedRound, 0, 0), 0, "rounded band kept its corner texel");
        assert_eq!(at(Band::FocusedSquare, 0, 0), 255, "square band cut its corner texel");
    }

    /// C0 decisions 5 and 7 — the trap B6's QA found, in the one new raster.
    #[test]
    fn ring_texture_is_premultiplied_in_the_display_channel_order() {
        let s = RingStyle::new(3, 6);
        let (w, h) = s.texture_size();
        let mut p = tiny_skia::Pixmap::new(w, h).unwrap();
        draw_bands(&mut p.as_mut(), s, Rgba::opaque(0xff, 0x00, 0x00), Rgba::opaque(0, 0, 0));
        // True red must land in tiny-skia's blue byte (C0 decision 7).
        let mid = s.band_size() / 2;
        let px = p.pixels()[mid as usize];
        assert_eq!(px.alpha(), 255);
        assert_eq!((px.red(), px.green(), px.blue()), (0, 0, 255));
        for px in p.pixels() {
            assert!(
                px.red() <= px.alpha() && px.green() <= px.alpha() && px.blue() <= px.alpha(),
                "not premultiplied: {px:?}"
            );
        }
    }

    /// Each slice reads the band its corner's rounding calls for, and the
    /// stretched strips always read the rounded band (they are identical in
    /// both, so nobody downstream has to think about it).
    ///
    /// The mix is written out rather than derived from `corners::rounding_for`,
    /// deliberately: **which** corners round is that function's policy — and it
    /// changed on 2026-08-29 — while this test is about the band *mapping*,
    /// which must keep working for any mix. Deriving it here made a policy
    /// change look like a ring regression.
    #[test]
    fn ring_slices_pick_their_band_from_the_corner_rule() {
        let s = style();
        // An arbitrary mix: right corners round, left corners square.
        let rounding = corners::CornerRounding { tl: false, tr: true, bl: false, br: true };
        assert_eq!(band_for(SlicePos::TopLeft, true, rounding), Band::FocusedSquare);
        assert_eq!(band_for(SlicePos::TopRight, true, rounding), Band::FocusedRound);
        assert_eq!(band_for(SlicePos::BottomLeft, false, rounding), Band::MutedSquare);
        assert_eq!(band_for(SlicePos::BottomRight, false, rounding), Band::MutedRound);
        for strip in [SlicePos::Top, SlicePos::Bottom, SlicePos::Left, SlicePos::Right] {
            assert_eq!(band_for(strip, true, rounding), Band::FocusedRound, "{strip:?}");
        }

        // And that choice reaches the sample rects, all of which must stay
        // inside the texture — a sample that leaves it is a channel teardown.
        let rect = Rect { x: 40, y: 90, w: 400, h: 300 };
        let (_, th) = s.texture_size();
        let ss = slices(rect, s, true, rounding);
        assert_eq!(ss.len(), 8);
        for sl in &ss {
            assert!(sl.sample.y >= 0 && sl.sample.y as u32 + sl.sample.h <= th, "{sl:?}");
        }
        let tl = ss.iter().find(|x| x.pos == SlicePos::TopLeft).unwrap();
        assert_eq!(tl.sample.y as u32, Band::FocusedSquare.y_offset(s));
        let tr = ss.iter().find(|x| x.pos == SlicePos::TopRight).unwrap();
        assert_eq!(tr.sample.y as u32, Band::FocusedRound.y_offset(s));

        // The destinations are local and position-independent, so a move is
        // one SetTranslation (inherited from the shared nine-patch).
        let moved = slices(Rect { x: -700, y: 12, w: 400, h: 300 }, s, true, rounding);
        assert_eq!(
            ss.iter().map(|x| x.dest).collect::<Vec<_>>(),
            moved.iter().map(|x| x.dest).collect::<Vec<_>>()
        );
        assert_eq!(local_translation(), (0, 0));
    }

    /// §7.4 — the gating table. The ring is a signature visual, so it is on
    /// almost always; the exceptions are the two states with nothing to ring.
    #[test]
    fn ring_gating_covers_every_state_and_mode() {
        let snapped = WindowState::Snapped(SnapEdge::Left, SnapFraction::Half);
        for (state, want) in [
            (WindowState::Normal, true),
            (snapped, true),
            (WindowState::Maximized, true),
            (WindowState::Fullscreen, false),
            (WindowState::Minimized, false),
        ] {
            for mode in [WindowMode::Floating, WindowMode::Tiled] {
                assert_eq!(shows_ring(state, mode), want, "{state:?} {mode:?}");
            }
        }
    }

    /// §7.3 / C4 §8.4 — exactly one set is lit, and it is lit **fully**.
    ///
    /// The "never anything in between" clause is the one that matters: it is
    /// what would fail if a translucency knob came back, and C4 decided
    /// against translucency as a way of meaning something.
    #[test]
    fn ring_opacity_lights_exactly_one_set_fully() {
        assert_eq!(ring_opacity(true), (1.0, 0.0));
        assert_eq!(ring_opacity(false), (0.0, 1.0));
        for focused in [true, false] {
            let (a, b) = ring_opacity(focused);
            assert!(
                (a == 0.0 || a == 1.0) && (b == 0.0 || b == 1.0),
                "a ring set must be fully lit or fully dark, got ({a}, {b})"
            );
            assert_eq!(a + b, 1.0, "exactly one set is lit");
        }
    }
}
