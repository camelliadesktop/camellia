// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Synchronisation with Flatland (§4.5): the acquire fence (GPU done ->
//! Flatland may read) and the queue-family ownership transfers either side of
//! each render.
//!
//! The transfers are recorded into command encoders used **only** through
//! `as_hal_mut`. wgpu-core tracks nothing in such an encoder (it cannot mix
//! with wgpu commands), so it never sees the layout change; the swapchain
//! keeps wgpu's belief true instead: wgpu is told the images are
//! `RENDER_ATTACHMENT` only, so after any wgpu use they are in
//! `COLOR_ATTACHMENT_OPTIMAL`, and our acquire restores exactly that layout
//! before wgpu next touches them.

use crate::context::GpuContext;
use anyhow::anyhow;
use ash::vk;
use wgpu::hal::api::Vulkan;

/// How the compositor learns a frame is rendered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    /// The submit signals a semaphore imported from a `zx::Event`, which the
    /// present carries as its acquire fence. No CPU wait.
    Semaphore,
    /// The CPU waits for the submission, and the present carries no fence:
    /// correct on any driver, one frame of latency (§4.5's safe fallback).
    CpuWait,
}

impl SyncMode {
    /// `CAMELLIA_GPU_SYNC=cpu|semaphore`; anything else is `default`.
    pub fn from_env(default: SyncMode) -> SyncMode {
        match std::env::var("CAMELLIA_GPU_SYNC").as_deref() {
            Ok("cpu") => SyncMode::CpuWait,
            Ok("semaphore") => SyncMode::Semaphore,
            _ => default,
        }
    }
}

/// One frame's acquire fence: the event Flatland waits on and the binary
/// semaphore the submit signals, which owns the duplicate it was imported
/// from.
pub struct AcquireFence {
    pub event: zx::Event,
    semaphore: vk::Semaphore,
    /// The submission that signals the semaphore, once submitted: what
    /// [`Self::destroy`] waits on.
    submission: Option<wgpu::SubmissionIndex>,
}

impl AcquireFence {
    pub fn new(ctx: &GpuContext) -> Result<AcquireFence, anyhow::Error> {
        let d = &ctx.raw.device;
        let event = zx::Event::create();
        let dup = event.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
        let semaphore = unsafe { d.create_semaphore(&vk::SemaphoreCreateInfo::default(), None) }
            .map_err(|e| anyhow!("vkCreateSemaphore: {}", e.as_raw()))?;
        let ext = ash::fuchsia::external_semaphore::Device::new(&ctx.raw.instance, d);
        let import = vk::ImportSemaphoreZirconHandleInfoFUCHSIA::default()
            .semaphore(semaphore)
            .handle_type(vk::ExternalSemaphoreHandleTypeFlags::ZIRCON_EVENT_FUCHSIA)
            .zircon_handle(dup.raw_handle());
        match unsafe { (ext.fp().import_semaphore_zircon_handle_fuchsia)(d.handle(), &import) }
            .result()
        {
            Ok(()) => {
                // The semaphore owns the handle now.
                let _ = dup.into_raw();
            }
            Err(e) => {
                // It does not: `dup` closes it as it drops.
                unsafe { d.destroy_semaphore(semaphore, None) };
                return Err(anyhow!("vkImportSemaphoreZirconHandleFUCHSIA: {}", e.as_raw()));
            }
        }
        Ok(AcquireFence { event, semaphore, submission: None })
    }

    /// Makes the queue's next submission signal this fence. wgpu-hal keeps
    /// the semaphore in a queue-wide list that the next submission takes,
    /// whoever makes it: every submission in a process happens on iced's
    /// thread (renders, and this crate's transfers, which `submit_transfer`
    /// makes straight after this call), so it is the transfer's.
    fn signal_on_next_submit(&self, ctx: &GpuContext) -> Result<(), anyhow::Error> {
        // Safety: the hal queue is used only for this call.
        let queue = unsafe { ctx.queue.as_hal::<Vulkan>() }
            .ok_or_else(|| anyhow!("not a Vulkan queue: the acquire fence would never fire"))?;
        queue.add_signal_semaphore(self.semaphore, None);
        Ok(())
    }

    /// Records the submission that signals this fence.
    pub fn submitted_in(&mut self, submission: wgpu::SubmissionIndex) {
        self.submission = Some(submission);
    }

    /// Destroys the semaphore, once the batch that signals it has completed
    /// (`VUID-vkDestroySemaphore-semaphore-05149`), which only a queue wait
    /// proves: a signalled zircon event does not. Under FEMU's gfxstream the
    /// guest's event can be signalled while the host still uses the
    /// semaphore, and destroying it then freed it under SwiftShader -- the
    /// host abort on window close (W5 investigation, §13). The wait costs
    /// nothing when the work is done, which is the normal case: the slot came
    /// back from Flatland, which waited on the event.
    pub fn destroy(self, ctx: &GpuContext) {
        let waited = ctx.device.poll(wgpu::PollType::Wait {
            submission_index: self.submission,
            timeout: Some(std::time::Duration::from_secs(2)),
        });
        match waited {
            Ok(_) => unsafe { ctx.raw.device.destroy_semaphore(self.semaphore, None) },
            // Still in use (or the device is lost): leaking one semaphore is
            // safe, destroying it is the bug this function exists to avoid.
            Err(e) => log::error!("wgpu_fuchsia: acquire fence not destroyed ({e}); leaked"),
        }
    }

