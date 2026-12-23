// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use crate::damage::{BufferHistory, DamageSet, DamageStats, RenderTarget, Slot, copy_segments};
use crate::metrics::{DamageInspect, PoolAccounting, PoolCarry, PoolInspect};
use crate::render_size::RenderSize;
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::SizeU;
use fidl_fuchsia_ui_composition as flatland;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use mapped_vmo::Mapping;

// Triple-buffered: compositor scanning out frame N, client rendering N+1, one in
// flight. Two buffers starves the copy path (a padded-stride frame reuses the
// provider-acquired buffer, and the release fence for the on-screen buffer only
// frees its predecessor on the *next* present) — see winit_fuchsia_runtime README
// and ROADMAP B10.
pub const RENDER_BUFFER_COUNT: usize = 3;

pub struct Buffer {
    /// B29: shared, so a render on the winit thread can hold the mapping its
    /// raw pointer points into (softbuffer's `FuchsiaBufferInfo.keep_alive`)
    /// for as long as it renders, whatever the pool does meanwhile.
    /// `None` for a GPU surface (W3): its images are swapchain textures,
    /// never mapped into this process.
    pub mapping: Option<std::sync::Arc<Mapping>>,
    /// B29: the mapping's base address, taken once while the `Mapping` was
    /// still owned (`SharedBuffer::as_ptr_len` needs `&mut`, which an `Arc`
    /// cannot give). A mapping never moves, so this is the pointer the
    /// zero-copy path renders through for the buffer's whole life. An address
    /// rather than a pointer so the surface stays `Send`.
    pub base_addr: usize,
    /// B14: the buffer's VMO and negotiated coherency domain, for the cache
    /// clean after CPU writes (a no-op on x64).
    pub cleaner: Option<camellia_coherency::Cleaner>,
    pub content_id: flatland::ContentId,
    pub in_use: bool,
}

/// B11: how a surface came to be its current logical size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeChange {
    /// The size was served from the existing envelope — no sysmem, no VMOs, no
    /// new images. Six Flatland calls for a three-buffer pool.
    Fit,
    /// The envelope had to grow; the caller must rebuild the surface.
    Grow { width: u32, height: u32 },
}

pub struct FuchsiaSurface {
    pub buffers: Vec<Buffer>,
    /// **Logical** size — what the application, the layout, the input path and
    /// the window manager believe (B10.1's seam; see `render_size.rs`). Never
    /// padded. Kept under the names `width`/`height` because every consumer
    /// outside this crate means the logical size and nothing else.
    pub width: u32,
    pub height: u32,
    pub stride_bytes: usize,
    /// B10.1: the packed width tiny-skia rasterizes at, derived from the stride
    /// sysmem returned. `>= width`; equal when the width needed no padding.
    pub sizes: RenderSize,
    /// B11: the **allocated** extent. `>= (width, height)`; a resize that fits
    /// inside it costs no allocation. Equal to the logical size when the
    /// envelope is disabled, which is B10.1's policy exactly.
    pub envelope_width: u32,
    pub envelope_height: u32,
    /// B16c: which buffer collection this is. A frame rendered into a previous
    /// generation cannot be presented — its buffer belongs to a retired
    /// surface — and this is what distinguishes that from a frame that is
    /// merely the wrong *size*, which can be stretched.
    pub generation: u64,
    /// **B16c diagnostic.** What the render gate saw the last time it
    /// authorised an injection, so an acquire failure on the winit thread can
    /// be compared against the worker thread's view. Answers the one question
    /// the counters cannot: did a free buffer disappear between the check and
    /// the acquire, or was the gate wrong about it being free at all?
    pub gate_in_use: usize,
    pub gate_flagged: usize,
    pub gate_generation: u64,
    pub gate_seq: u64,
    /// Acquire failures observed, for rate-limiting the diagnostic log.
    pub acquire_fail_seq: u64,
    pub next_index: usize,
    pub last_acquired_index: Option<usize>,
    /// Pure buffer-pool bookkeeping (ROADMAP A10). Carried across resize rebuilds
    /// so cumulative counters and the high-water mark survive the generation
    /// reset. Both threads mutate it only under the surface mutex.
    pub accounting: PoolAccounting,
    /// Inspect handles mirroring `accounting` into the component diagnostics tree
    /// (`ffx inspect`). `None` only transiently while being moved into a rebuilt
    /// surface, or if Inspect was not wired (tests).
    pub pool_inspect: Option<PoolInspect>,
    /// B17: per-buffer age + copy-debt ledger. Deliberately **not** carried
    /// across a rebuild -- a fresh collection is blank, so every buffer must
    /// report age 0 until it has been written (B10.4's rule).
    pub history: BufferHistory,
    /// B17 cumulative counters, carried across rebuilds with their Inspect
    /// handles.
    pub damage_stats: DamageStats,
    pub damage_inspect: Option<DamageInspect>,
    /// B14: the collection's negotiated coherency domain.
    pub domain: camellia_coherency::Domain,
    /// W3: this surface's images are a GPU swapchain's, not mapped VMOs.
    #[cfg(feature = "gpu")]
    pub gpu: Option<crate::gpu::GpuImages>,
}

