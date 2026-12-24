// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C1 — titlebar text: shaping, middle-ellipsis fitting, and glyph raster.
//!
//! Turns a window title into anti-aliased pixels in a chrome tile, using the
//! cosmic-text `FontSystem` K2b populates from `fuchsia.fonts.Provider`.
//! cosmic-text does the hard parts for us — bidi, script itemization, and
//! fallback into the CJK/emoji faces — so this module only has to decide
//! *what* to shape (ellipsis fitting), *where* to put it (baseline snapping,
//! vertical centering), and how to blend the resulting coverage masks.
//!
//! Split deliberately into a pure half and a font-backed half: the ellipsis
//! search and the blend math take no `FontSystem` and are unit-tested
//! directly, which is where the fiddly off-by-ones live.
//!
//! Not here: caching of shaped runs (B6 — note that cosmic-text's own
//! `SwashCache::get_image` already memoizes the rasterized glyph, so the
//! per-glyph cost is a hash lookup after first paint), and golden screenshots
//! (B8).

use crate::chrome::Rgba;
use cosmic_text::{
    Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent, Weight,
};
use tiny_skia::PremultipliedColorU8;

/// Titles are client-controlled strings. Shaping cost is superlinear in
/// pathological cases, so the input is cut before it reaches cosmic-text
/// (design doc §6). 4 KiB is far beyond any real title.
pub const MAX_TITLE_BYTES: usize = 4096;

/// U+2026 HORIZONTAL ELLIPSIS. One glyph, unlike "...", so it measures
/// smaller and shapes correctly in every script.
pub const ELLIPSIS: &str = "\u{2026}";

/// How a title is drawn. Comes from the theme (`ThemeConfig`), not from the
/// window, so every titlebar shares one style and B6 can key its cache on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TitleStyle {
    /// Font size in **physical** pixels. G1 will multiply the logical size by
    /// the device pixel ratio here; until then they are the same thing.
    pub font_px: f32,
    /// Text colour, straight (non-premultiplied) sRGB.
    pub color: Rgba,
}

/// One glyph, placed relative to the text origin `(0, 0)` and ready to look up
/// in the [`SwashCache`].
///
/// The raster origin is added at blit time, which is what lets a `ShapedTitle`
/// outlive the shaping that produced it — see
/// [`raster_title`] and design doc B6 §8.1 for why that stays pixel-exact.
#[derive(Clone, Copy, Debug)]
pub struct PlacedGlyph {
    pub cache_key: CacheKey,
    pub x: i32,
    pub y: i32,
}

/// A title that has been fitted and shaped, ready to raster.
///
/// **Owned and `FontSystem`-free** (B6): shaping happens once and leaves behind
/// nothing but glyph identities and integer positions, so the result can be
/// cached, cloned and re-blitted without re-entering cosmic-text. C1's original
/// version held the live `cosmic_text::Buffer`, which is neither `Clone` nor
/// separable from the `FontSystem` that shaped it — see design doc B6 §8.1.
#[derive(Clone, Debug)]
pub struct ShapedTitle {
    /// What was actually shaped — the original text, or a middle-ellipsized
    /// form of it. Kept so a re-raster can skip re-fitting when unchanged.
    pub text: String,
    /// Measured advance width in physical pixels.
    pub width_px: f32,
    /// Height of the single line box, for vertical centering.
    pub line_height: f32,
    /// The glyphs, in visual order, placed relative to `(0, 0)`.
    pub glyphs: Vec<PlacedGlyph>,
}

// --- pure core ---------------------------------------------------------

/// Truncates a client-supplied title to [`MAX_TITLE_BYTES`] on a character
/// boundary. Never splits a UTF-8 sequence.
pub fn clamp_title(raw: &str) -> &str {
    if raw.len() <= MAX_TITLE_BYTES {
        return raw;
    }
    let mut end = MAX_TITLE_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    &raw[..end]
}

