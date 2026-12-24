// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The wallpaper set's reader (K3) and the wallpaper layer's placement
//! arithmetic (G5). Pure: no Fuchsia, no I/O beyond the caller's `read_to_string`.
//!
//! Two consumers share it so a wallpaper means the same thing on both sides
//! of the configuration: `camellia_bg` resolves `background.wallpaper` to a
//! file and places it; the Settings application lists the same index and
//! shows the same thumbnails. Neither hard-codes a filename.
//!
//! Design: [documentation/g5_k3_wallpaper.md](../../documentation/g5_k3_wallpaper.md).

use serde::Deserialize;

/// Where the asset package is mounted in a consumer's namespace.
pub const WALLPAPERS_DIR: &str = "/wallpapers";
/// The index file inside it.
pub const INDEX_FILE: &str = "index.ron";
/// The thumbnail directory inside it; each thumbnail is `<file stem>.jpg`.
pub const THUMBS_DIR: &str = "thumbs";

/// The bundled index, compiled in for readers that cannot or need not read
/// the routed directory (C14: the window manager, which never reads a
/// wallpaper file).
pub const INDEX: &str = include_str!("../wallpapers/index.ron");

/// One bundled wallpaper, as `index.ron` lists it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Entry {
    /// What the configuration refers to (`background.wallpaper`).
    pub name: String,
    /// The original, relative to the wallpapers directory.
    pub file: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub credit: String,
    /// K9: `"dark"` or `"light"` for a wallpaper made for one mode; empty
    /// for one that suits both. Decides which chooser lists it.
    #[serde(default)]
    pub variant: String,
    /// K9: the `name` of the other mode's version of the same wallpaper, or
    /// empty. Choosing one selects its sibling for the other mode.
    #[serde(default)]
    pub pair: String,
    /// C16: the wallpaper's hint colour, `#rrggbb` -- the chroma-weighted
    /// mean in OKLab of the image cropped to 16:9 and reduced to 96x54, so a
    /// mostly black wallpaper still yields the colour of what is in it.
    /// Measured by `camellia_bg`'s decode test, which fails if this
    /// disagrees; empty for none.
    #[serde(default)]
    pub hint: String,
}

impl Entry {
    /// C16: the hint as sRGB bytes, if the entry has a well-formed one.
    pub fn hint_rgb(&self) -> Option<(u8, u8, u8)> {
        let h = self.hint.strip_prefix('#')?;
        if h.len() != 6 {
            return None;
        }
        let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some((c(0)?, c(2)?, c(4)?))
    }

    /// Path of the original inside `dir`.
    pub fn path(&self, dir: &str) -> String {
        format!("{dir}/{}", self.file)
    }

    /// K9: whether the chooser for a mode lists this wallpaper. An unknown
    /// variant is treated as "both" rather than hidden (the shipped index
    /// is held to the two spellings by a test).
    pub fn suits(&self, dark: bool) -> bool {
        match self.variant.as_str() {
            "dark" => dark,
            "light" => !dark,
            _ => true,
        }
    }

    /// Path of the thumbnail inside `dir`: `thumbs/<stem>.jpg`, whatever the
    /// original's format (the generator always writes JPEG thumbnails).
    pub fn thumb_path(&self, dir: &str) -> String {
        let stem = self.file.rsplit_once('.').map(|(s, _)| s).unwrap_or(&self.file);
        format!("{dir}/{THUMBS_DIR}/{stem}.jpg")
    }
}

/// Parse `index.ron`. A document that does not parse yields an empty index --
/// a wallpaper layer with nothing to show beats one that refuses to start --
/// and the caller logs the error it is handed.
pub fn parse_index(text: &str) -> Result<Vec<Entry>, ron::error::SpannedError> {
    let entries: Vec<Entry> = ron::from_str(text)?;
    Ok(entries.into_iter().filter(|e| !e.name.is_empty() && !e.file.is_empty()).collect())
}

/// Look a configured name up.
pub fn find<'a>(index: &'a [Entry], name: &str) -> Option<&'a Entry> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    index.iter().find(|e| e.name == name)
}

