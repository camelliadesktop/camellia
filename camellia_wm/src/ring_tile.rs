// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C5 — the accent border ring: the Flatland half.
//!
//! Mirrors [`crate::shadow_tile`]'s split. [`RingTexture`] is **one** small
//! four-band buffer for the whole desktop, drawn at bring-up and re-drawn in
//! place on a theme reload; [`WindowRing`] is the per-window object graph.
//!
//! ```text
//! ring_root                     SetTranslation (move), SetOpacity (gating)
//!   ├─ focused_root             SetOpacity  ─┐ focus change is these two calls
//!   │    └─ 8 slices            bands 0 / 2  │ and nothing else
//!   └─ muted_root               SetOpacity  ─┘
//!        └─ 8 slices            bands 1 / 3
//! ```
//!
//! Both sets are co-located and permanently in the scene; focus flips their
//! opacity rather than recolouring anything, which is what makes the signature
//! visual raster-free. Nested Flatland opacities multiply, so the root's
//! gating opacity and a set's focus opacity compose without either knowing
//! about the other.
//!
//! Design:
//! [documentation/c5_accent_border_ring.md](../../../documentation/c5_accent_border_ring.md).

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
use crate::render::corners::CornerRounding;
use crate::render::nine_slice::SlicePos;
use crate::render::ring::{self, RingStyle};

/// The one shared four-band ring texture.
pub struct RingTexture {
    import_token: ui_comp::BufferCollectionImportToken,
    /// Keeps the VMO mapping alive; Scenic samples the buffer directly and we
    /// write it once per theme.
    mapping: Mapping,
    /// B14: the VMO and coherency domain, for the clean after a raster.
    cleaner: camellia_coherency::Cleaner,
    stride_bytes: usize,
    pub style: RingStyle,
    width: u32,
    height: u32,
    /// Nanoseconds the one-shot draw took, for the bring-up log.
    pub raster_ns: i64,
}

