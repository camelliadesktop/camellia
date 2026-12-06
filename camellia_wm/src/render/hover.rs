// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C7 — hover classification, resize affordances, and the cursor-shape table.
//!
//! This module is the **single hit truth** for WM-owned chrome. Both paths
//! consume it:
//!
//! - the *press* path — `viewport.rs`'s `hit_chrome` / `classify_floating` are
//!   thin adapters over [`classify_window`], so a click and a hover can never
//!   disagree about what is under the pointer;
//! - the *hover* path — [`HoverTracker`] turns a pointer position into a
//!   [`HoverTarget`], emits enter/leave [`HoverDelta`]s with hysteresis, and
//!   feeds [`cursor_shape`], which is G4's input contract
//!   ([documentation/g4_wm_cursor.md](../../../documentation/g4_wm_cursor.md)).
//!
//! Everything here is pure: no Flatland, no FIDL, no allocation on the hover
//! hot path beyond the caller-owned window slice. Design:
//! [documentation/c7_resize_affordances.md](../../../documentation/c7_resize_affordances.md).

use crate::grabs::{Grab, ResizeEdge};
use crate::layout::{Rect, TileId, WindowMode};
use crate::render::control_icons::{self, WindowControl};
use crate::render::decorations::{self, DecorationMode};

/// The chrome geometry every predicate here is measured against. Mirrors the
/// live values in [`crate::viewport::ChromeConfig`] (which is loaded from
/// `/data/camellia.toml`), passed by value so the predicates stay pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChromeMetrics {
    pub title_bar_height: u32,
    /// Edge of the square **button** each window control occupies — its hit
    /// target and the box a future hover highlight fills. libcosmic's header
    /// bar uses 32 (a 16 px icon with `.padding(8)`).
    pub close_button_size: u32,
    /// Edge of the **glyph** drawn centred inside that button. libcosmic uses
    /// 16, which is the design box the cosmic-icons SVGs are authored in, so
    /// at 16 the ink matches a CSD app's exactly.
    pub control_icon_size: u32,
    pub close_button_inset: u32,
    /// C2: pixels between two adjacent window controls in the title bar.
    pub control_spacing: u32,
    /// C5: width of the accent ring. The title text and the window controls
    /// are inset from it, not from the raw strip edge, so a wider ring pushes
    /// them in rather than crowding them.
    pub ring_width: u32,
    /// Padding between the accent ring and the start of the title text.
    pub title_padding: u32,
    /// C6: depth of the band at a **client-decorated** window's top edge that
    /// drags the window. Such a window has no titlebar to grab, and cannot
    /// move itself, so the WM keeps this much of its top edge.
    pub csd_drag_band: u32,
    /// Visual thickness of the floating border ring.
    pub floating_border: u32,
    /// C7: extra pixels **inward** of the ring that still start a resize, so
    /// the logical grab target is bigger than the visual one. Inward-only —
    /// outward would collide with C3's shadow region.
    pub grab_margin: u32,
    /// G4b: how far **outside** a floating window's visible edge its resize
    /// bands reach, into the shadow (macOS and GNOME do the same). Since G4
    /// the WM classifies every pixel itself, so the shadow is the WM's to
    /// claim.
    pub grab_outset: u32,
    /// G4b: how deep the **top** resize band reaches inside the window. Below
    /// it the title bar (or C6's CSD band) moves the window.
    pub grab_top_inset: u32,
    /// G4b: how far each corner's resize zone runs along both edges, measured
    /// from the visible corner: an L, not a square, so it follows a rounded
    /// corner rather than missing it.
    pub corner_reach: u32,
    /// Pixels a pointer must travel past a region's edge before the tracker
    /// reports leaving it. Kills flicker at the boundary.
    pub hover_hysteresis: u32,
}

impl Default for ChromeMetrics {
    fn default() -> Self {
        Self {
            title_bar_height: 47,
            close_button_size: 32,
            control_icon_size: 16,
            close_button_inset: 7,
            control_spacing: DEFAULT_CONTROL_SPACING,
            ring_width: 4,
            title_padding: DEFAULT_TITLE_PADDING,
            csd_drag_band: DEFAULT_CSD_DRAG_BAND,
            floating_border: 4,
            grab_margin: DEFAULT_GRAB_MARGIN,
            grab_outset: DEFAULT_GRAB_OUTSET,
            grab_top_inset: DEFAULT_GRAB_TOP_INSET,
            corner_reach: DEFAULT_CORNER_REACH,
            hover_hysteresis: DEFAULT_HOVER_HYSTERESIS,
        }
    }
}

pub const DEFAULT_GRAB_MARGIN: u32 = 7;
/// Default gap between two window controls, in pixels. libcosmic's header bar
/// uses `space_xxs` = 8 between its own controls (`widget/header_bar.rs`).
pub const DEFAULT_CONTROL_SPACING: u32 = 8;
/// Default padding between the accent ring and the title text. Matches
/// libcosmic's own header-bar content padding (`padding[3]` = 7).
pub const DEFAULT_TITLE_PADDING: u32 = 7;
/// C6: default depth of a client-decorated window's top drag band. Matches
/// the default `grab_band` (`floating_border` + `grab_margin`, here 4 + 7),
/// so a CSD window's top band is exactly as deep as the bands that resize
/// its sides.
pub const DEFAULT_CSD_DRAG_BAND: u32 = 4 + DEFAULT_GRAB_MARGIN;
pub const DEFAULT_HOVER_HYSTERESIS: u32 = 2;
/// G4b: the resize bands' reach outside and at the top, and the corner arms
/// (g4b_app_cursor_shapes.md section 11).
pub const DEFAULT_GRAB_OUTSET: u32 = 8;
pub const DEFAULT_GRAB_TOP_INSET: u32 = 4;
/// G4b: the most any of the band metrics may be, in design units. They are
/// user-writable feel settings; a hostile value must not overflow the
/// geometry below (and panic, with debug assertions on).
pub const MAX_BAND_METRIC: u32 = 64;
pub const DEFAULT_CORNER_REACH: u32 = 19;

impl ChromeMetrics {
    /// Total inward depth of the band that starts a resize grab.
    pub fn grab_band(self) -> u32 {
        self.floating_border.saturating_add(self.grab_margin)
    }
}

/// One window as the hit path sees it: where it is, how it is laid out, and
/// who draws its titlebar.
///
/// A struct rather than a tuple because C6 made it four fields, and because
/// the decoration mode is the one piece the pure layout engine cannot supply —
/// `Workspace::windows_for_hit` produces the first three and the WM fills in
/// the fourth per tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitWindow {
    pub id: TileId,
    pub rect: Rect,
    pub mode: WindowMode,
    pub decorations: DecorationMode,
}

impl HitWindow {
    pub fn new(id: TileId, rect: Rect, mode: WindowMode, decorations: DecorationMode) -> Self {
        Self { id, rect, mode, decorations }
    }
}

/// What the pointer is over. `Body` and `Desktop` are *not* chrome — they are
/// the cases G4 needs (a body hit is what gets re-injected into the child
/// view; the desktop is bare root) and the reason this enum is richer than
/// [`crate::viewport::ChromeHit`].
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum HoverTarget {
    /// Root surface: no window under the pointer.
    #[default]
    Desktop,
    /// Inside a window's client area — the WM owns no pixels here.
    Body(TileId),
    Title(TileId),
    /// One of the C2 window controls (minimize / maximize / close).
    Control(TileId, WindowControl),
    RingEdge(TileId, ResizeEdge),
}

impl HoverTarget {
    /// The window under the pointer, if any.
    pub fn tile(&self) -> Option<&TileId> {
        match self {
            HoverTarget::Desktop => None,
            HoverTarget::Body(id)
            | HoverTarget::Title(id)
            | HoverTarget::Control(id, _)
            | HoverTarget::RingEdge(id, _) => Some(id),
        }
    }

    /// `true` if this target is WM-owned chrome (i.e. the WM handles the event
    /// itself rather than re-injecting it into the child view).
    pub fn is_chrome(&self) -> bool {
        matches!(
            self,
            HoverTarget::Title(_) | HoverTarget::Control(_, _) | HoverTarget::RingEdge(_, _)
        )
    }
}

/// A cursor shape: Wayland's `cursor-shape-v1` set (version 2), which is CSS's
/// `cursor` keywords plus `DndAsk` and `AllResize` (G4b). The window manager
/// picks some itself (resize edges, a drag) and an application asks for the
/// rest over its own content (`WindowSelf.SetCursor`). The wire form is
/// `camellia.window.CursorShape`, mapped once in `window_service.rs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum CursorShape {
    #[default]
    Default,
    ContextMenu,
    Help,
    Pointer,
    Progress,
    Wait,
    Cell,
    Crosshair,
    Text,
    VerticalText,
    Alias,
    Copy,
    Move,
    NoDrop,
    NotAllowed,
    Grab,
    Grabbing,
    EResize,
    NResize,
    NeResize,
    NwResize,
    SResize,
    SeResize,
    SwResize,
    WResize,
    EwResize,
    NsResize,
    NeswResize,
    NwseResize,
    ColResize,
    RowResize,
    AllScroll,
    ZoomIn,
    ZoomOut,
    DndAsk,
    AllResize,
}

