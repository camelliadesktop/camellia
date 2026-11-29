// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! D3a — the sliced title bar: the pure half.
//!
//! A window's header is cut into four pieces that are each invariant under a
//! width change, baked side by side into one atlas, and re-assembled on screen
//! with `SetImageSampleRegion` + `SetImageDestinationSize`. Only the piece that
//! carries no recognisable shape — a single column of flat background — is ever
//! stretched, so a resize costs **no raster and no stretch**:
//!
//! ```text
//! atlas   |- left cap -|- mid 1px -|------ right cap ------|------- title -------|
//! screen  |- left cap -|--------- mid (stretched) ---------|-- right cap --|
//!                            |------ title ------|          (overlaid, opaque)
//! ```
//!
//! This is [B11](../../../documentation/b11_resize_envelope.md)'s principle —
//! allocate an envelope once, then *crop* rather than redraw — applied to
//! chrome. The tile already had B11's first half (it is allocated at display
//! width and never reallocated); this module is the second.
//!
//! Pure and Fuchsia-agnostic like the rest of `render/`, for the reason
//! [`super::nine_slice`] gives: `SetImageSampleRegion` **errors** if the rect
//! leaves the image, so a sample that walks off the atlas is a channel
//! teardown, not a visual smear. Every sample this module produces is covered
//! by a property test.
//!
//! Design: [documentation/d3a_sliced_title_bar.md](../../../documentation/d3a_sliced_title_bar.md).

use tiny_skia::PixmapMut;

use crate::chrome::{ChromePalette, Rgba, fill_rect};
use crate::layout::Rect;
use crate::render::control_icons::{self, WindowControl};
use crate::render::corners::{CornerMask, CornerRounding, MAX_CORNER_RADIUS, apply_rounding};
use crate::render::hover::ChromeMetrics;

/// The four pieces a header is cut into. The order is the order they are baked
/// into the atlas, the order their Flatland images are created in, and the
/// order they are attached as children — so a piece's index is stable for the
/// lifetime of a window, and the last one drawn (the title) is the one that
/// sits on top.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeaderPiece {
    /// Rounded top-left corner and the padding beside it. Focus-invariant.
    LeftCap,
    /// One column of flat header background, stretched to fill the middle.
    Mid,
    /// The window controls and the rounded top-right corner.
    RightCap,
    /// The shaped title, baked **over** the header background (see the module
    /// design §4.4) so it composites as an opaque replacement of the mid.
    Title,
}

impl HeaderPiece {
    pub const ALL: [HeaderPiece; 4] =
        [HeaderPiece::LeftCap, HeaderPiece::Mid, HeaderPiece::RightCap, HeaderPiece::Title];

    pub fn index(self) -> usize {
        match self {
            HeaderPiece::LeftCap => 0,
            HeaderPiece::Mid => 1,
            HeaderPiece::RightCap => 2,
            HeaderPiece::Title => 3,
        }
    }
}

/// A set of pieces, as a bitmask — the "which parts of the header changed?"
/// answer that replaces the old boolean "does this tile need a raster?".
///
/// A `u8` rather than a `HashSet`: this is computed once per window per layout
/// pass, and the render loop is required to be allocation-free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PieceMask(u8);

impl PieceMask {
    pub const NONE: PieceMask = PieceMask(0);
    pub const ALL: PieceMask = PieceMask(0b1111);
    /// Both caps: what a corner-rounding or maximize-glyph change touches.
    pub const CAPS: PieceMask = PieceMask(0b0000_0101);
    /// What a focus change recolours: the control glyphs and the title text.
    pub const FOCUS: PieceMask = PieceMask(0b0000_1100);

    pub fn of(piece: HeaderPiece) -> Self {
        PieceMask(1 << piece.index())
    }

    pub fn contains(self, piece: HeaderPiece) -> bool {
        self.0 & (1 << piece.index()) != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn union(self, other: PieceMask) -> Self {
        PieceMask(self.0 | other.0)
    }

    pub fn insert(&mut self, other: PieceMask) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: PieceMask) {
        self.0 &= !other.0;
    }

    pub fn iter(self) -> impl Iterator<Item = HeaderPiece> {
        HeaderPiece::ALL.into_iter().filter(move |p| self.contains(*p))
    }
}

/// How the four pieces are laid out inside the tile's one buffer.
///
/// The caps are baked at their **maxima** rather than at the current theme's
/// values, so a live reload of the corner radius or the control metrics is
/// absorbed by a re-raster instead of needing a new buffer. `title_w` takes
/// what is left, which is comfortably more than the widest `avail` any window
/// can ask for — and [`title_avail`] enforces that rather than assuming it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderAtlas {
    pub cap_l: u32,
    pub cap_r: u32,
    pub title_w: u32,
    pub height: u32,
}

impl HeaderAtlas {
    /// Lay out an atlas for a `display_w`-wide display and a `title_h`-tall
    /// strip. `reserved_max` is `controls_reserved_width` at the full display
    /// width — the widest control row this desktop can produce.
    pub fn new(display_w: u32, title_h: u32, reserved_max: u32) -> Self {
        let display_w = display_w.max(1);
        let cap_l = MAX_CORNER_RADIUS.max(1);
        let cap_r = (reserved_max + MAX_CORNER_RADIUS).max(1);
        // Whatever is left. `max(1)` so a pathologically narrow display still
        // produces a well-formed atlas rather than a zero-width image.
        let title_w = display_w.saturating_sub(cap_l + cap_r).max(1);
        Self { cap_l, cap_r, title_w, height: title_h.max(1) }
    }

