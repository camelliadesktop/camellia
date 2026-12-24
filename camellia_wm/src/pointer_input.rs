// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Pointer routing, hover/cursor updates, move/resize/swap grabs, and snap zones.

use anyhow::Error;
use fidl_fuchsia_ui_views as ui_views;
use log::{error, info, warn};
use std::collections::HashMap;

use crate::grabs::Grab;
use crate::layout::{Rect, SnapEdge, TileId};
use crate::wm::*;

/// A drag-to-edge snap candidate while a floating window is being moved.
/// Top edge maximizes; left/right edges snap to a half.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SnapZone {
    Left,
    Right,
    Maximize,
}

/// How deep the drag-to-edge snap bands are, measured inward from the work
/// area.
pub(crate) const SNAP_EDGE_PX: f32 = 24.0;

/// Extra depth a zone keeps while it is the *current* candidate, so leaving
/// costs more travel than entering.
///
/// Without this, a pointer parked on a band boundary re-classifies every
/// frame and the preview flickers on and off. Before B33 each flip also cost a
/// damage region of **half the screen** (Left/Right) or the **whole work area**
/// (Maximize) and its VMO memcpy; since the preview became a filled rect a flip
/// is two Flatland calls, so this is now about the flicker, not the cost.
///
/// Same idea as C7's `hover_hysteresis` for chrome affordances
/// (`render/hover.rs`), applied to the one other place the WM classifies a
/// pointer position into a sticky region.
pub(crate) const SNAP_HYSTERESIS_PX: f32 = 8.0;

/// Classify a pointer position into a snap zone, keeping `current` sticky.
///
/// Pure so the boundary behaviour is testable off-device. Priority matches
/// the pre-hysteresis order — top edge wins over the sides — and a zone that
/// is already current is tested with its band widened by
/// [`SNAP_HYSTERESIS_PX`], so the enter and leave thresholds differ.
pub(crate) fn snap_zone_at(
    work: Rect,
    x: f32,
    y: f32,
    current: Option<SnapZone>,
) -> Option<SnapZone> {
    if work.w == 0 || work.h == 0 {
        return None;
    }
    let left = work.x as f32;
    let right = (work.x + work.w as i32) as f32;
    let top = work.y as f32;
    // A zone holds on for `SNAP_HYSTERESIS_PX` of extra travel, but only the
    // zone we are already in — a different zone still has to be entered on
    // the normal threshold, or the bands would overlap and the top edge would
    // swallow the corners.
    let depth = |zone: SnapZone| {
        if current == Some(zone) { SNAP_EDGE_PX + SNAP_HYSTERESIS_PX } else { SNAP_EDGE_PX }
    };
    if y <= top + depth(SnapZone::Maximize) {
        Some(SnapZone::Maximize)
    } else if x <= left + depth(SnapZone::Left) {
        Some(SnapZone::Left)
    } else if x >= right - depth(SnapZone::Right) {
        Some(SnapZone::Right)
    } else {
        None
    }
}

impl CamelliaWm {
    /// The WM's own reaction to pointer motion over chrome: drive an active
    /// move/resize grab. Shared by the touch pump (which still sends
    /// `MessageInternal::PointerMove`) and by the G4 mouse path, so both input
    /// sources produce identical window behaviour.
    pub(crate) fn on_pointer_move(&mut self, x: f32, y: f32) -> Result<(), Error> {
        log::trace!("WM pointer move: ({x:.1}, {y:.1})");
        // A press on a managed window's title bar is a click until it travels:
        // once it does, A6's drag-off gesture runs and the move grab begins
        // here, against the *restored* rect. Deliberately not resampled -- this
        // is a threshold on the real pointer, and D7's prediction could trip it
        // a frame early on a press the user never moved.
        self.maybe_start_restore_drag(x, y)?;
        // A14: and the same threshold for a tiled window's title bar, which
        // arms a swap drag rather than a move.
        self.maybe_start_swap_drag(x, y)?;
        // Drive an in-progress move/resize grab.
        if self.pointer.grab.is_active() {
            if self.pointer.resample_cfg.enabled {
                // D7: do not apply this event's position. Mark the drag dirty
                // and let the frame build ask where the pointer will be at
                // presentation time. A burst of N events between two frames
                // therefore produces one model update, not N.
                self.pointer.drag_dirty = true;
            } else {
                self.apply_grab_motion(x, y)?;
            }
            self.queue_present();
        }
        Ok(())
    }

    /// If a title-bar press on a managed window has now travelled far enough
    /// to be a drag, restore the window under the cursor and start the move.
    ///
    /// Split out because it is the one place two A6 behaviours meet: "a click
    /// on a titlebar does nothing but focus" and "a drag restores a maximized
    /// window under the cursor". Before double-click existed the WM could
    /// afford to conflate them; it cannot now.
    fn maybe_start_restore_drag(&mut self, x: f32, y: f32) -> Result<(), Error> {
        let Some((id, px, py)) = self.pointer.pending_restore_drag.clone() else { return Ok(()) };
        let cfg = self.config.input.clicks();
        if !crate::render::clicks::is_drag(px, py, x as i32, y as i32, cfg) {
            return Ok(());
        }
        self.pointer.pending_restore_drag = None;
        // The press is now unambiguously a drag, so it cannot become a
        // double-click either.
        self.pointer.double_click.forget(&id);
        self.restore_under_cursor_for_drag(&id, x, y)?;
        let origin = self.model.floating_rect(&id).unwrap_or_else(Rect::zero);
        info!("Drag threshold crossed on managed {id}: restored, beginning move grab");
        self.pointer.grab = Grab::begin_move(id, origin, x as i32, y as i32);
        self.pointer.grab_button = Some(1);
        self.queue_present();
        Ok(())
    }

    /// A14: promote an armed tiled-titlebar press into a real swap drag, once
    /// the pointer has moved far enough that it cannot be a click.
    ///
    /// Sibling of [`Self::maybe_start_restore_drag`] — same predicate, same
    /// config, same `double_click.forget`. Written to look like one.
    fn maybe_start_swap_drag(&mut self, x: f32, y: f32) -> Result<(), Error> {
        let Some((id, px, py)) = self.pointer.pending_swap_drag.clone() else { return Ok(()) };
        let cfg = self.config.input.clicks();
        if !crate::render::clicks::is_drag(px, py, x as i32, y as i32, cfg) {
            return Ok(());
        }
        self.pointer.pending_swap_drag = None;
        // The press is now unambiguously a drag, so it cannot become a
        // double-click either.
        self.pointer.double_click.forget(&id);
        // Guard the window that vanished, or stopped being tiled, between the
        // press and the first motion.
        if !self.visuals.frames.contains_key(&id) || self.model.is_floating(&id) {
            return Ok(());
        }
        info!("A14: drag threshold crossed on tiled {id}: beginning swap drag");
        self.begin_swap_drag_on(&id, px, py)?;
        self.pointer.grab_button = Some(1);
        Ok(())
    }

