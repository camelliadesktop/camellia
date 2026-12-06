// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4.1 / G4b — the WM-composited mouse cursor.
//!
//! The cursor is one Flatland transform holding one image: the whole shape
//! atlas ([`crate::render::cursor_shapes`]), GNOME's Adwaita cursors drawn from
//! SVG at the pointer size times the display scale. The transform is the
//! **last** child of the WM's root transform, so it draws above every window
//! and above chrome -- the top of A7's overlay band.
//!
//! Everything but a size change is a transform or content op, never a raster:
//!
//! - **motion** -> `SetTranslation` (one per frame while moving, coalesced by
//!   B4's present scheduler);
//! - **shape change**, and each **spinner frame** -> `SetImageSampleRegion`
//!   over the atlas, one call, only when the cell actually changes;
//! - **show/hide** -> `SetOpacity`.
//!
//! All are no-op-guarded against cached state, the B5 pattern: a mouse that
//! moves within one pixel, or a hover that stays on one affordance, issues no
//! Flatland op at all.
//!
//! A **pointer-size change** draws a new atlas: [`Cursor::begin_rebuild`]
//! spawns the allocation and the raster (the raster on a worker thread,
//! `fuchsia_async::unblock`), the old atlas stays on screen meanwhile, and
//! [`Cursor::finish_rebuild`] swaps the new one in (G4b §3.2).
//!
//! This is what retired `scene-manager-cursor.patch`: shape authority lives in
//! the component that knows about chrome, resize edges and grabs, and the
//! shapes an application asks for arrive through `camellia.window`.

use std::sync::Arc;

use anyhow::{Context, Error, anyhow};
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::{RectF, SizeU, Vec_};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use fuchsia_scenic::flatland::IdGenerator;
use futures::channel::mpsc::UnboundedSender;
use log::warn;
use mapped_vmo::Mapping;

use crate::messages::MessageInternal;
use crate::render::cursor_shapes::{
    AtlasLayout, CursorArt, PointerSize, Rebuilds, ShapeSlice, cell_px,
};
use crate::render::hover::CursorShape;

/// One drawn atlas: a Flatland image and the layout it was drawn with.
pub struct AtlasImage {
    content_id: ui_comp::ContentId,
    /// Keeps the atlas VMO mapping alive while Scenic samples it.
    _mapping: Mapping,
    layout: AtlasLayout,
    pub size: PointerSize,
    /// Nanoseconds the raster took (Inspect, and the bring-up log).
    pub raster_ns: i64,
}

impl AtlasImage {
    /// Allocate an atlas for `size` at `scale`, draw `art` into it on a worker
    /// thread, and create it as Flatland image `content_id`.
    pub async fn build(
        flatland: ui_comp::FlatlandProxy,
        allocator: ui_comp::AllocatorProxy,
        content_id: ui_comp::ContentId,
        art: Arc<CursorArt>,
        size: PointerSize,
        scale: f32,
    ) -> Result<Self, Error> {
        let layout = AtlasLayout::new(cell_px(size, scale), art.hotspots.clone());
        let (width, height) = layout.size();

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

        // Honor the sysmem-negotiated row stride: copying at width*4 into a
        // padded buffer would shear the image diagonally.
        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("cursor: missing settings"))?;
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("cursor: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (width * 4).max(min_bytes_per_row);
        let stride = (raw_stride.div_ceil(divisor) * divisor) as usize;
        let vmo_size = stride * height as usize;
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

        // The raster: 152 blurred SVGs is real work, so it runs on a worker
        // thread and the WM's loop keeps serving input meanwhile.
        let raster_start = zx::MonotonicInstant::get().into_nanos();
        let thread_layout = layout.clone();
        let pixels = fuchsia_async::unblock(move || -> Result<Vec<u8>, Error> {
            let mut buf = vec![0u8; vmo_size];
            art.raster(&thread_layout, &mut buf, stride)?;
            Ok(buf)
        })
        .await?;
        mapping.write_at(0, &pixels);
        // B14: written once; visible to the device before the first present.
        camellia_coherency::Cleaner::new(vmo, domain).clean(0, vmo_size as u64);
        let raster_ns = zx::MonotonicInstant::get().into_nanos() - raster_start;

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
        // SrcOver so the anti-aliased edges and the shadow blend over whatever
        // is beneath. The image exists from here on: release it on failure.
        if let Err(e) =
            flatland.set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
        {
            let _ = flatland.release_image(&content_id);
            return Err(e).context("cursor SetImageBlendingFunction");
        }

        Ok(Self { content_id, _mapping: mapping, layout, size, raster_ns })
    }