    /// Total atlas width: `display_w + MID_GUARD` for any display wide enough
    /// to hold both caps, which is the whole of this design's memory cost.
    pub fn width(&self) -> u32 {
        self.cap_l + MID_GUARD + self.cap_r + self.title_w
    }

    /// Where a piece is baked, in atlas coordinates.
    pub fn bake(&self, piece: HeaderPiece) -> Rect {
        let (x, w) = match piece {
            HeaderPiece::LeftCap => (0, self.cap_l),
            HeaderPiece::Mid => (self.cap_l, MID_GUARD),
            HeaderPiece::RightCap => (self.cap_l + MID_GUARD, self.cap_r),
            HeaderPiece::Title => (self.cap_l + MID_GUARD + self.cap_r, self.title_w),
        };
        Rect { x: x as i32, y: 0, w, h: self.height }
    }

    /// The single texel the stretched mid slots sample: the **centre** of the
    /// flat guard, so filtering at the stretched edges can only ever reach the
    /// same colour.
    pub fn mid_texel(&self) -> i32 {
        self.bake(HeaderPiece::Mid).x + (MID_GUARD / 2) as i32
    }
}

/// Where a piece is *placed* on screen.
///
/// Distinct from [`HeaderPiece`], which is a region of the atlas and therefore a
/// raster target: the flat background column is baked **once** and placed
/// **twice**, to the left and to the right of the title.
///
/// **The split is not cosmetic — it is what keeps a fade correct.** Flatland
/// has no group opacity: "opacity is applied to each child individually"
/// (`flatland.fidl:670-674`). So two *overlapping* opaque surfaces under a
/// fading parent composite to `1 - (1-a)^2`, not `a` — at half opacity the
/// overlap is three-quarters covered. D3a shipped the title as an opaque piece
/// laid **over** the mid, and during a minimize the title's patch of header
/// stayed visibly darker than the rest of it for exactly that reason. Disjoint
/// slots have no overlap to double, so the whole header fades as one.
///
/// This is C4 §8's hazard, which the ring already demonstrates against the
/// titlebar's edge; D3a added a second instance inside the header itself, where
/// before there had been a single flat image and nothing to overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeaderSlot {
    LeftCap,
    /// Flat background between the left cap and the title.
    MidLeft,
    Title,
    /// Flat background between the title and the right cap.
    MidRight,
    RightCap,
}

impl HeaderSlot {
    /// Left to right, which is also the order they are created and attached.
    pub const ALL: [HeaderSlot; 5] = [
        HeaderSlot::LeftCap,
        HeaderSlot::MidLeft,
        HeaderSlot::Title,
        HeaderSlot::MidRight,
        HeaderSlot::RightCap,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).expect("ALL is exhaustive")
    }

    /// The atlas region this slot samples. Both mid slots share one.
    pub fn piece(self) -> HeaderPiece {
        match self {
            HeaderSlot::LeftCap => HeaderPiece::LeftCap,
            HeaderSlot::MidLeft | HeaderSlot::MidRight => HeaderPiece::Mid,
            HeaderSlot::Title => HeaderPiece::Title,
            HeaderSlot::RightCap => HeaderPiece::RightCap,
        }
    }
}

/// One piece's placement: where to sample the atlas, and where to put it in the
/// tile root's **local** coordinate space.
///
/// `dest` is local on purpose — since C5a the window's position is carried by
/// its frame transform, so these depend only on the window's *size* and a move
/// costs nothing here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeaderSlice {
    pub slot: HeaderSlot,
    pub sample: Rect,
    pub dest: Rect,
}

/// The title's placement within the strip, as the caller measured it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TitlePlacement {
    /// Left edge in strip-local coordinates.
    pub x: i32,
    /// Width of the baked ink, in pixels.
    pub w: u32,
}

/// Width of the flat background column baked into the atlas.
///
/// **Three, not one, and the two extra texels are the point.** The mid slots
/// sample a single texel and stretch it across the whole span, and Scenic
/// filters that stretch — so a sample sitting at the very edge of its flat
/// region can pick up whatever is baked next door. With one texel that was
/// harmless while the mid ran *under* the title, because its only edges were
/// against the caps; splitting it in two (see [`HeaderSlot`]) gave it interior
/// edges and the bleed became a visible one-pixel column, measured on device at
/// 4/255 against the header colour.
///
/// A guard column either side of the sampled one means filtering can only ever
/// reach the same flat colour. Same argument C3 makes for its blur texture's
/// converged centre, and it costs two columns of atlas.
pub const MID_GUARD: u32 = 3;

/// Quantum the title's fitting width is rounded down to.
///
/// The B6 shaped-title cache keys on the available width, and `avail` is a
/// linear function of the window's width — so without this every distinct
/// width during a horizontal drag is a cache miss and a full shaping pass.
/// Rounding down to a quantum turns a 400 px drag's ~400 misses into ~12, and
/// makes them *hits* on the way back.
pub const FIT_QUANTUM: u32 = 32;

/// The width a title is fitted to: `avail`, rounded down to [`FIT_QUANTUM`].
///
/// Below one quantum the value passes through, so a narrow window still shows
/// an ellipsis rather than nothing.
pub fn fit_avail(avail: u32) -> u32 {
    if avail < FIT_QUANTUM { avail } else { avail - avail % FIT_QUANTUM }
}

