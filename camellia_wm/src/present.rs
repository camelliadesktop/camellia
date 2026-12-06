// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Credit-gated present pipeline, frame build, resampled cursor/drag, and liveness.

use anyhow::Error;
use fidl_fuchsia_ui_composition as ui_comp;
use log::{error, warn};

use crate::layout::TileId;
use crate::wm::*;

impl CamelliaWm {
    /// B23a — feed one snapshot of the present pipeline to the liveness
    /// watchdog and report a violation if this observation crossed the
    /// threshold. Detection only: **never** force a present here. Forcing one
    /// would mask the underlying scheduling bug exactly the way a manual resize
    /// masked B10; the watchdog reports and humans (and H6 CI) fix.
    pub(crate) fn check_liveness(&mut self) {
        use crate::render::watchdog::WatchdogInput;
        let input = WatchdogInput {
            needs_present: self.present_sched.needs_present(),
            credits: self.present_sched.credits(),
            presented_this_frame: self.present_sched.presented_this_frame(),
            presents_total: self.present_sched.presents(),
            now_ns: zx::MonotonicInstant::get().into_nanos(),
        };
        if let Some(v) = self.liveness.observe(input) {
            warn!(
                "present-liveness violation (episode {}): dirty state pending with {} credit(s) \
                 and the frame gate open, but no present for {} frame periods ({} ms). \
                 presents_total={}",
                v.episode,
                input.credits,
                v.frames_late,
                v.stalled_ns / 1_000_000,
                input.presents_total,
            );
            fuchsia_trace::instant!(
                "camellia",
                "liveness_violation",
                fuchsia_trace::Scope::Process,
                "episode" => v.episode,
                "frames_late" => v.frames_late,
                "stalled_ns" => v.stalled_ns
            );
            self.metrics.on_liveness_violation();
        }
        self.metrics.set_liveness_in_violation(self.liveness.in_violation());
    }

    /// Request a Flatland present. Presents immediately if a credit is
    /// available, otherwise marks the frame pending so it fires on the
    /// next `OnNextFrameBegin`. All redraw paths must funnel through here
    /// rather than calling `flatland.present` directly, or a burst of
    /// presents (e.g. a pointer drag) will exhaust credits and Scenic
    /// will close the session.
    pub(crate) fn queue_present(&mut self) {
        // B7 mirrors the scheduler's own stall accounting rather than
        // re-deriving it: a `Defer` is not by itself a stall, because most
        // defers are requests coalescing into an already-pending present
        // (B4 close-out §3.1). Only the scheduler knows which defer was the
        // one that had to wait on a credit.
        let stalls_before = self.present_sched.stalls();
        let gated_before = self.present_sched.frame_gated();
        let decision = self.present_sched.request();
        let stalled = self.present_sched.stalls() != stalls_before;
        let frame_gated = self.present_sched.frame_gated() != gated_before;
        self.metrics.on_present_request(stalled, frame_gated);
        self.apply_present_decision(decision);
    }

    /// Perform (or defer) the `Flatland.Present()` the scheduler decided on.
    /// The scheduler owns credit accounting, coalescing, and the vsync-paced
    /// `requested_presentation_time`; this method is the only Flatland-facing
    /// side effect.
    pub(crate) fn apply_present_decision(&mut self, decision: crate::render::present::Decision) {
        match decision {
            crate::render::present::Decision::PresentNow { requested_presentation_time } => {
                // D1 + D7: build this frame's content *at the time it will be
                // displayed*. Both engines are clocked off
                // `requested_presentation_time` rather than "now", which is
                // what makes motion frame-rate independent and judder-free.
                // This must precede the release-fence sweep below, because a
                // tween or a resampled drag can swap a chrome tile's buffer.
                if let Err(e) = self.build_frame(requested_presentation_time) {
                    error!("frame build failed: {e}");
                }
                // B3: if any per-window chrome tile swapped buffers since the
                // last present, this present removes the old buffer(s) from the
                // scene graph, so carry their release fences (Scenic frees each
                // buffer when it signals).
                let sender = self.internal_sender.clone();
                let mut release_fences = Vec::new();
                for (id, tile) in self.visuals.chrome_tiles.iter_mut() {
                    let scope = self
                        .tiles
                        .get(id)
                        .map(|t| t.scope.to_handle())
                        .unwrap_or_else(crate::scope::jobs);
                    release_fences.extend(tile.take_release_fence(&sender, id, &scope));
                }
                let release_fences = (!release_fences.is_empty()).then_some(release_fences);
                if let Err(e) = self.flatland.present(ui_comp::PresentArgs {
                    requested_presentation_time: Some(requested_presentation_time),
                    release_fences,
                    ..Default::default()
                }) {
                    error!("Flatland present failed: {e}");
                }
                self.present_sched.on_presented();
                #[cfg(feature = "stall_injector")]
                self.maybe_inject_stall();
                // B7: close the open frame (input→present latency) and emit the
                // present trace instant + close the `frame` flow that began at
                // the originating input, so `ffx trace` shows the input→present
                // span and jank is attributable to a phase.
                let now = zx::MonotonicInstant::get().into_nanos();
                let seq = self.metrics.timeline.current_seq();
                self.metrics.on_present(
                    now,
                    self.present_sched.credits(),
                    self.present_sched.needs_present(),
                );
                fuchsia_trace::flow_end!("camellia", "frame", seq.into());
                fuchsia_trace::instant!(
                    "camellia",
                    "present",
                    fuchsia_trace::Scope::Thread,
                    "credits" => self.present_sched.credits() as u64
                );
            }
            crate::render::present::Decision::Defer => {
                // Coalesced: waiting for OnNextFrameBegin to grant a credit.
                log::debug!("present deferred (no credits)");
            }
        }
    }

