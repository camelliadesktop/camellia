// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G1 — the desktop's UI scale, and the one place design units become device
//! pixels.
//!
//! Camellia's window manager works in **device pixels**: every `Rect`, every
//! buffer, every Flatland coordinate and the whole pointer stream are the
//! display's own pixel grid. `camellia.toml` is written in **design units** —
//! logical pixels at scale 1, which is what a person types. The conversion
//! happens exactly once, in `wm.rs::apply_config`, where the theme is copied
//! into `ChromeConfig` and the shared textures are baked; nothing downstream of
//! that ever multiplies by the scale again.
//!
//! That is the whole of G1's window-manager side: **a change of inputs, not of
//! machinery.** Putting the multiply anywhere else would mean each consumer
//! rounding for itself, and `title_bar_height = 47` at 1.2 would be 56 in one
//! place and 57 in another.
//!
//! Two things this is *not*:
//!
//! - It is **not** `LayoutInfo.device_pixel_ratio`. That field is one global
//!   value derived from the display and broadcast unchanged to every view in
//!   the scene graph (`link_system.cc:32`, `:270-286`); a parent cannot vary
//!   it per child, so it can neither carry a window manager's scale nor be
//!   consumed as one. The WM *compensates* for a non-unit ratio on its own root
//!   transform and then ignores it (design §0, §4.3).
//! - It is **not** a bitmap scale. Every scaled surface — the corner mask, the
//!   ring, the shadow, the cursor atlas, the glyphs — is regenerated at the
//!   scaled size, which is what "crisp at any scale" means.
//!
//! Pure and unit-tested, like the rest of [`crate::render`]. Design:
//! [documentation/g1_hidpi_scaling.md](../../../documentation/g1_hidpi_scaling.md).

/// The largest scale the shared textures are allocated for at bring-up. A
/// configured scale above this is clamped: the ring, shadow and corner-mask
/// buffers are sized once for `MAX_* * MAX_SUPPORTED_SCALE`, and a texture
/// that does not fit is refused (WARN, keep the previous one) rather than
/// silently drawn wrong.
pub const MAX_SUPPORTED_SCALE: f32 = 3.0;

/// A validated UI scale: finite, positive, and no larger than
/// [`MAX_SUPPORTED_SCALE`].
///
/// Fractional on purpose — 1.2 and 1.5 are the interesting cases, not 2.0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiScale(f32);

impl Default for UiScale {
    fn default() -> Self {
        Self(1.0)
    }
}

impl UiScale {
    /// Identity. Guaranteed to make every helper here the identity function,
    /// which is what lets B8's goldens stay bit-identical.
    pub const UNIT: UiScale = UiScale(1.0);

    /// Validate a configured factor. A non-finite or non-positive value falls
    /// back to 1.0 rather than failing the config: the same policy
    /// [`crate::render::corners::scaled_radius`] has had since C2, and the
    /// only sane response to `factor = 0` in a file the WM must boot from.
    pub fn new(factor: f32) -> Self {
        if !factor.is_finite() || factor <= 0.0 {
            return Self::UNIT;
        }
        Self(factor.min(MAX_SUPPORTED_SCALE))
    }

    pub fn get(self) -> f32 {
        self.0
    }

    /// `true` when this scale changes nothing. Callers short-circuit on it —
    /// no DPR compensation, no content-scale transform, no re-derivation — so
    /// that a scale-1.0 desktop is not merely equal to today's but reaches the
    /// screen by the same code path.
    pub fn is_unit(self) -> bool {
        self.0 == 1.0
    }

    /// A design-unit length in device pixels.
    ///
    /// Rounds to nearest (not `ceil`): at scale 1.0 it must be the exact
    /// identity, and `ceil` on a float product is not — a scale of 1.0 that
    /// grew a 47 px title bar to 48 would churn every one of B8's goldens.
    pub fn px(self, v: u32) -> u32 {
        if self.is_unit() {
            return v;
        }
        let scaled = (v as f32 * self.0).round();
        if scaled <= 0.0 {
            // A design unit that is non-zero stays non-zero: a 1 px separator
            // must not vanish at 0.6, and a 0 stays 0 (disabled means
            // disabled, at every scale).
            return if v == 0 { 0 } else { 1 };
        }
        scaled.min(u32::MAX as f32) as u32
    }

