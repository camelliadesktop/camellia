// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The window manager's configuration: the `camellia.settings.Config`
//! sections it reads (layout, scale, struts, theme, animations, input, dock,
//! panel, launcher, workspaces), their serde defaults, the G3 theme overlay,
//! G1's one-time scale multiply and the colour parser.
//!
//! Moved out of `wm.rs` unchanged (A21 step 1); `wm` re-exports it, so every
//! `crate::wm::AppConfig`-style path still resolves.

use fidl_camellia_settings as fsettings;
use log::warn;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LayoutConfig {
    #[serde(default = "default_inner_gap")]
    pub inner_gap: u32,
    #[serde(default = "default_outer_gap")]
    pub outer_gap: u32,
    /// **B11 — live resize.** When true, a window being resized with the mouse
    /// is handed its new size on every layout pass instead of being stretched.
    ///
    /// A1's proxy pins a resizing window's viewport to its start size and
    /// scales the image for the length of the grab, because handing the client
    /// a new size per frame used to tear down and rebuild a three-VMO sysmem
    /// collection per frame. **B11's buffer envelope removes that cost** — a
    /// resize inside the envelope is six Flatland calls and no allocation — so
    /// the client can now repaint crisply at every intermediate size, the way macOS
    /// does.
    ///
    /// Off by default: it is a change in feel, it costs the client a real
    /// repaint per frame instead of a free stretch, and A1's proxy is what
    /// every measurement since has been taken against. Live-reloadable, so it
    /// can be A/B'd on a running desktop.
    #[serde(default)]
    pub live_resize: bool,

    /// A8 phase 2b: how long a client that asked to be consulted has to answer
    /// a close before the window manager stops waiting, in milliseconds.
    ///
    /// Not optional and not unbounded: without it any wedged or hostile client
    /// could make a window unclosable, which is a worse failure than losing
    /// unsaved work. `0` restores the old unconditional close without a
    /// rebuild. Live-reloadable, so it can be tuned against a real confirmation
    /// dialog rather than guessed at.
    #[serde(default = "default_close_deadline_ms")]
    pub close_deadline_ms: u64,

    /// B12a: park a hidden window by **detaching** its frame from the scene
    /// graph rather than translating it off-screen.
    ///
    /// Detachment is the only lever Flatland gives that flips a child's
    /// `ParentViewportStatus`, so it is what lets a minimized or
    /// inactive-workspace client know it is hidden and stop rendering
    /// (client-side **B12b**). On by default; live-reloadable, so the whole
    /// mechanism can be A/B'd on a running desktop the way `live_resize` can.
    #[serde(default = "default_detach_parked")]
    pub detach_parked: bool,
}

fn default_detach_parked() -> bool {
    true
}

fn default_close_deadline_ms() -> u64 {
    crate::layout::closing::DEFAULT_CLOSE_DEADLINE_MS
}

fn default_inner_gap() -> u32 {
    10
}
fn default_outer_gap() -> u32 {
    15
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            inner_gap: default_inner_gap(),
            outer_gap: default_outer_gap(),
            live_resize: false,
            close_deadline_ms: default_close_deadline_ms(),
            detach_parked: default_detach_parked(),
        }
    }
}

/// G1 — the desktop's UI scale.
///
/// `factor` is how many physical pixels one design unit is: every length in
/// `[theme]`, `[layout]`, `[struts]` and `[[shell_surface]]` is written in
/// design units and multiplied by this exactly once, in [`CamelliaWm::
/// load_config`]. Fractional values are the interesting ones (1.2, 1.5).
///
/// **Absolute** (design D2): the platform's `device_pixel_ratio` is
/// compensated away on the WM's own root before this applies, so the number
/// means the same thing on FEMU and on hardware.
///
/// **Startup-only** (design D4): a live reload that changes `factor` warns and
/// keeps the running value. A chrome tile is allocated once at insert, and an
/// application reads its scale once at bootstrap.
// No `Eq`: `factor` is an f32.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ScaleConfig {
    #[serde(default = "default_scale_factor")]
    pub factor: f32,
    /// What to do about a client that does **not** scale itself: `"none"`
    /// (the default) gives it the device rect at 1:1 — small, crisp — and
    /// `"flatland"` gives it a `device / factor` viewport plus a Flatland
    /// scale — right size, soft pixels. A client that has called
    /// `WindowSelf.WatchScale` is exempt from both.
    #[serde(default = "default_content_mode")]
    pub content_mode: String,
}

fn default_scale_factor() -> f32 {
    1.0
}
fn default_content_mode() -> String {
    "none".to_string()
}

impl Default for ScaleConfig {
    fn default() -> Self {
        Self { factor: default_scale_factor(), content_mode: default_content_mode() }
    }
}

impl ScaleConfig {
    /// The validated scale. An unusable value (0, negative, NaN) falls back to
    /// 1.0 rather than failing a config the WM must boot from.
    pub fn ui_scale(&self) -> crate::render::scale::UiScale {
        crate::render::scale::UiScale::new(self.factor)
    }

