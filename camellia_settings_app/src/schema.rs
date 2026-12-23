// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The configuration schema: every scalar key of the provider's `defaults.ron`
//! with its type, range, unit, page and whether the window manager honours a
//! change live.
//!
//! The typed truth is `camellia_wm::AppConfig`, which this application does
//! not depend on (it would drag Flatland in). So the table is written out
//! here and **tested against the packaged `defaults.ron`** for bijection: a
//! key the WM adds that this table does not name fails a unit test rather
//! than silently missing from the UI, and a row here that names no key fails
//! the same way.
//!
//! Lists (`shell_surface`) and the `keybindings` map are not
//! rows; they have editors of their own.

use camellia_l10n::fl;
use ron::Value;

/// Which nav-bar page a row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Theme, mode, accent colour, roundness, density, shadows.
    Appearance,
    /// Wallpaper, desktop colour, tinting, workspaces, animations, launcher.
    Wallpaper,
    /// The dock and the panel: placement, auto-hide, size, transparency.
    DockPanel,
    Display,
    /// K4c: the interface and monospace fonts, and the starred families.
    Fonts,
    Input,
    Keyboard,
    /// G8b: the languages, and the login screen's.
    RegionLanguage,
    /// G8b: the time zone and the 24-hour clock.
    DateTime,
    /// U7: you, and (admins) every account.
    Accounts,
    /// P7: the apps that ask for access, and their permissions.
    Apps,
}

impl Page {
    /// Nav-bar order.
    pub const ALL: [Page; 11] = [
        Page::Appearance,
        Page::Wallpaper,
        Page::DockPanel,
        Page::Display,
        Page::Fonts,
        Page::Input,
        Page::Keyboard,
        Page::RegionLanguage,
        Page::DateTime,
        Page::Accounts,
        Page::Apps,
    ];

    pub fn title(self) -> String {
        match self {
            Page::Appearance => fl!("appearance"),
            Page::Wallpaper => fl!("wallpaper-desktop"),
            Page::DockPanel => fl!("dock-panel"),
            Page::Display => fl!("display"),
            Page::Fonts => fl!("fonts"),
            Page::Input => fl!("input"),
            Page::Keyboard => fl!("keyboard"),
            Page::RegionLanguage => fl!("region-language"),
            Page::DateTime => fl!("date-time"),
            Page::Accounts => fl!("accounts"),
            Page::Apps => fl!("apps"),
        }
    }

    /// Names from the packaged cosmic-icons set (`camellia_icons/icons`);
    /// a name that is not there renders as nothing, silently.
    pub fn icon(self) -> &'static str {
        match self {
            Page::Appearance => "preferences-appearance-symbolic",
            Page::Wallpaper => "preferences-desktop-wallpaper-symbolic",
            Page::DockPanel => "preferences-dock-symbolic",
            Page::Display => "display-symbolic",
            Page::Fonts => "font-symbolic",
            Page::Input => "input-mouse-symbolic",
            Page::Keyboard => "input-keyboard-symbolic",
            Page::RegionLanguage => "preferences-region-and-language-symbolic",
            Page::DateTime => "accessories-clock-symbolic",
            Page::Accounts => "system-users-symbolic",
            Page::Apps => "package-x-generic-symbolic",
        }
    }
}

/// A row's control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    /// An unsigned integer with an inclusive range and a step.
    U32 {
        min: u32,
        max: u32,
        step: u32,
    },
    /// A float with an inclusive range and a step.
    F32 {
        min: f32,
        max: f32,
        step: f32,
    },
    /// One of a fixed set of strings.
    Enum(&'static [&'static str]),
    /// C20: a float like `F32`, or `"auto"` -- a value the system calculates,
    /// shown on the slider until the user pins one.
    AutoF32 {
        min: f32,
        max: f32,
        step: f32,
    },
}

/// C20: the word an `AutoF32` row stores for "calculated".
pub const AUTO: &str = "auto";