impl RingTexture {
    /// Allocate the texture buffer and draw the four bands into it once.
    ///
    /// The buffer is sized for `max_style`, the largest shape the theme may
    /// ask for, so a live reload re-draws in place instead of invalidating
    /// every window's sixteen images.
    pub async fn new(
        allocator: &ui_comp::AllocatorProxy,
        max_style: RingStyle,
        style: RingStyle,
        focused: Rgba,
        muted: Rgba,
    ) -> Result<Self, Error> {
        let (width, height) = max_style.texture_size();
        let mut buffer_allocator = BufferCollectionAllocator::new(
            width,
            height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            /*buffer_count=*/ 1,
        )
        .map_err(|e| anyhow!("ring BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaRing")
            .map_err(|e| anyhow!("ring set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("ring duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("ring RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("ring RegisterBufferCollection: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("ring allocate_buffers: {e}"))?;

        // Honor the sysmem-negotiated row stride: this texture is only a few
        // dozen texels wide, so the padding is real and copying at `width * 4`
        // would shear it (the trap `cursor.rs` documents).
        let settings =
            buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("ring: missing settings"))?;
        // B14: the negotiated coherency domain.
        let domain = camellia_coherency::domain_of!(settings);
        camellia_coherency::log_domain("WM ring texture", domain);
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("ring: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (width * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;

        let mut raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("ring: no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("ring: empty buffer collection"));
        }
        let vmo = raw_buffers.remove(0).vmo.ok_or_else(|| anyhow!("ring: buffer missing vmo"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            stride_bytes * height as usize,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("ring mmap: {e}"))?;

        let mut texture = Self {
            import_token: tokens.import_token,
            mapping,
            cleaner: camellia_coherency::Cleaner::new(vmo, domain),
            stride_bytes,
            style,
            width,
            height,
            raster_ns: 0,
        };
        texture.raster(style, focused, muted);
        Ok(texture)
    }

    /// Dimensions of the allocated image. Every window's images are created at
    /// this size and then narrowed with `SetImageSampleRegion`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Re-draw the four bands for a new style/colours (a live theme reload).
    ///
    /// Writes into the same buffer, so no image is invalidated — the caller
    /// only re-applies each window's slices, which is transform work. A style
    /// larger than the buffer is refused rather than truncated.
    pub fn raster(&mut self, style: RingStyle, focused: Rgba, muted: Rgba) -> bool {
        let (w, h) = style.texture_size();
        if w > self.width || h > self.height {
            return false;
        }
        let start = zx::MonotonicInstant::get().into_nanos();
        let Some(mut pixmap) = Pixmap::new(self.width, self.height) else {
            return false;
        };
        ring::draw_bands(&mut pixmap.as_mut(), style, focused, muted);
        let row_bytes = self.width as usize * 4;
        let src = pixmap.data();
        for row in 0..self.height as usize {
            self.mapping
                .write_at(row * self.stride_bytes, &src[row * row_bytes..(row + 1) * row_bytes]);
        }
        // B14: make the writes visible to the device (a no-op on x64).
        self.cleaner.clean(0, (self.stride_bytes * self.height as usize) as u64);
        self.style = style;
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

/// One of the two co-located slice sets.
struct RingSet {
    root: ui_comp::TransformId,
    slices: Vec<SliceObjects>,
    opacity: f32,
}

/// One window's accent ring.
pub(crate) struct WindowRing {
    /// Attached to `viewports_transform` **after** the window's title tile, so
    /// the ring wraps its own titlebar but stays under any window above it.
    pub transform_id: ui_comp::TransformId,
    focused: RingSet,
    muted: RingSet,
    /// Cached applied state, so every setter is a no-op when unchanged.
    pos: (i32, i32),
    size: (u32, u32),
    rounding: Option<CornerRounding>,
    root_opacity: f32,
}

impl WindowRing {
    /// Create the 3 + 16 transforms and 16 images. Synchronous: the buffer is
    /// already allocated and shared, so this is pure object creation and fits
    /// the sync insert path.
    pub fn new(
        flatland: &ui_comp::FlatlandProxy,
        id_gen: &mut IdGenerator,
        texture: &RingTexture,
    ) -> Result<Self, Error> {
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("ring create_transform")?;
        // The ring is WM-owned chrome, but it sits *inside* the window rect, in
        // the gutter C7 already classifies as the resize band -- so it needs no
        // hit region of its own, and publishing one would only give the G4
        // interposer a second answer to the same question.
        flatland.set_hit_regions(&transform_id, &[]).context("ring SetHitRegions(root)")?;

        let focused = Self::make_set(flatland, id_gen, texture, &transform_id, "focused")?;
        let muted = Self::make_set(flatland, id_gen, texture, &transform_id, "muted")?;

        Ok(Self {
            transform_id,
            focused,
            muted,
            // Sentinels, so the first real call always issues its op.
            pos: (i32::MIN, i32::MIN),
            size: (u32::MAX, u32::MAX),
            rounding: None,
            root_opacity: f32::NAN,
        })
    }

    fn make_set(
        flatland: &ui_comp::FlatlandProxy,
        id_gen: &mut IdGenerator,
        texture: &RingTexture,
        parent: &ui_comp::TransformId,
        label: &str,
    ) -> Result<RingSet, Error> {
        let (tw, th) = texture.size();
        let root = id_gen.next_transform_id();
        flatland
            .create_transform(&root)
            .with_context(|| format!("ring {label} create_transform"))?;
        flatland.set_hit_regions(&root, &[]).context("ring SetHitRegions(set)")?;
        flatland.add_child(parent, &root).context("ring set add_child")?;

        let mut slices = Vec::with_capacity(SlicePos::ALL.len());
        for pos in SlicePos::ALL {
            let content_id = id_gen.next_content_id();
            flatland
                .create_image(
                    &content_id,
                    texture.image_token()?,
                    /*vmo_index=*/ 0,
                    &ui_comp::ImageProperties {
                        size: Some(SizeU { width: tw, height: th }),
                        ..Default::default()
                    },
                )
                .with_context(|| format!("ring CreateImage({label} {pos:?})"))?;
            flatland
                .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
                .context("ring SetImageBlendingFunction")?;
            let child = id_gen.next_transform_id();
            flatland.create_transform(&child).context("ring slice create_transform")?;
            flatland.set_content(&child, &content_id).context("ring slice set_content")?;
            flatland.set_hit_regions(&child, &[]).context("ring SetHitRegions(slice)")?;
            flatland.add_child(&root, &child).context("ring slice add_child")?;
            slices.push(SliceObjects {
                transform_id: child,
                content_id,
                sample: None,
                dest: None,
                visible: true,
            });
        }
        Ok(RingSet { root, slices, opacity: f32::NAN })
    }

    /// Place the ring on `rect`.
    ///
    /// Since C5a the *window's* position is carried by its frame transform and
    /// the ring sits exactly on the frame's origin, so this translation is a
    /// constant and a move costs nothing here. The slice geometry depends only
    /// on the size and on C2's per-corner rounding.
    pub fn set_rect(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        rect: Rect,
        style: RingStyle,
        rounding: CornerRounding,
    ) -> Result<(), Error> {
        let (x, y) = ring::local_translation();
        if self.pos != (x, y) {
            flatland
                .set_translation(&self.transform_id, &Vec_ { x, y })
                .context("ring SetTranslation")?;
            self.pos = (x, y);
        }
        if self.size == (rect.w, rect.h) && self.rounding == Some(rounding) {
            return Ok(());
        }
        self.size = (rect.w, rect.h);
        self.rounding = Some(rounding);
        Self::apply_set(flatland, &mut self.focused, rect, style, true, rounding)?;
        Self::apply_set(flatland, &mut self.muted, rect, style, false, rounding)
    }

    /// Re-apply every slice for the current geometry — used after a theme
    /// reload changes the style, which no size or rounding change can see.
    pub fn refresh(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        rect: Rect,
        style: RingStyle,
        rounding: CornerRounding,
    ) -> Result<(), Error> {
        self.pos = (i32::MIN, i32::MIN);
        self.size = (u32::MAX, u32::MAX);
        self.rounding = None;
        self.set_rect(flatland, rect, style, rounding)
    }

    fn apply_set(
        flatland: &ui_comp::FlatlandProxy,
        set: &mut RingSet,
        rect: Rect,
        style: RingStyle,
        focused: bool,
        rounding: CornerRounding,
    ) -> Result<(), Error> {
        let wanted = ring::slices(rect, style, focused, rounding);
        let mut present = [false; SlicePos::ALL.len()];
        for s in &wanted {
            present[s.pos.index()] = true;
            let obj = &mut set.slices[s.pos.index()];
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
                    .context("ring SetImageSampleRegion")?;
                obj.sample = Some(s.sample);
            }
            if obj.dest != Some(s.dest) {
                flatland
                    .set_image_destination_size(
                        &obj.content_id,
                        &SizeU { width: s.dest.w, height: s.dest.h },
                    )
                    .context("ring SetImageDestinationSize")?;
                flatland
                    .set_translation(&obj.transform_id, &Vec_ { x: s.dest.x, y: s.dest.y })
                    .context("ring slice SetTranslation")?;
                obj.dest = Some(s.dest);
            }
            if !obj.visible {
                flatland.set_opacity(&obj.transform_id, 1.0).context("ring slice show")?;
                obj.visible = true;
            }
        }
        // A slice the geometry dropped (a stretched strip with zero extent on a
        // very small window) is hidden rather than resized to nothing:
        // Flatland has no zero-sized image, and hiding is one call.
        for (i, obj) in set.slices.iter_mut().enumerate() {
            if !present[i] && obj.visible {
                flatland.set_opacity(&obj.transform_id, 0.0).context("ring slice hide")?;
                obj.visible = false;
            }
        }
        Ok(())
    }

    /// Apply the focus styling: **two `SetOpacity` calls**, one per co-located
    /// set. This is the whole of "focus never re-rasterizes", and the seam D4
    /// tweens into a crossfade.
    pub fn set_focus_opacity(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        focused_opacity: f32,
        muted_opacity: f32,
    ) -> Result<(), Error> {
        Self::set_set_opacity(flatland, &mut self.focused, focused_opacity)?;
        Self::set_set_opacity(flatland, &mut self.muted, muted_opacity)
    }

    fn set_set_opacity(
        flatland: &ui_comp::FlatlandProxy,
        set: &mut RingSet,
        opacity: f32,
    ) -> Result<(), Error> {
        let o = if opacity.is_nan() { 0.0 } else { opacity.clamp(0.0, 1.0) };
        if set.opacity == o {
            return Ok(());
        }
        flatland.set_opacity(&set.root, o).context("ring set SetOpacity")?;
        set.opacity = o;
        Ok(())
    }

    /// Show or hide the whole ring — the C5 gating (fullscreen, minimized,
    /// parked). Nested Flatland opacities multiply, so this composes with the
    /// per-set focus opacity without either knowing about the other.
    pub fn set_visible(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        visible: bool,
    ) -> Result<(), Error> {
        let o = if visible { 1.0 } else { 0.0 };
        if self.root_opacity == o {
            return Ok(());
        }
        flatland.set_opacity(&self.transform_id, o).context("ring SetOpacity(root)")?;
        self.root_opacity = o;
        Ok(())
    }

    /// Release this window's images and transforms (on dismiss).
    pub fn release_resources(&self, flatland: &ui_comp::FlatlandProxy) {
        for set in [&self.focused, &self.muted] {
            for s in &set.slices {
                let _ = flatland.release_image(&s.content_id);
                let _ = flatland.release_transform(&s.transform_id);
            }
            let _ = flatland.release_transform(&set.root);
        }
        let _ = flatland.release_transform(&self.transform_id);
    }
}
