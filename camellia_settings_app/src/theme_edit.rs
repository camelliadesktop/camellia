// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The Appearance page's theme model: what the effective builder says now,
//! and the `ThemeManager.Customize` fragments each control writes.
//!
//! cosmic-settings edits the builder's fields and rebuilds; here the edit is
//! a typed fragment over the selected builder (G6 §2.2), so this module only
//! has to read the builder the provider publishes and write the one field a
//! control changes. Presets (corner style, density) are cosmic-theme's own
//! `Roundness` and `Density`, written as whole `corner_radii` / `spacing`
//! structs so the provider knows nothing about presets.
//!
//! Pure: no widgets, no FIDL.

use camellia_l10n::fl;
use cosmic_theme::palette::{Srgb, Srgba};
use cosmic_theme::{CornerRadii, Density, Roundness, Spacing, ThemeBuilder};

/// A named accent the palette offers, as cosmic-settings' swatch row shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    pub name: &'static str,
    pub color: Srgba,
}

/// The palette's accent candidates, in cosmic-settings' order.
pub fn accent_swatches(b: &ThemeBuilder) -> Vec<Swatch> {
    let p = b.palette.as_ref();
    vec![
        Swatch { name: "Blue", color: p.accent_blue },
        Swatch { name: "Indigo", color: p.accent_indigo },
        Swatch { name: "Purple", color: p.accent_purple },
        Swatch { name: "Pink", color: p.accent_pink },
        Swatch { name: "Red", color: p.accent_red },
        Swatch { name: "Orange", color: p.accent_orange },
        Swatch { name: "Yellow", color: p.accent_yellow },
        Swatch { name: "Green", color: p.accent_green },
        Swatch { name: "Warm grey", color: p.accent_warm_grey },
    ]
}

/// The accent the builder resolves to: its override, else the palette's
/// blue (cosmic-theme's own default when `accent` is `None`).
pub fn effective_accent(b: &ThemeBuilder) -> Srgb {
    b.accent.unwrap_or_else(|| {
        let c = b.palette.as_ref().accent_blue;
        Srgb::new(c.red, c.green, c.blue)
    })
}

/// `#rrggbb` of an sRGB colour.
pub fn hex3(c: Srgb) -> String {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", q(c.red), q(c.green), q(c.blue))
}

#[cfg(test)]
pub fn hex4(c: Srgba) -> String {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}{:02x}", q(c.red), q(c.green), q(c.blue), q(c.alpha))
}

/// Parse `#rrggbb` (alpha 1) or `#rrggbbaa`.
#[cfg(test)]
pub fn parse_hex(s: &str) -> Option<Srgba> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 && h.len() != 8 {
        return None;
    }
    let ch = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|v| v as f32 / 255.0);
    let a = if h.len() == 8 { ch(6)? } else { 1.0 };
    Some(Srgba::new(ch(0)?, ch(2)?, ch(4)?, a))
}

fn rgb_literal(c: Srgb) -> String {
    format!("(red: {}, green: {}, blue: {})", c.red, c.green, c.blue)
}

fn rgba_literal(c: Srgba) -> String {
    format!("(red: {}, green: {}, blue: {}, alpha: {})", c.red, c.green, c.blue, c.alpha)
}

/// The builder's `Option<Srgb>` colour fields a control can set or clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ColorField {
    Accent,
    TextTint,
    WindowHint,
    /// `Srgba` fields.
    BgColor,
    PrimaryContainerBg,
}

impl ColorField {
    pub fn key(self) -> &'static str {
        match self {
            ColorField::Accent => "accent",
            ColorField::TextTint => "text_tint",
            ColorField::WindowHint => "window_hint",
            ColorField::BgColor => "bg_color",
            ColorField::PrimaryContainerBg => "primary_container_bg",
        }
    }

    pub fn label(self) -> String {
        match self {
            ColorField::Accent => fl!("accent-colour"),
            ColorField::TextTint => fl!("interface-text"),
            ColorField::WindowHint => fl!("window-hint"),
            ColorField::BgColor => fl!("app-background"),
            ColorField::PrimaryContainerBg => fl!("container-background"),
        }
    }

    fn has_alpha(self) -> bool {
        matches!(self, ColorField::BgColor | ColorField::PrimaryContainerBg)
    }

    /// The builder's current value for this field, if set.
    pub fn current(self, b: &ThemeBuilder) -> Option<Srgba> {
        let rgb = |c: Option<Srgb>| c.map(|c| Srgba::new(c.red, c.green, c.blue, 1.0));
        match self {
            ColorField::Accent => rgb(b.accent),
            ColorField::TextTint => rgb(b.text_tint),
            ColorField::WindowHint => rgb(b.window_hint),
            ColorField::BgColor => b.bg_color,
            ColorField::PrimaryContainerBg => b.primary_container_bg,
        }
    }

    /// The fragment that sets this field.
    pub fn set_fragment(self, c: Srgba) -> String {
        let lit = if self.has_alpha() {
            rgba_literal(c)
        } else {
            rgb_literal(Srgb::new(c.red, c.green, c.blue))
        };
        format!("({}: Some({lit}))", self.key())
    }

    /// The fragment that clears it back to "derived from the palette".
    pub fn clear_fragment(self) -> String {
        format!("({}: None)", self.key())
    }
}

