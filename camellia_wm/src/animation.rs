// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Motion wiring: the D1 tween entry points and per-frame tick, D2's
//! transitions (start, completion, the hard cap), D2b/D2d/D3b's rescaling
//! geometry, D4's focus levels, and the D2c/D2e/D5 layout-change and
//! workspace-swipe preparers. The pure catalog these drive is
//! `render/transitions.rs` and `render/animate.rs`. Moved out of `wm.rs`
//! unchanged (A21 step 4).

use anyhow::Error;
use log::{info, warn};
use std::collections::HashMap;

use crate::layout::{Rect, TileId};
use crate::wm::*;

impl CamelliaWm {
    /// D1 — the source-facing entry point: animate one property of one
    /// window to `to`, starting from `from` if it is not already moving.
    ///
    /// Callers do not need to know whether a tween is already in flight: a
    /// second call retargets from the current animated value rather than
    /// restarting, so an interrupted transition never snaps.
    ///
    /// No consumer lands with D1 itself — the transitions that use it are
    /// D2/D4/D5 and C5's crossfade, per the design doc. It is wired and
    /// tested here so those tasks are a call site and nothing more.
    #[allow(dead_code)]
    pub(crate) fn animate_property(
        &mut self,
        tile: TileId,
        kind: crate::render::animate::PropertyKind,
        from: f32,
        to: f32,
        style: crate::render::animate::Style,
    ) {
        let at =
            crate::render::animate::Timestamp::from_nanos(zx::MonotonicInstant::get().into_nanos());
        let id = crate::render::animate::AnimId::new(tile, kind);
        self.motion.tweener.start(id, from, to, style, at);
        // An animation is a redraw source like any other input.
        self.queue_present();
    }

    /// D1: advance every live tween to `present_time_ns` and emit the
    /// resulting Flatland ops.
    ///
    /// Emission goes through the same no-op-guarded `chrome_tile` setters B5
    /// established, so a tween whose value has not moved a whole pixel costs
    /// no Flatland traffic. A frame that leaves work outstanding re-arms the
    /// present pipeline; the last frame of an animation does not, which is
    /// the whole of the "animations settle to 0 presents/s" guarantee.
    pub(crate) fn tick_animations(&mut self, present_time_ns: i64) -> Result<(), Error> {
        if self.motion.tweener.is_idle() {
            return Ok(());
        }
        fuchsia_trace::duration!("camellia", "animate_tick");
        let at = crate::render::animate::Timestamp::from_nanos(present_time_ns);
        // Take the scratch buffer so the tick can borrow `self` mutably for
        // emission; it is put back below, keeping the allocation across frames.
        let mut ticks = std::mem::take(&mut self.motion.anim_ticks);
        self.motion.tweener.tick(at, &mut ticks);
        for tick in ticks.iter() {
            if let Err(e) = self.emit_animated_property(tick) {
                warn!("D1: emitting {:?} failed: {e}", tick.id);
            }
        }
        // D2: a transition ends when **one** nominated property lands, not when
        // all of them do -- so a terminal side effect (a viewport release, a
        // park) runs once rather than once per property. Which property that is
        // belongs to the kind: D2's four animate opacity, D2b's geometry
        // change animates scale only, and asking the kind is what keeps a
        // transition that animates a different set from never completing at
        // all.
        let finished: Vec<TileId> = ticks
            .iter()
            .filter(|t| {
                t.done
                    && self
                        .motion
                        .transitions
                        .get(&t.id.tile)
                        .is_some_and(|active| active.signal == t.id.kind)
            })
            .map(|t| t.id.tile.clone())
            .collect();
        self.motion.anim_ticks = ticks;
        for tile in finished {
            if let Err(e) = self.complete_transition(&tile) {
                warn!("D2: completing transition on {tile} failed: {e}");
            }
        }
        // D2d: one layout for however many shrinking windows just landed, so
        // each client is handed its real size exactly once.
        if std::mem::take(&mut self.motion.relayout_after_transition) {
            if let Err(e) = self.layout_tiles() {
                warn!("D2d: relayout after a shrink transition failed: {e}");
            }
        }
        if !self.motion.tweener.is_idle() {
            // A live tween is a standing redraw source. Frame-gated here (we
            // are inside this frame's present), so this simply arms the next
            // `OnNextFrameBegin` — exactly one present per displayed frame.
            self.queue_present();
        }
        Ok(())
    }