    /// Destroys a fence no submission ever referred to (its submit failed).
    pub fn discard_unsubmitted(self, ctx: &GpuContext) {
        debug_assert!(self.submission.is_none());
        unsafe { ctx.raw.device.destroy_semaphore(self.semaphore, None) };
    }
}

fn subresource() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default()
        .aspect_mask(vk::ImageAspectFlags::COLOR)
        .level_count(1)
        .layer_count(1)
}

/// Which way an ownership transfer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    /// From Flatland: `FOREIGN`/`GENERAL` -> ours/`COLOR_ATTACHMENT_OPTIMAL`.
    Acquire,
    /// To Flatland: ours/`COLOR_ATTACHMENT_OPTIMAL` -> `FOREIGN`/`GENERAL`.
    Release,
}

/// The barrier for `transfer` of `image`, given our queue family.
pub fn ownership_barrier(
    transfer: Transfer,
    image: vk::Image,
    queue_family: u32,
) -> (vk::PipelineStageFlags, vk::PipelineStageFlags, vk::ImageMemoryBarrier<'static>) {
    let barrier = vk::ImageMemoryBarrier::default().image(image).subresource_range(subresource());
    match transfer {
        Transfer::Acquire => (
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            barrier
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(
                    vk::AccessFlags::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                )
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .dst_queue_family_index(queue_family),
        ),
        Transfer::Release => (
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            barrier
                .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                .dst_access_mask(vk::AccessFlags::empty())
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .src_queue_family_index(queue_family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT),
        ),
    }
}

/// Submits `transfer` of `image` on wgpu's queue, in submission order with
/// the renders around it. With `fence`, this submission also signals it
/// (the release is the last thing that touches the image in a frame).
pub fn submit_transfer(
    ctx: &GpuContext,
    transfer: Transfer,
    image: vk::Image,
    fence: Option<&AcquireFence>,
) -> Result<wgpu::SubmissionIndex, anyhow::Error> {
    let mut encoder = ctx.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some(match transfer {
            Transfer::Acquire => "camellia acquire from foreign",
            Transfer::Release => "camellia release to foreign",
        }),
    });
    let (src, dst, barrier) = ownership_barrier(transfer, image, ctx.raw.queue_family);
    let recorded = unsafe {
        encoder.as_hal_mut::<Vulkan, _, _>(|hal| {
            let Some(hal) = hal else { return false };
            ctx.raw.device.cmd_pipeline_barrier(
                hal.raw_handle(),
                src,
                dst,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
            true
        })
    };
    if !recorded {
        return Err(anyhow!("the command encoder is not a recording Vulkan encoder"));
    }
    let commands = encoder.finish();
    let _submit_guard = ctx.submit_lock.lock().unwrap();
    if let Some(fence) = fence {
        fence.signal_on_next_submit(ctx)?;
    }
    Ok(ctx.queue.submit([commands]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two barriers are each other's inverse, so a slot's layout and
    /// owner after acquire + release are what they were before.
    #[test]
    fn acquire_and_release_are_inverses() {
        let family = 3;
        let (_, _, a) = ownership_barrier(Transfer::Acquire, vk::Image::null(), family);
        let (_, _, r) = ownership_barrier(Transfer::Release, vk::Image::null(), family);
        assert_eq!(a.old_layout, r.new_layout);
        assert_eq!(a.new_layout, r.old_layout);
        assert_eq!(a.src_queue_family_index, r.dst_queue_family_index);
        assert_eq!(a.dst_queue_family_index, r.src_queue_family_index);
        assert_eq!(a.src_queue_family_index, vk::QUEUE_FAMILY_FOREIGN_EXT);
        assert_eq!(a.dst_queue_family_index, family);
    }

    /// The layout wgpu believes a `RENDER_ATTACHMENT`-only texture is in
    /// between uses is what the acquire produces and the release consumes.
    #[test]
    fn the_local_layout_is_wgpus_colour_target_layout() {
        let (_, _, a) = ownership_barrier(Transfer::Acquire, vk::Image::null(), 0);
        assert_eq!(a.new_layout, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
    }

    #[test]
    fn sync_mode_defaults_without_the_variable() {
        // The test environment does not set CAMELLIA_GPU_SYNC.
        assert_eq!(SyncMode::from_env(SyncMode::CpuWait), SyncMode::CpuWait);
        assert_eq!(SyncMode::from_env(SyncMode::Semaphore), SyncMode::Semaphore);
    }
}
