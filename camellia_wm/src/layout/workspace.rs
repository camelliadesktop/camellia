// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A `Workspace` — the combined tiling + floating model.
//!
//! Modeled on cosmic-comp's `src/shell/` separation (a workspace owns a
//! tiling layout and a floating layout side by side), this pairs one
//! [`super::tiling::Bsp`] with one [`super::floating::FloatingLayout`]
//! and tracks, per window, which layer it lives in
//! ([`WindowMode`]). Focus is shared across both layers.
//!
//! It is the drop-in replacement for the bare `Bsp` that `main.rs` used
//! to hold: every tiling method `main.rs` calls (`insert`, `remove`,
//! `relayout`, `leaves`, `focus`, `focused`, `swap`, `move_focus`) is
//! preserved with identical semantics, delegating to the tiling layer,
//! so with no floating windows present the behavior is bit-for-bit the
//! old tiling-only WM. The new surface — `toggle_float`, the floating
//! accessors, and [`Workspace::arrange`] — is what the floating layer
//! and the Milestone 3 grab machine build on.
//!
//! Like the layers it composes, this module is Fuchsia-free and fully
//! unit-tested off-device.

#![allow(dead_code)]

use std::collections::HashMap;

use super::Placement;
use super::floating::FloatingLayout;
use super::stacking::Layer;
use super::states::{self, SnapEdge, SnapFraction, WindowState};
use super::tiling::{Bsp, Dir, Rect, TileId};
use super::transients::Transients;

/// Which layer a window currently lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Tiled,
    Floating,
}

/// A window pulled out of one workspace to be injected into another (A9).
/// Carries everything needed to recreate it verbatim in the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedWindow {
    pub id: TileId,
    pub mode: WindowMode,
    /// Floating rect (for a floating window); `None` for a tiled window,
    /// which is re-tiled in the target.
    pub rect: Option<Rect>,
    pub state: WindowState,
    pub restore: Option<Rect>,
}

/// How far each cascaded window is offset from the last (A2), and how far a
/// spawned toplevel is offset from the window that asked for it (A8 phase 2a).
pub const CASCADE_STEP: i32 = 30;

#[derive(Clone, Debug, Default)]
pub struct Workspace {
    tiling: Bsp,
    floating: FloatingLayout,
    mode: HashMap<TileId, WindowMode>,
    /// Per-window A6 state (minimize/maximize/fullscreen/snap). A window
    /// absent from the map is [`WindowState::Normal`].
    states: HashMap<TileId, WindowState>,
    /// The floating rect a managed window returns to on [`WindowState::Normal`].
    /// Captured only on a transition *out of* Normal and cleared on the way
    /// back, so restore returns the exact pre-transition rect (A6 §2.2).
    restore_rects: HashMap<TileId, Rect>,
    /// Per-window stacking band (A7). A window absent from the map is
    /// [`Layer::App`], so app windows allocate nothing here; shell surfaces
    /// (Epic E) will register into a non-App band via [`Workspace::set_layer`].
    layers: HashMap<TileId, Layer>,
    /// Focused window, which may live in either layer.
    focused: Option<TileId>,
    /// S3.3: transient windows (dialogs) and the windows they belong to.
    transients: Transients,
    /// Last rect passed to [`Workspace::relayout`]; remembered so
    /// `toggle_float` can place/clamp windows even between relayouts.
    last_root: Rect,
    inner_gap: u32,
    outer_gap: u32,
}

impl Workspace {
    pub fn new() -> Self {
        Workspace {
            tiling: Bsp::new(),
            floating: FloatingLayout::new(),
            mode: HashMap::new(),
            states: HashMap::new(),
            restore_rects: HashMap::new(),
            layers: HashMap::new(),
            focused: None,
            transients: Transients::default(),
            last_root: Rect::zero(),
            inner_gap: 0,
            outer_gap: 0,
        }
    }

    pub fn set_gaps(&mut self, inner_gap: u32, outer_gap: u32) {
        self.inner_gap = inner_gap;
        self.outer_gap = outer_gap;
    }

    pub fn gaps(&self) -> (u32, u32) {
        (self.inner_gap, self.outer_gap)
    }

    pub fn is_empty(&self) -> bool {
        self.tiling.is_empty() && self.floating.is_empty()
    }

    pub fn focused(&self) -> Option<&TileId> {
        self.focused.as_ref()
    }

    pub fn mode_of(&self, id: &TileId) -> Option<WindowMode> {
        self.mode.get(id).copied()
    }

    pub fn contains(&self, id: &TileId) -> bool {
        self.mode.contains_key(id)
    }

    /// Every window id in this workspace (both layers, including minimized).
    /// Used by the global tiling-mode toggle and A9 workspace bookkeeping.
    pub fn window_ids(&self) -> Vec<TileId> {
        self.mode.keys().cloned().collect()
    }

    // --- tiling-compatible surface (drop-in for the old `Bsp`) ---------

    /// Insert a new window into the floating layer by default, placing it in a
    /// cascaded arrangement relative to other floating windows and clamping it
    /// to the screen bounds.
    pub fn insert(&mut self, id: TileId, bounds: Rect) {
        // Calculate default size (60% of bounds)
        let w = (bounds.w * 6 / 10).max(320).min(bounds.w);
        let h = (bounds.h * 6 / 10).max(240).min(bounds.h);

        // Find how many floating windows are currently active to compute the cascade offset.
        let num_floating = self.floating.len();

        let offset_x = 50 + (num_floating as i32 * CASCADE_STEP);
        let offset_y = 50 + (num_floating as i32 * CASCADE_STEP);

        let max_offset_x = (bounds.w as i32 - w as i32).max(50);
        let max_offset_y = (bounds.h as i32 - h as i32).max(50);

        let mut x = bounds.x + (offset_x % max_offset_x);
        let mut y = bounds.y + (offset_y % max_offset_y);

        // Shift coordinates iteratively if another window is already at (x, y)
        loop {
            let mut overlap = false;
            for w in self.floating.bottom_to_top() {
                if w.rect.x == x && w.rect.y == y {
                    overlap = true;
                    break;
                }
            }
            if !overlap {
                for (_, r) in self.tiling.leaves() {
                    if r.x == x && r.y == y {
                        overlap = true;
                        break;
                    }
                }
            }
            if !overlap {
                break;
            }
            x += 30;
            y += 30;
        }

        let mut rect = Rect { x, y, w, h };
        rect = super::floating::clamp_rect(rect, bounds);

        self.floating.insert(id.clone(), rect);
        self.mode.insert(id.clone(), WindowMode::Floating);
        self.focused = Some(id);
    }

    /// Remove a window from whichever layer holds it, moving focus to a
    /// sensible survivor if the removed window was focused.
    pub fn remove(&mut self, id: &TileId) {
        match self.mode.remove(id) {
            Some(WindowMode::Floating) => {
                self.floating.remove(id);
            }
            Some(WindowMode::Tiled) | None => {
                self.tiling.remove(id);
            }
        }
        self.states.remove(id);
        self.restore_rects.remove(id);
        self.layers.remove(id);
        self.transients.remove(id);
        if self.focused.as_ref() == Some(id) {
            self.focused = self.focus_survivor_excluding(id);
        }
    }

    // --- transients (S3.3) ----------------------------------------------

    /// Make `child` a transient (a modal dialog) of `parent`; both must be in
    /// this workspace. A transient always floats: one inserted tiled (global
    /// tiling mode) is floated first. Refused (`false`) on the terms of
    /// [`Transients::set`].
    pub fn set_transient(&mut self, child: &TileId, parent: &TileId) -> bool {
        if !self.contains(child) || !self.contains(parent) {
            return false;
        }
        if self.transients.child_of(parent).is_some() || self.transients.is_transient(child) {
            return false;
        }
        if self.mode_of(child) == Some(WindowMode::Tiled) {
            self.toggle_float(child);
        }
        let ok = self.transients.set(child, parent);
        if ok {
            self.redirect_focus();
        }
        ok
    }

    /// The window `child` is a transient of.
    pub fn transient_parent(&self, child: &TileId) -> Option<&TileId> {
        self.transients.parent_of(child)
    }

    /// `parent`'s transient.
    pub fn transient_child(&self, parent: &TileId) -> Option<&TileId> {
        self.transients.child_of(parent)
    }

    /// Where `id`'s input goes while it has a dialog open: the top of its
    /// chain (`id` itself when it has none).
    pub fn modal_target(&self, id: &TileId) -> TileId {
        self.transients.modal_target(id)
    }

    /// Every window that moves with `id`, bottom to top.
    pub fn transient_group(&self, id: &TileId) -> Vec<TileId> {
        self.transients.group(id)
    }