impl FuchsiaSurface {
    pub async fn new(
        flatland: &flatland::FlatlandProxy,
        allocator: &flatland::AllocatorProxy,
        width: u32,
        height: u32,
        envelope_width: u32,
        envelope_height: u32,
        generation: u64,
        first_content_id: u64,
        carry: PoolCarry,
    ) -> Result<Self, anyhow::Error> {
        // W3: with a GPU context installed, the window's images come from a
        // wgpu swapchain; W4: allocated at the envelope, as the VMOs are.
        #[cfg(feature = "gpu")]
        if let Some(context) = crate::gpu::context() {
            return Self::new_gpu(
                flatland,
                allocator,
                width,
                height,
                envelope_width,
                envelope_height,
                generation,
                first_content_id,
                carry,
                context,
            )
            .await;
        }
        // B11: the VMOs are allocated at the **envelope**, and the images are
        // created at the envelope too, so a later resize that fits can be served
        // by re-cropping rather than reallocating. B10.1's sample region stops
        // being the identity here and starts being load-bearing.
        let envelope_width = envelope_width.max(width);
        let envelope_height = envelope_height.max(height);
        let mut buffer_allocator = BufferCollectionAllocator::new(
            envelope_width,
            envelope_height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            RENDER_BUFFER_COUNT,
        )
        .map_err(|e| anyhow::anyhow!("new: {e}"))?;

        buffer_allocator
            .set_name(100, "WinitFuchsiaSurface")
            .map_err(|e| anyhow::anyhow!("set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow::anyhow!("duplicate_token: {e}"))?;

        let tokens = BufferCollectionTokenPair::new();
        let args = flatland::RegisterBufferCollectionArgs {
            export_token: Some(tokens.export_token),
            buffer_collection_token2: Some(scenic_token),
            ..Default::default()
        };

        allocator
            .register_buffer_collection(args)
            .await?
            .map_err(|e| anyhow::anyhow!("register: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow::anyhow!("allocate: {e}"))?;

        let raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow::anyhow!("no buffers"))?;

        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow::anyhow!("missing settings"))?;
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1);
        // B14: what sysmem negotiated -- the fact the cache policy turns on.
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("client surface", domain);
        // B10.1: one arithmetic, in `render_size.rs`, so the stride and the
        // width tiny-skia renders at cannot disagree — and so both are testable
        // off-device.
        // The stride belongs to the *envelope*, because that is what was
        // allocated; the render width follows it (the seam's forced identity),
        // and the logical size is only ever a crop of the result.
        let stride_bytes =
            crate::render_size::stride_bytes_for(envelope_width, min_bytes_per_row, divisor);
        let sizes = RenderSize::new(width, height, stride_bytes);
        debug_assert!(sizes.invariants_hold(), "render-size seam violated: {sizes:?}");
        if !sizes.zero_copy {
            log::warn!(
                "B10.1: stride {stride_bytes} for a {width}px window is not a whole number of \
                 pixels; falling back to the single-copy path"
            );
        }
        // The mapping spans the whole envelope, not the logical height: a later
        // fit-resize may grow the window vertically without reallocating, and
        // the renderer would then write past the end of a logical-height map.
        let vmo_size = stride_bytes
            .checked_mul(envelope_height as usize)
            .ok_or_else(|| anyhow::anyhow!("surface VMO size overflow"))?;

        // B27: every image created by this call, so a failure part-way through
        // can release them rather than leave them registered with Flatland.
        let mut created: Vec<flatland::ContentId> = Vec::with_capacity(raw_buffers.len());
        // M1: what sysmem actually gave, which may exceed `vmo_size`.
        let mut buffer_bytes = 0u64;
        // A closure rather than a helper so the sysmem2 buffer type never has
        // to be named (it is not a direct dependency; see CLAUDE.md).
        let result = (|| -> Result<Vec<Buffer>, anyhow::Error> {
            let mut buffers = Vec::with_capacity(raw_buffers.len());
            for (idx, vmo_buffer) in raw_buffers.into_iter().enumerate() {
                let usable_start = vmo_buffer.vmo_usable_start.unwrap_or(0);
                if usable_start != 0 {
                    anyhow::bail!(
                        "buffer {idx} has non-zero vmo_usable_start ({usable_start}); unsupported"
                    );
                }
                let vmo =
                    vmo_buffer.vmo.ok_or_else(|| anyhow::anyhow!("buffer {idx} missing vmo"))?;
                let actual_size =
                    vmo.get_size().map_err(|e| anyhow::anyhow!("buffer {idx} get_size: {e}"))?;
                if actual_size < vmo_size as u64 {
                    anyhow::bail!("buffer {idx} VMO size {actual_size} < required {vmo_size}");
                }
                buffer_bytes += actual_size;

                let mut mapping = Mapping::create_from_vmo(
                    &vmo,
                    vmo_size,
                    zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
                )
                .map_err(|e| anyhow::anyhow!("mmap buffer {idx}: {e}"))?;

                let content_id = flatland::ContentId { value: first_content_id + idx as u64 };

                let image_props = flatland::ImageProperties {
                    size: Some(SizeU { width: envelope_width, height: envelope_height }),
                    ..Default::default()
                };

                let import_token = duplicate_import_token(&tokens.import_token)?;
                flatland.create_image(&content_id, import_token, idx as u32, &image_props)?;
                created.push(content_id);
                flatland.set_image_destination_size(&content_id, &SizeU { width, height })?;
                // B10.1 authored this call; B11 is what makes it matter.
                //
                // Under B10.1's policy this was the identity: the image was declared
                // at the logical width so the padding lived in the collection's row
                // stride, which Scenic skips. Under B11 the image is the envelope,
                // so this crop is the only thing keeping the unused right and bottom
                // of the buffer off the screen.
                flatland.set_image_sample_region(
                    &content_id,
                    &fidl_fuchsia_math::RectF {
                        x: 0.0,
                        y: 0.0,
                        width: width as f32,
                        height: height as f32,
                    },
                )?;
                // SrcOver, not Src (C2 §2a, finally verified 2026-08-26).
                //
                // `Src` **replaces** the destination, so a fully transparent client
                // pixel writes (0,0,0,0) into the framebuffer and displays as
                // **black** rather than letting the desktop through. Since C6 gave
                // libcosmic apps their own rounded corners, every CSD window has
                // transparent corner pixels, and with `Src` they showed as black
                // squares outside the accent ring — invisible while the desktop was
                // also black, obvious the moment it became mid grey.
                //
                // For genuinely opaque content the two modes are identical
                // (alpha = 255 makes SrcOver degenerate to Src), so this costs only
                // the blend itself, and correctness is not something a client
                // runtime should trade for it: the toolkit decides what it paints,
                // and it is now free to paint transparency.
                flatland.set_image_blending_function(&content_id, flatland::BlendMode::SrcOver)?;

                let base_addr = mapping.as_ptr_len().0 as usize;
                buffers.push(Buffer {
                    base_addr,
                    cleaner: Some(camellia_coherency::Cleaner::new(vmo, domain)),
                    mapping: Some(std::sync::Arc::new(mapping)),
                    content_id,
                    in_use: false,
                });
            }
            Ok(buffers)
        })();
        let buffers = match result {
            Ok(buffers) => buffers,
            Err(e) => {
                for id in &created {
                    let _ = flatland.release_image(id);
                }
                return Err(e);
            }
        };

        // Seed accounting for this (possibly rebuilt) generation: cumulative
        // totals and the high-water mark carry over; live occupancy starts at 0
        // (all buffers are fresh and free). `flush_on_rebuild` was applied by the
        // caller before it moved the accounting here.
        let mut accounting = carry.accounting;
        accounting.pool_size = RENDER_BUFFER_COUNT;
        accounting.buffer_bytes = buffer_bytes;
        accounting.in_use = 0;
        let surface = Self {
            buffers,
            width,
            height,
            stride_bytes,
            next_index: 0,
            last_acquired_index: None,
            sizes,
            accounting,
            pool_inspect: carry.inspect,
            envelope_width,
            envelope_height,
            generation,
            gate_in_use: 0,
            gate_flagged: 0,
            gate_generation: generation,
            gate_seq: 0,
            acquire_fail_seq: 0,
            history: BufferHistory::new(RENDER_BUFFER_COUNT),
            damage_stats: carry.damage_stats,
            damage_inspect: carry.damage_inspect,
            domain,
            #[cfg(feature = "gpu")]
            gpu: None,
        };
        surface.publish_domain();
        surface.sync_pool_inspect();
        surface.sync_damage_inspect();
        Ok(surface)
    }

    /// W3: a surface whose images are a wgpu swapchain's
    /// (`documentation/w0_w3a_wgpu_backend.md` §4.3), sized exactly to the
    /// envelope (W4). Everything that is about buffers rather than pixels -- the
    /// pool, its accounting and Inspect, release fences, generations,
    /// retirement, parking -- is the CPU path's, unchanged; only the
    /// allocation and the acquire differ.
    #[cfg(feature = "gpu")]
    async fn new_gpu(
        flatland: &flatland::FlatlandProxy,
        allocator: &flatland::AllocatorProxy,
        width: u32,
        height: u32,
        envelope_width: u32,
        envelope_height: u32,
        generation: u64,
        first_content_id: u64,
        carry: PoolCarry,
        context: std::sync::Arc<wgpu_fuchsia::GpuContext>,
    ) -> Result<Self, anyhow::Error> {
        let envelope_width = envelope_width.max(width);
        let envelope_height = envelope_height.max(height);
        let swapchain = wgpu_fuchsia::GpuSwapchain::new(
            context,
            wgpu_fuchsia::SwapchainConfig {
                width: envelope_width,
                height: envelope_height,
                sync: crate::gpu::sync_mode(),
                flatland: Some(allocator),
                name: "WinitFuchsiaGpuSurface",
            },
        )
        .await?;
        let import_token = swapchain
            .import_token()
            .ok_or_else(|| anyhow::anyhow!("GPU swapchain has no Flatland import token"))?;
        let count = swapchain.image_count();
        let mut buffers = Vec::with_capacity(count);
        for idx in 0..count {
            let content_id = flatland::ContentId { value: first_content_id + idx as u64 };
            let image_props = flatland::ImageProperties {
                size: Some(SizeU { width: envelope_width, height: envelope_height }),
                ..Default::default()
            };
            let result = duplicate_import_token(import_token).and_then(|token| {
                flatland.create_image(&content_id, token, idx as u32, &image_props)?;
                // SrcOver, as the CPU path (C2 §2a): transparent corners.
                flatland.set_image_blending_function(&content_id, flatland::BlendMode::SrcOver)?;
                Ok(())
            });
            if let Err(e) = result {
                for b in &buffers {
                    let b: &Buffer = b;
                    let _ = flatland.release_image(&b.content_id);
                }
                return Err(e);
            }
            buffers.push(Buffer {
                mapping: None,
                base_addr: 0,
                cleaner: None,
                content_id,
                in_use: false,
            });
        }
        log::info!(
            "W3: GPU surface {width}x{height} in a {envelope_width}x{envelope_height} envelope, \
             {count} images of {:?}, sync {:?}",
            swapchain.format(),
            swapchain.sync_mode()
        );
        // The envelope's row, so `RenderSize::render_width` (what
        // `envelope_fits` reads) is the image's width, as for VMOs.
        let stride_bytes = envelope_width as usize * 4;
        let mut accounting = carry.accounting;
        accounting.pool_size = count;
        accounting.buffer_bytes = swapchain.buffer_bytes();
        accounting.in_use = 0;
        let surface = Self {
            buffers,
            width,
            height,
            stride_bytes,
            next_index: 0,
            last_acquired_index: None,
            sizes: RenderSize::new(width, height, stride_bytes),
            accounting,
            pool_inspect: carry.inspect,
            envelope_width,
            envelope_height,
            generation,
            gate_in_use: 0,
            gate_flagged: 0,
            gate_generation: generation,
            gate_seq: 0,
            acquire_fail_seq: 0,
            history: BufferHistory::new(count),
            damage_stats: carry.damage_stats,
            damage_inspect: carry.damage_inspect,
            // Device memory, never touched by this process's CPU.
            domain: camellia_coherency::Domain::Inaccessible,
            gpu: Some(crate::gpu::GpuImages::new(std::sync::Arc::new(swapchain), count)),
        };
        surface.sync_pool_inspect();
        surface.sync_damage_inspect();
        Ok(surface)
    }

    /// W3/W4: whether a GPU render of `width` x `height` can be served now:
    /// it fits the swapchain's images (B16c: a render one size behind the
    /// window still fits, and is presented stretched).
    #[cfg(feature = "gpu")]
    pub fn gpu_fits(&self, width: u32, height: u32) -> bool {
        self.gpu.as_ref().is_some_and(|g| g.swapchain.fits(width, height))
    }

    /// W3: reserve a buffer for a GPU render. The pool picks the index, as it
    /// does for the CPU path, and the swapchain follows it.
    #[cfg(feature = "gpu")]
    pub fn acquire_gpu(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(wgpu_fuchsia::Frame, std::sync::Arc<wgpu_fuchsia::GpuSwapchain>), String> {
        if !self.gpu_fits(width, height) {
            self.note_size_reject();
            return Err(format!("{width}x{height} does not fit the swapchain's images"));
        }
        let swapchain = self.gpu.as_ref().map(|g| g.swapchain.clone()).unwrap();
        if self.acquire_next().is_none() {
            return Err("no buffers available".into());
        }
        let index = self.last_acquired_index.unwrap();
        match swapchain.acquire_at(index, width, height) {
            Ok(frame) => Ok((frame, swapchain)),
            Err(e) => {
                self.release_by_index(index);
                Err(e.to_string())
            }
        }
    }

    /// W3: the frame in buffer `index` was submitted; keep its acquire fence
    /// for the present.
    #[cfg(feature = "gpu")]
    pub fn set_acquire_fence(&mut self, index: usize, fence: Option<zx::Event>) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.set_fence(index, fence);
        }
    }