    /// The content mode, warning once on a spelling nobody implements rather
    /// than silently picking one.
    pub fn mode(&self) -> crate::render::scale::ContentMode {
        match crate::render::scale::ContentMode::parse(&self.content_mode) {
            Some(m) => m,
            None => {
                warn!("G1: unknown [scale] content_mode {:?}; using \"none\"", self.content_mode);
                crate::render::scale::ContentMode::None
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct StrutsConfig {
    #[serde(default)]
    pub top: u32,
    #[serde(default)]
    pub bottom: u32,
    #[serde(default)]
    pub left: u32,
    #[serde(default)]
    pub right: u32,
}

// No `Eq`: `title_font_px` is an f32. Config comparison is only used for
// change detection on live reload, where `PartialEq` is exactly right.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ThemeConfig {
    #[serde(default = "default_title_bar_height")]
    pub title_bar_height: u32,
    #[serde(default = "default_close_button_size")]
    pub close_button_size: u32,
    /// Edge of the glyph drawn centred inside each control button. Separate
    /// from `close_button_size` because libcosmic's header bar is too: a 16 px
    /// icon inside a 32 px button.
    #[serde(default = "default_control_icon_size")]
    pub control_icon_size: u32,
    #[serde(default = "default_close_button_inset")]
    pub close_button_inset: u32,
    /// C2: pixels between two adjacent window controls in the title bar.
    #[serde(default = "default_control_spacing")]
    pub control_spacing: u32,
    /// Padding between the accent ring and the start of the title text, in
    /// pixels. `close_button_inset` is the matching padding on the right.
    #[serde(default = "default_title_padding")]
    pub title_padding: u32,
    /// C6: depth of the band at a **client-decorated** window's top edge that
    /// drags the window. Such a window has no titlebar to grab and cannot move
    /// itself, so the WM keeps this much of its top edge.
    #[serde(default = "default_csd_drag_band")]
    pub csd_drag_band: u32,
    /// C2: corner radius of WM-owned chrome, in **logical** pixels (G1 will
    /// scale it by the device pixel ratio). `0` squares every corner.
    #[serde(default = "default_corner_radius")]
    pub corner_radius: u32,
    /// A8 phase 3: corner radius of a **popup**, in logical pixels.
    ///
    /// Deliberately its own value rather than [`Self::corner_radius`]. The
    /// window manager draws no pixels inside a popup -- its corners are the
    /// client's, exactly as a CSD window's are -- so this exists only to cut
    /// the popup shadow's inner boundary, and it must therefore match what the
    /// *client* rounds to or C6 SS10's crescent reappears: a hairline of
    /// desktop between the client's arc and the shadow's. 16 is libcosmic's
    /// `corner_radii.radius_m`, which is what `applet::popup_container` gives
    /// a menu, against the 12 its windows use.
    #[serde(default = "default_popup_corner_radius")]
    pub popup_corner_radius: u32,
    /// C5: width of the accent border ring, in logical pixels. Defaults to
    /// `floating_border` so the ring exactly fills the gutter a floating
    /// window already reserves. `0` disables the ring.
    #[serde(default = "default_ring_width")]
    pub ring_width: u32,
    /// C5: ring colours, true RGB (C0 decision 7).
    #[serde(default = "default_ring_focused_color")]
    pub ring_focused_color: String,
    #[serde(default = "default_ring_muted_color")]
    pub ring_muted_color: String,
    /// C3: shadow blur extent outward from a floating window's edge, in
    /// logical pixels. `0` disables shadows entirely. Snapped down to a
    /// multiple of 3 (the blur is three box passes) and capped at
    /// `render::shadow::MAX_SHADOW_MARGIN`, which is what the one shared
    /// texture buffer is sized for.
    #[serde(default = "default_shadow_margin")]
    pub shadow_margin: u32,
    /// C3: downward offset of the shadow, in pixels. Applied to the shadow
    /// root's translation only, so it costs no extra geometry.
    #[serde(default = "default_shadow_offset_y")]
    pub shadow_offset_y: i32,
    /// C3: shadow strength, **perceptual** (C0 decision 4). The focused
    /// window sits higher, so its shadow is larger-looking and darker.
    #[serde(default = "default_shadow_opacity_focused")]
    pub shadow_opacity_focused: f32,
    #[serde(default = "default_shadow_opacity_unfocused")]
    pub shadow_opacity_unfocused: f32,
    /// C3: shadow colour, true RGB (C0 decision 7).
    #[serde(default = "default_shadow_color")]
    pub shadow_color: String,
    #[serde(default = "default_floating_border")]
    pub floating_border: u32,
    /// C7: extra pixels inward of the border that still start a resize, so the
    /// logical grab target is larger than the visual ring. `0` restores the
    /// pre-C7 behaviour (grab band == visual border).
    #[serde(default = "default_grab_margin")]
    pub grab_margin: u32,
    /// G4b: how far a floating window's resize bands reach **outside** its
    /// visible edge, into the shadow.
    #[serde(default = "default_grab_outset")]
    pub grab_outset: u32,
    /// G4b: the depth of the top resize band inside the window; the title
    /// bar below it moves the window.
    #[serde(default = "default_grab_top_inset")]
    pub grab_top_inset: u32,
    /// G4b: each corner's resize arm along both edges, from the visible
    /// corner.
    #[serde(default = "default_corner_reach")]
    pub corner_reach: u32,
    /// C7: travel past a hover region's edge before a leave is reported, in
    /// pixels. Stops the affordance highlight and the cursor shape flickering
    /// when the pointer rests on a boundary.
    #[serde(default = "default_hover_hysteresis")]
    pub hover_hysteresis: u32,
    /// C8: the chip behind a hovered window control, `#rrggbbaa` -- the alpha
    /// is its whole opacity, as libcosmic's `icon_button.hover` overlay is
    /// (there is no second knob to multiply it by).
    #[serde(default = "default_control_hover_color")]
    pub control_hover_color: String,
    /// C8: that chip's corner radius (`radius_xl`; clamped to half the button
    /// so 160 means a circle).
    #[serde(default = "default_control_radius")]
    pub control_radius: u32,
    /// The desktop backdrop behind every window. Solid: a black desktop makes
    /// C3's drop shadows invisible, because a black shadow over a black
    /// backdrop is a no-op.
    #[serde(default = "default_background_color")]
    pub background_color: String,
    #[serde(default = "default_focused_color")]
    pub focused_color: String,
    #[serde(default = "default_unfocused_color")]
    pub unfocused_color: String,
    #[serde(default = "default_close_button_color")]
    pub close_button_color: String,
    /// Colour of the minimize/maximize glyphs when the window is **focused**.
    /// libcosmic's header bar uses its accent here.
    #[serde(default = "default_control_accent_color")]
    pub control_accent_color: String,
    #[serde(default = "default_resize_handle_color")]
    pub resize_handle_color: String,
    /// C1: titlebar text colour and size. `title_font_px` is a **logical**
    /// size; G1 will scale it by the device pixel ratio.
    #[serde(default = "default_title_text_color")]
    pub title_text_color: String,
    #[serde(default = "default_title_font_px")]
    pub title_font_px: f32,
}

fn default_title_bar_height() -> u32 {
    43
}
pub(crate) fn default_close_button_size() -> u32 {
    32
}
fn default_control_icon_size() -> u32 {
    16
}
fn default_close_button_inset() -> u32 {
    7
}
fn default_control_spacing() -> u32 {
    crate::render::hover::DEFAULT_CONTROL_SPACING
}
fn default_title_padding() -> u32 {
    crate::render::hover::DEFAULT_TITLE_PADDING
}
// C6: as deep as the side resize bands (`floating_border` + `grab_margin`).
fn default_csd_drag_band() -> u32 {
    default_floating_border() + default_grab_margin()
}
pub(crate) fn default_corner_radius() -> u32 {
    crate::viewport::DEFAULT_CORNER_RADIUS
}
pub(crate) fn default_popup_corner_radius() -> u32 {
    10
}

pub(crate) fn default_ring_width() -> u32 {
    2
}
pub(crate) fn default_ring_focused_color() -> String {
    "#4fbf97".to_string()
}
pub(crate) fn default_ring_muted_color() -> String {
    "#484848".to_string()
}
pub(crate) fn default_shadow_margin() -> u32 {
    40
}
pub(crate) fn default_shadow_offset_y() -> i32 {
    12
}
fn default_shadow_opacity_focused() -> f32 {
    0.80
}
fn default_shadow_opacity_unfocused() -> f32 {
    0.55
}
pub(crate) fn default_shadow_color() -> String {
    "#000000".to_string()
}
fn default_floating_border() -> u32 {
    2
}
fn default_grab_margin() -> u32 {
    crate::render::hover::DEFAULT_GRAB_MARGIN
}
fn default_grab_outset() -> u32 {
    crate::render::hover::DEFAULT_GRAB_OUTSET
}
fn default_grab_top_inset() -> u32 {
    crate::render::hover::DEFAULT_GRAB_TOP_INSET
}
fn default_corner_reach() -> u32 {
    crate::render::hover::DEFAULT_CORNER_REACH
}
fn default_hover_hysteresis() -> u32 {
    crate::render::hover::DEFAULT_HOVER_HYSTERESIS
}
pub(crate) fn default_control_hover_color() -> String {
    "#63636333".into()
}
pub(crate) fn default_control_radius() -> u32 {
    160
}
pub(crate) fn default_background_color() -> String {
    "#161616".to_string()
}
fn default_focused_color() -> String {
    "#1e1e1e".to_string()
}
fn default_unfocused_color() -> String {
    "#727272".to_string()
}
fn default_close_button_color() -> String {
    "#4fbf97".to_string()
}
fn default_control_accent_color() -> String {
    "#4fbf97".to_string()
}
fn default_resize_handle_color() -> String {
    "#4fbf97".to_string()
}
fn default_title_text_color() -> String {
    "#eeeeee".to_string()
}
fn default_title_font_px() -> f32 {
    14.0
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            title_bar_height: default_title_bar_height(),
            close_button_size: default_close_button_size(),
            control_icon_size: default_control_icon_size(),
            close_button_inset: default_close_button_inset(),
            control_spacing: default_control_spacing(),
            title_padding: default_title_padding(),
            csd_drag_band: default_csd_drag_band(),
            corner_radius: default_corner_radius(),
            popup_corner_radius: default_popup_corner_radius(),
            ring_width: default_ring_width(),
            ring_focused_color: default_ring_focused_color(),
            ring_muted_color: default_ring_muted_color(),
            shadow_margin: default_shadow_margin(),
            shadow_offset_y: default_shadow_offset_y(),
            shadow_opacity_focused: default_shadow_opacity_focused(),
            shadow_opacity_unfocused: default_shadow_opacity_unfocused(),
            shadow_color: default_shadow_color(),
            floating_border: default_floating_border(),
            grab_margin: default_grab_margin(),
            grab_outset: default_grab_outset(),
            grab_top_inset: default_grab_top_inset(),
            corner_reach: default_corner_reach(),
            hover_hysteresis: default_hover_hysteresis(),
            control_hover_color: default_control_hover_color(),
            control_radius: default_control_radius(),
            background_color: default_background_color(),
            focused_color: default_focused_color(),
            unfocused_color: default_unfocused_color(),
            close_button_color: default_close_button_color(),
            control_accent_color: default_control_accent_color(),
            resize_handle_color: default_resize_handle_color(),
            title_text_color: default_title_text_color(),
            title_font_px: default_title_font_px(),
        }
    }
}

// No `Eq` -- `duration_scale` is an f32.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AnimationsConfig {
    #[serde(default = "default_animations_enabled")]
    pub enabled: bool,
    /// D1/D6 reduced motion. Multiplies every animation duration: `1.0` is
    /// normal, `0.0` turns every transition into an instant jump. `enabled =
    /// false` is exactly `duration_scale = 0.0`, kept as its own flag because
    /// it is the one people look for.
    #[serde(default = "default_duration_scale")]
    pub duration_scale: f32,
}

