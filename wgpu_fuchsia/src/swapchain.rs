// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! One window's images (§4.1 `swapchain.rs`): a sysmem collection shared with
//! Flatland, imported as wgpu textures, cycled by [`SlotModel`].
//!
//! A frame is `acquire` -> (the caller renders into `Frame::view` and
//! submits) -> `submit` -> (the caller presents `index` with the returned
//! acquire fence) -> `presented` ... `released` when Flatland's release fence
//! for it fires. The swapchain does not talk to Flatland beyond registering
//! the collection: creating images, presenting and watching release fences
//! stay with the runtime's present loop, shared with the CPU path.

use crate::context::GpuContext;
use crate::slots::{SlotError, SlotModel, SlotState};
use crate::sync::{AcquireFence, SyncMode, Transfer, submit_transfer};
use crate::vulkan_import::ImportedCollection;
use fidl_fuchsia_ui_composition as fland;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Images per swapchain: one on screen, one queued, one rendering (the CPU
/// path's `RENDER_BUFFER_COUNT`, for the same reason).
pub const IMAGE_COUNT: u32 = 3;

/// The longest the CPU waits for a frame in [`SyncMode::CpuWait`]; past it
/// the frame is presented anyway and the wait is reported (a GPU that takes
/// this long has bigger problems than one torn frame).
const CPU_WAIT_LIMIT: Duration = Duration::from_secs(1);

pub struct SwapchainConfig<'a> {
    pub width: u32,
    pub height: u32,
    pub sync: SyncMode,
    /// The compositor to share the images with; `None` in tests.
    pub flatland: Option<&'a fland::AllocatorProxy>,
    /// sysmem's name for the collection (shows in `ffx profile memory`).
    pub name: &'a str,
}

#[derive(Debug)]
pub enum AcquireError {
    /// The render does not fit the images: rebuild them.
    Outdated,
    /// Every image is in use; try after the next release.
    NoFreeImage,
    /// The ownership transfer could not be submitted.
    Gpu(String),
}

impl std::fmt::Display for AcquireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AcquireError::Outdated => write!(f, "swapchain outdated"),
            AcquireError::NoFreeImage => write!(f, "no free swapchain image"),
            AcquireError::Gpu(e) => write!(f, "GPU: {e}"),
        }
    }
}

impl std::error::Error for AcquireError {}

/// An image handed to a render.
pub struct Frame {
    pub index: usize,
    pub view: wgpu::TextureView,
    /// Buffer age (`slots::Acquired::age`).
    pub age: u8,
}

/// What a present of a submitted frame needs.
pub struct Submitted {
    pub index: usize,
    /// For `PresentArgs.acquire_fences`; `None` in [`SyncMode::CpuWait`]
    /// (the frame is already complete).
    pub acquire_fence: Option<zx::Event>,
    /// How long the CPU waited for the GPU (`CpuWait` only), for the
    /// watchdog: every legitimate block is one of its inputs.
    pub cpu_wait: Option<Duration>,
}

pub struct GpuSwapchain {
    ctx: Arc<GpuContext>,
    images: ImportedCollection,
    import_token: Option<fland::BufferCollectionImportToken>,
    sync: SyncMode,
    state: Mutex<State>,
}

struct State {
    slots: SlotModel,
    /// Per slot: the acquire fence of its last submit, destroyed when the
    /// slot is next acquired (by then Flatland has waited on it).
    fences: Vec<Option<AcquireFence>>,
}

impl GpuSwapchain {
    /// Allocates and imports the images. The import waits for sysmem to
    /// allocate (`vkGetBufferCollectionPropertiesFUCHSIA` blocks), so it runs
    /// on a blocking thread, not on the caller's executor: the runtime's FIDL
    /// worker keeps serving input and presents meanwhile.
    pub async fn new(
        ctx: Arc<GpuContext>,
        config: SwapchainConfig<'_>,
    ) -> Result<GpuSwapchain, anyhow::Error> {
        let tokens = crate::sysmem::shared_collection(config.name, config.flatland).await?;
        let (import_ctx, vulkan_token) = (ctx.clone(), tokens.vulkan);
        let (width, height, format) = (config.width, config.height, ctx.format);
        let images = fuchsia_async::unblock(move || {
            ImportedCollection::new(&import_ctx, vulkan_token, width, height, IMAGE_COUNT, format)
        })
        .await?;
        let count = images.images.len();
        Ok(GpuSwapchain {
            ctx,
            images,
            import_token: tokens.import,
            sync: config.sync,
            state: Mutex::new(State {
                slots: SlotModel::new(count),
                fences: (0..count).map(|_| None).collect(),
            }),
        })
    }