impl CursorShape {
    /// Every shape, in Wayland's order.
    pub const ALL: [CursorShape; 36] = [
        CursorShape::Default,
        CursorShape::ContextMenu,
        CursorShape::Help,
        CursorShape::Pointer,
        CursorShape::Progress,
        CursorShape::Wait,
        CursorShape::Cell,
        CursorShape::Crosshair,
        CursorShape::Text,
        CursorShape::VerticalText,
        CursorShape::Alias,
        CursorShape::Copy,
        CursorShape::Move,
        CursorShape::NoDrop,
        CursorShape::NotAllowed,
        CursorShape::Grab,
        CursorShape::Grabbing,
        CursorShape::EResize,
        CursorShape::NResize,
        CursorShape::NeResize,
        CursorShape::NwResize,
        CursorShape::SResize,
        CursorShape::SeResize,
        CursorShape::SwResize,
        CursorShape::WResize,
        CursorShape::EwResize,
        CursorShape::NsResize,
        CursorShape::NeswResize,
        CursorShape::NwseResize,
        CursorShape::ColResize,
        CursorShape::RowResize,
        CursorShape::AllScroll,
        CursorShape::ZoomIn,
        CursorShape::ZoomOut,
        CursorShape::DndAsk,
        CursorShape::AllResize,
    ];

    /// The CSS / Wayland name, which is also the cursor's file name
    /// (`camellia_wm/cursors/<name>.svg`).
    pub fn name(self) -> &'static str {
        match self {
            CursorShape::Default => "default",
            CursorShape::ContextMenu => "context-menu",
            CursorShape::Help => "help",
            CursorShape::Pointer => "pointer",
            CursorShape::Progress => "progress",
            CursorShape::Wait => "wait",
            CursorShape::Cell => "cell",
            CursorShape::Crosshair => "crosshair",
            CursorShape::Text => "text",
            CursorShape::VerticalText => "vertical-text",
            CursorShape::Alias => "alias",
            CursorShape::Copy => "copy",
            CursorShape::Move => "move",
            CursorShape::NoDrop => "no-drop",
            CursorShape::NotAllowed => "not-allowed",
            CursorShape::Grab => "grab",
            CursorShape::Grabbing => "grabbing",
            CursorShape::EResize => "e-resize",
            CursorShape::NResize => "n-resize",
            CursorShape::NeResize => "ne-resize",
            CursorShape::NwResize => "nw-resize",
            CursorShape::SResize => "s-resize",
            CursorShape::SeResize => "se-resize",
            CursorShape::SwResize => "sw-resize",
            CursorShape::WResize => "w-resize",
            CursorShape::EwResize => "ew-resize",
            CursorShape::NsResize => "ns-resize",
            CursorShape::NeswResize => "nesw-resize",
            CursorShape::NwseResize => "nwse-resize",
            CursorShape::ColResize => "col-resize",
            CursorShape::RowResize => "row-resize",
            CursorShape::AllScroll => "all-scroll",
            CursorShape::ZoomIn => "zoom-in",
            CursorShape::ZoomOut => "zoom-out",
            CursorShape::DndAsk => "dnd-ask",
            CursorShape::AllResize => "all-resize",
        }
    }

    /// The shape whose artwork this one is drawn with. GNOME's build aliases
    /// two: `move` is the arrow and `dnd-ask` is `context-menu`.
    pub fn art(self) -> CursorShape {
        match self {
            CursorShape::Move => CursorShape::Default,
            CursorShape::DndAsk => CursorShape::ContextMenu,
            s => s,
        }
    }

    /// The shapes that have artwork of their own, in atlas order: every shape
    /// but the two aliases.
    pub fn drawn() -> impl Iterator<Item = CursorShape> {
        Self::ALL.into_iter().filter(|s| s.art() == *s)
    }

    /// Animated shapes (the spinners) and their frame count.
    pub fn frames(self) -> u32 {
        match self.art() {
            CursorShape::Wait | CursorShape::Progress => SPINNER_FRAMES,
            _ => 1,
        }
    }
}

/// Frames per spinner, and how long each shows (GNOME's own timing).
pub const SPINNER_FRAMES: u32 = 60;
pub const SPINNER_FRAME_MS: u64 = 16;

/// What an application asked for over its own content (`WindowSelf.SetCursor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppCursor {
    Shape(CursorShape),
    /// No cursor over the application's view.
    Hidden,
}

/// G4b: how much of an application's cursor request a surface honours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorPolicy {
    /// All of it: windows, and the shell surfaces one types into.
    App,
    /// The arrow, but for the I-beam over text: the panel, the dock and what
    /// they host and open. Their toolkit asks for a hand over every button
    /// and resize arrows at its own edges; neither belongs on a bar.
    Arrow,
}

impl CursorPolicy {
    /// The part of `app` this policy lets through.
    pub fn filter(self, app: Option<AppCursor>) -> Option<AppCursor> {
        match (self, app) {
            (CursorPolicy::App, app) => app,
            (CursorPolicy::Arrow, Some(AppCursor::Shape(s)))
                if matches!(s, CursorShape::Text | CursorShape::VerticalText) =>
            {
                app
            }
            (CursorPolicy::Arrow, _) => None,
        }
    }
}

/// A drag-and-drop under way (S6d), as the cursor shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragCursor {
    /// The window under the pointer would take the drop.
    pub accepted: bool,
    /// ... as a copy (else as a move).
    pub copy: bool,
}

/// Who decided the cursor: published in Inspect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorSource {
    /// The window manager's own chrome or grab.
    Wm,
    /// An application, over its own content.
    App,
    /// A drag-and-drop.
    Drag,
    /// Nobody asked: the arrow.
    Default,
}

impl CursorSource {
    pub fn name(self) -> &'static str {
        match self {
            CursorSource::Wm => "wm",
            CursorSource::App => "app",
            CursorSource::Drag => "drag",
            CursorSource::Default => "default",
        }
    }
}

/// The cursor to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorOut {
    pub shape: CursorShape,
    pub visible: bool,
    pub source: CursorSource,
}

/// Everything [`cursor_for`] decides from, gathered by the caller.
#[derive(Clone, Copy, Debug)]
pub struct CursorInputs<'a> {
    pub target: &'a HoverTarget,
    pub grab: &'a Grab,
    /// C6b: the modifier-drag mode is latched.
    pub grab_armed: bool,
    pub drag: Option<DragCursor>,
    /// The request of the view the pointer is over, or of the one holding a
    /// latched press.
    pub app: Option<AppCursor>,
    /// A press that began in an application's content is held (G4 §7.3): the
    /// stream stays with that application wherever the pointer goes, so the
    /// chrome it crosses is not live and does not change the cursor.
    pub latched_to_app: bool,
    /// G4b: hidden by typing until the pointer moves.
    pub hidden_by_typing: bool,
}

/// The shape that indicates dragging `edge`.
pub fn shape_for_edge(edge: ResizeEdge) -> CursorShape {
    match edge {
        ResizeEdge::Left | ResizeEdge::Right => CursorShape::EwResize,
        ResizeEdge::Top | ResizeEdge::Bottom => CursorShape::NsResize,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorShape::NwseResize,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorShape::NeswResize,
    }
}

/// G4b: the one cursor decision (g4b_app_cursor_shapes.md section 5.2). From
/// the top, the first rule that applies wins:
///
/// 1. a drag-and-drop shows what a drop would do;
/// 2. a window move shows the arrow (GNOME's choice), a resize its edge;
/// 3. the window manager's chrome: a resize band its edge, the title bar and
///    the window controls the arrow (C8: libcosmic keeps the arrow over its
///    own header buttons, and a hand there read as a web link);
/// 4. a press held by an application keeps that application's cursor, over
///    chrome too (a text selection dragged out of its window keeps the I-beam);
/// 5. C6b's latched modifier-drag mode shows the open hand over a body: the
///    next press grabs the window, and the mode has no other affordance;
/// 6. an application's own request over its content, `hidden` included;
/// 7. otherwise the arrow.
///
/// Hiding while typing then hides whatever was chosen. An application can
/// therefore never change or hide the cursor over chrome, during a grab or a
/// drag, or over anything but its own content.
pub fn cursor_for(i: &CursorInputs<'_>) -> CursorOut {
    let out = |shape, source| CursorOut { shape, visible: true, source };
    let app = |app: Option<AppCursor>| match app {
        Some(AppCursor::Shape(s)) => out(s, CursorSource::App),
        Some(AppCursor::Hidden) => {
            CursorOut { shape: CursorShape::Default, visible: false, source: CursorSource::App }
        }
        None => out(CursorShape::Default, CursorSource::Default),
    };
    let mut c = if let Some(d) = i.drag {
        let shape = match (d.accepted, d.copy) {
            (false, _) => CursorShape::NoDrop,
            (true, true) => CursorShape::Copy,
            (true, false) => CursorShape::Move,
        };
        out(shape, CursorSource::Drag)
    } else {
        match i.grab {
            Grab::Move { .. } | Grab::SwapDrag { .. } => {
                out(CursorShape::Default, CursorSource::Wm)
            }
            Grab::Resize { edge, .. } => out(shape_for_edge(*edge), CursorSource::Wm),
            Grab::None if i.latched_to_app => app(i.app),
            Grab::None => match i.target {
                HoverTarget::RingEdge(_, edge) => out(shape_for_edge(*edge), CursorSource::Wm),
                HoverTarget::Title(_) | HoverTarget::Control(_, _) => {
                    out(CursorShape::Default, CursorSource::Wm)
                }
                HoverTarget::Body(_) if i.grab_armed => out(CursorShape::Grab, CursorSource::Wm),
                HoverTarget::Body(_) => app(i.app),
                HoverTarget::Desktop => out(CursorShape::Default, CursorSource::Default),
            },
        }
    };
    if i.hidden_by_typing {
        c.visible = false;
    }
    c
}