    /// Unlink `id` from its chain (see `WorkspaceSet::forget_transient`).
    pub fn forget_transient(&mut self, id: &TileId) {
        self.transients.remove(id);
    }

    pub(crate) fn transients(&self) -> &Transients {
        &self.transients
    }

    /// Modality, for every path that sets focus: a focused window with a
    /// dialog open hands focus to the top of its chain, each link raised
    /// above the one below it.
    fn redirect_focus(&mut self) {
        let Some(focused) = self.focused.clone() else { return };
        let chain = self.transients.chain_from(&focused);
        if chain.len() < 2 {
            return;
        }
        for id in &chain[1..] {
            if self.mode_of(id) == Some(WindowMode::Floating) {
                self.floating.raise(id);
            }
        }
        self.focused = chain.last().cloned();
    }

    // --- stacking layer (A7) ------------------------------------------

    /// The stacking band `id` belongs to ([`Layer::App`] if unassigned).
    pub fn layer_of(&self, id: &TileId) -> Layer {
        self.layers.get(id).copied().unwrap_or_default()
    }

    /// Place `id` in a stacking band. App windows never call this (they
    /// default to [`Layer::App`]); Epic E's shell-surface embedding registers
    /// its overlay/panel views into a non-App band so they are never occluded
    /// by app windows. Setting [`Layer::App`] clears any override.
    pub fn set_layer(&mut self, id: &TileId, layer: Layer) {
        if layer == Layer::App {
            self.layers.remove(id);
        } else {
            self.layers.insert(id.clone(), layer);
        }
    }

    /// Pick a sensible focus target when `exclude` is removed or minimized:
    /// prefer a tiling survivor (matches the old behavior), then the
    /// topmost floating window that is neither `exclude` nor minimized.
    fn focus_survivor_excluding(&self, exclude: &TileId) -> Option<TileId> {
        self.focus_survivor_excluding_all(std::slice::from_ref(exclude))
    }

    /// [`Self::focus_survivor_excluding`] for a set (S3.3: a chain minimized
    /// together).
    fn focus_survivor_excluding_all(&self, exclude: &[TileId]) -> Option<TileId> {
        self.tiling.focused().filter(|t| !exclude.contains(t)).cloned().or_else(|| {
            self.floating
                .top_to_bottom()
                .into_iter()
                .find(|w| !exclude.contains(&w.id) && !self.is_minimized(&w.id))
                .map(|w| w.id)
        })
    }

    /// Assign rects to the tiling layer and clamp floating windows to
    /// the root rect so nothing strays off-screen after a resize.
    ///
    /// **A6-managed windows are not clamped.** Their geometry belongs to the
    /// state machine, which derived it from the work area *and* the display;
    /// re-clamping it here against the work area alone would make the layout a
    /// second authority for the same property. Use
    /// [`Workspace::reapply_managed_geometry`] to keep them current instead —
    /// that tracks a work-area change in *both* directions, where a clamp only
    /// ever shrank.
    pub fn relayout(&mut self, root: Rect) {
        self.last_root = root;
        self.tiling.relayout(root);
        let states = &self.states;
        self.floating
            .clamp_all_except(root, |id| states.get(id).copied().unwrap_or_default().is_managed());
    }

    /// Re-derive every managed window's rect from the current work area and
    /// display.
    ///
    /// Called once per layout pass, because both inputs can change under a
    /// window that is not being touched: a display mode change, and — since E1
    /// — a shell surface appearing, dying, or having its exclusive zone edited
    /// live. A maximized window must grow when the panel's strut goes to zero,
    /// which no clamp can do.
    ///
    /// `Minimized` is deliberately absent: it keeps whatever rect it had, and
    /// its restore geometry lives in `restore_rects`.
    pub fn reapply_managed_geometry(&mut self, work_area: Rect, display: Rect) {
        let managed: Vec<(TileId, WindowState)> = self
            .states
            .iter()
            .filter(|(_, s)| {
                matches!(
                    s,
                    WindowState::Maximized | WindowState::Fullscreen | WindowState::Snapped(..)
                )
            })
            .map(|(id, s)| (id.clone(), *s))
            .collect();
        for (id, state) in managed {
            if !self.is_floating(&id) {
                continue;
            }
            let rect = match state {
                WindowState::Maximized => states::maximized_rect(work_area),
                WindowState::Fullscreen => states::fullscreen_rect(display),
                WindowState::Snapped(edge, frac) => states::snap_rect(work_area, edge, frac),
                _ => continue,
            };
            self.floating.set_rect(&id, rect);
        }
    }

    /// Combined render list, bottom-to-top: all tiled leaves (in tree
    /// order) followed by floating windows (ascending z). Rects come
    /// from the most recent [`Workspace::relayout`].
    pub fn leaves(&self) -> Vec<(TileId, Rect)> {
        let mut out = self.tiling.leaves();
        for w in self.floating.bottom_to_top() {
            if self.is_minimized(&w.id) {
                continue;
            }
            out.push((w.id.clone(), w.rect));
        }
        out
    }

    /// D2c: the floating stack order, bottom to top.
    ///
    /// Captured before the global tiling toggle empties the stack, so it can be
    /// put back on the way out — see [`Self::restore_floating_order`].
    pub fn floating_order(&self) -> Vec<TileId> {
        self.floating.bottom_to_top().into_iter().map(|w| w.id).collect()
    }

    /// D2c: re-impose a previously captured floating stack order.
    ///
    /// `toggle_float` moves a window between the tiling tree and the floating
    /// stack, and `FloatingStack::insert` always assigns a **fresh top z** — it
    /// has no way to know the window used to live there. So the global tiling
    /// toggle, which re-floats every window in `window_ids()` order, silently
    /// replaced the user's stacking order with an arbitrary one, and
    /// `layout_tiles` applied it on the very first frame: previously occluded
    /// windows jumped to the front, and only *then* did the animation run.
    ///
    /// Raising in the saved order bottom-to-top reconstructs it. A window that
    /// was opened while tiling was on is not in the saved order and is raised
    /// afterwards, keeping it above — it is the newer window, and it never had a
    /// place in the old stack to be restored to.
    pub fn restore_floating_order(&mut self, order: &[TileId]) {
        for id in order {
            if matches!(self.mode.get(id), Some(WindowMode::Floating)) {
                self.floating.raise(id);
            }
        }
        // Their relative order is untouched by the raises above, so reading it
        // now is the same as reading it before.
        let newer: Vec<TileId> = self
            .floating
            .bottom_to_top()
            .into_iter()
            .map(|w| w.id)
            .filter(|id| !order.contains(id))
            .collect();
        for id in newer {
            self.floating.raise(&id);
        }
    }

    /// Focus `id` (raising it, if floating). S3.3: a window with a dialog
    /// open hands focus to the dialog, raised above it.
    pub fn focus(&mut self, id: TileId) {
        match self.mode.get(&id) {
            Some(WindowMode::Floating) => {
                self.floating.raise(&id);
                self.focused = Some(id);
            }
            Some(WindowMode::Tiled) => {
                self.tiling.focus(id.clone());
                self.focused = Some(id);
            }
            None => {}
        }
        self.redirect_focus();
    }

    /// Exchange two tiled windows. (Floating windows are positioned, not
    /// ordered, so swap is a tiling-only operation.)
    pub fn swap(&mut self, a: &TileId, b: &TileId) {
        self.tiling.swap(a, b);
    }

    /// Move keyboard focus to the tiled neighbor in `dir`. Focus walking
    /// is defined over the tiling grid; floating windows are reached via
    /// `focus`/`hit_floating`.
    /// Walk focus one step in `dir`, returning the newly focused window **only
    /// if focus actually moved**.
    ///
    /// The return value is not a convenience: this method *commits* the change
    /// to `self.focused`, so a caller that afterwards asks "is this window
    /// focused?" is always told yes and can silently skip the work a focus
    /// change owes the screen. That is exactly the bug that left the C5 accent
    /// ring and the B5 focus dim stuck on the previous window while `Mod+H/J/K/L`
    /// moved focus underneath them. Reporting the transition here makes the
    /// caller handle it or visibly ignore it.
    pub fn move_focus(&mut self, dir: Dir) -> Option<TileId> {
        let before = self.focused.clone();
        self.tiling.move_focus(dir);
        if let Some(f) = self.tiling.focused().cloned() {
            self.focused = Some(f);
        }
        self.redirect_focus();
        match (&before, &self.focused) {
            (Some(a), Some(b)) if a == b => None,
            (None, None) => None,
            _ => self.focused.clone(),
        }
    }

    pub fn adjust_split(&mut self, delta: f32) {
        self.tiling.adjust_split(delta);
    }

    // --- floating surface (used by the Milestone 3 grab machine) ------

    pub fn is_floating(&self, id: &TileId) -> bool {
        self.mode.get(id) == Some(&WindowMode::Floating)
    }