    /// A14: begin a swap drag on the tiled window `id`, anchored at `(px, py)`.
    ///
    /// **Shared by both entry points on purpose.** An SSD window reaches this
    /// from `ChromeHit::TitleBar` via the drag threshold; a client-decorated one
    /// reaches it from `WindowSelf.StartMove`, because its headerbar is the
    /// *client's* pixels and its drag never touches WM chrome at all. C6c's
    /// lesson, restated: when a request path and a UI path drive the same verb,
    /// the request path must call the UI path's function rather than repeat its
    /// body.
    fn begin_swap_drag_on(&mut self, id: &TileId, px: i32, py: i32) -> Result<(), Error> {
        // §2.5: a carried window must draw above everything it can pass over,
        // and nothing it cannot. `raise_ceiling` names the **last app-band**
        // window, so D2e's relative `raise_over` lifts it clear of every window
        // while leaving a Top/Overlay shell surface above it.
        //
        // One layout here, at the start, to apply the reorder; the drag itself
        // then runs layout-free (§4).
        let root = self.root_rect();
        let placements = self.model.arrange(root);
        if let Some(over) = crate::render::swap_drag::raise_ceiling(&placements, id) {
            self.motion.swap_raise = Some((id.clone(), over));
            self.layout_tiles()?;
        }
        self.pointer.grab = Grab::begin_swap_drag(id.clone(), px, py);
        self.queue_present();
        Ok(())
    }

    /// A14: the cells a swap drag may be dropped on, this workspace's tiled
    /// windows.
    fn swap_drop_cells(&self) -> Vec<crate::render::swap_drag::DropCell> {
        crate::render::swap_drag::drop_cells(&self.model.windows_for_hit())
    }

    /// A14: apply one pointer position to a live swap drag.
    ///
    /// Transform-only and model-free: the window's frame is displaced, the drop
    /// preview follows the pointer's cell, and **no layout runs**. That is the
    /// design's performance claim (§4) and the reason a swap drag is cheaper
    /// than a floating move drag, which does lay out every frame.
    fn apply_swap_drag(&mut self, id: &TileId, x: f32, y: f32) -> Result<(), Error> {
        let Some(offset) = self.pointer.grab.swap_drag_offset(x as i32, y as i32) else {
            return Ok(());
        };
        if let Some(frame) = self.visuals.frames.get_mut(id) {
            let _ = frame.set_drag_offset(&self.flatland, offset.0, offset.1);
        }
        let cells = self.swap_drop_cells();
        let target = crate::render::swap_drag::drop_target(&cells, id, x as i32, y as i32);
        let preview =
            target.as_ref().and_then(|t| cells.iter().find(|c| &c.id == t)).map(|c| c.rect);
        if self.visuals.chrome_layer.snap_preview != preview {
            self.visuals.chrome_layer.snap_preview = preview;
            // B33: two Flatland calls, and only on a change, never per frame.
            self.visuals.chrome_layer.apply(&self.flatland)?;
        }
        Ok(())
    }

    /// A14: end a swap drag — swap with the target cell if there is one, and
    /// animate the dragged window from **where the user let go** either way.
    ///
    /// One path, two outcomes: with no target the window's `after` is its own
    /// cell, so the "return" is the swap case with an empty swap rather than a
    /// second code path.
    fn finish_swap_drag(&mut self, id: &TileId, x: f32, y: f32) -> Result<(), Error> {
        let offset = self.visuals.frames.get(id).map(|f| f.drag_offset()).unwrap_or((0.0, 0.0));
        let cells = self.swap_drop_cells();
        let target = crate::render::swap_drag::drop_target(&cells, id, x as i32, y as i32);

        self.visuals.chrome_layer.snap_preview = None;

        // Where the window visually is right now: what the transition must
        // resume from, so it does not jump on the frame the drag ends.
        let mut before = self.motion.laid_out_rects.clone();
        if let Some(cell) = before.get(id).copied() {
            before.insert(id.clone(), crate::render::swap_drag::visual_rect(cell, offset));
        }

        if let Some(t) = &target {
            info!("A14: dropping {id} onto {t}");
            self.model.swap(id, t);
            self.motion.swap_raise = Some((id.clone(), t.clone()));
        } else {
            info!("A14: {id} released with no target; returning to its cell");
        }

        // Hand the displacement from the drag channel to the animation's, in
        // this frame and before anything presents: `geometry_entry`'s offset is
        // exactly what is being cleared here, so the window does not move.
        if let Some(frame) = self.visuals.frames.get_mut(id) {
            let _ = frame.set_drag_offset(&self.flatland, 0.0, 0.0);
        }
        let prepared = self.prepare_layout_change(&before);
        self.layout_tiles()?;
        for (pid, steps) in prepared {
            self.start_prepared_steps(&pid, steps);
        }
        self.queue_present();
        Ok(())
    }

    /// Apply one pointer position to the active grab: the snap preview, the
    /// grab's own rect update, and the resulting layout.
    ///
    /// Deliberately does **not** present — the caller decides, because D7's
    /// frame-build path is already inside a present.
    pub(crate) fn apply_grab_motion(&mut self, x: f32, y: f32) -> Result<(), Error> {
        // A14: a swap drag moves a frame, not a rect, so it takes neither the
        // snap preview nor the layout below.
        if let Grab::SwapDrag { id, .. } = &self.pointer.grab {
            let id = id.clone();
            return self.apply_swap_drag(&id, x, y);
        }
        // A6 drag-to-edge snap: while *moving* a floating window, preview the
        // snap target when the pointer nears an edge.
        if matches!(self.pointer.grab, Grab::Move { .. }) {
            let zone = self.detect_snap_zone(x, y);
            if zone != self.pointer.pending_snap {
                self.pointer.pending_snap = zone;
                self.visuals.chrome_layer.snap_preview = zone.map(|z| self.snap_zone_rect(z));
            }
        }
        self.pointer.grab.update(x as i32, y as i32, &mut self.model);
        self.layout_tiles()
    }