// --- geometry predicates (the shared hit truth) ------------------------

pub fn rect_contains(r: Rect, x: i32, y: i32) -> bool {
    // i64: a rect grown by a band may end past `i32::MAX` (G4b review).
    let (x, y) = (x as i64, y as i64);
    x >= r.x as i64 && x < r.x as i64 + r.w as i64 && y >= r.y as i64 && y < r.y as i64 + r.h as i64
}

/// How far `(x, y)` lies outside `r`, in pixels (0 when inside). Chebyshev-ish:
/// the larger of the horizontal and vertical overshoot, which is what a
/// hysteresis band wants.
pub fn distance_outside(r: Rect, x: i32, y: i32) -> u32 {
    let (rx, ry, x, y) = (r.x as i64, r.y as i64, x as i64, y as i64);
    let dx = (rx - x).max(x - (rx + r.w as i64 - 1)).max(0);
    let dy = (ry - y).max(y - (ry + r.h as i64 - 1)).max(0);
    dx.max(dy).min(u32::MAX as i64) as u32
}

/// `true` if `inner` lies entirely within `outer`.
pub fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x as i64 + inner.w as i64 <= outer.x as i64 + outer.w as i64
        && inner.y as i64 + inner.h as i64 <= outer.y as i64 + outer.h as i64
}

/// The WM's titlebar strip on `cell`. Empty for a client-decorated window,
/// which has none — so every predicate built on it (controls, the Title
/// target) falls out to nothing for CSD without a special case.
pub fn title_bar_rect(cell: Rect, m: ChromeMetrics, d: DecorationMode) -> Rect {
    Rect { x: cell.x, y: cell.y, w: cell.w, h: decorations::title_strip_height(m, d).min(cell.h) }
}

/// The band at `cell`'s top edge that **drags the window**: the titlebar for
/// an SSD window, C6's thin band over the client's own headerbar for a CSD
/// one. Top is move in both modes; sides and bottom are resize in both.
pub fn move_band_rect(cell: Rect, m: ChromeMetrics, d: DecorationMode) -> Rect {
    Rect { x: cell.x, y: cell.y, w: cell.w, h: decorations::move_band(m, d).min(cell.h) }
}

/// The box of one window control on `cell`'s title bar, or `None` when the
/// strip is too narrow to carry it (C2: a narrow window sheds buttons from the
/// inside out). Delegates to [`control_icons::control_layout`] so the hit
/// boxes and the drawn boxes are one list, not two that must be kept in step.
pub fn control_rect(
    cell: Rect,
    m: ChromeMetrics,
    d: DecorationMode,
    control: WindowControl,
) -> Option<Rect> {
    control_icons::control_layout(title_bar_rect(cell, m, d), m)
        .into_iter()
        .find(|s| s.control == control)
        .map(|s| s.rect)
}

/// Whether a window at `cell` in this state has resize bands at all: a
/// floating window the WM draws chrome for (not fullscreen).
fn has_bands(mode: WindowMode, d: DecorationMode) -> bool {
    mode == WindowMode::Floating && d.wm_owns_chrome()
}

/// `r` grown by `by` on every side.
pub fn grow_rect(r: Rect, by: u32) -> Rect {
    let b = by.min(i32::MAX as u32) as i32;
    Rect {
        x: r.x.saturating_sub(b),
        y: r.y.saturating_sub(b),
        w: r.w.saturating_add(by.saturating_mul(2)),
        h: r.h.saturating_add(by.saturating_mul(2)),
    }
}

/// The area a floating window answers the pointer in: its cell plus the
/// outside resize bands.
pub fn grab_rect(cell: Rect, m: ChromeMetrics) -> Rect {
    grow_rect(cell, m.grab_outset)
}

/// Which resize edge or corner `(x, y)` is in, for a floating window at
/// `cell` (G4b section 11), or `None`.
///
/// Every band reaches `grab_outset` **outside** the visible edge. Inside, the
/// left, right and bottom bands are [`ChromeMetrics::grab_band`] deep and the
/// top band `grab_top_inset` deep; below that the title bar moves the
/// window. A corner is an L running `corner_reach` along both of its edges
/// from the visible corner, at those depths, and wins over the edges.
///
/// The point may lie outside `cell`; [`classify_window`] decides whether this
/// window is the one asked.
pub fn resize_edge_at(
    cell: Rect,
    m: ChromeMetrics,
    d: DecorationMode,
    x: i32,
    y: i32,
) -> Option<ResizeEdge> {
    // A window the WM owns no chrome on (fullscreen) has no grab bands either:
    // its edges belong to the client. Without this the bottom strip of a
    // fullscreen video would resize the window instead of reaching the app.
    if !d.wm_owns_chrome() {
        return None;
    }
    if !rect_contains(grab_rect(cell, m), x, y) {
        return None;
    }
    // Tiny windows: no band deeper than half the window, so opposite bands
    // never overlap and every edge stays reachable.
    let half_w = (cell.w / 2) as i32;
    let half_h = (cell.h / 2) as i32;
    // i64 throughout: the depths are at most half the window, but the window
    // may sit anywhere (G4b review: no overflow from any input).
    let (half_w, half_h) = (half_w as i64, half_h as i64);
    let side = (m.grab_band() as i64).min(half_w);
    let bottom_depth = (m.grab_band() as i64).min(half_h);
    let top_depth = (m.grab_top_inset as i64).min(half_h);
    let reach_x = (m.corner_reach as i64).min(half_w);
    let reach_y = (m.corner_reach as i64).min(half_h);
    let (x, y) = (x as i64, y as i64);

    let left = cell.x as i64;
    let top = cell.y as i64;
    let right = left + cell.w as i64;
    let bottom = top + cell.h as i64;
    // Inside the grown rect, "near an edge" is just "within the inside depth
    // of it": anything outside the cell is already past the edge.
    let near_left = x < left + side;
    let near_right = x >= right - side;
    let near_top = y < top + top_depth;
    let near_bottom = y >= bottom - bottom_depth;
    // Within `corner_reach` of a corner, along its edge.
    let by_left = x < left + reach_x;
    let by_right = x >= right - reach_x;
    let by_top = y < top + reach_y;
    let by_bottom = y >= bottom - reach_y;

    let corner = if (near_left && by_top) || (near_top && by_left) {
        Some(ResizeEdge::TopLeft)
    } else if (near_right && by_top) || (near_top && by_right) {
        Some(ResizeEdge::TopRight)
    } else if (near_left && by_bottom) || (near_bottom && by_left) {
        Some(ResizeEdge::BottomLeft)
    } else if (near_right && by_bottom) || (near_bottom && by_right) {
        Some(ResizeEdge::BottomRight)
    } else {
        None
    };
    corner.or(if near_left {
        Some(ResizeEdge::Left)
    } else if near_right {
        Some(ResizeEdge::Right)
    } else if near_top {
        Some(ResizeEdge::Top)
    } else if near_bottom {
        Some(ResizeEdge::Bottom)
    } else {
        None
    })
}

/// Classify `(x, y)` against one window. `None` means the point is outside the
/// window entirely; [`HoverTarget::Body`] means it is inside but over client
/// pixels the WM does not own.
///
/// This is the function the press path and the hover path share.
pub fn classify_window(w: &HitWindow, m: ChromeMetrics, x: i32, y: i32) -> Option<HoverTarget> {
    let cell = w.rect;
    let bands = has_bands(w.mode, w.decorations);
    let inside = rect_contains(cell, x, y);
    // G4b: a floating window also answers in its outside resize bands, so it
    // is asked before the window beneath it, as on GNOME.
    if !inside && !(bands && rect_contains(grab_rect(cell, m), x, y)) {
        return None;
    }
    // C6: a client-decorated window has an empty title strip, so this finds
    // nothing and the window keeps every pixel of its own headerbar. The
    // controls are tested first, so no resize band (the top-right corner
    // included) ever takes the close button.
    if inside {
        if let Some(control) =
            control_icons::control_at(title_bar_rect(cell, m, w.decorations), m, x, y)
        {
            return Some(HoverTarget::Control(w.id.clone(), control));
        }
    }
    if bands {
        if let Some(edge) = resize_edge_at(cell, m, w.decorations, x, y) {
            return Some(HoverTarget::RingEdge(w.id.clone(), edge));
        }
    }
    if !inside {
        return None;
    }
    if rect_contains(move_band_rect(cell, m, w.decorations), x, y) {
        return Some(HoverTarget::Title(w.id.clone()));
    }
    Some(HoverTarget::Body(w.id.clone()))
}