    /// W3: the pool freed buffer `index`; the swapchain's slot follows.
    #[cfg(feature = "gpu")]
    fn recycle_gpu(&mut self, index: usize) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.set_fence(index, None);
            if let Err(e) = gpu.swapchain.recycle(index) {
                log::warn!("W3: recycling GPU image {index}: {e}");
            }
        }
    }

    /// Take over the cumulative accounting, damage counters and Inspect
    /// handles of the surface this one replaces (ROADMAP A10 rebuild case),
    /// exactly as [`FuchsiaSurface::new`] seeds them from its carry. Used when
    /// the new surface is allocated before the old one is retired, so the
    /// carry can only be taken at the swap.
    pub fn adopt_carry(&mut self, carry: PoolCarry) {
        let mut accounting = carry.accounting;
        accounting.pool_size = self.accounting.pool_size;
        accounting.buffer_bytes = self.accounting.buffer_bytes;
        accounting.in_use = self.accounting.in_use;
        self.accounting = accounting;
        self.pool_inspect = carry.inspect;
        self.damage_stats = carry.damage_stats;
        self.damage_inspect = carry.damage_inspect;
        self.publish_domain();
        self.sync_pool_inspect();
        self.sync_damage_inspect();
    }

    /// B14: publish the negotiated domain as `buffer_pool/coherency_domain`.
    /// Set per allocation rather than per sync: it changes only with the
    /// collection.
    fn publish_domain(&self) {
        if let Some(inspect) = &self.pool_inspect {
            use fuchsia_inspect::Property as _;
            inspect.coherency_domain.set(self.domain.as_str());
        }
    }

    /// B14: clean the rows a zero-copy render wrote into buffer `index`
    /// (`damage`, in the rendered frame's coordinates; `None` = everything
    /// up to `rendered_height`), before the frame is presented. A no-op on
    /// x64 and for a CPU-domain collection.
    pub fn clean_after_render(
        &self,
        index: usize,
        damage: Option<&crate::damage::DamageSet>,
        rendered_height: u32,
    ) {
        let Some(buf) = self.buffers.get(index) else { return };
        let range = match damage {
            Some(d) => camellia_coherency::covering_range(
                self.stride_bytes,
                self.envelope_height,
                d.rects().iter().map(|r| (r.y, r.height)),
            ),
            None => camellia_coherency::row_range(
                self.stride_bytes,
                self.envelope_height,
                0,
                rendered_height,
            ),
        };
        if let Some(cleaner) = &buf.cleaner {
            cleaner.clean_range(range);
        }
    }

    /// Push the pure accounting counters into Inspect (no-op if not wired).
    fn sync_pool_inspect(&self) {
        if let Some(inspect) = &self.pool_inspect {
            inspect.sync(&self.accounting);
        }
    }

    /// Push the pure B17 damage counters into Inspect (no-op if not wired).
    pub fn sync_damage_inspect(&self) {
        if let Some(inspect) = &self.damage_inspect {
            inspect.sync(&self.damage_stats);
        }
    }

    /// True when this generation renders straight into its VMOs. Since B10.1
    /// this is the case for **every** window width, because the render width is
    /// defined from the stride rather than tested against it; it is false only
    /// if sysmem ever returns a stride that is not a whole number of pixels.
    pub fn is_zero_copy(&self) -> bool {
        self.sizes.zero_copy
    }

    /// B16c: is there a buffer to put a new frame in?
    ///
    /// The gate that stops the runtime rasterizing a full frame with nowhere to
    /// put it. Under live resize that was ~370 of 474 renders in the recorded
    /// session, each one a full-surface raster into a scratch buffer that was
    /// then thrown away.
    /// B16c: can a frame of this size be served out of the current envelope?
    ///
    /// The buffers are allocated at the envelope, so any logical size inside it
    /// can be rendered into them and cropped at present time — including a size
    /// the window has already moved on from, which is the case that used to be
    /// pushed onto the CPU fallback.
    /// Record a provider refusal on size grounds (B16c diagnostics).
    pub fn note_size_reject(&mut self) {
        self.accounting.mark_size_rejected();
        self.sync_pool_inspect();
    }

    /// B28: record that the provider waited `waited` for a buffer.
    pub fn note_acquire_wait(&mut self, waited: std::time::Duration) {
        self.accounting.mark_acquire_waited(waited.as_nanos().min(u64::MAX as u128) as u64);
        self.sync_pool_inspect();
    }

    pub fn envelope_fits(&self, width: u32, height: u32) -> bool {
        // B12b: a released surface fits nothing -- there is no envelope left.
        !self.buffers.is_empty()
            && width <= self.sizes.render_width
            && height <= self.envelope_height
    }

    /// W3: the acquire fence of the GPU frame in buffer `index`, if any.
    pub fn take_acquire_fence(&mut self, index: usize) -> Option<zx::Event> {
        #[cfg(feature = "gpu")]
        {
            self.gpu.as_mut().and_then(|g| g.take_fence(index))
        }
        #[cfg(not(feature = "gpu"))]
        {
            let _ = index;
            None
        }
    }

    pub fn has_free_buffer(&self) -> bool {
        self.accounting.in_use < self.accounting.pool_size
    }

    /// The number of buffers whose `in_use` **flag** is set — the truth
    /// `acquire_next` scans, as opposed to the *counter* `has_free_buffer`
    /// reads. If these two ever disagree, that disagreement is the bug.
    pub fn flagged_in_use(&self) -> usize {
        self.buffers.iter().filter(|b| b.in_use).count()
    }

    /// B12b: hand the whole buffer collection back.
    ///
    /// This is the teardown half of a resize rebuild, done deliberately rather
    /// than by dropping the surface -- and writing it exposed a leak that had
    /// been there since B9: **nothing in this runtime has ever called
    /// `ReleaseImage`**. Dropping a `FuchsiaSurface` unmaps the VMOs and closes
    /// the sysmem collection on our side, but Scenic still holds three
    /// registered images against it, so the memory was never reclaimed. (That
    /// is also why `next_content_id_base` advances per rebuild: the ids were
    /// never reusable because they were never released.) A few rebuilds a
    /// session hid it; B12b's park/restore cycles would not have, and the whole
    /// point of the task is that parking returns memory.
    ///
    /// The order is the one `flatland.fidl:1078-1088` requires: a released image
    /// is collected only "once it is no longer attached to any Transform", and
    /// `SetContent(id, 0)` is the documented way to drop that reference. So
    /// content first, images second, mappings last.
    ///
    /// The surface is kept as an object rather than becoming an `Option`: with
    /// no buffers it reports `pool_size = 0`, so `has_free_buffer`,
    /// `envelope_fits` and `acquire_next` all answer correctly and every
    /// existing consumer behaves without a call-site change.
    pub fn release_buffers(
        &mut self,
        flatland: &flatland::FlatlandProxy,
        picture: &crate::flatland::Picture,
    ) {
        if self.buffers.is_empty() {
            return;
        }
        let _ = picture.show(flatland, &flatland::ContentId { value: 0 });
        self.release_images(flatland);
        self.accounting.flush_on_rebuild();
        self.accounting.pool_size = 0;
        self.accounting.buffer_bytes = 0;
        self.accounting.in_use = 0;
        self.sync_pool_inspect();
    }

    /// Give this generation's Flatland images back, without touching the root
    /// transform's content.
    ///
    /// This is what a **retired** generation needs. A rebuilt surface is
    /// retired rather than dropped (the winit thread may still hold a raw
    /// pointer into its mapping), and dropping it later unmapped the VMOs and
    /// closed our handles -- but left three images registered against the old
    /// collection, so Scenic never let the memory go. Every resize-grow, every
    /// envelope trim and every B12b wake-rebuild leaked a generation that way,
    /// from B9 until this was written.
    ///
    /// `SetContent` is deliberately **not** called here: by the time a retired
    /// generation is released the root is showing an image from the *new* one,
    /// and clearing it would blank the window. Flatland's own rule makes that
    /// safe -- a released image is collected once nothing references it
    /// (`flatland.fidl:1078-1088`), and nothing references these.
    ///
    /// The queued ops still need a `Present()` to reach Scenic; the caller
    /// arranges one.
    pub fn release_images(&mut self, flatland: &flatland::FlatlandProxy) {
        for buffer in &self.buffers {
            let _ = flatland.release_image(&buffer.content_id);
        }
        // B29: this drops the pool's references only. A render still using one
        // of these buffers holds its own (softbuffer's keep-alive), and the
        // mapping is unmapped when that render lets go of it.
        self.buffers.clear();
        // W3: the swapchain goes with its images (after any render using it:
        // the swapchain waits for the device before freeing them).
        #[cfg(feature = "gpu")]
        {
            self.gpu = None;
        }
        self.next_index = 0;
        self.last_acquired_index = None;
        self.history = BufferHistory::new(0);
    }

    /// B12b: adopt a new logical size while the collection is released.
    ///
    /// A released window has no buffers, so there is nothing to re-crop and
    /// nothing to reallocate -- the size is simply recorded, and the wake's
    /// rebuild allocates for it. **Allocating here instead was the third FEMU
    /// defect:** a resize (or an envelope trim, which re-arms itself off the
    /// unchanged envelope dimensions) rebuilt a parked window's collection, and
    /// because a `Released` window holds no release timer, nothing ever handed
    /// it back again -- `state = released` beside `pool_size = 3`, buffers
    /// allocated for a window nobody can see and no path left to free them.
    ///
    /// The rule the code now states: **while released, do not allocate.**
    pub fn adopt_size_while_released(&mut self, width: u32, height: u32) {
        debug_assert!(self.buffers.is_empty());
        self.width = width;
        self.height = height;
    }

    /// B16c diagnostic: record the gate's view at the moment it authorises a
    /// render.
    pub fn note_gate_pass(&mut self) {
        self.gate_in_use = self.accounting.in_use;
        self.gate_flagged = self.flagged_in_use();
        self.gate_generation = self.generation;
        self.gate_seq = self.gate_seq.wrapping_add(1);
    }

    /// B10.1: the packed width tiny-skia rasterizes at for this generation.
    pub fn render_width(&self) -> u32 {
        self.sizes.render_width
    }

    /// B11: serve a new logical size from the existing envelope if it fits.
    ///
    /// Returns [`SizeChange::Fit`] once the re-crop has been issued, or
    /// [`SizeChange::Grow`] with the envelope the caller must now allocate.
    /// **No sysmem traffic, no VMO map/unmap, no image re-registration, and
    /// since B16c no Flatland calls either** — the crop and destination size
    /// are issued per buffer at present time.
    pub fn resize_within_envelope(
        &mut self,
        policy: crate::envelope::EnvelopePolicy,
        width: u32,
        height: u32,
    ) -> Result<SizeChange, anyhow::Error> {
        // B12b: a released surface has no envelope to serve anything out of,
        // so every size is a rebuild. Defensive -- the window manager does not
        // resize a parked window, because a parked window is not in its layout
        // -- but the alternative is a `Fit` that silently adopts a size with no
        // buffers behind it.
        if self.buffers.is_empty() {
            return Ok(SizeChange::Grow { width, height });
        }
        match crate::envelope::decide(
            policy,
            self.envelope_width,
            self.envelope_height,
            width,
            height,
        ) {
            crate::envelope::ResizeDecision::Grow { width, height } => {
                Ok(SizeChange::Grow { width, height })
            }
            crate::envelope::ResizeDecision::Fit => {
                // B16c: no Flatland calls here at all.
                //
                // The crop and the destination size are now issued at *present*
                // time for the one buffer being presented, because different
                // buffers can hold frames rendered at different sizes. Doing it
                // eagerly for all three was also never any faster: Flatland
                // batches until `Present()`, so those calls did not take effect
                // sooner -- they were just more of them, and wrong.
                self.width = width;
                self.height = height;
                self.sizes = RenderSize::new(width, height, self.stride_bytes);
                debug_assert!(self.sizes.invariants_hold());
                // B17: the buffers keep their contents across a fit, but they
                // were painted for a **different logical size**, so a partial
                // repaint against them would diff against a baseline taken at
                // the old size. Resetting the ledger reports age 0 once, which
                // forces one full repaint and re-establishes the baseline —
                // the seam doc's section 4.2 hazard, stated as one line of code
                // because B17 already owned the concept.
                self.history = BufferHistory::new(self.buffers.len());
                Ok(SizeChange::Fit)
            }
        }
    }

    /// Ages to report to softbuffer for the two possible render targets of the
    /// frame that is about to be rendered into `index` (ROADMAP B17).
    pub fn ages_for(&self, index: usize) -> (u8, u8) {
        (self.history.age(Slot::Vmo(index)), self.history.age(Slot::Cpu))
    }

    /// Flush the current generation's occupancy and hand back the cumulative
    /// accounting + Inspect handles so a rebuilt surface can keep counting across
    /// the resize (ROADMAP A10 rebuild case). Leaves the old surface's handle
    /// `None` (it is about to be dropped).
    pub fn carry_over(&mut self) -> PoolCarry {
        self.accounting.flush_on_rebuild();
        PoolCarry {
            accounting: self.accounting.clone(),
            inspect: self.pool_inspect.take(),
            damage_stats: self.damage_stats,
            damage_inspect: self.damage_inspect.take(),
        }
    }

    /// Release the buffer whose Flatland content id matches (fence recycle path).
    /// Only counts a release if the buffer was actually reserved, so a stray
    /// release cannot skew the balance.
    pub fn release_by_content_id(&mut self, content_id: u64) {
        for b in self.buffers.iter_mut() {
            if b.content_id.value == content_id && b.in_use {
                b.in_use = false;
                self.accounting.mark_released();
            }
        }
        #[cfg(feature = "gpu")]
        if let Some(idx) = self.buffers.iter().position(|b| b.content_id.value == content_id) {
            self.recycle_gpu(idx);
        }
        self.sync_pool_inspect();
    }

    /// Release the buffer at `idx` (superseded or obsolete-frame paths).
    pub fn release_by_index(&mut self, idx: usize) {
        if let Some(b) = self.buffers.get_mut(idx) {
            if b.in_use {
                b.in_use = false;
                self.accounting.mark_released();
            }
        }
        #[cfg(feature = "gpu")]
        self.recycle_gpu(idx);
        self.sync_pool_inspect();
    }

    pub fn acquire_next(&mut self) -> Option<&mut Buffer> {
        let n = self.buffers.len();
        for offset in 0..n {
            let idx = (self.next_index + offset) % n;
            if !self.buffers[idx].in_use {
                self.next_index = (idx + 1) % n;
                self.buffers[idx].in_use = true;
                self.last_acquired_index = Some(idx);
                self.accounting.mark_acquired();
                self.sync_pool_inspect();
                return Some(&mut self.buffers[idx]);
            }
        }
        // No free buffer: clear last_acquired_index so the present callback does
        // not mistake a stale (possibly on-screen) buffer for this frame's target.
        self.last_acquired_index = None;
        self.accounting.mark_acquire_failed();
        self.sync_pool_inspect();
        None
    }

    /// Copy a BGRA frame into the reserved buffer's VMO, honoring the row stride.
    /// `pixels` is `width * height` `u32`s (softbuffer's own render target).
    ///
    /// This is the single-copy CPU present path (ROADMAP B10.1): the present
    /// callback runs it on the winit main thread and writes straight into the VMO
    /// buffer the provider already reserved for this frame, so the worker thread
    /// only has to `SetContent`/`Present` an index — there is no intermediate pool
    /// buffer and no second memcpy. `write_at` borrows `&self`, so this needs only a
    /// shared borrow of the buffer (the provider already marked it `in_use`).
    ///
    /// `damage` bounds the copy to the rows and columns that actually differ
    /// (ROADMAP B17). `None` copies the whole frame. The rects are clamped to the
    /// surface before use, so a bad rect can at worst under-copy our own buffer.
    /// Returns the number of bytes written.
    pub fn write_frame(
        &self,
        idx: usize,
        pixels: &[u32],
        rendered: (u32, u32),
        damage: Option<&DamageSet>,
    ) -> Result<u64, anyhow::Error> {
        // B16c: the source is the size it was **rendered** at, which need not be
        // the window's current size — a resize can land while the rasterizer is
        // working, and that frame is still worth showing (stretched). Copying
        // it at `self.width` instead was the defect the first live-resize pass
        // with B16c produced: hundreds of `pixel count != expected` failures,
        // each one a finished frame thrown away.
        let (rendered_w, rendered_h) = rendered;
        let expected = (rendered_w as usize)
            .checked_mul(rendered_h as usize)
            .ok_or_else(|| anyhow::anyhow!("write_frame: dimensions overflow"))?;
        if pixels.len() != expected {
            return Err(anyhow::anyhow!(
                "write_frame: pixel count {} != rendered {}x{}",
                pixels.len(),
                rendered_w,
                rendered_h
            ));
        }
        if !self.envelope_fits(rendered_w, rendered_h) {
            return Err(anyhow::anyhow!(
                "write_frame: {rendered_w}x{rendered_h} does not fit the envelope"
            ));
        }
        let buf = self
            .buffers
            .get(idx)
            .ok_or_else(|| anyhow::anyhow!("write_frame: buffer index {idx} out of range"))?;

        let (Some(mapping), Some(cleaner)) = (&buf.mapping, &buf.cleaner) else {
            return Err(anyhow::anyhow!("write_frame: buffer {idx} is not mapped (a GPU surface)"));
        };
        let byte_len = pixels
            .len()
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("write_frame: byte length overflow"))?;
        let pixels_u8: &[u8] =
            unsafe { std::slice::from_raw_parts(pixels.as_ptr() as *const u8, byte_len) };
        let row_bytes = (rendered_w as usize)
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("write_frame: row size overflow"))?;

        // Full frame on a tightly packed surface is one memcpy; everything else
        // is a list of row segments (`copy_segments` clamps the damage, so a bad
        // rect can at worst under-copy our own buffer).
        if damage.is_none() && self.stride_bytes == row_bytes {
            let written = mapping.write_at(0, pixels_u8);
            if written != pixels_u8.len() {
                return Err(anyhow::anyhow!("short write into VMO"));
            }
            // B14: clean what was written, before the present.
            cleaner.clean(0, pixels_u8.len() as u64);
            return Ok(pixels_u8.len() as u64);
        }

        let mut bytes = 0u64;
        // B14: the span of everything written, cleaned once afterwards.
        let (mut lo, mut hi) = (usize::MAX, 0usize);
        for seg in copy_segments(rendered_w, rendered_h, self.stride_bytes, damage) {
            let src = &pixels_u8[seg.src..seg.src + seg.len];
            let written = mapping.write_at(seg.dst, src);
            if written != seg.len {
                return Err(anyhow::anyhow!("short write into VMO at offset {}", seg.dst));
            }
            lo = lo.min(seg.dst);
            hi = hi.max(seg.dst + seg.len);
            bytes += seg.len as u64;
        }
        if hi > lo {
            cleaner.clean(lo as u64, (hi - lo) as u64);
        }
        Ok(bytes)
    }

    /// Commit one softbuffer render to the B17 ledger and, for the single-copy
    /// path, perform the damage-bounded copy into the VMO.
    ///
    /// One entry point for all three outcomes so the sequence tick cannot be
    /// forgotten on the paths that do no work — a dropped frame still ages every
    /// buffer, because iced pushed a layer stack for it either way.
    pub fn commit_render(
        &mut self,
        target: RenderTarget,
        pixels: &[u32],
        rendered: (u32, u32),
        damage: Option<&DamageSet>,
        reported_age: u8,
    ) -> Result<(), anyhow::Error> {
        // Damage is in the coordinates of the frame that was *rendered*, which
        // since B16c can be a size the window has already left behind.
        let clamped = damage.map(|d| d.clamped_to(rendered.0, rendered.1));
        let copy = self.history.on_present(target, clamped.as_ref());

        let full_frame_bytes = (rendered.0 as u64) * (rendered.1 as u64) * 4;
        let damaged_pixels = clamped.as_ref().map(|d| d.area()).unwrap_or(full_frame_bytes / 4);

        let mut result = Ok(());
        let bytes = match target {
            RenderTarget::Copied { index } => {
                match self.write_frame(index, pixels, rendered, copy.as_ref()) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        // The buffer is now a partial mixture of two frames, so
                        // it owes everything again; the next frame repairs it.
                        self.history.invalidate(index);
                        result = Err(e);
                        0
                    }
                }
            }
            RenderTarget::Direct { .. } | RenderTarget::Dropped => 0,
        };

        // "Full" means this frame could not be bounded: either iced had to
        // repaint everything (age 0), or the destination buffer owed the whole
        // surface. Either one is what the acceptance is measuring against.
        let unbounded_copy = copy.is_none() && matches!(target, RenderTarget::Copied { .. });
        self.damage_stats.last_age = reported_age;
        if reported_age == 0 || unbounded_copy {
            self.damage_stats.record_full(bytes, damaged_pixels);
        } else {
            self.damage_stats.record_partial(bytes, damaged_pixels);
        }
        self.sync_damage_inspect();
        result
    }
}