    /// The WM's own reaction to a button transition over chrome: close, focus,
    /// and the move/resize grab state machine. Shared by the touch pump and the
    /// G4 mouse path.
    pub(crate) fn on_pointer_button(
        &mut self,
        button: u8,
        pressed: bool,
        x: f32,
        y: f32,
    ) -> Result<(), Error> {
        info!("WM PointerButton button={button} pressed={pressed} at ({x:.1}, {y:.1})");
        // Fuchsia mouse buttons are 1-indexed (1 = primary); the
        // touch pump also reports the finger as button 1.
        //
        // C6a: a release is judged against the button that *started* the grab,
        // not against button 1. Before C6a every grab began on the primary
        // button and the two were the same question; `Mod`+right-drag resize
        // makes them different, and a grab whose ending button is filtered out
        // here would never end — the window would follow the pointer forever.
        if !pressed && self.pointer.grab_button == Some(button) {
            // fall through to the release handling below
        } else if button != 1 {
            return Ok(());
        }
        if !pressed {
            // A press that never travelled is a click, not a drag: drop the
            // deferred restore (A6) and the deferred swap drag (A14) rather
            // than performing either of them late.
            self.pointer.pending_restore_drag = None;
            self.pointer.pending_swap_drag = None;
            // A14: a swap drag ends on its own terms -- it has no rect to
            // commit and no state to save, and its release *is* the model
            // change. Handled before the shared path below, which is written
            // around a floating window's rect.
            if let Grab::SwapDrag { id, .. } = &self.pointer.grab {
                let id = id.clone();
                self.pointer.drag_dirty = false;
                self.pointer.grab.end();
                self.pointer.grab_button = None;
                self.finish_swap_drag(&id, x, y)?;
                self.reclassify_hover(x, y);
                self.update_cursor();
                return Ok(());
            }
            // Release: end any active grab and commit.
            if self.pointer.grab.is_active() {
                // D7: a release is an exact anchor, never resampled -- the
                // window must land where the button actually came up, not
                // where the resampler predicted it would be. Any deferred
                // motion is superseded by this application.
                self.pointer.drag_dirty = false;
                self.apply_grab_motion(x, y)?;
                let target = self.pointer.grab.target().cloned();
                // A6: a pending drag-to-edge snap commits its state
                // instead of the dragged rect.
                let zone = self.pointer.pending_snap.take();
                self.visuals.chrome_layer.snap_preview = None;
                self.pointer.grab.end();
                self.pointer.grab_button = None;
                if let (Some(id), Some(zone)) = (target.clone(), zone) {
                    info!("Committing drag snap {:?} on {id}", zone);
                    self.apply_snap_zone(&id, zone);
                }
                self.layout_tiles()?;
                self.queue_present();
                if let Some(target_id) = target {
                    info!("Ending grab on {:?}", target_id);
                    self.save_window_state(&target_id);
                }
                // The hover target is *synthesized* from the grab while one is
                // running (C7: `Grab::Resize` pins it to `RingEdge`), so ending
                // the grab leaves a target that describes a gesture that is
                // over. Re-classify at the release position **before** asking
                // for the shape, or the cursor keeps whatever the grab implied.
                //
                // This is why the release-time refresh added for the move case
                // looked like a fix and was not: `Grab::Move` pins to `Title`,
                // and `Title` happens to map to the plain arrow, so the stale
                // target gave the right answer by luck. `Grab::Resize` pins to
                // an edge, which maps to a resize arrow, and the luck ran out.
                self.reclassify_hover(x, y);
                self.update_cursor();
            }
            return Ok(());
        }
        // D7: a press is the other exact anchor. `Grab::begin_*` below takes
        // the raw position; clearing the deferred-motion flag makes sure no
        // stale pre-grab sample is applied on the first frame of the drag.
        self.pointer.drag_dirty = false;
        match self.hit_chrome(x, y) {
            Some(crate::ChromeHit::Control(id, control)) => {
                // C2: the three libcosmic window controls. Each reuses the verb
                // the keyboard and `camellia.window` already drive, so a click
                // and `Mod+Q` / `Mod+Down` / `Mod+Up` cannot diverge.
                use crate::render::control_icons::WindowControl;
                info!("{control:?} control clicked for {id}");
                let result = match control {
                    WindowControl::Close => self.dismiss_tile_by_id(&id),
                    WindowControl::Minimize => self.minimize_tile(&id),
                    WindowControl::Maximize => self.maximize_tile(&id),
                };
                if let Err(e) = result {
                    error!("{control:?} control failed for {id}: {e}");
                }
            }
            Some(crate::ChromeHit::TitleBar(id)) => {
                // Focus (and raise, for floating) on press.
                self.focus_tile_by_id(&id);

                // Double-click toggles maximize, through the same verb the C2
                // control and `Mod+Up` drive. This covers a WM titlebar *and* a
                // CSD window's drag band, because both classify as `Title`.
                let now = zx::MonotonicInstant::get().into_nanos();
                let cfg = self.config.input.clicks();
                if self.pointer.double_click.press(&id, now, x as i32, y as i32, cfg) {
                    info!("Title bar double-clicked on {id}: toggling maximize");
                    self.pointer.pending_restore_drag = None;
                    return self.maximize_tile(&id);
                }

                // A floating window's title bar starts a move grab.
                if self.model.is_floating(&id) {
                    if self.model.state_of(&id).is_managed() && !self.model.is_minimized(&id) {
                        // A6: dragging a managed (maximized/snapped/fullscreen)
                        // window off its anchor restores it under the cursor
                        // (the Win11 gesture) -- but **deferred to the first
                        // real motion**. Doing it on the press, as this path
                        // used to, meant a bare click on a maximized titlebar
                        // restored the window, so the second half of a
                        // double-click had nothing left to restore. No grab
                        // starts yet either: the window's rect is about to
                        // change, and a grab against the old one would make it
                        // jump on the first motion.
                        self.pointer.pending_restore_drag = Some((id.clone(), x as i32, y as i32));
                        info!("Press on managed {id}: restore deferred until this becomes a drag");
                    } else {
                        let origin = self.model.floating_rect(&id).unwrap_or_else(Rect::zero);
                        info!("Begin move grab on floating {id}");
                        self.pointer.grab = Grab::begin_move(id, origin, x as i32, y as i32);
                        self.pointer.grab_button = Some(button);
                    }
                } else {
                    // A14: a tiled window's title bar arms a swap drag, which
                    // becomes real only once the pointer clears the drag
                    // threshold -- so a plain click still just focuses and a
                    // double-click still reaches maximize above.
                    self.pointer.pending_swap_drag = Some((id.clone(), x as i32, y as i32));
                    info!("Press on tiled {id}: swap drag armed");
                }
            }
            Some(crate::ChromeHit::ResizeEdge(id, edge)) => {
                self.focus_tile_by_id(&id);
                if let Some(start) = self.model.floating_rect(&id) {
                    info!("Begin resize grab on floating {id} edge={edge:?}");
                    self.pointer.grab = Grab::begin_resize(id, edge, start, x as i32, y as i32);
                    self.pointer.grab_button = Some(button);
                }
            }
            None => {
                info!("WM PointerButton at ({x:.1}, {y:.1}) hit no chrome region");
            }
        }
        Ok(())
    }