fn default_animations_enabled() -> bool {
    true
}
fn default_duration_scale() -> f32 {
    1.0
}

impl AnimationsConfig {
    /// The scale D1's tween engine should run at.
    pub fn motion_scale(&self) -> f32 {
        if self.enabled { self.duration_scale.max(0.0) } else { 0.0 }
    }
}

impl Default for AnimationsConfig {
    fn default() -> Self {
        Self { enabled: default_animations_enabled(), duration_scale: default_duration_scale() }
    }
}

/// D7 — pointer resampling tunables. Microseconds in the file because that is
/// the scale a person tuning "feel" thinks in; nanoseconds internally.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct InputConfig {
    #[serde(default = "default_pointer_resample")]
    pub pointer_resample: bool,
    #[serde(default = "default_resample_offset_us")]
    pub resample_offset_us: i64,
    #[serde(default = "default_max_extrapolation_us")]
    pub max_extrapolation_us: i64,
    /// C6a: whether a modifier-held drag moves and resizes a window. This is
    /// the *floor* mechanism — the one no client can withhold — so it defaults
    /// on; the switch exists because it is also the one that steals a press
    /// from an application, and a user who binds the modifier to something
    /// else deserves a way out.
    #[serde(default = "default_mod_drag")]
    pub mod_drag: bool,
    /// Which button `Mod`+drag resizes with, as a **bit index in the pressed
    /// mask**, which is the numbering the whole pointer pump uses: 1 is the
    /// primary button and 2 the secondary. (Measured on FEMU — a right press
    /// logs `button=2`, not the 3 an X11 habit expects.)
    #[serde(default = "default_mod_resize_button")]
    pub mod_resize_button: u8,
    /// Two title-bar presses closer together than this toggle maximize.
    #[serde(default = "default_double_click_ms")]
    pub double_click_ms: i64,
    /// ...but only if the second lands within this many pixels of the first.
    #[serde(default = "default_double_click_slop_px")]
    pub double_click_slop_px: i32,
    /// How far a press must travel before it is a drag rather than a click.
    #[serde(default = "default_drag_slop_px")]
    pub drag_slop_px: i32,
    /// A12: the installed keyboard layouts, in cycle order, by xkb name
    /// (`camellia_wm/src/layout_data`). The first is the start-up default
    /// until the user switches; the last switch is remembered across
    /// sessions. Empty or all-unknown falls back to `us`.
    #[serde(default = "default_layouts")]
    pub layouts: Vec<String>,
    /// G4b: hide the pointer when a key reaches an application, until the
    /// mouse moves (g4b_app_cursor_shapes.md section 7).
    #[serde(default = "default_hide_pointer_while_typing")]
    pub hide_pointer_while_typing: bool,
    /// G4b: the pointer's size, multiplied by the display scale (section 6):
    /// `small`, `regular`, `large` or `extra_large`. A string, as the
    /// Settings app writes it; an unknown one is `regular`.
    #[serde(default = "default_pointer_size")]
    pub pointer_size: String,
}