    /// W4: whether a render of `width` x `height` fits the images (drawn at
    /// their top left; the compositor crops). An empty render fits nothing.
    pub fn fits(&self, width: u32, height: u32) -> bool {
        let (w, h) = self.size();
        width > 0 && height > 0 && width <= w && height <= h
    }

    /// The token for `Flatland.CreateImage(.., import_token, index, ..)`.
    pub fn import_token(&self) -> Option<&fland::BufferCollectionImportToken> {
        self.import_token.as_ref()
    }

    pub fn image_count(&self) -> usize {
        self.images.images.len()
    }

    /// M1: the device memory the images hold, summed: the window's own
    /// figure, for its Inspect. (The System Monitor reads sysmem's account
    /// instead since step 5, which covers every buffer an app allocates;
    /// memory attribution charges these pages to sysmem's pool.)
    pub fn buffer_bytes(&self) -> u64 {
        self.images.images.iter().map(|i| i.bytes).sum()
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.images.format
    }

    pub fn size(&self) -> (u32, u32) {
        (self.images.width, self.images.height)
    }

    pub fn sync_mode(&self) -> SyncMode {
        self.sync
    }

    /// The image `index`'s texture, for read-back in tests.
    pub fn texture(&self, index: usize) -> Option<&wgpu::Texture> {
        self.images.images.get(index).map(|i| &i.texture)
    }

    /// The raw image, for tests that play the foreign consumer.
    pub fn raw_image(&self, index: usize) -> Option<ash::vk::Image> {
        self.images.images.get(index).map(|i| i.raw)
    }

    pub fn context(&self) -> &Arc<GpuContext> {
        &self.ctx
    }

    /// Reserves an image for a `width` x `height` render, taking it back from
    /// Flatland if Flatland had it.
    pub fn acquire(&self, width: u32, height: u32) -> Result<Frame, AcquireError> {
        if !self.fits(width, height) {
            return Err(AcquireError::Outdated);
        }
        let mut state = self.state.lock().unwrap();
        let next = state.slots.peek().map_err(|e| match e {
            SlotError::NoFreeSlot => AcquireError::NoFreeImage,
            other => AcquireError::Gpu(other.to_string()),
        })?;
        self.take(&mut state, next.index)
    }

    /// [`Self::acquire`] of image `index`, which the caller's own pool chose
    /// and which must be free.
    pub fn acquire_at(&self, index: usize, width: u32, height: u32) -> Result<Frame, AcquireError> {
        if !self.fits(width, height) {
            return Err(AcquireError::Outdated);
        }
        let mut state = self.state.lock().unwrap();
        self.take(&mut state, index)
    }

    fn take(&self, state: &mut State, index: usize) -> Result<Frame, AcquireError> {
        let next = state.slots.peek_index(index).map_err(|e| AcquireError::Gpu(e.to_string()))?;
        // Take it back from Flatland before committing: a failed submit then
        // leaves the slot exactly as it was (free, foreign).
        if next.transfer_from_foreign {
            submit_transfer(&self.ctx, Transfer::Acquire, self.images.images[index].raw, None)
                .map_err(|e| AcquireError::Gpu(e.to_string()))?;
        }
        let acquired =
            state.slots.acquire_index(index).map_err(|e| AcquireError::Gpu(e.to_string()))?;
        if let Some(fence) = state.fences[index].take() {
            fence.destroy(&self.ctx);
        }
        Ok(Frame { index, view: self.images.images[index].view.clone(), age: acquired.age })
    }