    /// Apply one tween value to its window's chrome transform.
    fn emit_animated_property(&mut self, tick: &crate::render::animate::Tick) -> Result<(), Error> {
        use crate::render::animate::PropertyKind;
        // D4: focus is not a frame property — it drives C5's ring pair and C3's
        // shadow, which hang off the frame rather than being it — so it is
        // handled before the frame is borrowed. Applied straight to those
        // surfaces rather than through a relayout: a crossfade must not cost a
        // layout pass per frame.
        if tick.id.kind == PropertyKind::Focus {
            return self.apply_focus_level(&tick.id.tile, tick.value);
        }
        // A8 phase 3: a popup is not a window and has no `WindowFrame`; its
        // one animated property is the opacity on its own root transform, and
        // a fade-out landing is what releases it.
        if self.popups.surfaces.contains_key(&tick.id.tile) {
            return match tick.id.kind {
                PropertyKind::Opacity => {
                    self.apply_popup_opacity(&tick.id.tile, tick.value, tick.done)
                }
                _ => Ok(()),
            };
        }
        // E3: a shell surface's slide is an offset on its own transform.
        if self.emit_shell_animated(tick)? {
            return Ok(());
        }
        // C5a: the target is the window's **frame**, not its title tile, so a
        // tween moves, scales or fades the whole window — shadow, body, title
        // and ring together. Retargeting was free because D1 was built and
        // unit-tested with no call sites by design; D2 and D4 are its first.
        let Some(frame) = self.visuals.frames.get_mut(&tick.id.tile) else {
            // The window went away mid-transition. Nothing to drive; the
            // tween is retired by `remove_tile`.
            return Ok(());
        };
        match tick.id.kind {
            PropertyKind::TranslateX | PropertyKind::TranslateY => {
                // D2 §8.1: a tween contributes an **offset**, never the
                // absolute position -- that belongs to `layout_tiles`, which
                // may run at any moment and would otherwise stomp the tween.
                let (dx, dy) = frame.anim_offset();
                let (dx, dy) = if tick.id.kind == PropertyKind::TranslateX {
                    (tick.value, dy)
                } else {
                    (dx, tick.value)
                };
                frame.set_anim_offset(&self.flatland, dx, dy)
            }
            PropertyKind::ScaleX | PropertyKind::ScaleY => {
                // D3b: a **geometry** transition does not scale the frame at
                // all. The frame parents the header, the ring and the shadow,
                // so scaling it scales the window's chrome along with its
                // content -- a maximizing 400x300 window drew its 47 px header
                // at 13 px. The live value is recorded on the transition and
                // turned into a *rect*, which the chrome is re-fitted to and
                // the body viewport is scaled against.
                //
                // D2's four kinds are untouched: open, close and minimize scale
                // the whole window on purpose, because there the window is
                // arriving or leaving and is one object while it does (§2.4).
                if let Some(t) = self.motion.transitions.get_mut(&tick.id.tile) {
                    if t.kind == crate::render::transitions::TransitionKind::Rescaling {
                        let (sx, sy) = t.live_scale;
                        t.live_scale = if tick.id.kind == PropertyKind::ScaleX {
                            (tick.value, sy)
                        } else {
                            (sx, tick.value)
                        };
                        return self.apply_rescaling_frame(&tick.id.tile);
                    }
                }
                let Some(frame) = self.visuals.frames.get_mut(&tick.id.tile) else { return Ok(()) };
                let (sx, sy) = frame.scale();
                let (sx, sy) = if tick.id.kind == PropertyKind::ScaleX {
                    (tick.value, sy)
                } else {
                    (sx, tick.value)
                };
                frame.set_scale(&self.flatland, sx, sy)?;
                // D2 §8.2: scale drives, translation follows. Flatland scales
                // about the transform origin (the window's top-left), so a
                // bare scale shrinks a window toward its corner; the offset
                // that keeps its centre fixed is a function of the *live*
                // scale, which is why it is recomputed here instead of being
                // a tween of its own that could drift out of step.
                self.apply_anchored_offset(&tick.id.tile)
            }
            // C0 decision 4: opacity is animated perceptually and converted
            // to linear at this one point, never in the engine.
            // Handled above, before the frame borrow.
            PropertyKind::Focus => Ok(()),
            PropertyKind::Opacity => frame.set_opacity(
                &self.flatland,
                crate::render::color::perceptual_to_linear_alpha(tick.value),
            ),
        }
    }