fn default_pointer_size() -> String {
    crate::render::cursor_shapes::PointerSize::default().name().to_string()
}

impl InputConfig {
    /// G4b: `pointer_size` as the cursor's size.
    pub fn pointer_size(&self) -> crate::render::cursor_shapes::PointerSize {
        crate::render::cursor_shapes::PointerSize::from_name(&self.pointer_size).unwrap_or_default()
    }
}

fn default_hide_pointer_while_typing() -> bool {
    true
}

fn default_layouts() -> Vec<String> {
    vec!["us".to_string()]
}

fn default_pointer_resample() -> bool {
    true
}
fn default_mod_drag() -> bool {
    true
}
fn default_mod_resize_button() -> u8 {
    2
}
fn default_double_click_ms() -> i64 {
    crate::render::clicks::ClickConfig::DEFAULT.double_click_ms
}
fn default_double_click_slop_px() -> i32 {
    crate::render::clicks::ClickConfig::DEFAULT.double_click_slop_px
}
fn default_drag_slop_px() -> i32 {
    crate::render::clicks::ClickConfig::DEFAULT.drag_slop_px
}
fn default_resample_offset_us() -> i64 {
    crate::render::resample::DEFAULT_OFFSET_NS / 1_000
}
fn default_max_extrapolation_us() -> i64 {
    crate::render::resample::DEFAULT_MAX_EXTRAPOLATION_NS / 1_000
}

impl InputConfig {
    /// C6a's modifier-drag bindings, in the pure form `grabs` is written
    /// against. The move button is deliberately not configurable: it is the
    /// primary button, which is what every window manager with this gesture
    /// binds, and a second knob would only create a way to bind both verbs to
    /// one button.
    pub fn mod_drag(&self) -> crate::grabs::ModDragConfig {
        crate::grabs::ModDragConfig {
            enabled: self.mod_drag,
            move_button: 1,
            resize_button: self.mod_resize_button,
        }
    }

    /// Click timing in the pure form `render::clicks` is written against.
    pub fn clicks(&self) -> crate::render::clicks::ClickConfig {
        crate::render::clicks::ClickConfig {
            double_click_ms: self.double_click_ms,
            double_click_slop_px: self.double_click_slop_px,
            drag_slop_px: self.drag_slop_px,
        }
    }

    pub fn resample_config(&self) -> crate::render::resample::ResampleConfig {
        crate::render::resample::ResampleConfig {
            enabled: self.pointer_resample,
            offset_ns: self.resample_offset_us.saturating_mul(1_000),
            max_extrapolation_ns: self.max_extrapolation_us.saturating_mul(1_000).max(0),
            ..Default::default()
        }
    }
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            pointer_resample: default_pointer_resample(),
            resample_offset_us: default_resample_offset_us(),
            max_extrapolation_us: default_max_extrapolation_us(),
            mod_drag: default_mod_drag(),
            mod_resize_button: default_mod_resize_button(),
            double_click_ms: default_double_click_ms(),
            double_click_slop_px: default_double_click_slop_px(),
            drag_slop_px: default_drag_slop_px(),
            layouts: default_layouts(),
            hide_pointer_while_typing: default_hide_pointer_while_typing(),
            pointer_size: default_pointer_size(),
        }
    }
}

/// E3: the dock. The single authority for the dock's position -- the window
/// manager synthesises the dock's shell surface from this section
/// ([`DockConfig::shell_spec`]) rather than reading a `shell_surface` entry
/// for it, so there is no second key to drift. The window manager reads
/// `enabled`, `position`, `autohide` and `margin`; the dock component reads
/// `position`, `icon_size`, `favorites` and the `apps` registry itself over
/// `camellia.settings.Config`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DockConfig {
    /// `false` launches no dock at all. Exists for the B8 harness, whose
    /// goldens pin a desktop without one.
    #[serde(default = "default_dock_enabled")]
    pub enabled: bool,
    /// `"bottom"`, `"left"` or `"right"`.
    #[serde(default = "default_dock_position")]
    pub position: String,
    /// `"never"`, `"always"` or `"dodge"` (`layout::shell::Autohide`).
    #[serde(default = "default_dock_autohide")]
    pub autohide: String,
    /// Logical pixels; read by the dock, not the window manager.
    #[serde(default = "default_dock_icon_size")]
    pub icon_size: u32,
    /// Gap between the screen edge and the pill, logical pixels.
    #[serde(default = "default_dock_margin")]
    pub margin: u32,
    /// The pill's corner radius, logical pixels; read by the dock.
    #[serde(default = "default_dock_radius")]
    pub radius: u32,
    /// The pill's fill colour, `#rrggbb`; empty is the theme's surface
    /// colour. Read by the dock.
    #[serde(default)]
    pub background: String,
    /// The fill's opacity, 0 (transparent) to 1. Read by the dock.
    #[serde(default = "default_dock_opacity")]
    pub opacity: f32,
    /// The pill's one-pixel border, same forms; empty is the theme's divider
    /// colour. Read by the dock.
    #[serde(default = "default_dock_border")]
    pub border: String,
}