fn duplicate_import_token(
    token: &flatland::BufferCollectionImportToken,
) -> Result<flatland::BufferCollectionImportToken, anyhow::Error> {
    let value = token.value.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
    Ok(flatland::BufferCollectionImportToken { value })
}

/// B26: which kind of present is asking for a release fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresentKind {
    /// Sets new content on the root.
    Content,
    /// Flushes queued operations and changes no content.
    Bare,
}

/// B26: the release fence a present hands Flatland, if any, and the content
/// id of the buffer it frees when it fires.
#[derive(Debug)]
enum FenceHandover {
    Nothing,
    Fence { event: zx::Event, frees: Option<u64> },
}

pub struct FuchsiaCompositor {
    pub present_credits: usize,
    pub previous_release_event: Option<zx::Event>,
    pub previous_buffer_content_id: Option<u64>,
    /// Scenic's predicted next presentation time (from
    /// `OnNextFrameBegin.future_presentation_infos`). Used to pace presents to
    /// the upcoming vsync instead of "now".
    pub predicted_present_time: Option<i64>,
    /// B26: whether the root transform still shows the buffer of the last
    /// content present. A bare present over shown content must not release
    /// that buffer -- its fence would fire while the buffer is on screen.
    content_shown: bool,
    /// B23b acceptance hook. Compiled in only for unit tests and the
    /// `stall_injector` GN feature; absent from every normal build.
    #[cfg(any(test, feature = "stall_injector"))]
    swallow_next_present: bool,
}

