// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Shell-surface model (ROADMAP E1): anchored overlay surfaces with exclusive
//! zones — Camellia's replacement for wlr-layer-shell.
//!
//! This is the pure half. It owns four decisions and no I/O:
//!
//! 1. **Where a surface goes** — [`place_all`] / [`anchored_rect`], including
//!    corner ownership (top and bottom win, layer-shell convention).
//! 2. **What the work area is** — [`effective_struts`], TOML struts combined
//!    with each *live* surface's exclusive zone, per edge, by MAX.
//! 3. **What a config reload has to do** — [`diff`], which distinguishes a
//!    geometry change (the component keeps running) from a URL change.
//! 4. **When to relaunch a crashed surface** — [`RelaunchPolicy`], capped
//!    exponential backoff with a healthy-uptime reset (`camellia_relaunch`,
//!    shared with the panel's applets since F0).
//!
//! The Flatland/component half is `crate::shell`. Like the rest of
//! [`crate::layout`] this module is Fuchsia-free and unit-tested off-device.

use serde::{Deserialize, Serialize};

use super::stacking::Layer;
use super::tiling::Rect;

/// The screen edge a shell surface attaches to -- or, for G5's wallpaper
/// layer, the whole display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Anchor {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
    /// G5: cover the display. `size` and `margin` are ignored, the surface
    /// reserves no strut whatever its `exclusive_zone` says (a surface that
    /// covers the display cannot reserve an edge, and one that tried would
    /// push every window off screen), and it is no pointer target
    /// (`crate::shell::shell_hit_window`).
    Fill,
    /// E4: centred in the **work area**, at the size the client reported
    /// (`SetShellSize`); parked until it does. Reserves nothing, owns no
    /// corner. The launcher.
    Center,
}

impl Anchor {
    /// Parse a config value (case-insensitive). Unknown values yield `None` so
    /// the caller can warn and fall back rather than silently anchoring
    /// somewhere the operator did not ask for.
    pub fn parse(value: &str) -> Option<Anchor> {
        match value.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Anchor::Top),
            "bottom" => Some(Anchor::Bottom),
            "left" => Some(Anchor::Left),
            "right" => Some(Anchor::Right),
            "fill" => Some(Anchor::Fill),
            "center" | "centre" => Some(Anchor::Center),
            _ => None,
        }
    }

    /// E6: the configuration's name for it (what [`Anchor::parse`] reads).
    pub fn name(self) -> &'static str {
        match self {
            Anchor::Top => "top",
            Anchor::Bottom => "bottom",
            Anchor::Left => "left",
            Anchor::Right => "right",
            Anchor::Fill => "fill",
            Anchor::Center => "center",
        }
    }
}

/// E3: when the window manager slides a surface off screen.
///
/// The mechanism is the window manager's, never the client's (E3 design
/// SS2.2): only the WM sees the pointer press an edge the surface has left,
/// and hiding is one animated translation of a transform it already owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Autohide {
    /// Always shown; reserves its strut.
    #[default]
    Never,
    /// Hidden until the pointer presses the anchored screen edge; reserves
    /// nothing.
    Always,
    /// Hidden only while a window on the active workspace overlaps it;
    /// reserves nothing.
    Dodge,
}

impl Autohide {
    pub fn parse(value: &str) -> Option<Autohide> {
        match value.trim().to_ascii_lowercase().as_str() {
            "never" => Some(Autohide::Never),
            "always" => Some(Autohide::Always),
            "dodge" => Some(Autohide::Dodge),
            _ => None,
        }
    }

    /// Whether the policy ever hides the surface -- and so whether it must
    /// reserve nothing, since a surface that windows are meant to cover
    /// cannot also push them away.
    pub fn hides(self) -> bool {
        self != Autohide::Never
    }
}

/// E3: a size a shell surface reported for itself (`WindowSelf.
/// SetShellSize`), in device pixels. `width`/`height` are screen axes; which
/// one is the depth depends on the anchor ([`ShellSize::depth`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellSize {
    pub width: u32,
    pub height: u32,
}

impl ShellSize {
    /// Pixels along the anchored axis (the pill's thickness).
    pub fn depth(self, anchor: Anchor) -> u32 {
        match anchor {
            Anchor::Top | Anchor::Bottom | Anchor::Center => self.height,
            Anchor::Left | Anchor::Right => self.width,
            Anchor::Fill => 0,
        }
    }

    /// Pixels along the edge (the pill's length); a centred surface's width.
    pub fn length(self, anchor: Anchor) -> u32 {
        match anchor {
            Anchor::Top | Anchor::Bottom | Anchor::Center => self.width,
            Anchor::Left | Anchor::Right => self.height,
            Anchor::Fill => 0,
        }
    }
}

/// Reserved edge regions: the work area is the display inset by these.
///
/// A plain struct rather than `wm::StrutsConfig` so this module keeps no
/// dependency on the serde config types; the WM converts at the call site.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Struts {
    pub top: u32,
    pub bottom: u32,
    pub left: u32,
    pub right: u32,
}

impl Struts {
    pub fn new(top: u32, bottom: u32, left: u32, right: u32) -> Self {
        Self { top, bottom, left, right }
    }

    /// `display` inset by these struts, saturating rather than wrapping when
    /// the struts exceed the display (a mis-typed config must not produce a
    /// gigantic work area).
    pub fn apply(self, display: Rect) -> Rect {
        Rect {
            x: display.x + self.left as i32,
            y: display.y + self.top as i32,
            w: display.w.saturating_sub(self.left + self.right),
            h: display.h.saturating_sub(self.top + self.bottom),
        }
    }
}

/// One `[[shell_surface]]` entry from `camellia.toml`.
///
/// `anchor` and `layer` are held as strings and parsed on access, matching how
/// `mod_key` and the keybindings are configured: an unparseable value warns and
/// falls back instead of failing the whole config load.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct ShellSurfaceSpec {
    /// The component URL to launch.
    pub url: String,
    /// Optional child name inside the WM's `shell` collection. Empty means
    /// "derive it from the URL" ([`child_name`]).
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_anchor")]
    pub anchor: String,
    #[serde(default = "default_layer")]
    pub layer: String,
    /// Depth of the surface along its anchored axis, in logical pixels.
    #[serde(default = "default_size")]
    pub size: u32,
    /// Strut contribution. Absent means "the same as `size`", which is what a
    /// panel wants; `0` is the explicit "overlay, reserve nothing" case.
    #[serde(default)]
    pub exclusive_zone: Option<u32>,
    /// Gap between the screen edge and the surface.
    #[serde(default)]
    pub margin: u32,
    /// E2: the surface's background, painted by the **window manager** as a
    /// Flatland filled rect behind the client's viewport.
    ///
    /// The window manager paints it rather than the client because that is
    /// what makes it configurable here at all: a shell surface is a separate
    /// component with no access to this file, and giving it one would mean
    /// either structured config for a dynamic child (E1 SS7.3, still
    /// unverified) or a new method on `camellia.window`. A filled rect costs
    /// no buffer and no raster -- `desktop.rs`'s exact trade -- and the client
    /// simply draws its content on a transparent ground.
    ///
    /// Empty means paint nothing, which is how a genuinely translucent or
    /// self-painting surface opts out.
    #[serde(default = "default_shell_background")]
    pub background: String,
    /// E3: `"never"`, `"always"` or `"dodge"` ([`Autohide`]). Set by the
    /// synthesised dock spec; any surface may carry it.
    #[serde(default = "default_autohide")]
    pub autohide: String,
    /// E4: a surface that starts hidden (detached) and is shown and hidden
    /// by `WindowManager.SetShellSurfaceVisible` / `ToggleShellSurface`,
    /// `Escape`, an outside press, or a workspace switch. The launcher.
    #[serde(default)]
    pub toggle: bool,
    /// U5: the window manager's collection the surface runs in; empty means
    /// `shell`. The greeter has its own, so only it is offered
    /// `camellia.accounts.Greeter`.
    #[serde(default)]
    pub collection: String,
    /// U5: the greeter and lock screen. Shown exactly while nobody is
    /// logged in or the session is locked (the curtain); never hidden by
    /// `Escape`, an outside press or a workspace switch, and not relaunched
    /// when the account changes.
    #[serde(default)]
    pub greeter: bool,
    /// E6: what the surface may set for itself beyond its starting values
    /// (`WindowSelf.SetShellProperties`). A starting value is itself a grant
    /// (the entry is the admin's, SEC1); these widen what the surface may
    /// change to. See [`ShellSurfaceSpec::ceiling`].
    #[serde(default)]
    pub grants: Grants,
    /// E6: which keys it receives -- `"none"`, `"on_demand"` or
    /// `"exclusive"`; absent is today's rule (a `toggle` surface takes every
    /// key while shown, any other none). A string, like `anchor` and `layer`.
    #[serde(default)]
    pub keyboard: Option<String>,
    /// E6: whether presses reach it -- `"normal"` or `"none"`; absent is
    /// today's rule (a `fill` surface, the wallpaper, takes none).
    #[serde(default)]
    pub pointer: Option<String>,
    /// G4b: whose cursor shows over it -- `"arrow"` (the arrow, but for the
    /// I-beam over text; the default) or `"app"` (whatever the surface's app
    /// asks for, as over a window). Every shell surface is a libcosmic app
    /// whose toolkit asks for a hand over each button and resize arrows at its
    /// own edges; neither belongs on the panel, the dock, the launcher or the
    /// greeter, and the I-beam in their text fields gets through either way.
    #[serde(default)]
    pub cursor: Option<String>,
    /// E6: shown at launch; absent is today's rule (a `toggle` surface
    /// starts hidden, any other shown).
    #[serde(default)]
    pub visible: Option<bool>,
    /// F5: how long showing and hiding fade, in milliseconds (before
    /// `duration_scale`); absent is [`DEFAULT_FADE_MS`]. The on-screen
    /// display appears at once (0) and fades out over a second (1000).
    #[serde(default)]
    pub show_fade_ms: Option<u32>,
    #[serde(default)]
    pub hide_fade_ms: Option<u32>,
}