    /// D2: begin a transition on `tile`, replacing any it was already playing.
    ///
    /// Interruption is D1's retarget (a same-key `start` continues from the
    /// live value), so an open cut short by a close shrinks from wherever it
    /// had got to rather than snapping to full size first.
    pub(crate) fn start_transition(
        &mut self,
        tile: &TileId,
        kind: crate::render::transitions::TransitionKind,
    ) {
        use crate::render::transitions as tr;
        let motion = self.config.animations.motion_scale();
        // D3b: this insert **displaces** whatever was running, and a displaced
        // `Rescaling` owns the window's chrome geometry -- its header slice
        // layout, its ring and its shadow are all sitting at an interpolated
        // rect. Nothing else would ever put them back: the window is about to
        // leave `placements` (minimize, close), so no reconciler will visit it.
        // Hand the geometry back before the new transition starts.
        self.release_rescaling_geometry(tile);
        // A8 phase 3 / SS9.2: a parent that is about to move under its popup
        // dismisses it first, which sidesteps the whole question of a popup
        // riding someone else's transform.
        if let Err(e) = self.dismiss_popups_of(tile, crate::popup::DismissCause::ParentMoved) {
            warn!("A8: dismissing popups before a transition failed: {e}");
        }
        let Some(frame) = self.visuals.frames.get_mut(tile) else { return };

        // A transition that has an entry point (open, restore) begins from it;
        // one that does not (close, minimize) continues from where the window
        // already is.
        let (from_scale, from_opacity) = match tr::entry_values(kind) {
            Some((s, o)) => {
                let _ = frame.set_scale(&self.flatland, s, s);
                let _ = frame.set_opacity(
                    &self.flatland,
                    crate::render::color::perceptual_to_linear_alpha(o),
                );
                (s, o)
            }
            None => {
                let (sx, sy) = frame.scale();
                ((sx + sy) / 2.0, frame.perceptual_opacity())
            }
        };

        let deadline_ns = zx::MonotonicInstant::get().into_nanos()
            + ((tr::duration_ms(kind) * motion.max(1.0) * tr::COMPLETION_CAP) as i64) * 1_000_000;
        self.motion.transitions.insert(
            tile.clone(),
            ActiveTransition {
                kind,
                deadline_ns,
                signal: kind.signal_property(),
                geometry: None,
                before: None,
                after: None,
                // D2's four kinds scale the *whole* window on purpose (D3b
                // §2.4), so their scale stays on the frame and this is unused.
                live_scale: (1.0, 1.0),
            },
        );
        let _ = self.apply_anchored_offset(tile);

        for step in tr::steps_for(kind, from_scale, from_opacity) {
            self.animate_property(tile.clone(), step.kind, step.from, step.to, step.style);
        }
        // Motion off (D6) retires every tween on the first tick, so the
        // transition completes on the next frame rather than never.
        self.queue_present();
    }

    /// D2: finish whatever `tile` was playing, applying the transition's
    /// terminal side effect exactly once.
    ///
    /// Close releases the window; minimize parks it. Open and restore have no
    /// side effect beyond ending -- the window is already where it belongs.
    pub(crate) fn complete_transition(&mut self, tile: &TileId) -> Result<(), Error> {
        use crate::render::transitions::TransitionKind;
        // D2d: read the pin *before* removing the transition, since the pin is
        // recorded on it.
        let was_pinned = self.shrink_pin_rect(tile).is_some();
        // B12a: read before the frame is borrowed mutably below.
        let detach = self.config.layout.detach_parked;
        let Some(active) = self.motion.transitions.remove(tile) else { return Ok(()) };
        self.motion.tweener.cancel_window(tile);
        match active.kind {
            TransitionKind::Closing => {
                // The deferred half of `dismiss_tile_by_id`. Input, focus and
                // the client's channel were dealt with at dismiss time; this
                // is only the teardown.
                self.inspect.record_closed("faded");
                self.remove_tile(tile)?;
            }
            TransitionKind::Minimizing => {
                if let Some(frame) = self.visuals.frames.get_mut(tile) {
                    // Reset the animated properties *before* parking, so the
                    // window is whole again when it is restored.
                    let _ = frame.set_scale(&self.flatland, 1.0, 1.0);
                    let _ = frame.set_anim_offset(&self.flatland, 0.0, 0.0);
                    let _ = frame.set_opacity(&self.flatland, 1.0);
                    let _ = frame.park(&self.flatland);
                }
                // B12a: and cut the edge, which is what tells the client it is
                // hidden. Deferred to here for the same reason the park is: the
                // window was on screen for its animation.
                if detach {
                    self.detach_window(tile);
                }
            }
            TransitionKind::Opening | TransitionKind::Restoring => {
                if let Some(frame) = self.visuals.frames.get_mut(tile) {
                    let _ = frame.set_scale(&self.flatland, 1.0, 1.0);
                    let _ = frame.set_anim_offset(&self.flatland, 0.0, 0.0);
                    let _ = frame.set_opacity(&self.flatland, 1.0);
                }
            }
            // D2b: the window has been laid out at its destination since the
            // transition began; all that is left is to drop the entry values.
            // Opacity is deliberately untouched -- a geometry change never
            // faded it.
            TransitionKind::Rescaling => {
                if let Some(frame) = self.visuals.frames.get_mut(tile) {
                    let _ = frame.set_scale(&self.flatland, 1.0, 1.0);
                    let _ = frame.set_anim_offset(&self.flatland, 0.0, 0.0);
                }
                // D3b: the transition is already out of the map by here, so
                // `rescaling_rect` reports nothing and this puts the chrome on
                // the committed rect. Done explicitly rather than left to the
                // next layout, because a window that leaves `placements` --
                // minimized, or on another workspace -- never gets one.
                if let Some(rect) = self.motion.laid_out_rects.get(tile).copied() {
                    let _ = self.apply_window_geometry(tile, rect);
                }
                // D2d: a shrinking window had its viewport pinned to the old,
                // larger size so its own buffer could be downscaled. The
                // transition is already out of the map, so one layout pass now
                // hands the client its real size and it repaints crisp. Flagged
                // rather than done here: a tiling toggle completes N windows on
                // the same frame and they need **one** layout between them.
                if was_pinned {
                    self.motion.relayout_after_transition = true;
                }
            }
            // D5: an entering window has arrived at its real position; the
            // offset it slid in on returns to zero.
            TransitionKind::WorkspaceEnter => {
                if let Some(frame) = self.visuals.frames.get_mut(tile) {
                    let _ = frame.set_anim_offset(&self.flatland, 0.0, 0.0);
                }
            }
            // D5: a leaving window has slid off the screen. **Now** it parks --
            // by position, which is what `layout_tiles` would have done at the
            // switch itself had this transition not deferred it.
            TransitionKind::WorkspaceLeave => {
                if let Some(frame) = self.visuals.frames.get_mut(tile) {
                    let _ = frame.set_anim_offset(&self.flatland, 0.0, 0.0);
                    let _ = frame.park(&self.flatland);
                }
                if detach {
                    self.detach_window(tile);
                }
            }
        }
        // D2c: the animation is over, so the layout's own stacking order may
        // take effect again. Keyed on *no transition being left* rather than on
        // this one's kind, because the tiling toggle animates every window at
        // once and the order has to hold until the last of them has arrived.
        if self.motion.transitions.is_empty() && !self.motion.z_pin.is_empty() {
            self.motion.z_pin.clear();
            self.motion.relayout_after_transition = true;
        }
        Ok(())
    }