/// One configurable key.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// Dotted path from the document root, e.g. `layout.inner_gap`.
    pub path: &'static str,
    pub label: fn() -> String,
    pub description: Option<fn() -> String>,
    pub kind: Kind,
    /// A unit shown after the value, or empty.
    pub unit: &'static str,
    pub page: Page,
    /// The section the row sits under on its page (`section_title`).
    pub section: &'static str,
    /// Whether the window manager applies a change without a restart. G1's
    /// scale keys are the notable `false`.
    pub live: bool,
}

/// The double-click speeds the Input page offers, as a three-stop slider:
/// faster, the 400 ms standard, slower.
pub const DOUBLE_CLICK_STOPS: [u32; 3] = [250, 400, 600];

/// `row!(path, label id, description id or _, kind, unit, page, section)`.
macro_rules! row {
    ($path:literal, $label:literal, _, $kind:expr, $unit:literal, $page:ident, $section:literal) => {
        row!(@ $path, $label, None, $kind, $unit, $page, $section)
    };
    ($path:literal, $label:literal, $desc:literal, $kind:expr, $unit:literal, $page:ident, $section:literal) => {
        row!(@ $path, $label, Some(|| fl!($desc)), $kind, $unit, $page, $section)
    };
    (@ $path:literal, $label:literal, $desc:expr, $kind:expr, $unit:literal, $page:ident, $section:literal) => {
        Row {
            path: $path,
            label: || fl!($label),
            description: $desc,
            kind: $kind,
            unit: $unit,
            page: Page::$page,
            section: $section,
            live: true,
        }
    };
}

/// G4b: `input.pointer_size`, smallest first (the WM's `PointerSize`).
pub const POINTER_SIZES: &[&str] = &["small", "regular", "large", "extra_large"];

pub const MOD_KEYS: &[&str] =
    &["LEFTALT", "RIGHTALT", "LEFTMETA", "RIGHTMETA", "LEFTCTRL", "CAPSLOCK"];
pub const CONTENT_MODES: &[&str] = &["none", "flatland"];
/// E3: the dock's edge and its auto-hide policy.
pub const DOCK_POSITIONS: &[&str] = &["bottom", "left", "right"];
pub const DOCK_AUTOHIDE: &[&str] = &["never", "always", "dodge"];
/// G5: `camellia_wallpapers::Scaling::NAMES`, spelled out so the table stays
/// `'static` data and the test below can pin the two in step.
pub const WALLPAPER_SCALINGS: &[&str] = &["zoom", "fit", "stretch"];

/// G5: the wallpaper choices, one per mode since G5b. Rows with a custom
/// editor (the thumbnail choosers in `pages::wallpaper_chooser`), listed here
/// so the bijection test and the page reset see them.
pub const WALLPAPER_DARK_PATH: &str = "background.wallpaper_dark";
pub const WALLPAPER_LIGHT_PATH: &str = "background.wallpaper_light";

