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

impl ChromeMetrics {
    /// Total inward depth of the band that starts a resize grab.
    pub fn grab_band(self) -> u32 {
        self.floating_border + self.grab_margin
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

/// The WM-internal cursor shape set. No FIDL: WM-known shapes are hit-tests
/// against geometry the WM already owns (the G4 architecture decision).
/// [`CursorShape::Text`] is the reserved slot for the future app-requested
/// shape (`camellia.window` `SetCursorShape`) and is never selected by
/// [`cursor_shape`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CursorShape {
    Arrow,
    ResizeH,
    ResizeV,
    ResizeNwse,
    ResizeNesw,
    Move,
    Hand,
    Text,
}

impl CursorShape {
    /// Every shape, in atlas order. Used to build and index the shape atlas.
    pub const ALL: [CursorShape; 8] = [
        CursorShape::Arrow,
        CursorShape::ResizeH,
        CursorShape::ResizeV,
        CursorShape::ResizeNwse,
        CursorShape::ResizeNesw,
        CursorShape::Move,
        CursorShape::Hand,
        CursorShape::Text,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).expect("ALL is exhaustive")
    }
}

/// The shape that indicates dragging `edge`.
pub fn shape_for_edge(edge: ResizeEdge) -> CursorShape {
    match edge {
        ResizeEdge::Left | ResizeEdge::Right => CursorShape::ResizeH,
        ResizeEdge::Top | ResizeEdge::Bottom => CursorShape::ResizeV,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorShape::ResizeNwse,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorShape::ResizeNesw,
    }
}

/// The total (`HoverTarget` x `Grab`) -> `CursorShape` table. An active grab
/// always wins: while dragging, the shape must not change just because the
/// pointer wandered off the edge it grabbed.
pub fn cursor_shape(target: &HoverTarget, grab: &Grab) -> CursorShape {
    match grab {
        // A14's swap drag is a move by another name, so it wears the same
        // cursor.
        Grab::Move { .. } | Grab::SwapDrag { .. } => return CursorShape::Move,
        Grab::Resize { edge, .. } => return shape_for_edge(*edge),
        Grab::None => {}
    }
    match target {
        HoverTarget::RingEdge(_, edge) => shape_for_edge(*edge),
        // C8: a control lights its chip on hover, and that is its whole
        // affordance -- libcosmic keeps the arrow over its own header buttons,
        // and a hand there read as a web link rather than a window control
        // (operator feedback, 2026-09-12).
        HoverTarget::Control(_, _)
        | HoverTarget::Title(_)
        | HoverTarget::Body(_)
        | HoverTarget::Desktop => CursorShape::Arrow,
    }
}

// --- geometry predicates (the shared hit truth) ------------------------

pub fn rect_contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && x < r.x + r.w as i32 && y >= r.y && y < r.y + r.h as i32
}

/// How far `(x, y)` lies outside `r`, in pixels (0 when inside). Chebyshev-ish:
/// the larger of the horizontal and vertical overshoot, which is what a
/// hysteresis band wants.
pub fn distance_outside(r: Rect, x: i32, y: i32) -> u32 {
    let dx = (r.x - x).max(x - (r.x + r.w as i32 - 1)).max(0);
    let dy = (r.y - y).max(y - (r.y + r.h as i32 - 1)).max(0);
    dx.max(dy) as u32
}

/// `true` if `inner` lies entirely within `outer`.
pub fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.w as i32 <= outer.x + outer.w as i32
        && inner.y + inner.h as i32 <= outer.y + outer.h as i32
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

