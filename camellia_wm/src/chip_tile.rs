// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C8 -- the hover chip behind a window control: the Flatland half.
//!
//! Mirrors [`crate::ring_tile`]'s split. [`ChipTexture`] is **one** small
//! buffer for the whole desktop, drawn at bring-up and re-drawn in place on a
//! theme reload; [`WindowChips`] is the per-window object graph:
//!
//! ```text
//! chips_root                    SetOpacity (gating: hidden with the header)
//!   ├─ minimize   image         SetTranslation (placed with the header),
//!   ├─ maximize   image         SetOpacity 0/1 (lit by C7's hover stream)
//!   └─ close      image
//! ```
//!
//! Attached to the C5a frame **after the title tile and before the ring**, so
//! a chip composites over the header's pixels and under the ring. Lighting a
//! chip is one `SetOpacity`; nothing on the hover path rasterizes.
//!
//! Design:
//! [documentation/c8_control_hover_highlight.md](../../../documentation/c8_control_hover_highlight.md).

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
use crate::render::chip::{self, ChipStyle, MAX_CHIP_PX};
use crate::render::control_icons::{ControlRow, WindowControl};

/// The one shared chip texture.
pub struct ChipTexture {
    import_token: ui_comp::BufferCollectionImportToken,
    /// Keeps the VMO mapping alive; Scenic samples the buffer directly and we
    /// write it once per theme.
    mapping: Mapping,
    /// B14: the VMO and coherency domain, for the clean after a raster.
    cleaner: camellia_coherency::Cleaner,
    stride_bytes: usize,
    pub style: ChipStyle,
    side: u32,
}