    /// Compose the frame that will be displayed at `present_time_ns`.
    ///
    /// The single place where presentation-time-clocked work happens: G4a's
    /// cursor placement, D7's deferred drag application and D1's tween tick,
    /// in that order (a transition may animate a window a drag just moved).
    ///
    /// Errors are reported, never fatal: a frame that could not be fully
    /// composed still presents whatever did apply, which is strictly better
    /// than dropping the present and stalling the pipeline (the B23a
    /// liveness invariant).
    fn build_frame(&mut self, present_time_ns: i64) -> Result<(), Error> {
        // G4a first, so the cursor and the window a grab is dragging are both
        // placed from one query of one history at one instant.
        self.apply_cursor_motion(present_time_ns)?;
        self.tick_cursor_spinner(present_time_ns)?;
        self.apply_deferred_drag(present_time_ns)?;
        self.tick_animations(present_time_ns)?;
        // D2: last, so a transition that just completed normally is already
        // gone and this only ever sees genuinely stuck ones.
        self.enforce_transition_caps(zx::MonotonicInstant::get().into_nanos());
        Ok(())
    }

    /// G4a: place the WM-composited cursor where the pointer will be when
    /// this frame is displayed — one `SetTranslation` per frame while moving,
    /// however many events arrived.
    ///
    /// The pending flag survives a frame whose answer was *predicted*: motion
    /// that stops on such a frame would otherwise leave the cursor parked a
    /// few pixels past the mouse forever. Re-arming is bounded — once samples
    /// stop, D7's staleness window (50 ms) makes the query return the newest
    /// sample verbatim, which is not a prediction, so the cursor settles and
    /// the pipeline returns to 0 presents/s (g4_wm_cursor.md §9.2 rule 3).
    fn apply_cursor_motion(&mut self, present_time_ns: i64) -> Result<(), Error> {
        if !self.pointer.cursor_motion_pending || !self.pointer.resample_cfg.enabled {
            return Ok(());
        }
        let at = self.pointer.resample_cfg.query_time(present_time_ns);
        let Some(got) = crate::render::resample::resample_detailed(
            &self.pointer.pointer_ring,
            &self.pointer.resample_cfg,
            at,
        ) else {
            self.pointer.cursor_motion_pending = false;
            return Ok(());
        };
        fuchsia_trace::duration!("camellia", "resample_cursor");
        self.pointer.cursor_motion_pending = got.extrapolated;
        if let Some(cursor) = self.pointer.cursor.as_mut() {
            cursor.set_position(&self.flatland, got.x as i32, got.y as i32)?;
        }
        if self.pointer.cursor_motion_pending {
            // Frame-gated: we are inside this frame's present, so this arms
            // the next `OnNextFrameBegin` and nothing more.
            self.queue_present();
        }
        Ok(())
    }