/// Classify `(x, y)` against a top-to-bottom window list (the order
/// `Workspace::windows_for_hit` returns), so an upper window wins an overlap.
pub fn classify(windows: &[HitWindow], m: ChromeMetrics, x: i32, y: i32) -> HoverTarget {
    for w in windows {
        if let Some(t) = classify_window(w, m, x, y) {
            return t;
        }
    }
    HoverTarget::Desktop
}

/// The on-screen region a target occupies, used for the leave-hysteresis test.
/// `None` for targets with no bounded region (desktop, and a body, whose
/// region is the whole window minus chrome and needs no hysteresis) and for a
/// resize band, whose zone is not a rectangle (a corner is an L) and which
/// [`HoverTracker::update`] measures by re-classifying instead.
pub fn target_region(
    target: &HoverTarget,
    windows: &[HitWindow],
    m: ChromeMetrics,
) -> Option<Rect> {
    let id = target.tile()?;
    let w = windows.iter().find(|w| &w.id == id)?;
    let (cell, d) = (w.rect, w.decorations);
    match target {
        HoverTarget::Title(_) => {
            // G4b: the top resize band takes the top of the move band.
            let band = move_band_rect(cell, m, d);
            if has_bands(w.mode, d) {
                let cut = m.grab_top_inset.min(band.h);
                Some(Rect { x: band.x, y: band.y + cut as i32, w: band.w, h: band.h - cut })
            } else {
                Some(band)
            }
        }
        HoverTarget::Control(_, control) => control_rect(cell, m, d, *control),
        _ => None,
    }
}

/// `m` with the resize bands grown by `by`: the hysteresis twin of the bands
/// themselves. Not the top band's inside depth: grown, it would eat into the
/// move band below it (C6's CSD band is only a few units deeper), so leaving
/// the top band downward is immediate.
fn inflate_bands(m: ChromeMetrics, by: u32) -> ChromeMetrics {
    ChromeMetrics {
        grab_outset: m.grab_outset.saturating_add(by),
        grab_margin: m.grab_margin.saturating_add(by),
        corner_reach: m.corner_reach.saturating_add(by),
        ..m
    }
}

// --- the tracker -------------------------------------------------------

/// One hover transition. Either half may be `None` (entering from the desktop,
/// or leaving to it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverDelta {
    pub leave: Option<HoverTarget>,
    pub enter: Option<HoverTarget>,
}

/// A highlight op the renderer applies. Deliberately expressed as *intent*
/// rather than a Flatland call: C8's chips are the surface it lands on.
///
/// One variant, on purpose. C7 designed three; the ring edge glow and the
/// title glow were withdrawn on 2026-08-27 (C7 §10) because the cursor shape
/// already answers the resize question and a title bar needs no hint that it
/// drags. Only the control highlight is hit confidence rather than decoration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HighlightOp {
    /// Turn one window control's hover highlight on/off.
    SetControlGlow { id: TileId, control: WindowControl, on: bool },
}

/// The enter/leave ops for one transition. Leave ops precede enter ops so a
/// move between two adjacent affordances never leaves both lit.
pub fn highlight_ops(delta: &HoverDelta) -> Vec<HighlightOp> {
    let mut out = Vec::new();
    if let Some(t) = &delta.leave {
        push_glow(&mut out, t, false);
    }
    if let Some(t) = &delta.enter {
        push_glow(&mut out, t, true);
    }
    out
}

fn push_glow(out: &mut Vec<HighlightOp>, t: &HoverTarget, on: bool) {
    match t {
        HoverTarget::Control(id, control) => {
            out.push(HighlightOp::SetControlGlow { id: id.clone(), control: *control, on })
        }
        HoverTarget::RingEdge(..)
        | HoverTarget::Title(_)
        | HoverTarget::Body(_)
        | HoverTarget::Desktop => {}
    }
}

/// Tracks what the pointer is over, with leave-hysteresis and grab pinning.
/// Single-pointer by construction (C7 decision 2 — Fuchsia mouse; touch has
/// no hover).
#[derive(Clone, Debug, Default)]
pub struct HoverTracker {
    current: HoverTarget,
}