/// Every scalar key the pages expose, in page and section order. The
/// application is opinionated (2026-09-13): what is not here is either
/// theme-owned or a sensible default deliberately kept out of the UI
/// ([`HIDDEN`]), and every key still has to be accounted for by the
/// bijection test.
pub const ROWS: &[Row] = &[
    // --- Wallpaper & Desktop -------------------------------------------
    row!(
        "background.scaling",
        "wallpaper-fit",
        "wallpaper-fit-description",
        Kind::Enum(WALLPAPER_SCALINGS),
        "",
        Wallpaper,
        "Wallpaper"
    ),
    row!(
        "workspaces.count",
        "workspaces",
        "workspaces-description",
        Kind::U32 { min: 1, max: 9, step: 1 },
        "",
        Wallpaper,
        "Desktop"
    ),
    row!(
        "popup.opacity",
        "popup-opacity",
        "popup-opacity-description",
        Kind::F32 { min: 0.5, max: 1.0, step: 0.01 },
        "",
        Wallpaper,
        "Desktop"
    ),
    row!(
        "layout.live_resize",
        "live-resize",
        "live-resize-description",
        Kind::Bool,
        "",
        Wallpaper,
        "Desktop"
    ),
    row!(
        "layout.detach_parked",
        "hidden-windows",
        "hidden-windows-description",
        Kind::Bool,
        "",
        Wallpaper,
        "Desktop"
    ),
    row!(
        "animations.enabled",
        "animations",
        "animations-description",
        Kind::Bool,
        "",
        Wallpaper,
        "Motion"
    ),
    row!(
        "animations.duration_scale",
        "animation-speed",
        "animation-speed-description",
        Kind::F32 { min: 0.0, max: 10.0, step: 0.1 },
        "x",
        Wallpaper,
        "Motion"
    ),
    row!(
        "launcher.enabled",
        "app-launcher",
        "app-launcher-description",
        Kind::Bool,
        "",
        Wallpaper,
        "Launcher"
    ),
    row!(
        "launcher.width",
        "width",
        _,
        Kind::U32 { min: 240, max: 2000, step: 20 },
        "px",
        Wallpaper,
        "Launcher"
    ),
    row!(
        "launcher.height",
        "height",
        _,
        Kind::U32 { min: 160, max: 2000, step: 20 },
        "px",
        Wallpaper,
        "Launcher"
    ),
    row!(
        "launcher.radius",
        "corner-radius",
        _,
        Kind::U32 { min: 0, max: 64, step: 2 },
        "px",
        Wallpaper,
        "Launcher"
    ),
    // --- Dock & Panel --------------------------------------------------
    row!("dock.enabled", "show-dock", _, Kind::Bool, "", DockPanel, "Dock"),
    row!("dock.position", "dock-position", _, Kind::Enum(DOCK_POSITIONS), "", DockPanel, "Dock"),
    row!(
        "dock.autohide",
        "auto-hide",
        "auto-hide-description",
        Kind::Enum(DOCK_AUTOHIDE),
        "",
        DockPanel,
        "Dock"
    ),
    row!(
        "dock.icon_size",
        "icon-size",
        _,
        Kind::U32 { min: 16, max: 128, step: 4 },
        "px",
        DockPanel,
        "Dock"
    ),
    row!(
        "dock.margin",
        "edge-margin",
        _,
        Kind::U32 { min: 0, max: 64, step: 2 },
        "px",
        DockPanel,
        "Dock"
    ),
    row!(
        "dock.radius",
        "corner-radius",
        _,
        Kind::U32 { min: 0, max: 64, step: 2 },
        "px",
        DockPanel,
        "Dock"
    ),
    row!(
        "dock.opacity",
        "background-opacity",
        "background-opacity-description",
        Kind::F32 { min: 0.0, max: 1.0, step: 0.05 },
        "",
        DockPanel,
        "Dock"
    ),
    row!(
        "panel.opacity",
        "top-bar-opacity",
        "top-bar-opacity-description",
        Kind::AutoF32 { min: 0.0, max: 1.0, step: 0.05 },
        "",
        DockPanel,
        "Panel"
    ),
    // --- Keyboard ------------------------------------------------------
    row!(
        "mod_key",
        "modifier-key",
        "modifier-key-description",
        Kind::Enum(MOD_KEYS),
        "",
        Keyboard,
        "Modifier"
    ),
    // --- Input ---------------------------------------------------------
    row!(
        "input.pointer_size",
        "pointer-size",
        "pointer-size-description",
        Kind::Enum(POINTER_SIZES),
        "",
        Input,
        "Pointer"
    ),
    row!(
        "input.hide_pointer_while_typing",
        "hide-pointer",
        "hide-pointer-description",
        Kind::Bool,
        "",
        Input,
        "Pointer"
    ),
    row!(
        "input.double_click_ms",
        "double-click-speed",
        _,
        Kind::U32 { min: 100, max: 1000, step: 10 },
        "ms",
        Input,
        "Pointer"
    ),
    row!(
        "input.mod_drag",
        "window-grab",
        "window-grab-description",
        Kind::Bool,
        "",
        Input,
        "Window dragging"
    ),
    // --- Display -------------------------------------------------------
    Row {
        path: "scale.factor",
        label: || fl!("display-scale"),
        description: None,
        kind: Kind::F32 { min: 1.0, max: 3.0, step: 0.05 },
        unit: "x",
        page: Page::Display,
        section: "Scale",
        live: false,
    },
    Row {
        path: "scale.content_mode",
        label: || fl!("old-app-scaling"),
        description: Some(|| fl!("old-app-scaling-description")),
        kind: Kind::Enum(CONTENT_MODES),
        unit: "",
        page: Page::Display,
        section: "Scale",
        live: false,
    },
    row!(
        "display.corner_radius",
        "rounded-corners",
        "rounded-corners-description",
        Kind::U32 { min: 0, max: 32, step: 1 },
        "px",
        Display,
        "Screen"
    ),
    row!(
        "lock.idle_minutes",
        "lock-after",
        "lock-after-description",
        Kind::U32 { min: 0, max: 120, step: 1 },
        "min",
        Display,
        "Screen & power"
    ),
    row!(
        "power.screen_off_minutes",
        "screen-off-after",
        "screen-off-after-description",
        Kind::U32 { min: 0, max: 120, step: 1 },
        "min",
        Display,
        "Screen & power"
    ),
];

