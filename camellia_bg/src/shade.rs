// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C25 -- the shade behind the panel, drawn into the wallpaper itself.
//!
//! A soft limit on brightness, not a layer of colour: in dark mode the light
//! parts of the picture under the bar are toned down until the panel's white
//! text reads better, and everything else is left alone, so the bar has no
//! edge and no tint. In light mode, whose text is dark, it is the mirror image
//! but subtler: the dark parts are lifted a little. The default dark limit and
//! the fade are macOS's, measured
//! ([documentation/c25_panel_gradient.md](../../documentation/c25_panel_gradient.md)).

use camellia_wallpapers::PanelShade;

/// What a strength means in one mode.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Curve {
    /// The luminance the shade brings a pixel toward: from above in dark mode,
    /// from below in light mode. What is already past it is left alone.
    limit: f32,
    /// How much of the way there it goes, 0..1.
    share: f32,
    /// Where it is gone, in bar heights.
    end: f32,
}

/// Strength 0.5, dark: macOS's. Its limit is where white text stops reading at
/// 4.5:1.
const DARK: Curve = Curve { limit: 0.183, share: 0.8, end: 2.65 };
/// Strength 0.5, light: the mirror image, where black text stops reading, but
/// subtler, and longer because a lift out of black shows more.
const LIGHT: Curve = Curve { limit: 0.175, share: 0.5, end: 4.0 };
/// Strength 1: every pixel is brought to where the theme's own text reads at
/// 7:1 (WCAG AAA); in dark mode over a longer fade, there being further to go. Light
/// mode's limit is past that point, for what the line has lost by the text.
const DARK_MOST: Curve = Curve { limit: 0.05, share: 1.0, end: 4.5 };
const LIGHT_MOST: Curve = Curve { limit: 0.7, share: 1.0, end: 4.0 };

impl Curve {
    /// Up to 0.5 the default fades in; from there it moves to the strongest.
    fn at(strength: f32, dark: bool) -> Self {
        let (half, most) = if dark { (DARK, DARK_MOST) } else { (LIGHT, LIGHT_MOST) };
        if strength <= 0.5 {
            return Self { share: half.share * strength * 2.0, ..half };
        }
        let t = strength.min(1.0) * 2.0 - 1.0;
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            limit: mix(half.limit, most.limit),
            share: mix(half.share, most.share),
            end: mix(half.end, most.end),
        }
    }

    /// How much of the shade is left `bars` bar heights down the display, 0..1.
    ///
    /// Dark mode's is macOS's, a share of light. Light mode's is a share of the
    /// encoded value, which is how the eye sees a lift out of black, and a
    /// straight line from the top of the display: a flat part behind the bar
    /// looks like a pale block with an edge.
    fn depth(&self, bars: f32, dark: bool) -> f32 {
        if !dark {
            return 1.0 - (bars / self.end).min(1.0);
        }
        let t = ((bars - 0.55) / (self.end - 0.55)).clamp(0.0, 1.0);
        1.0 - t * t * (3.0 - 2.0 * t)
    }
}