    fn slice(&self, shape: CursorShape, frame: u32) -> ShapeSlice {
        self.layout.slice(shape, frame)
    }
}

pub struct Cursor {
    pub transform_id: ui_comp::TransformId,
    atlas: AtlasImage,
    art: Arc<CursorArt>,
    scale: f32,
    /// G4b: pointer-size rebuilds, one at a time, latest wins.
    rebuilds: Rebuilds,
    /// Cached applied state, so every setter is a no-op when unchanged.
    shape: CursorShape,
    frame: u32,
    slice: ShapeSlice,
    pos: (i32, i32),
    opacity: f32,
}

impl Cursor {
    /// Load the packaged artwork, draw the atlas, and create the cursor
    /// transform. The caller adds the transform to the root **last** so it
    /// composites above everything.
    ///
    /// The cursor starts hidden: it becomes visible on the first pointer
    /// sample, so a touch-only device (which has no hover, and where the
    /// interposer is deliberately not engaged -- G4 §7.2) never shows one.
    pub async fn new(
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
        size: PointerSize,
        scale: f32,
    ) -> Result<Self, Error> {
        let art = Arc::new(
            fuchsia_async::unblock(|| CursorArt::load_dir(CursorArt::DIR))
                .await
                .context("loading the cursor artwork")?,
        );
        let content_id = id_gen.next_content_id();
        let atlas = AtlasImage::build(
            flatland.clone(),
            allocator.clone(),
            content_id,
            art.clone(),
            size,
            scale,
        )
        .await?;

        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("cursor create_transform")?;
        flatland.set_content(&transform_id, &atlas.content_id).context("cursor set_content")?;
        // The cursor is decoration: it must never absorb a hit, or the WM's own
        // interposer would resolve every sample to the cursor itself.
        flatland.set_hit_regions(&transform_id, &[]).context("cursor SetHitRegions(empty)")?;

        let shape = CursorShape::Default;
        let slice = atlas.slice(shape, 0);
        let mut cursor = Self {
            transform_id,
            atlas,
            art,
            scale,
            rebuilds: Rebuilds::new(size),
            shape,
            frame: 0,
            slice,
            // Seeded so the first real call issues its op.
            pos: (i32::MIN, i32::MIN),
            opacity: 1.0,
        };
        cursor.apply_slice(flatland)?;
        cursor.set_visible(flatland, false)?;
        Ok(cursor)
    }

    /// Nanoseconds the current atlas took to draw.
    pub fn raster_ns(&self) -> i64 {
        self.atlas.raster_ns
    }

    pub fn size(&self) -> PointerSize {
        self.atlas.size
    }

    pub fn shape(&self) -> CursorShape {
        self.shape
    }

    pub fn is_visible(&self) -> bool {
        self.opacity > 0.5
    }