/// The keys the theme half owns: the window manager overlays them from the
/// active theme's `Chrome` table on every theme event (`wm::overlay_theme`),
/// so a config edit would be overwritten at the next one. They are edited
/// through `ThemeManager` instead -- the shadow and gaps directly, the rest
/// by choosing a theme or customising its builder.
#[cfg(test)]
pub const THEME_OWNED: &[&str] = &[
    "theme.shadow_margin",
    "theme.shadow_offset_y",
    "theme.shadow_opacity_focused",
    "theme.shadow_opacity_unfocused",
    "theme.shadow_color",
    "layout.inner_gap",
    "layout.outer_gap",
    "theme.corner_radius",
    "theme.ring_width",
    // Moves with `ring_width` (C5: the ring fills the gutter the border
    // reserves), so the theme owns it too.
    "theme.floating_border",
    "theme.ring_focused_color",
    "theme.ring_muted_color",
    "theme.control_hover_color",
    "theme.control_radius",
    "theme.background_color",
    "theme.focused_color",
    "theme.unfocused_color",
    "theme.title_text_color",
    "theme.control_accent_color",
    "theme.close_button_color",
    "theme.resize_handle_color",
];

/// Keys with editors of their own (the bindings map), or deliberately
/// without one: the panel's surface list is configuration for now, not a
/// setting, and F0's applet layout has its own editor (F9,
/// `panel_applets`). (The application library and the favourites are a document
/// of their own since E4, `camellia.settings.Library`.)
#[cfg(test)]
pub const STRUCTURED: &[&str] = &[
    "shell_surface",
    "keybindings",
    "tiling_keybindings",
    "floating_keybindings",
    WALLPAPER_DARK_PATH,
    WALLPAPER_LIGHT_PATH,
    LAYOUTS_PATH,
    "panel.applets.start",
    "panel.applets.center",
    "panel.applets.end",
    "panel.applets.off",
    // G8b: Region & Language's and Date & Time's own editors (`intl.rs`).
    crate::intl::LANGUAGES_PATH,
    crate::intl::HOUR_CYCLE_PATH,
    crate::intl::TIME_ZONE_PATH,
    crate::intl::LOGIN_LANGUAGE_PATH,
];