impl ChipTexture {
    /// Allocate a `MAX_CHIP_PX`-square buffer and draw the chip into it once.
    pub async fn new(allocator: &ui_comp::AllocatorProxy, style: ChipStyle) -> Result<Self, Error> {
        let side = MAX_CHIP_PX;
        let mut buffer_allocator = BufferCollectionAllocator::new(
            side,
            side,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            /*buffer_count=*/ 1,
        )
        .map_err(|e| anyhow!("chip BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaChip")
            .map_err(|e| anyhow!("chip set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("chip duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("chip RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("chip RegisterBufferCollection: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("chip allocate_buffers: {e}"))?;

        // Honor the sysmem-negotiated row stride (the trap `cursor.rs`
        // documents: a texture this narrow really is padded).
        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("chip: missing settings"))?;
        // B14: the negotiated coherency domain.
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("WM control chip texture", domain);
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("chip: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (side * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;

        let mut raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("chip: no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("chip: empty buffer collection"));
        }
        let vmo = raw_buffers.remove(0).vmo.ok_or_else(|| anyhow!("chip: buffer missing vmo"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            stride_bytes * side as usize,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("chip mmap: {e}"))?;

        let mut texture = Self {
            import_token: tokens.import_token,
            mapping,
            cleaner: camellia_coherency::Cleaner::new(vmo, domain),
            stride_bytes,
            style,
            side,
        };
        texture.raster(style);
        Ok(texture)
    }

    /// Re-draw for a new style (a live theme reload). Writes into the same
    /// buffer, so no image is invalidated; a chip larger than the buffer is
    /// refused rather than truncated.
    pub fn raster(&mut self, style: ChipStyle) -> bool {
        if style.size > self.side {
            return false;
        }
        let Some(mut pixmap) = Pixmap::new(self.side, self.side) else {
            return false;
        };
        chip::draw_chip(&mut pixmap.as_mut(), style);
        let row_bytes = self.side as usize * 4;
        let src = pixmap.data();
        for row in 0..self.side as usize {
            self.mapping
                .write_at(row * self.stride_bytes, &src[row * row_bytes..(row + 1) * row_bytes]);
        }
        // B14: make the writes visible to the device (a no-op on x64).
        self.cleaner.clean(0, (self.stride_bytes * self.side as usize) as u64);
        self.style = style;
        true
    }

    fn image_token(&self) -> Result<ui_comp::BufferCollectionImportToken, Error> {
        duplicate_import_token(&self.import_token)
    }
}

/// One control's Flatland objects plus the state last applied to them.
struct ChipObjects {
    control: WindowControl,
    transform_id: ui_comp::TransformId,
    content_id: ui_comp::ContentId,
    /// `(x, y, size)` last placed, or `None` when the control is shed.
    placed: Option<(i32, i32, u32)>,
    lit: bool,
    /// The chip size the sample region was last set for.
    sampled: u32,
}

/// One window's three chips.
pub(crate) struct WindowChips {
    /// Attached to the frame **after** the title tile and before the ring.
    pub transform_id: ui_comp::TransformId,
    chips: Vec<ChipObjects>,
    root_opacity: f32,
}

impl WindowChips {
    /// Create the 1 + 3 transforms and 3 images. Synchronous: the buffer is
    /// already allocated and shared, so this is pure object creation and fits
    /// the sync insert path. Every chip starts unlit and unplaced.
    pub fn new(
        flatland: &ui_comp::FlatlandProxy,
        id_gen: &mut IdGenerator,
        texture: &ChipTexture,
    ) -> Result<Self, Error> {
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("chip create_transform")?;
        flatland.set_hit_regions(&transform_id, &[]).context("chip SetHitRegions(root)")?;

        let mut chips = Vec::with_capacity(WindowControl::ALL.len());
        for control in WindowControl::ALL {
            let content_id = id_gen.next_content_id();
            flatland
                .create_image(
                    &content_id,
                    texture.image_token()?,
                    /*vmo_index=*/ 0,
                    &ui_comp::ImageProperties {
                        size: Some(SizeU { width: texture.side, height: texture.side }),
                        ..Default::default()
                    },
                )
                .with_context(|| format!("chip CreateImage({control:?})"))?;
            flatland
                .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
                .context("chip SetImageBlendingFunction")?;
            let child = id_gen.next_transform_id();
            flatland.create_transform(&child).context("chip create_transform(child)")?;
            flatland.set_content(&child, &content_id).context("chip set_content")?;
            flatland.set_hit_regions(&child, &[]).context("chip SetHitRegions(child)")?;
            flatland.set_opacity(&child, 0.0).context("chip SetOpacity(unlit)")?;
            flatland.add_child(&transform_id, &child).context("chip add_child")?;
            chips.push(ChipObjects {
                control,
                transform_id: child,
                content_id,
                placed: None,
                lit: false,
                sampled: 0,
            });
        }
        // Not yet visible: the first layout pass places and shows it.
        flatland.set_opacity(&transform_id, 0.0).context("chip SetOpacity(root)")?;
        Ok(Self { transform_id, chips, root_opacity: 0.0 })
    }

    /// Place the chips on the control boxes `row` names (frame-local). A
    /// control absent from `row` -- shed by a narrow strip -- has its chip
    /// unlit and parked; nothing here rasterizes, and every call is
    /// no-op-guarded so a layout pass that moved nothing costs nothing.
    pub fn place(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        row: &ControlRow,
        size: u32,
    ) -> Result<(), Error> {
        for obj in self.chips.iter_mut() {
            let slot = row.iter().find(|s| s.control == obj.control);
            let Some(slot) = slot else {
                if obj.placed.is_some() {
                    // A shed control cannot be hovered (the hit test uses the
                    // same list), so unlighting it here is a belt for the
                    // braces: the leave op already came, or never will.
                    if obj.lit {
                        flatland
                            .set_opacity(&obj.transform_id, 0.0)
                            .context("chip unlight(shed)")?;
                        obj.lit = false;
                    }
                    obj.placed = None;
                }
                continue;
            };
            let want = (slot.rect.x, slot.rect.y, size);
            if obj.placed == Some(want) {
                continue;
            }
            if obj.sampled != size {
                flatland
                    .set_image_sample_region(
                        &obj.content_id,
                        &RectF { x: 0.0, y: 0.0, width: size as f32, height: size as f32 },
                    )
                    .context("chip SetImageSampleRegion")?;
                flatland
                    .set_image_destination_size(
                        &obj.content_id,
                        &SizeU { width: size, height: size },
                    )
                    .context("chip SetImageDestinationSize")?;
                obj.sampled = size;
            }
            flatland
                .set_translation(&obj.transform_id, &Vec_ { x: slot.rect.x, y: slot.rect.y })
                .context("chip SetTranslation")?;
            obj.placed = Some(want);
        }
        Ok(())
    }

    /// Light or unlight one chip: **one `SetOpacity`**, the whole of the
    /// hover path's cost. Returns whether anything changed.
    pub fn set_lit(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        control: WindowControl,
        on: bool,
    ) -> Result<bool, Error> {
        let Some(obj) = self.chips.iter_mut().find(|c| c.control == control) else {
            return Ok(false);
        };
        if obj.lit == on {
            return Ok(false);
        }
        flatland
            .set_opacity(&obj.transform_id, if on { 1.0 } else { 0.0 })
            .context("chip SetOpacity(lit)")?;
        obj.lit = on;
        Ok(true)
    }

    /// How many chips are lit -- the Inspect gauge.
    pub fn lit_count(&self) -> u64 {
        self.chips.iter().filter(|c| c.lit).count() as u64
    }

    /// Show or hide the whole set -- the gating that follows the title tile
    /// (hidden for fullscreen, where the WM owns no chrome). Nested Flatland
    /// opacities multiply, so this composes with the per-chip lit state.
    pub fn set_visible(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        visible: bool,
    ) -> Result<(), Error> {
        let o = if visible { 1.0 } else { 0.0 };
        if self.root_opacity == o {
            return Ok(());
        }
        flatland.set_opacity(&self.transform_id, o).context("chip SetOpacity(root)")?;
        self.root_opacity = o;
        Ok(())
    }

    /// Release this window's images and transforms (on dismiss).
    pub fn release_resources(&self, flatland: &ui_comp::FlatlandProxy) {
        for c in &self.chips {
            let _ = flatland.release_image(&c.content_id);
            let _ = flatland.release_transform(&c.transform_id);
        }
        let _ = flatland.release_transform(&self.transform_id);
    }
}