/// What a title's last fitting produced — enough to decide, without shaping
/// anything, whether the *next* width needs a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TitleFit {
    /// The quantised width it was fitted to.
    pub avail_q: u32,
    /// The ink that came out, in whole pixels.
    pub ink: u32,
    /// Whether the text had to be shortened to fit.
    pub ellipsized: bool,
}

/// Whether a title must be re-fitted (and so re-shaped and re-rastered) for a
/// slot of `avail` pixels.
///
/// **This is the rule the first FEMU measurement corrected.** Re-fitting
/// whenever the *quantised* width changes is what D3a shipped, and it made a
/// resize drag cost one title raster per 32 px travelled — measured at exactly
/// 1 raster per shaping miss, ~16 KB each, with the caps and the mid correctly
/// costing nothing. But a title that *fits* shapes to the identical text and
/// the identical width at every `avail` at or above its own ink, so almost all
/// of those were re-deriving a result they already had.
///
/// The honest trigger is the one that changes the answer:
///
/// 1. **It no longer fits** (`ink > avail`) — a correctness condition, checked
///    exactly rather than quantised, because an overflowing title would run
///    under the window controls.
/// 2. **It is ellipsized and the room changed** — only then can a new fitting
///    show more or less text, and only at quantum granularity, so a long title
///    still costs at most one re-fit per [`FIT_QUANTUM`] of travel.
///
/// A title that fits and keeps fitting therefore costs **nothing at all** for
/// the whole of a resize: it is repositioned, never re-shaped.
pub fn needs_refit(fit: Option<TitleFit>, avail: u32) -> bool {
    let Some(fit) = fit else {
        // Never fitted: anything at all is a change.
        return true;
    };
    if fit.ink > avail {
        return true;
    }
    fit.ellipsized && fit_avail(avail) != fit.avail_q
}

/// How much room the title has in a `cell_w`-wide strip, before quantisation.
///
/// Three bounds, and the second and third are what make §4.5's sample
/// invariants hold by construction rather than by argument:
///
/// 1. C1's rule — the strip minus the left padding and the control row;
/// 2. never wider than the mid span, so an opaque title can never intrude on a
///    cap and square off a rounded corner;
/// 3. never wider than the baked title piece, so its sample cannot leave the
///    atlas.
pub fn title_avail(atlas: &HeaderAtlas, cell_w: u32, m: ChromeMetrics, radius: u32) -> u32 {
    let strip = Rect { x: 0, y: 0, w: cell_w, h: atlas.height };
    let pad = m.ring_width + m.title_padding;
    let reserved = control_icons::controls_reserved_width(strip, m) + m.control_spacing;
    let by_rule = cell_w.saturating_sub(pad + reserved);
    let (l_w, r_w) =
        cap_widths(atlas, cell_w, control_icons::controls_reserved_width(strip, m), radius);
    let mid_w = cell_w.saturating_sub(l_w + r_w);
    by_rule.min(mid_w).min(atlas.title_w)
}

/// On-screen widths of the two caps for a `cell_w`-wide strip.
///
/// The right cap must cover both the control row and the top-right arc; the
/// left cap covers the top-left arc. When the strip is too narrow for both, the
/// caps clamp from the **inside**, keeping their outer edge — the same rule
/// [`super::nine_slice::slices`] states for small windows, and for the same
/// reason: the outer silhouette is what the eye reads.
pub fn cap_widths(atlas: &HeaderAtlas, cell_w: u32, reserved: u32, radius: u32) -> (u32, u32) {
    let r_w = reserved.max(radius).min(atlas.cap_r).min(cell_w);
    let l_w = radius.min(atlas.cap_l).min(cell_w - r_w);
    (l_w, r_w)
}