    pub fn floating_rect(&self, id: &TileId) -> Option<Rect> {
        self.floating.rect(id)
    }

    pub fn set_floating_rect(&mut self, id: &TileId, rect: Rect) {
        self.floating.set_rect(id, rect);
    }

    pub fn set_floating_size(&mut self, id: &TileId, width: u32, height: u32) {
        // A managed (maximized/snapped/fullscreen) window ignores a
        // client's preferred-size registration; its geometry is WM-owned.
        if self.state_of(id).is_managed() {
            return;
        }
        if self.is_floating(id) {
            if let Some(rect) = self.floating.rect(id) {
                let w = if self.last_root.w > 0 {
                    width.max(10).min(self.last_root.w)
                } else {
                    width.max(10)
                };
                let h = if self.last_root.h > 0 {
                    height.max(10).min(self.last_root.h)
                } else {
                    height.max(10)
                };
                let mut new_rect = Rect { x: rect.x, y: rect.y, w, h };
                if self.last_root.w > 0 && self.last_root.h > 0 {
                    new_rect = super::floating::clamp_rect(new_rect, self.last_root);
                }
                self.floating.set_rect(id, new_rect);
            }
        }
    }

    pub fn move_floating_by(&mut self, id: &TileId, dx: i32, dy: i32) {
        self.floating.move_by(id, dx, dy);
    }

    pub fn resize_floating_by(&mut self, id: &TileId, dw: i32, dh: i32) {
        self.floating.resize_by(id, dw, dh);
    }

    /// Topmost floating window under `(x, y)`, if any.
    pub fn hit_floating(&self, x: f32, y: f32) -> Option<TileId> {
        self.floating.hit_test(x, y)
    }

    /// Windows in pointer hit-test priority order: floating windows first
    /// (topmost-first) so they win an overlap with the tiling grid, then
    /// tiled leaves. Rects come from the most recent relayout.
    pub fn windows_for_hit(&self) -> Vec<(TileId, Rect, WindowMode)> {
        let mut out = Vec::new();
        for w in self.floating.top_to_bottom() {
            if self.is_minimized(&w.id) {
                continue;
            }
            out.push((w.id, w.rect, WindowMode::Floating));
        }
        for (id, rect) in self.tiling.leaves() {
            out.push((id, rect, WindowMode::Tiled));
        }
        out
    }

    /// One window's entry in [`Self::windows_for_hit`], without building
    /// the list: its rect and mode, or `None` for a window that is not a hit
    /// target (minimized, or not on this workspace). The pointer hit list
    /// asks this per id as it walks the scene's z-order, once per mouse
    /// sample.
    pub fn hit_info(&self, id: &TileId) -> Option<(Rect, WindowMode)> {
        if let Some(rect) = self.floating.rect(id) {
            return (!self.is_minimized(id)).then_some((rect, WindowMode::Floating));
        }
        self.tiling.leaf_rect(id).map(|rect| (rect, WindowMode::Tiled))
    }

    /// Move a window between the tiling and floating layers.
    ///
    /// Tiled -> floating: the window is pulled out of the BSP tree and
    /// dropped into the floating layer at its current on-screen rect, so
    /// it appears not to move until the user drags it.
    ///
    /// Floating -> tiled: the window is removed from the floating layer
    /// and re-inserted into the tiling tree (splitting the focused
    /// tile). Focus stays on the toggled window in both directions.
    pub fn toggle_float(&mut self, id: &TileId) {
        // S3.3: a transient always floats; the global tiling toggle and
        // `Mod+T` leave it where it is.
        if self.transients.is_transient(id) {
            return;
        }
        // Moving between layers resets any A6 window state: a tiled window
        // has no state, and a window pulled back out floats Normal.
        self.states.remove(id);
        self.restore_rects.remove(id);
        match self.mode.get(id).copied() {
            Some(WindowMode::Tiled) => {
                // Capture the current tiled rect before removing it.
                self.tiling.relayout(self.last_root);
                let rect = self.tiling.leaf_rect(id).unwrap_or_else(|| Rect {
                    x: self.last_root.x,
                    y: self.last_root.y,
                    w: (self.last_root.w / 2).max(1),
                    h: (self.last_root.h / 2).max(1),
                });
                self.tiling.remove(id);
                self.floating.insert(id.clone(), rect);
                self.mode.insert(id.clone(), WindowMode::Floating);
                self.focused = Some(id.clone());
            }
            Some(WindowMode::Floating) => {
                self.floating.remove(id);
                self.tiling.insert(id.clone());
                self.mode.insert(id.clone(), WindowMode::Tiled);
                self.focused = Some(id.clone());
            }
            None => {}
        }
    }

    // --- window states (A6) -------------------------------------------

    /// Current A6 state of `id` ([`WindowState::Normal`] if unmanaged).
    pub fn state_of(&self, id: &TileId) -> WindowState {
        self.states.get(id).copied().unwrap_or(WindowState::Normal)
    }

    pub fn is_minimized(&self, id: &TileId) -> bool {
        self.state_of(id).is_minimized()
    }

    /// Whether `id` stacks in the fullscreen band (over `top`, under
    /// `overlay`; `shell::attach_order`): it, or any window it is a dialog
    /// of, is fullscreen. S3.3: a transient is an ordinary floating window,
    /// so asking only its own state would leave a file chooser opened from a
    /// fullscreen browser drawn and hit *under* the browser, which refuses
    /// presses while its dialog is open; asking only the root would leave a
    /// dialog that is itself fullscreen (`toggle_fullscreen` takes any
    /// floating window) under the panel, and its own dialog under it.
    pub fn in_fullscreen_band(&self, id: &TileId) -> bool {
        self.transients.any_in_lineage(id, |w| self.state_of(w) == WindowState::Fullscreen)
    }

    /// Ids of every currently-minimized window (so `wm.rs` can hide their
    /// Flatland viewports).
    pub fn minimized_ids(&self) -> Vec<TileId> {
        self.states.iter().filter(|(_, s)| s.is_minimized()).map(|(id, _)| id.clone()).collect()
    }

    /// The rect to persist for `id`: the restore rect while managed (so a
    /// maximized/snapped window saves its underlying Normal geometry), else
    /// the live floating rect. Used by `wm.rs::save_window_state`.
    pub fn saved_rect_for(&self, id: &TileId) -> Option<Rect> {
        if self.state_of(id).is_managed() {
            self.restore_rects.get(id).copied().or_else(|| self.floating.rect(id))
        } else {
            self.floating.rect(id)
        }
    }

    /// Core transition: move `id` to `new_state`, capturing the restore
    /// rect on the way out of Normal and applying it on the way back
    /// (A6 §2.2). Computes the target geometry from `work_area`
    /// (screen minus struts) / `display` (raw screen). Does **not** touch
    /// focus — callers decide (minimize moves focus to a survivor, the
    /// rest focus the window). Only floating windows are affected.
    fn apply_state(&mut self, id: &TileId, new_state: WindowState, work_area: Rect, display: Rect) {
        if !self.is_floating(id) {
            return;
        }
        let cur = self.state_of(id);
        // Capture the restore rect only when leaving Normal, so hops
        // between managed states preserve the original geometry.
        if cur == WindowState::Normal && new_state != WindowState::Normal {
            if let Some(r) = self.floating.rect(id) {
                self.restore_rects.insert(id.clone(), r);
            }
        }
        match new_state {
            WindowState::Normal => {
                if let Some(r) = self.restore_rects.remove(id) {
                    self.floating.set_rect(id, r);
                }
                self.states.remove(id);
            }
            WindowState::Minimized => {
                // Keep the current rect; the window is only hidden.
                self.states.insert(id.clone(), WindowState::Minimized);
            }
            WindowState::Maximized => {
                self.floating.set_rect(id, states::maximized_rect(work_area));
                self.states.insert(id.clone(), WindowState::Maximized);
            }
            WindowState::Fullscreen => {
                self.floating.set_rect(id, states::fullscreen_rect(display));
                self.states.insert(id.clone(), WindowState::Fullscreen);
            }
            WindowState::Snapped(edge, frac) => {
                self.floating.set_rect(id, states::snap_rect(work_area, edge, frac));
                self.states.insert(id.clone(), WindowState::Snapped(edge, frac));
            }
        }
    }

    /// Toggle Maximized ↔ Normal (from any other managed state, → Maximized).
    pub fn toggle_maximize(&mut self, id: &TileId, work_area: Rect, display: Rect) {
        if !self.is_floating(id) {
            return;
        }
        let next = if self.state_of(id) == WindowState::Maximized {
            WindowState::Normal
        } else {
            WindowState::Maximized
        };
        self.apply_state(id, next, work_area, display);
        self.floating.raise(id);
        self.focused = Some(id.clone());
        self.redirect_focus();
    }

