// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! W3: GPU rendering (`documentation/w0_w3a_wgpu_backend.md` §4.3), compiled
//! into the `gpu` and `cpu+gpu` builds of the runtime only.
//!
//! - [`install`] opens the process's device (`wgpu_fuchsia::GpuContext`) and
//!   hands it to iced_wgpu's Fuchsia hook. A `gpu` build that cannot open one
//!   panics, loudly naming why; a `cpu+gpu` build logs one WARN and installs
//!   nothing, so iced_renderer's fallback compositor uses tiny-skia and every
//!   surface is allocated as the CPU path's.
//! - With a context installed, `FuchsiaSurface::new` allocates swapchain
//!   images instead of VMOs (surface.rs), and [`register_view`] gives iced a
//!   frame source over the window's surface, beside softbuffer's provider.
//!   The present loop is the CPU path's, unchanged: a GPU frame reaches it as
//!   a `PresentFrame` with the buffer index, and its acquire fence waits in
//!   the surface until `present_direct` hands it to Flatland.

use crate::surface::FuchsiaSurface;
use crate::window_loop::WindowTx;
use crate::{Message, PresentRequest};
use iced_wgpu::window::fuchsia as hook;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use wgpu_fuchsia::{GpuContext, GpuSwapchain, SyncMode};

static CONTEXT: OnceLock<Arc<GpuContext>> = OnceLock::new();

/// The installed device, if any. `None` means every surface is a CPU one.
pub fn context() -> Option<Arc<GpuContext>> {
    CONTEXT.get().cloned()
}

/// How frames are handed over (§4.5): the submit signals the present's
/// acquire fence, no CPU wait (on screen on FEMU, W3). `CAMELLIA_GPU_SYNC=cpu`
/// in a manifest's `program.environ` falls back to waiting on the CPU and
/// presenting with no fence, correct on any driver.
pub fn sync_mode() -> SyncMode {
    static MODE: OnceLock<SyncMode> = OnceLock::new();
    *MODE.get_or_init(|| SyncMode::from_env(SyncMode::Semaphore))
}

/// W5: which devices this process may render on. The gpu-only build takes
/// whatever there is (it has no fallback); a cpu+gpu build takes hardware
/// GPUs only, unless its manifest sets `CAMELLIA_GPU_ALLOW_SOFTWARE=1` (the
/// GPU test fixtures, so the wgpu path is exercised on FEMU's SwiftShader).
pub fn device_policy() -> (wgpu_fuchsia::DevicePolicy, &'static str) {
    use wgpu_fuchsia::DevicePolicy::*;
    if cfg!(feature = "gpu_required") {
        (AnyDevice, "gpu-only build: any device")
    } else if matches!(std::env::var("CAMELLIA_GPU_ALLOW_SOFTWARE").as_deref(), Ok("1")) {
        (AnyDevice, "CAMELLIA_GPU_ALLOW_SOFTWARE=1: any device")
    } else {
        (HardwareOnly, "cpu+gpu: hardware GPUs only")
    }
}

/// Opens the device and installs it, before the first window. Records
/// `root/render/{backend, policy}` (`wgpu` or `tiny_skia`; and why
/// tiny-skia, `fallback_reason`) and, with a device,
/// `root/render/gpu/{device, kind, driver, format, sync}`. Every step of the
/// decision is logged (W5): the adapters seen and what each is, the policy,
/// and the outcome.
pub async fn install(root: &fuchsia_inspect::Node) {
    let render = root.create_child("render");
    let (policy, policy_why) = device_policy();
    log::info!("W5: GPU device policy: {policy_why}");
    render.record_string("policy", policy_why);
    // `camellia_gpu_validation = true` (GN): the Khronos validation layer.
    match GpuContext::with_policy(policy, cfg!(feature = "vk_validation")).await {
        Ok(context) => {
            let kind = match context.kind() {
                wgpu_fuchsia::DeviceKind::Hardware => "hardware".to_string(),
                wgpu_fuchsia::DeviceKind::Software(why) => format!("software ({why})"),
            };
            log::info!(
                "W5: rendering with wgpu on '{}' ({kind}), format {:?}, sync {:?}",
                context.info.name,
                context.format,
                sync_mode()
            );
            hook::set_context(hook::GpuContext {
                instance: context.instance.clone(),
                adapter: context.adapter.clone(),
                device: context.device.clone(),
                queue: context.queue.clone(),
                format: context.format,
            });
            render.record_string("backend", "wgpu");
            render.record_child("gpu", |gpu| {
                gpu.record_string("device", &context.info.name);
                gpu.record_string("kind", &kind);
                gpu.record_string(
                    "driver",
                    format!("{} {}", context.info.driver, context.info.driver_info),
                );
                gpu.record_string("format", format!("{:?}", context.format));
                gpu.record_string("sync", format!("{:?}", sync_mode()));
            });
            let _ = CONTEXT.set(Arc::new(context));
        }
        Err(why) => {
            if cfg!(feature = "gpu_required") {
                panic!("no usable Vulkan device for a gpu build: {why}");
            }
            log::warn!("W5: rendering with tiny-skia: {why}");
            render.record_string("backend", "tiny_skia");
            render.record_string("fallback_reason", why.to_string());
        }
    }
    root.record(render);
}