/// Fits `text` into `avail_px`, middle-ellipsizing if it does not fit.
///
/// Middle rather than tail (the macOS convention) because a window title is
/// usually "document — application": truncating the tail throws away the
/// application, truncating the head throws away the document, and truncating
/// the middle keeps both ends legible.
///
/// `measure` is injected so the search is testable without a `FontSystem`,
/// and so B6 can later memoize it. It is called O(log n) times.
///
/// Degenerate widths do not panic: a width too small even for the ellipsis
/// yields an empty string.
pub fn fit_middle_ellipsis(
    text: &str,
    avail_px: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> String {
    if avail_px <= 0.0 {
        return String::new();
    }
    if measure(text) <= avail_px {
        return text.to_string();
    }
    if measure(ELLIPSIS) > avail_px {
        return String::new();
    }

    let chars: Vec<char> = text.chars().collect();
    let candidate = |kept: usize| -> String {
        // Bias the extra character to the head: for a "document — app" title
        // the head is the more identifying half.
        let head = kept.div_ceil(2);
        let tail = kept / 2;
        let mut out: String = chars[..head].iter().collect();
        out.push_str(ELLIPSIS);
        out.extend(&chars[chars.len() - tail..]);
        out
    };

    // Invariant: `lo` fits, `hi` does not. `candidate(0)` is the bare ellipsis,
    // which we just proved fits; `candidate(chars.len())` is the whole text
    // *plus* an ellipsis, which is wider than the text, which did not fit.
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if measure(&candidate(mid)) <= avail_px {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    candidate(lo)
}

/// Blends one straight-alpha sRGB source pixel over a premultiplied
/// destination (`SrcOver`).
///
/// **This is the single premultiplication point the C0 colour policy
/// (decision 5) requires the chrome renderer to own.** Glyph coverage masks
/// and colour-emoji bitmaps both arrive with straight alpha; tiny-skia's
/// buffers are premultiplied. Everything crosses here and nowhere else.
pub fn blend_straight_over(
    dst: PremultipliedColorU8,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) -> PremultipliedColorU8 {
    if a == 0 {
        return dst;
    }
    let a32 = a as u32;
    let inv = 255 - a32;
    // Round-to-nearest on both the premultiply and the destination decay,
    // so a fully opaque source reproduces its colour exactly.
    let mix = |src: u8, dst: u8| -> u8 {
        let s = (src as u32 * a32 + 127) / 255;
        let d = (dst as u32 * inv + 127) / 255;
        (s + d).min(255) as u8
    };
    let out_a = (a32 + (dst.alpha() as u32 * inv + 127) / 255).min(255) as u8;
    // Clamp channels to alpha: `from_rgba` rejects a non-premultiplied
    // triple, and rounding can otherwise leave a channel one above alpha.
    let out_r = mix(r, dst.red()).min(out_a);
    let out_g = mix(g, dst.green()).min(out_a);
    let out_b = mix(b, dst.blue()).min(out_a);
    PremultipliedColorU8::from_rgba(out_r, out_g, out_b, out_a).unwrap_or(dst)
}

/// Blends a glyph coverage sample of `color` over `dst`.
pub fn blend_mask_over(
    dst: PremultipliedColorU8,
    color: Rgba,
    coverage: u8,
) -> PremultipliedColorU8 {
    let a = (color.a as u32 * coverage as u32 + 127) / 255;
    blend_straight_over(dst, color.r, color.g, color.b, a as u8)
}

// --- font-backed half --------------------------------------------------

/// Shapes `text` at `font_px` and returns its advance width.
fn measure_text(fonts: &mut FontSystem, text: &str, font_px: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let mut buffer = new_buffer(fonts, font_px);
    set_line(fonts, &mut buffer, text);
    buffer.layout_runs().map(|run| run.line_w).fold(0.0, f32::max)
}

fn new_buffer(fonts: &mut FontSystem, font_px: f32) -> Buffer {
    // Line height a little over the em box: enough leading that ascenders and
    // descenders are not clipped, small enough to centre in a 28 px bar.
    Buffer::new(fonts, Metrics::new(font_px, font_px * 1.25))
}

fn set_line(fonts: &mut FontSystem, buffer: &mut Buffer, text: &str) {
    // `Family::SansSerif` rather than a hardcoded name: K2b points the
    // database's generic families at the faces the plan actually fetched, so
    // this resolves to Roboto with the provider and to the packaged floor
    // without it.
    // Bold, matching libcosmic's `widget::text::heading` — the style its own
    // header bar titles use (`widget/text.rs:86`, `crate::font::bold()`), so an
    // SSD title and a CSD one read as the same typography.
    let attrs = Attrs::new().family(Family::SansSerif).weight(Weight::BOLD);
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
}

/// Fits and shapes a window title for a `avail_px`-wide slot.
///
/// Returns `None` when there is nothing to draw: no room, or an empty title.
/// **The caller must have verified that the font database is non-empty**
/// (`ChromeFonts::has_faces`) — shaping an empty `fontdb` panics inside
/// cosmic-text, which K2b's packaged floor exists to prevent. Going through
/// [`crate::chrome_fonts::ChromeFonts::shape_title`] does that check (and the
/// B6 caching) for you; this entry point is the uncached one.
pub fn layout_title(
    fonts: &mut FontSystem,
    raw: &str,
    avail_px: f32,
    style: TitleStyle,
) -> Option<ShapedTitle> {
    if avail_px <= 0.0 || style.font_px <= 0.0 {
        return None;
    }
    let text = clamp_title(raw).trim();
    if text.is_empty() {
        return None;
    }

    let fitted = fit_middle_ellipsis(text, avail_px, |candidate| {
        measure_text(fonts, candidate, style.font_px)
    });
    if fitted.is_empty() {
        return None;
    }

    let mut buffer = new_buffer(fonts, style.font_px);
    set_line(fonts, &mut buffer, &fitted);
    let width_px = buffer.layout_runs().map(|run| run.line_w).fold(0.0, f32::max);

    // Flatten the buffer into owned placements and drop it (B6 §8.1). The
    // placement is relative to the text origin: `line_y` is baked in here
    // because it is fractional, while the raster origin the blit adds is
    // integral and therefore cannot disturb the subpixel binning.
    let mut line_height = 0.0f32;
    let mut glyphs = Vec::new();
    for run in buffer.layout_runs() {
        if line_height == 0.0 {
            line_height = run.line_height;
        }
        glyphs.reserve(run.glyphs.len());
        for glyph in run.glyphs {
            let p = glyph.physical((0.0, run.line_y), 1.0);
            glyphs.push(PlacedGlyph { cache_key: p.cache_key, x: p.x, y: p.y });
        }
    }

    Some(ShapedTitle { text: fitted, width_px, line_height, glyphs })
}

/// Rasters a shaped title into `pix`, left-aligned at `origin_x` and
/// vertically centred in a `box_h`-tall bar.
///
/// Glyph origins land on integer physical pixels (cosmic-text hints the Y
/// axis for us and `PhysicalGlyph` truncates X), so text is crisp; the tile
/// only ever moves by whole-pixel `SetTranslation`, so it stays crisp.
///
/// Both offsets added here are integral, which is what makes the placements
/// baked at shape time (B6) exact rather than approximate — see design doc
/// B6 §8.1 and `placement_is_translation_invariant` below.
///
/// `flags` are ORed into every glyph's cache key before it is rasterised --
/// K5's `DISABLE_HINTING`. Hinting changes the raster, not the advances, so
/// a shaped title stays valid across the switch; only the masks differ, and
/// the flag is part of the swash cache's key, so the two never alias.
pub fn raster_title(
    font_system: &mut FontSystem,
    swash: &mut SwashCache,
    shaped: &ShapedTitle,
    pix: &mut tiny_skia::PixmapMut<'_>,
    origin_x: i32,
    box_h: u32,
    color: Rgba,
    flags: cosmic_text::CacheKeyFlags,
) {
    let pw = pix.width() as i32;
    let ph = pix.height() as i32;
    if pw <= 0 || ph <= 0 {
        return;
    }
    let dy = ((box_h as f32 - shaped.line_height) / 2.0).round() as i32;
    // C0 decision 7: reorder the channels once, here, for the same reason
    // `chrome::fill_rect` does — tiny-skia writes `[r, g, b, a]` and Scenic
    // reads the buffer as `B8G8R8A8`. The colour-emoji branch below already
    // did this per pixel; grayscale coverage did not, so a saturated title
    // colour came out with red and blue exchanged. Invisible for the default
    // near-grey `#cdd6f4`, which is why it survived C1 — found during B6's
    // on-device QA with `title_text_color = "#ff0000"`.
    let mask_color = {
        let (r, g, b) = crate::render::color::to_ts_color(color);
        Rgba { r, g, b, a: color.a }
    };

    // K11: from the colour as given, not `mask_color`, whose red and blue are
    // exchanged.
    let light_text =
        cosmic_text::light_text_coverage(flags, cosmic_text::Color::rgb(color.r, color.g, color.b));

    for glyph in &shaped.glyphs {
        let key = cosmic_text::CacheKey { flags: glyph.cache_key.flags | flags, ..glyph.cache_key };
        let Some(image) = swash.get_image(font_system, key).as_ref() else {
            continue;
        };
        let gw = image.placement.width as i32;
        let gh = image.placement.height as i32;
        if gw <= 0 || gh <= 0 {
            continue;
        }
        let gx = glyph.x + origin_x + image.placement.left;
        let gy = glyph.y + dy - image.placement.top;

        let pixels = pix.pixels_mut();
        for row in 0..gh {
            let y = gy + row;
            if y < 0 || y >= ph {
                continue;
            }
            for col in 0..gw {
                let x = gx + col;
                if x < 0 || x >= pw {
                    continue;
                }
                let dst_i = (y * pw + x) as usize;
                let src_i = (row * gw + col) as usize;
                let blended = match image.content {
                    SwashContent::Mask => {
                        let Some(&coverage) = image.data.get(src_i) else { continue };
                        let coverage =
                            light_text.map_or(coverage, |table| table[usize::from(coverage)]);
                        blend_mask_over(pixels[dst_i], mask_color, coverage)
                    }
                    // Colour emoji. swash hands back straight RGBA, which
                    // goes through the same single blend point, and the
                    // channel reorder for the target format goes through
                    // the C0 policy module (decision 7).
                    SwashContent::Color => {
                        let o = src_i * 4;
                        let (Some(&r), Some(&g), Some(&b), Some(&a)) = (
                            image.data.get(o),
                            image.data.get(o + 1),
                            image.data.get(o + 2),
                            image.data.get(o + 3),
                        ) else {
                            continue;
                        };
                        let swapped = crate::render::color::to_ts_color(Rgba { r, g, b, a });
                        blend_straight_over(pixels[dst_i], swapped.0, swapped.1, swapped.2, a)
                    }
                    // Subpixel AA is deliberately unsupported: chrome
                    // composites over arbitrary app content, so RGB
                    // subpixel order assumptions do not hold (design
                    // decision 1). Grayscale only.
                    SwashContent::SubpixelMask => continue,
                };
                pixels[dst_i] = blended;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for real shaping: every character is `W` wide. Injecting the
    /// measurement is what lets the fitting logic — where the off-by-ones live
    /// — be tested without a `FontSystem`, and it makes the expected widths
    /// arithmetic rather than font-dependent.
    fn fixed_width(w: f32) -> impl FnMut(&str) -> f32 {
        move |s: &str| s.chars().count() as f32 * w
    }

    #[fuchsia::test]
    fn a_title_that_fits_is_left_alone() {
        let out = fit_middle_ellipsis("hello", 100.0, fixed_width(10.0));
        assert_eq!(out, "hello");
        // Exactly-fitting is still "fits" — no gratuitous ellipsis.
        assert_eq!(fit_middle_ellipsis("hello", 50.0, fixed_width(10.0)), "hello");
    }

    #[fuchsia::test]
    fn an_overlong_title_is_middle_ellipsized_within_budget() {
        // 20 chars at 10px = 200px, into 95px: at most 9 glyphs fit, one of
        // which is the ellipsis.
        let text = "abcdefghijklmnopqrst";
        let out = fit_middle_ellipsis(text, 95.0, fixed_width(10.0));

        assert!(out.contains(ELLIPSIS), "{out}");
        assert!(out.chars().count() as f32 * 10.0 <= 95.0, "{out} exceeds the budget");
        // Both ends survive, which is the point of middle over tail.
        assert!(out.starts_with('a'), "{out}");
        assert!(out.ends_with('t'), "{out}");
        // ...and it is the *largest* such fit: one more character would not.
        assert_eq!(out.chars().count(), 9, "{out}");
    }

    #[fuchsia::test]
    fn degenerate_widths_do_not_panic() {
        assert_eq!(fit_middle_ellipsis("abcdef", 0.0, fixed_width(10.0)), "");
        assert_eq!(fit_middle_ellipsis("abcdef", -5.0, fixed_width(10.0)), "");
        // Narrower than the ellipsis itself: nothing can be drawn.
        assert_eq!(fit_middle_ellipsis("abcdef", 4.0, fixed_width(10.0)), "");
        // Exactly one ellipsis wide.
        assert_eq!(fit_middle_ellipsis("abcdef", 10.0, fixed_width(10.0)), ELLIPSIS);
        // Empty input is returned unchanged rather than becoming an ellipsis.
        assert_eq!(fit_middle_ellipsis("", 10.0, fixed_width(10.0)), "");
    }

    /// Design §7.2: widening the slot must never shorten the head. A search
    /// that rounded the split the other way would violate this and make text
    /// visibly jitter as a window is resized.
    #[fuchsia::test]
    fn a_wider_slot_never_yields_a_shorter_head() {
        let text = "the quick brown fox jumps over the lazy dog";
        let head_len = |avail: f32| -> usize {
            let out = fit_middle_ellipsis(text, avail, fixed_width(7.0));
            out.split(ELLIPSIS).next().unwrap_or_default().chars().count()
        };

        let mut previous = 0;
        for step in 0..60 {
            let head = head_len(step as f32 * 7.0);
            assert!(head >= previous, "head shrank from {previous} to {head} at step {step}");
            previous = head;
        }
        // And a slot wide enough for everything returns the untouched text.
        assert_eq!(fit_middle_ellipsis(text, 10_000.0, fixed_width(7.0)), text);
    }

    #[fuchsia::test]
    fn clamp_title_cuts_on_a_character_boundary() {
        let short = "hello";
        assert_eq!(clamp_title(short), short);

        // Multi-byte characters straddling the limit must not be split.
        let long: String = "\u{4f60}".repeat(MAX_TITLE_BYTES); // 3 bytes each
        let clamped = clamp_title(&long);
        assert!(clamped.len() <= MAX_TITLE_BYTES);
        assert!(std::str::from_utf8(clamped.as_bytes()).is_ok());
        assert_eq!(clamped.len() % 3, 0, "cut mid-character");
    }

    // --- blending (C0 decision 5, the single premultiply point) ----------

    fn px(r: u8, g: u8, b: u8, a: u8) -> PremultipliedColorU8 {
        PremultipliedColorU8::from_rgba(r, g, b, a).expect("premultiplied")
    }

    #[fuchsia::test]
    fn full_coverage_reproduces_the_source_colour_exactly() {
        let dst = px(0, 0, 0, 255);
        let out = blend_mask_over(dst, Rgba::opaque(0x12, 0x34, 0x56), 255);
        assert_eq!((out.red(), out.green(), out.blue(), out.alpha()), (0x12, 0x34, 0x56, 255));
    }

    #[fuchsia::test]
    fn zero_coverage_leaves_the_destination_untouched() {
        let dst = px(10, 20, 30, 255);
        assert_eq!(blend_mask_over(dst, Rgba::opaque(255, 255, 255), 0), dst);
    }

    /// Design §7.4: pin the exact arithmetic at the one conversion point.
    /// White text at 50% coverage over an opaque black background is a
    /// mid-grey; premultiplying and blending must agree on the value.
    #[fuchsia::test]
    fn half_coverage_over_black_is_half_intensity() {
        let dst = px(0, 0, 0, 255);
        let out = blend_mask_over(dst, Rgba::opaque(255, 255, 255), 128);
        // src alpha = 255*128/255 = 128; premultiplied white = 128;
        // dst contribution = 0. Result: (128,128,128) at full alpha.
        assert_eq!((out.red(), out.green(), out.blue(), out.alpha()), (128, 128, 128, 255));
    }

    #[fuchsia::test]
    fn blending_always_preserves_the_premultiplied_invariant() {
        // `PremultipliedColorU8::from_rgba` rejects a channel above alpha, and
        // the blend falls back to `dst` if it ever built one. Sweep the space
        // to prove the fallback is unreachable rather than load-bearing.
        for coverage in [0u8, 1, 63, 127, 128, 200, 254, 255] {
            for dst_a in [0u8, 1, 128, 254, 255] {
                let dst = px(dst_a, dst_a / 2, 0, dst_a);
                let out = blend_mask_over(dst, Rgba::opaque(255, 200, 100), coverage);
                assert!(out.red() <= out.alpha(), "r>a at {coverage}/{dst_a}");
                assert!(out.green() <= out.alpha(), "g>a at {coverage}/{dst_a}");
                assert!(out.blue() <= out.alpha(), "b>a at {coverage}/{dst_a}");
                // Compositing opaque-over-anything must stay opaque.
                if coverage == 255 {
                    assert_eq!(out.alpha(), 255);
                }
            }
        }
    }

    // --- shaping against a real FontSystem -----------------------------

    /// The packaged Latin floor (K2b) is always available in the test
    /// package, so these exercise the real cosmic-text path without needing
    /// the font provider.
    fn floor_fonts() -> crate::chrome_fonts::ChromeFonts {
        crate::chrome_fonts::ChromeFonts::new(Vec::new())
    }

    #[fuchsia::test]
    fn layout_title_shapes_and_measures_latin() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };
        let shaped = layout_title(fonts.font_system(), "Camellia", 400.0, style)
            .expect("a Latin title in a wide slot shapes");
        assert_eq!(shaped.text, "Camellia");
        assert!(shaped.width_px > 0.0, "measured no width");
        assert!(shaped.width_px <= 400.0);
    }

    #[fuchsia::test]
    fn layout_title_ellipsizes_into_a_narrow_slot() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };
        let long = "a very long window title that will certainly not fit anywhere";
        let shaped = layout_title(fonts.font_system(), long, 80.0, style).expect("shapes");
        assert!(shaped.text.contains(ELLIPSIS), "{}", shaped.text);
        assert!(shaped.width_px <= 80.0, "{} px exceeds the slot", shaped.width_px);
    }

    #[fuchsia::test]
    fn layout_title_declines_when_there_is_nothing_to_draw() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };
        assert!(layout_title(fonts.font_system(), "", 400.0, style).is_none());
        assert!(layout_title(fonts.font_system(), "   ", 400.0, style).is_none());
        assert!(layout_title(fonts.font_system(), "title", 0.0, style).is_none());
        let zero_px = TitleStyle { font_px: 0.0, ..style };
        assert!(layout_title(fonts.font_system(), "title", 400.0, zero_px).is_none());
    }

    /// Design §7.3: RTL, CJK and emoji titles must shape without panicking.
    /// The floor font covers none of them, so these produce `.notdef` boxes —
    /// that is fine and is the point: the *fallback* being correct is K2's
    /// provider test and B8's golden, while what is pinned here is that
    /// exotic scripts reach the raster path at all rather than crashing the
    /// compositor.
    #[fuchsia::test]
    fn exotic_scripts_shape_without_panicking() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };
        for title in [
            "\u{5e0c}\u{671b}",                 // CJK
            "\u{05e9}\u{05dc}\u{05d5}\u{05dd}", // Hebrew (RTL)
            "\u{1f600}\u{1f389}",               // emoji
            "mixed \u{5e0c}\u{671b} \u{1f600}", // and all three at once
        ] {
            let shaped = layout_title(fonts.font_system(), title, 400.0, style)
                .unwrap_or_else(|| panic!("{title:?} produced no layout"));
            assert!(!shaped.glyphs.is_empty(), "{title:?} positioned no glyphs");
        }
    }

    /// Rastering must stay inside the pixmap whatever the geometry, including
    /// origins that push glyphs off both edges.
    #[fuchsia::test]
    fn rastering_clips_to_the_pixmap_and_marks_pixels() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(0xcd, 0xd6, 0xf4) };
        let shaped = layout_title(fonts.font_system(), "Camellia", 200.0, style).expect("shapes");

        let mut pixmap = tiny_skia::Pixmap::new(200, 28).expect("pixmap");
        let mut view = pixmap.as_mut();
        let (fs, sc) = fonts.parts();
        raster_title(
            fs,
            sc,
            &shaped,
            &mut view,
            8,
            28,
            style.color,
            cosmic_text::CacheKeyFlags::empty(),
        );
        let painted = pixmap.pixels().iter().filter(|p| p.alpha() != 0).count();
        assert!(painted > 0, "raster produced no pixels");

        // Far off each edge: no panic, and nothing painted.
        for origin in [-10_000, 10_000] {
            let mut edge = tiny_skia::Pixmap::new(200, 28).expect("pixmap");
            let mut edge_view = edge.as_mut();
            let (fs, sc) = fonts.parts();
            raster_title(
                fs,
                sc,
                &shaped,
                &mut edge_view,
                origin,
                28,
                style.color,
                cosmic_text::CacheKeyFlags::empty(),
            );
            assert_eq!(edge.pixels().iter().filter(|p| p.alpha() != 0).count(), 0);
        }
    }

    // --- B6: the shape-once / blit-many split --------------------------

    /// **The load-bearing assumption of B6 §8.1.** A `ShapedTitle` bakes its
    /// glyph placements at origin `(0, 0)` so it can outlive the shaping, and
    /// the raster adds the real origin afterwards. That is only sound if an
    /// integral translation is a no-op to the placement.
    ///
    /// It is, with one boundary this test exists to pin down. `CacheKey` — the
    /// thing that selects the *mask*, and so the only thing that can render
    /// visibly wrong text — is invariant everywhere, on both sides of zero:
    /// `SubpixelBin` bins on the fractional part, which a whole-pixel shift
    /// cannot move. The integer *position* is exact everywhere in X for the
    /// same reason, and everywhere in Y where the result is non-negative.
    ///
    /// Below zero in Y the two disagree by at most one pixel, because
    /// cosmic-text hints the Y axis with `trunc` — which rounds toward zero,
    /// not down — so `trunc(v + n) != trunc(v) + n` across the sign change.
    /// That region is unreachable in chrome (`origin_x` is a positive inset
    /// and `dy` centres a line inside the bar) and, where it is reachable at
    /// all, describes a glyph above the top edge of the tile, which the raster
    /// loop clips away regardless. Pinned rather than papered over, so that a
    /// future caller who *does* raster at a negative origin knows what it buys.
    #[fuchsia::test]
    fn placement_is_translation_invariant_for_integral_offsets() {
        let mut fonts = floor_fonts();
        let font_px = 13.0;
        let mut buffer = new_buffer(fonts.font_system(), font_px);
        set_line(fonts.font_system(), &mut buffer, "Camellia — Notes");

        let mut checked = 0;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let baked = glyph.physical((0.0, run.line_y), 1.0);
                // Baking is deterministic: the same call gives the same mask.
                // That is the identity `raster_title` actually blits, because
                // it stores this key in a `PlacedGlyph` and re-uses it.
                assert_eq!(glyph.physical((0.0, run.line_y), 1.0).cache_key, baked.cache_key);

                for dx in [-1920i32, -256, -7, -1, 0, 1, 7, 256, 1920] {
                    for dy in [-31i32, -1, 0, 1, 7, 31] {
                        let direct = glyph.physical((dx as f32, dy as f32 + run.line_y), 1.0);
                        // The **integer** position translates exactly, and that
                        // is the whole of what B6 relies on: `raster_title`
                        // blits the mask baked at (0, 0) and adds the raster
                        // origin to this integer afterwards. Because the origin
                        // is an integer, the glyph's true subpixel phase is
                        // unchanged, so the baked mask is the correct mask.
                        assert_eq!(direct.x, baked.x + dx, "x drifted at ({dx}, {dy})");
                        let expected_y = baked.y + dy;
                        if expected_y >= 0 {
                            assert_eq!(direct.y, expected_y, "y drifted at ({dx}, {dy})");
                        } else {
                            assert!(
                                (direct.y - expected_y).abs() <= 1,
                                "y drifted past the trunc-toward-zero pixel at ({dx}, {dy}): \
                                 {} vs {expected_y}",
                                direct.y
                            );
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 0, "the sweep shaped no glyphs");
    }

    /// The subpixel **bin** is deliberately *not* asserted to survive
    /// translation, and finding out why strengthened B6's rationale.
    ///
    /// `physical()` computes `dx + glyph.x` in `f32` and re-bins the fraction.
    /// A glyph whose advance lands on a bin boundary flips bin under *any*
    /// rounding, so the bin is not translation-invariant at all — not merely at
    /// large offsets. The old sweep asserted that it was and passed only
    /// because no glyph of this string sat that close with the **regular**
    /// face; loading a real bold face moved the advances and exposed it.
    ///
    /// Nothing is wrong on screen, and that is B6's design rather than luck:
    /// `raster_title` blits the key **baked at (0, 0)** and adds an *integer*
    /// origin to the position, so the phase the mask was rendered for is the
    /// phase it is drawn at, and no second binning ever happens. Re-deriving
    /// the key at the raster origin — the obvious implementation — would have
    /// picked a different mask for the same glyph depending on where the window
    /// sat.
    #[fuchsia::test]
    fn subpixel_bin_is_not_translation_invariant_which_is_why_b6_bakes_it() {
        let mut fonts = floor_fonts();
        let mut buffer = new_buffer(fonts.font_system(), 13.0);
        set_line(fonts.font_system(), &mut buffer, "Camellia — Notes");

        let mut moved = 0;
        for run in buffer.layout_runs() {
            for glyph in run.glyphs {
                let baked = glyph.physical((0.0, run.line_y), 1.0);
                for dx in [-1920i32, -256, -7, 7, 256, 1920] {
                    let direct = glyph.physical((dx as f32, run.line_y), 1.0);
                    if direct.cache_key != baked.cache_key {
                        moved += 1;
                    }
                }
            }
        }
        assert!(
            moved > 0,
            "expected at least one glyph to change subpixel bin under translation; if this \
             ever stops being true the finding above has gone stale, not been fixed"
        );
    }

    /// The end-to-end version of the above: the same title blitted from a
    /// freshly-shaped value and from a *cached* one must be pixel-identical.
    /// This is what the WM actually does after B6, and it holds the whole
    /// cache honest — a shaping bug that survived the unit tests would show
    /// up here as different pixels.
    #[fuchsia::test]
    fn a_cached_title_blits_the_same_pixels_as_a_fresh_one() {
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(0xcd, 0xd6, 0xf4) };

        let render = |cached: bool| -> Vec<u8> {
            let mut fonts = floor_fonts();
            let mut pixmap = tiny_skia::Pixmap::new(200, 28).expect("pixmap");
            if cached {
                // Draw once to populate both cache levels, then draw the
                // frame under test over a clean pixmap.
                let warm = fonts.shape_title("Camellia — Notes", 180, style).expect("shapes");
                let mut throwaway = tiny_skia::Pixmap::new(200, 28).expect("pixmap");
                fonts.raster_title(&warm, &mut throwaway.as_mut(), 8, 28, style.color);
                assert_eq!(fonts.cache_stats().title_misses, 1);
            }
            let shaped = fonts.shape_title("Camellia — Notes", 180, style).expect("shapes");
            if cached {
                assert_eq!(fonts.cache_stats().title_hits, 1, "the warm draw did not cache");
                assert_eq!(fonts.cache_stats().title_misses, 1, "re-shaped a cached title");
            }
            fonts.raster_title(&shaped, &mut pixmap.as_mut(), 8, 28, style.color);
            pixmap.data().to_vec()
        };

        let fresh = render(false);
        assert!(fresh.iter().any(|&b| b != 0), "the fresh raster drew nothing");
        assert_eq!(render(true), fresh, "a cached title rendered different pixels");
    }

    /// Level 1 (`SwashCache`) must survive across draws: re-blitting a title,
    /// at the same origin or a different one, must rasterize nothing new.
    /// This is the counter the on-device acceptance reads ("miss counters
    /// static during steady-state interaction"), so it has to mean what it
    /// says.
    ///
    /// Note what is deliberately *not* claimed: that two different titles
    /// sharing a letter share its mask. They generally do not, because X
    /// subpixel positioning is live — cosmic-text bins the fractional X into
    /// four buckets and each bucket is its own mask — so the same `e` landing
    /// at a different fraction is a different, and genuinely different-looking,
    /// glyph. B6 caches whole shaped lines precisely because that is the unit
    /// that actually repeats.
    #[fuchsia::test]
    fn glyph_masks_are_rasterized_once_per_title_however_often_it_is_drawn() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };
        let mut pixmap = tiny_skia::Pixmap::new(400, 28).expect("pixmap");

        let a = fonts.shape_title("Camellia", 300, style).expect("shapes");
        fonts.raster_title(&a, &mut pixmap.as_mut(), 8, 28, style.color);
        let after_first = fonts.cache_stats().glyph_raster_misses;
        assert_eq!(after_first, a.glyphs.len() as u64, "one mask per glyph on the first draw");

        // 60 more frames of the same window: focus flicks, moves, a vertical
        // resize. Every one re-blits, and an integral shift does not change a
        // single cache key (§8.1).
        for frame in 0..60 {
            let shaped = fonts.shape_title("Camellia", 300, style).expect("shapes");
            fonts.raster_title(
                &shaped,
                &mut pixmap.as_mut(),
                8 + (frame % 3) * 16,
                28,
                style.color,
            );
        }
        assert_eq!(
            fonts.cache_stats().glyph_raster_misses,
            after_first,
            "steady-state redrawing rasterized new glyph masks"
        );
        assert_eq!(fonts.cache_stats().title_misses, 1, "steady-state redrawing re-shaped");
        assert_eq!(fonts.cache_stats().glyph_entries, after_first);
    }

    /// A style change must invalidate both levels: same title, same slot, new
    /// size — nothing may be reused, because every placement and every mask
    /// was computed for the old size.
    #[fuchsia::test]
    fn a_style_change_invalidates_both_cache_levels() {
        let mut fonts = floor_fonts();
        let mut pixmap = tiny_skia::Pixmap::new(400, 40).expect("pixmap");
        let small = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };

        let a = fonts.shape_title("Camellia", 300, small).expect("shapes");
        fonts.raster_title(&a, &mut pixmap.as_mut(), 8, 28, small.color);
        let glyphs_before = fonts.cache_stats().glyph_raster_misses;
        assert_eq!(fonts.cache_stats().title_misses, 1);

        // The theme reloaded with a bigger font.
        let generation = fonts.style_generation();
        fonts.on_style_changed();
        assert_ne!(fonts.style_generation(), generation);
        assert_eq!(fonts.cache_stats().glyph_entries, 0, "level 1 was not dropped");

        let big = TitleStyle { font_px: 22.0, ..small };
        let b = fonts.shape_title("Camellia", 300, big).expect("shapes");
        assert_eq!(fonts.cache_stats().title_misses, 2, "served a stale shaping");
        assert!(b.width_px > a.width_px, "the larger size measured no wider");
        fonts.raster_title(&b, &mut pixmap.as_mut(), 8, 40, big.color);
        assert!(
            fonts.cache_stats().glyph_raster_misses > glyphs_before,
            "served stale glyph masks at the new size"
        );
    }

    /// C0 decision 7, on the path that had been missing it. A saturated title
    /// colour must reach the buffer in the byte order Scenic displays, exactly
    /// as a flat `fill_rect` does — otherwise red titles render blue.
    ///
    /// This regressed silently through all of C1 because the default title
    /// colour is `#cdd6f4`, a near-grey whose red and blue channels differ by
    /// 0x27; the swap was simply not visible. The test uses pure red so it
    /// cannot hide again.
    #[fuchsia::test]
    fn title_pixels_reach_the_buffer_in_the_display_channel_order() {
        let mut fonts = floor_fonts();
        let red = Rgba::opaque(0xff, 0x00, 0x00);
        let style = TitleStyle { font_px: 18.0, color: red };
        let shaped = fonts.shape_title("IIIII", 300, style).expect("shapes");

        let mut pixmap = tiny_skia::Pixmap::new(200, 28).expect("pixmap");
        fonts.raster_title(&shaped, &mut pixmap.as_mut(), 8, 28, red);

        // The most-covered pixel is the glyph's core: fully-covered red must
        // land in the byte `B8G8R8A8` displays as red, i.e. tiny-skia's blue.
        let core =
            pixmap.pixels().iter().max_by_key(|p| p.alpha()).copied().expect("pixmap is non-empty");
        assert!(core.alpha() > 0, "raster produced no covered pixel");
        assert_eq!(core.blue(), core.alpha(), "red did not land in the displayed-red byte");
        assert_eq!(core.red(), 0, "red leaked into the displayed-blue byte");
        assert_eq!(core.green(), 0);

        // And the same colour drawn as a flat fill agrees, which is the
        // invariant that actually matters: text and chrome fills must not
        // disagree about what a colour means.
        let mut filled = tiny_skia::Pixmap::new(4, 4).expect("pixmap");
        crate::chrome::fill_rect(
            &mut filled.as_mut(),
            crate::layout::Rect { x: 0, y: 0, w: 4, h: 4 },
            red,
        );
        let fill = filled.pixels()[0];
        assert_eq!(
            (fill.red(), fill.green(), fill.blue()),
            (core.red(), core.green(), core.blue()),
            "titlebar text and titlebar fill disagree on what red is"
        );
    }

    /// `shape_title` returns `None` for an empty slot, and caches that answer
    /// rather than repeating the fitting search on every frame of a drag that
    /// squeezes the titlebar shut.
    #[fuchsia::test]
    fn an_undrawable_title_is_declined_once_and_remembered() {
        let mut fonts = floor_fonts();
        let style = TitleStyle { font_px: 13.0, color: Rgba::opaque(255, 255, 255) };
        for _ in 0..20 {
            assert!(fonts.shape_title("Camellia", 0, style).is_none());
        }
        assert_eq!(fonts.cache_stats().title_misses, 1);
        assert_eq!(fonts.cache_stats().title_hits, 19);
    }

    #[fuchsia::test]
    fn blending_over_transparent_yields_the_premultiplied_source() {
        let dst = PremultipliedColorU8::TRANSPARENT;
        let out = blend_mask_over(dst, Rgba::opaque(200, 100, 50), 128);
        // Straight (200,100,50) at alpha 128 premultiplies to ~(100,50,25).
        assert_eq!(out.alpha(), 128);
        assert_eq!(out.red(), 100);
        assert_eq!(out.green(), 50);
        assert_eq!(out.blue(), 25);
    }
}
