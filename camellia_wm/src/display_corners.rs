// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C21 -- rounded display corners: the Flatland half.
//!
//! ```text
//! corners_root        no hit region; attached as the last `top`-band entry
//!   ├─ top-left       image over the shared atlas, SetTranslation
//!   ├─ top-right
//!   ├─ bottom-left
//!   └─ bottom-right
//! ```
//!
//! One small buffer, drawn at bring-up and re-drawn in place when the radius
//! changes; a display resize is four `SetTranslation`s. The root sits above
//! the panel and below a fullscreen window (`layout::shell::attach_order`),
//! so the desktop's corners are rounded and a fullscreen window covers them.
//! [`crate::render::display_corners`] is the pure half.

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

use crate::chrome::duplicate_import_token;
use crate::render::display_corners::{self, MAX_DISPLAY_CORNER_PX};

/// The atlas buffer, the root and its four corner images.
pub(crate) struct DisplayCorners {
    pub transform_id: ui_comp::TransformId,
    corners: [(ui_comp::TransformId, ui_comp::ContentId); 4],
    /// Keeps the VMO mapping alive; Scenic samples the buffer directly.
    mapping: Mapping,
    /// B14: the VMO and coherency domain, for the clean after a raster.
    cleaner: camellia_coherency::Cleaner,
    stride_bytes: usize,
    side: u32,
    /// The radius drawn into the atlas.
    drawn: u32,
    /// `(width, height, radius)` last placed.
    applied: Option<(u32, u32, u32)>,
}

impl DisplayCorners {
    /// Allocate the atlas and create the five transforms and four images.
    /// Nothing is visible until [`Self::set`] places them.
    pub async fn new(
        allocator: &ui_comp::AllocatorProxy,
        flatland: &ui_comp::FlatlandProxy,
        id_gen: &mut IdGenerator,
    ) -> Result<Self, Error> {
        let side = 2 * MAX_DISPLAY_CORNER_PX;
        let mut buffer_allocator = BufferCollectionAllocator::new(
            side,
            side,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            /*buffer_count=*/ 1,
        )
        .map_err(|e| anyhow!("corners BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaDisplayCorners")
            .map_err(|e| anyhow!("corners set_name: {e}"))?;
        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("corners duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("corners RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("corners RegisterBufferCollection: {e:?}"))?;
        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("corners allocate_buffers: {e}"))?;

        // Honor the sysmem-negotiated row stride (the trap `cursor.rs`
        // documents for narrow textures).
        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("corners: missing settings"))?;
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("WM display corners", domain);
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("corners: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (side * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;
        let mut raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("corners: no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("corners: empty buffer collection"));
        }
        let vmo =
            raw_buffers.remove(0).vmo.ok_or_else(|| anyhow!("corners: buffer missing vmo"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            stride_bytes * side as usize,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("corners mmap: {e}"))?;

        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("corners create_transform")?;
        // Input passes straight through to what is underneath.
        flatland.set_hit_regions(&transform_id, &[]).context("corners SetHitRegions(root)")?;
        let make = |id_gen: &mut IdGenerator| -> Result<(ui_comp::TransformId, ui_comp::ContentId), Error> {
            let content_id = id_gen.next_content_id();
            flatland
                .create_image(
                    &content_id,
                    duplicate_import_token(&tokens.import_token)?,
                    /*vmo_index=*/ 0,
                    &ui_comp::ImageProperties {
                        size: Some(SizeU { width: side, height: side }),
                        ..Default::default()
                    },
                )
                .context("corners CreateImage")?;
            flatland
                .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
                .context("corners SetImageBlendingFunction")?;
            let child = id_gen.next_transform_id();
            flatland.create_transform(&child).context("corners create_transform(child)")?;
            flatland.set_content(&child, &content_id).context("corners set_content")?;
            flatland.set_hit_regions(&child, &[]).context("corners SetHitRegions(child)")?;
            flatland.add_child(&transform_id, &child).context("corners add_child")?;
            Ok((child, content_id))
        };
        let corners = [make(id_gen)?, make(id_gen)?, make(id_gen)?, make(id_gen)?];
        flatland.set_opacity(&transform_id, 0.0).context("corners SetOpacity(hidden)")?;
        Ok(Self {
            transform_id,
            corners,
            mapping,
            cleaner: camellia_coherency::Cleaner::new(vmo, domain),
            stride_bytes,
            side,
            drawn: u32::MAX,
            applied: None,
        })
    }

    fn raster(&mut self, radius: u32) {
        let Some(mut pixmap) = Pixmap::new(self.side, self.side) else { return };
        display_corners::draw_atlas(&mut pixmap.as_mut(), radius);
        let row_bytes = self.side as usize * 4;
        let src = pixmap.data();
        for row in 0..self.side as usize {
            self.mapping
                .write_at(row * self.stride_bytes, &src[row * row_bytes..(row + 1) * row_bytes]);
        }
        // B14: make the writes visible to the device (a no-op on x64).
        self.cleaner.clean(0, (self.stride_bytes * self.side as usize) as u64);
        self.drawn = radius;
    }

    /// Round a `width x height` display's corners at `radius` device pixels
    /// (0 hides them). A no-op when nothing changed, so it is safe on every
    /// configuration re-apply. Returns whether anything changed.
    pub fn set(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        width: u32,
        height: u32,
        radius: u32,
    ) -> Result<bool, Error> {
        let radius = radius.min(MAX_DISPLAY_CORNER_PX).min(width / 2).min(height / 2);
        let want = (width, height, radius);
        if self.applied == Some(want) {
            return Ok(false);
        }
        if radius == 0 {
            flatland.set_opacity(&self.transform_id, 0.0).context("corners SetOpacity(off)")?;
            self.applied = Some(want);
            return Ok(true);
        }
        if self.drawn != radius {
            self.raster(radius);
        }
        let places = display_corners::placements(width, height, radius);
        for ((transform, content), place) in self.corners.iter().zip(places) {
            flatland
                .set_image_sample_region(
                    content,
                    &RectF {
                        x: place.sample.0 as f32,
                        y: place.sample.1 as f32,
                        width: radius as f32,
                        height: radius as f32,
                    },
                )
                .context("corners SetImageSampleRegion")?;
            flatland
                .set_image_destination_size(content, &SizeU { width: radius, height: radius })
                .context("corners SetImageDestinationSize")?;
            flatland
                .set_translation(transform, &Vec_ { x: place.dest.0, y: place.dest.1 })
                .context("corners SetTranslation")?;
        }
        flatland.set_opacity(&self.transform_id, 1.0).context("corners SetOpacity(on)")?;
        self.applied = Some(want);
        Ok(true)
    }
}
