// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C0 — the colour policy in code.
//!
//! Every conversion between the colour domains Camellia's pixels pass through
//! lives here, so there is one place to read and one place to change. The
//! policy itself, with the verified evidence behind each decision, is
//! [documentation/c0_color_blend_policy.md](../../../documentation/c0_color_blend_policy.md);
//! this module is its executable half. Call sites cite decision numbers rather
//! than re-deriving the maths.
//!
//! Two conversions, for two genuinely different problems:
//!
//! * **Alpha** ([`perceptual_to_linear_alpha`]) — Flatland's `SetOpacity`
//!   blends in *linear* space, but humans (and designers writing
//!   `inactive_opacity = 0.85` in TOML) think perceptually. Decision 4.
//! * **Channel order** ([`to_ts_color`]) — tiny-skia lays a pixel out as
//!   `[r, g, b, a]`, and Scenic reads our buffers as `B8G8R8A8`, so byte 0 is
//!   displayed as blue. Decision 7.
//! * **Colour transfer** ([`srgb_to_linear`]) — Flatland's `SetSolidFill`
//!   takes **linear** float channels. Decision 8.

use crate::chrome::Rgba;

/// The exponent standing in for the sRGB transfer function.
///
/// The exact sRGB EOTF is piecewise (a linear toe below 0.0031308, a power
/// curve above). For an opacity ramp the difference is far below a quantisation
/// step, so this uses the standard 2.2 approximation — documented as an
/// approximation on purpose, and pinned by a unit test so a silent change to it
/// fails CI rather than a designer's eye.
pub const GAMMA: f32 = 2.2;

/// Converts a **perceptual** alpha (what a designer or an animation curve
/// means by "half faded") into the **linear** alpha Flatland's `SetOpacity`
/// wants. C0 decision 4.
///
/// D1's tweener animates perceptual progress and calls this once per frame per
/// animated transform; static theme opacities go through the same function, so
/// a TOML value and an animation endpoint mean the same thing.
///
/// Out-of-range inputs clamp to `[0, 1]`; `NaN` maps to `0.0` (fully
/// transparent) because a `SetOpacity` outside `[0, 1]` is a Flatland error and
/// silently vanishing beats tearing down the session.
pub fn perceptual_to_linear_alpha(p: f32) -> f32 {
    if p.is_nan() {
        return 0.0;
    }
    let p = p.clamp(0.0, 1.0);
    // Exact at both endpoints without relying on powf's precision there.
    if p == 0.0 || p == 1.0 {
        return p;
    }
    p.powf(GAMMA).clamp(0.0, 1.0)
}

/// Inverse of [`perceptual_to_linear_alpha`] — a linear alpha back to the
/// perceptual scale. For reading a value back out for display or a test.
pub fn linear_to_perceptual_alpha(a: f32) -> f32 {
    if a.is_nan() {
        return 0.0;
    }
    let a = a.clamp(0.0, 1.0);
    if a == 0.0 || a == 1.0 {
        return a;
    }
    a.powf(1.0 / GAMMA).clamp(0.0, 1.0)
}

/// Reorders an [`Rgba`] into the channel order tiny-skia must be handed so the
/// bytes land correctly in a Flatland image. C0 decision 7.
///
/// **This is the one place the swap happens.** tiny-skia stores a pixel as
/// `[r, g, b, a]` in memory order (`PremultipliedColorU8([u8; 4])`), and chrome
/// pixmaps are memcpy'd straight into images allocated
/// `fuchsia.images2/PixelFormat.B8G8R8A8` — which Scenic converts to
/// `vk::Format::eB8G8R8A8Srgb` (`vk_renderer.cc: ConvertToVkFormat`), i.e. byte
/// 0 is **blue**. So the value handed to tiny-skia as "red" is displayed as
/// blue, and vice versa.
///
/// Before C1 this swap was uncompensated in code and compensated *in the config
/// file* instead — `camellia.toml`'s `focused_color = "#6e0000"` rendered navy,
/// not dark red. Flat fills tolerate that; colour-emoji glyphs, which arrive as
/// real RGBA from swash, do not. Author every colour and every chrome asset as
/// true RGB and route it through here.
pub fn to_ts_color(c: Rgba) -> (u8, u8, u8) {
    (c.b, c.g, c.r)
}

