// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S6d: the window manager's half of a drag (documentation/s6d_cross_app_dnd.md
//! section 4.3): `WindowSelf.StartDrag`, the drop targets windows register,
//! the pointer while a drag lasts, and the clipboard's `WatchDrop`. The
//! decisions are `layout::drag`'s; this file makes its calls and draws the
//! icon.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Error;
use fidl_camellia_window as fwin;
use futures::FutureExt;
use log::{info, warn};

use crate::layout::TileId;
use crate::layout::drag::{Acceptance, Call, Drag, Kind, Over, Release};
use crate::wm::{CamelliaWm, MessageInternal};

/// How long a target has to answer `Enter` or `Motion` before it counts as
/// not accepting: a slow app never holds the drag.
const ANSWER_DEADLINE: Duration = Duration::from_millis(250);
/// How long a target has to take the data on a drop, and the clipboard to
/// take the drop's grant.
const DROP_DEADLINE: Duration = Duration::from_secs(2);

/// The drag under way.
pub(crate) struct ActiveDrag {
    pub(crate) core: Drag,
    /// Numbers drags, so an answer from an earlier one is ignored.
    pub(crate) seq: u64,
    responder: Option<fwin::WindowSelfStartDragResponder>,
    source_koid: u64,
    kind: fwin::DragKind,
    mime_types: Vec<String>,
    actions: fwin::DragActions,
    /// After the release: the outcome a taken drop reports, and the `Drop`
    /// still to send once the clipboard has the grant.
    dropping: Option<(fwin::DragOutcome, Option<Call>)>,
    /// DEBT14: owns this drag's in-flight `DragTarget` calls and drop deadline.
    scope: fuchsia_async::Scope,
}

/// The clipboard's `WatchDrop` hanging get: at most one parked call (one
/// clipboard), and whether a grant has been handed over and not yet
/// acknowledged by its next call.
#[derive(Default)]
pub(crate) struct DropWatch {
    parked: Option<fwin::FocusObserverWatchDropResponder>,
}

/// Drop targets, by the koid of the window's `ViewRef`. A registration may
/// arrive before the window's `ViewRef` resolves; the koid is looked up at
/// the drag.
pub(crate) type DragTargets = HashMap<u64, fwin::DragTargetProxy>;

fn outcome_name(o: &fwin::DragOutcome) -> String {
    match o {
        fwin::DragOutcome::Cancelled(_) => "cancelled".into(),
        fwin::DragOutcome::Refused(_) => "refused".into(),
        fwin::DragOutcome::DroppedHere(a) => format!("dropped here ({a:?})"),
        fwin::DragOutcome::DroppedOnWindow(a) => format!("dropped on another app ({a:?})"),
        fwin::DragOutcome::DroppedOnApp(app) => format!("files dropped on {app}"),
        _ => "unknown".into(),
    }
}

impl CamelliaWm {
    /// `WindowSelf.RegisterDragTarget`.
    pub(crate) fn register_drag_target(
        &mut self,
        view_ref_koid: u64,
        target: fidl::endpoints::ClientEnd<fwin::DragTargetMarker>,
    ) {
        if !self.dnd.drag_targets.contains_key(&view_ref_koid)
            && !self.views.is_resolved(view_ref_koid)
        {
            let unresolved =
                self.dnd.drag_targets.keys().filter(|&&k| !self.views.is_resolved(k)).count();
            if unresolved >= crate::view_registry::MAX_UNRESOLVED {
                if let Some(&evict) =
                    self.dnd.drag_targets.keys().find(|&&k| !self.views.is_resolved(k))
                {
                    self.dnd.drag_targets.remove(&evict);
                    warn!(
                        "RegisterDragTarget: {} unresolved targets already parked; evicted {evict}",
                        crate::view_registry::MAX_UNRESOLVED
                    );
                }
            }
        }
        self.dnd.drag_targets.insert(view_ref_koid, target.into_proxy());
    }