impl FuchsiaCompositor {
    pub fn new() -> Self {
        Self {
            present_credits: 1,
            previous_release_event: None,
            previous_buffer_content_id: None,
            predicted_present_time: None,
            content_shown: false,
            #[cfg(any(test, feature = "stall_injector"))]
            swallow_next_present: false,
        }
    }

    /// B26: the root's content was cleared (`SetContent(root, 0)`, done by
    /// `FuchsiaSurface::release_buffers`), so the last presented buffer no
    /// longer appears and the next present may release it.
    pub fn content_cleared(&mut self) {
        self.content_shown = false;
    }

    /// B23b test hook: make the next would-be present silently disappear,
    /// leaving the pipeline with a rendered frame, a credit in hand, and
    /// nothing on screen -- the B10 deadlock shape.
    ///
    /// It has to live **inside** the present call, not at the caller (B23a
    /// close-out section 8.3): skipping the outer call clears `pending_frame`
    /// and `surface_needs_present`, leaving a pipeline that looks healthy and a
    /// watchdog that is right not to arm.
    #[cfg(any(test, feature = "stall_injector"))]
    pub fn inject_dropped_present(&mut self) {
        self.swallow_next_present = true;
    }

    /// The timestamp to request for the next `Present()`: the predicted vsync if
    /// it is still in the future, otherwise "now" (present as soon as possible).
    /// `requested_presentation_time` is a lower bound, so a stale prediction is
    /// harmless — Scenic just presents at the next available frame.
    pub fn target_present_time(&self) -> i64 {
        let now = zx::MonotonicInstant::get().into_nanos();
        match self.predicted_present_time {
            Some(t) if t > now => t,
            _ => now,
        }
    }