impl HoverTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> &HoverTarget {
        &self.current
    }

    /// Feed a pointer position. Returns the transition, or `None` if nothing
    /// changed (the common case — a move within one region emits nothing).
    ///
    /// Two rules bend raw classification:
    ///
    /// - **Grab pinning.** While a grab is active the tracker holds the
    ///   grabbed affordance, whatever the pointer is over. A drag-resize that
    ///   pulls the pointer off the window must not un-highlight the edge being
    ///   dragged.
    /// - **Hysteresis.** Leaving the current target requires the pointer to be
    ///   more than `hover_hysteresis` px outside it, so a pointer sitting on a
    ///   boundary does not emit a transition per sample.
    pub fn update(
        &mut self,
        windows: &[HitWindow],
        m: ChromeMetrics,
        grab: &Grab,
        x: i32,
        y: i32,
    ) -> Option<HoverDelta> {
        let next = match grab {
            Grab::None => {
                let raw = classify(windows, m, x, y);
                if raw == self.current {
                    return None;
                }
                // Hysteresis: stay on the current target while the pointer is
                // still within the band around it.
                //
                // **Except** when the incoming target is *nested inside* the
                // current one. The close button lives inside the title bar, so
                // a pointer moving onto it is still zero pixels outside the
                // title strip; without this carve-out the tracker would sit on
                // `Title` forever and the close button would never show its
                // own cursor shape. A nested affordance has its own crisp
                // boundary and cannot flicker against its parent, which is the
                // only thing hysteresis exists to prevent.
                // G4b: a resize band is held while the point would still
                // classify as it with every band `hover_hysteresis` wider.
                // Controls are tested first in that classification too, so
                // the close button inside the top-right corner still takes
                // over at its own boundary (G4 §8.4's lesson).
                if m.hover_hysteresis > 0
                    && matches!(self.current, HoverTarget::RingEdge(_, _))
                    && classify(windows, inflate_bands(m, m.hover_hysteresis), x, y) == self.current
                {
                    return None;
                }
                // A window control or a resize band owns its pixels outright
                // (both are classified before the title), so entering one is
                // never delayed; hysteresis applies when leaving it. G4b
                // found the title's region starting below a control's top
                // edge, which made "nested" false and held `Title` over the
                // buttons (G4 §8.4's bug by another door).
                let crisp = matches!(raw, HoverTarget::Control(_, _) | HoverTarget::RingEdge(_, _));
                if m.hover_hysteresis > 0 && self.current.is_chrome() && !crisp {
                    if let Some(region) = target_region(&self.current, windows, m) {
                        let nested = target_region(&raw, windows, m)
                            .is_some_and(|inner| rect_contains_rect(region, inner));
                        if !nested && distance_outside(region, x, y) <= m.hover_hysteresis {
                            return None;
                        }
                    }
                }
                raw
            }
            Grab::Move { id, .. } | Grab::SwapDrag { id, .. } => HoverTarget::Title(id.clone()),
            Grab::Resize { id, edge, .. } => HoverTarget::RingEdge(id.clone(), *edge),
        };
        if next == self.current {
            return None;
        }
        let leave = std::mem::replace(&mut self.current, next.clone());
        Some(HoverDelta {
            leave: (leave != HoverTarget::Desktop).then_some(leave),
            enter: (next != HoverTarget::Desktop).then_some(next),
        })
    }

    /// Drop any state referring to `id` (window closed / parked). Returns the
    /// leave transition if the tracker was pointing at it.
    pub fn forget(&mut self, id: &TileId) -> Option<HoverDelta> {
        if self.current.tile() != Some(id) {
            return None;
        }
        let leave = std::mem::take(&mut self.current);
        Some(HoverDelta { leave: Some(leave), enter: None })
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn m() -> ChromeMetrics {
        ChromeMetrics::default()
    }

    /// The window manager's own answer: no drag, no application request.
    fn wm_shape(target: &HoverTarget, grab: &Grab) -> CursorShape {
        cursor_for(&CursorInputs {
            target,
            grab,
            grab_armed: false,
            drag: None,
            app: None,
            latched_to_app: false,
            hidden_by_typing: false,
        })
        .shape
    }

    /// One floating window at (100,100) 300x200, one tiled at (500,0) 200x200.
    fn two_windows() -> Vec<HitWindow> {
        vec![
            HitWindow::new(
                tid("f"),
                Rect { x: 100, y: 100, w: 300, h: 200 },
                WindowMode::Floating,
                DecorationMode::Ssd,
            ),
            HitWindow::new(
                tid("t"),
                Rect { x: 500, y: 0, w: 200, h: 200 },
                WindowMode::Tiled,
                DecorationMode::Ssd,
            ),
        ]
    }

    /// The same pair, but the floating window draws its own headerbar (C6).
    fn two_windows_csd() -> Vec<HitWindow> {
        let mut w = two_windows();
        w[0].decorations = DecorationMode::Csd;
        w
    }

    #[test]
    fn classify_title_body_and_desktop() {
        let w = two_windows();
        // Title strip of the floating window, clear of the control row.
        assert_eq!(classify(&w, m(), 200, 110), HoverTarget::Title(tid("f")));
        // Body: below the title, away from the edges.
        assert_eq!(classify(&w, m(), 250, 200), HoverTarget::Body(tid("f")));
        // Nothing there.
        assert_eq!(classify(&w, m(), 50, 50), HoverTarget::Desktop);
        // Tiled window gets a title bar but never a resize edge. Probed near
        // its left edge: the right of any title strip is the control row.
        assert_eq!(classify(&w, m(), 520, 10), HoverTarget::Title(tid("t")));
        assert_eq!(classify(&w, m(), 501, 150), HoverTarget::Body(tid("t")));
    }

    #[test]
    fn classify_close_button_wins_the_title_strip() {
        let w = two_windows();
        // Close button sits inset from the right of the strip.
        let close = control_rect(w[0].rect, m(), DecorationMode::Ssd, WindowControl::Close)
            .expect("close button fits");
        assert_eq!(
            classify(&w, m(), close.x + 1, close.y + 1),
            HoverTarget::Control(tid("f"), WindowControl::Close)
        );
        // One pixel to its left is still the title bar.
        assert_eq!(classify(&w, m(), close.x - 2, close.y + 1), HoverTarget::Title(tid("f")));
    }

    /// C2: all three controls are nested in the title strip and each wins it,
    /// with the title bar still reachable to their left. Table-driven over the
    /// whole set, because C7 §9's lesson was that testing one nested region
    /// says nothing about the others.
    #[test]
    fn classify_every_window_control_wins_the_title_strip() {
        let w = two_windows();
        for control in WindowControl::ALL {
            let r =
                control_rect(w[0].rect, m(), DecorationMode::Ssd, control).expect("control fits");
            assert_eq!(
                classify(&w, m(), r.x + 1, r.y + 1),
                HoverTarget::Control(tid("f"), control),
                "{control:?}"
            );
            // C8: the chip is the affordance; the cursor stays an arrow.
            assert_eq!(
                wm_shape(&HoverTarget::Control(tid("f"), control), &Grab::None),
                CursorShape::Default,
                "{control:?}"
            );
        }
        // Left of the leftmost control is still the title bar (drag to move).
        let leftmost =
            control_rect(w[0].rect, m(), DecorationMode::Ssd, WindowControl::Minimize).unwrap();
        assert_eq!(classify(&w, m(), leftmost.x - 2, leftmost.y + 1), HoverTarget::Title(tid("f")));
    }

    /// The C7 §9 hysteresis carve-out, now with three adjacent nested regions
    /// rather than one: sliding along the control row must emit a transition
    /// at every button, not stick on the first.
    #[test]
    fn sliding_across_the_control_row_transitions_at_every_button() {
        let w = two_windows();
        let mut h = HoverTracker::new();
        h.update(&w, m(), &Grab::None, 150, 110);
        assert_eq!(*h.current(), HoverTarget::Title(tid("f")));

        for control in WindowControl::ALL {
            let r =
                control_rect(w[0].rect, m(), DecorationMode::Ssd, control).expect("control fits");
            let d = h
                .update(&w, m(), &Grab::None, r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
                .unwrap_or_else(|| panic!("entering {control:?} must emit a transition"));
            assert_eq!(d.enter, Some(HoverTarget::Control(tid("f"), control)));
        }
    }

    /// §8.8.3 — a client-decorated window has **no** WM titlebar and no
    /// controls, so every pixel of its own headerbar reaches it. The one thing
    /// the WM keeps is a thin band at the very top to drag the window by,
    /// because a client cannot move itself.
    #[test]
    fn decorations_csd_window_has_no_titlebar_but_stays_movable() {
        let ssd = two_windows();
        let csd = two_windows_csd();
        let cell = csd[0].rect; // (100, 100, 300, 200)

        // Where an SSD window has controls, a CSD one has client pixels.
        for control in WindowControl::ALL {
            let r = control_rect(cell, m(), DecorationMode::Ssd, control).expect("ssd fits");
            // Probe the button's centre. Its top edge would sit inside the CSD
            // drag band, which is the WM's in both modes -- the interesting
            // difference is what the *rest* of the button's area does.
            let (cx, cy) = (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2);
            assert!(cy >= cell.y + m().csd_drag_band as i32, "probe must clear the drag band");
            assert_eq!(classify(&ssd, m(), cx, cy), HoverTarget::Control(tid("f"), control));
            assert_eq!(
                classify(&csd, m(), cx, cy),
                HoverTarget::Body(tid("f")),
                "{control:?} must not exist on a CSD window"
            );
            assert_eq!(control_rect(cell, m(), DecorationMode::Csd, control), None);
        }

        // The top band still moves the window, below G4b's top resize band...
        let band = m().csd_drag_band as i32;
        let top = m().grab_top_inset as i32;
        assert_eq!(
            classify(&csd, m(), 250, cell.y),
            HoverTarget::RingEdge(tid("f"), ResizeEdge::Top)
        );
        assert_eq!(classify(&csd, m(), 250, cell.y + top), HoverTarget::Title(tid("f")));
        assert_eq!(classify(&csd, m(), 250, cell.y + band - 1), HoverTarget::Title(tid("f")));
        // ...and immediately below it the client has its headerbar back, where
        // an SSD window would still be showing titlebar.
        assert_eq!(classify(&csd, m(), 250, cell.y + band), HoverTarget::Body(tid("f")));
        assert_eq!(classify(&ssd, m(), 250, cell.y + band), HoverTarget::Title(tid("f")));
    }

    /// The side and bottom resize bands are the WM's in both modes — C6
    /// changes who draws the titlebar, not who resizes the window.
    #[test]
    fn decorations_csd_keeps_every_resize_band() {
        let csd = two_windows_csd();
        let cell = csd[0].rect;
        let right = cell.x + cell.w as i32;
        let bottom = cell.y + cell.h as i32;
        for (x, y, want) in [
            (cell.x + 1, cell.y + 150, ResizeEdge::Left),
            (right - 2, cell.y + 150, ResizeEdge::Right),
            (250, bottom - 2, ResizeEdge::Bottom),
            (cell.x + 1, bottom - 2, ResizeEdge::BottomLeft),
            (right - 2, bottom - 2, ResizeEdge::BottomRight),
        ] {
            assert_eq!(
                classify(&csd, m(), x, y),
                HoverTarget::RingEdge(tid("f"), want),
                "({x}, {y}) should be {want:?}"
            );
        }
        // A CSD window's top band is exactly as deep as its side bands, so the
        // top corners are reachable through the sides just as they are for SSD.
        assert_eq!(m().csd_drag_band, m().grab_band());
    }

    #[test]
    fn resize_edges_and_corner_priority() {
        let cell = Rect { x: 100, y: 100, w: 300, h: 200 };
        let band = m().grab_band() as i32; // 6 + 4 = 10
        // Left band, below the title bar.
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, 101, 200),
            Some(ResizeEdge::Left)
        );
        // Right band.
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, 399, 200),
            Some(ResizeEdge::Right)
        );
        // Bottom band, away from the sides.
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, 250, 299),
            Some(ResizeEdge::Bottom)
        );
        // Corners win where the bands overlap.
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, 101, 299),
            Some(ResizeEdge::BottomLeft)
        );
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, 399, 299),
            Some(ResizeEdge::BottomRight)
        );
        // Interior: nothing.
        assert_eq!(resize_edge_at(cell, m(), DecorationMode::Ssd, 250, 200), None);
        // Below the top band, the title strip is the move handle...
        assert_eq!(resize_edge_at(cell, m(), DecorationMode::Ssd, 250, 110), None);
        // ...but G4b's top-left corner arm reaches down the left edge.
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, 101, 110),
            Some(ResizeEdge::TopLeft)
        );
        // grab_margin really inflates: a point `floating_border` px in — which
        // is past the *visual* ring — is still a resize hit.
        let just_inside = 100 + m().floating_border as i32;
        assert!(just_inside < 100 + band);
        assert_eq!(
            resize_edge_at(cell, m(), DecorationMode::Ssd, just_inside, 200),
            Some(ResizeEdge::Left)
        );
    }

    #[test]
    fn grab_margin_zero_matches_the_bare_border() {
        let cell = Rect { x: 0, y: 0, w: 200, h: 200 };
        let mut mm = m();
        mm.grab_margin = 0;
        assert_eq!(mm.grab_band(), mm.floating_border);
        // Probed off the border itself rather than a literal, so the test
        // tracks the theme default instead of pinning a stale one.
        let b = mm.floating_border as i32;
        assert_eq!(
            resize_edge_at(cell, mm, DecorationMode::Ssd, b - 1, 100),
            Some(ResizeEdge::Left)
        );
        assert_eq!(resize_edge_at(cell, mm, DecorationMode::Ssd, b, 100), None);
    }

    #[test]
    fn upper_window_wins_an_overlap() {
        // Two floating windows, the first (top of the list) overlapping the
        // second. `windows_for_hit` yields top-to-bottom.
        let w = vec![
            HitWindow::new(
                tid("top"),
                Rect { x: 100, y: 100, w: 200, h: 200 },
                WindowMode::Floating,
                DecorationMode::Ssd,
            ),
            HitWindow::new(
                tid("bot"),
                Rect { x: 150, y: 150, w: 200, h: 200 },
                WindowMode::Floating,
                DecorationMode::Ssd,
            ),
        ];
        assert_eq!(classify(&w, m(), 200, 200), HoverTarget::Body(tid("top")));
        // Outside `top`, inside `bot`.
        assert_eq!(classify(&w, m(), 330, 330), HoverTarget::Body(tid("bot")));
    }

    #[test]
    fn hysteresis_emits_one_enter_and_one_leave() {
        let w = two_windows();
        let mut h = HoverTracker::new();
        fn count(counters: &mut (i32, i32), d: Option<HoverDelta>) {
            if let Some(d) = d {
                if d.enter.is_some() {
                    counters.0 += 1;
                }
                if d.leave.is_some() {
                    counters.1 += 1;
                }
            }
        }
        let mut c = (0, 0);
        // Enter the title bar.
        count(&mut c, h.update(&w, m(), &Grab::None, 200, 110));
        assert_eq!(c.0, 1);
        // Oscillate +-1 px across the bottom boundary of the strip (y = 128).
        // Every one of these is within the hysteresis band, so nothing fires.
        for _ in 0..10 {
            count(&mut c, h.update(&w, m(), &Grab::None, 200, 129));
            count(&mut c, h.update(&w, m(), &Grab::None, 200, 127));
        }
        assert_eq!(c, (1, 0), "oscillation must not emit");
        // Now leave decisively.
        count(&mut c, h.update(&w, m(), &Grab::None, 200, 200));
        assert_eq!(c, (2, 1)); // entered Body, left Title
    }

    /// The close button is nested inside the title bar, so the pointer moving
    /// onto it is still zero pixels outside the strip. Hysteresis must not
    /// swallow that transition — found on FEMU during G4 QA, where every edge
    /// shape worked and the close button alone never showed its hand cursor.
    #[test]
    fn nested_close_button_beats_hysteresis() {
        // (C2 kept this test as-is for the close button specifically; the
        // whole-row version is `sliding_across_the_control_row_...` above.)
        let w = two_windows();
        let close = control_rect(w[0].rect, m(), DecorationMode::Ssd, WindowControl::Close)
            .expect("close button fits");
        let mut h = HoverTracker::new();

        // Land on the title bar first, well clear of the close button.
        h.update(&w, m(), &Grab::None, 150, 110);
        assert_eq!(*h.current(), HoverTarget::Title(tid("f")));

        // Slide onto the close button: the transition must fire immediately.
        let d = h
            .update(&w, m(), &Grab::None, close.x + 2, close.y + 2)
            .expect("entering the close button must emit a transition");
        assert_eq!(d.leave, Some(HoverTarget::Title(tid("f"))));
        assert_eq!(d.enter, Some(HoverTarget::Control(tid("f"), WindowControl::Close)));
        assert_eq!(
            wm_shape(h.current(), &Grab::None),
            CursorShape::Default,
            "C8: the chip is the affordance; the cursor stays an arrow"
        );

        // And back out to the strip: the close button's own boundary is crisp,
        // so leaving it more than the hysteresis band does transition. Aim
        // left of the *whole* control row — since C2 the pixels just left of
        // close belong to the maximize button, not to the title bar.
        let leftmost =
            control_rect(w[0].rect, m(), DecorationMode::Ssd, WindowControl::Minimize).unwrap();
        let d = h
            .update(&w, m(), &Grab::None, leftmost.x - 6, close.y + 2)
            .expect("leaving the close button must emit a transition");
        assert_eq!(d.enter, Some(HoverTarget::Title(tid("f"))));
    }

    #[test]
    fn rect_containment() {
        let outer = Rect { x: 0, y: 0, w: 100, h: 50 };
        assert!(rect_contains_rect(outer, Rect { x: 10, y: 10, w: 20, h: 20 }));
        assert!(rect_contains_rect(outer, outer));
        assert!(!rect_contains_rect(outer, Rect { x: 90, y: 10, w: 20, h: 20 }));
        assert!(!rect_contains_rect(outer, Rect { x: -1, y: 0, w: 10, h: 10 }));
    }

    #[test]
    fn grab_pins_the_hover_target() {
        let w = two_windows();
        let mut h = HoverTracker::new();
        h.update(&w, m(), &Grab::None, 101, 299); // BottomLeft corner
        assert_eq!(*h.current(), HoverTarget::RingEdge(tid("f"), ResizeEdge::BottomLeft));

        let grab = Grab::begin_resize(
            tid("f"),
            ResizeEdge::BottomLeft,
            Rect { x: 100, y: 100, w: 300, h: 200 },
            101,
            299,
        );
        // Pointer runs far away; the grabbed edge stays pinned and nothing is
        // emitted.
        assert_eq!(h.update(&w, m(), &grab, 900, 900), None);
        assert_eq!(*h.current(), HoverTarget::RingEdge(tid("f"), ResizeEdge::BottomLeft));

        // Grab ends over the desktop: hover truth is restored with a leave.
        let d = h.update(&w, m(), &Grab::None, 900, 900).expect("transition on grab end");
        assert_eq!(d.leave, Some(HoverTarget::RingEdge(tid("f"), ResizeEdge::BottomLeft)));
        assert_eq!(d.enter, None);
    }

    #[test]
    fn shape_table_is_total_and_grab_wins() {
        // Hover, no grab.
        assert_eq!(wm_shape(&HoverTarget::Desktop, &Grab::None), CursorShape::Default);
        assert_eq!(wm_shape(&HoverTarget::Body(tid("a")), &Grab::None), CursorShape::Default);
        assert_eq!(wm_shape(&HoverTarget::Title(tid("a")), &Grab::None), CursorShape::Default);
        assert_eq!(
            wm_shape(&HoverTarget::Control(tid("a"), WindowControl::Close), &Grab::None),
            CursorShape::Default
        );
        for (edge, want) in [
            (ResizeEdge::Left, CursorShape::EwResize),
            (ResizeEdge::Right, CursorShape::EwResize),
            (ResizeEdge::Top, CursorShape::NsResize),
            (ResizeEdge::Bottom, CursorShape::NsResize),
            (ResizeEdge::TopLeft, CursorShape::NwseResize),
            (ResizeEdge::BottomRight, CursorShape::NwseResize),
            (ResizeEdge::TopRight, CursorShape::NeswResize),
            (ResizeEdge::BottomLeft, CursorShape::NeswResize),
        ] {
            assert_eq!(
                wm_shape(&HoverTarget::RingEdge(tid("a"), edge), &Grab::None),
                want,
                "edge {edge:?}"
            );
            // An active resize grab pins the shape regardless of hover.
            let g = Grab::begin_resize(tid("a"), edge, Rect::zero(), 0, 0);
            assert_eq!(wm_shape(&HoverTarget::Desktop, &g), want, "grabbed {edge:?}");
        }
        // G4b: a move grab shows the plain arrow (GNOME's choice), even over
        // a resize edge.
        let mv = Grab::begin_move(tid("a"), Rect::zero(), 0, 0);
        assert_eq!(
            wm_shape(&HoverTarget::RingEdge(tid("a"), ResizeEdge::Left), &mv),
            CursorShape::Default
        );
        // Text is an application's to ask for: the WM's own table never
        // yields it.
        for t in [
            HoverTarget::Desktop,
            HoverTarget::Body(tid("a")),
            HoverTarget::Title(tid("a")),
            HoverTarget::Control(tid("a"), WindowControl::Close),
            HoverTarget::RingEdge(tid("a"), ResizeEdge::Left),
        ] {
            assert_ne!(wm_shape(&t, &Grab::None), CursorShape::Text);
        }
    }

    #[test]
    fn highlight_ops_are_leave_then_enter() {
        // Sliding along the control row: the old chip goes out before the new
        // one lights, so no frame shows two.
        let d = HoverDelta {
            leave: Some(HoverTarget::Control(tid("a"), WindowControl::Maximize)),
            enter: Some(HoverTarget::Control(tid("a"), WindowControl::Close)),
        };
        assert_eq!(
            highlight_ops(&d),
            vec![
                HighlightOp::SetControlGlow {
                    id: tid("a"),
                    control: WindowControl::Maximize,
                    on: false
                },
                HighlightOp::SetControlGlow {
                    id: tid("a"),
                    control: WindowControl::Close,
                    on: true
                },
            ]
        );
        // C7 §10: edges, titles, bodies and the desktop contribute no ops --
        // only a control is highlighted.
        let d = HoverDelta {
            leave: Some(HoverTarget::RingEdge(tid("a"), ResizeEdge::Left)),
            enter: Some(HoverTarget::Title(tid("a"))),
        };
        assert!(highlight_ops(&d).is_empty());
        let d = HoverDelta {
            leave: Some(HoverTarget::Body(tid("a"))),
            enter: Some(HoverTarget::Desktop),
        };
        assert!(highlight_ops(&d).is_empty());
    }

    #[test]
    fn repeated_states_emit_no_ops() {
        let w = two_windows();
        let mut h = HoverTracker::new();
        assert!(h.update(&w, m(), &Grab::None, 200, 110).is_some());
        // Same region, different pixel: no transition, so no ops at all.
        for x in 201..260 {
            assert_eq!(h.update(&w, m(), &Grab::None, x, 110), None);
        }
    }

    #[test]
    fn forget_emits_a_leave_for_the_hovered_window_only() {
        let w = two_windows();
        let mut h = HoverTracker::new();
        h.update(&w, m(), &Grab::None, 200, 110);
        assert_eq!(h.forget(&tid("t")), None);
        let d = h.forget(&tid("f")).expect("hovered window closing emits a leave");
        assert_eq!(d.leave, Some(HoverTarget::Title(tid("f"))));
        assert_eq!(*h.current(), HoverTarget::Desktop);
    }

    #[test]
    fn distance_outside_is_zero_inside() {
        let r = Rect { x: 10, y: 10, w: 10, h: 10 };
        assert_eq!(distance_outside(r, 15, 15), 0);
        assert_eq!(distance_outside(r, 10, 10), 0);
        assert_eq!(distance_outside(r, 19, 19), 0);
        assert_eq!(distance_outside(r, 22, 15), 3);
        assert_eq!(distance_outside(r, 15, 7), 3);
    }

    /// G4b: the shape set is Wayland's 36, every name is distinct, and the
    /// two aliases are the only shapes without art of their own.
    #[test]
    fn the_shape_set_is_waylands() {
        let names: std::collections::HashSet<_> =
            CursorShape::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), 36);
        assert_eq!(CursorShape::drawn().count(), 34);
        assert_eq!(CursorShape::Move.art(), CursorShape::Default);
        assert_eq!(CursorShape::DndAsk.art(), CursorShape::ContextMenu);
        assert_eq!(CursorShape::Wait.frames(), SPINNER_FRAMES);
        assert_eq!(CursorShape::Text.frames(), 1);
    }

    /// The tracker's target is **synthesized** from an active grab, not hit
    /// from the pointer position — so when the grab ends it is describing a
    /// gesture that is over, and the next classification must come from the
    /// real geometry. Anything reading `current()` between those two moments
    /// (the cursor shape, at release time) gets a stale answer.
    #[test]
    fn a_grabs_pin_is_replaced_by_a_real_hit_once_the_grab_ends() {
        let windows = two_windows();
        let rect = Rect { x: 100, y: 100, w: 300, h: 200 };
        let mut h = HoverTracker::new();

        // Pointer well inside the body, mid-resize: the pin says "right edge"
        // even though the pointer is nowhere near one.
        let grab = Grab::begin_resize(tid("f"), ResizeEdge::Right, rect, 250, 200);
        h.update(&windows, m(), &grab, 250, 200);
        assert_eq!(h.current(), &HoverTarget::RingEdge(tid("f"), ResizeEdge::Right));
        assert_eq!(wm_shape(h.current(), &grab), CursorShape::EwResize);

        // The grab ends. Until something re-classifies, the pin stands -- and
        // so would the resize cursor.
        let none = Grab::None;
        assert_eq!(wm_shape(h.current(), &none), CursorShape::EwResize);

        // Re-classifying at the same position gives the truth: the body.
        h.update(&windows, m(), &none, 250, 200);
        assert_eq!(h.current(), &HoverTarget::Body(tid("f")));
        assert_eq!(wm_shape(h.current(), &none), CursorShape::Default);
    }

    /// A window the WM owns no chrome on (fullscreen) has no title bar, no
    /// controls, no move band and **no resize bands** — the whole rect is the
    /// client's body.
    ///
    /// The resize case is the one that needed an explicit guard: every other
    /// predicate falls out of a zero-height title strip on its own, but
    /// `resize_edge_at` measures *inward from the edges* and a zero move band
    /// would have left the entire rect eligible, so the bottom strip of a
    /// fullscreen video would have resized the window instead of reaching the
    /// app.
    #[test]
    fn hover_fullscreen_window_is_all_body() {
        let cell = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let d = DecorationMode::None;
        assert_eq!(title_bar_rect(cell, m(), d).h, 0);
        assert_eq!(move_band_rect(cell, m(), d).h, 0);
        for control in [WindowControl::Minimize, WindowControl::Maximize, WindowControl::Close] {
            assert_eq!(control_rect(cell, m(), d, control), None, "{control:?}");
        }
        // Every edge, corner and interior point: no resize band anywhere.
        for (x, y) in [
            (0, 0),
            (959, 0),
            (1919, 0),
            (0, 539),
            (1919, 539),
            (0, 1079),
            (959, 1079),
            (1919, 1079),
            (960, 540),
        ] {
            assert_eq!(resize_edge_at(cell, m(), d, x, y), None, "({x}, {y})");
        }
        // And the classifier agrees: a press anywhere is the body.
        let w = vec![HitWindow::new(TileId("fs".into()), cell, WindowMode::Floating, d)];
        for (x, y) in [(0, 0), (960, 5), (1919, 1079), (960, 540)] {
            assert_eq!(
                classify(&w, m(), x, y),
                HoverTarget::Body(TileId("fs".into())),
                "({x}, {y})"
            );
        }
    }

    // --- G4b: wider resize edges (section 11) ------------------------------

    fn one(d: DecorationMode) -> Vec<HitWindow> {
        vec![HitWindow::new(
            tid("w"),
            Rect { x: 100, y: 100, w: 400, h: 300 },
            WindowMode::Floating,
            d,
        )]
    }

    fn edge(w: &[HitWindow], x: i32, y: i32) -> Option<ResizeEdge> {
        match classify(w, m(), x, y) {
            HoverTarget::RingEdge(_, e) => Some(e),
            _ => None,
        }
    }

    /// §14 test 8: every band at its outer and inner limit and one past each,
    /// for SSD and CSD alike.
    #[test]
    fn bands_reach_outside_and_inside_to_their_limits() {
        let mm = m();
        let (o, s, t) = (mm.grab_outset as i32, mm.grab_band() as i32, mm.grab_top_inset as i32);
        for d in [DecorationMode::Ssd, DecorationMode::Csd] {
            let w = one(d);
            let (l, top, r, b) = (100, 100, 500, 400);
            let mid_x = 300;
            let mid_y = 250;
            // Left.
            assert_eq!(edge(&w, l - o, mid_y), Some(ResizeEdge::Left), "{d:?}");
            assert_eq!(classify(&w, mm, l - o - 1, mid_y), HoverTarget::Desktop, "{d:?}");
            assert_eq!(edge(&w, l + s - 1, mid_y), Some(ResizeEdge::Left), "{d:?}");
            assert_eq!(edge(&w, l + s, mid_y), None, "{d:?}");
            // Right (half-open: the last pixel inside is r - 1).
            assert_eq!(edge(&w, r + o - 1, mid_y), Some(ResizeEdge::Right), "{d:?}");
            assert_eq!(classify(&w, mm, r + o, mid_y), HoverTarget::Desktop, "{d:?}");
            assert_eq!(edge(&w, r - s, mid_y), Some(ResizeEdge::Right), "{d:?}");
            assert_eq!(edge(&w, r - s - 1, mid_y), None, "{d:?}");
            // Bottom.
            assert_eq!(edge(&w, mid_x, b + o - 1), Some(ResizeEdge::Bottom), "{d:?}");
            assert_eq!(classify(&w, mm, mid_x, b + o), HoverTarget::Desktop, "{d:?}");
            assert_eq!(edge(&w, mid_x, b - s), Some(ResizeEdge::Bottom), "{d:?}");
            assert_eq!(edge(&w, mid_x, b - s - 1), None, "{d:?}");
            // Top: outside, and the top `grab_top_inset` inside.
            assert_eq!(edge(&w, mid_x, top - o), Some(ResizeEdge::Top), "{d:?}");
            assert_eq!(classify(&w, mm, mid_x, top - o - 1), HoverTarget::Desktop, "{d:?}");
            assert_eq!(edge(&w, mid_x, top + t - 1), Some(ResizeEdge::Top), "{d:?}");
            assert_eq!(classify(&w, mm, mid_x, top + t), HoverTarget::Title(tid("w")), "{d:?}");
        }
    }

    /// §14 test 9: the corners are L-shaped arms `corner_reach` long, outside
    /// as well as inside, and the controls win inside the top-right one.
    #[test]
    fn corners_are_ls_along_both_edges() {
        let mm = m();
        let (o, r) = (mm.grab_outset as i32, mm.corner_reach as i32);
        let w = one(DecorationMode::Ssd);
        // Top-left: out beyond both edges, along the top, down the left.
        assert_eq!(edge(&w, 100 - o, 100 - o), Some(ResizeEdge::TopLeft));
        assert_eq!(edge(&w, 100 + r - 1, 100 - 1), Some(ResizeEdge::TopLeft));
        assert_eq!(edge(&w, 100 + r, 100 - 1), Some(ResizeEdge::Top));
        assert_eq!(edge(&w, 100 - 1, 100 + r - 1), Some(ResizeEdge::TopLeft));
        assert_eq!(edge(&w, 100 - 1, 100 + r), Some(ResizeEdge::Left));
        // Not a square: inside both arms' depth is the window.
        assert_eq!(edge(&w, 100 + r - 1, 100 + r - 1), None);
        // The other three.
        assert_eq!(edge(&w, 500 + o - 1, 100 - o), Some(ResizeEdge::TopRight));
        assert_eq!(edge(&w, 100 - o, 400 + o - 1), Some(ResizeEdge::BottomLeft));
        assert_eq!(edge(&w, 500 + o - 1, 400 + o - 1), Some(ResizeEdge::BottomRight));
        // The close button is inside the top-right corner's reach and wins.
        let close = control_rect(w[0].rect, mm, DecorationMode::Ssd, WindowControl::Close).unwrap();
        assert_eq!(
            classify(&w, mm, close.x + close.w as i32 - 1, close.y + 1),
            HoverTarget::Control(tid("w"), WindowControl::Close)
        );
    }

    /// §14 test 10: an upper window's outside band beats a lower window's
    /// body; a lower window's band never beats an upper window's body.
    #[test]
    fn bands_and_stacking() {
        let w = vec![
            HitWindow::new(
                tid("top"),
                Rect { x: 100, y: 100, w: 200, h: 200 },
                WindowMode::Floating,
                DecorationMode::Ssd,
            ),
            HitWindow::new(
                tid("bot"),
                Rect { x: 50, y: 50, w: 400, h: 400 },
                WindowMode::Floating,
                DecorationMode::Ssd,
            ),
        ];
        // Just right of `top`, over `bot`'s body: `top`'s outside band.
        assert_eq!(
            classify(&w, m(), 302, 200),
            HoverTarget::RingEdge(tid("top"), ResizeEdge::Right)
        );
        // `bot`'s right edge, where nothing is above it.
        assert_eq!(
            classify(&w, m(), 451, 200),
            HoverTarget::RingEdge(tid("bot"), ResizeEdge::Right)
        );
        // `bot`'s outside band at (47, 200) is free; but inside `top`, `top`
        // wins even where `bot`'s band would be (none here: `bot` is larger).
        let w2 = vec![w[1].clone(), w[0].clone()];
        // Now `bot` is on top and covers `top` entirely: `top`'s bands are
        // under `bot`'s body.
        assert_eq!(classify(&w2, m(), 302, 200), HoverTarget::Body(tid("bot")));
    }

    /// §14 test 11: no bands on tiled or fullscreen windows.
    #[test]
    fn only_floating_windows_with_chrome_have_bands() {
        let mut w = one(DecorationMode::Ssd);
        w[0].mode = WindowMode::Tiled;
        assert_eq!(classify(&w, m(), 97, 250), HoverTarget::Desktop);
        assert_eq!(classify(&w, m(), 101, 250), HoverTarget::Body(tid("w")));
        let w = one(DecorationMode::None);
        assert_eq!(classify(&w, m(), 97, 250), HoverTarget::Desktop);
    }

    /// §14 test 12: hysteresis holds a band for a couple of pixels, but a
    /// window control inside a corner takes over at its own boundary.
    #[test]
    fn hysteresis_holds_bands_but_not_against_the_close_button() {
        let w = one(DecorationMode::Ssd);
        let mut h = HoverTracker::new();
        h.update(&w, m(), &Grab::None, 300, 400);
        assert_eq!(*h.current(), HoverTarget::RingEdge(tid("w"), ResizeEdge::Bottom));
        // One pixel above the band: still held.
        let inner = 400 - m().grab_band() as i32 - 1;
        assert_eq!(h.update(&w, m(), &Grab::None, 300, inner), None);
        // Well inside: the body.
        let d = h.update(&w, m(), &Grab::None, 300, 250).expect("left the band");
        assert_eq!(d.enter, Some(HoverTarget::Body(tid("w"))));
        // From the top-right corner onto the close button: immediate.
        h.update(&w, m(), &Grab::None, 499, 101);
        assert_eq!(*h.current(), HoverTarget::RingEdge(tid("w"), ResizeEdge::TopRight));
        let close =
            control_rect(w[0].rect, m(), DecorationMode::Ssd, WindowControl::Close).unwrap();
        let d = h
            .update(&w, m(), &Grab::None, close.x + close.w as i32 - 2, close.y + 2)
            .expect("the close button takes over");
        assert_eq!(d.enter, Some(HoverTarget::Control(tid("w"), WindowControl::Close)));
    }

    // --- G4b: the cursor decision (section 5.2) -----------------------------

    fn inputs<'a>(target: &'a HoverTarget, grab: &'a Grab) -> CursorInputs<'a> {
        CursorInputs {
            target,
            grab,
            grab_armed: false,
            drag: None,
            app: None,
            latched_to_app: false,
            hidden_by_typing: false,
        }
    }

    /// §14 test 1: the precedence table, row by row.
    #[test]
    fn cursor_precedence() {
        let body = HoverTarget::Body(tid("a"));
        let edge = HoverTarget::RingEdge(tid("a"), ResizeEdge::Left);
        let title = HoverTarget::Title(tid("a"));
        let none = Grab::None;
        let text = Some(AppCursor::Shape(CursorShape::Text));

        // An application's request counts over its content only.
        let c = cursor_for(&CursorInputs { app: text, ..inputs(&body, &none) });
        assert_eq!((c.shape, c.source), (CursorShape::Text, CursorSource::App));
        let c = cursor_for(&CursorInputs { app: text, ..inputs(&title, &none) });
        assert_eq!((c.shape, c.source), (CursorShape::Default, CursorSource::Wm));
        let c = cursor_for(&CursorInputs { app: text, ..inputs(&edge, &none) });
        assert_eq!(c.shape, CursorShape::EwResize);
        // Nobody asked: the arrow.
        let c = cursor_for(&inputs(&body, &none));
        assert_eq!(
            (c.shape, c.source, c.visible),
            (CursorShape::Default, CursorSource::Default, true)
        );

        // Hidden by the app: over its content only; a grab shows a cursor.
        let hidden = Some(AppCursor::Hidden);
        assert!(!cursor_for(&CursorInputs { app: hidden, ..inputs(&body, &none) }).visible);
        let mv = Grab::begin_move(tid("a"), Rect::zero(), 0, 0);
        let c = cursor_for(&CursorInputs { app: hidden, ..inputs(&body, &mv) });
        assert!(c.visible);
        assert_eq!(c.shape, CursorShape::Default, "a move is the plain arrow");

        // A press held by the app keeps its cursor over chrome.
        let c =
            cursor_for(&CursorInputs { app: text, latched_to_app: true, ..inputs(&edge, &none) });
        assert_eq!(c.shape, CursorShape::Text);

        // C6b's armed mode: the open hand over a body, over the app's request.
        let c = cursor_for(&CursorInputs { app: text, grab_armed: true, ..inputs(&body, &none) });
        assert_eq!(c.shape, CursorShape::Grab);

        // A drag beats everything, the app's hidden included.
        for (accepted, copy, want) in [
            (false, false, CursorShape::NoDrop),
            (true, true, CursorShape::Copy),
            (true, false, CursorShape::Move),
        ] {
            let c = cursor_for(&CursorInputs {
                app: hidden,
                drag: Some(DragCursor { accepted, copy }),
                ..inputs(&body, &none)
            });
            assert_eq!((c.shape, c.source, c.visible), (want, CursorSource::Drag, true));
        }

        // Typing hides whatever was chosen, and only hides.
        let c =
            cursor_for(&CursorInputs { app: text, hidden_by_typing: true, ..inputs(&body, &none) });
        assert_eq!((c.shape, c.visible), (CursorShape::Text, false));
    }

    /// G4b regression (golden `control_hover`): from the title bar onto a
    /// window control's top rows -- above where the title's hysteresis region
    /// starts -- is an immediate transition.
    #[test]
    fn title_to_the_top_of_a_control_is_immediate() {
        let w = one(DecorationMode::Ssd);
        let close =
            control_rect(w[0].rect, m(), DecorationMode::Ssd, WindowControl::Close).unwrap();
        let mut h = HoverTracker::new();
        h.update(&w, m(), &Grab::None, 300, close.y + close.h as i32 / 2);
        assert_eq!(*h.current(), HoverTarget::Title(tid("w")));
        let d = h
            .update(&w, m(), &Grab::None, close.x + 2, close.y)
            .expect("entering the control at its top row");
        assert_eq!(d.enter, Some(HoverTarget::Control(tid("w"), WindowControl::Close)));
    }

    /// G4b: a bar shows the arrow -- no hand, no resize arrows, not hidden --
    /// but keeps the I-beam over text; a window gets everything.
    #[test]
    fn the_arrow_policy_keeps_only_text() {
        let shape = |s| Some(AppCursor::Shape(s));
        for s in [CursorShape::Pointer, CursorShape::EwResize, CursorShape::Wait] {
            assert_eq!(CursorPolicy::Arrow.filter(shape(s)), None, "{s:?}");
            assert_eq!(CursorPolicy::App.filter(shape(s)), shape(s), "{s:?}");
        }
        assert_eq!(CursorPolicy::Arrow.filter(Some(AppCursor::Hidden)), None);
        assert_eq!(CursorPolicy::Arrow.filter(shape(CursorShape::Text)), shape(CursorShape::Text));
        assert_eq!(CursorPolicy::Arrow.filter(None), None);
    }
}
