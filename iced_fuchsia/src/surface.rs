// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Allocates a sysmem buffer collection of N BGRA8888 VMOs, maps each one into
//! our address space (via `mapped-vmo`), and registers each buffer as a
//! Flatland `Image`. iced renders **straight into** one buffer per frame (B32):
//! there is no intermediate pixmap and no copy.
//!
//! Reference: `//src/lib/ui/carnelian/src/view/strategies/flatland.rs::Plumber::new`

use crate::error::{Error, Result};
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::SizeU;
use fidl_fuchsia_ui_composition as flatland;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use mapped_vmo::Mapping;

/// Triple-buffered, as the libcosmic runtime is: one buffer on screen, one
/// waiting for its release fence, one to render into. Two starves -- the B10
/// write-up records why -- and on this path a starved pool used to lose the
/// frame outright (B32).
pub const RENDER_BUFFER_COUNT: usize = 3;

const BYTES_PER_PIXEL: usize = 4;

/// The row stride sysmem allocated for `width`, given the collection's
/// negotiated constraints.
///
/// The same arithmetic as `winit_fuchsia_runtime::render_size::stride_bytes_for`,
/// duplicated rather than shared because that crate is not a dependency of
/// this one. Before B32 this path assumed `width * 4`, which is wrong whenever
/// sysmem pads (a `bytes_per_row_divisor` of 64 on FEMU pads every width that
/// is not a multiple of 16), and the image sheared.
pub fn stride_bytes_for(width: u32, min_bytes_per_row: u32, divisor: u32) -> usize {
    let divisor = divisor.max(1);
    let raw = (width * BYTES_PER_PIXEL as u32).max(min_bytes_per_row);
    (raw.div_ceil(divisor) * divisor) as usize
}

/// The width iced must rasterize at so its tightly packed pixmap lines up with
/// the VMO's rows: the stride in pixels. `None` if the stride is not a whole
/// number of pixels or is narrower than the window, in which case no pixmap
/// can describe the buffer (never observed; refused rather than sheared).
pub fn render_width_for(stride_bytes: usize, width: u32) -> Option<u32> {
    if stride_bytes % BYTES_PER_PIXEL != 0 {
        return None;
    }
    let render_width = (stride_bytes / BYTES_PER_PIXEL) as u32;
    (render_width >= width).then_some(render_width)
}

/// One drawable buffer in the collection.
pub struct Buffer {
    pub mapping: Mapping,
    /// B14: the buffer's VMO and negotiated coherency domain, for the cache
    /// clean after iced draws into it (a no-op on x64).
    pub cleaner: camellia_coherency::Cleaner,
    pub content_id: flatland::ContentId,
    /// Whether Scenic may still be reading this buffer. Set when a frame is
    /// rendered into it; cleared when the release fence of the present that
    /// replaced it fires.
    pub in_use: bool,
}

pub struct FuchsiaSurface {
    pub buffers: Vec<Buffer>,
    /// The window's size, which is also the images' size.
    pub width: u32,
    pub height: u32,
    pub stride_bytes: usize,
    /// `stride_bytes / 4`: what iced rasterizes at (B32).
    pub render_width: u32,
    /// Index into `buffers` of the next buffer to try.
    pub next_index: usize,
}