fn default_dock_radius() -> u32 {
    20
}
fn default_dock_opacity() -> f32 {
    0.2
}
fn default_dock_border() -> String {
    String::new()
}
fn default_dock_enabled() -> bool {
    true
}
fn default_dock_position() -> String {
    "bottom".to_string()
}
fn default_dock_autohide() -> String {
    "dodge".to_string()
}
fn default_dock_icon_size() -> u32 {
    48
}
fn default_dock_margin() -> u32 {
    12
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            enabled: default_dock_enabled(),
            position: default_dock_position(),
            autohide: default_dock_autohide(),
            icon_size: default_dock_icon_size(),
            margin: default_dock_margin(),
            radius: default_dock_radius(),
            background: String::new(),
            opacity: default_dock_opacity(),
            border: default_dock_border(),
        }
    }
}

/// The dock component the window manager launches for [`DockConfig`].
pub const DOCK_URL: &str = "fuchsia-pkg://fuchsia.com/camellia_dock#meta/camellia_dock.cm";

impl DockConfig {
    /// The shell surface this section stands for, or `None` when disabled.
    ///
    /// `size` is 0 because the depth comes from the dock's own
    /// `SetShellSize`; until it reports, the surface stays parked. The
    /// background is empty because a filled rect cannot be rounded and the
    /// dock paints its own pill. `exclusive_zone` is left to `reserve()`,
    /// which already answers 0 for a hiding policy.
    pub fn shell_spec(&self) -> Option<crate::layout::shell::ShellSurfaceSpec> {
        if !self.enabled {
            return None;
        }
        let anchor = match crate::layout::shell::Anchor::parse(&self.position) {
            Some(
                a @ (crate::layout::shell::Anchor::Bottom
                | crate::layout::shell::Anchor::Left
                | crate::layout::shell::Anchor::Right),
            ) => a,
            _ => {
                warn!(
                    "E3: dock.position {:?} is not bottom/left/right; using bottom",
                    self.position
                );
                crate::layout::shell::Anchor::Bottom
            }
        };
        let anchor = match anchor {
            crate::layout::shell::Anchor::Left => "left",
            crate::layout::shell::Anchor::Right => "right",
            _ => "bottom",
        };
        Some(crate::layout::shell::ShellSurfaceSpec {
            url: DOCK_URL.to_string(),
            name: "dock".to_string(),
            anchor: anchor.to_string(),
            layer: "top".to_string(),
            size: 0,
            exclusive_zone: None,
            margin: self.margin,
            background: String::new(),
            autohide: self.autohide.clone(),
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
        })
    }
}

/// The panel's settings the window manager applies itself: the bar's
/// background is a WM-painted filled rect (E2), so its opacity is the WM's
/// to scale. Applied to the surface named [`PANEL_NAME`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PanelConfig {
    /// C20: `"auto"` (the default) or 0 (transparent) to 1 (opaque),
    /// multiplied into the packaged `shell_surface` background colour's alpha.
    #[serde(default)]
    pub opacity: PanelOpacity,
}

/// C20: the panel backdrop's opacity. **Auto** is C14's calculation -- just
/// opaque enough for the panel's text to read at 4.5:1 over the wallpaper's
/// strip -- which the provider publishes (`Chrome.panel_auto_opacity`) so the
/// Settings slider can show it. A number is the user's pin, honoured as is,
/// even below that floor (operator, 2026-10-29).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PanelOpacity {
    #[default]
    Auto,
    Fixed(f32),
}

impl Serialize for PanelOpacity {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            PanelOpacity::Auto => s.serialize_str("auto"),
            PanelOpacity::Fixed(v) => s.serialize_f32(*v),
        }
    }
}

impl<'de> Deserialize<'de> for PanelOpacity {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(f64),
            Word(String),
        }
        match Raw::deserialize(d)? {
            Raw::Number(v) => Ok(PanelOpacity::Fixed(v as f32)),
            Raw::Word(w) if w == "auto" => Ok(PanelOpacity::Auto),
            Raw::Word(w) => Err(serde::de::Error::custom(format!(
                "panel.opacity: expected \"auto\" or a number, found {w:?}"
            ))),
        }
    }
}

/// C17: popups -- menus, notifications, the clock's calendar, the dock's
/// labels and menus -- and the launcher are slightly translucent. Linear: the
/// share of a popup's light that is its own (Flatland blends in linear light,
/// C0), so 0.92 lets 8% of what is behind through. Applied to the client's
/// viewport only, so the popup's shadow keeps its strength and the fade still
/// runs on the popup's root.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PopupConfig {
    #[serde(default = "default_popup_opacity")]
    pub opacity: f32,
}

pub(crate) fn default_popup_opacity() -> f32 {
    0.92
}

impl Default for PopupConfig {
    fn default() -> Self {
        Self { opacity: default_popup_opacity() }
    }
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self { opacity: PanelOpacity::Auto }
    }
}

/// The panel's child name (`child_name` of the packaged panel URL).
pub const PANEL_NAME: &str = "camellia_panel";

/// E4: the launcher. Like the dock, the single authority for its surface:
/// the window manager synthesises a centred, toggleable `overlay` surface
/// from it ([`LauncherConfig::shell_spec`]). The window manager reads
/// `enabled`; the launcher reads the rest.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LauncherConfig {
    #[serde(default = "default_launcher_enabled")]
    pub enabled: bool,
    /// Logical pixels; read by the launcher, which reports its size.
    #[serde(default = "default_launcher_width")]
    pub width: u32,
    #[serde(default = "default_launcher_height")]
    pub height: u32,
    #[serde(default = "default_launcher_radius")]
    pub radius: u32,
    /// `#rrggbb`/`#rrggbbaa`; empty is the theme's surface colour (opaque).
    #[serde(default)]
    pub background: String,
    #[serde(default)]
    pub border: String,
}

fn default_launcher_enabled() -> bool {
    true
}
fn default_launcher_width() -> u32 {
    480
}
fn default_launcher_height() -> u32 {
    520
}
fn default_launcher_radius() -> u32 {
    16
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            enabled: default_launcher_enabled(),
            width: default_launcher_width(),
            height: default_launcher_height(),
            radius: default_launcher_radius(),
            background: String::new(),
            border: String::new(),
        }
    }
}

