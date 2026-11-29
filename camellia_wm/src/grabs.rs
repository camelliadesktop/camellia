// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Interactive move/resize grabs — the "place and resize" payoff.
//!
//! Borrowed from cosmic-comp's `src/shell/grabs/` model: a small state
//! machine driven by pointer events. A press over a floating window's
//! title strip starts a [`Grab::Move`]; a press over a resize edge or
//! corner starts a [`Grab::Resize`]. Each subsequent pointer move
//! updates the floating window's rect in the [`Workspace`]; release ends
//! the grab.
//!
//! The machine is Fuchsia-free (it only touches the layout model), so it
//! is unit-tested off-device alongside the rest of [`crate::layout`].
//! `main.rs` owns turning Flatland pointer events into the
//! `begin`/`update`/`end` calls and re-applying the layout after each.

#![allow(dead_code)]

use crate::layout::{Rect, TileId, Workspace};

/// Minimum floating-window dimensions a resize grab will not shrink past.
pub const MIN_W: u32 = 80;
pub const MIN_H: u32 = 60;

/// Which edge or corner of a floating window a resize grab pulls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl ResizeEdge {
    fn affects(self) -> (bool, bool, bool, bool) {
        // (left, right, top, bottom)
        use ResizeEdge::*;
        match self {
            Left => (true, false, false, false),
            Right => (false, true, false, false),
            Top => (false, false, true, false),
            Bottom => (false, false, false, true),
            TopLeft => (true, false, true, false),
            TopRight => (false, true, true, false),
            BottomLeft => (true, false, false, true),
            BottomRight => (false, true, false, true),
        }
    }
}

/// The active interactive grab, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grab {
    None,
    /// Dragging a floating window by its title bar. `off_x`/`off_y` is the
    /// pointer's offset from the window origin at grab start, so the
    /// window tracks the pointer without jumping.
    Move {
        id: TileId,
        off_x: i32,
        off_y: i32,
    },
    /// Dragging a floating window's edge/corner. We remember the rect and
    /// pointer position at grab start and recompute from the delta each
    /// move (drift-free).
    Resize {
        id: TileId,
        edge: ResizeEdge,
        start_rect: Rect,
        start_x: i32,
        start_y: i32,
    },
    /// A14: dragging a **tiled** window by its title bar to swap it with
    /// another cell. `start_x`/`start_y` is the pointer at grab start; the
    /// window is displaced by the delta from it.
    ///
    /// Unlike the other two this carries no rect and touches no model state —
    /// a tiled window has no floating rect to move, and giving it one is
    /// exactly the bug this design exists not to introduce. The displacement
    /// lives on the C5a frame (`WindowFrame::set_drag_offset`) and the model
    /// changes once, on release.
    SwapDrag {
        id: TileId,
        start_x: i32,
        start_y: i32,
    },
}

impl Default for Grab {
    fn default() -> Self {
        Grab::None
    }
}

impl Grab {
    pub fn is_active(&self) -> bool {
        !matches!(self, Grab::None)
    }

    pub fn target(&self) -> Option<&TileId> {
        match self {
            Grab::None => None,
            Grab::Move { id, .. } | Grab::Resize { id, .. } | Grab::SwapDrag { id, .. } => Some(id),
        }
    }

    /// A14: begin a swap drag on the tiled window `id`, pointer at `(px, py)`.
    pub fn begin_swap_drag(id: TileId, px: i32, py: i32) -> Self {
        Grab::SwapDrag { id, start_x: px, start_y: py }
    }

    /// A14: how far a swap drag has travelled from its start.
    pub fn swap_drag_offset(&self, px: i32, py: i32) -> Option<(f32, f32)> {
        match self {
            Grab::SwapDrag { start_x, start_y, .. } => {
                Some(((px - start_x) as f32, (py - start_y) as f32))
            }
            _ => None,
        }
    }

    /// Begin a move grab on the floating window `id`, currently at
    /// `origin`, with the pointer at `(px, py)`.
    pub fn begin_move(id: TileId, origin: Rect, px: i32, py: i32) -> Self {
        Grab::Move { id, off_x: px - origin.x, off_y: py - origin.y }
    }

    /// Begin a resize grab pulling `edge` of the floating window `id`,
    /// whose rect is `start_rect`, with the pointer at `(px, py)`.
    pub fn begin_resize(id: TileId, edge: ResizeEdge, start_rect: Rect, px: i32, py: i32) -> Self {
        Grab::Resize { id, edge, start_rect, start_x: px, start_y: py }
    }