    /// The current cell's edge in pixels (Inspect: what the size setting
    /// produced).
    pub fn cell_px(&self) -> u32 {
        self.atlas.layout.cell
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

    /// Switch shape (from its first frame). One `SetImageSampleRegion`, no
    /// raster.
    pub fn set_shape(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        shape: CursorShape,
    ) -> Result<(), Error> {
        if shape == self.shape {
            return Ok(());
        }
        self.shape = shape;
        self.frame = 0;
        self.reslice(flatland)
    }

    /// G4b: show frame `frame` of an animated shape. A no-op for a still one
    /// and for the frame already shown.
    pub fn set_frame(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        frame: u32,
    ) -> Result<(), Error> {
        let frame = frame % self.shape.frames();
        if frame == self.frame {
            return Ok(());
        }
        self.frame = frame;
        self.reslice(flatland)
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

    /// G4b: the configuration asks for `size`. Starts drawing an atlas for it
    /// unless it is on screen or another rebuild is under way (that one's end
    /// starts this one). The old atlas stays on screen; the new one arrives as
    /// `MessageInternal::CursorAtlasReady`, for [`Self::finish_rebuild`].
    pub fn begin_rebuild(
        &mut self,
        size: PointerSize,
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
        sender: UnboundedSender<MessageInternal>,
    ) {
        if let Some(size) = self.rebuilds.want(size) {
            self.spawn_rebuild(size, flatland, allocator, id_gen, sender);
        }
    }

    /// Draw `size` in the WM's job scope (DEBT14: no detached tasks), and
    /// report the end -- drawn or not -- as `CursorAtlasReady`.
    fn spawn_rebuild(
        &self,
        size: PointerSize,
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
        sender: UnboundedSender<MessageInternal>,
    ) {
        let content_id = id_gen.next_content_id();
        let (flatland, allocator) = (flatland.clone(), allocator.clone());
        let (art, scale) = (self.art.clone(), self.scale);
        crate::scope::jobs().spawn_local(async move {
            let image =
                match AtlasImage::build(flatland.clone(), allocator, content_id, art, size, scale)
                    .await
                {
                    Ok(image) => Some(Box::new(image)),
                    Err(e) => {
                        warn!("G4b: drawing the {} cursor failed: {e:?}", size.name());
                        None
                    }
                };
            if let Err(e) = sender.unbounded_send(MessageInternal::CursorAtlasReady { size, image })
            {
                // The WM is going away: release what was drawn for nothing.
                if let MessageInternal::CursorAtlasReady { image: Some(image), .. } = e.into_inner()
                {
                    let _ = flatland.release_image(&image.content_id);
                }
            }
        });
    }

    /// G4b: a rebuild for `size` ended. Swaps the atlas in if `size` is still
    /// wanted, releases it otherwise, and starts the next rebuild if the
    /// wanted size moved on meanwhile. Returns whether the cursor changed.
    pub fn finish_rebuild(
        &mut self,
        size: PointerSize,
        image: Option<Box<AtlasImage>>,
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
        sender: UnboundedSender<MessageInternal>,
    ) -> Result<bool, Error> {
        let (swap, next) = self.rebuilds.finished(size, image.is_some());
        if let Some(next) = next {
            self.spawn_rebuild(next, flatland, allocator, id_gen, sender);
        }
        let Some(image) = image else { return Ok(false) };
        if !swap {
            flatland.release_image(&image.content_id).context("cursor ReleaseImage(stale)")?;
            return Ok(false);
        }
        flatland
            .set_content(&self.transform_id, &image.content_id)
            .context("cursor set_content(new atlas)")?;
        let old = std::mem::replace(&mut self.atlas, *image);
        flatland.release_image(&old.content_id).context("cursor ReleaseImage(old atlas)")?;
        self.reslice(flatland)?;
        Ok(true)
    }

    /// Re-sample the atlas for the current shape and frame, keeping the
    /// hotspot where it was: a new cell has a new hotspot, and the transform
    /// is positioned by the cell's origin.
    fn reslice(&mut self, flatland: &ui_comp::FlatlandProxy) -> Result<(), Error> {
        let hot = (self.pos.0 + self.slice.hot_x as i32, self.pos.1 + self.slice.hot_y as i32);
        self.slice = self.atlas.slice(self.shape, self.frame);
        self.apply_slice(flatland)?;
        if self.pos != (i32::MIN, i32::MIN) {
            self.pos = (i32::MIN, i32::MIN);
            self.set_position(flatland, hot.0, hot.1)?;
        }
        Ok(())
    }

    fn apply_slice(&self, flatland: &ui_comp::FlatlandProxy) -> Result<(), Error> {
        flatland
            .set_image_sample_region(
                &self.atlas.content_id,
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
                &self.atlas.content_id,
                &SizeU { width: self.slice.w, height: self.slice.h },
            )
            .context("cursor SetImageDestinationSize")
    }
}