    /// D2: force-complete any transition that has outrun its cap.
    ///
    /// Called once per frame from `build_frame`, which is the one function
    /// guaranteed to run while anything is animating. Without it a swallowed
    /// `done` on a close would leak that window's viewport forever.
    pub(crate) fn enforce_transition_caps(&mut self, now_ns: i64) {
        let overdue: Vec<TileId> = self
            .motion
            .transitions
            .iter()
            .filter(|(_, t)| now_ns >= t.deadline_ns)
            .map(|(id, _)| id.clone())
            .collect();
        for id in overdue {
            warn!("D2: transition on {id} outran its cap; force-completing");
            if let Err(e) = self.complete_transition(&id) {
                warn!("D2: force-completing {id} failed: {e}");
            }
        }
    }

    /// Phase two: start the tweens a `prepare_geometry_transition` returned.
    pub(crate) fn start_prepared_steps(
        &mut self,
        id: &TileId,
        steps: [crate::render::transitions::Step; 2],
    ) {
        for step in steps {
            self.animate_property(id.clone(), step.kind, step.from, step.to, step.style);
        }
    }

    /// Phase one: work out where `id` came from, put it back there visually,
    /// and record the transition — **without starting any tween**.
    ///
    /// The split exists because `animate_property` presents, and a present
    /// synchronously shows whatever is currently on the scene graph. With more
    /// than one window in flight (D2c's tiling toggle) starting the first
    /// window's tween would present the *others* at their final positions,
    /// which is a visible flash of the finished layout. So every window's entry
    /// values are applied first, and only then is anything started.
    pub(crate) fn prepare_geometry_transition(
        &mut self,
        id: &TileId,
        before: Option<Rect>,
        after: Option<Rect>,
    ) -> Option<[crate::render::transitions::Step; 2]> {
        use crate::render::transitions as tr;
        // Never stack on a D2 transition. `minimize_tile` and
        // `action_restore_last` start theirs and *then* call
        // `finish_state_change`; a second tween on the same frame's scale would
        // fight the first.
        if self.motion.transitions.contains_key(id) {
            return None;
        }
        let (Some(before), Some(after)) = (before, after) else {
            return None;
        };
        let entry = tr::geometry_entry(before, after)?;
        // A parked window has nothing on screen to animate.
        if self.model.is_minimized(id) {
            return None;
        }
        let frame = self.visuals.frames.get_mut(id)?;

        // D3b: **the frame is not scaled.** Scaling it would scale the window's
        // chrome with its content -- a maximizing 400x300 window drew its 47 px
        // header at 13 px -- so the animation's scale goes to the body viewport
        // and the chrome is re-fitted to the interpolated rect instead. The
        // frame carries only the origin, as an offset (D2 §8.1).
        let _ = frame.set_scale(&self.flatland, 1.0, 1.0);
        let _ = frame.set_anim_offset(&self.flatland, entry.offset.0, entry.offset.1);

        let motion = self.config.animations.motion_scale();
        let deadline_ns = zx::MonotonicInstant::get().into_nanos()
            + ((tr::duration_ms(tr::TransitionKind::Rescaling)
                * motion.max(1.0)
                * tr::COMPLETION_CAP) as i64)
                * 1_000_000;
        let steps = tr::geometry_steps(entry);
        self.motion.transitions.insert(
            id.clone(),
            ActiveTransition {
                kind: tr::TransitionKind::Rescaling,
                deadline_ns,
                // The signal is whichever property this particular geometry
                // change animates -- scale for a resize, translation for a
                // pure move -- and, within that, the axis that actually has a
                // span. An axis that does not move is a `1.0 -> 1.0` tween,
                // which lilt never puts in flight and which therefore reports
                // `done` on the first tick; keying the transition on it
                // completes the whole thing on frame one and teleports the
                // window (D2e §9).
                signal: tr::signal_step(&steps),
                geometry: Some(entry),
                before: Some(before),
                after: Some(after),
                live_scale: entry.scale,
            },
        );
        info!("D2b: {id} rescaling from {before:?} to {after:?} (signal {:?})", steps[0].kind);
        Some(steps)
    }