/// Sensible defaults kept out of the UI on purpose (2026-09-13): chrome
/// metrics measured off libcosmic (C2 §10), pointer feel and the D7
/// resampler's tuning. `settings-ctl config set` still reaches them.
#[cfg(test)]
pub const HIDDEN: &[&str] = &[
    // E3: the dock's colours -- there is no colour editor for a free-form
    // hex string yet; `settings-ctl config set` reaches them.
    "dock.background",
    "dock.border",
    "launcher.background",
    "launcher.border",
    "theme.title_bar_height",
    "theme.close_button_size",
    "theme.control_icon_size",
    "theme.close_button_inset",
    "theme.control_spacing",
    "theme.title_padding",
    "theme.title_font_px",
    "theme.csd_drag_band",
    "theme.grab_margin",
    "theme.grab_outset",
    "theme.grab_top_inset",
    "theme.corner_reach",
    "theme.hover_hysteresis",
    "input.mod_resize_button",
    "input.double_click_slop_px",
    "input.drag_slop_px",
    "input.pointer_resample",
    "input.resample_offset_us",
    "input.max_extrapolation_us",
];

pub fn rows_for(page: Page) -> impl Iterator<Item = &'static Row> {
    ROWS.iter().filter(move |r| r.page == page)
}

/// The distinct sections of a page, in first-appearance order.
pub fn sections_for(page: Page) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for r in rows_for(page) {
        if !out.contains(&r.section) {
            out.push(r.section);
        }
    }
    out
}

/// What a section is called.
pub fn section_title(section: &str) -> String {
    match section {
        "Wallpaper" => fl!("wallpaper"),
        "Desktop" => fl!("desktop"),
        "Motion" => fl!("motion"),
        "Launcher" => fl!("launcher"),
        "Dock" => fl!("dock"),
        "Modifier" => fl!("modifier"),
        "Pointer" => fl!("pointer"),
        "Window dragging" => fl!("window-dragging"),
        "Scale" => fl!("scale"),
        "Screen" => fl!("screen"),
        "Screen & power" => fl!("screen-power"),
        "Panel" => fl!("top-bar"),
        other => other.to_string(),
    }
}

// --- reading a document ------------------------------------------------

/// Look a dotted path up in a parsed RON document.
pub fn get<'a>(doc: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = doc;
    for seg in path.split('.') {
        let Value::Map(map) = cur else { return None };
        cur =
            map.iter().find(|(k, _)| matches!(k, Value::String(s) if s == seg)).map(|(_, v)| v)?;
    }
    Some(cur)
}

pub fn get_bool(doc: &Value, path: &str) -> Option<bool> {
    match get(doc, path)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}

pub fn get_f64(doc: &Value, path: &str) -> Option<f64> {
    match get(doc, path)? {
        Value::Number(n) => Some(n.into_f64()),
        _ => None,
    }
}