/// F5: a shell surface's show and hide fade when its entry names none (E4's
/// launcher fade).
pub const DEFAULT_FADE_MS: u32 = 120;

/// E6: which keys a shell surface receives. A level: a grant is the highest
/// a surface may use, and it may use anything below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum KeyboardMode {
    /// None (the panel, the dock, an on-screen display).
    #[default]
    None,
    /// Every key after the user presses on the surface, until a press
    /// elsewhere, an activation, hiding, or the curtain.
    OnDemand,
    /// Every key while shown (the launcher, the greeter).
    Exclusive,
}

impl KeyboardMode {
    /// The configuration's name (case-insensitive); unknown is `None`.
    pub fn parse(value: &str) -> Option<KeyboardMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "none" => Some(KeyboardMode::None),
            "on_demand" => Some(KeyboardMode::OnDemand),
            "exclusive" => Some(KeyboardMode::Exclusive),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            KeyboardMode::None => "none",
            KeyboardMode::OnDemand => "on_demand",
            KeyboardMode::Exclusive => "exclusive",
        }
    }
}

/// E6: whether presses reach a shell surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PointerMode {
    #[default]
    Normal,
    /// No hit rect: presses reach what is beneath.
    None,
}

impl PointerMode {
    /// The configuration's name (case-insensitive); unknown is `None`.
    pub fn parse(value: &str) -> Option<PointerMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(PointerMode::Normal),
            "none" => Some(PointerMode::None),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PointerMode::Normal => "normal",
            PointerMode::None => "none",
        }
    }
}

/// E6: what a shell surface may set for itself beyond the ordinary
/// (e6_shell_surface_properties.md §2.1). All off by default.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Grants {
    /// The `overlay` layer, above fullscreen windows.
    #[serde(default)]
    pub overlay: bool,
    /// The highest keyboard mode it may use: `"none"` (the default),
    /// `"on_demand"` or `"exclusive"`. Unknown is `none`, the safe side.
    #[serde(default)]
    pub keyboard: String,
    /// The largest exclusive zone it may set, in config units (scaled with
    /// the rest of the entry). Never more than [`ZONE_CEILING`] of the display.
    #[serde(default)]
    pub max_zone: u32,
    /// Pointer mode `none`.
    #[serde(default)]
    pub pointer_through: bool,
}

impl Grants {
    /// The keyboard grant as a level.
    pub fn keyboard_level(&self) -> KeyboardMode {
        KeyboardMode::parse(&self.keyboard).unwrap_or_default()
    }
}

/// E6: the most a surface may reserve, as a fraction of the display along
/// its axis, whatever its grant (operator, 2026-11-25).
pub const ZONE_CEILING: f32 = 0.25;

/// E6: a surface's request, in device pixels (the caller scales the
/// client's logical values once, as the configuration is scaled).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropertyRequest {
    pub anchor: Option<Anchor>,
    pub layer: Option<Layer>,
    pub margin: Option<u32>,
    pub exclusive_zone: Option<u32>,
    pub keyboard: Option<KeyboardMode>,
    pub pointer: Option<PointerMode>,
    pub visible: Option<bool>,
}

/// E6: why a request was refused, whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The named field asks for what the entry does not grant.
    NotGranted(&'static str),
    /// The named field is meaningless here.
    Invalid(&'static str),
    /// A surface that takes every key showing itself.
    NotSelfShown,
}

/// E6: the result of an accepted request: the new effective spec, and the
/// visibility to apply if the request set one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub spec: ShellSurfaceSpec,
    pub visible: Option<bool>,
}

/// E6: apply a surface's request to its effective spec `current`, within
/// `ceiling` (its configured entry's, [`ShellSurfaceSpec::ceiling`]).
/// `axis_length` is the display's length along an anchor's axis, device
/// pixels; `shown` whether the surface is shown now. All or nothing.
pub fn apply(
    current: &ShellSurfaceSpec,
    ceiling: &Grants,
    axis_length: impl Fn(Anchor) -> u32,
    shown: bool,
    request: &PropertyRequest,
) -> Result<Accepted, Refusal> {
    let mut spec = current.clone();
    if let Some(anchor) = request.anchor {
        // SEC3 §3: any edge; `fill` and `center` cover the display (or its
        // middle) and are only ever configured, so asking for one is a
        // no-op at best.
        if matches!(anchor, Anchor::Fill | Anchor::Center) && anchor != current.anchor() {
            return Err(Refusal::Invalid("anchor"));
        }
        spec.anchor = anchor.name().to_string();
    }
    if let Some(layer) = request.layer {
        if layer == Layer::App {
            return Err(Refusal::Invalid("layer"));
        }
        if layer == Layer::Overlay && !ceiling.overlay {
            return Err(Refusal::NotGranted("layer"));
        }
        spec.layer = layer.name().to_string();
    }
    // The display's quarter along the axis of the anchor in force after
    // this request: the most a zone or (SEC3 §3) a margin may be.
    let hard = (axis_length(spec.anchor()) as f32 * ZONE_CEILING) as u32;
    if let Some(margin) = request.margin {
        if margin > hard {
            return Err(Refusal::Invalid("margin"));
        }
        spec.margin = margin;
    } else if request.anchor.is_some() && spec.margin > hard {
        return Err(Refusal::Invalid("margin"));
    }
    if let Some(zone) = request.exclusive_zone {
        let anchor = spec.anchor();
        if zone > 0 && matches!(anchor, Anchor::Fill | Anchor::Center) {
            return Err(Refusal::Invalid("exclusive_zone"));
        }
        if zone > ceiling.max_zone.min(hard) {
            return Err(Refusal::NotGranted("exclusive_zone"));
        }
        spec.exclusive_zone = Some(zone);
    } else if request.anchor.is_some() && spec.reserve() > 0 {
        // SEC3 §3: a move to another edge keeps the zone it had, checked
        // against the new edge's ceiling.
        let zone = spec.exclusive_zone.unwrap_or(spec.size);
        if zone > ceiling.max_zone.min(hard) {
            return Err(Refusal::NotGranted("exclusive_zone"));
        }
    }
    if let Some(keyboard) = request.keyboard {
        if keyboard > ceiling.keyboard_level() {
            return Err(Refusal::NotGranted("keyboard"));
        }
        spec.keyboard = Some(keyboard.name().to_string());
    }
    if let Some(pointer) = request.pointer {
        if pointer == PointerMode::None && !ceiling.pointer_through {
            return Err(Refusal::NotGranted("pointer"));
        }
        spec.pointer = Some(pointer.name().to_string());
    }
    if request.visible == Some(true) && !shown && spec.keyboard_mode() == KeyboardMode::Exclusive {
        return Err(Refusal::NotSelfShown);
    }
    Ok(Accepted { spec, visible: request.visible })
}

/// What a live reload can change without a relaunch (`geometry_key`).
type GeometryKey = (
    (String, String, u32, Option<u32>, u32, String, String, bool),
    (
        Grants,
        Option<String>,
        Option<String>,
        Option<bool>,
        Option<u32>,
        Option<u32>,
        Option<String>,
    ),
);

fn default_autohide() -> String {
    "never".to_string()
}

fn default_shell_background() -> String {
    // C14: the header colour (`config::shell_backdrop`), so a panel matches a
    // focused title bar with or without a theme.
    "theme".to_string()
}

fn default_anchor() -> String {
    "top".to_string()
}

fn default_layer() -> String {
    "top".to_string()
}

fn default_size() -> u32 {
    32
}

impl ShellSurfaceSpec {
    /// U5: the collection it runs in.
    pub fn collection(&self) -> &str {
        if self.collection.is_empty() { "shell" } else { &self.collection }
    }

    pub fn anchor(&self) -> Anchor {
        Anchor::parse(&self.anchor).unwrap_or_default()
    }

    /// E6: which keys it receives -- its own setting, else today's rule.
    pub fn keyboard_mode(&self) -> KeyboardMode {
        let rule = if self.toggle { KeyboardMode::Exclusive } else { KeyboardMode::None };
        self.keyboard.as_deref().and_then(KeyboardMode::parse).unwrap_or(rule)
    }

    /// E6: whether presses reach it -- its own setting, else today's rule.
    pub fn pointer_mode(&self) -> PointerMode {
        let rule = if self.fills_display() { PointerMode::None } else { PointerMode::Normal };
        self.pointer.as_deref().and_then(PointerMode::parse).unwrap_or(rule)
    }

    /// G4b: its cursor policy -- its own setting, else the rule above.
    pub fn cursor_policy(&self) -> crate::render::hover::CursorPolicy {
        use crate::render::hover::CursorPolicy;
        match self.cursor.as_deref() {
            Some("app") => CursorPolicy::App,
            _ => CursorPolicy::Arrow,
        }
    }

    /// E6: shown at launch -- its own setting, else today's rule.
    pub fn starts_shown(&self) -> bool {
        self.visible.unwrap_or(!self.toggle)
    }

    /// F5: how long showing (`true`) or hiding fades, milliseconds.
    pub fn fade_ms(&self, showing: bool) -> u32 {
        let own = if showing { self.show_fade_ms } else { self.hide_fade_ms };
        own.unwrap_or(DEFAULT_FADE_MS)
    }

    /// E6: the most this entry lets its surface set: its grants, widened by
    /// its own starting values -- what the admin wrote, the surface may
    /// keep (and go back to).
    pub fn ceiling(&self) -> Grants {
        Grants {
            overlay: self.grants.overlay || self.layer() == Layer::Overlay,
            keyboard: self.grants.keyboard_level().max(self.keyboard_mode()).name().to_string(),
            max_zone: self.grants.max_zone.max(self.exclusive_zone.unwrap_or(self.size)),
            pointer_through: self.grants.pointer_through
                || self.pointer_mode() == PointerMode::None,
        }
    }

