// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4.1 — the WM-composited mouse cursor.
//!
//! The cursor is one Flatland transform holding one image: the whole shape
//! atlas ([`crate::render::cursor_shapes`]), rasterized once at bring-up. The
//! transform is the **last** child of the WM's root transform, so it draws
//! above every window and above chrome — the top of A7's overlay band.
//!
//! Everything after bring-up is a transform or content op, never a raster:
//!
//! - **motion** → `SetTranslation` (one per frame while moving, coalesced by
//!   B4's present scheduler);
//! - **shape change** → `SetImageSampleRegion` over the atlas, one call, and
//!   only when the shape actually changes (C7 emits a shape per hover
//!   transition, not per sample);
//! - **show/hide** → `SetOpacity`.
//!
//! All three are no-op-guarded against cached state, the B5 pattern: a mouse
//! that moves within one pixel, or a hover that stays on one affordance, issues
//! no Flatland op at all.
//!
//! This is what retires `scene-manager-cursor.patch`: shape authority now lives
//! in the component that knows about chrome, resize edges, and grabs, so no
//! WM -> scene_manager protocol is needed (the G4 decision, SHELL_ARCHITECTURE
//! §3f).

use anyhow::{Context, Error, anyhow};
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::{RectF, SizeU, Vec_};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use fuchsia_scenic::flatland::IdGenerator;
use mapped_vmo::Mapping;
use tiny_skia::Pixmap;

use crate::render::cursor_shapes::{self, CursorStyle, ShapeSlice};
use crate::render::hover::CursorShape;

pub struct Cursor {
    pub transform_id: ui_comp::TransformId,
    content_id: ui_comp::ContentId,
    /// Keeps the atlas VMO mapping alive for the process lifetime. Scenic
    /// samples the buffer directly; we write it once and never again.
    _mapping: Mapping,
    /// Cached applied state, so every setter is a no-op when unchanged.
    shape: CursorShape,
    slice: ShapeSlice,
    pos: (i32, i32),
    opacity: f32,
    /// G1: the scale the atlas was baked at. Held so a shape change samples
    /// the same grid the raster used.
    scale: f32,
    /// Nanoseconds the one-shot atlas raster took, for the bring-up log and
    /// the G4 close-out measurement.
    pub raster_ns: i64,
}