/// The pieces to show for a strip of width `cell_w`, and where each one samples
/// and lands. Returns a fixed-size array so the per-frame path allocates
/// nothing; `None` means "this piece has no pixels right now", which the
/// Flatland adapter realises by hiding it (Flatland has no zero-sized image).
///
/// `title` is `None` when there is nothing to draw.
pub fn slices(
    atlas: &HeaderAtlas,
    cell_w: u32,
    reserved: u32,
    radius: u32,
    title: Option<TitlePlacement>,
) -> [Option<HeaderSlice>; 5] {
    let h = atlas.height;
    let none = [None, None, None, None, None];
    if cell_w == 0 || h == 0 {
        return none;
    }
    let (l_w, r_w) = cap_widths(atlas, cell_w, reserved, radius);
    let mid_w = cell_w - l_w - r_w;

    let left_bake = atlas.bake(HeaderPiece::LeftCap);
    let right_bake = atlas.bake(HeaderPiece::RightCap);
    let title_bake = atlas.bake(HeaderPiece::Title);

    // The title's on-screen span, clamped into the mid so it can never touch a
    // cap: an opaque title over a rounded corner would square it off.
    let placed = title.and_then(|t| {
        let w = t.w.min(atlas.title_w);
        if w == 0 || mid_w == 0 || w > mid_w {
            return None;
        }
        let lo = l_w as i32;
        let hi = (cell_w - r_w) as i32 - w as i32;
        (hi >= lo).then(|| (t.x.clamp(lo, hi), w))
    });

    // The flat background either side of it. **Disjoint from the title**, which
    // is the whole point: overlapping opaque surfaces do not fade correctly
    // under Flatland's per-child opacity (see `HeaderSlot`).
    let (left_mid, right_mid) = match placed {
        Some((tx, tw)) => {
            let a = (tx - l_w as i32).max(0) as u32;
            let b = mid_w - a - tw;
            (a, b)
        }
        None => (mid_w, 0),
    };

    let flat = |x: i32, w: u32, slot: HeaderSlot| {
        (w > 0).then(|| HeaderSlice {
            slot,
            sample: Rect { x: atlas.mid_texel(), y: 0, w: 1, h },
            dest: Rect { x, y: 0, w, h },
        })
    };

    let left = (l_w > 0).then_some(HeaderSlice {
        slot: HeaderSlot::LeftCap,
        // Leftmost `l_w` columns: the outer edge, so clamping eats the inner
        // half of the cap rather than the arc.
        sample: Rect { x: left_bake.x, y: 0, w: l_w, h },
        dest: Rect { x: 0, y: 0, w: l_w, h },
    });
    let mid_left = flat(l_w as i32, left_mid, HeaderSlot::MidLeft);
    let title_slice = placed.map(|(tx, tw)| HeaderSlice {
        slot: HeaderSlot::Title,
        sample: Rect { x: title_bake.x, y: 0, w: tw, h },
        dest: Rect { x: tx, y: 0, w: tw, h },
    });
    let mid_right =
        placed.and_then(|(tx, tw)| flat(tx + tw as i32, right_mid, HeaderSlot::MidRight));
    let right = (r_w > 0).then(|| HeaderSlice {
        slot: HeaderSlot::RightCap,
        // **Rightmost** `r_w` columns. `control_layout` anchors the controls to
        // the strip's right edge and drops them from the left, so the surviving
        // controls of any narrower window are exactly the ones this keeps —
        // which is why a control dropping costs no raster at all.
        sample: Rect { x: right_bake.x + (atlas.cap_r - r_w) as i32, y: 0, w: r_w, h },
        dest: Rect { x: (cell_w - r_w) as i32, y: 0, w: r_w, h },
    });

    [left, mid_left, title_slice, mid_right, right]
}

// --- the piece painters ------------------------------------------------
//
// Each paints into the atlas at its baked origin, in the header's own colours.
// They are pure over a `PixmapMut` (like `control_icons::draw_control`), so the
// picture each piece carries is testable without a compositor.

/// The left cap: header background with C2's top-left corner rounded away.
pub fn paint_left_cap(
    pix: &mut PixmapMut<'_>,
    atlas: &HeaderAtlas,
    palette: &ChromePalette,
    mask: &CornerMask,
    rounding: CornerRounding,
) {
    let bake = atlas.bake(HeaderPiece::LeftCap);
    fill_rect(pix, bake, palette.focused);
    // Only `tl` is meaningful here: the WM owns no bottom pixels (C2 §2b), and
    // the top-right arc lives in the other cap.
    apply_rounding(
        pix,
        bake,
        mask,
        CornerRounding { tl: rounding.tl, tr: false, bl: false, br: false },
    );
}

/// The mid column: one pixel of flat header background. The only piece that is
/// ever stretched, and the reason stretching is invisible.
pub fn paint_mid(pix: &mut PixmapMut<'_>, atlas: &HeaderAtlas, palette: &ChromePalette) {
    fill_rect(pix, atlas.bake(HeaderPiece::Mid), palette.focused);
}

/// The right cap: header background, C2's top-right corner rounded away, and
/// the full control row drawn at its canonical right-anchored positions.
///
/// Always all three controls, whatever the window's width — a narrower window
/// samples fewer of them (§4.4) instead of getting its own raster.
pub fn paint_right_cap(
    pix: &mut PixmapMut<'_>,
    atlas: &HeaderAtlas,
    palette: &ChromePalette,
    mask: &CornerMask,
    rounding: CornerRounding,
    m: ChromeMetrics,
    maximized: bool,
    focused: bool,
) {
    let bake = atlas.bake(HeaderPiece::RightCap);
    fill_rect(pix, bake, palette.focused);
    apply_rounding(
        pix,
        bake,
        mask,
        CornerRounding { tl: false, tr: rounding.tr, bl: false, br: false },
    );
    for slot in control_icons::control_layout(bake, m) {
        let colour = control_colour(palette, slot.control, focused);
        control_icons::draw_control(
            pix,
            control_icons::icon_for(slot.control, maximized),
            control_icons::icon_rect(slot.rect, m),
            colour,
        );
    }
}

/// The colour a control's glyph is drawn in: libcosmic's rule, accent when the
/// window is focused and a muted grey when it is not, with close free to carry
/// its own destructive tint.
pub fn control_colour(palette: &ChromePalette, control: WindowControl, focused: bool) -> Rgba {
    if !focused {
        return palette.unfocused;
    }
    match control {
        WindowControl::Close => palette.close_button,
        _ => palette.control_accent,
    }
}

/// Fill the title piece's background before the glyphs are blitted over it.
///
/// The title is baked **opaque** rather than composited transparently, so the
/// text's antialiasing keeps going through tiny-skia's sRGB blend exactly as
/// C1 established. Compositing it over the mid instead would move that blend
/// into Scenic's linear light and visibly change the glyph weight.
pub fn paint_title_bg(
    pix: &mut PixmapMut<'_>,
    atlas: &HeaderAtlas,
    palette: &ChromePalette,
    w: u32,
) {
    let bake = atlas.bake(HeaderPiece::Title);
    fill_rect(pix, Rect { w: w.min(bake.w), ..bake }, palette.focused);
}