    /// Toggle Fullscreen ↔ Normal (from any other managed state, → Fullscreen).
    pub fn toggle_fullscreen(&mut self, id: &TileId, work_area: Rect, display: Rect) {
        if !self.is_floating(id) {
            return;
        }
        let next = if self.state_of(id) == WindowState::Fullscreen {
            WindowState::Normal
        } else {
            WindowState::Fullscreen
        };
        self.apply_state(id, next, work_area, display);
        self.floating.raise(id);
        self.focused = Some(id.clone());
        self.redirect_focus();
    }

    /// Snap `id` to `edge`. Snapping to the same edge again cycles the
    /// fraction (half → third → two-thirds); snapping to a new edge starts
    /// at a half.
    pub fn snap(&mut self, id: &TileId, edge: SnapEdge, work_area: Rect, display: Rect) {
        if !self.is_floating(id) {
            return;
        }
        let frac = match self.state_of(id) {
            WindowState::Snapped(cur_edge, cur_frac) if cur_edge == edge => cur_frac.next(),
            _ => SnapFraction::Half,
        };
        self.apply_state(id, WindowState::Snapped(edge, frac), work_area, display);
        self.floating.raise(id);
        self.focused = Some(id.clone());
        self.redirect_focus();
    }

    /// Minimize `id` (hide it, remember its restore rect) and hand focus to
    /// a survivor.
    ///
    /// S3.3: a window and its dialogs minimize together, whichever of them
    /// is asked: a dialog left on screen without its window, or a window
    /// hidden while its dialog blocks it, is a window the user cannot use.
    pub fn minimize(&mut self, id: &TileId, work_area: Rect, display: Rect) {
        if !self.is_floating(id) || self.is_minimized(id) {
            return;
        }
        let group = self.transients.group(id);
        for member in &group {
            if self.is_floating(member) && !self.is_minimized(member) {
                self.apply_state(member, WindowState::Minimized, work_area, display);
            }
        }
        if self.focused.as_ref().is_some_and(|f| group.contains(f)) {
            self.focused = self.focus_survivor_excluding_all(&group);
        }
    }

    /// Restore `id` to Normal at its exact pre-managed rect and focus it.
    ///
    /// S3.3: restoring a minimized window restores its whole chain, which
    /// was minimized with it, and focus goes to the top of the chain.
    pub fn restore(&mut self, id: &TileId, work_area: Rect, display: Rect) {
        if !self.state_of(id).is_managed() {
            return;
        }
        let was_minimized = self.is_minimized(id);
        self.apply_state(id, WindowState::Normal, work_area, display);
        self.floating.raise(id);
        if was_minimized {
            for member in self.transients.group(id) {
                if member != *id && self.is_minimized(&member) {
                    self.apply_state(&member, WindowState::Normal, work_area, display);
                }
            }
        }
        self.focused = Some(id.clone());
        // Raise the chain bottom to top, then hand focus to its top.
        let root = self.transients.root_of(id);
        if root != *id {
            self.floating.raise(&root);
            self.focused = Some(root);
        }
        self.redirect_focus();
    }

    /// Win11 `Mod+Down`: restore a managed window, or minimize a Normal one.
    pub fn restore_or_minimize(&mut self, id: &TileId, work_area: Rect, display: Rect) {
        match self.state_of(id) {
            WindowState::Normal => self.minimize(id, work_area, display),
            WindowState::Minimized => {}
            _ => self.restore(id, work_area, display),
        }
    }

    /// Apply an initial app-suggested state (`camellia:window_state`
    /// annotation) to a freshly-inserted window. Ignores `Minimized`
    /// (an app should not open hidden) and non-floating windows.
    pub fn set_initial_state(
        &mut self,
        id: &TileId,
        state: WindowState,
        work_area: Rect,
        display: Rect,
    ) {
        if matches!(state, WindowState::Normal | WindowState::Minimized) {
            return;
        }
        self.apply_state(id, state, work_area, display);
        self.focused = Some(id.clone());
    }

    // --- workspace transfer (A9) --------------------------------------

    /// Pull a window out of this workspace for a move to another one,
    /// capturing its mode, geometry, and A6 state so [`Workspace::inject`]
    /// can recreate it verbatim. Focus falls to a survivor if the extracted
    /// window was focused. Returns `None` if the window is not here.
    pub fn extract(&mut self, id: &TileId) -> Option<ExtractedWindow> {
        let mode = self.mode.remove(id)?;
        let rect = match mode {
            WindowMode::Floating => self.floating.remove(id),
            WindowMode::Tiled => {
                self.tiling.relayout(self.last_root);
                let r = self.tiling.leaf_rect(id);
                self.tiling.remove(id);
                r
            }
        };
        let state = self.states.remove(id).unwrap_or(WindowState::Normal);
        let restore = self.restore_rects.remove(id);
        // App windows are always in the App band, so nothing needs carrying
        // to the target workspace; just drop any (unexpected) override here.
        self.layers.remove(id);
        // S3.3: the relation is re-made in the target by `WorkspaceSet`, which
        // moves a chain whole.
        self.transients.remove(id);
        if self.focused.as_ref() == Some(id) {
            self.focused = self.focus_survivor_excluding(id);
        }
        Some(ExtractedWindow { id: id.clone(), mode, rect, state, restore })
    }

    /// Add a window extracted from another workspace, preserving its mode,
    /// geometry, and A6 state, and focusing it here (so it is focused when
    /// the user follows it).
    pub fn inject(&mut self, ew: ExtractedWindow) {
        let ExtractedWindow { id, mode, rect, state, restore } = ew;
        match mode {
            WindowMode::Floating => {
                let r = rect.unwrap_or_else(|| Rect {
                    x: self.last_root.x,
                    y: self.last_root.y,
                    w: (self.last_root.w / 2).max(320),
                    h: (self.last_root.h / 2).max(240),
                });
                self.floating.insert(id.clone(), r);
                self.mode.insert(id.clone(), WindowMode::Floating);
            }
            WindowMode::Tiled => {
                self.tiling.insert(id.clone());
                self.mode.insert(id.clone(), WindowMode::Tiled);
            }
        }
        if state != WindowState::Normal {
            self.states.insert(id.clone(), state);
        }
        if let Some(rr) = restore {
            self.restore_rects.insert(id.clone(), rr);
        }
        self.focused = Some(id);
        self.redirect_focus();
    }

    // --- combined arrangement -----------------------------------------

