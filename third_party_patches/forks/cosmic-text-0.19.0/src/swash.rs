// SPDX-License-Identifier: MIT OR Apache-2.0

#[cfg(not(feature = "std"))]
use alloc::boxed::Box;
#[cfg(feature = "no_std")]
use core_maths::CoreFloat;

use core::fmt;
use swash::scale::{image::Content, ScaleContext};
use swash::scale::{Render, Source, StrikeWith};
use swash::zeno::{Format, Vector};

use crate::{CacheKey, CacheKeyFlags, Color, FontSystem, HashMap};

pub use swash::scale::image::{Content as SwashContent, Image as SwashImage};
pub use swash::zeno::{Angle, Command, Placement, Transform};

/// Camellia (K11): how much a stem grows in all, in em. Measured from macOS,
/// which uses one share of the text size at every size and weight.
const STEM_GROWTH_EM: f32 = 0.013;

/// Camellia (K11): the exponent light text is blended with; 1.0 is none.
const LIGHT_TEXT_GAMMA: f32 = 1.4;

/// Half of what `cache_key`'s stems grow by, in pixels; 0 for no darkening.
///
/// swash's embolden grows a stem by twice its strength and moves the outline
/// right and up by the strength, so half the growth is both the strength to
/// pass and the distance to move the outline back.
fn stem_strength(cache_key: &CacheKey) -> f32 {
    let flags = cache_key.flags;
    if flags.contains(CacheKeyFlags::STEM_DARKENING) && !flags.contains(CacheKeyFlags::PIXEL_FONT) {
        f32::from_bits(cache_key.font_size_bits) * STEM_GROWTH_EM / 2.0
    } else {
        0.0
    }
}

/// Moves an emboldened outline back, then slants it if asked to: in this
/// order, so that the slant does not turn the move up into one sideways.
fn outline_transform(cache_key: &CacheKey, strength: f32) -> Option<Transform> {
    let skew = cache_key
        .flags
        .contains(CacheKeyFlags::FAKE_ITALIC)
        .then(|| Transform::skew(Angle::from_degrees(14.0), Angle::from_degrees(0.0)));
    if strength == 0.0 {
        return skew;
    }
    let back = Transform::translation(-strength, -strength);
    Some(skew.map_or(back, |skew| back.then(&skew)))
}

/// Camellia (K11): the coverage to blend for each coverage of a glyph drawn
/// with `flags` in `color`, or `None` for the coverage as it is.
///
/// Blending sRGB values directly makes light text on dark too thin. The table
/// gives the coverage which, blended that way, looks as a blend with
/// [`LIGHT_TEXT_GAMMA`] would over the opposite background (Skia's method).
/// With `t` the text's luminance and `b = 1 - t`:
///
/// ```text
/// out(c) = (t^g * c + b^g * (1 - c))^(1/g)
/// table(c) = (out(c) - b) / (t - b)
/// ```
///
/// It fades to the identity at mid-grey, where `t` meets `b`; darker text is
/// left alone, as on macOS. cryoglyph's shader has the same formula.
#[cfg(feature = "std")]
pub fn light_text_coverage(flags: CacheKeyFlags, color: Color) -> Option<&'static [u8; 256]> {
    static TABLES: [std::sync::OnceLock<[u8; 256]>; 256] =
        [const { std::sync::OnceLock::new() }; 256];

    if !flags.contains(CacheKeyFlags::STEM_DARKENING) {
        return None;
    }
    let luminance = 0.2126 * f32::from(color.r())
        + 0.7152 * f32::from(color.g())
        + 0.0722 * f32::from(color.b());
    let luminance = luminance.round() as u8;
    if luminance <= MID_GREY {
        return None;
    }
    Some(TABLES[usize::from(luminance)].get_or_init(|| {
        let t = f32::from(luminance) / 255.0;
        let b = 1.0 - t;
        let (tg, bg) = (t.powf(LIGHT_TEXT_GAMMA), b.powf(LIGHT_TEXT_GAMMA));
        core::array::from_fn(|c| {
            let c = c as f32 / 255.0;
            let out = (tg * c + bg * (1.0 - c)).powf(1.0 / LIGHT_TEXT_GAMMA);
            ((out - b) / (t - b) * 255.0).round().clamp(0.0, 255.0) as u8
        })
    }))
}

/// The luminance up to which text is not light. A little over half, so that
/// the formula never divides by almost nothing.
#[cfg(feature = "std")]
const MID_GREY: u8 = 130;