    /// D2b: animate a window from `before` to wherever the layout just put it.
    ///
    /// The state change is already committed and the client already resized, so
    /// this runs the motion **backwards**: entry values put the window back
    /// where it visually came from, and the tween carries it to identity. That
    /// ordering is deliberate -- the animation then *ends* on a crisp,
    /// correctly-sized frame instead of ending on stretched content the moment
    /// the client repaints.
    /// Where the layout **will** put each window, computed without laying out.
    ///
    /// D2d needs this: a shrinking window's viewport must be pinned to its old
    /// size *before* the layout that would otherwise hand the client its new
    /// one -- once the client has been told it is small, it repaints small, and
    /// the animation is left magnifying that. Asking the model for the
    /// arrangement first costs one extra `arrange`, which is layout arithmetic
    /// with no Flatland in it.
    pub(crate) fn predicted_rects(&mut self) -> HashMap<TileId, Rect> {
        let root = self.root_rect();
        self.model.arrange(root).into_iter().map(|p| (p.id, p.rect)).collect()
    }

    /// Recompute a window's animation offset from its live scale, so a scaled
    /// window stays centred on the rect layout gave it.
    ///
    /// A minimizing window additionally drifts toward the minimize anchor, by
    /// how far it has scaled down -- one journey expressed as two contributions
    /// to the same offset, so there is still exactly one `SetTranslation`.
    fn apply_anchored_offset(&mut self, tile: &TileId) -> Result<(), Error> {
        let Some(rect) = self.motion.laid_out_rects.get(tile).copied() else { return Ok(()) };
        let Some(frame) = self.visuals.frames.get(tile) else { return Ok(()) };
        let (sx, sy) = frame.scale();
        let s = (sx + sy) / 2.0;
        let (mut dx, mut dy) =
            crate::render::transitions::anchored_scale_offset((rect.w, rect.h), s);
        // Minimize and restore are the same journey in opposite directions, so
        // both ride the travel term. `minimize_progress` reads it off the live
        // scale -- 1.0 at the minimized size, 0.0 at full -- which means
        // restore automatically starts at the anchor and arrives home without
        // needing its own arithmetic or its own direction flag.
        // D2b: a geometry transition derives its offset from its own entry
        // rather than from centre-anchored scaling -- the window is travelling
        // to a new origin, not shrinking about its middle.
        if let Some(entry) = self
            .motion
            .transitions
            .get(tile)
            .filter(|t| t.kind == crate::render::transitions::TransitionKind::Rescaling)
            .and_then(|t| t.geometry)
            // A pure move animates its translation directly, so the offset is
            // the tween's own output and must not be recomputed from a scale
            // that never changes.
            .filter(|entry| entry.scales())
        {
            let (ox, oy) = entry.offset_at((sx, sy));
            let Some(frame) = self.visuals.frames.get_mut(tile) else { return Ok(()) };
            return frame.set_anim_offset(&self.flatland, ox, oy);
        }
        let kind = self.motion.transitions.get(tile).map(|t| t.kind);
        if matches!(
            kind,
            Some(
                crate::render::transitions::TransitionKind::Minimizing
                    | crate::render::transitions::TransitionKind::Restoring
            )
        ) {
            // Progress is how far the scale has travelled toward the minimized
            // size, so travel and shrink stay in lockstep even if the tween is
            // retargeted mid-flight.
            let t = crate::render::transitions::minimize_progress(s);
            let (tx, ty) = crate::render::transitions::minimize_travel(rect, self.root_rect(), t);
            dx += tx;
            dy += ty;
        }
        let Some(frame) = self.visuals.frames.get_mut(tile) else { return Ok(()) };
        frame.set_anim_offset(&self.flatland, dx, dy)
    }