/// Which resize edge/corner `(x, y)` is in, for a floating window at `cell`.
///
/// The band is [`ChromeMetrics::grab_band`] deep, measured inward from each
/// edge. Corners win over edges wherever the two bands overlap. The top edge
/// is excluded because the **move band** owns that strip (dragging it moves
/// the window) — the titlebar for an SSD window, C6's thin band for a CSD one;
/// the top-left/top-right corners are reachable through the side bands below
/// it.
pub fn resize_edge_at(
    cell: Rect,
    m: ChromeMetrics,
    d: DecorationMode,
    x: i32,
    y: i32,
) -> Option<ResizeEdge> {
    // A window the WM owns no chrome on (fullscreen) has no grab bands either:
    // its edges belong to the client. Without this the zero-height move band
    // would leave the *whole* rect eligible and the bottom strip of a
    // fullscreen video would resize the window instead of reaching the app.
    if !d.wm_owns_chrome() {
        return None;
    }
    let title_h = decorations::move_band(m, d).min(cell.h) as i32;
    let b = m.grab_band().min(cell.w).min(cell.h) as i32;
    let right = cell.x + cell.w as i32;
    let bottom = cell.y + cell.h as i32;
    if y < cell.y + title_h || y >= bottom || x < cell.x || x >= right {
        return None;
    }
    let near_left = x < cell.x + b;
    let near_right = x >= right - b;
    let near_bottom = y >= bottom - b;
    match (near_left, near_right, near_bottom) {
        // Corners first: they win the overlap.
        (true, _, true) => Some(ResizeEdge::BottomLeft),
        (_, true, true) => Some(ResizeEdge::BottomRight),
        (true, _, false) => Some(ResizeEdge::Left),
        (_, true, false) => Some(ResizeEdge::Right),
        (false, false, true) => Some(ResizeEdge::Bottom),
        _ => None,
    }
}