    /// `WindowSelf.StartDrag`.
    pub(crate) async fn start_drag(
        &mut self,
        payload: fwin::WindowSelfStartDragRequest,
        responder: fwin::WindowSelfStartDragResponder,
    ) -> Result<(), Error> {
        // SEC2: the koid of the `ViewRef` sent; none (or not a `ViewRef`)
        // is 0, which is no window, and refused below.
        let koid =
            payload.view_ref.as_ref().and_then(crate::window_service::view_ref_koid).unwrap_or(0);
        let tile = self.tile_for_koid(koid);
        let latched_here = matches!(
            (self.pointer.router.latched_tile(), tile.as_ref()),
            (Some(l), Some(t)) if l == t
        );
        let refuse = if tile.is_none() {
            Some("not a window")
        } else if !self.curtain().allows_drag() {
            Some("the curtain is up")
        } else if self.dnd.drag.is_some() || self.pointer.grab.is_active() {
            Some("a drag or grab is under way")
        } else if !latched_here {
            Some("no press on the window")
        } else {
            None
        };
        if let Some(why) = refuse {
            info!("S6d: StartDrag from {koid} refused ({why})");
            let _ = responder.send(&fwin::DragOutcome::Refused(fwin::Refused));
            return Ok(());
        }
        let tile = tile.unwrap();
        // The client is in the middle of its own press: CANCEL ends it there,
        // and the rest of the press is the window manager's (as StartMove).
        if let Some(action) = self.pointer.router.take_over() {
            self.inject_now(&[action]).await;
        }
        let kind = payload.kind.unwrap_or(fwin::DragKind::Data);
        let mime_types = payload.mime_types.unwrap_or_default();
        let actions = payload.actions.unwrap_or(fwin::DragActions::COPY);
        let source_app = self.tiles.get(&tile).and_then(|t| t.app_id.clone());
        let core = Drag::new(
            tile.clone(),
            source_app,
            if kind == fwin::DragKind::Files { Kind::Files } else { Kind::Data },
            actions.bits(),
            payload.accepting_apps.unwrap_or_default(),
        );
        self.dnd.drag_seq += 1;
        info!(
            "S6d: drag {} from {tile} ({:?}, {} item(s), {:?})",
            self.dnd.drag_seq,
            kind,
            payload.count.unwrap_or(1),
            mime_types
        );
        self.dnd.drag = Some(ActiveDrag {
            core,
            seq: self.dnd.drag_seq,
            responder: Some(responder),
            source_koid: koid,
            kind,
            mime_types,
            actions,
            dropping: None,
            scope: crate::scope::new_drag(self.dnd.drag_seq),
        });
        self.show_drag_icon(payload.icon, payload.count.unwrap_or(1), kind)?;
        if let Some(sample) = self.pointer.last_mouse_sample {
            self.drag_pointer(sample.x, sample.y, sample.pressed_mask)?;
        }
        self.update_cursor();
        Ok(())
    }

    fn show_drag_icon(
        &mut self,
        icon: Option<fwin::DragIcon>,
        count: u32,
        kind: fwin::DragKind,
    ) -> Result<(), Error> {
        let Some(drag_icon) = self.dnd.drag_icon.as_mut() else { return Ok(()) };
        let mut shown = false;
        if let Some(icon) = icon {
            let (w, h) = (icon.width.unwrap_or(0), icon.height.unwrap_or(0));
            let hot = icon.hotspot.map(|p| (p.x, p.y)).unwrap_or((0, 0));
            let len = w as usize * h as usize * 4;
            if let Some(buf) = icon.pixels.filter(|_| {
                w > 0 && h > 0 && w <= crate::drag_icon::ENVELOPE && h <= crate::drag_icon::ENVELOPE
            }) {
                if buf.size >= len as u64 {
                    let mut pixels = vec![0u8; len];
                    if buf.vmo.read(&mut pixels, 0).is_ok() {
                        shown = drag_icon.show_image(&self.flatland, &pixels, w, h, hot)?;
                    }
                }
            }
        }
        if !shown {
            let drag = self.dnd.drag.as_ref().unwrap();
            let glyph =
                crate::drag_icon::Glyph::for_types(kind == fwin::DragKind::Files, &drag.mime_types);
            drag_icon.show_glyph(&self.flatland, glyph, count, self.ui_scale.get())?;
        }
        Ok(())
    }