    /// D2d: the size a window's viewport should be pinned to while it shrinks,
    /// if it is doing so.
    ///
    /// While a shrinking geometry transition runs, the client keeps its old
    /// (larger) buffer and the window manager downscales it, rather than
    /// magnifying the new small one for the length of the animation. This is
    /// A1's interactive-resize proxy with a different trigger; `viewport.rs`
    /// applies it in the one place that already knows how.
    /// D3b: the rect a window with a live `Rescaling` occupies **this frame**,
    /// or `None` if it is not in one.
    ///
    /// This is the single owner of the animating geometry, in the shape D4
    /// §11.1 established for focus: the layout reads it rather than deriving a
    /// second answer, so a layout pass landing mid-animation re-applies exactly
    /// what the animation would have instead of snapping the chrome to its
    /// committed rect.
    pub(crate) fn rescaling_rect(&self, tile: &TileId) -> Option<Rect> {
        let active = self.motion.transitions.get(tile)?;
        if active.kind != crate::render::transitions::TransitionKind::Rescaling {
            return None;
        }
        let entry = active.geometry?;
        // A pure move animates its translation directly; its size never changes,
        // so there is no interpolated rect to derive and the frame offset is
        // the tween's own output.
        if !entry.scales() {
            return None;
        }
        let after = self.motion.laid_out_rects.get(tile).copied()?;
        // The layout has moved this window somewhere the transition was not
        // built for -- a workspace switch, another window opening, a config
        // reload. Composing the old entry with the new rect yields a geometry
        // that belongs to neither, so the honest answer is "not animating":
        // the chrome goes to the committed rect and the frame's own scale
        // finishes the tween harmlessly.
        if active.after != Some(after) {
            return None;
        }
        Some(crate::render::transitions::interpolated_rect(after, entry, active.live_scale))
    }

    /// D3b: return a window's chrome to its **committed** geometry, and drop
    /// the transition's claim on it.
    ///
    /// Called wherever a `Rescaling` stops owning the geometry: when it
    /// completes, when the hard cap force-completes it, and when another
    /// transition displaces it. The last one is the case that bit — a minimize
    /// arriving mid-restore left the header frozen at an interpolated rect,
    /// because a minimizing window has left `placements` and no reconciler
    /// visits it again.
    ///
    /// The rule this writes down: **chrome geometry borrowed by an animation
    /// has to be handed back when the animation stops owning it**, and there is
    /// more than one way for that to happen.
    fn release_rescaling_geometry(&mut self, tile: &TileId) {
        let is_rescaling = self
            .motion
            .transitions
            .get(tile)
            .is_some_and(|t| t.kind == crate::render::transitions::TransitionKind::Rescaling);
        if !is_rescaling {
            return;
        }
        self.motion.transitions.remove(tile);
        if let Some(rect) = self.motion.laid_out_rects.get(tile).copied() {
            let _ = self.apply_window_geometry(tile, rect);
        }
    }

    /// D3b: apply one frame of a geometry transition — the interpolated origin
    /// on the frame, and the interpolated *rect* to the chrome and the body.
    fn apply_rescaling_frame(&mut self, tile: &TileId) -> Result<(), Error> {
        let Some(active) = self.motion.transitions.get(tile) else { return Ok(()) };
        let Some(entry) = active.geometry else { return Ok(()) };
        let live = active.live_scale;
        let (ox, oy) = entry.offset_at(live);
        if let Some(frame) = self.visuals.frames.get_mut(tile) {
            frame.set_anim_offset(&self.flatland, ox, oy)?;
        }
        let Some(rect) = self.rescaling_rect(tile) else { return Ok(()) };
        self.apply_window_geometry(tile, rect)
    }

    pub(crate) fn shrink_pin_rect(&self, tile: &TileId) -> Option<Rect> {
        let active = self.motion.transitions.get(tile)?;
        if active.kind != crate::render::transitions::TransitionKind::Rescaling {
            return None;
        }
        let entry = active.geometry?;
        entry.shrinks().then_some(())?;
        active.before
    }