/// K9: the other-mode sibling of `entry`, if it names one that exists and
/// suits the other mode.
pub fn sibling<'a>(index: &'a [Entry], entry: &Entry, dark: bool) -> Option<&'a Entry> {
    if entry.pair.is_empty() {
        return None;
    }
    find(index, &entry.pair).filter(|s| s.suits(!dark))
}

/// One card in the unified GNOME-style wallpaper grid: either a light/dark
/// pair (represented by a pre-rendered vertical-split thumbnail, light on the
/// left and dark on the right) or a single wallpaper.
#[derive(Clone, Debug, PartialEq)]
pub enum WallpaperChoice<'a> {
    Paired { dark: &'a Entry, light: &'a Entry },
    Single(&'a Entry),
}

impl<'a> WallpaperChoice<'a> {
    pub fn title(&self) -> &'a str {
        match self {
            WallpaperChoice::Paired { dark, .. } => &dark.title,
            WallpaperChoice::Single(e) => &e.title,
        }
    }

    pub fn credit(&self) -> &'a str {
        match self {
            WallpaperChoice::Paired { dark, .. } => &dark.credit,
            WallpaperChoice::Single(e) => &e.credit,
        }
    }

    /// Path of the card's thumbnail inside `dir`.
    pub fn thumb_path(&self, dir: &str) -> String {
        match self {
            WallpaperChoice::Paired { dark, .. } => {
                format!("{dir}/{THUMBS_DIR}/pair-{}.jpg", dark.name)
            }
            WallpaperChoice::Single(e) => e.thumb_path(dir),
        }
    }

    /// Whether this choice corresponds to the currently active selection.
    pub fn is_selected(&self, dark_sel: &str, light_sel: &str, active_is_dark: bool) -> bool {
        match self {
            WallpaperChoice::Paired { dark, light } => {
                if active_is_dark {
                    dark_sel == dark.name
                } else {
                    light_sel == light.name
                }
            }
            WallpaperChoice::Single(e) => {
                let current = if active_is_dark { dark_sel } else { light_sel };
                current == e.name
            }
        }
    }
}

/// Group `index` into unified wallpaper choices in index order: mutual
/// dark/light pairs collapse into one [`WallpaperChoice::Paired`] card, while
/// unpaired entries stay [`WallpaperChoice::Single`].
pub fn grouped(index: &[Entry]) -> Vec<WallpaperChoice<'_>> {
    let mut seen: Vec<&str> = Vec::with_capacity(index.len());
    let mut out = Vec::new();
    for entry in index {
        if seen.contains(&entry.name.as_str()) {
            continue;
        }
        if !entry.pair.is_empty() && !entry.variant.is_empty() {
            let is_dark = entry.variant == "dark";
            if let Some(other) = sibling(index, entry, is_dark) {
                seen.push(entry.name.as_str());
                seen.push(other.name.as_str());
                let (dark, light) = if is_dark { (entry, other) } else { (other, entry) };
                out.push(WallpaperChoice::Paired { dark, light });
                continue;
            }
        }
        seen.push(entry.name.as_str());
        out.push(WallpaperChoice::Single(entry));
    }
    out
}

// --- the configuration section --------------------------------------------

/// How the image meets the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Scaling {
    /// Cover the whole view, cropping whichever axis is too long. The
    /// default, and cosmic-bg's.
    #[default]
    Zoom,
    /// Show the whole image, centred; the bars either side are not painted,
    /// so they are the desktop colour.
    Fit,
    /// Map the whole image onto the whole view regardless of aspect.
    Stretch,
}

impl Scaling {
    /// The configuration's spellings. Unknown values fall back to `Zoom`,
    /// which is also what an absent key means.
    pub fn parse(value: &str) -> Option<Scaling> {
        match value.trim().to_ascii_lowercase().as_str() {
            "zoom" => Some(Scaling::Zoom),
            "fit" => Some(Scaling::Fit),
            "stretch" => Some(Scaling::Stretch),
            _ => None,
        }
    }