fn swash_image(
    font_system: &mut FontSystem,
    context: &mut ScaleContext,
    cache_key: CacheKey,
) -> Option<SwashImage> {
    let Some(font) = font_system.get_font(cache_key.font_id, cache_key.font_weight) else {
        log::warn!("did not find font {:?}", cache_key.font_id);
        return None;
    };

    let variable_width = font
        .as_swash()
        .variations()
        .find_by_tag(swash::Tag::from_be_bytes(*b"wght"));

    // Build the scaler
    let mut scaler = context
        .builder(font.as_swash())
        .size(f32::from_bits(cache_key.font_size_bits))
        .hint(!cache_key.flags.contains(CacheKeyFlags::DISABLE_HINTING));
    if let Some(variation) = variable_width {
        scaler = scaler.normalized_coords(font.as_swash().variations().normalized_coords([(
            swash::Tag::from_be_bytes(*b"wght"),
            f32::from(cache_key.font_weight.0).clamp(variation.min_value(), variation.max_value()),
        )]));
    }
    let mut scaler = scaler.build();

    // Compute the fractional offset-- you'll likely want to quantize this
    // in a real renderer
    let offset = if cache_key.flags.contains(CacheKeyFlags::PIXEL_FONT) {
        Vector::new(
            cache_key.x_bin.as_float().round(),
            cache_key.y_bin.as_float().round(),
        )
    } else {
        Vector::new(cache_key.x_bin.as_float(), cache_key.y_bin.as_float())
    };

    // Camellia (K11): color glyphs are looked for on their own, since swash
    // does not embolden them but would move them back all the same.
    let mut render = |sources: &[Source], strength: f32| {
        Render::new(sources)
            // Select a subpixel format
            .format(Format::Alpha)
            // Apply the fractional offset
            .offset(offset)
            .embolden(strength)
            .transform(outline_transform(&cache_key, strength))
            // Render the image
            .render(&mut scaler, cache_key.glyph_id)
    };

    // Select our source order
    render(
        &[
            // Color outline with the first palette
            Source::ColorOutline(0),
            // Color bitmap with best fit selection mode
            Source::ColorBitmap(StrikeWith::BestFit),
        ],
        0.0,
    )
    // Standard scalable outline
    .or_else(|| render(&[Source::Outline], stem_strength(&cache_key)))
}

fn swash_outline_commands(
    font_system: &mut FontSystem,
    context: &mut ScaleContext,
    cache_key: CacheKey,
) -> Option<Box<[swash::zeno::Command]>> {
    use swash::zeno::PathData as _;

    let Some(font) = font_system.get_font(cache_key.font_id, cache_key.font_weight) else {
        log::warn!("did not find font {:?}", cache_key.font_id);
        return None;
    };

    let variable_width = font
        .as_swash()
        .variations()
        .find_by_tag(swash::Tag::from_be_bytes(*b"wght"));

    // Build the scaler
    let mut scaler = context
        .builder(font.as_swash())
        .size(f32::from_bits(cache_key.font_size_bits))
        .hint(!cache_key.flags.contains(CacheKeyFlags::DISABLE_HINTING));
    if let Some(variation) = variable_width {
        scaler = scaler.normalized_coords(font.as_swash().variations().normalized_coords([(
            swash::Tag::from_be_bytes(*b"wght"),
            f32::from(cache_key.font_weight.0).clamp(variation.min_value(), variation.max_value()),
        )]));
    }
    let mut scaler = scaler.build();

    // Scale the outline
    let mut outline = scaler
        .scale_outline(cache_key.glyph_id)
        .or_else(|| scaler.scale_color_outline(cache_key.glyph_id))?;

    let strength = if outline.is_color() {
        0.0
    } else {
        stem_strength(&cache_key)
    };
    if strength != 0.0 {
        outline.embolden(strength, strength);
    }
    if let Some(transform) = outline_transform(&cache_key, strength) {
        outline.transform(&transform);
    }

    // Get the path information of the outline
    let path = outline.path();

    // Return the commands
    Some(path.commands().collect())
}

/// Cache for rasterizing with the swash scaler
pub struct SwashCache {
    context: ScaleContext,
    pub image_cache: HashMap<CacheKey, Option<SwashImage>>,
    pub outline_command_cache: HashMap<CacheKey, Option<Box<[swash::zeno::Command]>>>,
}

impl fmt::Debug for SwashCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad("SwashCache { .. }")
    }
}

impl SwashCache {
    /// Create a new swash cache
    pub fn new() -> Self {
        Self {
            context: ScaleContext::new(),
            image_cache: HashMap::default(),
            outline_command_cache: HashMap::default(),
        }
    }