    /// A signed design-unit length (C3's `shadow_offset_y`) in device pixels.
    pub fn i32(self, v: i32) -> i32 {
        if self.is_unit() {
            return v;
        }
        (v as f32 * self.0).round() as i32
    }

    /// A design-unit length that stays fractional: `title_font_px`.
    ///
    /// Deliberately not rounded. cosmic-text takes an `f32` and B6's cache is
    /// keyed on it, so rounding here would buy nothing and cost a hinting
    /// step: 14.0 at 1.2 is 16.8 px of type, not 17.
    pub fn f32(self, v: f32) -> f32 {
        if self.is_unit() { v } else { v * self.0 }
    }
}

/// What the window manager does about a client that never declared itself
/// scale-aware.
///
/// A client that has called `camellia.window/WindowSelf.WatchScale` is exempt
/// from both: it is scaling itself, and a second scale on top would be a
/// double one (design D3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContentMode {
    /// Give it the full device rect and let it draw at 1:1. Its interface is
    /// small at a scale above 1, and crisp. **The default** (D3): nothing on
    /// screen is soft unless the operator asks for it, and it is the right
    /// answer for content that is resolution-independent anyway — a video, a
    /// photo, a map.
    #[default]
    None,
    /// Give it a viewport of `device / scale` and a Flatland `SetScale`, so
    /// Scenic upscales its output. Right size, soft pixels.
    Flatland,
}

impl ContentMode {
    pub fn parse(s: &str) -> Option<ContentMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "native" => Some(ContentMode::None),
            "flatland" | "scale" => Some(ContentMode::Flatland),
            _ => None,
        }
    }
}

/// The Flatland content scale for one window, or `None` for "give it the
/// device rect unchanged".
///
/// The whole content-mode decision, in one pure function: a scale-aware client
/// is always `None`, a unit scale is always `None`, and otherwise the mode
/// decides.
pub fn content_scale_for(mode: ContentMode, scale: UiScale, scale_aware: bool) -> Option<f32> {
    if scale_aware || scale.is_unit() || mode == ContentMode::None {
        return None;
    }
    Some(scale.get())
}

