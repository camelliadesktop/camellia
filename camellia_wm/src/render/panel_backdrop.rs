// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C14 -- how opaque the panel's backdrop must be for its text to read.
//!
//! The panel is transparent by default (`panel.opacity` 0), so its text sits
//! on whatever the wallpaper shows under the bar. The window manager paints
//! the panel's backdrop (the header colour) and may fade it in, just far
//! enough for the text to reach a contrast floor over the strip beneath.
//!
//! Flatland blends in linear light (C0), so the backdrop `B` at alpha `a`
//! over a cell of luminance `L` has luminance exactly `a·B + (1−a)·L`.
//! Blending moves every cell toward the backdrop, so the hardest cell is the
//! end of the strip's luminance range farthest from it: the brightest under
//! a dark backdrop, the darkest under a light one. Every cell then clears the
//! floor on the backdrop's side, which is sufficient whatever the strip
//! holds between its ends.
//!
//! Pure; luminances are WCAG relative luminance (linear, 0..1). The strip's
//! range is measured offline per bundled wallpaper (`camellia_bg`'s
//! `panel_strip`, carried by the index). Design:
//! [documentation/c14_shell_follows_theme.md](../../../documentation/c14_shell_follows_theme.md).

use crate::chrome::Rgba;

/// WCAG AA for text.
pub const MIN_CONTRAST: f32 = camellia_wallpapers::PANEL_MIN_CONTRAST;

/// Relative luminance of an sRGB colour.
pub fn luminance(c: Rgba) -> f32 {
    camellia_wallpapers::luminance(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0)
}

/// C20: shared with the settings provider, which publishes the same value
/// for the Settings slider's Auto.
pub use camellia_wallpapers::needed_alpha;

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn rgb(v: u32) -> Rgba {
        Rgba { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8, a: 255 }
    }

    #[test]
    fn a_strip_that_already_reads_needs_no_backdrop() {
        // camellia-dark: light text over a near-black wallpaper top.
        let text = luminance(rgb(0xd5d8d8));
        let header = luminance(rgb(0x0d1011));
        assert_eq!(needed_alpha(text, header, (0.0, 0.0003), MIN_CONTRAST), 0.0);
        // camellia-light: dark text over a near-white one.
        let text = luminance(rgb(0x272727));
        let header = luminance(rgb(0xf6f5f4));
        assert_eq!(needed_alpha(text, header, (0.8233, 0.8394), MIN_CONTRAST), 0.0);
    }

    #[test]
    fn a_mismatched_strip_raises_the_backdrop_exactly_to_the_floor() {
        // Light-mode dark text over Fold light's dark-blue top.
        let text = luminance(rgb(0x272727));
        let header = luminance(rgb(0xf6f5f4));
        let strip = (0.0247, 0.3026);
        let a = needed_alpha(text, header, strip, MIN_CONTRAST);
        assert!(a > 0.0 && a < 1.0, "{a}");
        // At that alpha the worst cell reads at the floor; just below, not.
        let blend = |l: f32, a: f32| a * header + (1.0 - a) * l;
        assert!((contrast(text, blend(strip.0, a)) - MIN_CONTRAST).abs() < 1e-3);
        assert!(contrast(text, blend(strip.0, a - 0.01)) < MIN_CONTRAST);
        // And every other cell of the strip reads too.
        for l in [strip.0, (strip.0 + strip.1) / 2.0, strip.1] {
            assert!(contrast(text, blend(l, a)) >= MIN_CONTRAST - 1e-3, "{l}");
        }
    }

    #[test]
    fn dark_mode_over_a_bright_strip_darkens_toward_the_header() {
        let text = luminance(rgb(0xd5d8d8));
        let header = luminance(rgb(0x0d1011));
        let a = needed_alpha(text, header, (0.3472, 0.4316), MIN_CONTRAST);
        let blended = a * header + (1.0 - a) * 0.4316;
        assert!(a > 0.5, "a bright strip under light text needs most of the header: {a}");
        assert!((contrast(text, blended) - MIN_CONTRAST).abs() < 1e-3);
    }

    #[test]
    fn an_unreachable_floor_gives_the_opaque_backdrop() {
        // Mid-grey text on a mid-grey header can never reach 4.5:1.
        let grey = luminance(rgb(0x777777));
        assert_eq!(needed_alpha(grey, grey * 0.9, (0.9, 1.0), MIN_CONTRAST), 1.0);
    }

    /// Whatever the inputs, the answer is in range and, when it is not the
    /// opaque fallback, makes both ends of the strip read.
    #[test]
    fn the_answer_always_reads_or_is_opaque() {
        let steps: Vec<f32> = (0..=10).map(|i| (i as f32 / 10.0).powi(2)).collect();
        for &text in &steps {
            for &backdrop in &steps {
                for &lo in &steps {
                    for &hi in steps.iter().filter(|h| **h >= lo) {
                        let a = needed_alpha(text, backdrop, (lo, hi), MIN_CONTRAST);
                        assert!((0.0..=1.0).contains(&a));
                        if a < 1.0 {
                            for l in [lo, hi] {
                                let c = contrast(text, a * backdrop + (1.0 - a) * l);
                                assert!(
                                    c >= MIN_CONTRAST - 1e-3,
                                    "{text} {backdrop} {lo} {hi}: {a} -> {c}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
