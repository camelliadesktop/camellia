// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G3 -- the theme half of the provider: COSMIC's model, derived once.
//!
//! State is COSMIC's (design decision 3): a chosen **dark** builder, a chosen
//! **light** builder, and a **mode** that says which is active, plus a
//! Camellia extension for what cosmic-theme has no word for (the drop shadow,
//! the bar-menu gap). Consumers never see the pair: what is published is the
//! *derived active theme* -- `ThemeBuilder::build()` runs here and nowhere
//! else -- as the full `cosmic_theme::Theme` for libcosmic clients and as a
//! small typed [`Chrome`] for the window manager, both from one object so
//! they cannot drift.
//!
//! Pure: the catalogue, the state, the derivation and the persistence text.
//! FIDL and the filesystem stay in `main.rs`.

use cosmic_theme::{Theme, ThemeBuilder};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

/// G6: a per-mode customisation over the selected builder -- the fields
/// cosmic-settings' Appearance page edits, each optional so a fragment names
/// only what it changes. Colours use the builder's own wire form
/// (`Some((red: .., green: .., blue: ..))`).
///
/// A field is one of three things: **absent** (keep the builder's value),
/// **`None`** (clear it back to "derived from the palette" -- the builder's
/// own `None`), or **`Some(x)`** (set it). That is why the colour fields are
/// `Option<Option<_>>` with the present-or-absent deserializer below: a plain
/// `Option` cannot tell "clear" from "keep".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BuilderPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub accent: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub bg_color: Option<ColorOpt4>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub primary_container_bg: Option<ColorOpt4>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub secondary_container_bg: Option<ColorOpt4>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub text_tint: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub neutral_tint: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub window_hint: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub success: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub warning: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub destructive: Option<ColorOpt3>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub corner_radii: Option<cosmic_theme::CornerRadii>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub spacing: Option<cosmic_theme::Spacing>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub gaps: Option<(u32, u32)>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present",
        serialize_with = "bare"
    )]
    pub active_hint: Option<u32>,
}

/// A builder colour field as it appears on the wire, wrapped so the outer
/// `Option` can mean "present in the fragment".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ColorOpt3(
    #[serde(with = "cosmic_theme::color::color_serde::option")]
    pub  Option<cosmic_theme::palette::Srgb>,
);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ColorOpt4(
    #[serde(with = "cosmic_theme::color::color_serde::option")]
    pub  Option<cosmic_theme::palette::Srgba>,
);

/// `Some(inner)` when the key is present at all, whatever its value.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// The writer of `present`: the inner value bare, so `(active_hint: 9)` is
/// what a stored patch looks like and what a fragment looks like.
fn bare<S, T>(v: &Option<T>, s: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
    T: Serialize,
{
    match v {
        Some(inner) => inner.serialize(s),
        None => s.serialize_none(),
    }
}

impl BuilderPatch {
    /// Overlay `over` on `self`: every field `over` names replaces `self`'s.
    /// This is what makes `Customize` accumulate one control at a time.
    pub fn overlay(&mut self, over: &BuilderPatch) {
        macro_rules! take {
            ($($f:ident),*) => { $( if over.$f.is_some() { self.$f = over.$f.clone(); } )* };
        }
        take!(
            accent,
            bg_color,
            primary_container_bg,
            secondary_container_bg,
            text_tint,
            neutral_tint,
            window_hint,
            success,
            warning,
            destructive,
            corner_radii,
            spacing,
            gaps,
            active_hint
        );
    }

    pub fn is_empty(&self) -> bool {
        *self == BuilderPatch::default()
    }

    /// Apply to a builder.
    pub fn apply(&self, b: &mut ThemeBuilder) {
        if let Some(v) = &self.accent {
            b.accent = v.0;
        }
        if let Some(v) = &self.bg_color {
            b.bg_color = v.0;
        }
        if let Some(v) = &self.primary_container_bg {
            b.primary_container_bg = v.0;
        }
        if let Some(v) = &self.secondary_container_bg {
            b.secondary_container_bg = v.0;
        }
        if let Some(v) = &self.text_tint {
            b.text_tint = v.0;
        }
        if let Some(v) = &self.neutral_tint {
            b.neutral_tint = v.0;
        }
        if let Some(v) = &self.window_hint {
            b.window_hint = v.0;
        }
        if let Some(v) = &self.success {
            b.success = v.0;
        }
        if let Some(v) = &self.warning {
            b.warning = v.0;
        }
        if let Some(v) = &self.destructive {
            b.destructive = v.0;
        }
        if let Some(v) = &self.corner_radii {
            b.corner_radii = *v;
        }
        if let Some(v) = &self.spacing {
            b.spacing = *v;
        }
        if let Some(v) = self.gaps {
            b.gaps = v;
        }
        if let Some(v) = self.active_hint {
            b.active_hint = v;
        }
    }
}

/// The bundled set: Camellia's own pair, the defaults (`State::default`). With
/// libcosmic's `cosmic-dark` / `cosmic-light` (built in, not files) they are
/// the whole catalogue; the operator removed the rest on 2026-10-25.
const BUNDLED: &[(&str, &str)] = &[
    (CAMELLIA_DARK, include_str!("../data/themes/camellia-dark.ron")),
    (CAMELLIA_LIGHT, include_str!("../data/themes/camellia-light.ron")),
];

pub const COSMIC_DARK: &str = "cosmic-dark";
pub const COSMIC_LIGHT: &str = "cosmic-light";
/// G5: the defaults since 2026-09-13 -- the stock cosmic palettes with the
/// backgrounds, tints and accent of the default wallpapers.
pub const CAMELLIA_DARK: &str = "camellia-dark";
pub const CAMELLIA_LIGHT: &str = "camellia-light";

/// An sRGB colour, 0..1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    fn from_srgba(c: cosmic_theme::palette::Srgba) -> Self {
        Self { r: c.red, g: c.green, b: c.blue, a: c.alpha }
    }
    fn from_srgb(c: cosmic_theme::palette::Srgb) -> Self {
        Self { r: c.red, g: c.green, b: c.blue, a: 1.0 }
    }
    /// `#rrggbb`, for logs and tests.
    #[cfg(test)]
    pub fn hex(&self) -> String {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", q(self.r), q(self.g), q(self.b))
    }
}

/// C3's drop shadow, in design units. Defaults are the values the retired
/// `camellia.toml` shipped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    pub margin: u32,
    pub offset_y: i32,
    pub opacity_focused: f32,
    pub opacity_unfocused: f32,
    pub color: Color,
}

impl Default for Shadow {
    fn default() -> Self {
        Self {
            margin: 24,
            offset_y: 4,
            opacity_focused: 0.72,
            opacity_unfocused: 0.55,
            color: Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
        }
    }
}

/// K4c: one font choice. `family` is a name as the font server lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontChoice {
    pub family: String,
    /// CSS weight, 100-900.
    pub weight: u16,
}

/// K4c: the font settings. `None` is Camellia's default family (IBM Plex
/// Sans and JetBrains Mono, `camellia_fonts::DEFAULT_*_FAMILY`); an empty
/// `starred` means the font server's own order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fonts {
    #[serde(default)]
    pub interface: Option<FontChoice>,
    #[serde(default)]
    pub monospace: Option<FontChoice>,
    #[serde(default)]
    pub starred: Vec<String>,
    /// K5: hint glyph outlines (Windows-like) rather than render them
    /// unhinted (macOS-like).
    #[serde(default = "default_hinting")]
    pub hinting: bool,
}

impl Default for Fonts {
    fn default() -> Self {
        Self { interface: None, monospace: None, starred: Vec::new(), hinting: DEFAULT_HINTING }
    }
}

/// K5: what a state without the field gets: smooth, unhinted text, the
/// macOS look (the operator's choice of default, 2026-10-24).
pub const DEFAULT_HINTING: bool = false;