    /// D4: record `level` for `tile` and push it to the surfaces that show
    /// focus — C5's two ring sets and C3's shadow. No raster, no layout: two
    /// `SetOpacity` calls on the ring roots and one on the shadow root, which
    /// is what C5's co-located sets exist for.
    pub(crate) fn apply_focus_level(&mut self, tile: &TileId, level: f32) -> Result<(), Error> {
        let v = crate::render::focus::visuals(level, self.shadow_levels());
        self.focus.focus_levels.insert(tile.clone(), level);
        if let Some(ring) = self.visuals.rings.get_mut(tile) {
            let _ = ring.set_focus_opacity(&self.flatland, v.ring_focused, v.ring_muted);
        }
        // A window that casts no shadow in its current state -- fullscreen, or
        // shadows switched off -- is left alone. `reconcile_shadows` owns that
        // decision, and a crossfade must not be the thing that reveals a shadow
        // C3 said should not exist.
        if self.shadow_shows(tile) {
            if let Some(shadow) = self.visuals.shadows.get_mut(tile) {
                let _ = shadow.set_opacity(&self.flatland, v.shadow_linear);
            }
        }
        self.queue_present();
        Ok(())
    }

    /// D4 §11.2 — start a crossfade for any window whose focus changed.
    ///
    /// Deliberately **not** a call site per verb. Focus changes from at least
    /// eight places, and C6c's QA showed what happens to a verb that gains a
    /// step at only some of its callers. Every focus change ends in a layout —
    /// that is how the ring moves at all — so noticing it here catches all of
    /// them, including ones added later, and costs one comparison per window
    /// on the overwhelmingly common pass where nothing changed.
    pub(crate) fn sync_focus_levels(&mut self, placements: &[crate::layout::Placement]) {
        use crate::render::focus;
        // A13 rides D4's seam rather than adding one of its own -- see below.
        self.sync_focus_mru();
        let visible: std::collections::HashSet<TileId> =
            placements.iter().map(|p| p.id.clone()).collect();

        for p in placements {
            let target = focus::target_level(p.focused);
            let previous = self.focus.focus_targets.get(&p.id).copied();
            if previous == Some(target) {
                continue;
            }
            self.focus.focus_targets.insert(p.id.clone(), target);
            let Some(from) = previous else {
                // First sight of this window: **snap**. A window being born
                // already has D2's open transition; giving it a focus fade as
                // well would cross two animations for no reason, and a window
                // arriving from another workspace must not fade its focus in
                // either. There is also no honest value to fade *from*.
                let _ = self.apply_focus_level(&p.id, target);
                continue;
            };
            self.animate_property(
                p.id.clone(),
                crate::render::animate::PropertyKind::Focus,
                self.focus_level(&p.id, from >= 0.5),
                target,
                focus::focus_style(),
            );
        }

        // A window nobody can see does not fade: it snaps. Fading a ring
        // off-screen is work with no viewer, and a window arriving on a
        // workspace switch must not cross-fade its focus state on the way in --
        // that is D5's business, not D4's.
        let parked: Vec<TileId> =
            self.focus.focus_targets.keys().filter(|id| !visible.contains(*id)).cloned().collect();
        for id in parked {
            self.focus.focus_targets.remove(&id);
            self.focus.focus_levels.remove(&id);
            self.motion.tweener.cancel(&crate::render::animate::AnimId::new(
                id,
                crate::render::animate::PropertyKind::Focus,
            ));
        }
    }

    pub(crate) fn shadow_levels(&self) -> crate::render::focus::ShadowLevels {
        crate::render::focus::ShadowLevels {
            perceptual_focused: self.config.theme.shadow_opacity_focused,
            perceptual_unfocused: self.config.theme.shadow_opacity_unfocused,
        }
    }

    /// The level `tile` currently looks like, defaulting to its resting value.
    pub(crate) fn focus_level(&self, tile: &TileId, focused: bool) -> f32 {
        self.focus
            .focus_levels
            .get(tile)
            .copied()
            .unwrap_or_else(|| crate::render::focus::target_level(focused))
    }