    /// G4 — the single entry point for the mouse stream.
    ///
    /// With the interposer engaged this runs for **every** mouse sample, not
    /// just the ones over chrome, and does four things in a fixed order:
    ///
    /// 1. moves the WM-composited cursor (always — the cursor must track the
    ///    pointer even over a client's own pixels, which is the whole reason
    ///    the cursor moved into the WM);
    /// 2. updates C7's hover tracker and, on a transition, the cursor shape and
    ///    the affordance highlight;
    /// 3. asks [`crate::render::injection::Router`] whether this sample is the
    ///    WM's or a client's, honouring the press-drag latch;
    /// 4. either drives the WM's own chrome logic, or raises the target window
    ///    and re-injects the sample into it.
    ///
    /// Step 4's raise is what makes body-click-to-raise **universal** (A7): it
    /// happens in the WM, before the app ever sees the click, so it works for
    /// clients that never call `ActivateSelf` and can never arrive late.
    pub(crate) async fn handle_mouse_sample(
        &mut self,
        sample: crate::pointer::MouseSample,
    ) -> Result<(), Error> {
        use crate::render::injection::Route;

        let (x, y) = (sample.x, sample.y);
        let (xi, yi) = (x as i32, y as i32);

        // D7: every sample joins the history, whether or not a grab is
        // running -- an O(1), allocation-free push, so this is cheaper than
        // the per-event model update it replaces.
        self.pointer.pointer_ring.push(crate::render::resample::PointerSample::new(
            sample.timestamp,
            x,
            y,
        ));

        // 1. Cursor. Visibility is immediate -- a hidden cursor that moves is
        //    worse than an unresampled one -- but the *position* is deferred to
        //    the frame build, where G4a asks the resampler where the pointer
        //    will be when this frame is displayed. With resampling off the old
        //    per-event translation stands, so D7's A/B still works.
        let mut cursor_dirty = false;
        let resampling = self.pointer.resample_cfg.enabled;
        // G4b: any motion, button or scroll brings back a cursor hidden by
        // typing. Visibility itself is decided with the shape, in
        // `update_cursor`, once this sample has been classified and routed.
        let moved = self.pointer.last_mouse_sample.is_none_or(|p| {
            p.x != sample.x || p.y != sample.y || p.pressed_mask != sample.pressed_mask
        }) || sample.scroll_v.is_some()
            || sample.scroll_h.is_some()
            || sample.scroll_v_physical_pixel.is_some()
            || sample.scroll_h_physical_pixel.is_some();
        if moved {
            self.pointer.hidden_by_typing = false;
        }
        if let Some(cursor) = self.pointer.cursor.as_mut() {
            if !resampling {
                cursor.set_position(&self.flatland, xi, yi)?;
            }
            cursor_dirty = true;
        }
        if resampling && cursor_dirty {
            self.pointer.cursor_motion_pending = true;
        }

        // S6d: a drag has the pointer: no hover, no routing to a client.
        // The router still sees the sample, so its latch (the window
        // manager's since `StartDrag`) ends with the release.
        if self.dnd.drag.is_some() {
            // E3: a hidden dock still reveals at its edge, so files can be
            // dropped on it.
            self.observe_autohide_pointer(xi, yi);
            self.pointer.mouse_buttons = sample.pressed_mask;
            self.pointer.last_mouse_sample = Some(sample);
            let _ = self
                .pointer
                .router
                .route(&crate::render::hover::HoverTarget::Desktop, sample.pressed_mask);
            self.drag_pointer(x, y, sample.pressed_mask)?;
            // G4b: the drag's cursor: copy, move or no-drop.
            self.update_cursor();
            if cursor_dirty {
                self.queue_present();
            }
            return Ok(());
        }

        // E3: the dock's auto-hide watches every sample, before routing --
        // a hidden surface has no rect to route to, and the edge press is
        // what brings it back.
        self.observe_autohide_pointer(xi, yi);

        // 2. Hover -> shape (+ the C5-pending highlight ops).
        let windows = self.hit_windows();
        let metrics = self.chrome.metrics();
        if let Some(delta) =
            self.pointer.hover.update(&windows, metrics, &self.pointer.grab, xi, yi)
        {
            // C8: C7's highlight stream, consumed. Each op is one `SetOpacity`
            // on a chip that already sits where the button is; a window
            // without chips (client-decorated) or a control the strip has shed
            // simply has nothing to light.
            for op in crate::render::hover::highlight_ops(&delta) {
                let crate::render::hover::HighlightOp::SetControlGlow { id, control, on } = op;
                if let Some(chips) = self.visuals.chips.get_mut(&id) {
                    match chips.set_lit(&self.flatland, control, on) {
                        Ok(true) => {
                            if on {
                                self.metrics.control_highlights_total += 1;
                            }
                            self.queue_present();
                        }
                        Ok(false) => {}
                        Err(e) => warn!("C8: lighting {control:?} on {id}: {e}"),
                    }
                }
            }
            self.metrics.chips_lit = self.visuals.chips.values().map(|c| c.lit_count()).sum();
        }

        // 3. Route. Note the hover target is read *after* the tracker update so
        //    the latch and the highlight agree on one truth.
        let target = self.pointer.hover.current().clone();
        // T2: the position itself is published by the dispatcher once this
        // handler has finished, not here half-way through it.
        self.inspect.set_hover(&target);

        // C6a: the modifier-drag floor. The button edges are needed *before*
        // routing, because a modifier-held press over a client body must never
        // reach that client (design decision 3) — which is what makes the
        // gesture safe over a button: the button is never pressed.
        let newly_pressed = sample.pressed_mask & !self.pointer.mouse_buttons;
        let newly_released = self.pointer.mouse_buttons & !sample.pressed_mask;
        // A13: reaching for the mouse ends a `Mod+Tab` cycle. Pressed, not
        // moved -- a cursor crossing a window is not a decision, and hover
        // does not change focus in Camellia.
        if newly_pressed != 0 {
            self.end_cycle(/*commit=*/ true);
            // E4: a press outside a shown toggleable surface dismisses it.
            self.dismiss_toggled_on_press(&target)?;
            // E6: a press on an on-demand surface takes the keyboard for
            // it; a press anywhere else gives it back.
            self.shell_keyboard_on_press(&target);
        }
        self.pointer.mouse_buttons = sample.pressed_mask;
        self.pointer.last_mouse_sample = Some(sample);
        let mod_drag = if newly_pressed != 0 && !self.pointer.grab.is_active() {
            // The pressed mask uses bit N for button N (bit 0 is unused), which
            // is what the button pump below has always assumed -- so the bit
            // index *is* the button number, with no adjustment. C6a shipped a
            // `+ 1` here and the gesture silently did nothing: a left press
            // arrived as button 2, which is bound to neither verb.
            let button = newly_pressed.trailing_zeros() as u8;
            crate::grabs::mod_drag_intent(
                &target,
                button,
                self.kbd.mod_pressed || self.pointer.grab_armed,
                self.config.input.mod_drag(),
            )
            .map(|(id, intent)| (id, intent, button))
        } else {
            None
        };
        if (self.kbd.mod_pressed || self.pointer.grab_armed)
            && newly_pressed != 0
            && mod_drag.is_none()
        {
            // Not an error -- chrome and unbound buttons land here by design --
            // but it is the one line that separates "the modifier never reached
            // the window manager" from "the button is not the one bound", which
            // is exactly the question a failed hand test leaves open.
            info!(
                "C6a: modifier-held press button={} over {:?} started no drag",
                newly_pressed.trailing_zeros(),
                target
            );
        }

        // S3.3: modality. A press on a window with a dialog open never reaches
        // that window -- not its body, not its chrome -- and focuses the dialog
        // instead (`focus_and_raise` lands on the top of the chain).
        let modal = if newly_pressed != 0 && !self.pointer.grab.is_active() && mod_drag.is_none() {
            target.tile().filter(|t| self.model.transient_child(t).is_some()).cloned()
        } else {
            None
        };
        // A modifier-held press is routed as though it landed on the desktop:
        // the latch goes to the WM for the whole drag, and any child holding an
        // open stream is closed out cleanly rather than left mid-hover. A
        // blocked press likewise, so its release and drag go nowhere either.
        let desktop = crate::render::hover::HoverTarget::Desktop;
        let route_target = if mod_drag.is_some() || modal.is_some() { &desktop } else { &target };
        let routing = self.pointer.router.route(route_target, sample.pressed_mask);

        // G4a: a button transition is an exact anchor, exactly as it is for
        // D7's grab. The cursor must be drawn where the click actually landed,
        // never where the resampler predicted it would.
        if (newly_pressed | newly_released) != 0 {
            self.pointer.cursor_motion_pending = false;
            if let Some(cursor) = self.pointer.cursor.as_mut() {
                cursor.set_position(&self.flatland, xi, yi)?;
            }
        }

        // A8 phase 3 SS3.2: dismissal is arithmetic, not a grab. G4 made the
        // window manager the pointer authority, so "is this press outside the
        // chain" is one comparison against a hit test already being done --
        // no client cooperation, no serial, no Wayland-style exclusive grab.
        //
        // Before the routing below, so the press that dismisses a menu still
        // reaches whatever is under it: dismissing is not consuming.
        if newly_pressed != 0 {
            self.dismiss_popups_for_press(&target)?;
        }

        if let Some((id, intent, button)) = mod_drag {
            // A latched grab mode is spent by the press it arms, so the user
            // is never left in a mode they have to remember to leave. Holding
            // the modifier, by contrast, arms every press until released.
            self.disarm_grab_mode();
            self.begin_mod_drag(&id, intent, button, x, y)?;
        }

        if let Some(blocked) = &modal {
            info!("S3.3: press on {blocked}, which has a dialog open; focusing the dialog");
            self.metrics.modal_presses_total += 1;
            let blocked = blocked.clone();
            self.focus_and_raise(&blocked)?;
        }

        match routing.route {
            Route::Wm => {
                self.on_pointer_move(x, y)?;
                // S3.3: the blocked press is the WM's and does nothing else.
                let mut bits = if modal.is_some() { 0 } else { newly_pressed };
                while bits != 0 {
                    let button = bits.trailing_zeros() as u8;
                    self.on_pointer_button(button, true, x, y)?;
                    bits &= bits - 1;
                }
                let mut bits = newly_released;
                while bits != 0 {
                    let button = bits.trailing_zeros() as u8;
                    self.on_pointer_button(button, false, x, y)?;
                    bits &= bits - 1;
                }
            }
            Route::Child(ref id) => {
                if routing.raise {
                    info!("G4: body click raises {id}");
                    let id = id.clone();
                    self.focus_and_raise(&id)?;
                }
            }
        }

        // 4b. Hand the client its events. Done last so a raise has already
        //     restacked the scene before the click lands in the app.
        if !routing.actions.is_empty() {
            let refs = self.injection_view_refs();
            let wm_view_ref = fuchsia_scenic::duplicate_view_ref(&self.wm_view_ref)?;
            let lookup = |id: &TileId| {
                refs.get(id).and_then(|vr| fuchsia_scenic::duplicate_view_ref(vr).ok())
            };
            let failed = self
                .pointer
                .interposer
                .apply(&routing.actions, &sample, &wm_view_ref, &lookup)
                .await;
            // G4: a device that died takes its *stream* with it. Forget the
            // router's record of it too, or the next sample sends `Change` into
            // a freshly registered device that has never seen an `Add` -- a
            // malformed stream Scenic will not deliver, and the window would
            // stay pointer-dead for as long as the pointer stayed inside it.
            for id in failed {
                let _ = self.pointer.router.forget(&id);
            }
        }

        // G4c: the client has something to handle.
        if newly_pressed != 0
            && let Route::Child(id) = &routing.route
            && let Some(koid) = self.koid_of_tile(id)
        {
            self.ping(koid);
        }

        // G4b: the cursor for what this sample landed on, now that the hover
        // target and the press latch both reflect it.
        self.update_cursor();
        if cursor_dirty {
            self.queue_present();
        }
        Ok(())
    }

