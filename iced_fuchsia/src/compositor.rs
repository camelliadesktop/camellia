// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Presents a buffer iced has already rendered into, and keeps the present
//! pipeline's state: credits, release fences, the predicted vsync and the clip
//! mask the renderer draws with.
//!
//! Reference for the Flatland present sequence:
//! `//src/lib/ui/carnelian/src/view/strategies/flatland.rs::do_present`.

use crate::error::{Error, Result};
use crate::surface::FuchsiaSurface;
use crate::window::{FuchsiaWindow, ROOT_TRANSFORM_ID};
use fidl_fuchsia_ui_composition as flatland;
use fuchsia_async::OnSignals;
use futures::channel::mpsc::UnboundedSender;
use zx::{Event, Signals};

pub struct FuchsiaCompositor {
    /// The clip mask iced's renderer draws with. It must match the pixmap
    /// exactly, and the pixmap is the buffer at its render width (B32), so it
    /// is resized with the surface rather than per frame.
    pub clip_mask: tiny_skia::Mask,
    /// Number of `Flatland.Present()` calls we're allowed to make right
    /// now. Initialised to 1; replenished by `OnNextFrameBegin` events.
    pub present_credits: usize,
    /// Release event from the *previous* present, to be passed as the
    /// `release_fences` of the *next* present. Matches Carnelian's
    /// `previous_present_release_event` rotation.
    pub previous_release_event: Option<Event>,
    /// Content ID of the buffer presented in the *previous* present.
    pub previous_buffer_content_id: Option<u64>,
    /// Scenic's predicted next presentation time (B32), from
    /// `OnNextFrameBegin.future_presentation_infos`.
    pub predicted_present_time: Option<i64>,
}

impl FuchsiaCompositor {
    pub fn new(render_width: u32, height: u32) -> Result<Self> {
        Ok(Self {
            clip_mask: new_mask(render_width, height)?,
            present_credits: 1,
            previous_release_event: None,
            previous_buffer_content_id: None,
            predicted_present_time: None,
        })
    }

    /// Follow a new surface's render size. A mask must match its pixmap
    /// exactly, so it is reallocated only when the size really changed.
    pub fn resize(&mut self, render_width: u32, height: u32) -> Result<()> {
        if self.clip_mask.width() != render_width || self.clip_mask.height() != height {
            self.clip_mask = new_mask(render_width, height)?;
        }
        Ok(())
    }

    /// The time to request for the next `Present()`: the predicted vsync if it
    /// is still ahead, otherwise now. `requested_presentation_time` is a lower
    /// bound, so a stale prediction is harmless.
    pub fn target_present_time(&self) -> i64 {
        target_present_time(self.predicted_present_time, zx::MonotonicInstant::get().into_nanos())
    }

    /// Show buffer `idx`, which iced has just rendered into. Steps mirror
    /// Carnelian: `SetContent(root, buffer)`, then `Present` with the previous
    /// frame's release event, whose firing frees the previous buffer.
    ///
    /// The caller checks for a credit before rendering; presenting without
    /// one would close the session.
    pub fn present(
        &mut self,
        window: &FuchsiaWindow,
        surface: &FuchsiaSurface,
        idx: usize,
        on_buffer_released: UnboundedSender<u64>,
    ) -> Result<()> {
        if self.present_credits == 0 {
            return Err(Error::NoPresentCredits);
        }
        let buffer_content_id = surface.buffers[idx].content_id;
        window.flatland.set_content(&ROOT_TRANSFORM_ID, &buffer_content_id)?;

        let release_event_to_pass = self.previous_release_event.take();
        let release_content_id_to_pass = self.previous_buffer_content_id.take();
        if let (Some(evt), Some(prev_id)) = (&release_event_to_pass, release_content_id_to_pass) {
            let watch_handle = evt.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
            fuchsia_async::Scope::current().spawn_local(async move {
                let _ = OnSignals::new(&watch_handle, Signals::EVENT_SIGNALED).await;
                let _ = on_buffer_released.unbounded_send(prev_id);
            });
        }

        window.flatland.present(flatland::PresentArgs {
            requested_presentation_time: Some(self.target_present_time()),
            acquire_fences: None,
            release_fences: release_event_to_pass.map(|e| vec![e]),
            unsquashable: Some(true),
            ..Default::default()
        })?;

        self.previous_release_event = Some(Event::create());
        self.previous_buffer_content_id = Some(buffer_content_id.value);
        self.present_credits -= 1;
        Ok(())
    }

    /// Apply present credits and the predicted vsync from `OnNextFrameBegin`.
    pub fn on_next_frame_begin(&mut self, info: &flatland::OnNextFrameBeginValues) {
        self.present_credits += info.additional_present_credits.unwrap_or(0) as usize;
        if let Some(t) = info
            .future_presentation_infos
            .as_ref()
            .and_then(|infos| infos.iter().find_map(|i| i.presentation_time))
        {
            self.predicted_present_time = Some(t);
        }
    }
}

fn new_mask(width: u32, height: u32) -> Result<tiny_skia::Mask> {
    tiny_skia::Mask::new(width, height)
        .ok_or_else(|| Error::SurfaceCreationFailed(format!("Mask::new({width}, {height})")))
}

/// The presentation time to request, given Scenic's prediction and now.
pub fn target_present_time(predicted: Option<i64>, now: i64) -> i64 {
    match predicted {
        Some(t) if t > now => t,
        _ => now,
    }
}

/// Whether the loop should render a frame now (B32): something is owed and
/// the frame can actually be shown -- a present credit and a free buffer are
/// both in hand. Rendering without either used to lose the frame.
pub fn should_render(owed: bool, credits: usize, free_buffer: bool) -> bool {
    owed && credits > 0 && free_buffer
}

/// Convenience: log the FIDL channel koid so trace tools can correlate
/// our Flatland session with the Scenic-side session. Matches the
/// `instant!` call in Carnelian.
pub fn log_flatland_koid(flatland: &flatland::FlatlandProxy) {
    use fidl::endpoints::Proxy;
    use zx::AsHandleRef;
    if let Ok(koid) = flatland.as_channel().as_handle_ref().koid() {
        log::info!("iced_fuchsia: Flatland session koid = {}", koid.raw_koid());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_future_prediction_is_requested_and_a_stale_one_is_not() {
        assert_eq!(target_present_time(Some(2_000), 1_000), 2_000);
        assert_eq!(target_present_time(Some(500), 1_000), 1_000);
        assert_eq!(target_present_time(None, 1_000), 1_000);
    }

    /// The lost-frame defect: a frame is rendered only when it can be shown,
    /// so an owed frame waits for a credit or a buffer instead of being
    /// rendered, dropped and forgotten.
    #[test]
    fn a_frame_is_rendered_only_when_it_can_be_presented() {
        assert!(should_render(true, 1, true));
        assert!(!should_render(true, 0, true), "no credit: wait for OnNextFrameBegin");
        assert!(!should_render(true, 1, false), "no buffer: wait for a release fence");
        assert!(!should_render(false, 5, true), "nothing owed: stay idle");
    }
}