fn default_hinting() -> bool {
    DEFAULT_HINTING
}

/// C13: the half of the extension that differs by mode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModeExtension {
    pub shadow: Shadow,
    /// A solid desktop colour, or `None` to follow the theme's
    /// `background.base`.
    ///
    /// The theme's own background is the same colour as a header bar, so a
    /// window on it reads by its ring and shadow alone -- and a shadow is
    /// multiplicative darkening, invisible over a dark backdrop (C3 §10) and
    /// faint over a light one. It is what G5's wallpaper replaces, so it is
    /// mostly seen for the moment before the wallpaper arrives. The dark
    /// default is camellia-dark's deep slate (2026-09-27); the light one, a
    /// soft grey below every light header (C13). B8's harness pins its own.
    pub desktop_bg: Option<Color>,
    /// C16: the wallpaper hint for this mode. A store written before C16 has
    /// none, which is the default (on, the mode's strength, no override).
    #[serde(default)]
    pub hint: Hint,
    /// C18: the text colour as a label alpha -- black (light mode) or white
    /// (dark mode) at this alpha over each container's base, as macOS's
    /// `labelColor` is -- or `None` for cosmic-theme's own derivation (always
    /// 70 lightness steps from the surface, which on `#ECECEC` is no darker
    /// than `#202020`). A store written before C18 has none.
    #[serde(default)]
    pub text: Option<f32>,
}

/// C16: the wallpaper hint's settings for one mode.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hint {
    pub enabled: bool,
    /// How far a surface's OKLab `(a, b)` moves toward the hint's, as a
    /// fraction of the hint's; `None` is the mode's default ([`hint_strength`]).
    #[serde(default)]
    pub strength: Option<f32>,
    /// An override colour; `None` uses the wallpaper's calculated hint.
    #[serde(default)]
    pub colour: Option<Color>,
}

impl Default for Hint {
    fn default() -> Self {
        Self { enabled: true, strength: None, colour: None }
    }
}

/// C16: the default strength (operator, 2026-10-25, after the A/B): a
/// surface's hue moves 3% of the way to the hint's, its lightness untouched.
/// Dark started at 7.5%, which read as a warm cast over Curvy dark next to
/// the green accent; light was 4% until C18.
pub fn hint_strength(_dark: bool) -> f32 {
    // C18: 3% in both modes (light was 4%).
    0.03
}

/// C16: the largest strength Settings offers, and what C10's lint checks.
pub const MAX_HINT_STRENGTH: f32 = 0.3;

// --- OKLab (C16) ------------------------------------------------------------