    /// The window under (x, y) as a drop target: an app window, or for a
    /// `FILES` drag a shell surface with a drop target (the dock: its icons).
    /// A popup or another shell surface is never one (they come first in the
    /// hit list, so one over a window hides it).
    fn drag_over(&self, x: f32, y: f32) -> Option<Over> {
        let (xi, yi) = (x as i32, y as i32);
        let hit = self.hit_windows().into_iter().find(|h| {
            xi >= h.rect.x
                && yi >= h.rect.y
                && xi < h.rect.x + h.rect.w as i32
                && yi < h.rect.y + h.rect.h as i32
        })?;
        let files = self.dnd.drag.as_ref().is_some_and(|d| d.kind == fwin::DragKind::Files);
        if files
            && !self.tiles.contains_key(&hit.id)
            && self.koid_of_target(&hit.id).is_some_and(|k| self.dnd.drag_targets.contains_key(&k))
        {
            // A shell surface fills its rect (no decorations, no scale).
            return Some(Over {
                tile: hit.id.clone(),
                app: None,
                x: f64::from(x) - f64::from(hit.rect.x),
                y: f64::from(y) - f64::from(hit.rect.y),
                shell: true,
            });
        }
        let tile = self.tiles.get(&hit.id)?;
        if self.is_closing(&hit.id) {
            return None;
        }
        let body = self.viewport_rect_for_rect(hit.rect, hit.mode, hit.decorations);
        let s = f64::from(self.content_scale(&hit.id).unwrap_or(1.0));
        Some(Over {
            tile: hit.id.clone(),
            app: tile.app_id.clone(),
            x: (f64::from(x) - f64::from(body.x)) / s,
            y: (f64::from(y) - f64::from(body.y)) / s,
            shell: false,
        })
    }

    /// The `ViewRef` koid of a window, or of a shell surface.
    fn koid_of_target(&self, id: &TileId) -> Option<u64> {
        if let Some(koid) = self.koid_of_tile(id) {
            return Some(koid);
        }
        let name = id.0.strip_prefix("shell:")?;
        let vr = self.shell.surfaces.get(name)?.view_ref.as_ref()?;
        Some(vr.reference.as_handle_ref().koid().ok()?.raw_koid())
    }

    /// Every pointer sample while a drag lasts (the window manager has the
    /// press; nothing reaches a client).
    pub(crate) fn drag_pointer(&mut self, x: f32, y: f32, pressed_mask: u64) -> Result<(), Error> {
        let Some(drag) = self.dnd.drag.as_ref() else { return Ok(()) };
        if drag.dropping.is_some() {
            return Ok(());
        }
        let over = self.drag_over(x, y);
        let calls = self.dnd.drag.as_mut().unwrap().core.moved(over);
        for call in calls {
            self.send_drag_call(call);
        }
        if let Some(icon) = self.dnd.drag_icon.as_mut() {
            icon.set_position(&self.flatland, x as i32, y as i32)?;
            let accepted = self.dnd.drag.as_ref().unwrap().core.accepted();
            icon.set_state(&self.flatland, true, accepted)?;
        }
        self.queue_present();
        // The primary button up ends the drag.
        if pressed_mask & (1 << 1) == 0 {
            self.release_drag()?;
        }
        Ok(())
    }

    fn release_drag(&mut self) -> Result<(), Error> {
        let Some(drag) = self.dnd.drag.as_mut() else { return Ok(()) };
        let release = drag.core.released();
        if let Some(icon) = self.dnd.drag_icon.as_mut() {
            icon.set_state(&self.flatland, false, false)?;
        }
        match release {
            Release::Cancel { leave } => {
                if let Some(call) = leave {
                    self.send_drag_call(call);
                }
                self.finish_drag(fwin::DragOutcome::Cancelled(fwin::Cancelled));
            }
            Release::OpenIn { app, leave } => {
                if let Some(call) = leave {
                    self.send_drag_call(call);
                }
                self.finish_drag(fwin::DragOutcome::DroppedOnApp(app))
            }
            Release::Drop { call, other_app, action } => {
                let action = fwin::DragActions::from_bits_truncate(action);
                let (kind, source) = {
                    let d = self.dnd.drag.as_ref().unwrap();
                    (d.kind, d.source_koid)
                };
                let needs_grant = other_app && kind == fwin::DragKind::Data;
                let outcome = if other_app {
                    fwin::DragOutcome::DroppedOnWindow(action)
                } else {
                    fwin::DragOutcome::DroppedHere(action)
                };
                if !needs_grant {
                    self.dnd.drag.as_mut().unwrap().dropping = Some((outcome, None));
                    self.send_drag_call(call);
                    return Ok(());
                }
                // The clipboard must know the reader before the reader asks.
                let target_koid = match &call {
                    Call::Drop { tile, .. } => self.koid_of_tile(tile),
                    _ => None,
                };
                match (self.dnd.drop_watch.parked.take(), target_koid) {
                    (Some(responder), Some(target)) => {
                        let _ = responder.send(source, target);
                        self.dnd.drag.as_mut().unwrap().dropping = Some((outcome, Some(call)));
                        self.arm_drop_deadline();
                    }
                    _ => {
                        warn!("S6d: no clipboard to hand the drop to; cancelled");
                        self.finish_drag(fwin::DragOutcome::Cancelled(fwin::Cancelled));
                    }
                }
            }
        }
        self.queue_present();
        Ok(())
    }