    /// Apply the grab at pointer `(px, py)` to `ws`'s floating layer.
    /// No-op for [`Grab::None`] or if the target stopped floating.
    pub fn update(&self, px: i32, py: i32, ws: &mut Workspace) {
        match self {
            Grab::None => {}
            // A14: deliberately **not** handled here. A swap drag changes no
            // model state at all -- routing it through the one function whose
            // whole job is `set_floating_rect` would be the shortest path to
            // accidentally floating a tiled window, which is the design's first
            // non-goal. `wm.rs` moves its frame instead.
            Grab::SwapDrag { .. } => {}
            Grab::Move { id, off_x, off_y } => {
                if let Some(r) = ws.floating_rect(id) {
                    let new = Rect { x: px - off_x, y: py - off_y, w: r.w, h: r.h };
                    ws.set_floating_rect(id, new);
                }
            }
            Grab::Resize { id, edge, start_rect, start_x, start_y } => {
                let new = resize_rect(*start_rect, *edge, px - start_x, py - start_y);
                ws.set_floating_rect(id, new);
            }
        }
    }

    /// End the grab.
    pub fn end(&mut self) {
        *self = Grab::None;
    }
}

/// Compute the rect resulting from dragging `edge` of `r` by `(ddx, ddy)`,
/// clamped so neither dimension drops below the minimums (the dragged
/// edge stops rather than crossing the opposite one).
pub fn resize_rect(r: Rect, edge: ResizeEdge, ddx: i32, ddy: i32) -> Rect {
    let (left, right, top, bottom) = edge.affects();
    let mut x = r.x;
    let mut y = r.y;
    let mut w = r.w as i32;
    let mut h = r.h as i32;
    if left {
        x += ddx;
        w -= ddx;
    }
    if right {
        w += ddx;
    }
    if top {
        y += ddy;
        h -= ddy;
    }
    if bottom {
        h += ddy;
    }
    let min_w = MIN_W as i32;
    let min_h = MIN_H as i32;
    if w < min_w {
        if left {
            x -= min_w - w;
        }
        w = min_w;
    }
    if h < min_h {
        if top {
            y -= min_h - h;
        }
        h = min_h;
    }
    Rect { x, y, w: w as u32, h: h as u32 }
}

// --- C6a: modifier-drag ------------------------------------------------

/// Which corner a `Mod`+right-drag resizes from, chosen by **which quadrant of
/// the window the press landed in** — the standard idiom, and the reason a
/// resize can start from the middle of a window instead of only from a 10 px
/// band (C6a design decision 2).
///
/// Always a corner, never a single edge: a quadrant names two axes, and a
/// corner grab that the user only drags horizontally behaves exactly like an
/// edge grab anyway. The centre lines belong to the **bottom-right** quadrant,
/// arbitrarily but consistently, so the mapping is total.
///
/// A degenerate (zero-sized) rect resolves to `BottomRight` rather than
/// panicking: `w / 2` is 0 and every press is then at or past the midpoint.
pub fn quadrant_edge(r: Rect, px: i32, py: i32) -> ResizeEdge {
    let right = px >= r.x + (r.w as i32) / 2;
    let bottom = py >= r.y + (r.h as i32) / 2;
    match (right, bottom) {
        (false, false) => ResizeEdge::TopLeft,
        (true, false) => ResizeEdge::TopRight,
        (false, true) => ResizeEdge::BottomLeft,
        (true, true) => ResizeEdge::BottomRight,
    }
}

/// What a modifier-held press over a window body starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragIntent {
    Move,
    Resize,
}

/// Which buttons `Mod`+drag binds, from `[input]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModDragConfig {
    pub enabled: bool,
    /// A **bit index in the pressed-button mask**, which is how the whole
    /// pointer pump numbers buttons: 1 is primary, 2 is secondary. Not the
    /// X11 numbering, where the secondary button is 3.
    pub move_button: u8,
    pub resize_button: u8,
}

impl Default for ModDragConfig {
    fn default() -> Self {
        Self { enabled: true, move_button: 1, resize_button: 2 }
    }
}