    /// The stacking band. Defaults to [`Layer::Top`] — the band a panel wants,
    /// and never [`Layer::App`], which is the window default and deliberately
    /// not requestable (see [`Layer::parse`]).
    pub fn layer(&self) -> Layer {
        Layer::parse(&self.layer).unwrap_or(Layer::Top)
    }

    /// E3: the auto-hide policy. An unparseable value is `Never`, the safe
    /// direction -- a surface that is always shown is at worst in the way.
    pub fn autohide(&self) -> Autohide {
        Autohide::parse(&self.autohide).unwrap_or_default()
    }

    /// E3: this spec with a client-reported size folded into `size`, so every
    /// depth-derived quantity (`reserve`, `extent`, placement) reads one
    /// field. The length along the edge is *not* a spec property -- it
    /// travels beside the spec into [`place_all`] -- because the spec is the
    /// config's document and the length is the client's.
    pub fn with_reported(&self, reported: Option<ShellSize>) -> ShellSurfaceSpec {
        match reported {
            Some(size) => ShellSurfaceSpec { size: size.depth(self.anchor()), ..self.clone() },
            None => self.clone(),
        }
    }

    /// The strut this surface contributes while it is running: its exclusive
    /// zone plus its margin, or nothing at all when the zone is 0 -- or when
    /// the surface auto-hides (E3), since a surface windows are meant to
    /// cover cannot also push them away.
    pub fn reserve(&self) -> u32 {
        if matches!(self.anchor(), Anchor::Fill | Anchor::Center) || self.autohide().hides() {
            return 0;
        }
        let zone = self.exclusive_zone.unwrap_or(self.size);
        if zone == 0 { 0 } else { zone.saturating_add(self.margin) }
    }

    /// G5: whether this surface is the display-covering kind. The one anchor
    /// that is not an edge, asked by name where the difference matters (the
    /// hit list, the theme's backdrop overlay) rather than matched on.
    pub fn fills_display(&self) -> bool {
        self.anchor() == Anchor::Fill
    }

    /// The pixels this surface actually occupies along its anchored axis.
    /// Distinct from [`Self::reserve`]: a zero-zone overlay still covers
    /// pixels that an adjacent-edge surface must not draw under.
    pub fn extent(&self) -> u32 {
        self.size.saturating_add(self.margin)
    }

    /// The fields a live config reload can change **without restarting the
    /// component**. A change confined to these is a
    /// [`SurfaceAction::Reconfigure`]; only the URL forces a relaunch.
    ///
    /// E2 added `background` here, and its absence was a real bug rather than
    /// a tidiness point: a colour edit changed the spec but matched the key,
    /// so `diff` emitted **no action at all**, the stored spec was never
    /// replaced, and `layout_shell_surfaces` went on painting the old colour.
    /// The name is now about *reconfiguration* rather than geometry, because
    /// that is what it has always decided.
    fn geometry_key(&self) -> GeometryKey {
        (
            (
                self.anchor.clone(),
                self.layer.clone(),
                self.size,
                self.exclusive_zone,
                self.margin,
                self.background.clone(),
                self.autohide.clone(),
                self.toggle,
            ),
            // E6: a change to these is a reconfiguration too.
            (
                self.grants.clone(),
                self.keyboard.clone(),
                self.pointer.clone(),
                self.visible,
                self.show_fade_ms,
                self.hide_fade_ms,
                // G4b: without it an edit to `cursor` emitted no action and
                // the stored spec was never replaced (E2's `background` bug).
                self.cursor.clone(),
            ),
        )
    }
}

/// The component-collection child name for a spec: its explicit `name`, else
/// one derived from the URL's manifest stem.
///
/// Component names allow `[a-z0-9-_.]`, so everything else is folded to `-`.
/// An empty result would be rejected by the framework, so it falls back to a
/// fixed name — one unusable surface beats a launch loop against a name the
/// framework will never accept.
pub fn child_name(spec: &ShellSurfaceSpec) -> String {
    let raw = if !spec.name.is_empty() {
        spec.name.clone()
    } else {
        let after_meta = spec.url.rsplit("#meta/").next().unwrap_or(&spec.url);
        after_meta.trim_end_matches(".cm").to_string()
    };
    let cleaned: String = raw
        .to_ascii_lowercase()
        .chars()
        .map(
            |c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' },
        )
        .collect();
    if cleaned.is_empty() { "shell-surface".to_string() } else { cleaned }
}

/// The rect one surface occupies.
///
/// `reserved` carries the extents already claimed by top/bottom-anchored
/// surfaces: top and bottom span the full display width and ignore it,
/// left and right span the height *between* those reservations. That is the
/// whole of corner ownership, and it is why this takes a `Struts` rather than
/// four numbers.
///
/// E3: `length` is a client-reported extent along the edge. `None` is E1's
/// full-edge strip; `Some(n)` is a surface `n` long (clamped to the span the
/// corner pass left) **centred** in that span -- the dock's pill. Centring
/// rather than a configurable alignment because a pill is what was asked
/// for, and the one number that would ever be configured here is an offset
/// nobody has needed.
///
/// E4: `work` is the work area (the display inside the struts), which only
/// `Center` reads -- a launcher belongs inside the struts, not under the
/// panel. A centred surface is `length` wide and `size` deep, both clamped
/// to the work area.
pub fn anchored_rect(
    display: Rect,
    work: Rect,
    anchor: Anchor,
    size: u32,
    margin: u32,
    reserved: Struts,
    length: Option<u32>,
) -> Rect {
    if anchor == Anchor::Center {
        let w = length.unwrap_or(0).min(work.w);
        let h = size.min(work.h);
        return Rect {
            x: work.x + ((work.w - w) / 2) as i32,
            y: work.y + ((work.h - h) / 2) as i32,
            w,
            h,
        };
    }
    let size = size.min(match anchor {
        Anchor::Top | Anchor::Bottom => display.h,
        Anchor::Left | Anchor::Right => display.w,
        Anchor::Fill | Anchor::Center => 0,
    });
    // The span along the edge, and where it starts.
    let (span_start, span) = match anchor {
        Anchor::Top | Anchor::Bottom => (display.x, display.w),
        Anchor::Left | Anchor::Right => (
            display.y + reserved.top as i32,
            display.h.saturating_sub(reserved.top.saturating_add(reserved.bottom)),
        ),
        Anchor::Fill | Anchor::Center => (display.x, display.w),
    };
    let (along_start, along) = match length {
        None => (span_start, span),
        Some(n) => {
            let n = n.min(span);
            // An odd remainder lands the extra pixel on the far side, always.
            (span_start + ((span - n) / 2) as i32, n)
        }
    };
    match anchor {
        Anchor::Fill | Anchor::Center => display,
        Anchor::Top => {
            Rect { x: along_start, y: display.y + margin.min(display.h) as i32, w: along, h: size }
        }
        Anchor::Bottom => Rect {
            x: along_start,
            y: display.y + display.h as i32 - size.saturating_add(margin).min(display.h) as i32,
            w: along,
            h: size,
        },
        Anchor::Left => {
            Rect { x: display.x + margin.min(display.w) as i32, y: along_start, w: size, h: along }
        }
        Anchor::Right => Rect {
            x: display.x + display.w as i32 - size.saturating_add(margin).min(display.w) as i32,
            y: along_start,
            w: size,
            h: along,
        },
    }
}

/// Place every surface against `display`, in two passes so that top and bottom
/// own the corners whatever order the config lists them in.
///
/// `lengths` is parallel to `specs`: a client-reported length along the edge
/// (E3), or `None` for a full-edge strip. Callers with only specs pass an
/// all-`None` slice; the depth half of a reported size is already folded into
/// the spec by [`ShellSurfaceSpec::with_reported`].
///
/// E4: `work` is the work area, read only by a `center` surface.
pub fn place_all(
    display: Rect,
    work: Rect,
    specs: &[ShellSurfaceSpec],
    lengths: &[Option<u32>],
) -> Vec<Rect> {
    debug_assert_eq!(specs.len(), lengths.len());
    let mut reserved = Struts::default();
    for s in specs {
        match s.anchor() {
            Anchor::Top => reserved.top = reserved.top.max(s.extent()),
            Anchor::Bottom => reserved.bottom = reserved.bottom.max(s.extent()),
            _ => {}
        }
    }
    specs
        .iter()
        .zip(lengths.iter().copied().chain(std::iter::repeat(None)))
        .map(|(s, len)| anchored_rect(display, work, s.anchor(), s.size, s.margin, reserved, len))
        .collect()
}

/// Combine the TOML struts with the live surfaces' exclusive zones.
///
/// **MAX, not sum** — two surfaces sharing an edge overlap rather than stack,
/// which is layer-shell's rule for the same case. `live` carries only surfaces
/// the WM currently has a view for, so a crashed surface releases its strut
/// (§7.3) without a state machine.
pub fn effective_struts<'a>(base: Struts, live: impl IntoIterator<Item = (Anchor, u32)>) -> Struts {
    let mut out = base;
    for (anchor, reserve) in live {
        let slot = match anchor {
            Anchor::Top => &mut out.top,
            Anchor::Bottom => &mut out.bottom,
            Anchor::Left => &mut out.left,
            Anchor::Right => &mut out.right,
            // A display-covering or centred surface has no edge to reserve.
            Anchor::Fill | Anchor::Center => continue,
        };
        *slot = (*slot).max(reserve);
    }
    out
}