/// A12: a sequence of strings (`input.layouts`).
pub fn get_string_list(doc: &Value, path: &str) -> Option<Vec<String>> {
    match get(doc, path)? {
        Value::Seq(items) => Some(
            items
                .iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

/// A RON list literal of strings.
pub fn literal_string_list(items: &[String]) -> String {
    let inner: Vec<String> = items.iter().map(|s| literal_string(s)).collect();
    format!("[{}]", inner.join(", "))
}

/// A12: the installed keyboard layouts, an ordered list with its own editor.
pub const LAYOUTS_PATH: &str = "input.layouts";

pub fn get_string(doc: &Value, path: &str) -> Option<String> {
    match get(doc, path)? {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Every leaf path of a document, dotted, in document order. Lists count as
/// one leaf. Used by the bijection test and by nothing at runtime.
#[cfg(test)]
pub fn leaf_paths(doc: &Value) -> Vec<String> {
    fn walk(v: &Value, prefix: &str, out: &mut Vec<String>) {
        match v {
            Value::Map(map) => {
                // A map whose keys are not identifiers is a leaf (the
                // bindings map); a struct recurses.
                let all_idents = map.iter().all(|(k, _)| {
                    matches!(k, Value::String(s) if s.chars().all(|c| c.is_alphanumeric() || c == '_'))
                });
                if map.iter().count() > 0 && !all_idents {
                    out.push(prefix.to_string());
                    return;
                }
                for (k, v) in map.iter() {
                    let Value::String(k) = k else { continue };
                    let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    walk(v, &path, out);
                }
            }
            _ => out.push(prefix.to_string()),
        }
    }
    let mut out = Vec::new();
    walk(doc, "", &mut out);
    out
}

// --- writing a fragment ------------------------------------------------

/// A RON value literal for a fragment.
pub fn literal_bool(v: bool) -> String {
    v.to_string()
}

pub fn literal_f32(v: f32) -> String {
    // RON needs a decimal point on a float, or `f32` refuses the integer.
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') { s } else { format!("{s}.0") }
}

pub fn literal_string(v: &str) -> String {
    format!("{v:?}")
}

/// Wrap `literal` at `path` in the nested struct fragment the provider merges:
/// `layout.inner_gap` + `12` -> `(layout: (inner_gap: 12))`.
pub fn fragment(path: &str, literal: &str) -> String {
    let segs: Vec<&str> = path.split('.').collect();
    let mut s = literal.to_string();
    for seg in segs.iter().rev() {
        s = format!("({seg}: {s})");
    }
    s
}

/// U6: whether `path` is a machine-wide (display) key, which only an admin
/// changes ([`crate::machine_keys`], the settings service's own list).
pub fn is_machine_key(path: &str) -> bool {
    crate::machine_keys::MACHINE_KEYS.contains(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULTS: &str = include_str!("../../camellia_settings/data/defaults.ron");

    #[test]
    fn the_defaults_parse() {
        let _: Value = ron::from_str(DEFAULTS).expect("defaults.ron parses");
    }

    /// The load-bearing test: every scalar key in the packaged defaults is
    /// either a row, theme-owned, or structured -- and every row names a key
    /// that exists. A new WM key fails here, not on a user's screen.
    #[test]
    fn the_schema_and_the_defaults_are_a_bijection() {
        let doc: Value = ron::from_str(DEFAULTS).unwrap();
        let leaves = leaf_paths(&doc);
        let mut covered: Vec<String> = ROWS.iter().map(|r| r.path.to_string()).collect();
        covered.extend(THEME_OWNED.iter().map(|s| s.to_string()));
        covered.extend(STRUCTURED.iter().map(|s| s.to_string()));
        covered.extend(HIDDEN.iter().map(|s| s.to_string()));
        for leaf in &leaves {
            assert!(covered.contains(leaf), "defaults.ron key {leaf:?} has no schema row");
        }
        for row in ROWS {
            assert!(
                get(&doc, row.path).is_some(),
                "row {:?} names no key in defaults.ron",
                row.path
            );
        }
        for key in THEME_OWNED.iter().chain(HIDDEN) {
            assert!(get(&doc, key).is_some(), "{key:?} is not in defaults.ron");
            assert!(ROWS.iter().all(|r| r.path != *key), "{key} is both a row and not");
        }
        // No duplicates.
        let mut paths: Vec<&str> = ROWS.iter().map(|r| r.path).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(paths.len(), ROWS.len(), "a path appears twice");
    }

    /// Every row's default value is inside its own range and of its own
    /// kind, so the control can show it.
    #[test]
    fn every_default_fits_its_row() {
        let doc: Value = ron::from_str(DEFAULTS).unwrap();
        for row in ROWS {
            match row.kind {
                Kind::Bool => assert!(get_bool(&doc, row.path).is_some(), "{}", row.path),
                Kind::U32 { min, max, .. } => {
                    let v = get_f64(&doc, row.path).unwrap_or_else(|| panic!("{}", row.path));
                    assert!(
                        v >= min as f64 && v <= max as f64,
                        "{} = {v} outside {min}..={max}",
                        row.path
                    );
                }
                Kind::F32 { min, max, .. } => {
                    let v = get_f64(&doc, row.path).unwrap();
                    assert!(v >= min as f64 && v <= max as f64, "{} = {v}", row.path);
                }
                Kind::AutoF32 { min, max, .. } => match get_f64(&doc, row.path) {
                    Some(v) => assert!(v >= min as f64 && v <= max as f64, "{} = {v}", row.path),
                    None => assert_eq!(
                        get_string(&doc, row.path).as_deref(),
                        Some(AUTO),
                        "{}",
                        row.path
                    ),
                },
                Kind::Enum(options) => {
                    let s = get_string(&doc, row.path).unwrap();
                    assert!(options.contains(&s.as_str()), "{} = {s} not in {options:?}", row.path);
                }
            }
        }
    }

    #[test]
    fn a_fragment_nests_its_path_and_parses() {
        assert_eq!(fragment("layout.inner_gap", "12"), "(layout: (inner_gap: 12))");
        assert_eq!(fragment("mod_key", "\"LEFTALT\""), "(mod_key: \"LEFTALT\")");
        let v: Value = ron::from_str(&fragment("scale.factor", &literal_f32(1.0))).unwrap();
        assert_eq!(get_f64(&v, "scale.factor"), Some(1.0));
        assert_eq!(literal_f32(1.25), "1.25");
        assert_eq!(literal_f32(2.0), "2.0");
    }

    /// The dropdown's spellings are the layer's.
    #[test]
    fn wallpaper_scalings_are_the_layers_own() {
        assert_eq!(WALLPAPER_SCALINGS, &camellia_wallpapers::Scaling::NAMES[..]);
        let doc: Value = ron::from_str(DEFAULTS).unwrap();
        assert_eq!(get_string(&doc, WALLPAPER_DARK_PATH).as_deref(), Some("camellia-dark"));
        assert_eq!(get_string(&doc, WALLPAPER_LIGHT_PATH).as_deref(), Some("camellia-light"));
    }

    /// A12: every packaged layout is a shipped one, and the list literal
    /// round-trips.
    #[test]
    fn packaged_layouts_are_shipped_and_the_list_literal_parses() {
        let doc: Value = ron::from_str(DEFAULTS).unwrap();
        let installed = get_string_list(&doc, LAYOUTS_PATH).expect("input.layouts is a list");
        assert!(!installed.is_empty());
        for name in &installed {
            assert!(
                camellia_layouts::LAYOUTS.iter().any(|(n, _)| n == name),
                "{name} is not a shipped layout"
            );
        }
        let lit = literal_string_list(&installed);
        let back: Value = ron::from_str(&fragment(LAYOUTS_PATH, &lit)).unwrap();
        assert_eq!(get_string_list(&back, LAYOUTS_PATH).unwrap(), installed);
    }

    #[test]
    fn pages_have_sections_in_first_appearance_order() {
        assert_eq!(
            sections_for(Page::Wallpaper),
            vec!["Wallpaper", "Desktop", "Motion", "Launcher"]
        );
        assert_eq!(sections_for(Page::DockPanel), vec!["Dock", "Panel"]);
        assert_eq!(sections_for(Page::Display), vec!["Scale", "Screen", "Screen & power"]);
        assert_eq!(sections_for(Page::Input), vec!["Pointer", "Window dragging"]);
        assert_eq!(sections_for(Page::Keyboard), vec!["Modifier"]);
    }

    /// U6: every display key is a row (it is shown, read-only or not).
    #[test]
    fn every_display_key_is_a_row() {
        for key in crate::machine_keys::DISPLAY_KEYS {
            assert!(ROWS.iter().any(|r| r.path == *key), "{key} has no row");
        }
    }

    /// SEC1: what the window manager launches with privilege is never a
    /// row: no account edits it from Settings.
    #[test]
    fn no_privileged_key_is_a_row() {
        for key in crate::machine_keys::PRIVILEGED_KEYS {
            assert!(!ROWS.iter().any(|r| r.path.starts_with(key)), "{key} has a row");
        }
    }
}