    pub const NAMES: [&'static str; 3] = ["zoom", "fit", "stretch"];

    /// The configuration spelling of this mode.
    pub fn name(self) -> &'static str {
        match self {
            Scaling::Zoom => "zoom",
            Scaling::Fit => "fit",
            Scaling::Stretch => "stretch",
        }
    }
}

/// The `background` section of the configuration document, as the wallpaper
/// layer reads it. Every other section of the document is ignored here, and
/// this one is ignored by the window manager: the provider carries it without
/// interpreting it (`settings.fidl`, `ConfigSnapshot`).
///
/// G5b: one wallpaper per mode. Each is a name from the index, or empty for
/// the solid desktop colour. The pre-G5b `wallpaper` key is not read: a
/// stale override of it would otherwise shadow the per-mode choices.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Default)]
pub struct BackgroundConfig {
    #[serde(default)]
    pub wallpaper_dark: String,
    #[serde(default)]
    pub wallpaper_light: String,
    /// One of [`Scaling::NAMES`], for both modes.
    #[serde(default)]
    pub scaling: String,
}

impl BackgroundConfig {
    pub fn scaling(&self) -> Scaling {
        Scaling::parse(&self.scaling).unwrap_or_default()
    }

    /// The wallpaper for the active mode.
    pub fn wallpaper_for(&self, is_dark: bool) -> &str {
        if is_dark { &self.wallpaper_dark } else { &self.wallpaper_light }
    }
}

#[derive(Deserialize, Default)]
struct Document {
    #[serde(default)]
    background: BackgroundConfig,
}

/// Read the `background` section out of a whole configuration document. A
/// document without one, or one that does not parse, is the default section
/// (no wallpaper); the parse error is returned beside it so the caller can
/// log it once.
pub fn parse_background(document: &str) -> (BackgroundConfig, Option<String>) {
    let parsed: Result<Document, _> = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(document);
    match parsed {
        Ok(doc) => (doc.background, None),
        Err(e) => (BackgroundConfig::default(), Some(e.to_string())),
    }
}

/// C25: the shade behind the panel, which the wallpaper layer draws into the
/// picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelShade {
    /// The bar's height in device pixels.
    pub bar: f32,
    /// 0 (none) to 1 (the panel's text reads at 7:1 over anything);
    /// `camellia_bg`'s `shade.rs` says what lies between.
    pub strength: f32,
}

/// C25: the default strength, macOS's shade as measured.
pub const PANEL_SHADE: f32 = 0.5;

/// Read the panel's shade out of a whole configuration document: `None` unless
/// it has a panel along the top. A strength that is not a number is the
/// default (`"auto"`, which `panel.opacity` once allowed).
pub fn parse_panel_shade(document: &str) -> Option<PanelShade> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Strength {
        Number(f64),
        #[allow(dead_code)]
        Word(String),
    }
    #[derive(Deserialize, Default)]
    struct Panel {
        opacity: Option<Strength>,
    }
    #[derive(Deserialize)]
    struct Scale {
        #[serde(default = "one")]
        factor: f32,
    }
    #[derive(Deserialize)]
    struct Surface {
        url: String,
        #[serde(default)]
        anchor: String,
        #[serde(default)]
        size: f32,
    }
    #[derive(Deserialize)]
    struct Doc {
        #[serde(default)]
        panel: Panel,
        scale: Option<Scale>,
        #[serde(default)]
        shell_surface: Vec<Surface>,
    }
    fn one() -> f32 {
        1.0
    }
    let doc: Doc = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(document)
        .ok()?;
    let bar = doc
        .shell_surface
        .iter()
        .find(|s| s.url.contains("/camellia_panel#") && matches!(s.anchor.as_str(), "" | "top"))?;
    let strength = match doc.panel.opacity {
        Some(Strength::Number(v)) if v.is_finite() => (v as f32).clamp(0.0, 1.0),
        _ => PANEL_SHADE,
    };
    let bar = bar.size * doc.scale.map_or(1.0, |s| s.factor);
    bar.is_finite().then_some(PanelShade { bar, strength })
}