pub const LAUNCHER_URL: &str =
    "fuchsia-pkg://fuchsia.com/camellia_launcher#meta/camellia_launcher.cm";
/// The launcher's child name, what the verbs and the `"launcher"` binding
/// address.
pub const LAUNCHER_NAME: &str = "launcher";

impl LauncherConfig {
    pub fn shell_spec(&self) -> Option<crate::layout::shell::ShellSurfaceSpec> {
        if !self.enabled {
            return None;
        }
        Some(crate::layout::shell::ShellSurfaceSpec {
            url: LAUNCHER_URL.to_string(),
            name: LAUNCHER_NAME.to_string(),
            anchor: "center".to_string(),
            layer: "overlay".to_string(),
            size: 0,
            exclusive_zone: Some(0),
            margin: 0,
            background: String::new(),
            autohide: "never".to_string(),
            toggle: true,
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
        })
    }
}

pub const GREETER_URL: &str = "fuchsia-pkg://fuchsia.com/camellia_greeter#meta/camellia_greeter.cm";
/// U5: the greeter's child name, in its own `greeter` collection.
pub const GREETER_NAME: &str = "greeter";

/// U5: the greeter and lock screen. Only its URL is configurable, and only
/// so a test realm without the package can run without one; it is not a user
/// setting (a missing greeter fails closed: the curtain has nothing to type
/// into).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct GreeterConfig {
    #[serde(default = "default_greeter_url")]
    pub url: String,
}

fn default_greeter_url() -> String {
    GREETER_URL.to_string()
}

impl Default for GreeterConfig {
    fn default() -> Self {
        Self { url: default_greeter_url() }
    }
}

impl GreeterConfig {
    pub fn shell_spec(&self) -> Option<crate::layout::shell::ShellSurfaceSpec> {
        if self.url.is_empty() {
            return None;
        }
        Some(crate::layout::shell::ShellSurfaceSpec {
            url: self.url.clone(),
            name: GREETER_NAME.to_string(),
            anchor: "fill".to_string(),
            layer: "overlay".to_string(),
            size: 0,
            exclusive_zone: Some(0),
            margin: 0,
            // The greeter paints itself, opaque: nothing of the session may
            // show through.
            background: String::new(),
            autohide: "never".to_string(),
            toggle: true,
            collection: "greeter".to_string(),
            greeter: true,
            // E6: today's rules (keyboard by `toggle`, pointer by `fill`).
            grants: Default::default(),
            keyboard: None,
            pointer: None,
            visible: None,
            show_fade_ms: None,
            hide_fade_ms: None,
            cursor: None,
        })
    }
}

/// U5: locking.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LockConfig {
    /// Minutes without a key or pointer event before the session locks; 0
    /// never.
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u32,
}

fn default_idle_minutes() -> u32 {
    5
}

impl Default for LockConfig {
    fn default() -> Self {
        Self { idle_minutes: default_idle_minutes() }
    }
}

/// F3: power behaviour the window manager runs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PowerConfig {
    /// Minutes without a key or pointer event before the screen turns off
    /// (`screen_power`); 0 never.
    #[serde(default = "default_screen_off_minutes")]
    pub screen_off_minutes: u32,
}

fn default_screen_off_minutes() -> u32 {
    10
}

impl Default for PowerConfig {
    fn default() -> Self {
        Self { screen_off_minutes: default_screen_off_minutes() }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WorkspacesConfig {
    #[serde(default = "default_workspace_count")]
    pub count: u32,
}

fn default_workspace_count() -> u32 {
    4
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self { count: default_workspace_count() }
    }
}

/// C21: the display itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DisplayConfig {
    /// The display's corners, rounded and black, in design pixels; 0 is
    /// square. A fullscreen window covers them.
    #[serde(default = "default_display_corner_radius")]
    pub corner_radius: u32,
}

fn default_display_corner_radius() -> u32 {
    12
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self { corner_radius: default_display_corner_radius() }
    }
}

fn default_mod_key() -> String {
    "Mod".to_string()
}

// No `Eq` — `ThemeConfig::title_font_px` is an f32 (see ThemeConfig).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct AppConfig {
    /// G1. First, because everything below it is written in the units this
    /// defines.
    #[serde(default)]
    pub scale: ScaleConfig,
    #[serde(default)]
    pub layout: LayoutConfig,
    #[serde(default)]
    pub struts: StrutsConfig,
    #[serde(default)]
    pub theme: ThemeConfig,
    #[serde(default)]
    pub animations: AnimationsConfig,
    #[serde(default)]
    pub input: InputConfig,
    #[serde(default)]
    pub dock: DockConfig,
    #[serde(default)]
    pub panel: PanelConfig,
    #[serde(default)]
    pub popup: PopupConfig,
    /// E4: the launcher; see [`LauncherConfig`]. The application list itself
    /// is the library (`camellia.settings.Library`), not the configuration.
    #[serde(default)]
    pub launcher: LauncherConfig,
    /// U5: the greeter and lock screen.
    #[serde(default)]
    pub greeter: GreeterConfig,
    /// U5: the idle lock.
    #[serde(default)]
    pub lock: LockConfig,
    /// F3: the screen off when idle.
    #[serde(default)]
    pub power: PowerConfig,
    /// E1: the anchored shell surfaces the WM launches and embeds. Config
    /// order is placement order, which is what gives top/bottom the corners
    /// deterministically (`layout::shell::place_all`).
    #[serde(default, rename = "shell_surface")]
    pub shell_surfaces: Vec<crate::layout::shell::ShellSurfaceSpec>,
    #[serde(default)]
    pub workspaces: WorkspacesConfig,
    #[serde(default)]
    pub display: DisplayConfig,
    #[serde(default)]
    pub keybindings: HashMap<String, String>,
    #[serde(default)]
    pub tiling_keybindings: HashMap<String, String>,
    #[serde(default)]
    pub floating_keybindings: HashMap<String, String>,
    #[serde(default = "default_mod_key")]
    pub mod_key: String,
}