impl FuchsiaSurface {
    pub async fn new(
        flatland: &flatland::FlatlandProxy,
        allocator: &flatland::AllocatorProxy,
        width: u32,
        height: u32,
        first_content_id: u64,
    ) -> Result<Self> {
        let mut buffer_allocator = BufferCollectionAllocator::new(
            width,
            height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            RENDER_BUFFER_COUNT,
        )
        .map_err(|e| Error::BufferAllocation(format!("new: {e}")))?;
        buffer_allocator
            .set_name(100, "IcedFuchsiaSurface")
            .map_err(|e| Error::BufferAllocation(format!("set_name: {e}")))?;

        // Hand a sysmem token to Flatland's Allocator.
        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| Error::BufferAllocation(format!("duplicate_token: {e}")))?;
        let tokens = BufferCollectionTokenPair::new();
        let args = flatland::RegisterBufferCollectionArgs {
            export_token: Some(tokens.export_token),
            buffer_collection_token2: Some(scenic_token),
            ..Default::default()
        };
        allocator
            .register_buffer_collection(args)
            .await?
            .map_err(|e| Error::BufferAllocation(format!("register: {e:?}")))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| Error::BufferAllocation(format!("allocate: {e}")))?;

        // B32: the stride is what sysmem allocated, not `width * 4`.
        let constraints = buffers_resp
            .settings
            .as_ref()
            .and_then(|s| s.image_format_constraints.as_ref())
            .ok_or_else(|| Error::BufferAllocation("missing image_format_constraints".into()))?;
        let stride_bytes = stride_bytes_for(
            width,
            constraints.min_bytes_per_row.unwrap_or(0),
            constraints.bytes_per_row_divisor.unwrap_or(1),
        );
        let render_width = render_width_for(stride_bytes, width).ok_or_else(|| {
            Error::BufferAllocation(format!(
                "stride {stride_bytes} is not a whole number of pixels for a {width}px surface"
            ))
        })?;
        let vmo_size = stride_bytes * height as usize;
        // B14: what sysmem negotiated -- the fact the cache policy turns on.
        let settings = buffers_resp
            .settings
            .as_ref()
            .ok_or_else(|| Error::BufferAllocation("missing settings".into()))?;
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("iced_fuchsia surface", domain);

        let raw_buffers =
            buffers_resp.buffers.ok_or_else(|| Error::BufferAllocation("no buffers".into()))?;
        let mut buffers = Vec::with_capacity(raw_buffers.len());
        for (idx, vmo_buffer) in raw_buffers.into_iter().enumerate() {
            let vmo = vmo_buffer
                .vmo
                .ok_or_else(|| Error::BufferAllocation(format!("buffer {idx} missing vmo")))?;
            let mapping = Mapping::create_from_vmo(
                &vmo,
                vmo_size,
                zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
            )
            .map_err(|e| Error::BufferAllocation(format!("mmap buffer {idx}: {e}")))?;

            let content_id = flatland::ContentId { value: first_content_id + idx as u64 };
            // Declared at the window's width: the padding columns iced also
            // paints live in the row stride, which Scenic never samples.
            let image_props = flatland::ImageProperties {
                size: Some(SizeU { width, height }),
                ..Default::default()
            };
            let import_token = duplicate_import_token(&tokens.import_token)?;
            flatland.create_image(&content_id, import_token, idx as u32, &image_props)?;
            flatland.set_image_destination_size(&content_id, &SizeU { width, height })?;
            // SrcOver, not Src (C2 §2a): `Src` replaces the destination, so a
            // transparent client pixel would show as black instead of letting
            // the desktop through. For opaque content the two are identical.
            flatland.set_image_blending_function(&content_id, flatland::BlendMode::SrcOver)?;

            buffers.push(Buffer {
                mapping,
                cleaner: camellia_coherency::Cleaner::new(vmo, domain),
                content_id,
                in_use: false,
            });
        }

        Ok(Self { buffers, width, height, stride_bytes, render_width, next_index: 0 })
    }

    /// Whether a buffer is free to render the next frame into.
    pub fn has_free_buffer(&self) -> bool {
        self.buffers.iter().any(|b| !b.in_use)
    }

    /// Reserve the next free buffer and return its index, or `None` if Scenic
    /// holds all of them. The caller renders into it and presents it; its
    /// release fence clears the reservation.
    pub fn acquire_next(&mut self) -> Option<usize> {
        let n = self.buffers.len();
        for offset in 0..n {
            let idx = (self.next_index + offset) % n;
            if !self.buffers[idx].in_use {
                self.next_index = (idx + 1) % n;
                self.buffers[idx].in_use = true;
                return Some(idx);
            }
        }
        None
    }

    /// The buffer at `idx` as a `stride * height` byte slice, for iced to
    /// render into.
    pub fn pixels_mut(&mut self, idx: usize) -> &mut [u8] {
        let (ptr, len) = self.buffers[idx].mapping.as_ptr_len();
        debug_assert_eq!(len, self.stride_bytes * self.height as usize);
        // Safety: the mapping is live for as long as `self` and this borrow,
        // and it is used only on this thread; Scenic reads the buffer only
        // after the present that follows the render.
        unsafe { std::slice::from_raw_parts_mut(ptr, len) }
    }

    /// B14: clean all of buffer `idx` after iced has drawn into it, before the
    /// present. This path repaints the whole surface every frame, so the whole
    /// buffer is what was written. A no-op on x64 and for a CPU-domain
    /// collection.
    pub fn clean_after_render(&self, idx: usize) {
        self.buffers[idx].cleaner.clean(0, (self.stride_bytes * self.height as usize) as u64);
    }

    /// Mark a buffer free again (its release fence fired).
    pub fn release_by_content_id(&mut self, content_id: u64) {
        for b in self.buffers.iter_mut() {
            if b.content_id.value == content_id {
                b.in_use = false;
            }
        }
    }

    /// Give this generation's images back to Flatland (B32). Called when a
    /// resize replaces the surface. Before this, the old images stayed
    /// registered for the life of the view: one leaked generation per resize,
    /// and one per launch. Flatland collects a released image once nothing
    /// shows it, and the present that follows the resize sets the new
    /// generation's content, so this needs no present of its own.
    pub fn release_images(&self, flatland: &flatland::FlatlandProxy) {
        for buffer in &self.buffers {
            let _ = flatland.release_image(&buffer.content_id);
        }
    }
}

fn duplicate_import_token(
    token: &flatland::BufferCollectionImportToken,
) -> Result<flatland::BufferCollectionImportToken> {
    let value = token.value.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
    Ok(flatland::BufferCollectionImportToken { value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aligned_width_needs_no_padding() {
        // 400 px * 4 = 1600, a multiple of FEMU's 64-byte divisor.
        let stride = stride_bytes_for(400, 0, 64);
        assert_eq!(stride, 1600);
        assert_eq!(render_width_for(stride, 400), Some(400));
    }

    /// The defect: an unaligned width is padded by sysmem, and the pixmap
    /// must be as wide as the padded row or every row lands further left.
    #[test]
    fn an_unaligned_width_renders_at_the_padded_row() {
        // 392 px * 4 = 1568, rounded up to 1600.
        let stride = stride_bytes_for(392, 0, 64);
        assert_eq!(stride, 1600);
        assert_eq!(render_width_for(stride, 392), Some(400));
    }

    #[test]
    fn min_bytes_per_row_wins_when_larger() {
        assert_eq!(stride_bytes_for(10, 256, 64), 256);
        // And a zero divisor is treated as 1.
        assert_eq!(stride_bytes_for(10, 0, 0), 40);
    }

    #[test]
    fn a_stride_that_is_not_whole_pixels_is_refused() {
        assert_eq!(render_width_for(1602, 400), None);
        // Nor may the stride be narrower than the window.
        assert_eq!(render_width_for(1596, 400), None);
    }
}