    fn arm_drop_deadline(&self) {
        let Some(drag) = self.dnd.drag.as_ref() else { return };
        let (seq, sender) = (drag.seq, self.internal_sender.clone());
        drag.scope.spawn_local(async move {
            fuchsia_async::Timer::new(DROP_DEADLINE).await;
            let _ = sender.unbounded_send(MessageInternal::DragDropped { seq, taken: None });
        });
    }

    /// `FocusObserver.WatchDrop`: the clipboard asking for the next grant,
    /// which also acknowledges the last one -- so the drop's `Drop` call is
    /// sent only now that the clipboard knows the reader.
    pub(crate) fn watch_drop(&mut self, responder: fwin::FocusObserverWatchDropResponder) {
        self.dnd.drop_watch.parked = Some(responder);
        let pending = self
            .dnd
            .drag
            .as_mut()
            .and_then(|d| d.dropping.as_mut())
            .and_then(|(_, call)| call.take());
        if let Some(call) = pending {
            self.send_drag_call(call);
        }
    }

    /// Make one `DragTarget` call, off the loop; the answer comes back as a
    /// message.
    fn send_drag_call(&mut self, call: Call) {
        let Some(drag) = self.dnd.drag.as_ref() else { return };
        let seq = drag.seq;
        let tile = match &call {
            Call::Enter { tile, .. }
            | Call::Motion { tile, .. }
            | Call::Leave { tile }
            | Call::Drop { tile, .. } => tile.clone(),
        };
        let proxy = self.koid_of_target(&tile).and_then(|k| self.dnd.drag_targets.get(&k).cloned());
        let sender = self.internal_sender.clone();
        let Some(proxy) = proxy else {
            // A window that registered no target takes nothing.
            match call {
                Call::Enter { generation, .. } | Call::Motion { generation, .. } => {
                    let _ = sender.unbounded_send(MessageInternal::DragAnswer {
                        seq,
                        generation,
                        acceptance: Some(Acceptance::default()),
                    });
                }
                Call::Drop { .. } => {
                    let _ = sender
                        .unbounded_send(MessageInternal::DragDropped { seq, taken: Some(false) });
                }
                Call::Leave { .. } => {}
            }
            return;
        };
        let (kind, mimes, actions) = (drag.kind, drag.mime_types.clone(), drag.actions);
        drag.scope.spawn_local(async move {
            let answer = |r: Result<(bool, fwin::DragActions, Option<String>), fidl::Error>| match r
            {
                Ok((accepted, action, app)) => {
                    Some(Acceptance { accepted, action: action.bits(), app })
                }
                Err(_) => None,
            };
            match call {
                Call::Enter { x, y, same_app, generation, .. } => {
                    let fut = proxy.enter(x, y, kind, &mimes, actions, same_app);
                    let acceptance = futures::select! {
                        r = fut.fuse() => answer(r),
                        _ = fuchsia_async::Timer::new(ANSWER_DEADLINE).fuse() => None,
                    };
                    let _ = sender.unbounded_send(MessageInternal::DragAnswer {
                        seq,
                        generation,
                        acceptance,
                    });
                }
                Call::Motion { x, y, generation, .. } => {
                    let fut = proxy.motion(x, y);
                    let acceptance = futures::select! {
                        r = fut.fuse() => answer(r),
                        _ = fuchsia_async::Timer::new(ANSWER_DEADLINE).fuse() => None,
                    };
                    let _ = sender.unbounded_send(MessageInternal::DragAnswer {
                        seq,
                        generation,
                        acceptance,
                    });
                }
                Call::Leave { .. } => {
                    let _ = proxy.leave();
                }
                Call::Drop { x, y, .. } => {
                    let taken = futures::select! {
                        r = proxy.drop(x, y).fuse() => Some(r.unwrap_or(false)),
                        _ = fuchsia_async::Timer::new(DROP_DEADLINE).fuse() => None,
                    };
                    let _ = sender.unbounded_send(MessageInternal::DragDropped { seq, taken });
                }
            }
        });
    }