/// Classify `(x, y)` against one window. `None` means the point is outside the
/// window entirely; [`HoverTarget::Body`] means it is inside but over client
/// pixels the WM does not own.
///
/// This is the function the press path and the hover path share.
pub fn classify_window(w: &HitWindow, m: ChromeMetrics, x: i32, y: i32) -> Option<HoverTarget> {
    let cell = w.rect;
    if !rect_contains(cell, x, y) {
        return None;
    }
    // C6: a client-decorated window has an empty title strip, so this finds
    // nothing and the window keeps every pixel of its own headerbar.
    if let Some(control) =
        control_icons::control_at(title_bar_rect(cell, m, w.decorations), m, x, y)
    {
        return Some(HoverTarget::Control(w.id.clone(), control));
    }
    if w.mode == WindowMode::Floating {
        if let Some(edge) = resize_edge_at(cell, m, w.decorations, x, y) {
            return Some(HoverTarget::RingEdge(w.id.clone(), edge));
        }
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
/// region is the whole window minus chrome and needs no hysteresis).
pub fn target_region(
    target: &HoverTarget,
    windows: &[HitWindow],
    m: ChromeMetrics,
) -> Option<Rect> {
    let id = target.tile()?;
    let w = windows.iter().find(|w| &w.id == id)?;
    let (cell, d) = (w.rect, w.decorations);
    match target {
        HoverTarget::Title(_) => Some(move_band_rect(cell, m, d)),
        HoverTarget::Control(_, control) => control_rect(cell, m, d, *control),
        HoverTarget::RingEdge(_, edge) => Some(edge_band_rect(cell, m, d, *edge)),
        _ => None,
    }
}

/// The rect of one resize band, so hysteresis has something to measure against.
pub fn edge_band_rect(cell: Rect, m: ChromeMetrics, d: DecorationMode, edge: ResizeEdge) -> Rect {
    if !d.wm_owns_chrome() {
        return Rect::zero();
    }
    let title_h = decorations::move_band(m, d).min(cell.h);
    let b = m.grab_band().min(cell.w).min(cell.h);
    let right = cell.x + cell.w as i32;
    let bottom = cell.y + cell.h as i32;
    let side_y = cell.y + title_h as i32;
    let side_h = cell.h.saturating_sub(title_h);
    match edge {
        ResizeEdge::Left => Rect { x: cell.x, y: side_y, w: b, h: side_h },
        ResizeEdge::Right => Rect { x: right - b as i32, y: side_y, w: b, h: side_h },
        ResizeEdge::Top => Rect { x: cell.x, y: cell.y, w: cell.w, h: b },
        ResizeEdge::Bottom => Rect { x: cell.x, y: bottom - b as i32, w: cell.w, h: b },
        ResizeEdge::TopLeft => Rect { x: cell.x, y: side_y, w: b, h: b },
        ResizeEdge::TopRight => Rect { x: right - b as i32, y: side_y, w: b, h: b },
        ResizeEdge::BottomLeft => Rect { x: cell.x, y: bottom - b as i32, w: b, h: b },
        ResizeEdge::BottomRight => Rect { x: right - b as i32, y: bottom - b as i32, w: b, h: b },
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
                if m.hover_hysteresis > 0 && self.current.is_chrome() {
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
                cursor_shape(&HoverTarget::Control(tid("f"), control), &Grab::None),
                CursorShape::Arrow,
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

        // The top band still moves the window...
        let band = m().csd_drag_band as i32;
        assert_eq!(classify(&csd, m(), 250, cell.y), HoverTarget::Title(tid("f")));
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
        // The title strip is never a resize edge (it is the move handle).
        assert_eq!(resize_edge_at(cell, m(), DecorationMode::Ssd, 101, 110), None);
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
            cursor_shape(h.current(), &Grab::None),
            CursorShape::Arrow,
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
        assert_eq!(cursor_shape(&HoverTarget::Desktop, &Grab::None), CursorShape::Arrow);
        assert_eq!(cursor_shape(&HoverTarget::Body(tid("a")), &Grab::None), CursorShape::Arrow);
        assert_eq!(cursor_shape(&HoverTarget::Title(tid("a")), &Grab::None), CursorShape::Arrow);
        assert_eq!(
            cursor_shape(&HoverTarget::Control(tid("a"), WindowControl::Close), &Grab::None),
            CursorShape::Arrow
        );
        for (edge, want) in [
            (ResizeEdge::Left, CursorShape::ResizeH),
            (ResizeEdge::Right, CursorShape::ResizeH),
            (ResizeEdge::Top, CursorShape::ResizeV),
            (ResizeEdge::Bottom, CursorShape::ResizeV),
            (ResizeEdge::TopLeft, CursorShape::ResizeNwse),
            (ResizeEdge::BottomRight, CursorShape::ResizeNwse),
            (ResizeEdge::TopRight, CursorShape::ResizeNesw),
            (ResizeEdge::BottomLeft, CursorShape::ResizeNesw),
        ] {
            assert_eq!(
                cursor_shape(&HoverTarget::RingEdge(tid("a"), edge), &Grab::None),
                want,
                "edge {edge:?}"
            );
            // An active resize grab pins the shape regardless of hover.
            let g = Grab::begin_resize(tid("a"), edge, Rect::zero(), 0, 0);
            assert_eq!(cursor_shape(&HoverTarget::Desktop, &g), want, "grabbed {edge:?}");
        }
        // A move grab always shows Move, even over a resize edge.
        let mv = Grab::begin_move(tid("a"), Rect::zero(), 0, 0);
        assert_eq!(
            cursor_shape(&HoverTarget::RingEdge(tid("a"), ResizeEdge::Left), &mv),
            CursorShape::Move
        );
        // Text is reserved for the future app-requested path: the WM's own
        // table never yields it.
        for t in [
            HoverTarget::Desktop,
            HoverTarget::Body(tid("a")),
            HoverTarget::Title(tid("a")),
            HoverTarget::Control(tid("a"), WindowControl::Close),
            HoverTarget::RingEdge(tid("a"), ResizeEdge::Left),
        ] {
            assert_ne!(cursor_shape(&t, &Grab::None), CursorShape::Text);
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

    #[test]
    fn shape_indices_are_dense_and_unique() {
        for (i, s) in CursorShape::ALL.iter().enumerate() {
            assert_eq!(s.index(), i);
        }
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
        assert_eq!(cursor_shape(h.current(), &grab), CursorShape::ResizeH);

        // The grab ends. Until something re-classifies, the pin stands -- and
        // so would the resize cursor.
        let none = Grab::None;
        assert_eq!(cursor_shape(h.current(), &none), CursorShape::ResizeH);

        // Re-classifying at the same position gives the truth: the body.
        h.update(&windows, m(), &none, 250, 200);
        assert_eq!(h.current(), &HoverTarget::Body(tid("f")));
        assert_eq!(cursor_shape(h.current(), &none), CursorShape::Arrow);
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
}