impl Cursor {
    /// Allocate the atlas buffer, rasterize every shape into it once, and
    /// create the cursor transform. The caller adds the transform to the root
    /// **last** so it composites above everything.
    ///
    /// The cursor starts hidden: it becomes visible on the first pointer
    /// sample, so a touch-only device (which has no hover, and where the
    /// interposer is deliberately not engaged — G4 §7.2) never shows one.
    pub async fn new(
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
        style: CursorStyle,
        scale: f32,
    ) -> Result<Self, Error> {
        // G1: the atlas is baked at the desktop's scale. One raster at
        // bring-up either way, so a scaled cursor costs nothing but pixels --
        // and stretching this one image would make the cursor the only blurry
        // thing on a scaled desktop.
        let (width, height) = cursor_shapes::atlas_size(scale);

        let mut buffer_allocator = BufferCollectionAllocator::new(
            width,
            height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            /*buffer_count=*/ 1,
        )
        .map_err(|e| anyhow!("cursor BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaCursor")
            .map_err(|e| anyhow!("cursor set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("cursor duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("cursor RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("cursor RegisterBufferCollection: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("cursor allocate_buffers: {e}"))?;

        // Honor the sysmem-negotiated row stride. For an atlas this narrow the
        // padding is real (bytes_per_row_divisor), and copying at width*4 would
        // shear the image diagonally — the same trap the retired scene_manager
        // patch documented.
        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("cursor: missing settings"))?;
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("cursor: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (width * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;
        let vmo_size = stride_bytes * height as usize;
        // B14: the negotiated coherency domain.
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("WM cursor atlas", domain);

        let mut raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("cursor: no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("cursor: empty buffer collection"));
        }
        let vmo = raw_buffers.remove(0).vmo.ok_or_else(|| anyhow!("cursor: buffer missing vmo"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            vmo_size,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("cursor mmap: {e}"))?;

        // The one and only raster. tiny-skia writes premultiplied pixels,
        // which is exactly what Flatland's SrcOver blend wants (C0 decision 5).
        let raster_start = zx::MonotonicInstant::get().into_nanos();
        let mut pixmap =
            Pixmap::new(width, height).ok_or_else(|| anyhow!("cursor Pixmap::new failed"))?;
        cursor_shapes::draw_atlas(&mut pixmap.as_mut(), style, scale);
        let row_bytes = width as usize * 4;
        let src = pixmap.data();
        for row in 0..height as usize {
            mapping.write_at(row * stride_bytes, &src[row * row_bytes..(row + 1) * row_bytes]);
        }
        // B14: the atlas is written once; make it visible to the device before
        // the first present (a no-op on x64). The VMO is not needed after this.
        camellia_coherency::Cleaner::new(vmo, domain).clean(0, vmo_size as u64);
        let raster_ns = zx::MonotonicInstant::get().into_nanos() - raster_start;

        let content_id = id_gen.next_content_id();
        flatland
            .create_image(
                &content_id,
                tokens.import_token,
                /*vmo_index=*/ 0,
                &ui_comp::ImageProperties {
                    size: Some(SizeU { width, height }),
                    ..Default::default()
                },
            )
            .context("cursor Flatland.CreateImage")?;
        // SrcOver so the anti-aliased edges and the transparent cell margins
        // blend over whatever is beneath.
        flatland
            .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
            .context("cursor SetImageBlendingFunction")?;

        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("cursor create_transform")?;
        flatland.set_content(&transform_id, &content_id).context("cursor set_content")?;
        // The cursor is decoration: it must never absorb a hit, or the WM's own
        // interposer would resolve every sample to the cursor itself.
        flatland.set_hit_regions(&transform_id, &[]).context("cursor SetHitRegions(empty)")?;

        let shape = CursorShape::Arrow;
        let slice = cursor_shapes::slice_for(shape, scale);
        let mut cursor = Self {
            transform_id,
            content_id,
            _mapping: mapping,
            // Seed the caches with values the first real call must differ
            // from, so bring-up actually issues the initial ops below.
            shape,
            slice,
            pos: (i32::MIN, i32::MIN),
            opacity: 1.0,
            scale,
            raster_ns,
        };
        cursor.apply_slice(flatland)?;
        // Hidden until the first pointer sample arrives.
        cursor.set_visible(flatland, false)?;
        Ok(cursor)
    }

    /// Move the hotspot to `(x, y)` in WM-view coordinates. No-op when the
    /// rounded position is unchanged.
    pub fn set_position(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        let want = (x - self.slice.hot_x as i32, y - self.slice.hot_y as i32);
        if want == self.pos {
            return Ok(());
        }
        self.pos = want;
        flatland
            .set_translation(&self.transform_id, &Vec_ { x: want.0, y: want.1 })
            .context("cursor SetTranslation")
    }

    /// Switch shape. One `SetImageSampleRegion`, no raster; also re-applies the
    /// translation, because a new shape has a new hotspot and the transform is
    /// positioned by the slice origin.
    pub fn set_shape(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        shape: CursorShape,
    ) -> Result<(), Error> {
        if shape == self.shape {
            return Ok(());
        }
        // Recover the hotspot position before swapping slices, so the pointer
        // does not jump when the shape changes under a stationary mouse.
        let hot = (self.pos.0 + self.slice.hot_x as i32, self.pos.1 + self.slice.hot_y as i32);
        self.shape = shape;
        self.slice = cursor_shapes::slice_for(shape, self.scale);
        self.apply_slice(flatland)?;
        if self.pos != (i32::MIN, i32::MIN) {
            self.pos = (i32::MIN, i32::MIN);
            self.set_position(flatland, hot.0, hot.1)?;
        }
        Ok(())
    }

    pub fn set_visible(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        visible: bool,
    ) -> Result<(), Error> {
        let want = if visible { 1.0 } else { 0.0 };
        if (want - self.opacity).abs() < f32::EPSILON {
            return Ok(());
        }
        self.opacity = want;
        flatland.set_opacity(&self.transform_id, want).context("cursor SetOpacity")
    }

    fn apply_slice(&self, flatland: &ui_comp::FlatlandProxy) -> Result<(), Error> {
        flatland
            .set_image_sample_region(
                &self.content_id,
                &RectF {
                    x: self.slice.x as f32,
                    y: self.slice.y as f32,
                    width: self.slice.w as f32,
                    height: self.slice.h as f32,
                },
            )
            .context("cursor SetImageSampleRegion")?;
        flatland
            .set_image_destination_size(
                &self.content_id,
                &SizeU { width: self.slice.w, height: self.slice.h },
            )
            .context("cursor SetImageDestinationSize")
    }
}
