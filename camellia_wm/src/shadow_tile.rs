// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C3 — soft drop shadows: the Flatland half.
//!
//! Two objects, and the split between them is the whole point of the design:
//!
//! - [`ShadowTexture`] — **one** pre-blurred rounded-rect, allocated and
//!   rasterized once at bring-up (and again only when the theme changes it).
//!   Scenic places no uniqueness constraint on a `CreateImage` `vmo_index`
//!   (`flatland.cc:1452-1530`), so every window's eight slices are eight
//!   *views* of this one buffer, not eight copies.
//! - [`WindowShadow`] — one root transform plus eight child transforms and
//!   images per window, each child sampling a different region of that shared
//!   texture ([`crate::render::shadow::slices`]).
//!
//! Position lives on the root and size lives on the children, so the common
//! case stays cheap: a **move is one `SetTranslation`**, a **focus change is
//! one `SetOpacity`**, and a resize is at most sixteen calls, all no-op-guarded
//! and coalesced under B4's single present. Nothing here ever rasterizes.
//!
//! Design:
//! [documentation/c3_drop_shadows.md](../../../documentation/c3_drop_shadows.md).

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

use crate::chrome::{Rgba, duplicate_import_token};
use crate::layout::Rect;
use crate::render::shadow::{self, ShadowGeometry, SlicePos};

/// The one shared, pre-blurred shadow texture.
pub struct ShadowTexture {
    /// Kept so each window can mint its own images over the same buffer.
    import_token: ui_comp::BufferCollectionImportToken,
    /// Keeps the VMO mapping alive for the process lifetime; Scenic samples
    /// the buffer directly and we write it once per theme.
    mapping: Mapping,
    /// B14: the VMO and coherency domain, for the clean after a raster.
    cleaner: camellia_coherency::Cleaner,
    stride_bytes: usize,
    pub geometry: ShadowGeometry,
    size: u32,
    /// Nanoseconds the one-shot blur took, for the bring-up log.
    pub raster_ns: i64,
}