    /// Present the buffer at `buffer_index` (already filled — either by softbuffer's
    /// zero-copy render or by `FuchsiaSurface::write_frame`). Sets it as the view's
    /// content and presents it, arming the previous frame's release fence so its
    /// buffer recycles. This is now the single present entry point for both the
    /// zero-copy and the single-copy paths (ROADMAP B10.1).
    pub fn present_direct(
        &mut self,
        window: &crate::flatland::FuchsiaWindow,
        surface: &mut FuchsiaSurface,
        buffer_index: usize,
        rendered_size: (u32, u32),
        presentation_time_ns: i64,
        on_buffer_released: &crate::window_loop::ReleaseSink,
    ) -> Result<bool, anyhow::Error> {
        if self.present_credits == 0 {
            return Ok(false);
        }

        #[cfg(any(test, feature = "stall_injector"))]
        if self.swallow_next_present {
            self.swallow_next_present = false;
            log::warn!("stall_injector: swallowing this present (B23b acceptance hook)");
            // Deliberately no credit spent and no state cleared: the frame stays
            // queued and fundable, which is exactly what the watchdog watches for.
            return Ok(false);
        }

        if buffer_index >= surface.buffers.len() {
            return Err(anyhow::anyhow!("direct buffer index {} out of range", buffer_index));
        }
        let (width, height) = (surface.width, surface.height);
        let buf = &mut surface.buffers[buffer_index];

        // B16c: crop to what this buffer actually holds, and stretch it to the
        // window's current size. Equal in the common case; different for one
        // frame after a fitting resize, where showing slightly stretched
        // content reads as continuous where showing nothing reads as a stall.
        let (rendered_w, rendered_h) = rendered_size;
        window.flatland.set_image_sample_region(
            &buf.content_id,
            &fidl_fuchsia_math::RectF {
                x: 0.0,
                y: 0.0,
                width: rendered_w as f32,
                height: rendered_h as f32,
            },
        )?;
        window.flatland.set_image_destination_size(&buf.content_id, &SizeU { width, height })?;
        window.picture.show(&window.flatland, &buf.content_id)?;

        let buffer_content_id = buf.content_id.value;
        // W3: a GPU frame carries the event its submit signals; Flatland
        // waits on it before reading the image.
        let acquire_fences = surface.take_acquire_fence(buffer_index).map(|e| vec![e]);
        let release_fences =
            self.hand_over_release_fence(PresentKind::Content, on_buffer_released)?;

        window.flatland.present(flatland::PresentArgs {
            requested_presentation_time: Some(presentation_time_ns),
            acquire_fences,
            release_fences,
            unsquashable: Some(true),
            ..Default::default()
        })?;

        self.previous_release_event = Some(zx::Event::create());
        self.previous_buffer_content_id = Some(buffer_content_id);
        self.content_shown = true;
        self.present_credits -= 1;
        Ok(true)
    }