impl AppConfig {
    /// Parse a configuration document. RON, with `implicit_some` honoured
    /// whether or not the document declares it, so a fragment written by hand
    /// (a test, a `ConfigManager.Set`) reads the same as the provider's
    /// merged output.
    pub(crate) fn from_ron(text: &str) -> Result<Self, ron::error::SpannedError> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
    }
}

/// G3 -- write a theme's chrome table over a configuration's look values.
///
/// This is the whole of the window manager's theme consumption: fourteen
/// assignments in design units, after which `scale_config_in_place` and every
/// reconciler run exactly as they did when these numbers came from a file.
/// The mapping is design §3's table, and every colour is written as the
/// `#rrggbb` the config already speaks so `parse_hex_color` stays the one
/// colour parser.
pub(crate) fn overlay_theme(cfg: &mut AppConfig, chrome: &fsettings::Chrome) {
    let hex = |c: &fsettings::Color| {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b))
    };
    let t = &mut cfg.theme;
    if let Some(c) = &chrome.accent {
        t.control_accent_color = hex(c);
        t.close_button_color = hex(c);
        t.resize_handle_color = hex(c);
    }
    if let Some(c) = &chrome.ring_focused {
        t.ring_focused_color = hex(c);
    }
    if let Some(c) = &chrome.ring_muted {
        t.ring_muted_color = hex(c);
        t.unfocused_color = hex(c);
    }
    // C11: unfocused text has its own colour; the muted ring is the hairline.
    if let Some(c) = &chrome.unfocused_text {
        t.unfocused_color = hex(c);
    }
    if let Some(gap) = chrome.control_spacing {
        t.control_spacing = gap;
    }
    if let Some(w) = chrome.ring_width {
        // C5: the ring fills the gutter the border reserves, so the two move
        // together -- here as one assignment rather than a test that says so.
        t.ring_width = w;
        t.floating_border = w;
    }
    if let Some(c) = &chrome.header_bg {
        t.focused_color = hex(c);
        // E2: a shell surface's backdrop is painted by the WM. The theme's
        // surface colour replaces every per-surface hex.
        // G5: an empty backdrop is E1's "paint nothing" and stays empty --
        // the wallpaper layer wants no filled rect beneath it.
        for spec in cfg.shell_surfaces.iter_mut().filter(|s| !s.background.is_empty()) {
            spec.background = hex(c);
        }
    }
    if let Some(c) = &chrome.header_on {
        t.title_text_color = hex(c);
    }
    if let Some(c) = &chrome.desktop_bg {
        t.background_color = hex(c);
    }
    if let Some(r) = chrome.window_radius {
        t.corner_radius = r;
    }
    if let Some(r) = chrome.popup_radius {
        t.popup_corner_radius = r;
    }
    if let Some(c) = &chrome.control_hover {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        t.control_hover_color =
            format!("#{:02x}{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b), q(c.a));
    }
    if let Some(r) = chrome.control_radius {
        t.control_radius = r;
    }
    if let Some(g) = chrome.gaps_outer {
        cfg.layout.outer_gap = g;
    }
    if let Some(g) = chrome.gaps_inner {
        cfg.layout.inner_gap = g;
    }
    if let Some(sh) = &chrome.shadow {
        if let Some(m) = sh.margin {
            t.shadow_margin = m;
        }
        if let Some(o) = sh.offset_y {
            t.shadow_offset_y = o;
        }
        if let Some(o) = sh.opacity_focused {
            t.shadow_opacity_focused = o;
        }
        if let Some(o) = sh.opacity_unfocused {
            t.shadow_opacity_unfocused = o;
        }
        if let Some(c) = &sh.color {
            t.shadow_color = hex(c);
        }
    }
}

/// G1 — convert a freshly parsed config from **design units** to **device
/// pixels**, in place.
///
/// This is the whole of G1's window-manager side. Every consumer below —
/// `ChromeConfig`, the corner mask, C3's shadow, C5's ring, the BSP gaps, E1's
/// struts and shell-surface placement — reads `self.config` and is left
/// completely untouched, because by the time it does, the numbers are already
/// physical. The alternative, multiplying at each consumer, would have each of
/// them round for itself: `title_bar_height = 47` at 1.2 would be 56 in one
/// place and 57 in another.
///
/// Idempotent per load, because the config is re-parsed from the file on every
/// reload and this runs once immediately after.
///
/// **What deliberately does not scale:** colours and opacities (dimensionless),
/// `[animations]` (time), and `[input]`'s click and drag slop (pointer *feel*,
/// measured in physical travel — a person's hand does not scale).
/// G4b: hold the user-writable feel metrics of the resize bands to a sane
/// range before anything does arithmetic with them (a huge value would
/// overflow the band geometry). Called on every configuration, before
/// [`scale_config_in_place`].
pub(crate) fn clamp_band_metrics(cfg: &mut AppConfig) {
    let max = crate::render::hover::MAX_BAND_METRIC;
    let t = &mut cfg.theme;
    for v in [
        &mut t.grab_margin,
        &mut t.grab_outset,
        &mut t.grab_top_inset,
        &mut t.corner_reach,
        &mut t.hover_hysteresis,
        &mut t.floating_border,
    ] {
        *v = (*v).min(max);
    }
}