    /// A target answered `Enter` / `Motion` (`None`: it did not in time).
    pub(crate) fn drag_answer(
        &mut self,
        seq: u64,
        generation: u64,
        acceptance: Option<Acceptance>,
    ) -> Result<(), Error> {
        let Some(drag) = self.dnd.drag.as_mut().filter(|d| d.seq == seq) else { return Ok(()) };
        let before = drag.core.accepted();
        let timed_out = acceptance.is_none();
        let next = drag.core.answered(generation, acceptance);
        let accepted = drag.core.accepted();
        if accepted != before {
            info!(
                "S6d: drag {seq}: a drop here {}",
                if accepted { "would be taken" } else { "would not" }
            );
        }
        if timed_out {
            info!("S6d: drag {seq}: a target did not answer in time");
        }
        if let Some(call) = next {
            self.send_drag_call(call);
        }
        if let Some(icon) = self.dnd.drag_icon.as_mut() {
            if self.dnd.drag.as_ref().is_some_and(|d| d.dropping.is_none()) {
                icon.set_state(&self.flatland, true, accepted)?;
                self.queue_present();
            }
        }
        // G4b: the cursor says what a drop would do, as the answer arrives.
        self.update_cursor();
        Ok(())
    }

    /// The target answered `Drop` (`Some(taken)`), or the drop ran out of
    /// time (`None`).
    pub(crate) fn drag_dropped(&mut self, seq: u64, taken: Option<bool>) {
        let Some(drag) = self.dnd.drag.as_mut().filter(|d| d.seq == seq) else { return };
        let Some((outcome, _)) = drag.dropping.take() else { return };
        let outcome = match taken {
            Some(true) => outcome,
            Some(false) => fwin::DragOutcome::Cancelled(fwin::Cancelled),
            None => {
                warn!("S6d: the drop was not taken in time");
                fwin::DragOutcome::Cancelled(fwin::Cancelled)
            }
        };
        self.finish_drag(outcome);
    }

    /// Escape, the source window going away, the curtain coming up.
    pub(crate) fn cancel_drag(&mut self, why: &str) {
        let Some(drag) = self.dnd.drag.as_mut() else { return };
        info!("S6d: drag {} cancelled ({why})", drag.seq);
        if let Some(call) = drag.core.cancel() {
            self.send_drag_call(call);
        }
        if let Some(icon) = self.dnd.drag_icon.as_mut() {
            let _ = icon.set_state(&self.flatland, false, false);
        }
        self.finish_drag(fwin::DragOutcome::Cancelled(fwin::Cancelled));
        self.queue_present();
    }

    /// A window went away during a drag.
    pub(crate) fn drag_window_gone(&mut self, tile: &TileId) {
        let Some(drag) = self.dnd.drag.as_mut() else { return };
        if drag.core.window_gone(tile) {
            self.cancel_drag("the source window closed");
        }
    }

    fn finish_drag(&mut self, outcome: fwin::DragOutcome) {
        let Some(mut drag) = self.dnd.drag.take() else { return };
        info!("S6d: drag {} ended: {}", drag.seq, outcome_name(&outcome));
        match &outcome {
            fwin::DragOutcome::Cancelled(_) => self.metrics.drags_cancelled_total += 1,
            _ => self.metrics.drags_dropped_total += 1,
        }
        if let Some(responder) = drag.responder.take() {
            let _ = responder.send(&outcome);
        }
        // G4b: the drag's cursor gives way to whatever is under the pointer.
        self.update_cursor();
    }
}