    /// Create a swash Image from a cache key, without caching results
    pub fn get_image_uncached(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<SwashImage> {
        swash_image(font_system, &mut self.context, cache_key)
    }

    /// Create a swash Image from a cache key, caching results
    pub fn get_image(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> &Option<SwashImage> {
        self.image_cache
            .entry(cache_key)
            .or_insert_with(|| swash_image(font_system, &mut self.context, cache_key))
    }

    /// Creates outline commands
    pub fn get_outline_commands(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<&[swash::zeno::Command]> {
        self.outline_command_cache
            .entry(cache_key)
            .or_insert_with(|| swash_outline_commands(font_system, &mut self.context, cache_key))
            .as_deref()
    }

    /// Creates outline commands, without caching results
    pub fn get_outline_commands_uncached(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<Box<[swash::zeno::Command]>> {
        swash_outline_commands(font_system, &mut self.context, cache_key)
    }

    /// Enumerate pixels in an Image, use `with_image` for better performance
    pub fn with_pixels<F: FnMut(i32, i32, Color)>(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
        base: Color,
        mut f: F,
    ) {
        if let Some(image) = self.get_image(font_system, cache_key) {
            let x = image.placement.left;
            let y = -image.placement.top;

            match image.content {
                Content::Mask => {
                    #[cfg(feature = "std")]
                    let table = light_text_coverage(cache_key.flags, base);
                    #[cfg(not(feature = "std"))]
                    let table: Option<&[u8; 256]> = None;
                    let coverage = |c: u8| table.map_or(c, |table| table[usize::from(c)]);
                    let mut i = 0;
                    for off_y in 0..image.placement.height as i32 {
                        for off_x in 0..image.placement.width as i32 {
                            //TODO: blend base alpha?
                            f(
                                x + off_x,
                                y + off_y,
                                Color((u32::from(coverage(image.data[i])) << 24) | base.0 & 0xFF_FF_FF),
                            );
                            i += 1;
                        }
                    }
                }
                Content::Color => {
                    let mut i = 0;
                    for off_y in 0..image.placement.height as i32 {
                        for off_x in 0..image.placement.width as i32 {
                            //TODO: blend base alpha?
                            f(
                                x + off_x,
                                y + off_y,
                                Color::rgba(
                                    image.data[i],
                                    image.data[i + 1],
                                    image.data[i + 2],
                                    image.data[i + 3],
                                ),
                            );
                            i += 4;
                        }
                    }
                }
                Content::SubpixelMask => {
                    log::warn!("TODO: SubpixelMask");
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use swash::{FontRef, Setting, Tag};

    // variations() resizes context.coords in place (stale values persist),
    // whereas using normalized_coords() clears and replaces them.
    #[test]
    fn no_coord_leakage_across_fonts() {
        let [Ok(sfns), Ok(sfns_italic)] = [
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/SFNSItalic.ttf",
        ]
        .map(std::fs::read) else {
            return;
        };
        let regular = FontRef::from_index(&sfns, 0).unwrap();
        let italic = FontRef::from_index(&sfns_italic, 0).unwrap();
        let wght = Tag::from_be_bytes(*b"wght");

        let render = |ctx: &mut ScaleContext, font: FontRef, weight: f32, use_normalized| {
            let mut b = ctx.builder(font).size(16.0).hint(true);
            if use_normalized {
                b = b.normalized_coords(font.variations().normalized_coords([(wght, weight)]));
            } else {
                b = b.variations(std::iter::once(Setting {
                    tag: wght,
                    value: weight,
                }));
            }
            Render::new(&[Source::Outline])
                .format(Format::Alpha)
                .render(&mut b.build(), 36)
        };

        // reference: regular@400 with no prior context
        let mut ctx = ScaleContext::new();
        let reference = render(&mut ctx, regular, 400.0, false).map(|i| i.data);

        // variations(): pollute ctx with italic@700, then render regular@400
        let mut ctx = ScaleContext::new();
        render(&mut ctx, italic, 700.0, false);
        let not_normalized = render(&mut ctx, regular, 400.0, false).map(|i| i.data);

        // normalized_coords(): same sequence
        let mut ctx = ScaleContext::new();
        render(&mut ctx, italic, 700.0, true);
        let normalized = render(&mut ctx, regular, 400.0, true).map(|i| i.data);

        assert_ne!(not_normalized, reference, "variations leak across fonts");
        assert_eq!(
            normalized, reference,
            "normalized_coords match clean render"
        );
    }
}