    /// B26: what a present of `kind` should hand Flatland as its release
    /// fence, and which buffer that fence frees. Pure bookkeeping, split out
    /// of [`Self::hand_over_release_fence`] so it is testable without a
    /// Flatland channel.
    ///
    /// A fence frees what "no longer appear[s] in the local scene graph at the
    /// time of the current Present" (`flatland.fidl:306`). A bare present over
    /// shown content removes nothing, so it hands over **nothing** and leaves
    /// the pending pair for the next content present -- the one at which the
    /// buffer really does stop appearing. Handing it over here (the pre-B26
    /// behaviour) freed the on-screen buffer after every surface rebuild.
    fn take_fence(&mut self, kind: PresentKind) -> FenceHandover {
        if kind == PresentKind::Bare && self.content_shown {
            return FenceHandover::Nothing;
        }
        match self.previous_release_event.take() {
            None => {
                self.previous_buffer_content_id = None;
                FenceHandover::Nothing
            }
            Some(event) => {
                FenceHandover::Fence { event, frees: self.previous_buffer_content_id.take() }
            }
        }
    }

    /// Take the previous present's release fence, arm a watcher that returns
    /// its buffer to the pool when Scenic signals it, and hand the fence to the
    /// present that is about to be issued.
    ///
    /// Factored out because **every** present has to do this, including one
    /// that carries no new content: skipping it strands the previously
    /// presented buffer `in_use` forever, which is a pool leak that looks like
    /// a scheduling bug. `present_bare` is the reason it is a function.
    fn hand_over_release_fence(
        &mut self,
        kind: PresentKind,
        released: &crate::window_loop::ReleaseSink,
    ) -> Result<Option<Vec<zx::Event>>, anyhow::Error> {
        let FenceHandover::Fence { event, frees } = self.take_fence(kind) else {
            return Ok(None);
        };
        if let Some(prev_id) = frees {
            let watch_handle = event.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
            // A8 phase 1: the fence watcher lives in this window's scope, so a
            // window that goes away cancels the watchers it is still owed
            // rather than leaking them; and it sends an *addressed* message,
            // because a content id is per-Flatland-session and two windows can
            // mint the same one.
            let tx = released.tx.clone();
            released.scope.spawn_local(async move {
                let _ =
                    fuchsia_async::OnSignals::new(&watch_handle, zx::Signals::EVENT_SIGNALED).await;
                tx.send(crate::Message::BufferReleased { content_id: prev_id });
            });
        }
        Ok(Some(vec![event]))
    }