/// A GPU surface's images: the swapchain and each image's pending acquire
/// fence (set at submit, taken by the present).
pub struct GpuImages {
    pub swapchain: Arc<GpuSwapchain>,
    fences: Vec<Option<zx::Event>>,
}

impl GpuImages {
    pub fn new(swapchain: Arc<GpuSwapchain>, count: usize) -> Self {
        GpuImages { swapchain, fences: (0..count).map(|_| None).collect() }
    }

    pub fn set_fence(&mut self, index: usize, fence: Option<zx::Event>) {
        if let Some(slot) = self.fences.get_mut(index) {
            *slot = fence;
        }
    }

    pub fn take_fence(&mut self, index: usize) -> Option<zx::Event> {
        self.fences.get_mut(index).and_then(Option::take)
    }
}

/// The render in flight: which swapchain its image belongs to, and the
/// surface generation it was acquired in.
struct InFlight {
    swapchain: Arc<GpuSwapchain>,
    generation: u64,
    width: u32,
    height: u32,
}

/// iced's frame source for one window: images from its surface's pool.
struct WindowFrames {
    surface: Arc<Mutex<FuchsiaSurface>>,
    buffer_freed: Arc<Condvar>,
    tx: WindowTx,
    wait: std::time::Duration,
    in_flight: Mutex<Option<InFlight>>,
}

impl hook::FrameSource for WindowFrames {
    fn acquire(&self, width: u32, height: u32) -> Result<hook::AcquiredFrame, hook::AcquireError> {
        let surface = self.surface.lock().unwrap();
        // B28: wait briefly for a free image, as a swapchain acquire does; the
        // wait ends at once if the size stops fitting (a rebuild is coming).
        let (mut surface, waited) =
            crate::acquire::wait_until(surface, &self.buffer_freed, self.wait, |s| {
                s.has_free_buffer() || !s.gpu_fits(width, height)
            });
        if waited != crate::acquire::Waited::NotNeeded {
            surface.note_acquire_wait(waited.elapsed());
        }
        match surface.acquire_gpu(width, height) {
            Ok((frame, swapchain)) => {
                // W4: the image may be the envelope; iced draws at its top
                // left and `present_direct` crops to the render's size.
                let (image_width, image_height) = swapchain.size();
                *self.in_flight.lock().unwrap() =
                    Some(InFlight { swapchain, generation: surface.generation, width, height });
                Ok(hook::AcquiredFrame {
                    index: frame.index,
                    view: frame.view,
                    age: frame.age,
                    width: image_width,
                    height: image_height,
                })
            }
            Err(why) => {
                log::debug!("W3: no GPU image for a {width}x{height} render: {why}");
                drop(surface);
                // B16a: nothing was paid; the loop must ask again.
                self.tx.send(Message::FrameDropped);
                Err(hook::AcquireError::Skipped)
            }
        }
    }

    fn present(&self, frame: hook::AcquiredFrame) {
        let Some(in_flight) = self.in_flight.lock().unwrap().take() else {
            log::warn!("W3: a GPU frame was presented without an acquire");
            self.tx.send(Message::FrameDropped);
            return;
        };
        let index = frame.index;
        // Outside the surface lock: a CPU wait must not hold up the worker's
        // releases.
        let submitted = in_flight.swapchain.submit(wgpu_fuchsia::Frame {
            index,
            view: frame.view,
            age: frame.age,
        });
        let mut surface = self.surface.lock().unwrap();
        if surface.generation != in_flight.generation {
            // The surface was rebuilt under the render: its image belongs to a
            // retired swapchain, and this index means something else now.
            drop(surface);
            self.tx.send(Message::FrameDropped);
            return;
        }
        match submitted {
            Ok(submitted) => {
                if let Some(waited) = submitted.cpu_wait {
                    surface.note_acquire_wait(waited);
                }
                surface.set_acquire_fence(index, submitted.acquire_fence);
                let generation = surface.generation;
                drop(surface);
                self.tx.send(Message::PresentFrame(PresentRequest {
                    buffer_index: index,
                    width: in_flight.width,
                    height: in_flight.height,
                    generation,
                }));
            }
            Err(e) => {
                log::warn!("W3: submitting GPU frame {index}: {e:#}");
                surface.release_by_index(index);
                drop(surface);
                self.tx.send(Message::FrameDropped);
            }
        }
    }
}

/// Registers iced's frame source for the window whose `ViewRef` koid is
/// `koid`. A no-op without a context (the window is a CPU one).
pub fn register_view(
    koid: u64,
    surface: Arc<Mutex<FuchsiaSurface>>,
    buffer_freed: Arc<Condvar>,
    tx: WindowTx,
) {
    if context().is_none() {
        return;
    }
    hook::register_view(
        koid,
        Arc::new(WindowFrames {
            surface,
            buffer_freed,
            tx,
            wait: crate::acquire::policy_from_env().wait,
            in_flight: Mutex::new(None),
        }),
    );
}

pub fn unregister_view(koid: u64) {
    hook::unregister_view(koid);
}