/// The logical size to hand a child viewport whose content is Flatland-scaled
/// by `scale`, so that it covers `device` device pixels.
///
/// Rounds **up**: a viewport one logical pixel short of covering its rect
/// leaves a hairline of desktop inside the accent ring, which is exactly the
/// crescent C6 §10 chased.
pub fn content_logical_size(device: u32, scale: f32) -> u32 {
    if !scale.is_finite() || scale <= 0.0 {
        return device;
    }
    (device as f32 / scale).ceil().max(1.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C10: the theme spec sheet (generated by `camellia_settings`'s lint,
    /// which restates this rounding) lists every chrome metric's device
    /// pixels per scale. Every WM cell of its metric table must be what
    /// `px` computes, so the lint and the WM cannot round apart.
    #[test]
    fn px_matches_every_cell_of_the_c10_spec_sheet() {
        let doc = include_str!("../../../documentation/c10_theme_spec_and_lint.md");
        let table = doc
            .split("### 9.1")
            .nth(1)
            .expect("the spec sheet has a metric table")
            .split("###")
            .next()
            .unwrap();
        let mut rows = table.lines().filter(|l| l.starts_with('|'));
        let header: Vec<&str> =
            rows.next().expect("a header row").split('|').map(str::trim).collect();
        let scales: Vec<f32> = header[4..header.len() - 1]
            .iter()
            .map(|h| h.trim_end_matches('x').parse().expect("a scale column"))
            .collect();
        let mut checked = 0;
        for row in rows.skip(1) {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            // Only integer design values are G1-rounded: the title font's is
            // written `14.0` because it is not, and composed rows have none.
            let Ok(design) = cells[2].parse::<u32>() else { continue };
            for (s, cell) in scales.iter().zip(&cells[4..cells.len() - 1]) {
                let wm: u32 = cell.split(" / ").next().unwrap().parse().expect("a WM cell");
                assert_eq!(UiScale::new(*s).px(design), wm, "{}: {design} at {s}", cells[1]);
                checked += 1;
            }
        }
        assert!(checked >= 50, "only {checked} cells checked");
    }

    #[test]
    fn unit_scale_is_the_identity_everywhere() {
        let s = UiScale::new(1.0);
        assert!(s.is_unit());
        for v in [0u32, 1, 4, 7, 12, 14, 24, 32, 47, 1920] {
            assert_eq!(s.px(v), v);
        }
        assert_eq!(s.i32(-4), -4);
        assert_eq!(s.f32(14.0), 14.0);
        assert_eq!(content_scale_for(ContentMode::Flatland, s, false), None);
    }

    #[test]
    fn invalid_factors_fall_back_to_unit() {
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(UiScale::new(bad).is_unit(), "{bad} should fall back to 1.0");
        }
    }

    #[test]
    fn oversized_factors_clamp_to_the_allocation_ceiling() {
        assert_eq!(UiScale::new(99.0).get(), MAX_SUPPORTED_SCALE);
        assert_eq!(UiScale::new(2.5).get(), 2.5);
    }

    #[test]
    fn design_units_round_to_nearest() {
        let s = UiScale::new(1.2);
        // The C2 §11 header numbers, at 1.2.
        assert_eq!(s.px(47), 56); // 56.4
        assert_eq!(s.px(32), 38); // 38.4
        assert_eq!(s.px(16), 19); // 19.2
        assert_eq!(s.px(7), 8); // 8.4
        assert_eq!(s.px(12), 14); // 14.4
        assert_eq!(s.px(4), 5); // 4.8
    }

    #[test]
    fn a_nonzero_length_never_scales_away_but_zero_stays_zero() {
        let s = UiScale::new(0.5);
        assert_eq!(s.px(1), 1, "a 1 px separator must survive a downscale");
        assert_eq!(s.px(0), 0, "0 means disabled, at every scale");
    }

    #[test]
    fn font_size_stays_fractional() {
        // The product itself, not a decimal literal: 14.0 * 1.2 is not
        // exactly 16.8 in binary floating point, and the point of this test is
        // that nothing rounds it.
        assert_eq!(UiScale::new(1.2).f32(14.0), 14.0f32 * 1.2);
        assert!((UiScale::new(1.2).f32(14.0) - 16.8).abs() < 1e-4);
    }

    #[test]
    fn signed_lengths_scale_with_their_sign() {
        assert_eq!(UiScale::new(2.0).i32(4), 8);
        assert_eq!(UiScale::new(2.0).i32(-4), -8);
    }

    #[test]
    fn content_mode_parses_its_spellings_and_nothing_else() {
        assert_eq!(ContentMode::parse("none"), Some(ContentMode::None));
        assert_eq!(ContentMode::parse("Flatland"), Some(ContentMode::Flatland));
        assert_eq!(ContentMode::parse("  flatland "), Some(ContentMode::Flatland));
        assert_eq!(ContentMode::parse("upscale"), None);
        assert_eq!(ContentMode::default(), ContentMode::None);
    }

    #[test]
    fn a_scale_aware_client_is_never_flatland_scaled() {
        let s = UiScale::new(1.5);
        assert_eq!(content_scale_for(ContentMode::Flatland, s, true), None);
        assert_eq!(content_scale_for(ContentMode::Flatland, s, false), Some(1.5));
        assert_eq!(content_scale_for(ContentMode::None, s, false), None);
    }

    #[test]
    fn a_scaled_viewport_covers_its_device_rect() {
        // 1920 device pixels at 1.5 is 1280 logical, exactly.
        assert_eq!(content_logical_size(1920, 1.5), 1280);
        // 1001 at 1.5 is 667.33: round up, or a hairline of desktop shows.
        assert_eq!(content_logical_size(1001, 1.5), 668);
        assert!(content_logical_size(668, 1.5) as f32 * 1.5 >= 668.0);
        assert_eq!(content_logical_size(1920, 0.0), 1920);
    }
}