/// Converts one **sRGB** 8-bit channel into the **linear** float Flatland's
/// `SetSolidFill` expects. C0 decision 8.
///
/// This is the third member of the same family as decisions 4 and 7, and the
/// least obvious, because it is the one place the platform does *not* do the
/// conversion for us:
///
/// * an **image buffer** is declared `B8G8R8A8`, which Scenic maps to
///   `vk::Format::eB8G8R8A8Srgb`, so Vulkan decodes it on sample — we author
///   sRGB and are correct;
/// * `SetOpacity` blends in linear space — decision 4 converts;
/// * `SetSolidFill` takes named float channels with **no format attached**,
///   and Scenic treats them as linear. Handing it an sRGB value renders far too
///   light: `#808080` arrives as 0.502, is re-encoded for display, and comes out
///   at **188** instead of 128. Measured exactly that on FEMU before this
///   existed.
///
/// **The exact piecewise sRGB EOTF, not the module's [`GAMMA`] approximation.**
/// This used to share the 2.2 power, on the argument that the round trip lands
/// within one quantisation step -- true at mid grey (128 -> 129), where it was
/// checked, and false near black, where a 2.2 encode against Vulkan's exact
/// decode puts `#1b1b1b` (27) on screen at **20**. Every WM-painted fill was
/// seven steps too dark: the panel's backdrop since E2, and the desktop from
/// the moment G3 made it the theme's `#1b1b1b` (2026-09-12), which is when it
/// was measured. The alpha ramp keeps the approximation, because an opacity
/// is a perceptual quantity with no decoder on the other side to disagree
/// with; a colour channel has one.
pub fn srgb_to_linear(channel: u8) -> f32 {
    let c = channel as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }.clamp(0.0, 1.0)
}