/// What a config reload must do to one surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceAction {
    /// Not running: create the child and embed its view.
    Launch(ShellSurfaceSpec),
    /// Running, but from a different URL: tear down and start again.
    Relaunch(ShellSurfaceSpec),
    /// Running the right component in the wrong place: move its viewport.
    Reconfigure(ShellSurfaceSpec),
    /// No longer configured: destroy the child.
    Stop(String),
}

/// Diff two `[[shell_surface]]` lists by child name.
///
/// The A4 live-reload contract (§6.3): a surface whose entry did not change is
/// **not** relaunched, and one whose geometry changed is **not** relaunched
/// either. Returned in a stable order — stops first, so a name being reused for
/// a different URL frees the child before the launch that needs it.
pub fn diff(old: &[ShellSurfaceSpec], new: &[ShellSurfaceSpec]) -> Vec<SurfaceAction> {
    let mut out = Vec::new();
    for o in old {
        let name = child_name(o);
        if !new.iter().any(|n| child_name(n) == name) {
            out.push(SurfaceAction::Stop(name));
        }
    }
    for n in new {
        let name = child_name(n);
        match old.iter().find(|o| child_name(o) == name) {
            None => out.push(SurfaceAction::Launch(n.clone())),
            Some(o) if o.url != n.url => out.push(SurfaceAction::Relaunch(n.clone())),
            Some(o) if o.geometry_key() != n.geometry_key() => {
                out.push(SurfaceAction::Reconfigure(n.clone()))
            }
            Some(_) => {}
        }
    }
    out
}

/// Bottom-to-top child order for one frame: the shell bands interleaved with
/// the window frames.
///
/// `shell` is one entry per embedded surface, `windows` is the layout's
/// placement order with each window's *fullscreen* flag.
///
/// The rule is wlr-layer-shell's, and the fullscreen half of it is the reason
/// this function exists rather than a plain "below ++ windows ++ above" split:
///
/// ```text
/// background < bottom < windows < top < FULLSCREEN WINDOW < overlay
/// ```
///
/// A fullscreen window **covers the panel** — that is what fullscreen means,
/// and a video with a bar across its top is simply wrong. It still sits below
/// the `overlay` band, so a notification or a launcher can appear over it.
/// Everything else keeps the A7 order exactly: with no fullscreen window this
/// is `below ++ windows ++ top ++ overlay`, unchanged.
///
/// Note the *geometry* half was never the problem — `display_rect()` ignores
/// struts, so a fullscreen window has always been the right size. Being the
/// right size and being on top are separate questions, and E1 introduced the
/// first thing that could ever be in front of one.
pub fn attach_order<T: Clone>(shell: &[(Layer, T)], windows: &[(T, bool)]) -> Vec<T> {
    let band = |want: &[Layer]| -> Vec<T> {
        let mut v: Vec<(u8, T)> = shell
            .iter()
            .filter(|(l, _)| want.contains(l))
            .map(|(l, t)| (l.rank(), t.clone()))
            .collect();
        v.sort_by_key(|(rank, _)| *rank);
        v.into_iter().map(|(_, t)| t).collect()
    };
    let mut out = band(&[Layer::Background, Layer::Bottom]);
    out.extend(windows.iter().filter(|(_, fs)| !fs).map(|(t, _)| t.clone()));
    out.extend(band(&[Layer::Top]));
    out.extend(windows.iter().filter(|(_, fs)| *fs).map(|(t, _)| t.clone()));
    out.extend(band(&[Layer::Overlay]));
    out
}

/// The complete bottom-to-top order of everything the window manager
/// draws: [`attach_order`], each popup chain spliced in just above its
/// parent ([`super::popup::interleave`]), and the `raised` popups lifted out
/// of their parent's place to just under the `overlay` band.
///
/// The window manager's stacking pass (`viewport.rs::restack`) attaches
/// this order and keeps it, and the pointer hit list reads the same kept
/// order front to back, so what takes a press is always what is on screen
/// there. (The hit list used to be its own list, "popups, then `top` and
/// `overlay`, then windows", which did not know the fullscreen rule: a
/// fullscreen browser covered the panel on screen while the panel, hidden
/// under it, took every press in its strip.)
///
/// `raised` is how a notification shows over a fullscreen window: a toast is
/// a sticky popup of the panel's notifications applet, so in its parent's
/// place it is in the `top` band, which a fullscreen window covers. Lifted,
/// it is over every window, fullscreen or not, and still under the launcher
/// and the on-screen display. A raised popup keeps its own chain above it,
/// and is dropped like any popup when its parent is not drawn.
///
/// `shell` and `windows` are as [`attach_order`] takes them (windows
/// bottom-to-top, each with its fullscreen flag); `popup_chains` is
/// (popup, parent) in creation order.
pub fn stack_order<T: Clone + Eq + std::hash::Hash>(
    shell: &[(Layer, T)],
    windows: &[(T, bool)],
    popup_chains: &[(T, T)],
    raised: &[T],
) -> Vec<T> {
    let base = attach_order(shell, windows);
    // `attach_order` ends with the whole `overlay` band.
    let overlay = shell.iter().filter(|(l, _)| *l == Layer::Overlay).count();
    let split = base.len() - overlay;
    // Only a raised popup whose parent is drawn is lifted; one whose parent
    // is a popup (raised or not) stays in that chain, which moves with it.
    let lifted: Vec<&T> = popup_chains
        .iter()
        .filter(|(child, parent)| raised.contains(child) && base.contains(parent))
        .map(|(child, _)| child)
        .collect();
    let mut roots = base[..split].to_vec();
    roots.extend(lifted.iter().map(|t| (*t).clone()));
    roots.extend(base[split..].iter().cloned());
    let rest: Vec<(T, T)> =
        popup_chains.iter().filter(|(child, _)| !lifted.contains(&child)).cloned().collect();
    super::popup::interleave(&roots, &rest)
}

/// When to relaunch a crashed surface (§7.5): the shared policy, with no
/// limit -- a shell surface is always relaunched.
pub use camellia_relaunch::RelaunchPolicy;