pub(crate) fn scale_config_in_place(cfg: &mut AppConfig, s: crate::render::scale::UiScale) {
    if s.is_unit() {
        return;
    }
    let t = &mut cfg.theme;
    t.title_bar_height = s.px(t.title_bar_height);
    // C11: the gap is what is left of the *rounded pitch* (button + gap), not
    // a rounded gap, so three buttons cannot accumulate three roundings and
    // drift off a libcosmic header's (C10: 1.85 px at 1.35 with a 4 px gap).
    t.control_spacing =
        s.px(t.close_button_size + t.control_spacing).saturating_sub(s.px(t.close_button_size));
    t.close_button_size = s.px(t.close_button_size);
    t.control_icon_size = s.px(t.control_icon_size);
    t.close_button_inset = s.px(t.close_button_inset);
    t.title_padding = s.px(t.title_padding);
    t.csd_drag_band = s.px(t.csd_drag_band);
    t.corner_radius = s.px(t.corner_radius);
    t.popup_corner_radius = s.px(t.popup_corner_radius);
    t.control_radius = s.px(t.control_radius);
    t.shadow_margin = s.px(t.shadow_margin);
    t.shadow_offset_y = s.i32(t.shadow_offset_y);
    // C5's standing requirement: the ring fills the gutter the border
    // reserves, so if they were equal they must stay equal. One helper, so
    // they cannot round apart.
    t.ring_width = s.px(t.ring_width);
    t.floating_border = s.px(t.floating_border);
    t.grab_margin = s.px(t.grab_margin);
    t.grab_outset = s.px(t.grab_outset);
    t.grab_top_inset = s.px(t.grab_top_inset);
    t.corner_reach = s.px(t.corner_reach);
    t.hover_hysteresis = s.px(t.hover_hysteresis);
    // Not rounded: cosmic-text takes an f32 and B6's cache is keyed on it, so
    // 14.0 at 1.2 is 16.8 px of type, not 17.
    t.title_font_px = s.f32(t.title_font_px);

    cfg.display.corner_radius = s.px(cfg.display.corner_radius);
    cfg.layout.inner_gap = s.px(cfg.layout.inner_gap);
    cfg.layout.outer_gap = s.px(cfg.layout.outer_gap);

    cfg.struts.top = s.px(cfg.struts.top);
    cfg.struts.bottom = s.px(cfg.struts.bottom);
    cfg.struts.left = s.px(cfg.struts.left);
    cfg.struts.right = s.px(cfg.struts.right);

    // E1: a 32-unit panel is 38 px at 1.2, and the strut arithmetic follows
    // for free because it is derived from these.
    // E3: the dock's margin is a screen-space gap like a shell surface's;
    // `icon_size` is the dock's own and is scaled by the client runtime.
    cfg.dock.margin = s.px(cfg.dock.margin);
    for spec in cfg.shell_surfaces.iter_mut() {
        spec.size = s.px(spec.size);
        spec.margin = s.px(spec.margin);
        spec.exclusive_zone = spec.exclusive_zone.map(|z| s.px(z));
        // E6: a grant is in the same units as the value it bounds.
        spec.grants.max_zone = s.px(spec.grants.max_zone);
    }
}

/// G1 -- read `[scale]` out of a configuration document before the window
/// manager exists.
///
/// Bring-up needs the scale *before* `apply_config_text` runs: the cursor
/// atlas is rasterized once, at bring-up, and a stretched cursor would be the
/// only blurry thing on the desktop. A document that does not parse falls back
/// to 1.0 here and is reported properly a moment later by `apply_config_text`,
/// which parses the same text for real.
pub(crate) fn read_scale_config(document: Option<&str>) -> ScaleConfig {
    document.and_then(|text| AppConfig::from_ron(text).ok()).map(|c| c.scale).unwrap_or_default()
}

/// The configuration the window manager runs on when no provider answers:
/// the compiled-in defaults of every section, which are the values the
/// packaged document carries key for key (pinned by `tests::packaged_config`).
pub(crate) fn default_config_text() -> &'static str {
    // The provider's own defaults document, embedded here too, so an absent
    // provider yields the identical desktop rather than serde's zero values
    // (which differ from the shipped ones -- duration_scale, live_resize, the
    // panel, every keybinding).
    include_str!("../../camellia_settings/data/defaults.ron")
}

/// C14: a shell surface's backdrop colour. `"theme"` is the header colour
/// (`overlay_theme` replaces every non-empty backdrop with the theme's, so
/// this branch is what a desktop with no provider paints: the fallback's,
/// camellia-dark's since C10); `""` and anything unparseable paint nothing.
pub(crate) fn shell_backdrop(background: &str, theme: &ThemeConfig) -> Option<crate::chrome::Rgba> {
    if background.trim() == "theme" {
        return parse_hex_color(&theme.focused_color);
    }
    parse_hex_color(background)
}

/// C14: the panel backdrop's readability floor -- the alpha the WM must
/// paint the header colour at behind the panel for its text to read at
/// 4.5:1 over what lies beneath (`render::panel_backdrop`). Beneath is the
/// active mode's bundled wallpaper's measured strip when a wallpaper layer is
/// configured and names one, else the solid desktop colour. 0 when there is
/// no panel or it paints no backdrop.
pub(crate) fn panel_floor(
    cfg: &AppConfig,
    background: &camellia_wallpapers::BackgroundConfig,
    is_dark: bool,
) -> f32 {
    use crate::render::panel_backdrop::{MIN_CONTRAST, luminance, needed_alpha};
    static INDEX: std::sync::OnceLock<Vec<camellia_wallpapers::Entry>> = std::sync::OnceLock::new();
    let Some(panel) =
        cfg.shell_surfaces.iter().find(|s| crate::layout::shell::child_name(s) == PANEL_NAME)
    else {
        return 0.0;
    };
    let (Some(backdrop), Some(text)) = (
        shell_backdrop(&panel.background, &cfg.theme),
        parse_hex_color(&cfg.theme.title_text_color),
    ) else {
        return 0.0;
    };
    let has_wallpaper_layer = cfg
        .shell_surfaces
        .iter()
        .any(|s| s.fills_display() && s.layer() == crate::layout::Layer::Background);
    let index = INDEX.get_or_init(|| {
        camellia_wallpapers::parse_index(camellia_wallpapers::INDEX).unwrap_or_default()
    });
    let strip = has_wallpaper_layer
        .then(|| camellia_wallpapers::find(index, background.wallpaper_for(is_dark)))
        .flatten()
        .and_then(|e| e.panel_strip)
        .unwrap_or_else(|| {
            let desktop =
                parse_hex_color(&cfg.theme.background_color).map(luminance).unwrap_or(0.0);
            (desktop, desktop)
        });
    needed_alpha(luminance(text), luminance(backdrop), strip, MIN_CONTRAST)
}

/// `#rrggbb` (opaque) or, since C8, `#rrggbbaa`. The alpha form exists for
/// the one theme value that is genuinely translucent -- the hover chip -- and
/// every opaque consumer keeps reading a six-digit value unchanged.
pub(crate) fn parse_hex_color(hex: &str) -> Option<crate::chrome::Rgba> {
    let hex = hex.trim_start_matches('#');
    if hex.len() != 6 && hex.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    let a = if hex.len() == 8 { u8::from_str_radix(&hex[6..8], 16).ok()? } else { 0xff };
    Some(crate::chrome::Rgba { r, g, b, a })
}