fn decode(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn encode(v: f32) -> u8 {
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// Shade a frame of packed BGRA rows `width` pixels wide whose first row is
/// `top` pixels down the display.
pub fn apply(bgra: &mut [u8], width: u32, top: u32, shade: PanelShade, dark: bool) {
    if !(shade.strength > 0.0 && shade.bar > 0.0) || width == 0 {
        return;
    }
    let linear: [f32; 256] = std::array::from_fn(|v| decode(v as u8));
    let curve = Curve::at(shade.strength, dark);
    let end = (shade.bar * curve.end).ceil() as usize;
    let rows = bgra.chunks_exact_mut(width as usize * 4);
    for (y, row) in rows.enumerate().take(end.saturating_sub(top as usize)) {
        let bars = ((y + top as usize) as f32 + 0.5) / shade.bar;
        let depth = curve.depth(bars, dark);
        for px in row.chunks_exact_mut(4) {
            let [b, g, r] = [px[0], px[1], px[2]].map(|v| linear[v as usize]);
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            if dark && l > curve.limit {
                // Scale the light, which keeps the hue.
                let scale = 1.0 - depth * curve.share * (l - curve.limit) / l;
                for (out, v) in px.iter_mut().zip([b, g, r]) {
                    *out = encode(v * scale);
                }
            } else if !dark && l < curve.limit {
                // Mix in white, then go `depth` of the way to that.
                let white = curve.share * (curve.limit - l) / (1.0 - l);
                for (out, v) in px.iter_mut().zip([b, g, r]) {
                    let lifted = encode(v * (1.0 - white) + white) as f32;
                    *out = (*out as f32 + (lifted - *out as f32) * depth).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHADE: PanelShade = PanelShade { bar: 40.0, strength: camellia_wallpapers::PANEL_SHADE };

    fn grey(l: f32) -> u8 {
        encode(l)
    }

    /// A one-pixel-wide column of one colour, shaded.
    fn column(px: [u8; 3], shade: PanelShade, dark: bool) -> Vec<[u8; 3]> {
        let mut bgra = [px[2], px[1], px[0], 255].repeat(450);
        apply(&mut bgra, 1, 0, shade, dark);
        assert!(bgra.chunks_exact(4).all(|p| p[3] == 255), "stays opaque");
        bgra.chunks_exact(4).map(|p| [p[2], p[1], p[0]]).collect()
    }

    fn top(l: f32) -> f32 {
        decode(column([grey(l); 3], SHADE, true)[0][0]) / l
    }

    /// The ratios measured on macOS at the top of its bar.
    #[test]
    fn it_tones_down_light_colours_as_macos_does() {
        assert!((top(0.25) - 0.80).abs() < 0.07, "{}", top(0.25));
        assert!((top(0.375) - 0.55).abs() < 0.07, "{}", top(0.375));
        assert!((top(0.55) - 0.49).abs() < 0.07, "{}", top(0.55));
    }

    #[test]
    fn dark_colours_are_untouched_in_dark_mode_and_light_ones_in_light() {
        // The default wallpaper's pink, green and near-black.
        for c in [[0xd5, 0x18, 0x7e], [0x2f, 0x6b, 0x3c], [0x14, 0x03, 0x26]] {
            assert!(column(c, SHADE, true).iter().all(|p| *p == c), "{c:02x?}");
        }
        let pale = [0xe0, 0xd8, 0xc0];
        assert!(column(pale, SHADE, false).iter().all(|p| *p == pale));
        let lifted = column([0x14, 0x03, 0x26], SHADE, false)[0][0];
        assert!((0x40..0x60).contains(&lifted), "dark is lifted a little: {lifted:#x}");
    }

    #[test]
    fn it_fades_out_without_an_edge() {
        for (c, dark) in [([0xff; 3], true), ([0; 3], false)] {
            let col = column(c, SHADE, dark);
            assert_eq!(
                col[(40.0 * Curve::at(SHADE.strength, dark).end) as usize],
                c,
                "gone at the end"
            );
            assert!(!dark || col[0] == col[20], "whole behind the text");
            for w in col.windows(2) {
                let step = (decode(w[0][0]) - decode(w[1][0])).abs();
                // Near white one 8-bit step is 0.008 of linear light.
                assert!(step < 0.025, "{w:?}");
            }
        }
    }

    /// Light mode, over black and over a colour: an equal quarter of the
    /// encoded value less with each bar height, from the top of the display.
    #[test]
    fn the_light_fade_steps_down_evenly_bar_by_bar() {
        for strength in [camellia_wallpapers::PANEL_SHADE, 1.0] {
            for c in [[0; 3], [0x10, 0x20, 0x50]] {
                let col = column(c, PanelShade { strength, ..SHADE }, false);
                let lift = |row: usize| (col[row][0] - c[0]) as f32;
                for (bars, left) in [(1, 0.75), (2, 0.5), (3, 0.25), (4, 0.0)] {
                    let got = lift(bars * 40) / lift(0);
                    assert!((got - left).abs() < 0.03, "{c:02x?} at {bars}: {got}");
                }
                let most = (lift(0) / 160.0).ceil() as u8;
                assert!(col.windows(2).all(|w| w[0][0] - w[1][0] <= most), "{c:02x?}");
            }
        }
    }

    #[test]
    fn a_stronger_shade_never_does_less() {
        for (c, dark) in [([0xff; 3], true), ([0; 3], false)] {
            let at = |s| column(c, PanelShade { strength: s, ..SHADE }, dark)[0][0];
            assert_eq!(at(0.0), c[0], "0 is off");
            let all: Vec<u8> = (0..=20).map(|i| at(i as f32 / 20.0)).collect();
            assert!(
                all.windows(2).all(|w| if dark { w[0] > w[1] } else { w[0] < w[1] }),
                "{all:?}"
            );
        }
    }

    /// At full strength Camellia's own text colours read at 7:1 over anything,
    /// down past the bottom of the text, and the fade still has no edge.
    #[test]
    fn full_strength_reads_at_seven_to_one_over_any_picture() {
        let most = PanelShade { strength: 1.0, ..SHADE };
        let lum = |[r, g, b]: [u8; 3]| 0.2126 * decode(r) + 0.7152 * decode(g) + 0.0722 * decode(b);
        for (text, dark) in [([0xd5, 0xd8, 0xd8], true), ([0x27; 3], false)] {
            for c in [[0xff; 3], [0; 3], [0xff, 0xff, 0], [0, 0, 0xff], [0xff, 0, 0], [0x80; 3]] {
                let col = column(c, most, dark);
                let (a, b) = (lum(text), lum(col[28]));
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 6.95, "{c:02x?}: {contrast}");
                assert!(
                    col.windows(2).all(|w| (0..3).all(|i| w[0][i].abs_diff(w[1][i]) <= 3)),
                    "{c:02x?}"
                );
            }
        }
    }

    /// A picture that starts below the top of the display (`fit`) is shaded by
    /// where it is, not by its own first row.
    #[test]
    fn a_picture_below_the_bar_is_left_alone() {
        let mut px = vec![255u8; 4 * 10];
        apply(&mut px, 1, 200, SHADE, true);
        assert!(px.iter().all(|v| *v == 255));
    }
}