    /// The **floor**: a modifier-held drag anywhere inside a window's body
    /// (C6a §3). No protocol and no client cooperation, so a foreign
    /// application, one that never implements `on_drag`, and one whose
    /// headerbar is wall-to-wall widgets are all still movable.
    ///
    /// The press never reached the client — the router sent it to the WM — so
    /// there is nothing to cancel here. That is the difference between this
    /// path and [`Self::handle_start_grab`], which takes a press over
    /// mid-interaction.
    fn begin_mod_drag(
        &mut self,
        id: &TileId,
        intent: crate::grabs::DragIntent,
        button: u8,
        x: f32,
        y: f32,
    ) -> Result<(), Error> {
        // A6's model makes moving a tiled window a swap, not a free drag, and
        // that is a layout feature rather than an input one (C6a §9). Focus it
        // anyway: the press was consumed, so doing nothing at all would make
        // the modifier feel broken rather than inapplicable.
        if !self.model.is_floating(id) {
            self.focus_tile_by_id(id);
            self.layout_tiles()?;
            info!("C6a: Mod+drag on tiled {id} focuses only (tiled drag is a swap; not wired)");
            return Ok(());
        }
        self.focus_tile_by_id(id);
        if matches!(intent, crate::grabs::DragIntent::Move) {
            self.restore_under_cursor_for_drag(id, x, y)?;
        }
        let edge = match intent {
            crate::grabs::DragIntent::Move => None,
            // The corner is chosen by which quadrant of the window the press
            // landed in, so a resize can start from the middle of a window
            // rather than only from a 10 px band (C6a decision 2).
            crate::grabs::DragIntent::Resize => Some(crate::grabs::quadrant_edge(
                self.model.floating_rect(id).unwrap_or_else(Rect::zero),
                x as i32,
                y as i32,
            )),
        };
        self.start_grab_on(id, edge, x, y);
        self.pointer.grab_button = Some(button);
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    /// C6b: latch the grab gesture, or clear it if it is already latched.
    /// Bound to `Mod+G`.
    pub(crate) fn arm_grab_mode(&mut self) {
        self.pointer.grab_armed = !self.pointer.grab_armed;
        // G4b: the open hand is the mode's only sign; typing must not hide it.
        if self.pointer.grab_armed {
            self.pointer.hidden_by_typing = false;
        }
        if self.pointer.grab_armed {
            info!(
                "C6b: grab mode armed -- drag a window body to move it, \
                 {}-drag to resize from that quadrant (Esc or Mod+G to cancel)",
                match self.config.input.mod_resize_button {
                    1 => "primary".to_string(),
                    2 => "secondary".to_string(),
                    n => format!("button-{n}"),
                }
            );
        } else {
            info!("C6b: grab mode cancelled");
        }
        // The cursor advertises the mode over a window body, so it has to be
        // recomputed now rather than on the next pointer motion -- a mode the
        // user cannot see is one they will forget they armed.
        self.update_cursor();
    }

    /// C6b: clear the latch, if set. Called by the press that consumes it and
    /// by `Escape`.
    pub(crate) fn disarm_grab_mode(&mut self) {
        if self.pointer.grab_armed {
            self.pointer.grab_armed = false;
            self.update_cursor();
        }
    }

    /// Re-run C7's hit classification at `(x, y)` against the *current* grab
    /// state. Used when something other than pointer motion invalidates the
    /// tracker's idea of what is under the pointer — today, a grab ending.
    pub(crate) fn reclassify_hover(&mut self, x: f32, y: f32) {
        let windows = self.hit_windows();
        let metrics = self.chrome.metrics();
        let _ =
            self.pointer.hover.update(&windows, metrics, &self.pointer.grab, x as i32, y as i32);
    }

    /// G4b: decide the cursor (`hover::cursor_for`, the one table) from what
    /// the pointer is over, the grab, a drag, the request of the view under
    /// the pointer and typing, and apply it: shape, visibility, and the
    /// spinner's frame clock. Called after every mouse sample and whenever any
    /// of those inputs changes off the pointer path (a `SetCursor`, a key, a
    /// grab ending, `Mod+G`). Failures are logged: a cursor op failing must
    /// not take input down with it.
    pub(crate) fn update_cursor(&mut self) {
        use crate::render::hover::{CursorInputs, DragCursor, cursor_for};
        let drag = self
            .dnd
            .drag
            .as_ref()
            .map(|d| DragCursor { accepted: d.core.accepted(), copy: d.core.accepted_as_copy() });
        let out = cursor_for(&CursorInputs {
            target: self.pointer.hover.current(),
            grab: &self.pointer.grab,
            grab_armed: self.pointer.grab_armed,
            drag,
            app: self.app_cursor_under_pointer(),
            latched_to_app: self.pointer.router.latched_tile().is_some(),
            hidden_by_typing: self.pointer.hidden_by_typing,
        });
        self.pointer.cursor_source = out.source;
        // Never shown before the first mouse sample: a touch-only device has
        // no hover and no cursor (G4 §7.2).
        let visible = out.visible && self.pointer.last_mouse_sample.is_some();
        let Some(cursor) = self.pointer.cursor.as_mut() else { return };
        let changed = cursor.shape() != out.shape || cursor.is_visible() != visible;
        if let Err(e) = cursor
            .set_shape(&self.flatland, out.shape)
            .and_then(|()| cursor.set_visible(&self.flatland, visible))
        {
            warn!("G4b: applying the cursor {:?}: {e:?}", out.shape);
        }
        // The spinner's clock runs only while a spinner shows.
        let spinning = visible && out.shape.frames() > 1;
        match (spinning, self.pointer.spinner_since_ns) {
            (true, None) => {
                self.pointer.spinner_since_ns = Some(zx::MonotonicInstant::get().into_nanos());
            }
            (false, Some(_)) => self.pointer.spinner_since_ns = None,
            _ => {}
        }
        self.inspect.set_cursor(
            out.shape.name(),
            visible,
            out.source.name(),
            self.pointer.hidden_by_typing,
        );
        if changed || spinning {
            self.queue_present();
        }
    }

    /// G4b: the cursor the application under the pointer asked for -- or,
    /// while a press it took is held, the application holding it. Inside a
    /// host (the panel), the hosted view under the pointer (an applet) speaks
    /// for its own rect, and the host for the rest.
    fn app_cursor_under_pointer(&self) -> Option<crate::render::hover::AppCursor> {
        let (id, app) = self.app_request_under_pointer()?;
        self.cursor_policy_of(&id).filter(app)
    }

    /// G4b: the surface whose cursor policy covers `id` -- a shell surface's
    /// own, and for a popup the policy of what it hangs off (an applet's menu
    /// is the panel's), so a menu opened from a bar behaves like the bar.
    /// Windows honour everything.
    fn cursor_policy_of(&self, id: &TileId) -> crate::render::hover::CursorPolicy {
        use crate::render::hover::CursorPolicy;
        let mut id = id.clone();
        // A chain is a few menus deep; bounded, so a cycle cannot hang input.
        for _ in 0..8 {
            if let Some(popup) = self.popups.surfaces.get(&id) {
                match self.resolve_parent(popup.anchor_koid) {
                    Some((parent, _)) => {
                        id = parent;
                        continue;
                    }
                    None => return CursorPolicy::App,
                }
            }
            return match self.shell_child_name_of(&id).and_then(|n| self.shell.surfaces.get(n)) {
                Some(surface) => surface.spec.cursor_policy(),
                None => CursorPolicy::App,
            };
        }
        CursorPolicy::App
    }

    /// The tile the pointer is over (or the one holding a latched press) and
    /// the cursor requested there, before any policy.
    fn app_request_under_pointer(
        &self,
    ) -> Option<(TileId, Option<crate::render::hover::AppCursor>)> {
        use crate::render::hover::HoverTarget;
        let id = match self.pointer.router.latched_tile() {
            Some(id) => id,
            None => match self.pointer.hover.current() {
                HoverTarget::Body(id) => id,
                _ => return None,
            },
        }
        .clone();
        let id = &id;
        if let Some(sample) = self.pointer.last_mouse_sample {
            if let Some((ox, oy)) = self.surface_origin(id) {
                let (x, y) = (sample.x as i32 - ox, sample.y as i32 - oy);
                // Over an applet, only the applet's request counts: one that
                // asked for nothing gets the arrow, never its host's cursor.
                if let Some(koid) = self.popups.hosted.hosted_at(id, x, y) {
                    return Some((id.clone(), self.views.cursor(koid)));
                }
            }
        }
        let koid = self.view_koid_of_target(id);
        // G4c: whatever a window asked for, it cannot be used now.
        if koid.is_some_and(|k| !self.lifecycle.pings.is_responding(k)) {
            use crate::render::hover::{AppCursor, CursorShape};
            return Some((id.clone(), Some(AppCursor::Shape(CursorShape::Wait))));
        }
        Some((id.clone(), koid.and_then(|koid| self.views.cursor(koid))))
    }

    /// G4c: ask the window `koid`, which was just sent input, whether it is
    /// there -- unless its client never takes the question, or one is open.
    pub(crate) fn ping(&mut self, koid: u64) {
        let asked_at_ns = zx::MonotonicInstant::get().into_nanos();
        let Some(question) = self.lifecycle.pings.ask(koid, asked_at_ns) else { return };
        if question.send().is_err() {
            return;
        }
        self.metrics.pings_total += 1;
        let sender = self.internal_sender.clone();
        crate::scope::jobs().spawn_local(async move {
            let wait = fuchsia_async::MonotonicDuration::from_millis(
                crate::render::responsive::ANSWER_WITHIN_MS,
            );
            fuchsia_async::Timer::new(wait).await;
            let expired = MessageInternal::PingExpired { view_ref_koid: koid, asked_at_ns };
            let _ = sender.unbounded_send(expired);
        });
    }

    /// The `ViewRef` koid of any surface the pointer can be over: a window, a
    /// shell surface or a popup.
    pub(crate) fn view_koid_of_target(&self, id: &TileId) -> Option<u64> {
        if let Some(koid) = self.koid_of_tile(id) {
            return Some(koid);
        }
        let koid = match self.popups.surfaces.get(id) {
            Some(p) => p.view_ref.as_ref()?.reference.as_handle_ref().koid().ok()?,
            None => self.shell_view_ref(id)?.reference.as_handle_ref().koid().ok()?,
        };
        Some(koid.raw_koid())
    }

    /// G4b: `WindowSelf.SetCursor`. Recorded on the view's registry record
    /// whether or not it has resolved yet, and applied at once if the pointer
    /// is over it.
    pub(crate) fn handle_set_cursor(&mut self, koid: u64, cursor: crate::render::hover::AppCursor) {
        if !self.views.set_cursor(koid, cursor) {
            log::debug!("G4b: SetCursor for unknown koid {koid} dropped (parking is full)");
            return;
        }
        self.update_cursor();
    }

    /// G4b: a key reached an application. Hide the cursor until the pointer
    /// moves, if the setting is on.
    pub(crate) fn hide_cursor_for_typing(&mut self) {
        if !self.config.input.hide_pointer_while_typing
            || self.pointer.hidden_by_typing
            || self.pointer.grab.is_active()
            || self.dnd.drag.is_some()
        {
            return;
        }
        self.pointer.hidden_by_typing = true;
        self.update_cursor();
    }

    /// A6's Win11 gesture: dragging a maximized or snapped window off its
    /// anchor restores it to its Normal size under the cursor.
    ///
    /// Shared by all three ways a move can start — the title bar, C6a's
    /// modifier drag, and `WindowSelf.StartMove` — because a client-decorated
    /// window has *only* the third, and QA found it stuck: a maximized
    /// libcosmic window dragged by its headerbar stayed maximized while an SSD
    /// window beside it restored. Without the restore a move drags a
    /// full-screen rect around, which is the one behaviour every other window
    /// manager agrees is wrong.
    fn restore_under_cursor_for_drag(&mut self, id: &TileId, x: f32, y: f32) -> Result<(), Error> {
        if !self.model.state_of(id).is_managed() || self.model.is_minimized(id) {
            return Ok(());
        }
        let (work, disp) = (self.root_rect(), self.display_rect());
        self.model.restore(id, work, disp);
        if let Some(rr) = self.model.floating_rect(id) {
            let nx = x as i32 - rr.w as i32 / 2;
            let ny = y as i32 - self.chrome.title_bar_height as i32 / 2;
            self.model.set_floating_rect(id, Rect { x: nx, y: ny, w: rr.w, h: rr.h });
        }
        self.layout_tiles()
    }

    /// The **refinement**: `WindowSelf.StartMove` / `StartResize` (C6a §5.2).
    /// `edge` is `None` for a move.
    ///
    /// Validation is a question the window manager asks *itself* — is there a
    /// live press latched to this window right now? — which is why C6a needs no
    /// Wayland-style input serial (§6). The client sends no coordinates: the
    /// anchor is the WM's own pointer position, so there is nothing stale to
    /// correct and nothing to spoof.
    pub(crate) async fn handle_start_grab(
        &mut self,
        view_ref_koid: u64,
        edge: Option<crate::grabs::ResizeEdge>,
    ) -> Result<(), Error> {
        use crate::self_requests::{
            LatchState, RefuseReason, StartGrabDecision, decide_start_grab,
        };
        let verb = if edge.is_some() { "StartResize" } else { "StartMove" };
        let tile = self.tile_for_koid(view_ref_koid);
        let latch = match (self.pointer.router.latched_tile(), tile.as_ref()) {
            (None, _) => LatchState::None,
            (Some(latched), Some(id)) if latched == id => LatchState::ThisWindow,
            (Some(_), _) => LatchState::OtherWindow,
        };
        let floating = tile.as_ref().map(|id| self.model.is_floating(id)).unwrap_or(false);
        let decision = decide_start_grab(
            tile.is_some(),
            self.pointer.grab.is_active(),
            latch,
            floating,
            edge.is_none(),
        );
        let id = match (decision, tile) {
            (StartGrabDecision::Begin, Some(id)) => id,
            // A14: a tiled window's headerbar drag swaps rather than moves.
            // Taken here, before the floating machinery below, because none of
            // it applies: there is no rect to restore under the cursor and no
            // floating grab to begin.
            (StartGrabDecision::BeginSwapDrag, Some(id)) => {
                if let Some(action) = self.pointer.router.take_over() {
                    self.inject_now(&[action]).await;
                }
                let (x, y) = self.grab_anchor();
                info!("A14: {verb} for tiled {id} at ({x:.1}, {y:.1}) becomes a swap drag");
                self.focus_tile_by_id(&id);
                self.begin_swap_drag_on(&id, x as i32, y as i32)?;
                self.pointer.grab_button = Some(if self.pointer.mouse_buttons == 0 {
                    1
                } else {
                    self.pointer.mouse_buttons.trailing_zeros() as u8
                });
                self.update_cursor();
                return Ok(());
            }
            (StartGrabDecision::BeginSwapDrag, None) => return Ok(()),
            (StartGrabDecision::Refuse(reason), _) => {
                // Silent to the caller, per the one-way FIDL; logged here
                // because a refused drag is the first thing to look at when an
                // application reports that its headerbar does nothing.
                info!("C6a: {verb} for koid {view_ref_koid} refused ({reason:?})");
                let _: RefuseReason = reason;
                return Ok(());
            }
            (StartGrabDecision::Begin, None) => return Ok(()),
        };

        // §5.3, and the single most likely thing to get wrong in this task: the
        // client is *in the middle of its own drag*. CANCEL unwinds it. Without
        // this both the application and the window manager believe they are
        // dragging, and the application keeps tracking a pointer whose events
        // stop arriving.
        if let Some(action) = self.pointer.router.take_over() {
            self.inject_now(&[action]).await;
        }

        // The anchor is where the pointer will be at presentation time (D7),
        // not where the client thinks it is.
        let (x, y) = self.grab_anchor();
        info!("C6a: {verb} granted for {id} at ({x:.1}, {y:.1})");
        self.focus_tile_by_id(&id);
        if edge.is_none() {
            self.restore_under_cursor_for_drag(&id, x, y)?;
        }
        // A move keeps the pointer offset it already had, which
        // `Grab::begin_move` computes from this anchor, so the window does not
        // jump when the WM takes the drag over.
        self.start_grab_on(&id, edge, x, y);
        // The grab ends on the release of whichever button is holding it. The
        // client had the press, so that button is whatever the user is holding
        // now; the lowest set bit is the one that took the latch.
        self.pointer.grab_button = Some(if self.pointer.mouse_buttons == 0 {
            1
        } else {
            self.pointer.mouse_buttons.trailing_zeros() as u8
        });
        // G4b: the grab's cursor now, not on the next pointer sample.
        self.update_cursor();
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    /// Begin a move (`edge` is `None`) or resize grab on `id` at `(x, y)`.
    /// Shared by the modifier path and the `WindowSelf` verbs so the two
    /// cannot drift; both then run the existing A1 machinery, including D7's
    /// resampled motion and A6's drag-to-edge snap.
    fn start_grab_on(
        &mut self,
        id: &TileId,
        edge: Option<crate::grabs::ResizeEdge>,
        x: f32,
        y: f32,
    ) {
        let Some(rect) = self.model.floating_rect(id) else { return };
        self.pointer.drag_dirty = false;
        self.pointer.grab = match edge {
            Some(edge) => {
                info!("C6a: begin resize grab on {id} edge={edge:?}");
                Grab::begin_resize(id.clone(), edge, rect, x as i32, y as i32)
            }
            None => {
                info!("C6a: begin move grab on {id}");
                Grab::begin_move(id.clone(), rect, x as i32, y as i32)
            }
        };
    }

    /// Where the pointer is, for a grab that begins off the input path.
    /// D7's resampler is asked rather than the last raw sample, so a grab
    /// started mid-motion anchors on the same time base every other frame uses.
    fn grab_anchor(&self) -> (f32, f32) {
        match self.pointer.pointer_ring.newest() {
            Some(s) => (s.x, s.y),
            None => (0.0, 0.0),
        }
    }

    /// Inject `actions` using the most recent mouse sample. Used by paths that
    /// are not themselves handling a sample — C6a's CANCEL on hand-off.
    /// Every view the pointer interposer may need to target: the windows, and
    /// (E1) the live shell surfaces, which are injection targets exactly like a
    /// window body.
    pub(crate) fn injection_view_refs(&self) -> HashMap<TileId, ui_views::ViewRef> {
        let mut refs: HashMap<TileId, ui_views::ViewRef> = self
            .tiles
            .iter()
            .filter_map(|(id, t)| {
                let vr = t.view_ref.as_ref()?;
                Some((id.clone(), fuchsia_scenic::duplicate_view_ref(vr).ok()?))
            })
            .collect();
        for id in self.live_shell_ids() {
            if let Some(vr) = self.shell_view_ref(&id) {
                refs.insert(id, vr);
            }
        }
        // A8 phase 3: without this a popup's client receives **no** pointer
        // events at all -- G4's infinite hit region means a surface the router
        // has never heard of gets nothing rather than getting its own. A menu
        // nobody can click is E1's own design error wearing a different hat.
        for id in self.live_popup_ids() {
            if let Some(vr) = self.popup_view_ref(&id) {
                refs.insert(id, vr);
            }
        }
        refs
    }

    pub(crate) async fn inject_now(&mut self, actions: &[crate::render::injection::InjectAction]) {
        let Some(sample) = self.pointer.last_mouse_sample else { return };
        let refs = self.injection_view_refs();
        let Ok(wm_view_ref) = fuchsia_scenic::duplicate_view_ref(&self.wm_view_ref) else { return };
        let lookup =
            |id: &TileId| refs.get(id).and_then(|vr| fuchsia_scenic::duplicate_view_ref(vr).ok());
        let failed = self.pointer.interposer.apply(actions, &sample, &wm_view_ref, &lookup).await;
        for id in failed {
            let _ = self.pointer.router.forget(&id);
        }
    }

    /// The candidate drag-to-edge snap zone for a pointer at `(x, y)`, or
    /// `None` if the pointer is not near a snap edge. Top edge wins
    /// (maximize), then left/right.
    pub(crate) fn detect_snap_zone(&self, x: f32, y: f32) -> Option<SnapZone> {
        // Hysteresis is keyed on the live candidate, so a pointer resting on a
        // band boundary settles instead of flipping the (half-screen) snap
        // preview back and forth. See [`snap_zone_at`].
        snap_zone_at(self.root_rect(), x, y, self.pointer.pending_snap)
    }

    /// The rect a snap zone would place the focused window in (for the
    /// preview overlay and for the release commit).
    pub(crate) fn snap_zone_rect(&self, zone: SnapZone) -> Rect {
        let work = self.root_rect();
        match zone {
            SnapZone::Maximize => work,
            SnapZone::Left => crate::layout::states::snap_rect(
                work,
                SnapEdge::Left,
                crate::layout::SnapFraction::Half,
            ),
            SnapZone::Right => crate::layout::states::snap_rect(
                work,
                SnapEdge::Right,
                crate::layout::SnapFraction::Half,
            ),
        }
    }

    /// Apply a committed drag-to-edge snap on grab release.
    pub(crate) fn apply_snap_zone(&mut self, id: &TileId, zone: SnapZone) {
        let (work, disp) = (self.root_rect(), self.display_rect());
        match zone {
            SnapZone::Maximize => self.model.toggle_maximize(id, work, disp),
            SnapZone::Left => self.model.snap(id, SnapEdge::Left, work, disp),
            SnapZone::Right => self.model.snap(id, SnapEdge::Right, work, disp),
        }
    }
}