    /// Lay out both layers against `root` and return, for every window,
    /// its `(rect, z, focused, mode)` in bottom-to-top paint order so
    /// `main.rs` can apply translations / viewport sizes to Flatland and
    /// re-rasterize chrome. Tiled windows sort before floating ones
    /// (floating always renders above the tiling grid); within the
    /// floating layer, ascending z.
    pub fn arrange(&mut self, root: Rect) -> Vec<Placement> {
        self.relayout(root);
        let focused = self.focused.clone();
        let mut out = Vec::new();
        let inner = self.inner_gap as i32;
        let outer = self.outer_gap as i32;

        for (id, mut rect) in self.tiling.leaves() {
            let is_focused = focused.as_ref() == Some(&id);

            if outer > 0 || inner > 0 {
                let left_gap = if rect.x == root.x { outer } else { inner / 2 };
                let right_gap = if rect.x + rect.w as i32 == root.x + root.w as i32 {
                    outer
                } else {
                    (inner + 1) / 2
                };
                let top_gap = if rect.y == root.y { outer } else { inner / 2 };
                let bottom_gap = if rect.y + rect.h as i32 == root.y + root.h as i32 {
                    outer
                } else {
                    (inner + 1) / 2
                };

                rect.x += left_gap;
                rect.w = rect.w.saturating_sub((left_gap + right_gap) as u32);
                rect.y += top_gap;
                rect.h = rect.h.saturating_sub((top_gap + bottom_gap) as u32);
            }

            let layer = self.layer_of(&id);
            out.push(Placement {
                id,
                rect,
                mode: WindowMode::Tiled,
                layer,
                z: 0,
                focused: is_focused,
            });
        }
        for w in self.floating.bottom_to_top() {
            if self.is_minimized(&w.id) {
                continue;
            }
            let is_focused = focused.as_ref() == Some(&w.id);
            let layer = self.layer_of(&w.id);
            out.push(Placement {
                id: w.id,
                rect: w.rect,
                mode: WindowMode::Floating,
                layer,
                z: w.z,
                focused: is_focused,
            });
        }
        // A7: order globally bottom-to-top across stacking bands. A *stable*
        // sort by band rank preserves the within-App order built above (tiled
        // below floating, floating by z) while lifting Top/Overlay surfaces
        // above every App window and sinking Background/Bottom below it —
        // regardless of raise. With no shell surfaces registered every window
        // is `App`, so this is a no-op and the output is unchanged.
        out.sort_by_key(|p| p.layer.rank());
        // S3.3: no dialog below its window, whatever raised what. Focus keeps
        // them in order already; this makes it a property of the paint list.
        self.transients.lift_above_parents(&mut out, |p| &p.id);
        out
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn root() -> Rect {
        Rect { x: 0, y: 0, w: 1000, h: 800 }
    }

    #[test]
    fn insert_is_floating_and_cascaded_by_default() {
        let mut ws = Workspace::new();
        let screen = root();

        // First window: at (50, 50), sized 60% of bounds (600x480)
        ws.insert(tid("a"), screen);
        assert_eq!(ws.focused(), Some(&tid("a")));
        assert_eq!(ws.mode_of(&tid("a")), Some(WindowMode::Floating));
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 50, y: 50, w: 600, h: 480 }));

        // Second window: cascaded down/right by 30px (80, 80)
        ws.insert(tid("b"), screen);
        assert_eq!(ws.mode_of(&tid("b")), Some(WindowMode::Floating));
        assert_eq!(ws.floating_rect(&tid("b")), Some(Rect { x: 80, y: 80, w: 600, h: 480 }));
    }

    #[test]
    fn insert_cascades_wrap_and_clamp() {
        let mut ws = Workspace::new();
        let screen = Rect { x: 0, y: 0, w: 400, h: 300 };

        // Default window size: 60% of 400x300 => 240x180. Capped at min 320x240.
        // First window at (50, 50)
        ws.insert(tid("a"), screen);
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 50, y: 50, w: 320, h: 240 }));

        // Second window: cascade target is (80, 80).
        // Since max_offset_x = 400 - 320 = 80, modulo wrap: (50 + 30) % 80 = 0.
        // Same for y: max_offset_y = 300 - 240 = 60, modulo wrap: (50 + 30) % 60 = 20.
        // Clamped inside bounds.
        ws.insert(tid("b"), screen);
        let rect_b = ws.floating_rect(&tid("b")).unwrap();
        assert_eq!(rect_b.x, 0);
        assert_eq!(rect_b.y, 20);
    }

    #[test]
    fn insert_is_tiled_and_focused_after_toggle() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a")); // Opt-in to tiling mode
        assert_eq!(ws.focused(), Some(&tid("a")));
        assert_eq!(ws.mode_of(&tid("a")), Some(WindowMode::Tiled));
        ws.relayout(root());
        assert_eq!(ws.leaves(), vec![(tid("a"), root())]);
    }

    #[test]
    fn tiling_only_behavior_matches_bare_bsp() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a"));
        ws.insert(tid("b"), root());
        ws.toggle_float(&tid("b"));
        ws.relayout(root());
        let leaves = ws.leaves();
        assert_eq!(leaves.len(), 2);
        assert_eq!(leaves[0], (tid("a"), Rect { x: 0, y: 0, w: 500, h: 800 }));
        assert_eq!(leaves[1], (tid("b"), Rect { x: 500, y: 0, w: 500, h: 800 }));
        assert_eq!(ws.focused(), Some(&tid("b")));
    }

    #[test]
    fn toggle_float_pulls_tile_out_at_current_rect() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a"));
        ws.insert(tid("b"), root());
        ws.toggle_float(&tid("b"));
        ws.relayout(root());
        // b occupies the right half.
        let b_rect = Rect { x: 500, y: 0, w: 500, h: 800 };
        ws.toggle_float(&tid("b"));
        assert_eq!(ws.mode_of(&tid("b")), Some(WindowMode::Floating));
        assert!(ws.is_floating(&tid("b")));
        assert_eq!(ws.floating_rect(&tid("b")), Some(b_rect));
        // a is now the sole tile and fills the whole root.
        ws.relayout(root());
        assert_eq!(ws.tiling_leaves_for_test(), vec![(tid("a"), root())]);
        // Combined list still has both windows (a tiled, b floating on top).
        let leaves = ws.leaves();
        assert_eq!(leaves.len(), 2);
        assert_eq!(leaves[0].0, tid("a"));
        assert_eq!(leaves[1].0, tid("b"));
        assert_eq!(ws.focused(), Some(&tid("b")));
    }

    #[test]
    fn toggle_float_round_trips_back_to_tiling() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a"));
        ws.insert(tid("b"), root());
        ws.toggle_float(&tid("b"));
        ws.relayout(root());
        ws.toggle_float(&tid("b"));
        ws.toggle_float(&tid("b"));
        assert_eq!(ws.mode_of(&tid("b")), Some(WindowMode::Tiled));
        assert!(!ws.is_floating(&tid("b")));
        assert!(ws.floating_rect(&tid("b")).is_none());
        ws.relayout(root());
        assert_eq!(ws.leaves().len(), 2);
    }

    #[test]
    fn remove_floating_moves_focus_to_survivor() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a"));
        ws.insert(tid("b"), root()); // b is floating by default
        assert_eq!(ws.focused(), Some(&tid("b")));
        ws.remove(&tid("b"));
        assert_eq!(ws.mode_of(&tid("b")), None);
        assert_eq!(ws.focused(), Some(&tid("a")));
    }

    #[test]
    fn remove_tiled_moves_focus_to_survivor() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a"));
        ws.insert(tid("b"), root());
        ws.toggle_float(&tid("b"));
        assert_eq!(ws.focused(), Some(&tid("b")));
        ws.remove(&tid("b"));
        assert_eq!(ws.mode_of(&tid("b")), None);
        assert_eq!(ws.focused(), Some(&tid("a")));
    }

    #[test]
    fn focus_raises_floating_window() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root()); // a is floating by default
        ws.insert(tid("b"), root()); // b is floating by default
        // Both floating; b inserted last so it's on top. Focus a -> raise.
        ws.set_floating_rect(&tid("a"), Rect { x: 0, y: 0, w: 200, h: 200 });
        ws.set_floating_rect(&tid("b"), Rect { x: 50, y: 50, w: 200, h: 200 });
        assert_eq!(ws.hit_floating(60.0, 60.0), Some(tid("b")));
        ws.focus(tid("a"));
        assert_eq!(ws.focused(), Some(&tid("a")));
        assert_eq!(ws.hit_floating(60.0, 60.0), Some(tid("a")));
    }

    /// **The E1 QA bug, round 2.** `Mod+F` gave the window the display rect,
    /// and then the layout's clamp shrank it straight back into the work
    /// area — so with a 32 px panel strut a "fullscreen" window stopped at the
    /// panel's bottom edge.
    ///
    /// Invisible until E1, because until something reserved a strut the work
    /// area *was* the display and the clamp was the identity.
    #[test]
    fn a_fullscreen_window_is_not_clamped_into_the_work_area() {
        let display = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let work = Rect { x: 0, y: 32, w: 1920, h: 1048 };
        let mut ws = Workspace::new();
        ws.insert(tid("a"), work);
        ws.toggle_fullscreen(&tid("a"), work, display);
        assert_eq!(ws.floating_rect(&tid("a")), Some(display));

        // The layout pass is what used to undo it.
        let placements = ws.arrange(work);
        assert_eq!(placements[0].rect, display, "the layout clamped a fullscreen window");
    }

    /// The other half: an ordinary window still *is* clamped, so E1's exemption
    /// did not turn the clamp off for everyone.
    #[test]
    fn an_unmanaged_window_is_still_clamped_to_the_work_area() {
        let work = Rect { x: 0, y: 32, w: 1920, h: 1048 };
        let mut ws = Workspace::new();
        ws.insert(tid("a"), work);
        ws.set_floating_rect(&tid("a"), Rect { x: 0, y: 0, w: 400, h: 300 });
        let placements = ws.arrange(work);
        assert_eq!(placements[0].rect.y, 32, "an ordinary window is pushed below the strut");
    }

    /// A strut change moves the work area under a window nobody touched, in
    /// **both** directions. The clamp could only ever shrink, so a maximized
    /// window did not grow back when a panel's exclusive zone went to zero.
    #[test]
    fn managed_windows_track_the_work_area_growing_and_shrinking() {
        let display = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let with_panel = Rect { x: 0, y: 32, w: 1920, h: 1048 };
        let mut ws = Workspace::new();
        ws.insert(tid("a"), with_panel);
        ws.toggle_maximize(&tid("a"), with_panel, display);
        assert_eq!(ws.floating_rect(&tid("a")), Some(with_panel));

        // The panel's zone goes to 0: the work area grows, and so must the
        // window.
        ws.reapply_managed_geometry(display, display);
        assert_eq!(ws.floating_rect(&tid("a")), Some(display));

        // ...and back.
        ws.reapply_managed_geometry(with_panel, display);
        assert_eq!(ws.floating_rect(&tid("a")), Some(with_panel));
    }

    /// A snapped window follows the work area too, keeping its edge and
    /// fraction.
    #[test]
    fn a_snapped_window_follows_a_strut_change() {
        let display = Rect { x: 0, y: 0, w: 1920, h: 1080 };
        let with_panel = Rect { x: 0, y: 32, w: 1920, h: 1048 };
        let mut ws = Workspace::new();
        ws.insert(tid("a"), with_panel);
        ws.snap(&tid("a"), SnapEdge::Left, with_panel, display);
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 0, y: 32, w: 960, h: 1048 }));
        ws.reapply_managed_geometry(display, display);
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 0, y: 0, w: 960, h: 1080 }));
    }

    #[test]
    fn arrange_orders_tiled_then_floating_with_focus_flag() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a"));
        ws.insert(tid("b"), root());
        ws.toggle_float(&tid("b"));
        ws.insert(tid("c"), root()); // c is floating by default
        ws.focus(tid("c"));
        let placements = ws.arrange(root());
        // Tiled (a, b) come first, then floating (c).
        let modes: Vec<_> = placements.iter().map(|p| p.mode).collect();
        assert_eq!(modes, vec![WindowMode::Tiled, WindowMode::Tiled, WindowMode::Floating]);
        let focused: Vec<_> =
            placements.iter().filter(|p| p.focused).map(|p| p.id.clone()).collect();
        assert_eq!(focused, vec![tid("c")]);
    }

    #[test]
    fn move_and_resize_floating() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root()); // a is floating by default
        ws.set_floating_rect(&tid("a"), Rect { x: 10, y: 10, w: 100, h: 100 });
        ws.move_floating_by(&tid("a"), 5, 6);
        ws.resize_floating_by(&tid("a"), 20, -10);
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 15, y: 16, w: 120, h: 90 }));
    }

    #[test]
    fn set_floating_size_clamps_and_resizes() {
        let mut ws = Workspace::new();
        ws.relayout(root());
        ws.insert(tid("a"), root()); // a is floating by default
        ws.set_floating_size(&tid("a"), 400, 300);
        let rect = ws.floating_rect(&tid("a")).unwrap();
        assert_eq!(rect.w, 400);
        assert_eq!(rect.h, 300);

        // Test clamping to last_root
        ws.set_floating_size(&tid("a"), 2000, 2000);
        let rect2 = ws.floating_rect(&tid("a")).unwrap();
        assert_eq!(rect2.w, root().w);
        assert_eq!(rect2.h, root().h);
    }

    #[test]
    fn test_overlap_avoidance() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.set_floating_rect(&tid("a"), Rect { x: 50, y: 50, w: 200, h: 200 });

        ws.insert(tid("b"), root());
        ws.set_floating_rect(&tid("b"), Rect { x: 80, y: 80, w: 200, h: 200 });

        ws.remove(&tid("a"));

        // Only "b" is left at (80, 80).
        // Inserting "c" has num_floating = 1, so it cascades to (80, 80).
        // It should shift to (110, 110) because "b" is at (80, 80).
        ws.insert(tid("c"), root());
        let rect_c = ws.floating_rect(&tid("c")).unwrap();
        assert_eq!(rect_c.x, 110);
        assert_eq!(rect_c.y, 110);
    }

    #[test]
    fn test_workspace_contains() {
        let mut ws = Workspace::new();
        assert!(!ws.contains(&tid("a")));
        ws.insert(tid("a"), root());
        assert!(ws.contains(&tid("a")));
        ws.remove(&tid("a"));
        assert!(!ws.contains(&tid("a")));
    }

    // --- A6 window-state tests ----------------------------------------

    fn disp() -> Rect {
        Rect { x: 0, y: 0, w: 1000, h: 800 }
    }

    #[test]
    fn maximize_fills_work_area_and_restore_returns_exact_rect() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.set_floating_rect(&tid("a"), Rect { x: 120, y: 90, w: 300, h: 250 });
        let work = Rect { x: 0, y: 40, w: 1000, h: 760 }; // top strut 40
        ws.toggle_maximize(&tid("a"), work, disp());
        assert_eq!(ws.state_of(&tid("a")), WindowState::Maximized);
        assert_eq!(ws.floating_rect(&tid("a")), Some(work));
        // Toggle back → exact prior rect, Normal state.
        ws.toggle_maximize(&tid("a"), work, disp());
        assert_eq!(ws.state_of(&tid("a")), WindowState::Normal);
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 120, y: 90, w: 300, h: 250 }));
    }

    #[test]
    fn fullscreen_uses_display_rect_ignoring_struts() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.set_floating_rect(&tid("a"), Rect { x: 10, y: 10, w: 200, h: 200 });
        let work = Rect { x: 0, y: 40, w: 1000, h: 760 };
        ws.toggle_fullscreen(&tid("a"), work, disp());
        assert_eq!(ws.state_of(&tid("a")), WindowState::Fullscreen);
        assert_eq!(ws.floating_rect(&tid("a")), Some(disp()));
        ws.restore(&tid("a"), work, disp());
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 10, y: 10, w: 200, h: 200 }));
    }

    #[test]
    fn snap_left_then_again_cycles_half_to_third() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.set_floating_rect(&tid("a"), Rect { x: 50, y: 50, w: 300, h: 300 });
        let work = Rect { x: 0, y: 0, w: 1200, h: 900 };
        ws.snap(&tid("a"), SnapEdge::Left, work, disp());
        assert_eq!(
            ws.state_of(&tid("a")),
            WindowState::Snapped(SnapEdge::Left, SnapFraction::Half)
        );
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 0, y: 0, w: 600, h: 900 }));
        // Same edge again → third.
        ws.snap(&tid("a"), SnapEdge::Left, work, disp());
        assert_eq!(
            ws.state_of(&tid("a")),
            WindowState::Snapped(SnapEdge::Left, SnapFraction::Third)
        );
        assert_eq!(ws.floating_rect(&tid("a")), Some(Rect { x: 0, y: 0, w: 400, h: 900 }));
        // Different edge resets to half.
        ws.snap(&tid("a"), SnapEdge::Right, work, disp());
        assert_eq!(
            ws.state_of(&tid("a")),
            WindowState::Snapped(SnapEdge::Right, SnapFraction::Half)
        );
    }

    #[test]
    fn restore_rect_is_preserved_across_managed_hops() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        let original = Rect { x: 200, y: 150, w: 250, h: 220 };
        ws.set_floating_rect(&tid("a"), original);
        let work = Rect { x: 0, y: 0, w: 1000, h: 800 };
        // Normal → Maximized (captures original) → Snapped (must NOT recapture
        // the maximized rect) → restore returns the ORIGINAL rect.
        ws.toggle_maximize(&tid("a"), work, disp());
        ws.snap(&tid("a"), SnapEdge::Right, work, disp());
        ws.restore(&tid("a"), work, disp());
        assert_eq!(ws.floating_rect(&tid("a")), Some(original));
        assert_eq!(ws.state_of(&tid("a")), WindowState::Normal);
    }

    #[test]
    fn minimize_hides_and_moves_focus_restore_reshows() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.insert(tid("b"), root()); // b focused, on top
        let a_rect = ws.floating_rect(&tid("a")).unwrap();
        let work = Rect { x: 0, y: 0, w: 1000, h: 800 };
        ws.focus(tid("a"));
        assert_eq!(ws.focused(), Some(&tid("a")));
        ws.minimize(&tid("a"), work, disp());
        assert!(ws.is_minimized(&tid("a")));
        // Focus handed to survivor b.
        assert_eq!(ws.focused(), Some(&tid("b")));
        // Hidden from arrange / leaves / hit.
        let arranged: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        assert!(!arranged.contains(&tid("a")));
        assert!(ws.leaves().iter().all(|(id, _)| id != &tid("a")));
        assert_eq!(ws.minimized_ids(), vec![tid("a")]);
        // Restore re-shows it at its prior rect and focuses it.
        ws.restore(&tid("a"), work, disp());
        assert!(!ws.is_minimized(&tid("a")));
        assert_eq!(ws.floating_rect(&tid("a")), Some(a_rect));
        assert_eq!(ws.focused(), Some(&tid("a")));
        let arranged2: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        assert!(arranged2.contains(&tid("a")));
    }

    #[test]
    fn saved_rect_uses_restore_geometry_while_managed() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        let original = Rect { x: 60, y: 70, w: 280, h: 240 };
        ws.set_floating_rect(&tid("a"), original);
        let work = Rect { x: 0, y: 0, w: 1000, h: 800 };
        assert_eq!(ws.saved_rect_for(&tid("a")), Some(original));
        ws.toggle_maximize(&tid("a"), work, disp());
        // While maximized, the persisted rect is the underlying Normal rect.
        assert_eq!(ws.saved_rect_for(&tid("a")), Some(original));
    }

    #[test]
    fn restore_or_minimize_toggles_by_state() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        let work = Rect { x: 0, y: 0, w: 1000, h: 800 };
        // Normal → minimize.
        ws.restore_or_minimize(&tid("a"), work, disp());
        assert!(ws.is_minimized(&tid("a")));
        // Minimized is a no-op for this action (restore_last handles it).
        ws.restore_or_minimize(&tid("a"), work, disp());
        assert!(ws.is_minimized(&tid("a")));
        // Managed (maximized) → restore.
        ws.restore(&tid("a"), work, disp());
        ws.toggle_maximize(&tid("a"), work, disp());
        ws.restore_or_minimize(&tid("a"), work, disp());
        assert_eq!(ws.state_of(&tid("a")), WindowState::Normal);
    }

    #[test]
    fn toggle_float_clears_window_state() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        let work = Rect { x: 0, y: 0, w: 1000, h: 800 };
        ws.toggle_maximize(&tid("a"), work, disp());
        assert_eq!(ws.state_of(&tid("a")), WindowState::Maximized);
        ws.toggle_float(&tid("a")); // → tiled
        assert_eq!(ws.state_of(&tid("a")), WindowState::Normal);
    }

    // --- A7 stacking / layer-band tests -------------------------------

    #[test]
    fn default_layer_is_app_and_set_layer_round_trips() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        assert_eq!(ws.layer_of(&tid("a")), Layer::App);
        ws.set_layer(&tid("a"), Layer::Top);
        assert_eq!(ws.layer_of(&tid("a")), Layer::Top);
        // Setting back to App clears the override.
        ws.set_layer(&tid("a"), Layer::App);
        assert_eq!(ws.layer_of(&tid("a")), Layer::App);
    }

    #[test]
    fn arrange_all_app_tags_every_placement_app() {
        // With no shell surfaces the band sort is a no-op: order stays
        // tiled-then-floating and every placement is in the App band.
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.toggle_float(&tid("a")); // tiled
        ws.insert(tid("b"), root()); // floating
        let placements = ws.arrange(root());
        assert!(placements.iter().all(|p| p.layer == Layer::App));
        let modes: Vec<_> = placements.iter().map(|p| p.mode).collect();
        assert_eq!(modes, vec![WindowMode::Tiled, WindowMode::Floating]);
    }

    #[test]
    fn top_layer_sorts_above_all_app_windows() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root()); // App floating
        ws.insert(tid("b"), root()); // App floating
        ws.insert(tid("panel"), root());
        ws.set_layer(&tid("panel"), Layer::Top);
        // The panel is topmost (last in bottom-to-top order) even though it
        // was not the most-recently raised.
        ws.focus(tid("a"));
        ws.focus(tid("b"));
        let order: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        assert_eq!(order.last(), Some(&tid("panel")));
    }

    #[test]
    fn background_layer_sorts_below_all_app_windows() {
        let mut ws = Workspace::new();
        ws.insert(tid("wallpaper"), root());
        ws.set_layer(&tid("wallpaper"), Layer::Background);
        ws.insert(tid("a"), root()); // App floating
        let order: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        assert_eq!(order.first(), Some(&tid("wallpaper")));
    }

    #[test]
    fn raise_is_band_scoped_app_never_exceeds_top() {
        // The load-bearing A7 guarantee: raising an App window (chrome-click /
        // focus) can never lift it above a Top shell surface.
        let mut ws = Workspace::new();
        ws.insert(tid("panel"), root());
        ws.set_layer(&tid("panel"), Layer::Top);
        ws.insert(tid("a"), root()); // App floating
        // Explicitly raise the app window.
        ws.focus(tid("a"));
        let order: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        // panel is still on top despite the raise.
        assert_eq!(order.last(), Some(&tid("panel")));
        assert!(
            order.iter().position(|id| id == &tid("a"))
                < order.iter().position(|id| id == &tid("panel"))
        );
    }

    #[test]
    fn the_tiling_toggle_round_trip_preserves_the_stacking_order() {
        // D2c: `toggle_float` re-floats through `FloatingStack::insert`, which
        // always assigns a fresh top z -- so without `restore_floating_order`
        // the toggle silently replaced the user's stack with `window_ids()`
        // order, and `layout_tiles` applied it on the animation's first frame.
        let mut ws = Workspace::new();
        for id in ["a", "b", "c"] {
            ws.insert(tid(id), root());
        }
        // Make the order deliberately different from insertion order.
        ws.focus(tid("b"));
        ws.focus(tid("a"));
        let before = ws.floating_order();
        assert_eq!(before, vec![tid("c"), tid("b"), tid("a")]);

        let saved = ws.floating_order();
        for id in ["a", "b", "c"] {
            ws.toggle_float(&tid(id));
        }
        for id in ["a", "b", "c"] {
            ws.toggle_float(&tid(id));
        }
        // The naive round trip scrambles it...
        assert_ne!(ws.floating_order(), before);
        // ...and restoring puts it back exactly.
        ws.restore_floating_order(&saved);
        assert_eq!(ws.floating_order(), before);
    }

    #[test]
    fn the_focused_window_comes_back_on_top_when_tiling_is_turned_off() {
        let mut ws = Workspace::new();
        for id in ["a", "b", "c"] {
            ws.insert(tid(id), root());
        }
        let saved = ws.floating_order();
        for id in ["a", "b", "c"] {
            ws.toggle_float(&tid(id));
        }
        // Work in `a` while tiled, then leave tiling mode.
        ws.focus(tid("a"));
        let focused = ws.focused().cloned();
        for id in ["a", "b", "c"] {
            ws.toggle_float(&tid(id));
        }
        ws.restore_floating_order(&saved);
        if let Some(id) = focused {
            ws.focus(id);
        }
        assert_eq!(
            ws.floating_order().last(),
            Some(&tid("a")),
            "the window you were working in must not come back occluded"
        );
    }

    #[test]
    fn a_window_opened_during_tiling_mode_restores_above_the_old_stack() {
        // It has no place in the saved order to be put back to, and it is the
        // newer window, so it belongs on top rather than at the bottom.
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.insert(tid("b"), root());
        let saved = ws.floating_order();
        for id in ["a", "b"] {
            ws.toggle_float(&tid(id));
        }
        ws.insert(tid("new"), root()); // floating by default
        for id in ["a", "b"] {
            ws.toggle_float(&tid(id));
        }
        ws.restore_floating_order(&saved);
        assert_eq!(ws.floating_order(), vec![tid("a"), tid("b"), tid("new")]);
    }

    #[test]
    fn restoring_an_order_naming_a_closed_window_is_harmless() {
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root());
        ws.insert(tid("b"), root());
        let saved = vec![tid("gone"), tid("b"), tid("a")];
        ws.restore_floating_order(&saved);
        assert_eq!(ws.floating_order(), vec![tid("b"), tid("a")]);
    }

    #[test]
    fn raise_still_reorders_within_the_app_band() {
        // Chrome-click / focus raise still works among App windows.
        let mut ws = Workspace::new();
        ws.insert(tid("a"), root()); // App floating, lower z
        ws.insert(tid("b"), root()); // App floating, on top
        let before: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        assert_eq!(before, vec![tid("a"), tid("b")]);
        ws.focus(tid("a")); // raise a
        let after: Vec<_> = ws.arrange(root()).into_iter().map(|p| p.id).collect();
        assert_eq!(after, vec![tid("b"), tid("a")]);
    }

    // Test-only helper: the tiling layer's leaves in isolation.
    impl Workspace {
        fn tiling_leaves_for_test(&self) -> Vec<(TileId, Rect)> {
            self.tiling.leaves()
        }
    }

    /// The bug that left the C5 accent ring behind: `move_focus` **commits**
    /// the change, so a caller that afterwards asks the model "is this window
    /// focused?" is always told yes and skips the redraw a focus change owes
    /// the screen. The return value is what makes the transition visible to
    /// the caller, so it is pinned here.
    #[test]
    fn move_focus_reports_the_transition_it_commits() {
        let screen = root();
        let mut w = Workspace::new();
        for id in ["a", "b"] {
            w.insert(tid(id), screen);
            w.toggle_float(&tid(id)); // move_focus walks the tiling tree
        }
        w.arrange(screen);

        // A move that lands somewhere new reports the new window, and what it
        // reports is what it committed.
        let moved = w.move_focus(Dir::Left).or_else(|| w.move_focus(Dir::Right));
        assert!(moved.is_some(), "a two-window tiled layout must be walkable");
        assert_eq!(w.focused(), moved.as_ref(), "reported focus must be committed focus");

        // A move with nowhere to go reports nothing *and* changes nothing, so
        // the caller does no work rather than redrawing on every arrow key.
        for _ in 0..2 {
            let before = w.focused().cloned();
            if w.move_focus(Dir::Up).is_none() {
                assert_eq!(w.focused().cloned(), before, "a None report must not move focus");
            }
        }

        // An empty workspace has nothing to focus and must not claim a change.
        let mut empty = Workspace::new();
        assert_eq!(empty.move_focus(Dir::Left), None);
    }

    /// `Mod+Down` does **not** un-minimize; only `Mod+Shift+M` does.
    ///
    /// Pinned because D2 assumed the opposite and wired a restore *animation*
    /// to this verb, where the only "restore" it can perform is
    /// maximized/snapped -> Normal on an already-visible window. Growing that
    /// from the minimize entry values faded a window in from nowhere. The
    /// asymmetry is deliberate (a minimized window has no on-screen affordance
    /// to aim `Mod+Down` at), so it is worth stating rather than rediscovering.
    #[test]
    fn restore_or_minimize_never_unminimizes() {
        let screen = root();
        let mut w = Workspace::new();
        w.insert(tid("a"), screen);
        w.arrange(screen);

        // Normal -> Minimized.
        w.restore_or_minimize(&tid("a"), screen, screen);
        assert!(w.is_minimized(&tid("a")), "Normal should minimize");

        // Minimized -> still Minimized. This is the half D2 got wrong.
        w.restore_or_minimize(&tid("a"), screen, screen);
        assert!(w.is_minimized(&tid("a")), "a minimized window must stay minimized");

        // Only the explicit restore brings it back -- and raises it, which is
        // what puts a restoring window in front for its animation.
        w.restore(&tid("a"), screen, screen);
        assert!(!w.is_minimized(&tid("a")));
        assert_eq!(w.focused(), Some(&tid("a")), "restore focuses");
    }

    // --- S3.3: transients ---------------------------------------------

    /// `p` with a dialog `d`, and an unrelated `x`, all floating.
    fn with_dialog() -> Workspace {
        let mut w = Workspace::new();
        let screen = root();
        w.insert(tid("p"), screen);
        w.insert(tid("x"), screen);
        w.insert(tid("d"), screen);
        assert!(w.set_transient(&tid("d"), &tid("p")));
        w
    }

    /// A dialog of a fullscreen window is in the fullscreen band with it,
    /// and a dialog of an ordinary window, or an unrelated window, is not.
    #[test]
    fn a_dialog_of_a_fullscreen_window_is_in_its_band() {
        let mut w = with_dialog();
        assert!(!w.in_fullscreen_band(&tid("d")));
        w.toggle_fullscreen(&tid("p"), root(), root());
        assert_eq!(w.state_of(&tid("p")), WindowState::Fullscreen);
        assert!(w.in_fullscreen_band(&tid("p")));
        assert!(w.in_fullscreen_band(&tid("d")));
        assert!(!w.in_fullscreen_band(&tid("x")));
    }

    /// A dialog that is itself fullscreen, of an ordinary window, is in the
    /// fullscreen band, and so is its own dialog; the ordinary window is not.
    #[test]
    fn a_fullscreen_dialog_and_its_dialog_are_in_the_band() {
        let mut w = with_dialog();
        w.insert(tid("d2"), root());
        assert!(w.set_transient(&tid("d2"), &tid("d")));
        w.toggle_fullscreen(&tid("d"), root(), root());
        assert_eq!(w.state_of(&tid("d")), WindowState::Fullscreen);
        assert_eq!(w.state_of(&tid("p")), WindowState::Normal);
        assert!(w.in_fullscreen_band(&tid("d")));
        assert!(w.in_fullscreen_band(&tid("d2")), "a dialog of the fullscreen dialog");
        assert!(!w.in_fullscreen_band(&tid("p")));
        assert!(!w.in_fullscreen_band(&tid("x")));
    }

    /// `hit_info` answers exactly what `windows_for_hit` lists, window by
    /// window: floating and tiled, and nothing for a minimized window or one
    /// that is not here.
    #[test]
    fn hit_info_agrees_with_windows_for_hit() {
        let mut w = with_dialog();
        w.insert(tid("t"), root());
        w.toggle_float(&tid("t"));
        w.arrange(root());
        w.minimize(&tid("x"), root(), root());
        let listed = w.windows_for_hit();
        assert!(listed.iter().any(|(id, _, m)| id == &tid("t") && *m == WindowMode::Tiled));
        for id in ["p", "d", "t", "x", "nowhere"] {
            let id = tid(id);
            let want = listed.iter().find(|(l, _, _)| l == &id).map(|(_, r, m)| (*r, *m));
            assert_eq!(w.hit_info(&id), want, "{id:?}");
        }
        assert_eq!(w.hit_info(&tid("x")), None, "minimized");
    }

    fn paint_order(w: &mut Workspace) -> Vec<String> {
        w.arrange(root()).into_iter().map(|p| p.id.0).collect()
    }

    #[test]
    fn focusing_a_blocked_window_focuses_its_dialog_above_it() {
        let mut w = with_dialog();
        w.focus(tid("x"));
        assert_eq!(w.focused(), Some(&tid("x")));
        w.focus(tid("p"));
        assert_eq!(w.focused(), Some(&tid("d")), "modal: the dialog takes the focus");
        assert_eq!(paint_order(&mut w), ["x", "p", "d"]);
    }

    #[test]
    fn a_dialog_never_paints_below_its_window() {
        let mut w = with_dialog();
        // Raise the parent behind the model's back, as only a bug could.
        w.floating.raise(&tid("p"));
        assert_eq!(paint_order(&mut w), ["x", "p", "d"]);
    }

    #[test]
    fn one_dialog_per_window() {
        let mut w = with_dialog();
        w.insert(tid("e"), root());
        assert!(!w.set_transient(&tid("e"), &tid("p")));
        assert!(!w.set_transient(&tid("zz"), &tid("x")), "not in this workspace");
        assert!(w.set_transient(&tid("e"), &tid("d")), "a dialog of a dialog");
        w.focus(tid("p"));
        assert_eq!(w.focused(), Some(&tid("e")));
    }

    #[test]
    fn a_window_and_its_dialog_minimize_and_restore_together() {
        let mut w = with_dialog();
        let screen = root();
        w.minimize(&tid("p"), screen, screen);
        assert!(w.is_minimized(&tid("p")) && w.is_minimized(&tid("d")));
        assert_eq!(w.focused(), Some(&tid("x")), "focus leaves the whole chain");
        w.restore(&tid("p"), screen, screen);
        assert!(!w.is_minimized(&tid("p")) && !w.is_minimized(&tid("d")));
        assert_eq!(w.focused(), Some(&tid("d")));
        assert_eq!(paint_order(&mut w), ["x", "p", "d"]);
        // Minimizing the dialog takes its window too.
        w.minimize(&tid("d"), screen, screen);
        assert!(w.is_minimized(&tid("p")) && w.is_minimized(&tid("d")));
        w.restore(&tid("d"), screen, screen);
        assert_eq!(w.focused(), Some(&tid("d")));
        assert_eq!(paint_order(&mut w), ["x", "p", "d"]);
    }

    #[test]
    fn maximizing_a_blocked_window_keeps_its_dialog_focused() {
        let mut w = with_dialog();
        let screen = root();
        w.toggle_maximize(&tid("p"), screen, screen);
        assert_eq!(w.focused(), Some(&tid("d")));
    }

    #[test]
    fn a_dialog_always_floats() {
        let mut w = with_dialog();
        w.toggle_float(&tid("d"));
        assert_eq!(w.mode_of(&tid("d")), Some(WindowMode::Floating));
        // One inserted tiled (global tiling mode) is floated when it becomes
        // a dialog.
        w.insert(tid("e"), root());
        w.toggle_float(&tid("e"));
        assert_eq!(w.mode_of(&tid("e")), Some(WindowMode::Tiled));
        assert!(w.set_transient(&tid("e"), &tid("x")));
        assert_eq!(w.mode_of(&tid("e")), Some(WindowMode::Floating));
    }

    #[test]
    fn closing_the_dialog_unblocks_its_window() {
        let mut w = with_dialog();
        w.remove(&tid("d"));
        assert_eq!(w.modal_target(&tid("p")), tid("p"));
        w.focus(tid("p"));
        assert_eq!(w.focused(), Some(&tid("p")));
    }

    #[test]
    fn a_closed_window_orphans_its_dialog() {
        let mut w = with_dialog();
        w.remove(&tid("p"));
        assert_eq!(w.transient_parent(&tid("d")), None);
        w.focus(tid("d"));
        assert_eq!(w.focused(), Some(&tid("d")));
    }
}