/// How much longer to launch nothing, `gone_for_ms` after the accounts daemon
/// went away (`None`: it has not).
///
/// The daemon goes first when the session ends, and its going is what makes
/// the window manager want to launch: settings fall back to the machine's, and
/// surfaces the framework is stopping look crashed. A child created then is
/// not in the framework's shutdown plan; its first connection to the window
/// manager waits for a start queued behind the stop, which waits for the
/// child (h7_wm_restart.md §9). A daemon that only crashed delays a
/// relaunch by this long and no more.
pub fn launch_hold(gone_for_ms: Option<u64>) -> Option<u64> {
    const HOLD_MS: u64 = 10_000;
    HOLD_MS.checked_sub(gone_for_ms?).filter(|&left| left > 0)
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_launched_for_a_while_after_the_accounts_daemon_goes() {
        assert_eq!(launch_hold(None), None, "it is there, or never was");
        assert_eq!(launch_hold(Some(0)), Some(10_000));
        assert_eq!(launch_hold(Some(9_999)), Some(1));
        assert_eq!(launch_hold(Some(10_000)), None, "only a crash: launch again");
        assert_eq!(launch_hold(Some(60_000)), None);
    }

    /// The pointer's view of [`stack_order`]: front first.
    fn hit_order<T: Clone + Eq + std::hash::Hash>(
        shell: &[(Layer, T)],
        windows: &[(T, bool)],
        chains: &[(T, T)],
        raised: &[T],
    ) -> Vec<T> {
        let mut order = stack_order(shell, windows, chains, raised);
        order.reverse();
        order
    }

    fn display() -> Rect {
        Rect { x: 0, y: 0, w: 1920, h: 1080 }
    }

    fn spec(anchor: &str, size: u32, zone: Option<u32>, margin: u32) -> ShellSurfaceSpec {
        ShellSurfaceSpec {
            url: format!("fuchsia-pkg://fuchsia.com/p#meta/{anchor}_bar.cm"),
            name: String::new(),
            anchor: anchor.to_string(),
            layer: "top".to_string(),
            size,
            exclusive_zone: zone,
            margin,
            background: default_shell_background(),
            autohide: default_autohide(),
            toggle: false,
            collection: String::new(),
            greeter: false,
            // E6: today's rules (keyboard by `toggle`, pointer by `fill`).
            grants: Default::default(),
            keyboard: None,
            pointer: None,
            visible: None,
            show_fade_ms: None,
            hide_fade_ms: None,
            cursor: None,
        }
    }

    fn place(display: Rect, specs: &[ShellSurfaceSpec]) -> Vec<Rect> {
        place_all(display, display, specs, &vec![None; specs.len()])
    }

    /// G4b: every shell surface shows the arrow (the I-beam passes) unless
    /// its entry asks for the app's cursor; and an edit to `cursor` is a live
    /// reconfiguration, not silently dropped.
    #[test]
    fn cursor_policy_is_the_arrow_unless_asked() {
        use crate::render::hover::CursorPolicy;
        let panel = spec("top", 36, None, 0);
        assert_eq!(panel.cursor_policy(), CursorPolicy::Arrow);
        let launcher = ShellSurfaceSpec { toggle: true, ..panel.clone() };
        assert_eq!(launcher.cursor_policy(), CursorPolicy::Arrow);
        let chosen = ShellSurfaceSpec { cursor: Some("app".into()), ..panel.clone() };
        assert_eq!(chosen.cursor_policy(), CursorPolicy::App);
        let actions = diff(&[panel], &[chosen]);
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], SurfaceAction::Reconfigure { .. }), "got {:?}", actions[0]);
    }

    #[test]
    fn a_background_change_is_a_reconfigure_not_a_relaunch() {
        // E2: `background` is deliberately outside `geometry_key`, so a colour
        // edit must not restart the component -- the panel keeps running and
        // the window manager repaints its filled rect. Worth pinning, because
        // "not in the key" and "handled correctly" are different claims and
        // only the second one matters.
        let before = spec("top", 36, None, 0);
        let mut after = before.clone();
        after.background = "#ff0000".to_string();
        let actions = diff(&[before], &[after]);
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0], SurfaceAction::Reconfigure { .. }), "got {:?}", actions[0]);
    }

    // --- §6.1 anchored_rect -------------------------------------------

    #[test]
    fn anchor_parses_case_insensitively_and_rejects_junk() {
        assert_eq!(Anchor::parse("top"), Some(Anchor::Top));
        assert_eq!(Anchor::parse("  BOTTOM "), Some(Anchor::Bottom));
        assert_eq!(Anchor::parse("Left"), Some(Anchor::Left));
        assert_eq!(Anchor::parse("right"), Some(Anchor::Right));
        assert_eq!(Anchor::parse("centre"), Some(Anchor::Center), "E4: both spellings");
        assert_eq!(Anchor::parse("middle"), None);
        assert_eq!(Anchor::parse(""), None);
    }

    #[test]
    fn top_and_bottom_span_the_full_width() {
        let d = display();
        let t = anchored_rect(d, d, Anchor::Top, 32, 0, Struts::default(), None);
        assert_eq!(t, Rect { x: 0, y: 0, w: 1920, h: 32 });
        let b = anchored_rect(d, d, Anchor::Bottom, 48, 0, Struts::default(), None);
        assert_eq!(b, Rect { x: 0, y: 1032, w: 1920, h: 48 });
    }

    #[test]
    fn left_and_right_span_the_height_between_the_horizontal_edges() {
        let d = display();
        let reserved = Struts::new(32, 48, 0, 0);
        let l = anchored_rect(d, d, Anchor::Left, 64, 0, reserved, None);
        assert_eq!(l, Rect { x: 0, y: 32, w: 64, h: 1000 });
        let r = anchored_rect(d, d, Anchor::Right, 64, 0, reserved, None);
        assert_eq!(r, Rect { x: 1856, y: 32, w: 64, h: 1000 });
    }

    /// §7.3 — the corner rule, stated as a property: a top bar and a left bar
    /// must not overlap, and the top bar is the one that reaches the corner.
    #[test]
    fn top_wins_the_corner_over_left() {
        let specs = vec![spec("left", 64, None, 0), spec("top", 32, None, 0)];
        let rects = place(display(), &specs);
        let (left, top) = (rects[0], rects[1]);
        assert_eq!(top.x, 0, "the top bar reaches the left edge");
        assert_eq!(left.y, 32, "the left bar starts below the top bar");
        assert!(left.y >= top.y + top.h as i32, "left overlaps the corner: {left:?} {top:?}");
    }

    /// A zero-*zone* overlay still owns its pixels: `place_all` reserves the
    /// geometric extent, not the strut.
    #[test]
    fn a_zero_zone_top_overlay_still_pushes_a_left_bar_down() {
        let specs = vec![spec("left", 64, None, 0), spec("top", 32, Some(0), 0)];
        let rects = place(display(), &specs);
        assert_eq!(rects[0].y, 32);
    }

    #[test]
    fn margin_insets_from_the_anchored_edge() {
        let d = display();
        assert_eq!(anchored_rect(d, d, Anchor::Top, 32, 8, Struts::default(), None).y, 8);
        let b = anchored_rect(d, d, Anchor::Bottom, 32, 8, Struts::default(), None);
        assert_eq!(b.y, 1080 - 40);
        assert_eq!(anchored_rect(d, d, Anchor::Left, 32, 8, Struts::default(), None).x, 8);
        assert_eq!(anchored_rect(d, d, Anchor::Right, 32, 8, Struts::default(), None).x, 1920 - 40);
    }

    /// Degenerate sizes must not produce a rect bigger than the display or a
    /// wrapped `u32`.
    #[test]
    fn oversized_and_zero_surfaces_stay_inside_the_display() {
        let d = display();
        let huge = anchored_rect(d, d, Anchor::Top, 99_999, 0, Struts::default(), None);
        assert_eq!(huge.h, 1080);
        let zero = anchored_rect(d, d, Anchor::Top, 0, 0, Struts::default(), None);
        assert_eq!(zero.h, 0);
        let over = anchored_rect(d, d, Anchor::Left, 32, 0, Struts::new(900, 900, 0, 0), None);
        assert_eq!(over.h, 0, "reservations exceeding the display clamp to zero");
    }

    #[test]
    fn a_non_zero_origin_display_is_honoured() {
        let d = Rect { x: 100, y: 50, w: 800, h: 600 };
        assert_eq!(anchored_rect(d, d, Anchor::Top, 20, 0, Struts::default(), None).y, 50);
        assert_eq!(anchored_rect(d, d, Anchor::Bottom, 20, 0, Struts::default(), None).y, 630);
        assert_eq!(anchored_rect(d, d, Anchor::Right, 20, 0, Struts::default(), None).x, 880);
    }

    // --- §6.2 effective_struts ----------------------------------------

    #[test]
    fn zones_combine_with_toml_struts_by_max_per_edge() {
        let base = Struts::new(10, 0, 0, 0);
        let out = effective_struts(base, [(Anchor::Top, 32), (Anchor::Bottom, 24)]);
        assert_eq!(out, Struts::new(32, 24, 0, 0));

        // The TOML value wins when it is larger.
        let out = effective_struts(Struts::new(64, 0, 0, 0), [(Anchor::Top, 32)]);
        assert_eq!(out.top, 64);
    }

    #[test]
    fn two_surfaces_on_one_edge_overlap_rather_than_stack() {
        let out = effective_struts(Struts::default(), [(Anchor::Top, 32), (Anchor::Top, 48)]);
        assert_eq!(out.top, 48, "MAX, not sum");
    }

    #[test]
    fn a_zero_zone_surface_reserves_nothing() {
        assert_eq!(spec("top", 32, Some(0), 4).reserve(), 0);
        assert_eq!(spec("top", 32, None, 0).reserve(), 32);
        assert_eq!(spec("top", 32, Some(20), 4).reserve(), 24, "the margin is reserved too");
        let out = effective_struts(Struts::default(), [(Anchor::Top, 0)]);
        assert_eq!(out, Struts::default());
    }

    /// §7.3 — a surface that is not live contributes nothing, so removing it
    /// from `live` restores the work area exactly.
    #[test]
    fn removal_restores_the_work_area() {
        let base = Struts::new(0, 0, 0, 0);
        let with = effective_struts(base, [(Anchor::Top, 32)]);
        let without = effective_struts(base, []);
        assert_eq!(with.apply(display()), Rect { x: 0, y: 32, w: 1920, h: 1048 });
        assert_eq!(without.apply(display()), display());
    }

    /// A6 composition: the maximize rect is `work_area`, so a strut change
    /// moves it. Pinned here as well as in states.rs because this is the
    /// property E1 exists to deliver.
    #[test]
    fn maximized_rect_tracks_a_strut_change() {
        let work = effective_struts(Struts::default(), [(Anchor::Top, 32)]).apply(display());
        assert_eq!(super::super::states::maximized_rect(work), work);
        let grown = effective_struts(Struts::default(), [(Anchor::Top, 64)]).apply(display());
        assert_eq!(super::super::states::maximized_rect(grown).y, 64);
        assert_eq!(super::super::states::maximized_rect(grown).h, 1016);
    }

    #[test]
    fn absurd_struts_clamp_instead_of_wrapping() {
        let work = Struts::new(2000, 2000, 5000, 5000).apply(display());
        assert_eq!(work.w, 0);
        assert_eq!(work.h, 0);
    }

    // --- §6.3 config diff ---------------------------------------------

    #[test]
    fn child_name_is_derived_from_the_manifest_stem() {
        let s = spec("top", 32, None, 0);
        assert_eq!(child_name(&s), "top_bar");
        let mut named = s.clone();
        named.name = "Panel One".to_string();
        assert_eq!(child_name(&named), "panel-one", "illegal characters fold to '-'");
        let mut bare = s.clone();
        bare.url = String::new();
        assert_eq!(child_name(&bare), "shell-surface");
    }

    #[test]
    fn an_unchanged_surface_is_not_relaunched() {
        let a = vec![spec("top", 32, None, 0)];
        assert!(diff(&a, &a).is_empty());
    }

    #[test]
    fn a_geometry_change_reconfigures_rather_than_relaunching() {
        let old = vec![spec("top", 32, None, 0)];
        let new = vec![spec("top", 48, None, 0)];
        assert_eq!(diff(&old, &new), vec![SurfaceAction::Reconfigure(new[0].clone())]);

        // The zone alone is enough -- this is the live-strut QA step.
        let mut zoned = old[0].clone();
        zoned.exclusive_zone = Some(0);
        assert_eq!(diff(&old, &[zoned.clone()]), vec![SurfaceAction::Reconfigure(zoned)]);
    }

    #[test]
    fn a_url_change_relaunches_and_a_removal_stops() {
        let old = vec![spec("top", 32, None, 0)];
        let mut moved = old[0].clone();
        moved.url = "fuchsia-pkg://fuchsia.com/q#meta/top_bar.cm".to_string();
        assert_eq!(diff(&old, &[moved.clone()]), vec![SurfaceAction::Relaunch(moved)]);
        assert_eq!(diff(&old, &[]), vec![SurfaceAction::Stop("top_bar".to_string())]);
        assert_eq!(diff(&[], &old), vec![SurfaceAction::Launch(old[0].clone())]);
    }

    /// Stops are emitted before launches, so a name freed by one entry is
    /// available to the next.
    #[test]
    fn stops_come_before_launches() {
        let old = vec![spec("top", 32, None, 0)];
        let new = vec![spec("bottom", 32, None, 0)];
        let actions = diff(&old, &new);
        assert_eq!(
            actions,
            vec![SurfaceAction::Stop("top_bar".to_string()), SurfaceAction::Launch(new[0].clone())]
        );
    }

    // --- E6: properties a surface sets for itself ------------------------

    fn axis(anchor: Anchor) -> u32 {
        match anchor {
            Anchor::Left | Anchor::Right => 1920,
            _ => 1080,
        }
    }

    fn req() -> PropertyRequest {
        PropertyRequest::default()
    }

    /// Without an E6 field, an entry behaves exactly as before E6.
    #[test]
    fn fades_default_to_the_launchers_and_an_entry_may_name_its_own() {
        let plain = spec("bottom", 0, Some(0), 0);
        assert_eq!((plain.fade_ms(true), plain.fade_ms(false)), (DEFAULT_FADE_MS, DEFAULT_FADE_MS));
        let osd = ShellSurfaceSpec { show_fade_ms: Some(0), hide_fade_ms: Some(1000), ..plain };
        assert_eq!((osd.fade_ms(true), osd.fade_ms(false)), (0, 1000));
    }

    #[test]
    fn the_defaults_are_todays_rules() {
        let panel = spec("top", 36, Some(36), 0);
        assert_eq!(panel.keyboard_mode(), KeyboardMode::None);
        assert_eq!(panel.pointer_mode(), PointerMode::Normal);
        assert!(panel.starts_shown());
        let launcher = ShellSurfaceSpec { toggle: true, layer: "overlay".into(), ..panel.clone() };
        assert_eq!(launcher.keyboard_mode(), KeyboardMode::Exclusive);
        assert!(!launcher.starts_shown());
        let wallpaper = ShellSurfaceSpec { anchor: "fill".into(), ..panel };
        assert_eq!(wallpaper.pointer_mode(), PointerMode::None);
    }

    /// What the admin wrote is itself a grant; `grants` only widens it.
    #[test]
    fn the_ceiling_is_the_grants_widened_by_the_starting_values() {
        let panel = spec("top", 36, Some(36), 0);
        assert_eq!(
            panel.ceiling(),
            Grants { max_zone: 36, keyboard: "none".into(), ..Grants::default() }
        );
        let launcher = ShellSurfaceSpec { toggle: true, layer: "overlay".into(), ..panel.clone() };
        let c = launcher.ceiling();
        assert!(c.overlay);
        assert_eq!(c.keyboard_level(), KeyboardMode::Exclusive);
        let osd = ShellSurfaceSpec {
            grants: Grants { overlay: true, pointer_through: true, ..Grants::default() },
            ..spec("bottom", 0, Some(0), 96)
        };
        assert!(osd.ceiling().overlay && osd.ceiling().pointer_through);
        assert_eq!(osd.ceiling().keyboard_level(), KeyboardMode::None);
    }

    #[test]
    fn each_grant_is_refused_without_it_and_accepted_with_it() {
        let plain = spec("bottom", 40, Some(0), 0);
        let none = plain.ceiling();
        let all = Grants {
            overlay: true,
            keyboard: "on_demand".into(),
            max_zone: 100,
            pointer_through: true,
        };
        let cases: [(PropertyRequest, &str); 4] = [
            (PropertyRequest { layer: Some(Layer::Overlay), ..req() }, "layer"),
            (PropertyRequest { keyboard: Some(KeyboardMode::OnDemand), ..req() }, "keyboard"),
            (PropertyRequest { exclusive_zone: Some(60), ..req() }, "exclusive_zone"),
            (PropertyRequest { pointer: Some(PointerMode::None), ..req() }, "pointer"),
        ];
        for (request, field) in cases {
            assert_eq!(apply(&plain, &none, axis, true, &request), Err(Refusal::NotGranted(field)));
            assert!(apply(&plain, &all, axis, true, &request).is_ok(), "{field}");
        }
        // A level: on_demand granted is not exclusive granted.
        let exclusive = PropertyRequest { keyboard: Some(KeyboardMode::Exclusive), ..req() };
        assert_eq!(
            apply(&plain, &all, axis, true, &exclusive),
            Err(Refusal::NotGranted("keyboard"))
        );
    }

    #[test]
    fn a_zone_is_capped_at_a_quarter_of_the_display_whatever_the_grant() {
        let bar = spec("top", 40, Some(0), 0);
        let generous = Grants { max_zone: 5000, ..Grants::default() };
        let at = |zone| PropertyRequest { exclusive_zone: Some(zone), ..req() };
        assert!(apply(&bar, &generous, axis, true, &at(270)).is_ok(), "1080 / 4");
        assert_eq!(
            apply(&bar, &generous, axis, true, &at(271)),
            Err(Refusal::NotGranted("exclusive_zone"))
        );
        let side = spec("left", 40, Some(0), 0);
        assert!(apply(&side, &generous, axis, true, &at(480)).is_ok(), "1920 / 4");
    }

    #[test]
    fn a_zone_for_fill_or_center_is_invalid() {
        let all = Grants { max_zone: 100, ..Grants::default() };
        for anchor in ["fill", "center"] {
            let s = spec(anchor, 0, Some(0), 0);
            let request = PropertyRequest { exclusive_zone: Some(10), ..req() };
            assert_eq!(
                apply(&s, &all, axis, true, &request),
                Err(Refusal::Invalid("exclusive_zone"))
            );
            // Zero is no reservation, and always fine.
            let zero = PropertyRequest { exclusive_zone: Some(0), ..req() };
            assert!(apply(&s, &all, axis, true, &zero).is_ok());
        }
        // SEC3: an edge surface cannot make itself fill or center at all.
        let bar = spec("top", 40, Some(0), 0);
        let both =
            PropertyRequest { anchor: Some(Anchor::Center), exclusive_zone: Some(10), ..req() };
        assert_eq!(apply(&bar, &all, axis, true, &both), Err(Refusal::Invalid("anchor")));
    }

    /// SEC3 §3: any edge, never fill or center by request (unless it is
    /// already that).
    #[test]
    fn a_surface_moves_between_edges_but_never_to_fill_or_center() {
        let dock = spec("bottom", 48, Some(0), 8);
        for edge in [Anchor::Top, Anchor::Left, Anchor::Right, Anchor::Bottom] {
            let r = PropertyRequest { anchor: Some(edge), ..req() };
            assert_eq!(apply(&dock, &dock.ceiling(), axis, true, &r).unwrap().spec.anchor(), edge);
        }
        for cover in [Anchor::Fill, Anchor::Center] {
            let r = PropertyRequest { anchor: Some(cover), ..req() };
            assert_eq!(
                apply(&dock, &dock.ceiling(), axis, true, &r),
                Err(Refusal::Invalid("anchor"))
            );
        }
        let wallpaper = spec("fill", 0, Some(0), 0);
        let same = PropertyRequest { anchor: Some(Anchor::Fill), ..req() };
        assert!(
            apply(&wallpaper, &wallpaper.ceiling(), axis, true, &same).is_ok(),
            "its own anchor"
        );
    }

    /// SEC3 §3: a margin is at most a quarter of the display along the
    /// axis, and the strut and placement sums cannot overflow.
    #[test]
    fn a_margin_is_capped_and_never_overflows() {
        let bar = spec("top", 36, Some(36), 0);
        let at = |margin| PropertyRequest { margin: Some(margin), ..req() };
        assert!(apply(&bar, &bar.ceiling(), axis, true, &at(270)).is_ok(), "1080 / 4");
        assert_eq!(
            apply(&bar, &bar.ceiling(), axis, true, &at(271)),
            Err(Refusal::Invalid("margin"))
        );
        assert_eq!(
            apply(&bar, &bar.ceiling(), axis, true, &at(u32::MAX)),
            Err(Refusal::Invalid("margin"))
        );
        // A configured value is not checked, so the sums saturate instead.
        let huge = spec("bottom", 36, Some(36), u32::MAX);
        assert_eq!(huge.reserve(), u32::MAX);
        assert_eq!(huge.extent(), u32::MAX);
        let r = anchored_rect(
            display(),
            display(),
            Anchor::Bottom,
            36,
            u32::MAX,
            Struts::default(),
            None,
        );
        assert_eq!(r.y, 0, "clamped to the display, not wrapped");
    }

    /// SEC3 §3: a move to another edge re-checks the zone it keeps.
    #[test]
    fn a_move_rechecks_the_zone_against_the_new_edge() {
        let generous = Grants { max_zone: 5000, ..Grants::default() };
        let side = spec("left", 400, Some(400), 0);
        let to_top = PropertyRequest { anchor: Some(Anchor::Top), ..req() };
        assert_eq!(
            apply(&side, &generous, axis, true, &to_top),
            Err(Refusal::NotGranted("exclusive_zone")),
            "400 > 1080 / 4"
        );
        let to_right = PropertyRequest { anchor: Some(Anchor::Right), ..req() };
        assert!(apply(&side, &generous, axis, true, &to_right).is_ok(), "400 <= 1920 / 4");
    }

    #[test]
    fn one_refused_field_refuses_all_and_absent_fields_keep_their_values() {
        let bar = spec("top", 40, Some(0), 8);
        let mixed = PropertyRequest { margin: Some(20), layer: Some(Layer::Overlay), ..req() };
        assert_eq!(
            apply(&bar, &bar.ceiling(), axis, true, &mixed),
            Err(Refusal::NotGranted("layer"))
        );
        let moved =
            apply(&bar, &bar.ceiling(), axis, true, &PropertyRequest { margin: Some(20), ..req() })
                .unwrap();
        assert_eq!(moved.spec.margin, 20);
        assert_eq!((moved.spec.anchor.as_str(), moved.spec.layer.as_str()), ("top", "top"));
        assert_eq!(moved.visible, None);
        assert_eq!(
            apply(&bar, &bar.ceiling(), axis, true, &req()).unwrap().spec,
            bar,
            "nothing asked, nothing changed"
        );
    }

    #[test]
    fn the_windows_band_is_never_requestable() {
        let bar = spec("top", 40, Some(0), 0);
        let all = Grants { overlay: true, ..Grants::default() };
        let app = PropertyRequest { layer: Some(Layer::App), ..req() };
        assert_eq!(apply(&bar, &all, axis, true, &app), Err(Refusal::Invalid("layer")));
    }

    /// A surface that takes every key may hide itself, not show itself.
    #[test]
    fn an_exclusive_keyboard_surface_hides_itself_but_never_shows_itself() {
        let launcher = ShellSurfaceSpec {
            toggle: true,
            layer: "overlay".into(),
            ..spec("center", 0, Some(0), 0)
        };
        let c = launcher.ceiling();
        let show = PropertyRequest { visible: Some(true), ..req() };
        let hide = PropertyRequest { visible: Some(false), ..req() };
        assert_eq!(apply(&launcher, &c, axis, false, &show), Err(Refusal::NotSelfShown));
        assert_eq!(apply(&launcher, &c, axis, true, &hide).unwrap().visible, Some(false));
        assert!(apply(&launcher, &c, axis, true, &show).is_ok(), "already shown: no change");
        // An on-screen display (no keyboard) shows and hides itself freely.
        let osd = spec("bottom", 0, Some(0), 96);
        assert_eq!(apply(&osd, &osd.ceiling(), axis, false, &show).unwrap().visible, Some(true));
    }

    // --- §6.4 backoff: camellia_relaunch's own tests ---------------------

    // --- §6.5 band placement -------------------------------------------

    /// The band a surface asks for, and the two defaults that matter: an
    /// unspecified layer is `Top` (what a panel wants), and `app` is not
    /// requestable — a shell surface can never land in the window band.
    #[test]
    fn layer_defaults_to_top_and_app_is_not_requestable() {
        assert_eq!(spec("top", 32, None, 0).layer(), Layer::Top);
        let mut s = spec("top", 32, None, 0);
        s.layer = "background".to_string();
        assert_eq!(s.layer(), Layer::Background);
        s.layer = "app".to_string();
        assert_eq!(s.layer(), Layer::Top, "app falls back to the shell default");
        s.layer = "nonsense".to_string();
        assert_eq!(s.layer(), Layer::Top);
    }

    // --- §6.5 attach order ---------------------------------------------

    /// The ordinary case: a panel is above every window, a wallpaper below
    /// every window, and the windows keep their placement order.
    #[test]
    fn shell_bands_wrap_the_window_frames() {
        let shell = vec![
            (Layer::Top, "panel"),
            (Layer::Background, "wallpaper"),
            (Layer::Overlay, "notification"),
        ];
        let windows = vec![("app_a", false), ("app_b", false)];
        assert_eq!(
            attach_order(&shell, &windows),
            vec!["wallpaper", "app_a", "app_b", "panel", "notification"]
        );
    }

    /// **The hit-test twin of the E1 QA bug.** A fullscreen browser covers
    /// the panel on screen, so a press in the panel's strip is the
    /// browser's (its address bar), never the hidden panel's. The overlay
    /// band and its popups stay in front; the panel's own popups go under
    /// the fullscreen window with the panel, as they are drawn.
    #[test]
    fn a_fullscreen_window_takes_presses_over_the_top_band() {
        let shell = vec![
            (Layer::Background, "wallpaper"),
            (Layer::Bottom, "dock"),
            (Layer::Top, "panel"),
            (Layer::Overlay, "launcher"),
        ];
        let windows = vec![("app_a", false), ("browser", true)];
        let chains = vec![("panel_menu", "panel"), ("launcher_menu", "launcher")];
        assert_eq!(
            hit_order(&shell, &windows, &chains, &[]),
            vec![
                "launcher_menu",
                "launcher",
                "browser",
                "panel_menu",
                "panel",
                "app_a",
                "dock",
                "wallpaper"
            ]
        );
    }

    /// With no fullscreen window the order is the one the hit list has
    /// always had: popups over their parents, `overlay` and `top` over the
    /// windows, `bottom` under them, a submenu before its menu, and the
    /// window raised last before the one below it.
    #[test]
    fn hit_order_without_fullscreen_is_the_band_order_reversed() {
        let shell = vec![(Layer::Bottom, "dock"), (Layer::Top, "panel")];
        let windows = vec![("below", false), ("raised", false)];
        let chains = vec![("menu", "below"), ("submenu", "menu"), ("ghost", "elsewhere")];
        assert_eq!(
            hit_order(&shell, &windows, &chains, &[]),
            vec!["panel", "raised", "submenu", "menu", "below", "dock"],
            "a popup whose parent is not drawn is not hit either"
        );
    }

    /// A toast (a sticky popup of the panel) is raised over a fullscreen
    /// window, for the screen and the pointer alike, and stays under the
    /// `overlay` band; the panel's ordinary menu stays with the panel. A
    /// raised popup's own child comes with it, and one whose parent is not
    /// drawn is dropped.
    #[test]
    fn a_raised_toast_is_over_a_fullscreen_window_and_under_the_overlay() {
        let shell = vec![
            (Layer::Background, "wallpaper"),
            (Layer::Top, "panel"),
            (Layer::Overlay, "launcher"),
        ];
        let windows = vec![("app_a", false), ("browser", true)];
        let chains = vec![
            ("toast", "panel"),
            ("panel_menu", "panel"),
            ("toast_child", "toast"),
            ("orphan", "gone"),
        ];
        let raised = ["toast", "orphan"];
        assert_eq!(
            stack_order(&shell, &windows, &chains, &raised),
            vec![
                "wallpaper",
                "app_a",
                "panel",
                "panel_menu",
                "browser",
                "toast",
                "toast_child",
                "launcher"
            ]
        );
        let hits = hit_order(&shell, &windows, &chains, &raised);
        assert_eq!(&hits[..4], &["launcher", "toast_child", "toast", "browser"]);

        // A raised popup whose parent is a popup stays in its chain, never
        // dropped.
        let nested = vec![("toast", "panel"), ("toast_child", "toast")];
        assert_eq!(
            stack_order(&shell, &windows, &nested, &["toast", "toast_child"]),
            vec!["wallpaper", "app_a", "panel", "browser", "toast", "toast_child", "launcher"]
        );

        // With nothing raised, the toast is with the panel, under the window.
        let flat = stack_order(&shell, &windows, &chains, &[]);
        let at = |x: &str| flat.iter().position(|o| *o == x).unwrap();
        assert!(at("toast") < at("browser"));
    }

    /// **The E1 QA bug.** A fullscreen window must cover the panel — a video
    /// with a bar across its top is wrong — while still sitting below the
    /// `overlay` band so a notification can appear over it. This is
    /// wlr-layer-shell's own rule.
    #[test]
    fn a_fullscreen_window_covers_the_top_band_but_not_the_overlay() {
        let shell = vec![
            (Layer::Background, "wallpaper"),
            (Layer::Top, "panel"),
            (Layer::Overlay, "notification"),
        ];
        let windows = vec![("app_a", false), ("player", true)];
        let order = attach_order(&shell, &windows);
        assert_eq!(order, vec!["wallpaper", "app_a", "panel", "player", "notification"]);

        let at = |x: &str| order.iter().position(|o| *o == x).unwrap();
        assert!(at("player") > at("panel"), "fullscreen must cover the panel");
        assert!(at("player") < at("notification"), "...but not the overlay band");
        assert!(at("app_a") < at("panel"), "a non-fullscreen window stays under it");
    }

    /// Two fullscreen windows (one per workspace, mid-transition) keep their
    /// placement order relative to each other.
    #[test]
    fn fullscreen_windows_keep_their_relative_order() {
        let shell = vec![(Layer::Top, "panel")];
        let windows = vec![("a", true), ("b", false), ("c", true)];
        assert_eq!(attach_order(&shell, &windows), vec!["b", "panel", "a", "c"]);
    }

    /// With no shell surfaces at all the order is exactly the placement order,
    /// fullscreen or not -- so E1 cannot have changed the pre-E1 desktop.
    #[test]
    fn no_shell_surfaces_leaves_the_placement_order_untouched() {
        let shell: Vec<(Layer, &str)> = Vec::new();
        let windows = vec![("a", false), ("b", true), ("c", false)];
        assert_eq!(attach_order(&shell, &windows), vec!["a", "c", "b"]);
    }

    /// A7's checklist step 8, now expressible: a `top`-band surface sorts above
    /// every App window, and a `background` one below, whatever the windows do
    /// among themselves. This is the ordering `layout_tiles` applies to
    /// `viewports_transform`'s children.
    #[test]
    fn a_top_band_surface_sorts_above_every_app_window() {
        let mut entries = vec![
            ("wallpaper", Layer::Background),
            ("app_a", Layer::App),
            ("app_b", Layer::App),
            ("panel", Layer::Top),
            ("notification", Layer::Overlay),
        ];
        entries.sort_by_key(|(_, l)| l.rank());
        let order: Vec<&str> = entries.iter().map(|(id, _)| *id).collect();
        assert_eq!(order, vec!["wallpaper", "app_a", "app_b", "panel", "notification"]);
    }

    // --- G5: Anchor::Fill ---------------------------------------------------

    fn fill_spec() -> ShellSurfaceSpec {
        ShellSurfaceSpec {
            url: "fuchsia-pkg://fuchsia.com/camellia_bg#meta/camellia_bg.cm".into(),
            anchor: "fill".into(),
            layer: "background".into(),
            size: 7,
            margin: 9,
            // A zone a wallpaper must never be allowed to reserve.
            exclusive_zone: Some(500),
            background: String::new(),
            ..Default::default()
        }
    }

    #[test]
    fn fill_covers_the_display_and_ignores_size_and_margin() {
        let display = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        assert_eq!(Anchor::parse("Fill"), Some(Anchor::Fill));
        let r = anchored_rect(display, display, Anchor::Fill, 7, 9, Struts::new(36, 0, 0, 0), None);
        assert_eq!(r, display);
        let spec = fill_spec();
        assert!(spec.fills_display());
        assert_eq!(spec.layer(), Layer::Background);
    }

    #[test]
    fn fill_reserves_nothing_whatever_its_zone_says() {
        let spec = fill_spec();
        assert_eq!(spec.reserve(), 0);
        let live = vec![(spec.anchor(), 500)];
        assert_eq!(effective_struts(Struts::default(), live), Struts::default());
    }

    /// A fill surface listed *first* must not take the corners from a panel:
    /// the corner pass only reserves for top and bottom.
    #[test]
    fn fill_does_not_take_part_in_corner_ownership() {
        let display = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let panel = ShellSurfaceSpec {
            url: "panel".into(),
            anchor: "top".into(),
            size: 36,
            ..Default::default()
        };
        let side = ShellSurfaceSpec {
            url: "side".into(),
            anchor: "left".into(),
            size: 48,
            ..Default::default()
        };
        let rects = place(display, &[fill_spec(), panel, side]);
        assert_eq!(rects[0], display);
        assert_eq!(rects[1], Rect { x: 0, y: 0, w: 1920, h: 36 });
        assert_eq!(rects[2], Rect { x: 0, y: 36, w: 48, h: 1080 - 36 });
    }

    #[test]
    fn a_fill_surface_sorts_into_the_background_band() {
        let order = attach_order(
            &[(Layer::Top, "panel"), (Layer::Background, "bg")],
            &[("w1", false), ("w2", true)],
        );
        assert_eq!(order, vec!["bg", "w1", "panel", "w2"]);
    }

    // --- E3: client-reported size, centring, autohide ---

    #[test]
    fn a_reported_length_is_centred_along_the_edge() {
        let d = display();
        let b = anchored_rect(d, d, Anchor::Bottom, 64, 8, Struts::default(), Some(600));
        assert_eq!(b, Rect { x: 660, y: 1080 - 72, w: 600, h: 64 });
        let reserved = Struts::new(36, 0, 0, 0);
        let l = anchored_rect(d, d, Anchor::Left, 64, 8, reserved, Some(400));
        // Centred in the span *under* the panel, not in the display.
        assert_eq!(l, Rect { x: 8, y: 36 + (1044 - 400) / 2, w: 64, h: 400 });
        let r = anchored_rect(d, d, Anchor::Right, 64, 8, reserved, Some(400));
        assert_eq!(r.x, 1920 - 72);
        assert_eq!(r.y, l.y);
    }

    #[test]
    fn an_odd_remainder_lands_on_the_far_side_every_time() {
        let d = Rect { x: 0, y: 0, w: 101, h: 100 };
        let r = anchored_rect(d, d, Anchor::Bottom, 10, 0, Struts::default(), Some(100));
        assert_eq!((r.x, r.w), (0, 100));
        let r = anchored_rect(d, d, Anchor::Bottom, 10, 0, Struts::default(), Some(98));
        assert_eq!((r.x, r.w), (1, 98));
    }

    #[test]
    fn a_reported_length_is_clamped_to_the_span() {
        for anchor in [Anchor::Top, Anchor::Bottom, Anchor::Left, Anchor::Right] {
            let d = display();
            let reserved = Struts::new(36, 36, 0, 0);
            let full = anchored_rect(d, d, anchor, 40, 0, reserved, None);
            let huge = anchored_rect(d, d, anchor, 40, 0, reserved, Some(1_000_000));
            assert_eq!(full, huge, "{anchor:?}: an oversized length is the full strip");
            let none = anchored_rect(d, d, anchor, 40, 0, reserved, Some(0));
            assert!(none.w == 0 || none.h == 0);
            assert!(none.x >= d.x && none.y >= d.y);
        }
    }

    /// Property: for every anchor, span and length the centred rect is inside
    /// the display and inside the corner pass's span, and the margins either
    /// side differ by at most one pixel.
    #[test]
    fn centring_is_inside_the_span_and_symmetric() {
        let d = Rect { x: 13, y: 7, w: 1000, h: 700 };
        let reserved = Struts::new(30, 50, 0, 0);
        for anchor in [Anchor::Top, Anchor::Bottom, Anchor::Left, Anchor::Right] {
            for len in [0u32, 1, 2, 333, 651, 999, 1000, 1001] {
                let r = anchored_rect(d, d, anchor, 40, 4, reserved, Some(len));
                let (start, span, r0, rl) = match anchor {
                    Anchor::Top | Anchor::Bottom => (d.x, d.w, r.x, r.w),
                    _ => (d.y + 30, 700 - 80, r.y, r.h),
                };
                assert!(r0 >= start, "{anchor:?} {len}");
                assert!(r0 + rl as i32 <= start + span as i32, "{anchor:?} {len}");
                let before = (r0 - start) as u32;
                let after = span - rl - before;
                assert!(before.abs_diff(after) <= 1, "{anchor:?} {len}: {before} vs {after}");
            }
        }
    }

    #[test]
    fn with_reported_folds_the_depth_and_only_the_depth() {
        let bottom = spec("bottom", 0, None, 8);
        let folded = bottom.with_reported(Some(ShellSize { width: 600, height: 64 }));
        assert_eq!(folded.size, 64);
        assert_eq!(folded.margin, 8);
        let left =
            spec("left", 0, None, 8).with_reported(Some(ShellSize { width: 64, height: 600 }));
        assert_eq!(left.size, 64);
        assert_eq!(spec("top", 36, None, 0).with_reported(None).size, 36);
    }

    #[test]
    fn place_all_takes_a_length_per_surface() {
        let panel = spec("top", 36, None, 0);
        let dock =
            spec("bottom", 0, None, 8).with_reported(Some(ShellSize { width: 500, height: 64 }));
        let rects = place_all(display(), display(), &[panel, dock], &[None, Some(500)]);
        assert_eq!(rects[0], Rect { x: 0, y: 0, w: 1920, h: 36 });
        assert_eq!(rects[1], Rect { x: 710, y: 1080 - 72, w: 500, h: 64 });
    }

    #[test]
    fn autohide_parses_and_defaults_to_never() {
        assert_eq!(Autohide::parse(" Dodge "), Some(Autohide::Dodge));
        assert_eq!(Autohide::parse("always"), Some(Autohide::Always));
        assert_eq!(Autohide::parse("never"), Some(Autohide::Never));
        assert_eq!(Autohide::parse("sometimes"), None);
        let mut s = spec("bottom", 64, None, 8);
        assert_eq!(s.autohide(), Autohide::Never);
        s.autohide = "nonsense".into();
        assert_eq!(s.autohide(), Autohide::Never);
    }

    #[test]
    fn a_hiding_surface_reserves_nothing_and_a_never_one_reserves_its_depth() {
        let mut s = spec("bottom", 64, None, 8);
        assert_eq!(s.reserve(), 72);
        s.autohide = "dodge".into();
        assert_eq!(s.reserve(), 0, "a dodging dock cannot push away the windows meant to cover it");
        s.autohide = "always".into();
        assert_eq!(s.reserve(), 0);
        // But it still occupies pixels for corner ownership.
        assert_eq!(s.extent(), 72);
    }

    #[test]
    fn an_autohide_change_is_a_reconfigure_not_a_relaunch() {
        let before = spec("bottom", 64, None, 8);
        let mut after = before.clone();
        after.autohide = "dodge".into();
        let actions = diff(&[before.clone()], &[after.clone()]);
        assert_eq!(actions, vec![SurfaceAction::Reconfigure(after)]);
    }

    // --- E4: a centred, toggleable surface ---

    #[test]
    fn center_is_centred_in_the_work_area_at_the_reported_size() {
        let d = display();
        let work = Rect { x: 0, y: 36, w: 1920, h: 1080 - 36 - 120 };
        let r = anchored_rect(d, work, Anchor::Center, 640, 0, Struts::default(), Some(560));
        assert_eq!(r, Rect { x: 680, y: 36 + (924 - 640) / 2, w: 560, h: 640 });
        // Unreported: an empty rect, still inside the work area.
        let none = anchored_rect(d, work, Anchor::Center, 0, 0, Struts::default(), None);
        assert_eq!((none.w, none.h), (0, 0));
        // Oversized: clamped to the work area.
        let big = anchored_rect(d, work, Anchor::Center, 5000, 0, Struts::default(), Some(5000));
        assert_eq!(big, work);
    }

    #[test]
    fn center_reserves_nothing_and_owns_no_corner() {
        let mut launcher = spec("center", 640, None, 0);
        launcher.toggle = true;
        assert_eq!(launcher.reserve(), 0);
        assert_eq!(Anchor::parse("center"), Some(Anchor::Center));
        let panel = spec("top", 36, None, 0);
        let side = spec("left", 48, None, 0);
        let rects = place_all(
            display(),
            display(),
            &[launcher.clone(), panel, side],
            &[Some(560), None, None],
        );
        assert_eq!(rects[1], Rect { x: 0, y: 0, w: 1920, h: 36 });
        assert_eq!(
            rects[2],
            Rect { x: 0, y: 36, w: 48, h: 1080 - 36 },
            "the launcher took no corner"
        );
        let s = effective_struts(Struts::default(), [(Anchor::Center, 640)]);
        assert_eq!(s, Struts::default());
    }

    #[test]
    fn a_toggle_change_is_a_reconfigure() {
        let before = spec("center", 0, None, 0);
        let mut after = before.clone();
        after.toggle = true;
        assert_eq!(diff(&[before], &[after.clone()]), vec![SurfaceAction::Reconfigure(after)]);
    }
}