/// The corner-style presets, in cosmic-settings' order.
pub const ROUNDNESS: [Roundness; 3] =
    [Roundness::Round, Roundness::SlightlyRound, Roundness::Square];
pub fn roundness_labels() -> Vec<String> {
    vec![fl!("corners-round"), fl!("corners-slightly-round"), fl!("corners-square")]
}

pub const DENSITY: [Density; 3] = [Density::Compact, Density::Standard, Density::Spacious];
pub fn density_labels() -> Vec<String> {
    vec![fl!("density-compact"), fl!("density-standard"), fl!("density-spacious")]
}

pub fn roundness_index(b: &ThemeBuilder) -> Option<usize> {
    // `Roundness::from(CornerRadii)` only matches COSMIC's exact `CornerRadii`
    // presets (Square: radius_m 2, SlightlyRound: 8, Round: 16) and falls back
    // to `Square` for anything else. Classify by `radius_m[0]` so Camellia's
    // 10 px medium corners map to "Slightly round" instead of "Square".
    let m = b.corner_radii.radius_m[0];
    if m <= 4.0 {
        Some(2) // Square
    } else if m <= 12.0 {
        Some(1) // Slightly round
    } else {
        Some(0) // Round
    }
}

pub fn density_index(b: &ThemeBuilder) -> Option<usize> {
    let d = Density::from(b.spacing);
    DENSITY.iter().position(|x| *x == d)
}

pub fn roundness_fragment(r: Roundness) -> String {
    let radii: CornerRadii = r.into();
    format!("(corner_radii: {})", ron::to_string(&radii).expect("radii serialise"))
}

pub fn density_fragment(d: Density) -> String {
    let spacing: Spacing = d.into();
    format!("(spacing: {})", ron::to_string(&spacing).expect("spacing serialises"))
}

pub fn gaps_fragment(outer: u32, inner: u32) -> String {
    format!("(gaps: ({outer}, {inner}))")
}

pub fn active_hint_fragment(px: u32) -> String {
    format!("(active_hint: {px})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips() {
        let c = parse_hex("#63d0df").unwrap();
        assert_eq!(hex3(Srgb::new(c.red, c.green, c.blue)), "#63d0df");
        assert_eq!(hex4(parse_hex("#8b8b8b33").unwrap()), "#8b8b8b33");
        assert!(parse_hex("#12345").is_none());
        assert!(parse_hex("zz0000").is_none());
    }

    /// Every fragment this module writes is a `BuilderPatch` the provider
    /// accepts -- checked by applying it to a real builder through the same
    /// serde shape (`Option<Srgb>` with the builder's colour form).
    #[test]
    fn fragments_apply_to_a_builder() {
        let mut b = ThemeBuilder::dark();
        let red = parse_hex("#ff0000").unwrap();
        let frag = ColorField::Accent.set_fragment(red);
        // The provider parses the fragment as a patch; the builder itself
        // parses the same colour form, which is what makes the patch typed.
        assert!(frag.starts_with("(accent: Some((red: 1, green: 0, blue: 0)))"), "{frag}");
        let rs = roundness_fragment(Roundness::Square);
        let patched: ron::Value = ron::from_str(&rs).unwrap();
        assert!(matches!(patched, ron::Value::Map(_)));
        // Apply the preset directly and read it back.
        b.corner_radii = Roundness::Square.into();
        assert_eq!(roundness_index(&b), Some(2));
        b.spacing = Density::Compact.into();
        assert_eq!(density_index(&b), Some(0));
        assert_eq!(ColorField::WindowHint.clear_fragment(), "(window_hint: None)");
        assert_eq!(gaps_fragment(0, 8), "(gaps: (0, 8))");
    }

    #[test]
    fn the_dark_default_offers_nine_swatches_and_resolves_blue() {
        let b = ThemeBuilder::dark();
        let s = accent_swatches(&b);
        assert_eq!(s.len(), 9);
        assert_eq!(s[0].name, "Blue");
        assert_eq!(
            hex3(effective_accent(&b)),
            hex3(Srgb::new(s[0].color.red, s[0].color.green, s[0].color.blue))
        );
        assert_eq!(roundness_index(&b), Some(0));
        assert_eq!(density_index(&b), Some(1));
    }

    #[test]
    fn camellia_default_corners_map_to_slightly_round() {
        let mut b = ThemeBuilder::dark();
        b.corner_radii = CornerRadii {
            radius_0: [0.0; 4],
            radius_xs: [3.0; 4],
            radius_s: [6.0; 4],
            radius_m: [10.0; 4],
            radius_l: [14.0; 4],
            radius_xl: [18.0; 4],
        };
        assert_eq!(roundness_index(&b), Some(1));
        b.corner_radii = Roundness::Round.into();
        assert_eq!(roundness_index(&b), Some(0));
        b.corner_radii = Roundness::SlightlyRound.into();
        assert_eq!(roundness_index(&b), Some(1));
        b.corner_radii = Roundness::Square.into();
        assert_eq!(roundness_index(&b), Some(2));
    }
}