/// Bytes one piece's buffer copy carries: `w` columns of every row.
///
/// The whole of D3a's bandwidth story goes through here, which is why it is a
/// function rather than an expression at the call site — a resize copies
/// nothing at all, a focus change copies the control cap plus the title, and
/// only a theme reload or a new window copies the full atlas.
pub fn piece_copy_bytes(atlas: &HeaderAtlas, w: u32) -> u64 {
    w as u64 * atlas.height as u64 * 4
}

/// Where a title of `text_w` pixels starts, given the cap widths — C1's centred
/// rule, with the left clamp raised to the left cap so an opaque title can
/// never overlap a rounded corner.
pub fn title_x(cell_w: u32, text_w: f32, m: ChromeMetrics, l_w: u32, reserved: u32) -> i32 {
    let pad = (m.ring_width + m.title_padding).max(l_w);
    crate::chrome_tile::centred_title_x(cell_w, text_w, pad, reserved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::corners::quadrant_mask;

    fn metrics() -> ChromeMetrics {
        ChromeMetrics::default()
    }

    fn atlas_for(display_w: u32) -> HeaderAtlas {
        let m = metrics();
        let strip = Rect { x: 0, y: 0, w: display_w, h: m.title_bar_height };
        HeaderAtlas::new(
            display_w,
            m.title_bar_height,
            control_icons::controls_reserved_width(strip, m),
        )
    }

    /// Deterministic LCG, matching the house style in `buffer_ring.rs`: a
    /// reproducible sweep with no `rand` dependency.
    fn lcg(seed: u64) -> impl FnMut() -> u32 {
        let mut state = seed;
        move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32
        }
    }

    /// The atlas costs exactly one column over today's display-wide strip —
    /// the whole of D3a's memory story, stated as a test so it cannot drift.
    #[test]
    fn atlas_is_one_pixel_wider_than_the_display() {
        for display_w in [800u32, 1024, 1920, 3840] {
            assert_eq!(
                atlas_for(display_w).width(),
                display_w + MID_GUARD,
                "display_w={display_w}"
            );
        }
    }

    /// The sampled mid texel has a flat guard either side of it, inside the
    /// mid's own baked region — which is what stops a stretched sample bleeding
    /// a neighbouring piece's pixels into the header.
    #[test]
    fn mid_texel_has_a_guard_column_on_each_side() {
        let atlas = atlas_for(1920);
        let bake = atlas.bake(HeaderPiece::Mid);
        let t = atlas.mid_texel();
        assert!(t > bake.x, "no guard to the left of the sampled texel");
        assert!(t < bake.x + bake.w as i32 - 1, "no guard to the right");
    }

    /// The baked pieces tile the atlas exactly: every piece is inside it, and
    /// together they cover it with no overlap.
    #[test]
    fn bake_tiles_the_atlas() {
        let atlas = atlas_for(1920);
        let mut x = 0;
        for piece in HeaderPiece::ALL {
            let b = atlas.bake(piece);
            assert_eq!(b.x, x, "{piece:?} does not abut its predecessor");
            assert_eq!(b.h, atlas.height);
            x += b.w as i32;
        }
        assert_eq!(x as u32, atlas.width());
    }

    /// §8.1 — **every** slot tiles `[0, cell_w)` exactly for any window width
    /// and any title: no gap, no overlap, nothing past the end.
    ///
    /// Overlap is the part that matters and the part D3a got wrong. Flatland
    /// applies opacity to each child individually, so two overlapping opaque
    /// slots composite to `1 - (1-a)^2` under a fading parent — during a
    /// minimize the title's patch of header stayed visibly darker than the rest
    /// of it. Disjoint slots have nothing to double.
    #[test]
    fn every_slot_tiles_the_strip_without_overlapping() {
        let atlas = atlas_for(1920);
        let m = metrics();
        let mut rng = lcg(0x5107_5107_5107_5107);
        for _ in 0..20_000 {
            let cell_w = rng() % 2000;
            let radius = rng() % (MAX_CORNER_RADIUS + 1);
            let strip = Rect { x: 0, y: 0, w: cell_w, h: m.title_bar_height };
            let reserved = control_icons::controls_reserved_width(strip, m);
            let avail = title_avail(&atlas, cell_w, m, radius);
            let text_w = if avail == 0 { 0 } else { rng() % (avail + 1) };
            let (l_w, _) = cap_widths(&atlas, cell_w, reserved, radius);
            let placement =
                TitlePlacement { x: title_x(cell_w, text_w as f32, m, l_w, reserved), w: text_w };
            let s = slices(&atlas, cell_w, reserved, radius, Some(placement));

            // Sorted by destination, the slots must abut exactly and cover the
            // whole strip.
            let mut spans: Vec<(i32, i32)> =
                s.iter().flatten().map(|x| (x.dest.x, x.dest.x + x.dest.w as i32)).collect();
            spans.sort();
            let mut next = 0i32;
            for (a, b) in &spans {
                assert_eq!(*a, next, "gap or overlap at cell_w={cell_w}: {spans:?}");
                assert!(b > a, "empty slot survived: {spans:?}");
                next = *b;
            }
            if cell_w > 0 {
                assert_eq!(next, cell_w as i32, "cell_w={cell_w} not covered: {spans:?}");
            }
        }
    }

    /// §8.1 (legacy shape) — the background slots alone still tile when there
    /// is no title at all, which is the degenerate case the split introduced.
    #[test]
    fn background_pieces_tile_the_strip() {
        let atlas = atlas_for(1920);
        let m = metrics();
        let mut rng = lcg(0x0d3a_0d3a_0d3a_0d3a);
        for _ in 0..20_000 {
            let cell_w = rng() % 2000;
            let radius = rng() % (MAX_CORNER_RADIUS + 1);
            let strip = Rect { x: 0, y: 0, w: cell_w, h: m.title_bar_height };
            let reserved = control_icons::controls_reserved_width(strip, m);
            let s = slices(&atlas, cell_w, reserved, radius, None);
            let mut covered = 0i64;
            let mut next_x = 0i32;
            for slice in s.iter().flatten() {
                assert_eq!(slice.dest.x, next_x, "gap or overlap at cell_w={cell_w}");
                next_x += slice.dest.w as i32;
                covered += slice.dest.w as i64;
            }
            if cell_w > 0 {
                assert_eq!(covered, cell_w as i64, "cell_w={cell_w} not fully covered");
                assert_eq!(next_x as u32, cell_w);
            }
        }
    }

    /// §8.2 — the property that turns an off-by-one from a Flatland channel
    /// teardown into a red test. Every sample any window width can produce
    /// stays inside the atlas.
    #[test]
    fn every_sample_is_inside_the_atlas() {
        let atlas = atlas_for(1920);
        let m = metrics();
        let aw = atlas.width() as i32;
        let ah = atlas.height as i32;
        let mut rng = lcg(0x5eed_1234_5eed_1234);
        for _ in 0..20_000 {
            let cell_w = rng() % 2000;
            let radius = rng() % (MAX_CORNER_RADIUS + 1);
            let strip = Rect { x: 0, y: 0, w: cell_w, h: m.title_bar_height };
            let reserved = control_icons::controls_reserved_width(strip, m);
            let avail = title_avail(&atlas, cell_w, m, radius);
            let text_w = if avail == 0 { 0 } else { rng() % (avail + 1) };
            let (l_w, _) = cap_widths(&atlas, cell_w, reserved, radius);
            let placement =
                TitlePlacement { x: title_x(cell_w, text_w as f32, m, l_w, reserved), w: text_w };
            for slice in
                slices(&atlas, cell_w, reserved, radius, Some(placement)).into_iter().flatten()
            {
                assert!(slice.sample.x >= 0, "{slice:?}");
                assert!(
                    slice.sample.x + slice.sample.w as i32 <= aw,
                    "{slice:?} at cell_w={cell_w}"
                );
                assert!(slice.sample.y + slice.sample.h as i32 <= ah, "{slice:?}");
                assert!(slice.sample.w > 0 && slice.sample.h > 0, "{slice:?}");
            }
        }
    }

    /// §8.3 — **the load-bearing property**. The right cap is baked once with
    /// all three controls; a narrower window samples fewer of them. This
    /// asserts the resulting on-screen control boxes are byte-for-byte the ones
    /// `control_layout` (and therefore C7's hit test) computes for that window,
    /// so what is drawn and what is clickable cannot diverge across the slice.
    #[test]
    fn sliced_control_row_matches_the_hit_test_at_every_width() {
        let atlas = atlas_for(1920);
        let m = metrics();
        let bake = atlas.bake(HeaderPiece::RightCap);
        let baked = control_icons::control_layout(bake, m);
        assert_eq!(baked.len(), 3, "the cap must bake the full control row");

        for cell_w in 1u32..1200 {
            let strip = Rect { x: 0, y: 0, w: cell_w, h: m.title_bar_height };
            let reserved = control_icons::controls_reserved_width(strip, m);
            let wanted = control_icons::control_layout(strip, m);
            let cap_slot = slices(&atlas, cell_w, reserved, 12, None)[HeaderSlot::RightCap.index()];
            let Some(cap) = cap_slot else {
                assert!(wanted.is_empty(), "cell_w={cell_w} lost a cap that still has controls");
                continue;
            };
            for slot in &wanted {
                let from_bake = baked
                    .iter()
                    .find(|b| b.control == slot.control)
                    .expect("the cap bakes every control");
                // Where the baked control lands once the cap is sampled and
                // placed: bake x -> sample-relative -> dest.
                let on_screen_x = cap.dest.x + (from_bake.rect.x - cap.sample.x);
                assert_eq!(
                    on_screen_x, slot.rect.x,
                    "{:?} at cell_w={cell_w}: sliced {on_screen_x} vs hit-test {}",
                    slot.control, slot.rect.x
                );
                assert_eq!(from_bake.rect.y, slot.rect.y);
                assert_eq!(from_bake.rect.w, slot.rect.w);
            }
        }
    }

    /// §8.4 — a strip too narrow for both caps clamps from the inside and drops
    /// the mid, rather than producing a negative width or a sample off the end.
    #[test]
    fn small_strips_keep_their_silhouette() {
        let atlas = atlas_for(1920);
        for cell_w in 0u32..40 {
            let (l_w, r_w) = cap_widths(&atlas, cell_w, 123, 12);
            assert!(l_w + r_w <= cell_w, "cell_w={cell_w}: caps {l_w}+{r_w} overflow");
            // The right cap -- the one carrying the controls and the arc the
            // eye reads at the free corner -- keeps its width for as long as
            // there is any strip at all.
            assert_eq!(r_w, 123.min(cell_w), "cell_w={cell_w}");
            let s = slices(&atlas, cell_w, 123, 12, None);
            if cell_w <= 123 {
                assert!(
                    s[HeaderSlot::MidLeft.index()].is_none(),
                    "cell_w={cell_w} should have no mid"
                );
            }
        }
    }

    /// §8.5 — an opaque title never touches a cap and never exceeds its baked
    /// piece, which are the two invariants that let it be opaque at all.
    #[test]
    fn the_title_stays_between_the_caps() {
        let atlas = atlas_for(1920);
        let m = metrics();
        let mut rng = lcg(0x7171_0000_0000_0001);
        for _ in 0..20_000 {
            let cell_w = rng() % 2000;
            let radius = rng() % (MAX_CORNER_RADIUS + 1);
            let strip = Rect { x: 0, y: 0, w: cell_w, h: m.title_bar_height };
            let reserved = control_icons::controls_reserved_width(strip, m);
            let avail = title_avail(&atlas, cell_w, m, radius);
            if avail == 0 {
                continue;
            }
            let text_w = rng() % (avail + 1);
            let (l_w, r_w) = cap_widths(&atlas, cell_w, reserved, radius);
            let placement =
                TitlePlacement { x: title_x(cell_w, text_w as f32, m, l_w, reserved), w: text_w };
            let Some(title) = slices(&atlas, cell_w, reserved, radius, Some(placement))
                [HeaderSlot::Title.index()]
            else {
                continue;
            };
            assert!(title.dest.x >= l_w as i32, "title intrudes on the left cap");
            assert!(
                title.dest.x + title.dest.w as i32 <= (cell_w - r_w) as i32,
                "title intrudes on the right cap at cell_w={cell_w}"
            );
            assert!(title.sample.w <= atlas.title_w);
        }
    }

    /// §8.6 — the quantiser: never more than what is available, unchanged
    /// across a sub-quantum width change (which is what stops the B6 cache
    /// missing per frame), and a pass-through below one quantum.
    #[test]
    fn fit_avail_is_quantised_and_never_optimistic() {
        for avail in 0u32..4096 {
            let q = fit_avail(avail);
            assert!(q <= avail, "avail={avail}");
            assert!(avail - q < FIT_QUANTUM, "avail={avail} lost more than a quantum");
            if avail < FIT_QUANTUM {
                assert_eq!(q, avail);
            } else {
                assert_eq!(q % FIT_QUANTUM, 0);
            }
        }
        // The property the drag actually depends on: any two widths inside one
        // quantum fit to the same number, so nothing re-shapes between them.
        assert_eq!(fit_avail(640), fit_avail(671));
        assert_ne!(fit_avail(640), fit_avail(672));
    }

    /// The re-fit rule, and the property the first FEMU measurement bought:
    /// a title that fits costs **no** re-shape however far the window is
    /// dragged, while an ellipsized one costs at most one per quantum.
    #[test]
    fn a_fitting_title_never_refits_and_an_ellipsized_one_refits_per_quantum() {
        // A 100 px title that fits in 640: widening or narrowing anywhere at or
        // above its own ink must not re-fit.
        let fits = Some(TitleFit { avail_q: 640, ink: 100, ellipsized: false });
        for avail in 100..4000 {
            assert!(!needs_refit(fits, avail), "a fitting title re-fitted at avail={avail}");
        }
        // Below its ink it must, because it would otherwise run under the
        // controls -- and that bound is exact, not quantised.
        for avail in 0..100 {
            assert!(needs_refit(fits, avail), "an overflowing title did not re-fit at {avail}");
        }

        // An ellipsized title re-fits when the quantised room changes, and not
        // in between -- so a long title costs at most one per quantum.
        let cut = Some(TitleFit { avail_q: 640, ink: 620, ellipsized: true });
        for avail in 640..640 + FIT_QUANTUM {
            assert!(!needs_refit(cut, avail), "re-fitted inside one quantum at {avail}");
        }
        assert!(needs_refit(cut, 640 + FIT_QUANTUM));
        assert!(needs_refit(cut, 639));

        // And a tile that has never been fitted always needs one.
        assert!(needs_refit(None, 500));

        // A title withheld because there was no room must come back when there
        // is: `ink = 0` alone would never re-fit, which would lose the title
        // permanently the moment a window was dragged narrow and back.
        let withheld = Some(TitleFit { avail_q: 0, ink: 0, ellipsized: true });
        assert!(needs_refit(withheld, 400), "a withheld title never came back");

        // An empty title, by contrast, has nothing to come back to.
        let none_at_all = Some(TitleFit { avail_q: 0, ink: 0, ellipsized: false });
        for avail in 0..2000 {
            assert!(!needs_refit(none_at_all, avail), "an empty title re-fitted at {avail}");
        }
    }

    /// §8.7 — the painters. The left cap's outermost pixel is cut away when the
    /// corner is rounded and opaque when it is not.
    #[test]
    fn left_cap_rounds_only_when_asked() {
        let atlas = atlas_for(800);
        let palette = ChromePalette::default();
        let mask = quadrant_mask(12);
        let mut pixmap = tiny_skia::Pixmap::new(atlas.width(), atlas.height).unwrap();

        let mut view = pixmap.as_mut();
        paint_left_cap(&mut view, &atlas, &palette, &mask, CornerRounding::ALL);
        assert_eq!(pixmap.pixels()[0].alpha(), 0, "a rounded corner must cut its outer pixel");

        let mut view = pixmap.as_mut();
        paint_left_cap(&mut view, &atlas, &palette, &mask, CornerRounding::NONE);
        assert_eq!(pixmap.pixels()[0].alpha(), 255, "a square corner must be opaque");
    }

    /// The mid is one column of the header colour at every row — the piece the
    /// stretch relies on being uniform.
    #[test]
    fn mid_is_a_uniform_column() {
        let atlas = atlas_for(800);
        let palette = ChromePalette::default();
        let mut pixmap = tiny_skia::Pixmap::new(atlas.width(), atlas.height).unwrap();
        let mut view = pixmap.as_mut();
        paint_mid(&mut view, &atlas, &palette);
        let x = atlas.bake(HeaderPiece::Mid).x as u32;
        let first = pixmap.pixels()[x as usize];
        assert_eq!(first.alpha(), 255);
        for row in 0..atlas.height {
            let px = pixmap.pixels()[(row * atlas.width() + x) as usize];
            assert_eq!(px, first, "mid column is not uniform at row {row}");
        }
    }

    /// The right cap paints ink inside every control's glyph box.
    #[test]
    fn right_cap_draws_every_control() {
        let atlas = atlas_for(800);
        let palette = ChromePalette::default();
        let mask = quadrant_mask(12);
        let m = metrics();
        let mut pixmap = tiny_skia::Pixmap::new(atlas.width(), atlas.height).unwrap();
        let mut view = pixmap.as_mut();
        paint_right_cap(
            &mut view,
            &atlas,
            &palette,
            &mask,
            CornerRounding::ALL,
            m,
            /*maximized=*/ false,
            /*focused=*/ true,
        );
        let bake = atlas.bake(HeaderPiece::RightCap);
        for slot in control_icons::control_layout(bake, m) {
            let icon = control_icons::icon_rect(slot.rect, m);
            let bg = crate::render::color::to_ts_color(palette.focused);
            let mut ink = 0;
            for y in icon.y..icon.y + icon.h as i32 {
                for x in icon.x..icon.x + icon.w as i32 {
                    let px = pixmap.pixels()[(y as u32 * atlas.width() + x as u32) as usize];
                    if (px.red(), px.green(), px.blue()) != bg {
                        ink += 1;
                    }
                }
            }
            assert!(ink > 0, "{:?} drew no ink", slot.control);
        }
    }

    /// §8.8 — the bandwidth claim, as arithmetic. Repainting every piece costs
    /// exactly one atlas; the two pieces a focus change touches cost a small
    /// fraction of it; and a resize, which touches none, costs nothing.
    #[test]
    fn piece_copy_bytes_price_list() {
        let atlas = atlas_for(1920);
        let full: u64 =
            HeaderPiece::ALL.iter().map(|p| piece_copy_bytes(&atlas, atlas.bake(*p).w)).sum();
        assert_eq!(full, atlas.width() as u64 * atlas.height as u64 * 4);

        // A focus change repaints the control cap and the title's ink -- say a
        // 150 px title. Against the ~361 KB the pre-D3a strip wrote for the
        // same change.
        let focus = piece_copy_bytes(&atlas, atlas.cap_r) + piece_copy_bytes(&atlas, 150);
        assert!(focus * 6 < full, "a focus change must be a small fraction of a full raster");

        // And a resize repaints nothing at all.
        let resize: u64 =
            PieceMask::NONE.iter().map(|p| piece_copy_bytes(&atlas, atlas.bake(p).w)).sum();
        assert_eq!(resize, 0);
    }

    /// The focus rule, which is the whole reason a focus change dirties the
    /// right cap and the title but not the background pieces.
    #[test]
    fn control_colour_follows_focus_and_close_keeps_its_own_tint() {
        let mut palette = ChromePalette::default();
        palette.close_button = Rgba::opaque(0xd0, 0x20, 0x20);
        assert_eq!(control_colour(&palette, WindowControl::Close, true), palette.close_button);
        assert_eq!(control_colour(&palette, WindowControl::Minimize, true), palette.control_accent);
        for c in [WindowControl::Close, WindowControl::Minimize, WindowControl::Maximize] {
            assert_eq!(control_colour(&palette, c, false), palette.unfocused);
        }
    }

    /// The piece mask: the named sets say what the design says they say.
    #[test]
    fn piece_mask_sets_are_what_the_catalog_claims() {
        assert!(PieceMask::NONE.is_empty());
        for p in HeaderPiece::ALL {
            assert!(PieceMask::ALL.contains(p));
        }
        assert!(PieceMask::CAPS.contains(HeaderPiece::LeftCap));
        assert!(PieceMask::CAPS.contains(HeaderPiece::RightCap));
        assert!(!PieceMask::CAPS.contains(HeaderPiece::Mid));
        assert!(!PieceMask::CAPS.contains(HeaderPiece::Title));
        assert!(PieceMask::FOCUS.contains(HeaderPiece::RightCap));
        assert!(PieceMask::FOCUS.contains(HeaderPiece::Title));
        assert!(!PieceMask::FOCUS.contains(HeaderPiece::LeftCap));
        // The two named sets do not cover the mid: a focus change and a state
        // change both leave the flat background alone, which is the point.
        assert!(!PieceMask::CAPS.union(PieceMask::FOCUS).contains(HeaderPiece::Mid));
        let mut m = PieceMask::NONE;
        m.insert(PieceMask::of(HeaderPiece::Title));
        assert_eq!(m.iter().collect::<Vec<_>>(), vec![HeaderPiece::Title]);
        m.remove(PieceMask::of(HeaderPiece::Title));
        assert!(m.is_empty());
    }
}