    /// The render into `frame` was submitted: release the image to Flatland
    /// and return what the present needs.
    pub fn submit(&self, frame: Frame) -> Result<Submitted, anyhow::Error> {
        let index = frame.index;
        drop(frame);
        let (submission, acquire_fence) = {
            let mut state = self.state.lock().unwrap();
            match state.slots.state(index) {
                Some(SlotState::Acquired) => {}
                Some(found) => {
                    return Err(SlotError::WrongState {
                        index,
                        expected: SlotState::Acquired,
                        found,
                    }
                    .into());
                }
                None => return Err(SlotError::OutOfRange { index }.into()),
            }
            let mut fence = match self.sync {
                SyncMode::Semaphore => match AcquireFence::new(&self.ctx) {
                    Ok(f) => Some(f),
                    Err(e) => {
                        let _ = state.slots.abandon(index);
                        return Err(e);
                    }
                },
                SyncMode::CpuWait => None,
            };
            let submission = match submit_transfer(
                &self.ctx,
                Transfer::Release,
                self.images.images[index].raw,
                fence.as_ref(),
            ) {
                Ok(submission) => submission,
                Err(e) => {
                    // Nothing was submitted: the image is still ours (not handed
                    // to Flatland), so the slot goes back as abandoned -- a later
                    // recycle of an acquired slot would be refused and strand it.
                    let _ = state.slots.abandon(index);
                    if let Some(fence) = fence {
                        fence.discard_unsubmitted(&self.ctx);
                    }
                    return Err(e);
                }
            };
            if let Some(fence) = fence.as_mut() {
                fence.submitted_in(submission.clone());
            }
            // Store the fence in `state.fences[index]` before any fallible
            // operation (e.g. `duplicate_handle`) so `Drop`/next `take` owns
            // its Vulkan semaphore cleanup.
            state.fences[index] = fence;
            state.slots.submitted(index)?;
            let acquire_fence = match &state.fences[index] {
                Some(f) => Some(f.event.duplicate_handle(zx::Rights::SAME_RIGHTS)?),
                None => None,
            };
            (submission, acquire_fence)
        };
        // Wait outside `self.state` so the FIDL worker thread is not blocked
        // from calling `released()`/`recycle()`/`free_images()`.
        let cpu_wait = match self.sync {
            SyncMode::Semaphore => None,
            SyncMode::CpuWait => {
                let start = Instant::now();
                let waited = self.ctx.device.poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(CPU_WAIT_LIMIT),
                });
                if let Err(e) = waited {
                    log::warn!("wgpu_fuchsia: waiting for frame {index}: {e}");
                }
                Some(start.elapsed())
            }
        };
        Ok(Submitted { index, acquire_fence, cpu_wait })
    }

    /// The render into `frame` was never submitted.
    pub fn abandon(&self, frame: Frame) {
        let _ = self.state.lock().unwrap().slots.abandon(frame.index);
    }

    /// A present named `index`.
    pub fn presented(&self, index: usize) -> Result<(), SlotError> {
        self.state.lock().unwrap().slots.presented(index)
    }

    /// A submitted frame will not be presented.
    pub fn discard(&self, index: usize) -> Result<(), SlotError> {
        self.state.lock().unwrap().slots.discard(index)
    }

    /// Flatland's release fence for `index` fired.
    pub fn released(&self, index: usize) -> Result<(), SlotError> {
        self.state.lock().unwrap().slots.released(index)
    }

    /// The caller's pool freed `index` (released by Flatland, or a frame
    /// that will never be presented).
    pub fn recycle(&self, index: usize) -> Result<(), SlotError> {
        self.state.lock().unwrap().slots.recycle(index)
    }

    /// Images free for the next acquire (the present loop's render gate).
    pub fn free_images(&self) -> usize {
        self.state.lock().unwrap().slots.count_in(crate::slots::SlotState::Free)
    }
}

impl Drop for GpuSwapchain {
    fn drop(&mut self) {
        let fences: Vec<_> = self.state.get_mut().unwrap().fences.drain(..).flatten().collect();
        for fence in fences {
            fence.destroy(&self.ctx);
        }
    }
}