    /// B12b: flush queued Flatland operations with no new content.
    ///
    /// Flatland commands take effect only on `Present()`, and that includes
    /// `ReleaseImage` -- so a release that is never presented frees the client's
    /// own mappings and leaves Scenic holding the images, which is to say it
    /// frees nothing that matters. One present per park episode buys the whole
    /// collection back; the acceptance is that `presents_total` is *frozen*
    /// while parked, and a single step at the moment of release is
    /// distinguishable from a caret blinking at 60 Hz by three orders of
    /// magnitude.
    ///
    /// Returns false when there is no credit to spend -- presenting without one
    /// closes the session -- and the caller retries on the next credit grant.
    /// The pending release fence is handed over so Scenic can recycle the
    /// last presented buffer as part of the same flush.
    pub fn present_bare(
        &mut self,
        window: &crate::flatland::FuchsiaWindow,
        presentation_time_ns: i64,
        on_buffer_released: &crate::window_loop::ReleaseSink,
    ) -> Result<bool, anyhow::Error> {
        if self.present_credits == 0 {
            return Ok(false);
        }
        // The same fence handover a content-carrying present does. Skipping it
        // would strand the last presented buffer `in_use` for ever -- which is
        // exactly the kind of leak this present exists to prevent.
        let release_fences = self.hand_over_release_fence(PresentKind::Bare, on_buffer_released)?;
        let handed_over = release_fences.is_some();
        window.flatland.present(flatland::PresentArgs {
            requested_presentation_time: Some(presentation_time_ns),
            acquire_fences: None,
            release_fences,
            unsquashable: Some(true),
            ..Default::default()
        })?;
        // A fence was spent, so this present's own becomes the one to hand
        // on. When none was (content still shown, B26), the pending pair is
        // untouched and must stay that way.
        if handed_over {
            self.previous_release_event = Some(zx::Event::create());
        }
        self.present_credits -= 1;
        Ok(true)
    }

    pub fn on_next_frame_begin(&mut self, info: &flatland::OnNextFrameBeginValues) {
        self.present_credits += info.additional_present_credits.unwrap_or(0) as usize;
        // Record the earliest predicted presentation time so the next present can
        // latch to the upcoming vsync (CVDisplayLink-style pacing).
        if let Some(infos) = info.future_presentation_infos.as_ref() {
            if let Some(t) = infos.iter().find_map(|i| i.presentation_time) {
                self.predicted_present_time = Some(t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stand-in for `present_direct`'s bookkeeping after a successful present
    /// of `content_id`, without a Flatland channel.
    fn presented(c: &mut FuchsiaCompositor, content_id: u64) {
        c.previous_release_event = Some(zx::Event::create());
        c.previous_buffer_content_id = Some(content_id);
        c.content_shown = true;
    }

    fn frees(h: &FenceHandover) -> Option<Option<u64>> {
        match h {
            FenceHandover::Nothing => None,
            FenceHandover::Fence { frees, .. } => Some(*frees),
        }
    }

    #[test]
    fn the_first_present_has_nothing_to_hand_over() {
        let mut c = FuchsiaCompositor::new();
        assert_eq!(frees(&c.take_fence(PresentKind::Content)), None);
    }

    #[test]
    fn a_content_present_frees_the_previous_buffer() {
        let mut c = FuchsiaCompositor::new();
        presented(&mut c, 200);
        assert_eq!(frees(&c.take_fence(PresentKind::Content)), Some(Some(200)));
    }

    /// The defect: after a rebuild the retired images are flushed by a bare
    /// present while buffer 201 is still the root's content. It must not be
    /// freed by that present, and the next content present must free it.
    #[test]
    fn a_bare_present_over_shown_content_frees_nothing_and_defers() {
        let mut c = FuchsiaCompositor::new();
        presented(&mut c, 201);
        assert_eq!(frees(&c.take_fence(PresentKind::Bare)), None);
        assert!(c.previous_release_event.is_some(), "the pending fence is kept");
        assert_eq!(c.previous_buffer_content_id, Some(201));
        assert_eq!(frees(&c.take_fence(PresentKind::Content)), Some(Some(201)));
    }

    /// B12b's release clears the root first, so there the buffer really is
    /// gone and handing the fence over is correct.
    #[test]
    fn a_bare_present_after_the_content_is_cleared_hands_over() {
        let mut c = FuchsiaCompositor::new();
        presented(&mut c, 202);
        c.content_cleared();
        assert_eq!(frees(&c.take_fence(PresentKind::Bare)), Some(Some(202)));
        assert!(c.previous_release_event.is_none());
    }
}

#[cfg(test)]
mod keep_alive_tests {
    use super::*;

    /// B29: the defect was a render writing through its raw pointer after the
    /// pool had dropped (and so unmapped) the buffer. With the keep-alive the
    /// pool's drop is only a reference drop: the write lands, and the mapping
    /// goes when the render's reference does. A write into an unmapped page
    /// would fault this test rather than fail an assertion.
    #[test]
    fn a_render_keeps_its_mapping_after_the_pool_lets_go() {
        let (mut mapping, _vmo) = Mapping::allocate(4096).expect("allocate");
        let ptr = mapping.as_ptr_len().0 as *mut u32;
        let pool: std::sync::Arc<Mapping> = std::sync::Arc::new(mapping);
        let keep_alive: softbuffer::KeepAlive = pool.clone();

        drop(pool); // the pool releases the buffer mid-render

        // Safety: `keep_alive` holds the mapping; that is what is under test.
        unsafe { ptr.write(0xDEAD_BEEF) };
        let still_mapped = keep_alive.downcast_ref::<Mapping>().expect("a Mapping");
        let mut read = [0u8; 4];
        still_mapped.read_at(0, &mut read);
        assert_eq!(u32::from_ne_bytes(read), 0xDEAD_BEEF);

        // Only the render's reference is left, so dropping it is what unmaps.
        assert_eq!(std::sync::Arc::strong_count(&keep_alive), 1);
    }
}