/// B33: the non-premultiplied **linear** colour a Flatland filled rect needs
/// to composite exactly as `c` did when tiny-skia painted it into an sRGB
/// image buffer.
///
/// tiny-skia stores premultiplied **sRGB bytes**, which Scenic decodes per
/// channel before blending in linear light, so the image's source term was
/// `lin(c * a)`. `SetSolidFill` contributes `L * a` for a non-premultiplied
/// `L`, so `L = lin(round(c * a)) / a`. `lin` is convex with `lin(0) = 0`, so
/// `L <= lin(c) <= 1`, which matters because an out-of-range channel closes
/// the Flatland channel. Returns `(r, g, b, a)`.
pub fn premultiplied_fill(c: crate::chrome::Rgba) -> (f32, f32, f32, f32) {
    let a = c.a as f32 / 255.0;
    if c.a == 0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let ch = |v: u8| {
        let premul = (v as u32 * c.a as u32 + 127) / 255;
        (srgb_to_linear(premul as u8) / a).clamp(0.0, 1.0)
    };
    (ch(c.r), ch(c.g), ch(c.b), a)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::chrome::Rgba;

    /// B33: an opaque colour is plain decision 8.
    #[test]
    fn premultiplied_fill_of_an_opaque_colour_is_its_linear_value() {
        let (r, g, b, a) = premultiplied_fill(Rgba::opaque(0xb4, 0xbe, 0xfe));
        assert_eq!(
            (r, g, b, a),
            (srgb_to_linear(0xb4), srgb_to_linear(0xbe), srgb_to_linear(0xfe), 1.0)
        );
    }

    /// Every channel of every colour at every alpha stays inside Flatland's
    /// `[0, 1]`, or `SetSolidFill` closes the session.
    #[test]
    fn premultiplied_fill_is_always_in_range() {
        for a in 0..=255u8 {
            for v in (0..=255u8).step_by(5) {
                let (r, g, b, al) = premultiplied_fill(Rgba { r: v, g: 255 - v, b: v, a });
                for x in [r, g, b, al] {
                    assert!((0.0..=1.0).contains(&x) && x.is_finite(), "v={v} a={a} -> {x}");
                }
            }
        }
    }

    /// The packaged preview at its alpha reproduces the old image path's
    /// source term, `lin(premultiplied byte)`, to float precision.
    #[test]
    fn premultiplied_fill_reproduces_the_image_path() {
        let c = Rgba { a: 0x66, ..Rgba::opaque(0xb4, 0xbe, 0xfe) };
        let (r, _, _, a) = premultiplied_fill(c);
        let old = srgb_to_linear(((0xb4u32 * 0x66 + 127) / 255) as u8);
        assert!((r * a - old).abs() < 1e-6, "{} vs {old}", r * a);
        assert!(r < srgb_to_linear(0xb4), "a translucent fill is darker than naive decision 8");
    }

    /// C0 decision 8. The endpoints must be exact — a "black" desktop that
    /// renders at 3/255 is a visible haze over an OLED panel — and the midpoint
    /// pins the direction, which is the half that was wrong on FEMU.
    #[test]
    fn srgb_to_linear_is_exact_at_the_endpoints_and_darker_in_between() {
        assert_eq!(srgb_to_linear(0), 0.0);
        assert_eq!(srgb_to_linear(255), 1.0);
        // Mid grey is much darker in linear space than its sRGB byte suggests.
        // Getting this backwards is what rendered #808080 as 188.
        let mid = srgb_to_linear(128);
        assert!((mid - 0.2158).abs() < 1e-3, "128 -> {mid}, expected ~0.2158");
        assert!(mid < 0.5);
        // The dark end is where the 2.2 approximation this replaced was seven
        // steps off: 27 (#1b1b1b) must decode so that Vulkan's exact sRGB
        // encode lands on 27 again, i.e. linear 0.01096, not the 0.00714 that
        // displayed as 20.
        let dark = srgb_to_linear(27);
        assert!((dark - 0.01096).abs() < 2e-4, "27 -> {dark}, expected ~0.01096");
        // The linear toe: below 0.04045 the curve is a straight line.
        assert!((srgb_to_linear(5) - 5.0 / 255.0 / 12.92).abs() < 1e-6);
        // Monotonic, so a gradient in the theme is a gradient on screen.
        let mut previous = -1.0f32;
        for c in 0..=255u8 {
            let v = srgb_to_linear(c);
            assert!((0.0..=1.0).contains(&v));
            assert!(v > previous, "not increasing at {c}");
            previous = v;
        }
    }

    /// C0 §6.1 — the endpoints are the visually critical points: a "fully
    /// transparent" fade that lands at 0.0001 still occludes hit-testing
    /// nothing but does show as a faint ghost, and a "fully opaque" one that
    /// lands at 0.9999 leaves a window subtly milky.
    #[test]
    fn endpoints_are_exact() {
        assert_eq!(perceptual_to_linear_alpha(0.0), 0.0);
        assert_eq!(perceptual_to_linear_alpha(1.0), 1.0);
        assert_eq!(linear_to_perceptual_alpha(0.0), 0.0);
        assert_eq!(linear_to_perceptual_alpha(1.0), 1.0);
    }

    /// C0 §6.2 — round-trip across the range.
    #[test]
    fn round_trips_within_tolerance() {
        for step in 0..=1000 {
            let p = step as f32 / 1000.0;
            let back = linear_to_perceptual_alpha(perceptual_to_linear_alpha(p));
            assert!((back - p).abs() < 1e-4, "p={p} round-tripped to {back}");
        }
    }

    /// C0 §6.3 — strictly increasing, and never leaves `[0, 1]`. A
    /// non-monotonic curve would make a fade visibly reverse mid-flight.
    #[test]
    fn is_monotonic_and_bounded() {
        let mut previous = -1.0f32;
        for step in 0..=1000 {
            let p = step as f32 / 1000.0;
            let a = perceptual_to_linear_alpha(p);
            assert!((0.0..=1.0).contains(&a), "p={p} produced {a}");
            assert!(a > previous, "not increasing at p={p}: {previous} -> {a}");
            previous = a;
        }
    }

    /// Out-of-range and `NaN` must not escape into a Flatland call, which
    /// rejects opacities outside `[0, 1]` with an error that would tear down
    /// the session's Flatland channel.
    #[test]
    fn hostile_inputs_are_clamped() {
        for (input, expected) in [
            (-1.0f32, 0.0f32),
            (2.0, 1.0),
            (f32::NEG_INFINITY, 0.0),
            (f32::INFINITY, 1.0),
            (f32::NAN, 0.0),
        ] {
            assert_eq!(perceptual_to_linear_alpha(input), expected, "input={input}");
            assert_eq!(linear_to_perceptual_alpha(input), expected, "input={input}");
        }
    }

    /// C0 §6.4 — pins the exponent. If someone changes GAMMA, this fails
    /// rather than every fade in the desktop quietly shifting.
    #[test]
    fn perceptual_midpoint_matches_the_documented_exponent() {
        let mid = perceptual_to_linear_alpha(0.5);
        assert!((mid - 0.2176).abs() < 1e-3, "0.5 -> {mid}, expected ~0.2176");
        // The direction is the point: a perceptual half-fade is much *more*
        // transparent in linear space than a naive 0.5 would be. Getting this
        // backwards is the classic gamma bug.
        assert!(mid < 0.5);
    }

    /// The reason decision 4 exists: a time-linear alpha fed straight to
    /// `SetOpacity` spends most of its wall-clock time near-opaque and then
    /// collapses. Compare where each curve has travelled half its perceptual
    /// distance.
    #[test]
    fn naive_linear_alpha_would_be_perceptually_lopsided() {
        // Feeding p straight through (the bug) vs. through the policy.
        let naive_perceptual_at_half_time = linear_to_perceptual_alpha(0.5);
        let policy_perceptual_at_half_time =
            linear_to_perceptual_alpha(perceptual_to_linear_alpha(0.5));
        assert!((policy_perceptual_at_half_time - 0.5).abs() < 1e-3);
        // The naive curve is still ~73% opaque perceptually at the halfway
        // point -- visibly back-loaded.
        assert!(naive_perceptual_at_half_time > 0.7);
    }

    /// C0 decision 7. Written as "what does the display show", because that is
    /// the question every future caller actually has.
    #[test]
    fn to_ts_color_puts_blue_in_the_byte_the_display_reads_first() {
        // Pure red in true RGB must reach tiny-skia as (0, 0, 255) so that
        // byte 2 -- which B8G8R8A8 displays as red -- carries the 255.
        assert_eq!(to_ts_color(Rgba::opaque(255, 0, 0)), (0, 0, 255));
        // Pure blue, mirrored.
        assert_eq!(to_ts_color(Rgba::opaque(0, 0, 255)), (255, 0, 0));
        // Green is on the diagonal and is why a channel swap can hide: it
        // looks correct either way.
        assert_eq!(to_ts_color(Rgba::opaque(0, 255, 0)), (0, 255, 0));
        // Greys are invariant -- the other reason the bug survived so long.
        assert_eq!(to_ts_color(Rgba::opaque(0x40, 0x40, 0x40)), (0x40, 0x40, 0x40));
    }

    /// Applying the reorder twice is the identity, which is what makes the
    /// pre-C1 `camellia.toml` values recoverable by swapping their hex bytes.
    #[test]
    fn to_ts_color_is_an_involution() {
        for c in [
            Rgba::opaque(0x00, 0x00, 0x6e),
            Rgba::opaque(0x94, 0x72, 0x69),
            Rgba::opaque(0x27, 0x6e, 0x00),
        ] {
            let (r, g, b) = to_ts_color(c);
            assert_eq!(to_ts_color(Rgba { r, g, b, a: c.a }), (c.r, c.g, c.b));
        }
    }
}