fn srgb_decode(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn srgb_encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// sRGB (0..1, gamma-encoded) to OKLab.
pub fn to_oklab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let (r, g, b) = (srgb_decode(r), srgb_decode(g), srgb_decode(b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// OKLab to sRGB (0..1, gamma-encoded), clamped to the gamut.
pub fn from_oklab([ll, a, b]: [f32; 3]) -> (f32, f32, f32) {
    let l = (ll + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (ll - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (ll - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    (
        srgb_encode(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
        srgb_encode(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
        srgb_encode(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
    )
}

/// C16: `surface` with its OKLab hue moved `k` of the way toward `hint`'s
/// `(a, b)` and its lightness kept, so text contrast does not move.
pub fn tint(
    surface: cosmic_theme::palette::Srgba,
    hint: Color,
    k: f32,
) -> cosmic_theme::palette::Srgba {
    let [l, a, b] = to_oklab(surface.red, surface.green, surface.blue);
    let [_, ha, hb] = to_oklab(hint.r, hint.g, hint.b);
    let (r, g, bl) = from_oklab([l, a + k * ha, b + k * hb]);
    cosmic_theme::palette::Srgba::new(r, g, bl, surface.alpha)
}

/// C16: each mode's calculated hint from a configuration document -- the
/// mode's wallpaper looked up in the bundled index -- or `None` when no
/// wallpaper layer is configured (a `fill` shell surface in the `background`
/// layer), the name is empty or unknown, or the entry has no hint.
pub fn wallpaper_hints(config: &str) -> (Option<Color>, Option<Color>) {
    let Some((dark, light)) = shown_wallpapers(config) else { return (None, None) };
    let hint = |e: Option<&camellia_wallpapers::Entry>| {
        e.and_then(|e| e.hint_rgb()).map(|(r, g, b)| Color {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: 1.0,
        })
    };
    (hint(dark), hint(light))
}

/// C20: each mode's measured panel strip (WCAG luminance, darkest to
/// brightest), under the same rule as the hints: only with a wallpaper layer.
pub fn wallpaper_strips(config: &str) -> (Option<(f32, f32)>, Option<(f32, f32)>) {
    let Some((dark, light)) = shown_wallpapers(config) else { return (None, None) };
    (dark.and_then(|e| e.panel_strip), light.and_then(|e| e.panel_strip))
}

/// The bundled index entries of each mode's wallpaper (dark, light), or
/// `None` when no wallpaper layer is configured -- a `fill` shell surface in
/// the `background` layer -- so nothing shows one.
fn shown_wallpapers(
    config: &str,
) -> Option<(
    Option<&'static camellia_wallpapers::Entry>,
    Option<&'static camellia_wallpapers::Entry>,
)> {
    static INDEX: std::sync::OnceLock<Vec<camellia_wallpapers::Entry>> = std::sync::OnceLock::new();
    let doc = ron::from_str::<ron::Value>(config).ok()?;
    let key = |k: &str| ron::Value::String(k.to_string());
    let layer = match &doc {
        ron::Value::Map(m) => match m.get(&key("shell_surface")) {
            Some(ron::Value::Seq(specs)) => specs.iter().any(|spec| match spec {
                ron::Value::Map(f) => {
                    f.get(&key("anchor")) == Some(&key("fill"))
                        && f.get(&key("layer")) == Some(&key("background"))
                }
                _ => false,
            }),
            _ => false,
        },
        _ => false,
    };
    if !layer {
        return None;
    }
    let (bg, _) = camellia_wallpapers::parse_background(config);
    let index = INDEX.get_or_init(|| {
        camellia_wallpapers::parse_index(camellia_wallpapers::INDEX).unwrap_or_default()
    });
    Some((
        camellia_wallpapers::find(index, bg.wallpaper_for(true)),
        camellia_wallpapers::find(index, bg.wallpaper_for(false)),
    ))
}

/// The pre-C13 global default desktop colour (camellia-dark's slate until
/// C11). A store that holds it never chose it.
const SLATE: Color = Color { r: 0.05098039, g: 0.0627451, b: 0.06666667, a: 1.0 };
/// C11: dark mode's default desktop colour, a neutral `#161616` under the
/// untinted surfaces.
const NEUTRAL_DARK: Color = Color { r: 0.08627451, g: 0.08627451, b: 0.08627451, a: 1.0 };
/// C13: light mode's default desktop colour, `#c8c6c3`.
const SOFT_GREY: Color = Color { r: 0.78431374, g: 0.7764706, b: 0.7647059, a: 1.0 };

impl ModeExtension {
    /// C18 (operator, 2026-10-25): macOS-style deep, wide shadows -- the
    /// focused window clearly lifts -- 40 px blur, 12 px down; the desktop
    /// neutral in dark, a soft grey in light (C13); light-mode text at 90%
    /// black (macOS's `labelColor`), dark-mode text as cosmic-theme derives it.
    fn default_for(dark: bool) -> Self {
        // C19 (operator, 2026-10-29): stronger, the same in both modes.
        let (focused, unfocused) = (0.80, 0.55);
        Self {
            shadow: Shadow {
                margin: 40,
                offset_y: 12,
                opacity_focused: focused,
                opacity_unfocused: unfocused,
                ..Shadow::default()
            },
            desktop_bg: Some(if dark { NEUTRAL_DARK } else { SOFT_GREY }),
            hint: Hint::default(),
            text: if dark { None } else { Some(0.90) },
        }
    }
}

/// The Camellia extension: everything a theme says that cosmic-theme cannot.
/// C13: the shadow and the desktop colour are per mode; the bar-menu gap and
/// the fonts are not mode-dependent and stay shared.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "ExtensionWire")]
pub struct Extension {
    pub dark: ModeExtension,
    pub light: ModeExtension,
    /// The gap between a bar and a menu hanging off it, logical pixels.
    pub bar_menu_gap: i32,
    /// K4c. A state written before K4c has none, which is the default.
    pub fonts: Fonts,
}

impl Extension {
    /// The half for a mode.
    pub fn mode(&self, dark: bool) -> &ModeExtension {
        if dark { &self.dark } else { &self.light }
    }

    pub fn mode_mut(&mut self, dark: bool) -> &mut ModeExtension {
        if dark { &mut self.dark } else { &mut self.light }
    }
}

impl Default for Extension {
    fn default() -> Self {
        Self {
            dark: ModeExtension::default_for(true),
            light: ModeExtension::default_for(false),
            bar_menu_gap: 6,
            fonts: Fonts::default(),
        }
    }
}

/// C13: every shape of the extension a store may hold -- the per-mode halves,
/// or the pre-C13 global `shadow` / `desktop_bg` -- read into one.
#[derive(Deserialize)]
struct ExtensionWire {
    // `present`: the store writes these bare, `dark: (..)`, not `Some(..)`.
    #[serde(default, deserialize_with = "present")]
    dark: Option<ModeExtension>,
    #[serde(default, deserialize_with = "present")]
    light: Option<ModeExtension>,
    #[serde(default, deserialize_with = "present")]
    shadow: Option<Shadow>,
    /// Pre-C13: absent meant the slate, `None` meant "follow the theme".
    #[serde(default, deserialize_with = "present")]
    desktop_bg: Option<Option<Color>>,
    #[serde(default = "default_bar_menu_gap")]
    bar_menu_gap: i32,
    #[serde(default)]
    fonts: Fonts,
}

fn default_bar_menu_gap() -> i32 {
    6
}

impl From<ExtensionWire> for Extension {
    fn from(w: ExtensionWire) -> Self {
        // A pre-C13 store serialised the global desktop colour whether or not
        // anyone chose it, so the old default (the slate) reads as "never
        // chosen": dark keeps it, light takes its own default. Anything else
        // was a choice and holds for both modes, as it did.
        let old = |dark: bool| {
            let mut m = ModeExtension::default_for(dark);
            if let Some(shadow) = &w.shadow {
                m.shadow = shadow.clone();
            }
            match &w.desktop_bg {
                Some(Some(c)) if *c == SLATE => {}
                Some(chosen) => m.desktop_bg = *chosen,
                None => {}
            }
            m
        };
        Extension {
            dark: w.dark.clone().unwrap_or_else(|| old(true)),
            light: w.light.clone().unwrap_or_else(|| old(false)),
            bar_menu_gap: w.bar_menu_gap,
            fonts: w.fonts,
        }
    }
}

/// What is persisted: the two choices, the mode, the extension, and any
/// imported builders by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub dark: String,
    pub light: String,
    pub prefer_dark: bool,
    #[serde(default)]
    pub ext: Extension,
    /// Imported `ThemeBuilder` documents, verbatim.
    #[serde(default)]
    pub imported: BTreeMap<String, String>,
    /// G6: the customisations over each mode's selected builder.
    #[serde(default)]
    pub custom_dark: BuilderPatch,
    #[serde(default)]
    pub custom_light: BuilderPatch,
}

impl Default for State {
    fn default() -> Self {
        Self {
            dark: CAMELLIA_DARK.into(),
            light: CAMELLIA_LIGHT.into(),
            prefer_dark: true,
            ext: Extension::default(),
            imported: BTreeMap::new(),
            custom_dark: BuilderPatch::default(),
            custom_light: BuilderPatch::default(),
        }
    }
}

/// Everything the window manager paints from. Mirrors the FIDL `Chrome`
/// table field for field; `main.rs` converts.
#[derive(Clone, Debug, PartialEq)]
pub struct Chrome {
    pub is_dark: bool,
    pub accent: Color,
    pub ring_focused: Color,
    /// C11: the inactive window's hairline, the theme's divider colour.
    pub ring_muted: Color,
    pub ring_width: u32,
    /// C11: unfocused title text and control glyphs -- libcosmic's own
    /// unfocused-header rule, held apart from the (fainter) hairline.
    pub unfocused_text: Color,
    /// C11: the gap between header controls, the theme's `space_xxs`, so SSD
    /// controls sit where a libcosmic header's do.
    pub control_spacing: u32,
    pub header_bg: Color,
    pub header_on: Color,
    pub desktop_bg: Color,
    pub window_radius: u32,
    pub popup_radius: u32,
    pub gaps_outer: u32,
    pub gaps_inner: u32,
    pub shadow: Shadow,
    pub bar_menu_gap: i32,
    /// C8: `icon_button.hover`, alpha included.
    pub control_hover: Color,
    /// C8: `radius_xl[0]`.
    pub control_radius: u32,
    /// C20: the panel backdrop's calculated opacity -- the header colour's
    /// alpha behind the transparent panel at which its text reads at 4.5:1
    /// over the active mode's wallpaper strip (C14), or over the desktop
    /// colour with no wallpaper layer. What `panel.opacity: "auto"` means.
    pub panel_auto_opacity: f32,
}

/// libcosmic's own rule for a window's corner (`app/cosmic.rs:1821`):
/// `radius_s + 4` when `radius_s >= 4`, else `radius_s`. The `12` C2 read out
/// of libcosmic is `8 + 4`; a small `2` stays `2`.
pub fn window_radius(radius_s: f32) -> u32 {
    let r = if radius_s < 4.0 { radius_s } else { radius_s + 4.0 };
    r.round().max(0.0) as u32
}

/// libcosmic's `ColorExt::blend_alpha`: `fg` over `bg` at `alpha`, in sRGB.
fn blend(fg: cosmic_theme::palette::Srgba, bg: cosmic_theme::palette::Srgba, alpha: f32) -> Color {
    let mix = |f: f32, b: f32| (f - b).mul_add(alpha, b);
    Color { r: mix(fg.red, bg.red), g: mix(fg.green, bg.green), b: mix(fg.blue, bg.blue), a: 1.0 }
}

/// Derive the chrome table from a built theme.
pub fn chrome_from(theme: &Theme, ext: &Extension) -> Chrome {
    let background = theme.background(false);
    let accent = Color::from_srgba(theme.accent.base);
    Chrome {
        is_dark: theme.is_dark,
        // cosmic-comp's rule: the focused border wears `window_hint` when the
        // theme sets one, the accent otherwise.
        ring_focused: theme.window_hint.map(Color::from_srgb).unwrap_or(accent),
        // C11: the inactive window's 1 px hairline is the theme's divider
        // colour, macOS-faint. Until C11 it was the unfocused-title grey
        // below (C4's "one grey"), which a hairline that faint cannot also
        // be: the title must read at 3:1 (C10).
        ring_muted: Color::from_srgba(theme.bg_divider()),
        // **libcosmic's own rule for an unfocused header**
        // (`theme/style/iced.rs:553`): `background.component.on` blended at
        // alpha 0.5 over `background.base`. C2 §11 measured `#6e6e6e` for
        // everything unfocused; the design's first guess (`on_disabled`)
        // derived `#c0c0c0`, which is what reading the rule out of the source
        // rather than naming a field is for.
        unfocused_text: blend(background.component.on, background.base, 0.5),
        control_spacing: theme.spacing.space_xxs as u32,
        // `accent_text_color()`, which is the accent unless the theme sets a
        // text variant -- the header's focused-glyph rule, not `accent.base`
        // by assumption (they agree for cosmic-dark, where C2 measured).
        accent: Color::from_srgba(theme.accent_text_color()),
        ring_width: theme.active_hint,
        header_bg: Color::from_srgba(background.base),
        header_on: Color::from_srgba(background.on),
        desktop_bg: ext
            .mode(theme.is_dark)
            .desktop_bg
            .unwrap_or_else(|| Color::from_srgba(background.base)),
        window_radius: window_radius(theme.radius_s()[0]),
        popup_radius: theme.radius_m()[0].round().max(0.0) as u32,
        gaps_outer: theme.gaps.0,
        gaps_inner: theme.gaps.1,
        shadow: ext.mode(theme.is_dark).shadow.clone(),
        bar_menu_gap: ext.bar_menu_gap,
        // C8: what libcosmic's `Button::HeaderBar` paints on hover -- with a
        // transparent base the component's `hover` *is* the theme's
        // `button_hovered_overlay` (`derivation.rs:195`), a neutral step at
        // 20% alpha, so the colour carries its own opacity.
        control_hover: Color::from_srgba(theme.icon_button.hover),
        control_radius: theme.radius_xl()[0].round().max(0.0) as u32,
        // `Themes::chrome` fills it from the wallpaper strip.
        panel_auto_opacity: 0.0,
    }
}

/// C20: the panel backdrop alpha `chrome`'s header colour needs behind
/// `chrome`'s text over `strip` (WCAG luminance, darkest to brightest), or
/// over the desktop colour when there is no wallpaper strip.
pub fn panel_auto_opacity(chrome: &Chrome, strip: Option<(f32, f32)>) -> f32 {
    let lum = |c: &Color| camellia_wallpapers::luminance(c.r, c.g, c.b);
    let strip = strip.unwrap_or_else(|| {
        let d = lum(&chrome.desktop_bg);
        (d, d)
    });
    camellia_wallpapers::needed_alpha(
        lum(&chrome.header_on),
        lum(&chrome.header_bg),
        strip,
        camellia_wallpapers::PANEL_MIN_CONTRAST,
    )
}

/// Why a builder could not be found or used.
#[derive(Debug, PartialEq, Eq)]
pub enum ThemeError {
    NotFound,
    WrongMode,
    Invalid(String),
    Reserved,
}

/// The catalogue plus the state: the whole provider-side theme model.
#[derive(Clone, Debug)]
pub struct Themes {
    state: State,
    generation: u64,
    /// C16: each mode's calculated wallpaper hint (dark, light), set from
    /// the configuration by the provider; derived, so never persisted.
    wallpaper_hints: (Option<Color>, Option<Color>),
    /// C20: each mode's wallpaper strip under the panel (dark, light), the
    /// luminance range C14 measured; derived, never persisted.
    panel_strips: (Option<(f32, f32)>, Option<(f32, f32)>),
}

impl Themes {
    pub fn new(state: State) -> Self {
        Self { state, generation: 1, wallpaper_hints: (None, None), panel_strips: (None, None) }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The provider publishes its own generation (U6: one per view, kept
    /// across account changes); this one is the model's own, for its tests.
    #[cfg(test)]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Every theme by name: the two libcosmic defaults, the bundled set, and
    /// whatever has been imported.
    pub fn list(&self) -> Vec<(String, bool)> {
        let mut out = vec![(COSMIC_DARK.to_string(), true), (COSMIC_LIGHT.to_string(), false)];
        for (name, _) in BUNDLED {
            if let Ok(b) = self.builder(name) {
                out.push((name.to_string(), b.palette.is_dark()));
            }
        }
        for (name, text) in &self.state.imported {
            if let Ok(b) = ron::from_str::<ThemeBuilder>(text) {
                out.push((name.clone(), b.palette.is_dark()));
            }
        }
        out
    }

    /// Resolve a name to its builder. Imports shadow nothing: a bundled name
    /// is reserved (`Import` refuses it), so the lookup order is not a
    /// precedence rule.
    pub fn builder(&self, name: &str) -> Result<ThemeBuilder, ThemeError> {
        match name {
            COSMIC_DARK => return Ok(ThemeBuilder::dark()),
            COSMIC_LIGHT => return Ok(ThemeBuilder::light()),
            _ => {}
        }
        let text = BUNDLED
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, t)| *t)
            .or_else(|| self.state.imported.get(name).map(String::as_str))
            .ok_or(ThemeError::NotFound)?;
        ron::from_str::<ThemeBuilder>(text).map_err(|e| ThemeError::Invalid(e.to_string()))
    }

    fn patch(&self, prefer_dark: bool) -> &BuilderPatch {
        if prefer_dark { &self.state.custom_dark } else { &self.state.custom_light }
    }

    fn patch_mut(&mut self, prefer_dark: bool) -> &mut BuilderPatch {
        if prefer_dark { &mut self.state.custom_dark } else { &mut self.state.custom_light }
    }

    /// G6: the **effective** builder for a mode -- the selected one with the
    /// mode's customisations applied. A selection that no longer resolves (an
    /// import removed from the store by hand) falls back to the libcosmic
    /// default for the mode, so the desktop always has a theme.
    pub fn effective_builder(&self, prefer_dark: bool) -> (String, ThemeBuilder) {
        let name = if prefer_dark { &self.state.dark } else { &self.state.light };
        let (name, mut b) = match self.builder(name) {
            Ok(b) => (name.to_string(), b),
            Err(_) => {
                let fallback = if prefer_dark { COSMIC_DARK } else { COSMIC_LIGHT };
                (fallback.to_string(), self.builder(fallback).expect("libcosmic defaults build"))
            }
        };
        self.patch(prefer_dark).apply(&mut b);
        (name, b)
    }

    /// The active theme, built.
    pub fn active(&self) -> (String, Theme) {
        let dark = self.state.prefer_dark;
        let (name, mut b) = self.effective_builder(dark);
        let theme = b.clone().build();
        // C16: the wallpaper hint, applied to the three container bases and
        // built again so everything derived from them follows.
        let k = self.hint_strength_now(dark);
        let Some(hint) = self.hint_colour(dark).filter(|_| k > 0.0) else {
            return (name, self.with_text(theme, dark));
        };
        b.bg_color = Some(tint(theme.background(false).base, hint, k));
        b.primary_container_bg = Some(tint(theme.primary(false).base, hint, k));
        b.secondary_container_bg = Some(tint(theme.secondary(false).base, hint, k));
        (name, self.with_text(b.build(), dark))
    }

    /// C18: the mode's text alpha applied to a built theme -- each container's
    /// `on` becomes black (light) or white (dark) at that alpha over its base.
    ///
    /// cosmic-theme keeps the fields crate-private, and a `ron::Value` cannot
    /// carry the theme's unit enums back (`BlurStrength`), so this edits the
    /// theme's own RON text -- the exact form the provider serves clients,
    /// which round-trips. A container serialises as
    /// `,background:(base:"#rrggbbaa",component:(..),divider:"#..",on:"#.."`,
    /// and a component holds no parentheses, so its `on` is unambiguous. A
    /// theme that does not match is returned unchanged.
    fn with_text(&self, theme: Theme, dark: bool) -> Theme {
        let Some(alpha) = self.state.ext.mode(dark).text else { return theme };
        let alpha = alpha.clamp(0.0, 1.0);
        let ink = if theme.is_dark { 1.0 } else { 0.0 };
        let Ok(mut text) = ron::to_string(&theme) else { return theme };
        for container in ["background", "primary", "secondary"] {
            let head = format!(",{container}:(base:\"#");
            let Some(start) = text.find(&head) else { return theme };
            let base_at = start + head.len();
            let Some(base) = text.get(base_at..base_at + 6) else { return theme };
            let ch = |i: usize| u8::from_str_radix(&base[i..i + 2], 16).ok();
            let (Some(r), Some(g), Some(b)) = (ch(0), ch(2), ch(4)) else { return theme };
            // Past the component block to this container's own `on`.
            let Some(comp) = text[base_at..].find(",component:(").map(|i| base_at + i) else {
                return theme;
            };
            let Some(close) = text[comp..].find(')').map(|i| comp + i) else { return theme };
            let Some(on) = text[close..].find(",on:\"#").map(|i| close + i + ",on:\"#".len())
            else {
                return theme;
            };
            let mix =
                |c: u8| ((ink * alpha + c as f32 / 255.0 * (1.0 - alpha)) * 255.0).round() as u8;
            let value = format!("{:02X}{:02X}{:02X}FF", mix(r), mix(g), mix(b));
            if text.get(on..on + 8).is_none() {
                return theme;
            }
            text.replace_range(on..on + 8, &value);
        }
        ron::from_str::<Theme>(&text).unwrap_or(theme)
    }

    /// C16: the hint colour a mode applies -- the override, else the
    /// wallpaper's -- or `None` when it is off or there is none.
    pub fn hint_colour(&self, dark: bool) -> Option<Color> {
        let h = &self.state.ext.mode(dark).hint;
        if !h.enabled {
            return None;
        }
        h.colour.or(if dark { self.wallpaper_hints.0 } else { self.wallpaper_hints.1 })
    }

    /// C16: the strength a mode applies.
    pub fn hint_strength_now(&self, dark: bool) -> f32 {
        self.state
            .ext
            .mode(dark)
            .hint
            .strength
            .unwrap_or_else(|| hint_strength(dark))
            .clamp(0.0, MAX_HINT_STRENGTH)
    }

    /// C16: a mode's hint settings and its wallpaper's calculated hint.
    pub fn hint(&self, dark: bool) -> (&Hint, Option<Color>) {
        let calculated = if dark { self.wallpaper_hints.0 } else { self.wallpaper_hints.1 };
        (&self.state.ext.mode(dark).hint, calculated)
    }

    /// C16: the wallpapers' calculated hints changed (a configuration change);
    /// `true`, and a new generation, if they did.
    pub fn set_wallpaper_hints(&mut self, dark: Option<Color>, light: Option<Color>) -> bool {
        if self.wallpaper_hints == (dark, light) {
            return false;
        }
        self.wallpaper_hints = (dark, light);
        self.bump();
        true
    }

    /// C20: the wallpapers' panel strips changed; `true`, and a new
    /// generation, if they did.
    pub fn set_panel_strips(
        &mut self,
        dark: Option<(f32, f32)>,
        light: Option<(f32, f32)>,
    ) -> bool {
        if self.panel_strips == (dark, light) {
            return false;
        }
        self.panel_strips = (dark, light);
        self.bump();
        true
    }

    /// C16: one mode's hint settings.
    pub fn set_hint(&mut self, prefer_dark: bool, hint: Hint) {
        self.state.ext.mode_mut(prefer_dark).hint = hint;
        self.bump();
    }

    /// G6: whether the active mode is customised.
    pub fn customized(&self) -> bool {
        !self.patch(self.state.prefer_dark).is_empty()
    }

    /// G6: merge a patch fragment over the mode's customisations. Refused
    /// (and nothing changes) if it does not parse; every field it names is
    /// typed, so a fragment that parses builds.
    pub fn customize(&mut self, prefer_dark: bool, fragment: &str) -> Result<(), ThemeError> {
        let over: BuilderPatch =
            ron::from_str(fragment).map_err(|e| ThemeError::Invalid(e.to_string()))?;
        self.patch_mut(prefer_dark).overlay(&over);
        self.bump();
        Ok(())
    }

    /// G6: back to the mode's selected builder as shipped.
    pub fn reset_customizations(&mut self, prefer_dark: bool) {
        *self.patch_mut(prefer_dark) = BuilderPatch::default();
        self.bump();
    }

    pub fn chrome(&self) -> Chrome {
        let (_, theme) = self.active();
        let mut chrome = chrome_from(&theme, &self.state.ext);
        let strip = if chrome.is_dark { self.panel_strips.0 } else { self.panel_strips.1 };
        chrome.panel_auto_opacity = panel_auto_opacity(&chrome, strip);
        chrome
    }

    fn bump(&mut self) {
        self.generation += 1;
    }

    pub fn select_dark(&mut self, name: &str) -> Result<(), ThemeError> {
        let b = self.builder(name)?;
        if !b.palette.is_dark() {
            return Err(ThemeError::WrongMode);
        }
        // Selecting a theme is choosing it as shipped: the previous theme's
        // customisations do not carry over (cosmic-settings' behaviour).
        if self.state.dark != name {
            self.state.custom_dark = BuilderPatch::default();
        }
        self.state.dark = name.to_string();
        self.bump();
        Ok(())
    }

    pub fn select_light(&mut self, name: &str) -> Result<(), ThemeError> {
        let b = self.builder(name)?;
        if b.palette.is_dark() {
            return Err(ThemeError::WrongMode);
        }
        if self.state.light != name {
            self.state.custom_light = BuilderPatch::default();
        }
        self.state.light = name.to_string();
        self.bump();
        Ok(())
    }

    pub fn set_mode(&mut self, prefer_dark: bool) {
        self.state.prefer_dark = prefer_dark;
        self.bump();
    }

    /// C13: one mode's shadow.
    pub fn set_shadow(&mut self, prefer_dark: bool, shadow: Shadow) {
        self.state.ext.mode_mut(prefer_dark).shadow = shadow;
        self.bump();
    }

    pub fn set_bar_menu_gap(&mut self, gap: i32) {
        self.state.ext.bar_menu_gap = gap;
        self.bump();
    }

    /// C13: one mode's desktop colour; `None` follows the theme.
    pub fn set_desktop_bg(&mut self, prefer_dark: bool, color: Option<Color>) {
        self.state.ext.mode_mut(prefer_dark).desktop_bg = color;
        self.bump();
    }

    /// K4c: replace all three font settings.
    pub fn set_fonts(&mut self, fonts: Fonts) {
        self.state.ext.fonts = fonts;
        self.bump();
    }

    pub fn fonts(&self) -> &Fonts {
        &self.state.ext.fonts
    }

    /// Import a builder document under `name`, validated by building it.
    pub fn import(&mut self, name: &str, text: &str) -> Result<(), ThemeError> {
        if name == COSMIC_DARK || name == COSMIC_LIGHT || BUNDLED.iter().any(|(n, _)| *n == name) {
            return Err(ThemeError::Reserved);
        }
        let builder: ThemeBuilder =
            ron::from_str(text).map_err(|e| ThemeError::Invalid(e.to_string()))?;
        let _ = builder.build();
        self.state.imported.insert(name.to_string(), text.to_string());
        self.bump();
        Ok(())
    }

    /// The persisted form.
    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(&self.state, ron::ser::PrettyConfig::default())
            .expect("state serialises")
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str::<State>(text).map(Self::new).map_err(|e| e.to_string())
    }
}

/// The derived theme as RON text, for the VMO.
pub fn theme_ron(theme: &Theme) -> String {
    ron::ser::to_string_pretty(theme, ron::ser::PrettyConfig::default()).expect("Theme serialises")
}

/// G6: the effective builder on the wire, in the same form a theme file uses.
pub fn builder_ron(builder: &ThemeBuilder) -> String {
    ron::ser::to_string_pretty(builder, ron::ser::PrettyConfig::default())
        .expect("ThemeBuilder serialises")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// C16: the tint keeps OKLab lightness and moves the hue by `k`.
    #[test]
    fn the_hint_tint_keeps_lightness_and_moves_the_hue() {
        let surface = cosmic_theme::palette::Srgba::new(0.1176471, 0.1176471, 0.1176471, 1.0);
        let blue = Color { r: 0.47, g: 0.68, b: 0.9, a: 1.0 };
        let t = tint(surface, blue, 0.075);
        let [l0, a0, b0] = to_oklab(surface.red, surface.green, surface.blue);
        let [l1, a1, b1] = to_oklab(t.red, t.green, t.blue);
        let [_, ha, hb] = to_oklab(blue.r, blue.g, blue.b);
        assert!((l1 - l0).abs() < 2e-3, "lightness kept: {l0} -> {l1}");
        assert!((a1 - (a0 + 0.075 * ha)).abs() < 2e-3 && (b1 - (b0 + 0.075 * hb)).abs() < 2e-3);
        assert!(t.blue > t.red, "toward blue: {t:?}");
        let same = tint(surface, blue, 0.0);
        assert!((same.red - surface.red).abs() < 1e-5 && (same.blue - surface.blue).abs() < 1e-5);
    }

    /// C16: a hint only with a wallpaper layer, and from the mode's name.
    #[test]
    fn wallpaper_hints_come_from_the_configured_wallpapers() {
        let layer = r#"(shell_surface: [(url: "x", anchor: "fill", layer: "background")],
            background: (wallpaper_dark: "drool-light", wallpaper_light: "nope"))"#;
        let (dark, light) = wallpaper_hints(layer);
        assert_eq!(dark.map(|c| c.hex()).as_deref(), Some("#78aee7"), "Drool's measured hint");
        assert_eq!(light, None, "an unknown name has none");
        let no_layer = r#"(shell_surface: [], background: (wallpaper_dark: "drool-light"))"#;
        assert_eq!(wallpaper_hints(no_layer), (None, None), "no wallpaper shown, no hint");
        assert_eq!(wallpaper_hints("((("), (None, None));
        // The packaged defaults: Curvy, with its layer.
        let (d, l) = wallpaper_hints(include_str!("../data/defaults.ron"));
        assert!(d.is_some() && l.is_some());
    }

    /// C16: the hint tints the derived surfaces, follows the toggle and the
    /// override, and a new hint is a new generation.
    #[test]
    fn the_hint_tints_the_theme_and_follows_its_settings() {
        let mut t = Themes::new(State::default());
        let plain = t.chrome().header_bg;
        let blue = Color { r: 0.47, g: 0.68, b: 0.9, a: 1.0 };
        let before = t.generation();
        assert!(t.set_wallpaper_hints(Some(blue), None));
        assert!(t.generation() > before);
        assert!(!t.set_wallpaper_hints(Some(blue), None), "unchanged is no new generation");
        let hinted = t.chrome().header_bg;
        assert_ne!(hinted, plain);
        assert!(hinted.b > hinted.r, "a blue cast: {}", hinted.hex());
        // Off: back to the plain surface.
        t.set_hint(true, Hint { enabled: false, ..Hint::default() });
        assert_eq!(t.chrome().header_bg, plain);
        // An override wins over the wallpaper's.
        let red = Color { r: 0.9, g: 0.2, b: 0.2, a: 1.0 };
        t.set_hint(true, Hint { colour: Some(red), ..Hint::default() });
        let c = t.chrome().header_bg;
        assert!(c.r > c.b, "the override's cast: {}", c.hex());
        // Strength 0 is no cast; the light mode has no hint of its own here.
        t.set_hint(true, Hint { strength: Some(0.0), ..Hint::default() });
        assert_eq!(t.chrome().header_bg, plain);
        t.set_mode(false);
        let light_plain =
            Themes::new(State { prefer_dark: false, ..State::default() }).chrome().header_bg;
        assert_eq!(t.chrome().header_bg, light_plain);
    }

    #[test]
    fn a_pre_c16_mode_extension_loads_with_the_default_hint() {
        let mut e = Extension::default();
        e.dark.hint.enabled = false;
        let text = ron::to_string(&e).unwrap();
        let old = text.replace(",hint:(enabled:false,strength:None,colour:None)", "");
        assert_ne!(old, text, "the field was there to remove: {text}");
        let back: Extension = ron::from_str(&old).unwrap();
        assert_eq!(back.dark.hint, Hint::default());
        assert_eq!(hint_strength(true), 0.03);
        assert_eq!(hint_strength(false), 0.03);
    }

    /// C18: light-mode text is 90% black over each container (macOS's
    /// `labelColor`); dark-mode text is cosmic-theme's own.
    #[test]
    fn light_text_is_ninety_percent_black_and_dark_text_is_derived() {
        let mut t = Themes::new(State::default());
        assert_eq!(t.chrome().header_on.hex(), "#eeeeee", "dark: cosmic-theme's derivation");
        t.set_mode(false);
        let (_, theme) = t.active();
        assert_eq!(t.chrome().header_on.hex(), "#1a1a1a", "0.9 black over #ffffff");
        let primary = Color::from_srgba(theme.primary(false).on);
        assert_eq!(primary.hex(), "#181818", "0.9 black over #ececec");
        // The rest of the theme survives the edit.
        assert_eq!(t.chrome().header_bg.hex(), "#ffffff");
        assert_eq!(t.chrome().ring_focused.hex(), "#08906c");
        assert_eq!(t.chrome().window_radius, 10);
    }

    #[test]
    fn the_bundled_themes_build() {
        let t = Themes::new(State::default());
        for (name, _) in BUNDLED {
            let b = t.builder(name).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            let _ = b.build();
        }
        // The Camellia pair and libcosmic's pair, nothing else (2026-10-25).
        let names: Vec<String> = t.list().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, [COSMIC_DARK, COSMIC_LIGHT, CAMELLIA_DARK, CAMELLIA_LIGHT]);
    }

    /// G5: the defaults are Camellia's pair, one per mode (C11's values).
    #[test]
    fn the_defaults_are_the_camellia_pair() {
        let mut t = Themes::new(State::default());
        assert_eq!(t.active().0, CAMELLIA_DARK);
        let c = t.chrome();
        assert!(c.is_dark);
        // C11: macOS-sized corners, pill controls; C19: a 2 px ring.
        assert_eq!(c.window_radius, 10, "radius_s 6 + 4: windows match popups");
        assert_eq!(c.popup_radius, 10, "radius_m 10");
        assert_eq!(c.control_radius, 160, "fully rounded controls");
        assert_eq!(c.ring_width, 2);
        assert_eq!((c.gaps_outer, c.gaps_inner), (0, 8));
        assert_eq!(c.ring_focused, c.accent, "no window_hint");
        assert_eq!(c.accent.hex(), "#4fbf97", "Curvy's pastel green");
        assert_eq!(c.header_bg.hex(), "#1e1e1e", "macOS's untinted window");
        t.set_mode(false);
        assert_eq!(t.active().0, CAMELLIA_LIGHT);
        let c = t.chrome();
        assert!(!c.is_dark);
        assert_eq!(c.window_radius, 10);
        assert_eq!(c.popup_radius, 10);
        assert_eq!(c.ring_width, 2);
        assert_eq!(c.ring_focused.hex(), "#08906c", "Curvy's bold green");
        assert_eq!(c.header_bg.hex(), "#ffffff", "light untinted window");
        // Near-black text: a colourless tint, as dark as libcosmic's
        // 70-steps-below-the-surface rule allows.
        let on = c.header_on.hex();
        let v = u8::from_str_radix(&on[1..3], 16).unwrap();
        assert!(v < 0x30 && on[1..3] == on[3..5] && on[3..5] == on[5..7], "light text {on}");
        // The two are on the right sides of the mode split.
        assert_eq!(t.select_dark(CAMELLIA_LIGHT), Err(ThemeError::WrongMode));
        assert_eq!(t.select_light(CAMELLIA_DARK), Err(ThemeError::WrongMode));
        // And they are reserved names, like every bundled theme.
        assert_eq!(t.import(CAMELLIA_DARK, BUNDLED[0].1), Err(ThemeError::Reserved));
    }

    /// G6: a customisation names one field, keeps the rest, accumulates,
    /// round-trips through the persisted state, and is cleared by selecting
    /// another theme for that mode.
    #[test]
    fn a_customisation_overlays_the_selected_builder() {
        let mut t = Themes::new(State::default());
        let before = t.effective_builder(true).1;
        t.customize(true, "(accent: Some((red: 1.0, green: 0.0, blue: 0.0)))").unwrap();
        let after = t.effective_builder(true).1;
        assert_eq!(after.accent.map(|c| c.red), Some(1.0));
        assert_eq!(after.bg_color, before.bg_color, "an unnamed field is untouched");
        assert!(t.customized());
        // The accent shows in the derived theme too: the ring wears
        // `accent.base` (no window hint here); `Chrome.accent` is the
        // *text* variant, which the derivation lightens for contrast on a
        // dark theme, so it is deliberately not asserted equal.
        assert_eq!(t.chrome().ring_focused.hex(), "#ff0000");
        // A second fragment accumulates rather than replacing.
        t.customize(true, "(active_hint: 9)").unwrap();
        let both = t.effective_builder(true).1;
        assert_eq!(both.accent.map(|c| c.red), Some(1.0));
        assert_eq!(both.active_hint, 9);
        // `None` clears back to the builder's own value; absent keeps.
        t.customize(true, "(accent: None)").unwrap();
        assert_eq!(t.effective_builder(true).1.accent, None);
        assert_eq!(t.effective_builder(true).1.active_hint, 9);
        // The light mode is a separate patch.
        assert!(t.state().custom_light.is_empty());
        // Persisted and back.
        let text = t.to_ron();
        let back: State = ron::from_str(&text).unwrap();
        assert_eq!(back.custom_dark, t.state().custom_dark);
        // Selecting another dark theme clears it; re-selecting the same does not.
        t.customize(true, "(gaps: (0, 4))").unwrap();
        t.select_dark(CAMELLIA_DARK).unwrap();
        assert!(t.customized(), "re-selecting the same theme keeps the edits");
        t.select_dark(COSMIC_DARK).unwrap();
        assert!(!t.customized());
        // Garbage is refused and changes nothing.
        let generation = t.generation();
        assert!(matches!(t.customize(true, "(accent: 12)"), Err(ThemeError::Invalid(_))));
        assert_eq!(t.generation(), generation);
    }

    /// G6: cosmic-theme's own presets round-trip through a patch, which is
    /// how the settings app writes corner style and density.
    #[test]
    fn corner_style_and_density_presets_apply_through_a_patch() {
        use cosmic_theme::{CornerRadii, Density, Roundness, Spacing};
        let mut t = Themes::new(State::default());
        let radii: CornerRadii = Roundness::Square.into();
        let spacing: Spacing = Density::Compact.into();
        let patch = BuilderPatch {
            corner_radii: Some(radii),
            spacing: Some(spacing),
            ..Default::default()
        };
        let text = ron::ser::to_string(&patch).unwrap();
        t.customize(true, &text).unwrap();
        let b = t.effective_builder(true).1;
        assert_eq!(Roundness::from(b.corner_radii), Roundness::Square);
        assert_eq!(Density::from(b.spacing), Density::Compact);
        assert_eq!(t.chrome().window_radius, 2, "the WM's corner follows radius_s");
        t.reset_customizations(true);
        assert_eq!(t.chrome().window_radius, 10, "back to camellia-dark's");
    }

    #[test]
    fn the_window_radius_is_libcosmics_rule() {
        assert_eq!(window_radius(8.0), 12, "cosmic-dark: the 12 C2 read out of libcosmic");
        assert_eq!(window_radius(2.0), 2, "below 4 stays as it is");
        assert_eq!(window_radius(4.0), 8);
        assert_eq!(window_radius(0.0), 0);
    }

    #[test]
    fn cosmic_dark_derives_the_colours_c2_measured_off_a_csd_header() {
        // C2 §11 measured these off libcosmic's own header bar on device:
        // bg #1b1b1b = background.base, glyphs #63d0df = accent.base, title
        // #e7e7e7 = background.on. The derivation must land on them. Since
        // G5 the default is camellia-dark, so cosmic-dark is selected here.
        let mut t = Themes::new(State::default());
        t.select_dark(COSMIC_DARK).unwrap();
        let c = t.chrome();
        assert!(c.is_dark);
        assert_eq!(c.header_bg.hex(), "#1b1b1b");
        assert_eq!(c.accent.hex(), "#63d0df");
        assert_eq!(c.header_on.hex(), "#e7e7e7");
        assert_eq!(c.window_radius, 12);
        assert_eq!(c.popup_radius, 16);
        assert_eq!(c.ring_focused, c.accent, "no window_hint: the ring is the accent");
        // The unfocused grey: C2 §11 measured #6e6e6e off an unfocused CSD
        // header. C11 moved it to its own field; the muted ring is the
        // theme's divider, the inactive hairline.
        assert_eq!(c.unfocused_text.hex(), "#6e6e6e");
        assert_eq!(c.ring_muted.hex(), "#444444");
        // C8: the hover chip is translucent (the overlay's own alpha) and
        // libcosmic's icon buttons are pills.
        assert!((c.control_hover.a - 0.2).abs() < 1e-3, "a 20% overlay: {}", c.control_hover.a);
        assert_eq!(c.control_radius, 160);
    }

    /// cosmic-comp's rule: a theme's `window_hint` overrides the accent for
    /// the focused ring (a customisation here; no bundled theme sets one).
    #[test]
    fn a_window_hint_overrides_the_accent_for_the_ring() {
        let mut t = Themes::new(State::default());
        t.customize(true, "(window_hint: Some((red: 0.0, green: 0.0, blue: 0.0)))").unwrap();
        let c = t.chrome();
        assert_eq!(c.ring_focused.hex(), "#000000");
        assert_ne!(c.ring_focused, c.accent);
    }

    /// With no window hint the ring is the accent's *base* (cosmic-comp's
    /// border), while `accent` is `accent_text_color()`, which cosmic-theme
    /// darkens when the base is under 4:1 on the surface -- as camellia-light's
    /// bold green is. On camellia-dark the two coincide.
    #[test]
    fn a_light_ring_is_the_accent_base_and_its_text_is_darkened() {
        let mut t = Themes::new(State::default());
        assert_eq!(t.chrome().ring_focused, t.chrome().accent);
        t.set_mode(false);
        let c = t.chrome();
        assert_eq!(c.ring_focused.hex(), "#08906c");
        assert_ne!(c.ring_focused, c.accent, "light: accent text is darkened");
    }

    #[test]
    fn a_slot_refuses_the_wrong_mode() {
        let mut t = Themes::new(State::default());
        assert_eq!(t.select_dark(COSMIC_LIGHT), Err(ThemeError::WrongMode));
        assert_eq!(t.select_light(COSMIC_DARK), Err(ThemeError::WrongMode));
        assert_eq!(t.select_dark("nope"), Err(ThemeError::NotFound));
        assert_eq!(t.generation(), 1, "a refusal changes nothing");
    }

    #[test]
    fn mode_picks_the_slot_and_bumps_the_generation() {
        let mut t = Themes::new(State::default());
        t.select_light(COSMIC_LIGHT).unwrap();
        assert_eq!(t.active().0, CAMELLIA_DARK);
        t.set_mode(false);
        assert_eq!(t.active().0, COSMIC_LIGHT);
        assert_eq!(t.generation(), 3);
    }

    #[test]
    fn import_validates_by_building_and_reserves_bundled_names() {
        let mut t = Themes::new(State::default());
        assert!(matches!(t.import("broken", "(nope"), Err(ThemeError::Invalid(_))));
        assert_eq!(t.import(CAMELLIA_LIGHT, BUNDLED[0].1), Err(ThemeError::Reserved));
        assert_eq!(t.import(COSMIC_DARK, BUNDLED[0].1), Err(ThemeError::Reserved));
        // A dark builder, whichever slot it sits in.
        let dark = BUNDLED.iter().find(|(n, _)| *n == CAMELLIA_DARK).unwrap().1;
        t.import("mine", dark).unwrap();
        t.select_dark("mine").unwrap();
        assert_eq!(t.active().0, "mine");
    }

    #[test]
    fn fonts_round_trip_and_bump_the_generation() {
        let mut t = Themes::new(State::default());
        assert_eq!(t.fonts(), &Fonts::default(), "unset until K6 chooses");
        let before = t.generation();
        let fonts = Fonts {
            interface: Some(FontChoice { family: "Noto Sans".into(), weight: 400 }),
            monospace: None,
            starred: vec!["Noto Sans".into(), "Roboto".into()],
            hinting: !DEFAULT_HINTING,
        };
        t.set_fonts(fonts.clone());
        assert!(t.generation() > before);
        let back = Themes::from_ron(&t.to_ron()).unwrap();
        assert_eq!(back.fonts(), &fonts);
    }

    #[test]
    fn an_extension_from_before_k4c_loads_with_no_fonts() {
        let text = ron::to_string(&Extension::default()).unwrap();
        let field =
            format!(",fonts:(interface:None,monospace:None,starred:[],hinting:{DEFAULT_HINTING})");
        let field = field.as_str();
        assert!(text.contains(field), "{text}");
        let old = text.replace(field, "");
        let back: Extension = ron::from_str(&old).expect("a pre-K4c extension loads");
        assert_eq!(back.fonts, Fonts::default());
    }

    #[test]
    fn the_state_round_trips_through_text() {
        let mut t = Themes::new(State::default());
        t.select_dark(COSMIC_DARK).unwrap();
        t.set_bar_menu_gap(9);
        t.set_shadow(true, Shadow { margin: 30, ..Shadow::default() });
        let back = Themes::from_ron(&t.to_ron()).unwrap();
        assert_eq!(back.state(), t.state());
        assert_eq!(back.chrome().bar_menu_gap, 9);
        assert_eq!(back.chrome().shadow.margin, 30);
    }

    #[test]
    fn each_mode_has_its_own_desktop_and_follows_the_theme_on_request() {
        let mut t = Themes::new(State::default());
        assert_eq!(t.chrome().desktop_bg.hex(), "#161616", "C11: a neutral, below the header");
        assert_ne!(t.chrome().desktop_bg, t.chrome().header_bg);
        t.set_mode(false);
        assert_eq!(t.chrome().desktop_bg.hex(), "#c8c6c3", "C13: light mode's own default");
        t.set_desktop_bg(false, None);
        assert_eq!(t.chrome().desktop_bg, t.chrome().header_bg, "None follows background.base");
        t.set_desktop_bg(false, Some(Color { r: 0.0, g: 0.0, b: 1.0, a: 1.0 }));
        assert_eq!(t.chrome().desktop_bg.hex(), "#0000ff");
        t.set_mode(true);
        assert_eq!(t.chrome().desktop_bg.hex(), "#161616", "the light edit left dark alone");
    }

    #[test]
    fn each_mode_has_its_own_shadow() {
        let mut t = Themes::new(State::default());
        let dark = t.chrome().shadow;
        t.set_shadow(false, Shadow { margin: 40, opacity_focused: 0.3, ..Shadow::default() });
        assert_eq!(t.chrome().shadow, dark, "dark is active and untouched");
        t.set_mode(false);
        assert_eq!((t.chrome().shadow.margin, t.chrome().shadow.opacity_focused), (40, 0.3));
    }

    #[test]
    fn the_extension_defaults_are_the_retired_toml_values_per_mode() {
        let e = Extension::default();
        assert_eq!(e.bar_menu_gap, 6);
        assert_eq!(e.dark.desktop_bg.map(|c| c.hex()).as_deref(), Some("#161616"));
        assert_eq!(e.light.desktop_bg.map(|c| c.hex()).as_deref(), Some("#c8c6c3"));
        // C18: deep, wide shadows; the focused window lifts.
        for half in [&e.dark, &e.light] {
            assert_eq!((half.shadow.margin, half.shadow.offset_y), (40, 12));
        }
        // C19: 0.80 / 0.55 in both modes.
        for half in [&e.dark, &e.light] {
            assert_eq!((half.shadow.opacity_focused, half.shadow.opacity_unfocused), (0.80, 0.55));
        }
        assert_eq!((e.dark.text, e.light.text), (None, Some(0.90)));
    }

    /// C13: a pre-C13 store's global extension. The slate it serialised by
    /// default leaves light mode its own default; a chosen colour, `None`
    /// and the shadow reach both halves.
    #[test]
    fn a_pre_c13_extension_migrates_to_both_halves() {
        let old = |desktop: &str| {
            format!(
                "(shadow: (margin: 30, offset_y: 2, opacity_focused: 0.5, opacity_unfocused: 0.4, \
                 color: (r: 0.0, g: 0.0, b: 0.0, a: 1.0)), bar_menu_gap: 9{desktop})"
            )
        };
        let slate = ", desktop_bg: Some((r: 0.05098039, g: 0.0627451, b: 0.06666667, a: 1.0))";
        let e: Extension = ron::from_str(&old(slate)).expect("a pre-C13 extension loads");
        // The slate was never chosen, so each mode takes today's default.
        assert_eq!(e.dark.desktop_bg.map(|c| c.hex()).as_deref(), Some("#161616"));
        assert_eq!(e.light.desktop_bg.map(|c| c.hex()).as_deref(), Some("#c8c6c3"));
        assert_eq!((e.dark.shadow.margin, e.light.shadow.margin), (30, 30));
        assert_eq!(e.bar_menu_gap, 9);

        let grey = ", desktop_bg: Some((r: 0.5, g: 0.5, b: 0.5, a: 1.0))";
        let e: Extension = ron::from_str(&old(grey)).unwrap();
        assert_eq!(e.dark.desktop_bg, e.light.desktop_bg, "a chosen colour holds for both");
        assert_eq!(e.light.desktop_bg.map(|c| c.hex()).as_deref(), Some("#808080"));

        let e: Extension = ron::from_str(&old(", desktop_bg: None")).unwrap();
        assert_eq!((e.dark.desktop_bg, e.light.desktop_bg), (None, None), "follow the theme, both");

        // No desktop key at all was the slate too.
        let e: Extension = ron::from_str(&old("")).unwrap();
        assert_eq!(e.light.desktop_bg.map(|c| c.hex()).as_deref(), Some("#c8c6c3"));
    }

    #[test]
    fn a_c13_extension_round_trips_and_ignores_stale_global_keys() {
        let mut e = Extension::default();
        e.light.desktop_bg = None;
        e.dark.shadow.margin = 12;
        let back: Extension = ron::from_str(&ron::to_string(&e).unwrap()).unwrap();
        assert_eq!(back, e);
        // The halves win over a stale global key beside them.
        let text = ron::to_string(&e).unwrap().replacen("(", "(shadow: (margin: 99, offset_y: 0, \
            opacity_focused: 1.0, opacity_unfocused: 1.0, color: (r: 0.0, g: 0.0, b: 0.0, a: 1.0)), ", 1);
        let back: Extension = ron::from_str(&text).unwrap();
        assert_eq!(back.dark.shadow.margin, 12);
    }

    #[test]
    fn the_derived_theme_serialises_and_reads_back() {
        let t = Themes::new(State::default());
        let (_, theme) = t.active();
        let text = theme_ron(&theme);
        let back: Theme = ron::from_str(&text).expect("a libcosmic client reads it back");
        assert_eq!(back.is_dark, theme.is_dark);
        assert_eq!(back.corner_radii.radius_m, theme.corner_radii.radius_m);
    }
}