impl ShadowTexture {
    /// Allocate the texture buffer and blur the shadow into it once.
    ///
    /// The buffer is sized for `max_geometry`, the largest shape the theme is
    /// allowed to ask for, so a live theme reload can re-blur in place instead
    /// of reallocating and re-creating every window's images.
    pub async fn new(
        allocator: &ui_comp::AllocatorProxy,
        max_geometry: ShadowGeometry,
        geometry: ShadowGeometry,
        color: Rgba,
        offset_y: i32,
    ) -> Result<Self, Error> {
        let size = max_geometry.texture_size();
        let mut buffer_allocator = BufferCollectionAllocator::new(
            size,
            size,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            /*buffer_count=*/ 1,
        )
        .map_err(|e| anyhow!("shadow BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaShadow")
            .map_err(|e| anyhow!("shadow set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("shadow duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("shadow RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("shadow RegisterBufferCollection: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("shadow allocate_buffers: {e}"))?;

        // Honor the sysmem-negotiated row stride. The texture is narrow, so the
        // padding is real and copying at `width * 4` would shear it — the trap
        // `cursor.rs` documents for the equally narrow shape atlas.
        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("shadow: missing settings"))?;
        // B14: the negotiated coherency domain.
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("WM shadow texture", domain);
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("shadow: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (size * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;

        let mut raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("shadow: no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("shadow: empty buffer collection"));
        }
        let vmo = raw_buffers.remove(0).vmo.ok_or_else(|| anyhow!("shadow: buffer missing vmo"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            stride_bytes * size as usize,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("shadow mmap: {e}"))?;

        let mut texture = Self {
            import_token: tokens.import_token,
            mapping,
            cleaner: camellia_coherency::Cleaner::new(vmo, domain),
            stride_bytes,
            geometry,
            size,
            raster_ns: 0,
        };
        texture.raster(geometry, color, offset_y);
        Ok(texture)
    }

    /// Side of the allocated (square) image, in texels. Every window's images
    /// are created at this size and then narrowed with `SetImageSampleRegion`.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Re-blur the texture for a new geometry/colour (a live theme reload).
    ///
    /// Writes into the same buffer, so no image is invalidated — the caller
    /// only has to re-apply each window's slices, which is transform work.
    /// A geometry larger than the buffer is refused rather than truncated.
    pub fn raster(&mut self, geometry: ShadowGeometry, color: Rgba, offset_y: i32) -> bool {
        if geometry.texture_size() > self.size {
            return false;
        }
        let start = zx::MonotonicInstant::get().into_nanos();
        let Some(mut pixmap) = Pixmap::new(self.size, self.size) else {
            return false;
        };
        shadow::draw_texture(&mut pixmap.as_mut(), geometry, color, offset_y);
        let row_bytes = self.size as usize * 4;
        let src = pixmap.data();
        for row in 0..self.size as usize {
            self.mapping
                .write_at(row * self.stride_bytes, &src[row * row_bytes..(row + 1) * row_bytes]);
        }
        // B14: make the writes visible to the device (a no-op on x64).
        self.cleaner.clean(0, (self.stride_bytes * self.size as usize) as u64);
        self.geometry = geometry;
        self.raster_ns = zx::MonotonicInstant::get().into_nanos() - start;
        true
    }

    fn image_token(&self) -> Result<ui_comp::BufferCollectionImportToken, Error> {
        duplicate_import_token(&self.import_token)
    }
}

/// One slice's Flatland objects plus the state last applied to them.
struct SliceObjects {
    transform_id: ui_comp::TransformId,
    content_id: ui_comp::ContentId,
    sample: Option<Rect>,
    dest: Option<Rect>,
    visible: bool,
}

/// One window's shadow: a root transform carrying position and opacity, and
/// eight children carrying the nine-patch slices.
pub(crate) struct WindowShadow {
    /// Attached to `viewports_transform` immediately **before** the window's
    /// own viewport, so the shadow draws under its window but over whatever is
    /// stacked below.
    pub transform_id: ui_comp::TransformId,
    slices: Vec<SliceObjects>,
    /// Cached applied state, so every setter is a no-op when unchanged — the
    /// B5 pattern that makes "a move touches one transform" true.
    pos: (i32, i32),
    size: (u32, u32),
    opacity: f32,
}

impl WindowShadow {
    /// Create the nine transforms and eight images. Synchronous: the buffer is
    /// already allocated and shared, so this is pure Flatland object creation
    /// and fits the sync insert path.
    pub fn new(
        flatland: &ui_comp::FlatlandProxy,
        id_gen: &mut IdGenerator,
        texture: &ShadowTexture,
    ) -> Result<Self, Error> {
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("shadow create_transform")?;
        // Decoration must never absorb a hit. Without this, Flatland's default
        // hit region covers each image and the WM's own G4 interposer resolves
        // a click in a window's shadow margin to the shadow rather than to the
        // desktop or to the window below it.
        flatland.set_hit_regions(&transform_id, &[]).context("shadow SetHitRegions(root)")?;
        // **Start invisible, not opaque.** This transform's opacity is chosen
        // by the caller -- `reconcile_shadows` derives a window's from D4's
        // focus level every layout pass -- and Flatland's default is 1.0, so a
        // caller that never sets it got a shadow at **twice** a focused
        // window's strength rather than no shadow at all. A8 phase 3's popups
        // were that caller, and the failure was a heavy outline round every
        // menu, which reads as a styling choice rather than a bug.
        //
        // Zero makes the same mistake absent instead of wrong, which is the
        // failure a reviewer notices. Windows overwrite it in the layout pass
        // that follows their insert, so nothing visible changes for them.
        flatland.set_opacity(&transform_id, 0.0).context("shadow SetOpacity(initial)")?;

        let side = texture.size();
        let mut slices = Vec::with_capacity(SlicePos::ALL.len());
        for pos in SlicePos::ALL {
            let content_id = id_gen.next_content_id();
            flatland
                .create_image(
                    &content_id,
                    texture.image_token()?,
                    /*vmo_index=*/ 0,
                    &ui_comp::ImageProperties {
                        size: Some(SizeU { width: side, height: side }),
                        ..Default::default()
                    },
                )
                .with_context(|| format!("shadow CreateImage({pos:?})"))?;
            flatland
                .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
                .context("shadow SetImageBlendingFunction")?;
            let child = id_gen.next_transform_id();
            flatland.create_transform(&child).context("shadow child create_transform")?;
            flatland.set_content(&child, &content_id).context("shadow child set_content")?;
            flatland.set_hit_regions(&child, &[]).context("shadow SetHitRegions(slice)")?;
            flatland.add_child(&transform_id, &child).context("shadow add_child")?;
            slices.push(SliceObjects {
                transform_id: child,
                content_id,
                sample: None,
                dest: None,
                visible: true,
            });
        }

        Ok(Self {
            transform_id,
            slices,
            // Sentinels, so the first real call always issues its op.
            pos: (i32::MIN, i32::MIN),
            size: (u32::MAX, u32::MAX),
            // Matches the `SetOpacity(0.0)` above, so the first real setter
            // still writes and a redundant `set_opacity(0.0)` is a no-op.
            opacity: 0.0,
        })
    }

    /// Place the shadow under `rect`.
    ///
    /// Since C5a the *window's* position is carried by its frame transform, so
    /// the shadow root's own translation is a constant offset inside it — this
    /// call is a no-op after the first layout, and a move costs nothing here at
    /// all. The slice geometry depends only on the size, so a resize issues at
    /// most sixteen calls.
    pub fn set_rect(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        rect: Rect,
        geom: ShadowGeometry,
        offset_y: i32,
    ) -> Result<(), Error> {
        let (x, y) = shadow::local_translation(geom, offset_y);
        if self.pos != (x, y) {
            flatland
                .set_translation(&self.transform_id, &Vec_ { x, y })
                .context("shadow SetTranslation")?;
            self.pos = (x, y);
        }
        if self.size == (rect.w, rect.h) {
            return Ok(());
        }
        self.size = (rect.w, rect.h);
        self.apply_slices(flatland, rect, geom, offset_y)
    }

    /// Re-apply every slice for the current size — used on a resize and after
    /// a theme reload changes the geometry.
    pub fn refresh(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        rect: Rect,
        geom: ShadowGeometry,
        offset_y: i32,
    ) -> Result<(), Error> {
        self.size = (u32::MAX, u32::MAX);
        self.pos = (i32::MIN, i32::MIN);
        self.set_rect(flatland, rect, geom, offset_y)
    }

    fn apply_slices(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        rect: Rect,
        geom: ShadowGeometry,
        offset_y: i32,
    ) -> Result<(), Error> {
        let wanted = shadow::slices(rect, geom, offset_y);
        // A slice the geometry dropped (a stretched edge with zero extent on a
        // very small window) is hidden rather than resized to nothing:
        // Flatland has no zero-sized image, and hiding is one call.
        let mut present = [false; SlicePos::ALL.len()];
        for s in &wanted {
            present[s.pos.index()] = true;
            let obj = &mut self.slices[s.pos.index()];
            if obj.sample != Some(s.sample) {
                flatland
                    .set_image_sample_region(
                        &obj.content_id,
                        &RectF {
                            x: s.sample.x as f32,
                            y: s.sample.y as f32,
                            width: s.sample.w as f32,
                            height: s.sample.h as f32,
                        },
                    )
                    .context("shadow SetImageSampleRegion")?;
                obj.sample = Some(s.sample);
            }
            if obj.dest != Some(s.dest) {
                flatland
                    .set_image_destination_size(
                        &obj.content_id,
                        &SizeU { width: s.dest.w, height: s.dest.h },
                    )
                    .context("shadow SetImageDestinationSize")?;
                flatland
                    .set_translation(&obj.transform_id, &Vec_ { x: s.dest.x, y: s.dest.y })
                    .context("shadow slice SetTranslation")?;
                obj.dest = Some(s.dest);
            }
            if !obj.visible {
                flatland
                    .set_opacity(&obj.transform_id, 1.0)
                    .context("shadow slice SetOpacity(1)")?;
                obj.visible = true;
            }
        }
        for (i, obj) in self.slices.iter_mut().enumerate() {
            if !present[i] && obj.visible {
                flatland
                    .set_opacity(&obj.transform_id, 0.0)
                    .context("shadow slice SetOpacity(0)")?;
                obj.visible = false;
            }
        }
        Ok(())
    }

    /// Set the shadow's overall opacity — focus elevation, and `0.0` for a
    /// state that casts no shadow at all. Clamped to `[0, 1]`, because
    /// anything outside it is a Flatland error that would take the session's
    /// channel down.
    pub fn set_opacity(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        opacity: f32,
    ) -> Result<(), Error> {
        let o = if opacity.is_nan() { 0.0 } else { opacity.clamp(0.0, 1.0) };
        if self.opacity == o {
            return Ok(());
        }
        flatland.set_opacity(&self.transform_id, o).context("shadow SetOpacity")?;
        self.opacity = o;
        Ok(())
    }

    /// Release this window's images and transforms (on dismiss).
    pub fn release_resources(&self, flatland: &ui_comp::FlatlandProxy) {
        for s in &self.slices {
            let _ = flatland.release_image(&s.content_id);
            let _ = flatland.release_transform(&s.transform_id);
        }
        let _ = flatland.release_transform(&self.transform_id);
    }
}