    /// G4b: advance a showing spinner (`wait`, `progress`) to the frame for
    /// this presentation time, and ask for the next frame. GNOME's timing: one
    /// frame per 16 ms. Nothing runs while no spinner shows, so an idle
    /// desktop still presents nothing.
    fn tick_cursor_spinner(&mut self, present_time_ns: i64) -> Result<(), Error> {
        let Some(since) = self.pointer.spinner_since_ns else { return Ok(()) };
        // F3: nothing animates on a screen that is off. `set_screen_off(false)`
        // asks for a frame, which resumes it.
        if self.backdrop.screen_off {
            return Ok(());
        }
        let elapsed_ms = (present_time_ns - since).max(0) as u64 / 1_000_000;
        let frame = (elapsed_ms / crate::render::hover::SPINNER_FRAME_MS) as u32;
        if let Some(cursor) = self.pointer.cursor.as_mut() {
            cursor.set_frame(&self.flatland, frame)?;
        }
        // Frame-gated: inside this frame's present, this arms the next.
        self.queue_present();
        Ok(())
    }

    /// D7: apply the pointer position the active grab should show at
    /// presentation time — one model update per frame, however many events
    /// arrived.
    fn apply_deferred_drag(&mut self, present_time_ns: i64) -> Result<(), Error> {
        if !self.pointer.drag_dirty {
            return Ok(());
        }
        self.pointer.drag_dirty = false;
        if !self.pointer.grab.is_active() {
            return Ok(());
        }
        let at = self.pointer.resample_cfg.query_time(present_time_ns);
        let Some((x, y)) = crate::render::resample::resample(
            &self.pointer.pointer_ring,
            &self.pointer.resample_cfg,
            at,
        ) else {
            return Ok(());
        };
        fuchsia_trace::duration!("camellia", "resample_drag");
        self.apply_grab_motion(x, y)
    }

    /// Whether `tile` should be casting a shadow right now — the same question
    /// `reconcile_shadows` asks, asked from the one other place that writes a
    /// shadow's opacity.
    pub(crate) fn shadow_shows(&self, tile: &TileId) -> bool {
        if self.visuals.shadow_geometry.is_empty() || !self.visuals.shadows.contains_key(tile) {
            return false;
        }
        let mode = if self.model.is_floating(tile) {
            crate::layout::WindowMode::Floating
        } else {
            crate::layout::WindowMode::Tiled
        };
        crate::render::shadow::casts_shadow(self.model.state_of(tile), mode)
    }

    /// The two shadow strengths from `[theme]`, in the perceptual form D4
    /// interpolates.
    /// C8: the hover chip's style from the current (scaled) theme.
    pub(crate) fn chip_style(&self) -> crate::render::chip::ChipStyle {
        let t = &self.config.theme;
        crate::render::chip::ChipStyle {
            size: t.close_button_size,
            radius: t.control_radius,
            colour: parse_hex_color(&t.control_hover_color).unwrap_or_else(|| {
                warn!("Failed to parse control_hover_color: {:?}", t.control_hover_color);
                crate::chrome::Rgba { r: 0x8b, g: 0x8b, b: 0x8b, a: 0x33 }
            }),
        }
    }

    /// C8: place a window's chips on its control row at width `w` and show or
    /// hide them with the header. Called from the two places the header is
    /// placed -- every layout pass, and every frame of a D3b geometry
    /// transition -- so a chip cannot sit where a button no longer is.
    pub(crate) fn place_chips(&mut self, id: &TileId, w: u32, h: u32, visible: bool) {
        if !self.visuals.chips.contains_key(id) {
            return;
        }
        let metrics = self.chrome.metrics();
        let d = self.effective_decorations_of(id);
        let row = crate::render::chip::chip_slots(w, h, metrics, d);
        let size = metrics.close_button_size;
        let Some(chips) = self.visuals.chips.get_mut(id) else { return };
        let _ = chips.place(&self.flatland, &row, size);
        let _ = chips.set_visible(&self.flatland, visible);
    }

    /// B23a acceptance hook (`--args=camellia_wm_stall_injector=true`): once the
    /// session is up and presenting normally, swallow exactly one present so the
    /// pipeline is left dirty, funded, and ungated. The next interaction must
    /// then produce a `present-liveness violation` WARN and bump
    /// `liveness_violations_total` — the end-to-end proof that the watchdog is
    /// wired to the real pipeline. Absent from every normal build.
    #[cfg(feature = "stall_injector")]
    fn maybe_inject_stall(&mut self) {
        /// Presents to let through first, so the injection lands after the
        /// session's start-up burst but within the first few interactions of a
        /// QA run (a drag reaches this in well under a second).
        const INJECT_AFTER_PRESENTS: u64 = 15;
        if self.present_sched.presents() == INJECT_AFTER_PRESENTS {
            warn!("stall_injector: swallowing the next present (B23a acceptance hook)");
            self.present_sched.inject_dropped_present();
        }
    }
}