// --- placement ---------------------------------------------------------------

/// An axis-aligned rectangle in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Where a source image lands in a view.
///
/// `crop` is the region of the **source** to sample (whole pixels, inside the
/// source); `dest` is where it goes in the **view**, and the size the crop is
/// resized to. The image the layer allocates is exactly `dest.w x dest.h` and
/// is translated to `(dest.x, dest.y)`: for `Zoom` and `Stretch` that is the
/// whole view, for `Fit` it is smaller and centred, and the letterbox is the
/// absence of an image rather than a painted bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub crop: Rect,
    pub dest: Rect,
}

/// Compute the placement of a `src_w x src_h` image in a `view_w x view_h`
/// view. Degenerate inputs (a zero dimension anywhere) place nothing: `None`.
pub fn placement(
    scaling: Scaling,
    src_w: u32,
    src_h: u32,
    view_w: u32,
    view_h: u32,
) -> Option<Placement> {
    if src_w == 0 || src_h == 0 || view_w == 0 || view_h == 0 {
        return None;
    }
    let full_src = Rect { x: 0, y: 0, w: src_w, h: src_h };
    let full_view = Rect { x: 0, y: 0, w: view_w, h: view_h };
    // Aspect comparisons in integers: `src is wider than the view` is
    // src_w * view_h > view_w * src_h. u64 so 4K x 4K cannot overflow.
    let src_wider = (src_w as u64) * (view_h as u64) > (view_w as u64) * (src_h as u64);
    Some(match scaling {
        Scaling::Stretch => Placement { crop: full_src, dest: full_view },
        Scaling::Zoom => {
            // Keep the axis that limits, crop the other to the view's aspect.
            let crop = if src_wider {
                // Too wide: keep the height, take a horizontal slice.
                let w = ((src_h as u64 * view_w as u64) / view_h as u64).max(1) as u32;
                let w = w.min(src_w);
                Rect { x: (src_w - w) / 2, y: 0, w, h: src_h }
            } else {
                let h = ((src_w as u64 * view_h as u64) / view_w as u64).max(1) as u32;
                let h = h.min(src_h);
                Rect { x: 0, y: (src_h - h) / 2, w: src_w, h }
            };
            Placement { crop, dest: full_view }
        }
        Scaling::Fit => {
            // Scale the whole source so the limiting axis touches the view.
            let dest = if src_wider {
                let h = ((src_h as u64 * view_w as u64) / src_w as u64).max(1) as u32;
                let h = h.min(view_h);
                Rect { x: 0, y: (view_h - h) / 2, w: view_w, h }
            } else {
                let w = ((src_w as u64 * view_h as u64) / src_h as u64).max(1) as u32;
                let w = w.min(view_w);
                Rect { x: (view_w - w) / 2, y: 0, w, h: view_h }
            };
            Placement { crop: full_src, dest }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_shade_comes_from_the_shipped_configuration() {
        let shipped = include_str!("../../camellia_settings/data/defaults.ron");
        let shade = parse_panel_shade(shipped).expect("a panel along the top");
        assert_eq!(shade.strength, PANEL_SHADE);
        assert!((shade.bar - 36.0 * 1.35).abs() < 0.01);
    }

    #[test]
    fn the_panel_shade_follows_the_setting_and_the_panel() {
        let doc = |opacity: &str, anchor: &str| {
            format!(
                "(panel: ({opacity}), shell_surface: [(url: \"fuchsia-pkg://fuchsia.com/\
                 camellia_panel#meta/camellia_panel.cm\", anchor: \"{anchor}\", size: 36)])"
            )
        };
        let at = |opacity: &str| parse_panel_shade(&doc(opacity, "top")).unwrap();
        assert_eq!(at("opacity: 0.25"), PanelShade { bar: 36.0, strength: 0.25 });
        assert_eq!(at("opacity: 1").strength, 1.0);
        assert_eq!(at("opacity: \"auto\"").strength, PANEL_SHADE);
        assert_eq!(at("").strength, PANEL_SHADE);
        assert_eq!(at("opacity: NaN").strength, PANEL_SHADE);
        assert_eq!(at("opacity: inf").strength, PANEL_SHADE);
        assert_eq!(parse_panel_shade(&doc("", "bottom")), None);
        assert_eq!(parse_panel_shade("()"), None, "no panel, no shade");
    }

    #[test]
    fn the_shipped_index_parses_and_names_are_unique() {
        let index = parse_index(INDEX).expect("index.ron parses");
        assert!(index.len() >= 3, "a small set, but a set");
        let mut names: Vec<&str> = index.iter().map(|e| e.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), index.len(), "a name appears twice");
        for e in &index {
            assert!(!e.title.is_empty(), "{} has no title", e.name);
            assert!(!e.credit.is_empty(), "{} has no credit (NOTICE needs one)", e.name);
        }
    }

    /// The GN source lists and the index must agree, or a wallpaper the index
    /// names is not in the package (a blank desktop with no error).
    #[test]
    fn every_indexed_file_is_a_packaged_source() {
        let gni = include_str!("../wallpaper_sources.gni");
        let index = parse_index(INDEX).unwrap();
        for e in &index {
            assert!(gni.contains(&format!("\"wallpapers/{}\"", e.file)), "{} not in .gni", e.file);
            let thumb = e.thumb_path("");
            let thumb = thumb.trim_start_matches('/');
            assert!(gni.contains(&format!("\"wallpapers/{thumb}\"")), "{thumb} not in .gni");
        }
        for choice in grouped(&index) {
            let thumb = choice.thumb_path("");
            let thumb = thumb.trim_start_matches('/');
            assert!(gni.contains(&format!("\"wallpapers/{thumb}\"")), "{thumb} not in .gni");
        }
    }

    /// K9: a variant is one of the two spellings, and pairs are mutual,
    /// opposite-mode and resolvable -- or choosing one would set the other
    /// mode to nothing.
    #[test]
    fn variants_are_spelled_and_pairs_are_mutual() {
        let index = parse_index(INDEX).unwrap();
        for e in &index {
            assert!(
                matches!(e.variant.as_str(), "" | "dark" | "light"),
                "{}: variant {:?}",
                e.name,
                e.variant
            );
            if e.pair.is_empty() {
                continue;
            }
            assert!(!e.variant.is_empty(), "{}: a pair needs a variant", e.name);
            let dark = e.variant == "dark";
            let s = sibling(&index, e, dark)
                .unwrap_or_else(|| panic!("{}: pair {} missing or same mode", e.name, e.pair));
            assert_eq!(s.pair, e.name, "{} -> {} is not mutual", e.name, s.name);
            assert_eq!(s.title, e.title, "{}: a pair shares its title", e.name);
        }
        // Both choosers have something besides "None".
        assert!(index.iter().any(|e| e.suits(true)) && index.iter().any(|e| e.suits(false)));
    }

    /// The packaged defaults name wallpapers that exist and suit their mode.
    #[test]
    fn the_default_wallpapers_exist_and_suit_their_mode() {
        let index = parse_index(INDEX).unwrap();
        let (bg, err) = parse_background(include_str!("../../camellia_settings/data/defaults.ron"));
        assert!(err.is_none(), "{err:?}");
        for dark in [true, false] {
            let e = find(&index, bg.wallpaper_for(dark)).expect("default wallpaper is indexed");
            assert!(
                e.suits(dark),
                "{} as the {} default",
                e.name,
                if dark { "dark" } else { "light" }
            );
        }
    }

    #[test]
    fn suits_and_sibling() {
        let entry = |name: &str, variant: &str, pair: &str| Entry {
            name: name.into(),
            file: format!("{name}.jpg"),
            title: String::new(),
            credit: String::new(),
            variant: variant.into(),
            pair: pair.into(),
            hint: String::new(),
        };
        let index = vec![
            entry("a-d", "dark", "a-l"),
            entry("a-l", "light", "a-d"),
            entry("both", "", ""),
            entry("odd", "sepia", ""),
            entry("bad-d", "dark", "also-d"),
            entry("also-d", "dark", "bad-d"),
        ];
        assert!(index[0].suits(true) && !index[0].suits(false));
        assert!(index[2].suits(true) && index[2].suits(false));
        assert!(index[3].suits(false), "an unknown variant is listed, not hidden");
        assert_eq!(sibling(&index, &index[0], true).map(|e| e.name.as_str()), Some("a-l"));
        assert!(sibling(&index, &index[2], true).is_none());
        assert!(sibling(&index, &index[4], true).is_none(), "a same-mode pair is ignored");
    }

    #[test]
    fn paths_are_built_from_the_directory_and_the_stem() {
        let e = Entry {
            name: "x".into(),
            file: "COSMIC-Pattern-Dark.png".into(),
            title: String::new(),
            credit: String::new(),
            variant: String::new(),
            pair: String::new(),
            hint: String::new(),
        };
        assert_eq!(e.path("/wallpapers"), "/wallpapers/COSMIC-Pattern-Dark.png");
        assert_eq!(e.thumb_path("/wallpapers"), "/wallpapers/thumbs/COSMIC-Pattern-Dark.jpg");
    }

    #[test]
    fn a_malformed_index_is_an_error_and_blank_entries_are_dropped() {
        assert!(parse_index("not ron").is_err());
        let index =
            parse_index(r#"[(name: "", file: "a.jpg"), (name: "b", file: "b.jpg")]"#).unwrap();
        assert_eq!(index.len(), 1);
        assert_eq!(find(&index, "b").map(|e| e.file.as_str()), Some("b.jpg"));
        assert!(find(&index, "").is_none());
        assert!(find(&index, "zzz").is_none());
    }

    #[test]
    fn the_background_section_is_read_from_a_whole_document() {
        let (bg, err) = parse_background(
            r#"#![enable(implicit_some)]
            (mod_key: "LEFTALT",
             background: (wallpaper_dark: "otherworldly-earth", wallpaper_light: "", scaling: "fit"),
             layout: (inner_gap: 1))"#,
        );
        assert!(err.is_none());
        assert_eq!(bg.wallpaper_for(true), "otherworldly-earth");
        assert_eq!(bg.wallpaper_for(false), "", "empty: the solid desktop colour");
        assert_eq!(bg.scaling(), Scaling::Fit);
        // G5b: the old single key is not read, and is not an error either.
        let (bg, err) = parse_background("(background: (wallpaper: \"otherworldly-earth\"))");
        assert!(err.is_none());
        assert_eq!((bg.wallpaper_for(true), bg.wallpaper_for(false)), ("", ""));
        // No section: the defaults, no error.
        let (bg, err) = parse_background("(mod_key: \"LEFTALT\")");
        assert!(err.is_none());
        assert_eq!(bg, BackgroundConfig::default());
        assert_eq!(bg.scaling(), Scaling::Zoom);
        // A broken document: the defaults, and the reason.
        let (bg, err) = parse_background("(((");
        assert!(err.is_some());
        assert_eq!(bg.wallpaper_for(true), "");
    }

    #[test]
    fn scaling_spellings() {
        assert_eq!(Scaling::parse("Zoom"), Some(Scaling::Zoom));
        assert_eq!(Scaling::parse(" fit "), Some(Scaling::Fit));
        assert_eq!(Scaling::parse("stretch"), Some(Scaling::Stretch));
        assert_eq!(Scaling::parse("cover"), None);
        for n in Scaling::NAMES {
            assert_eq!(Scaling::parse(n).map(|s| s.name()), Some(n));
        }
    }

    fn inside(inner: Rect, w: u32, h: u32) -> bool {
        inner.x + inner.w <= w && inner.y + inner.h <= h
    }

    #[test]
    fn stretch_is_the_whole_source_onto_the_whole_view() {
        let p = placement(Scaling::Stretch, 3840, 2160, 1000, 1000).unwrap();
        assert_eq!(p.crop, Rect { x: 0, y: 0, w: 3840, h: 2160 });
        assert_eq!(p.dest, Rect { x: 0, y: 0, w: 1000, h: 1000 });
    }

    #[test]
    fn zoom_covers_the_view_and_crops_the_long_axis_centred() {
        // Same aspect: no crop at all.
        let p = placement(Scaling::Zoom, 3840, 2160, 1920, 1080).unwrap();
        assert_eq!(p.crop, Rect { x: 0, y: 0, w: 3840, h: 2160 });
        assert_eq!(p.dest, Rect { x: 0, y: 0, w: 1920, h: 1080 });
        // Source wider than the view: full height, horizontal slice.
        let p = placement(Scaling::Zoom, 3840, 2160, 1000, 1000).unwrap();
        assert_eq!(p.crop, Rect { x: 840, y: 0, w: 2160, h: 2160 });
        assert_eq!(p.dest, Rect { x: 0, y: 0, w: 1000, h: 1000 });
        // Source taller than the view: full width, vertical slice.
        let p = placement(Scaling::Zoom, 1000, 2000, 1920, 1080).unwrap();
        assert_eq!(p.crop.w, 1000);
        assert_eq!(p.crop.h, 562);
        assert_eq!(p.crop.y, (2000 - 562) / 2);
        assert!(inside(p.crop, 1000, 2000));
    }

    #[test]
    fn fit_shows_everything_touches_two_edges_and_is_centred() {
        // Wider than the view: touches left and right, bars top and bottom.
        let p = placement(Scaling::Fit, 3840, 2160, 1000, 1000).unwrap();
        assert_eq!(p.crop, Rect { x: 0, y: 0, w: 3840, h: 2160 });
        assert_eq!(p.dest, Rect { x: 0, y: (1000 - 562) / 2, w: 1000, h: 562 });
        assert!(inside(p.dest, 1000, 1000));
        // Taller than the view: touches top and bottom, bars either side.
        let p = placement(Scaling::Fit, 1000, 2000, 1920, 1080).unwrap();
        assert_eq!(p.dest.h, 1080);
        assert_eq!(p.dest.w, 540);
        assert_eq!(p.dest.x, (1920 - 540) / 2);
        // Same aspect: the whole view, like zoom.
        let p = placement(Scaling::Fit, 3840, 2160, 1920, 1080).unwrap();
        assert_eq!(p.dest, Rect { x: 0, y: 0, w: 1920, h: 1080 });
    }

    /// Whatever the sizes, the crop stays inside the source and the dest inside
    /// the view, and neither is ever empty.
    #[test]
    fn placement_is_always_inside_and_never_empty() {
        let sizes = [(1, 1), (7, 3), (3, 7), (1920, 1080), (3840, 2160), (4096, 4096), (1, 5000)];
        for &(sw, sh) in &sizes {
            for &(vw, vh) in &sizes {
                for s in [Scaling::Zoom, Scaling::Fit, Scaling::Stretch] {
                    let p = placement(s, sw, sh, vw, vh).unwrap();
                    assert!(inside(p.crop, sw, sh), "{s:?} {sw}x{sh} -> {vw}x{vh}: {p:?}");
                    assert!(inside(p.dest, vw, vh), "{s:?} {sw}x{sh} -> {vw}x{vh}: {p:?}");
                    assert!(p.crop.w > 0 && p.crop.h > 0 && p.dest.w > 0 && p.dest.h > 0);
                    if s != Scaling::Fit {
                        assert_eq!((p.dest.w, p.dest.h), (vw, vh), "{s:?} must cover the view");
                    }
                    if s != Scaling::Zoom {
                        assert_eq!(
                            (p.crop.w, p.crop.h),
                            (sw, sh),
                            "{s:?} must use the whole source"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_zero_dimension_places_nothing() {
        assert!(placement(Scaling::Zoom, 0, 10, 10, 10).is_none());
        assert!(placement(Scaling::Fit, 10, 10, 10, 0).is_none());
    }
}