/// Classify a press while the gesture is **armed** (C6a design decision 1).
///
/// This is the **floor** of the two mechanisms: it needs no protocol and no
/// client cooperation, so it works for a foreign application, one that never
/// implements `on_drag`, and one whose headerbar is wall-to-wall widgets.
///
/// `armed` has two sources and this function deliberately cannot tell them
/// apart: the configured modifier being **held**, or C6b's `Mod+G` grab mode
/// being **latched**. The second exists because FEMU does not deliver a held
/// modifier at all — it synthesises a press/release pair 0.3 ms apart, so
/// `mod_pressed` is false by the time any mouse button arrives (design doc
/// §12). A latched mode is the same gesture with its state carried by the
/// window manager instead of by the keyboard.
///
/// Returns `None` — meaning "route this press normally" — for anything that is
/// not an armed press of a bound button **inside a client's own pixels**.
/// Chrome is deliberately untouched: `Mod`+drag on a title bar is still an
/// ordinary title-bar drag, and `Mod`+click on a close button still closes,
/// because those targets already have unambiguous behaviour and stealing them
/// would make the modifier mean two different things.
pub fn mod_drag_intent(
    target: &crate::render::hover::HoverTarget,
    button: u8,
    armed: bool,
    cfg: ModDragConfig,
) -> Option<(TileId, DragIntent)> {
    if !cfg.enabled || !armed {
        return None;
    }
    let crate::render::hover::HoverTarget::Body(id) = target else {
        return None;
    };
    if button == cfg.move_button {
        Some((id.clone(), DragIntent::Move))
    } else if button == cfg.resize_button {
        Some((id.clone(), DragIntent::Resize))
    } else {
        None
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn r(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    fn floating_ws(id: &str, rect: Rect) -> Workspace {
        let mut ws = Workspace::new();
        ws.insert(tid(id), r(0, 0, 1000, 800));
        ws.set_floating_rect(&tid(id), rect);
        ws
    }

    #[test]
    fn move_tracks_pointer_without_jump() {
        let mut ws = floating_ws("a", r(100, 100, 200, 150));
        // Press at (120, 110): offset (20, 10) from origin.
        let grab = Grab::begin_move(tid("a"), r(100, 100, 200, 150), 120, 110);
        // Drag pointer to (300, 260): origin should follow to (280, 250).
        grab.update(300, 260, &mut ws);
        assert_eq!(ws.floating_rect(&tid("a")), Some(r(280, 250, 200, 150)));
    }

    #[test]
    fn resize_bottom_right_grows() {
        let start = r(100, 100, 200, 150);
        let mut ws = floating_ws("a", start);
        let grab = Grab::begin_resize(tid("a"), ResizeEdge::BottomRight, start, 300, 250);
        grab.update(350, 300, &mut ws);
        assert_eq!(ws.floating_rect(&tid("a")), Some(r(100, 100, 250, 200)));
    }

    #[test]
    fn resize_left_moves_origin_and_width() {
        let start = r(100, 100, 200, 150);
        let mut ws = floating_ws("a", start);
        let grab = Grab::begin_resize(tid("a"), ResizeEdge::Left, start, 100, 175);
        // Drag the left edge right by 40: x += 40, w -= 40.
        grab.update(140, 175, &mut ws);
        assert_eq!(ws.floating_rect(&tid("a")), Some(r(140, 100, 160, 150)));
    }

    #[test]
    fn resize_clamps_to_minimums() {
        let start = r(100, 100, 200, 150);
        // Pull the right edge far left: width clamps to MIN_W, origin
        // unchanged (right edge stops).
        let out = resize_rect(start, ResizeEdge::Right, -1000, 0);
        assert_eq!(out, r(100, 100, MIN_W, 150));
        // Pull the left edge far right: width clamps; x stops so it does
        // not cross the right edge.
        let out = resize_rect(start, ResizeEdge::Left, 1000, 0);
        assert_eq!(out, r(100 + 200 - MIN_W as i32, 100, MIN_W, 150));
    }

    #[test]
    fn resize_top_clamps_height() {
        let start = r(100, 100, 200, 150);
        let out = resize_rect(start, ResizeEdge::Top, 0, 1000);
        assert_eq!(out, r(100, 100 + 150 - MIN_H as i32, 200, MIN_H));
    }

    #[test]
    fn end_clears_grab() {
        let mut grab = Grab::begin_move(tid("a"), r(0, 0, 10, 10), 1, 1);
        assert!(grab.is_active());
        grab.end();
        assert!(!grab.is_active());
        assert_eq!(grab, Grab::None);
    }

    // --- C6a ---------------------------------------------------------

    use crate::render::hover::HoverTarget;

    /// C6a §7.1: the quadrant table, exhaustive over the four corners plus
    /// both centre lines, which the doc calls out because a total mapping is
    /// the point — there is no "no edge" answer for a press inside a window.
    #[test]
    fn quadrant_edge_maps_every_press_to_a_corner() {
        let win = r(100, 100, 200, 100); // centre (200, 150)
        let cases = [
            ((110, 110), ResizeEdge::TopLeft),
            ((290, 110), ResizeEdge::TopRight),
            ((110, 190), ResizeEdge::BottomLeft),
            ((290, 190), ResizeEdge::BottomRight),
            // Just inside each side of both centre lines.
            ((199, 149), ResizeEdge::TopLeft),
            ((200, 149), ResizeEdge::TopRight),
            ((199, 150), ResizeEdge::BottomLeft),
            // The centre itself belongs to bottom-right, by the >= rule.
            ((200, 150), ResizeEdge::BottomRight),
        ];
        for ((px, py), want) in cases {
            assert_eq!(quadrant_edge(win, px, py), want, "press at ({px}, {py})");
        }
    }

    #[test]
    fn quadrant_edge_survives_a_degenerate_rect() {
        // Zero-sized: every press is at or past the midpoint. The contract is
        // "does not panic and stays total", not a particular corner.
        assert_eq!(quadrant_edge(r(0, 0, 0, 0), 0, 0), ResizeEdge::BottomRight);
        assert_eq!(quadrant_edge(r(50, 50, 0, 0), -100, -100), ResizeEdge::TopLeft);
    }

    /// C6a §7.2: with the modifier held a body press starts a grab; without it
    /// the same press is nobody's business but the client's.
    #[test]
    fn mod_press_over_a_body_starts_a_grab_and_a_plain_press_does_not() {
        let cfg = ModDragConfig::default();
        let body = HoverTarget::Body(tid("a"));

        assert_eq!(mod_drag_intent(&body, 1, true, cfg), Some((tid("a"), DragIntent::Move)));
        assert_eq!(mod_drag_intent(&body, 2, true, cfg), Some((tid("a"), DragIntent::Resize)));
        // No modifier: the client keeps its press.
        assert_eq!(mod_drag_intent(&body, 1, false, cfg), None);
        assert_eq!(mod_drag_intent(&body, 2, false, cfg), None);
        // An unbound button, modifier or not. Button 3 is the X11 numbering
        // for "secondary", and is *not* what this pump reports -- C6a's first
        // FEMU pass bound it and the gesture silently did nothing.
        assert_eq!(mod_drag_intent(&body, 3, true, cfg), None);
        // Disabled by config.
        let off = ModDragConfig { enabled: false, ..cfg };
        assert_eq!(mod_drag_intent(&body, 1, true, off), None);
    }

    /// Chrome is deliberately untouched: `Mod`+drag on a title bar is still an
    /// ordinary title-bar drag, and `Mod`+click on a control still activates
    /// it. This is the half of §7.2 that pins what C6a must *not* change.
    #[test]
    fn mod_press_over_chrome_is_not_a_mod_drag() {
        let cfg = ModDragConfig::default();
        for target in [
            HoverTarget::Title(tid("a")),
            HoverTarget::RingEdge(tid("a"), ResizeEdge::Left),
            HoverTarget::Control(tid("a"), crate::render::control_icons::WindowControl::Close),
            HoverTarget::Desktop,
        ] {
            assert_eq!(mod_drag_intent(&target, 1, true, cfg), None, "{target:?}");
            assert_eq!(mod_drag_intent(&target, 2, true, cfg), None, "{target:?}");
        }
    }

    /// C6b: a latched grab mode and a held modifier are the *same* gesture as
    /// far as this function is concerned — which is the point. FEMU never
    /// reports a held modifier (it synthesises a press/release pair 0.3 ms
    /// apart), so the mode carries the arming state in the window manager
    /// instead; nothing downstream of here needs to know which it was.
    #[test]
    fn an_armed_mode_and_a_held_modifier_are_indistinguishable() {
        let cfg = ModDragConfig::default();
        let body = HoverTarget::Body(tid("a"));
        // Whatever sets `armed`, the same press yields the same intent.
        assert_eq!(mod_drag_intent(&body, 1, true, cfg), Some((tid("a"), DragIntent::Move)));
        assert_eq!(mod_drag_intent(&body, 2, true, cfg), Some((tid("a"), DragIntent::Resize)));
        // And an armed mode does not make chrome behave differently either:
        // Mod+G then clicking a titlebar is still an ordinary titlebar drag.
        assert_eq!(mod_drag_intent(&HoverTarget::Title(tid("a")), 1, true, cfg), None);
    }

    /// The resize button is configurable and the move button is not; a config
    /// that binds both to the same button must still resolve deterministically
    /// (move wins, because it is checked first) rather than doing both.
    #[test]
    fn a_collided_button_binding_resolves_to_move() {
        let cfg = ModDragConfig { enabled: true, move_button: 1, resize_button: 1 };
        assert_eq!(
            mod_drag_intent(&HoverTarget::Body(tid("a")), 1, true, cfg),
            Some((tid("a"), DragIntent::Move))
        );
    }
}