    /// D2c: animate every window a layout change moved.
    ///
    /// Deliberately **not** wired into `layout_tiles` itself. That function
    /// runs during drags, on every window open, on workspace switches and on
    /// config reloads; animating all of those would fight D3's grab smoothing,
    /// duplicate D2's open transition and pre-empt D5. The trigger stays
    /// explicit, and today there is exactly one: `Mod+Space`.
    pub(crate) fn prepare_layout_change(
        &mut self,
        before: &HashMap<TileId, Rect>,
    ) -> Vec<(TileId, [crate::render::transitions::Step; 2])> {
        let after = self.predicted_rects();
        let changes = crate::render::transitions::layout_changes(before, &after);
        if changes.is_empty() {
            return Vec::new();
        }
        info!("D2c: animating {} window(s) through a layout change", changes.len());
        // **Two passes, and the order is the whole point.** `animate_property`
        // presents, and a present shows the scene graph as it stands -- so
        // starting the first window's tween while the others still sit at their
        // new layout positions puts one frame of the *finished* layout on
        // screen. That is a visible flash, and it is the same failure D2 §10.2
        // records: a transition's entry values must be applied before the first
        // present that reveals the new state. With N windows, "before the first
        // present" means before *any* of them starts.
        let mut prepared = Vec::with_capacity(changes.len());
        for (id, _) in changes {
            let steps = self.prepare_geometry_transition(
                &id,
                before.get(&id).copied(),
                after.get(&id).copied(),
            );
            if let Some(steps) = steps {
                prepared.push((id, steps));
            }
        }
        prepared
    }

    /// D5: register both halves of a workspace swipe and apply their entry
    /// offsets, returning the steps to start once the layout has run.
    ///
    /// `leaving` is the set that was visible before the switch; whatever is
    /// visible after it is the entering set. A window in **both** (there is no
    /// such thing today, but a future "show on all workspaces" would create
    /// one) is left alone: it is not going anywhere.
    pub(crate) fn prepare_workspace_swipe(
        &mut self,
        from: usize,
        to: usize,
        leaving: &[TileId],
        carried: Option<&TileId>,
    ) -> Vec<(TileId, crate::render::transitions::Step)> {
        use crate::render::transitions::{self as tr, SwipeDirection, TransitionKind};
        let Some(dir) = SwipeDirection::between(from, to) else { return Vec::new() };
        let width = self.display_rect().w;
        if width == 0 || self.config.animations.motion_scale() == 0.0 {
            // D6: with motion off there is nothing to defer the park for, and
            // skipping keeps the switch a single instant layout rather than a
            // one-tick animation with a park deferral in it.
            return Vec::new();
        }

        let entering: Vec<TileId> = self
            .model
            .window_ids()
            .into_iter()
            .filter(|id| self.visuals.frames.contains_key(id) && !self.model.is_minimized(id))
            .collect();

        let mut out = Vec::with_capacity(entering.len() + leaving.len());
        let mut register = |wm: &mut Self, id: &TileId, kind: TransitionKind| {
            // A swipe already in flight is **reversed**, not queued and not
            // restarted: switching away and straight back is the commonest
            // thing a user does with workspaces, and D1 retargets a live track
            // from its current value, so the window turns around from wherever
            // it had slid to. The entry offset is deliberately *not* re-applied
            // in that case -- that would snap it back to the edge first.
            let live_swipe = wm
                .motion
                .transitions
                .get(id)
                .map(|t| {
                    matches!(
                        t.kind,
                        TransitionKind::WorkspaceEnter | TransitionKind::WorkspaceLeave
                    )
                })
                .unwrap_or(false);
            if wm.motion.transitions.contains_key(id) && !live_swipe {
                // Something else owns this window's motion -- an open
                // animation, a maximize. One transition at a time (D2 §8.3).
                return;
            }
            let step = tr::swipe_step(kind, dir, width);
            if !live_swipe {
                if let Some(frame) = wm.visuals.frames.get_mut(id) {
                    let _ = frame.set_anim_offset(&wm.flatland, step.from, 0.0);
                }
            }
            let deadline_ns = zx::MonotonicInstant::get().into_nanos()
                + ((tr::duration_ms(kind)
                    * wm.config.animations.motion_scale().max(1.0)
                    * tr::COMPLETION_CAP) as i64)
                    * 1_000_000;
            wm.motion.transitions.insert(
                id.clone(),
                ActiveTransition {
                    kind,
                    deadline_ns,
                    signal: kind.signal_property(),
                    geometry: None,
                    before: None,
                    after: None,
                    live_scale: (1.0, 1.0),
                },
            );
            out.push((id.clone(), step));
        };

        for id in &entering {
            // A carried window does not enter: it never left. It holds its
            // position while everything else slides past.
            if carried == Some(id) {
                continue;
            }
            register(self, id, TransitionKind::WorkspaceEnter);
        }
        for id in leaving {
            // A window that is on the destination workspace too is not leaving.
            if entering.contains(id) {
                continue;
            }
            register(self, id, TransitionKind::WorkspaceLeave);
        }
        info!("D5: swiping {dir:?} from workspace {from} to {to} ({} window(s))", out.len());
        out
    }
}
