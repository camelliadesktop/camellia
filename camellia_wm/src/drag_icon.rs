// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S6d: the drag icon (documentation/s6d_cross_app_dnd.md section 4.3).
//!
//! One envelope of `MAX_DRAG_ICON` pixels a side, allocated at bring-up and
//! hidden, placed just under the cursor in the overlay band. A drag writes
//! its image once (the source's own, or a type glyph drawn here) and crops
//! the envelope to it; the pointer then moves it by `SetTranslation`, as the
//! cursor (composite, don't repaint). A drop that would not be taken shows
//! the icon faded: one image, so there is no double-darkening to avoid.

use anyhow::{Context, Error, anyhow};
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::{RectF, SizeU, Vec_};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use fuchsia_scenic::flatland::IdGenerator;
use mapped_vmo::Mapping;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

/// `camellia.window.MAX_DRAG_ICON`.
pub const ENVELOPE: u32 = 256;

/// How faded the icon is where a drop would not be taken.
const REFUSED_OPACITY: f32 = 0.45;

/// What the fallback glyph shows, from the drag's types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Text,
    Image,
    File,
}

impl Glyph {
    /// `text/*` is text, `image/*` an image, anything else (and files) a file.
    pub fn for_types(files: bool, mime_types: &[String]) -> Self {
        let first = mime_types.first().map(String::as_str).unwrap_or("");
        if files {
            Glyph::File
        } else if first.starts_with("text/") {
            Glyph::Text
        } else if first.starts_with("image/") {
            Glyph::Image
        } else {
            Glyph::File
        }
    }
}

pub struct DragIcon {
    transform_id: ui_comp::TransformId,
    content_id: ui_comp::ContentId,
    mapping: Mapping,
    stride: usize,
    /// The drawn image's size and hotspot.
    size: (u32, u32),
    hotspot: (i32, i32),
    pos: (i32, i32),
    opacity: f32,
}

impl DragIcon {
    /// Allocate the envelope and its transform, hidden. The caller adds the
    /// transform to the root just under the cursor.
    pub async fn new(
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
    ) -> Result<Self, Error> {
        let (width, height) = (ENVELOPE, ENVELOPE);
        let mut buffers = BufferCollectionAllocator::new(
            width,
            height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            1,
        )
        .map_err(|e| anyhow!("drag icon BufferCollectionAllocator::new: {e}"))?;
        buffers
            .set_name(100, "CamelliaDragIcon")
            .map_err(|e| anyhow!("drag icon set_name: {e}"))?;
        let scenic_token = buffers
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("drag icon duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("drag icon RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("drag icon RegisterBufferCollection: {e:?}"))?;
        let resp =
            buffers.allocate_buffers(true).await.map_err(|e| anyhow!("drag icon allocate: {e}"))?;
        let settings = resp.settings.as_ref().ok_or_else(|| anyhow!("drag icon: no settings"))?;
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("drag icon: no image_format_constraints"))?;
        let min_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let stride = ((width * 4).max(min_row).div_ceil(divisor) * divisor) as usize;
        let size = stride * height as usize;
        let vmo = resp
            .buffers
            .and_then(|mut b| if b.is_empty() { None } else { b.remove(0).vmo })
            .ok_or_else(|| anyhow!("drag icon: no buffer"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            size,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("drag icon mmap: {e}"))?;

        let content_id = id_gen.next_content_id();
        flatland
            .create_image(
                &content_id,
                tokens.import_token,
                0,
                &ui_comp::ImageProperties {
                    size: Some(SizeU { width, height }),
                    ..Default::default()
                },
            )
            .context("drag icon CreateImage")?;
        flatland
            .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
            .context("drag icon SetImageBlendingFunction")?;
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("drag icon create_transform")?;
        flatland.set_content(&transform_id, &content_id).context("drag icon set_content")?;
        // Decoration: never a hit target.
        flatland.set_hit_regions(&transform_id, &[]).context("drag icon SetHitRegions")?;
        flatland.set_opacity(&transform_id, 0.0).context("drag icon SetOpacity")?;
        Ok(DragIcon {
            transform_id,
            content_id,
            mapping,
            stride,
            size: (1, 1),
            hotspot: (0, 0),
            pos: (i32::MIN, i32::MIN),
            opacity: 0.0,
        })
    }

    pub fn transform_id(&self) -> &ui_comp::TransformId {
        &self.transform_id
    }

    /// The source's image: BGRA8 premultiplied rows of `width * 4` bytes,
    /// at most the envelope. Anything else is refused (the glyph is drawn).
    pub fn show_image(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        pixels: &[u8],
        width: u32,
        height: u32,
        hotspot: (i32, i32),
    ) -> Result<bool, Error> {
        if width == 0 || height == 0 || width > ENVELOPE || height > ENVELOPE {
            return Ok(false);
        }
        let row = width as usize * 4;
        if pixels.len() < row * height as usize {
            return Ok(false);
        }
        for y in 0..height as usize {
            self.mapping.write_at(y * self.stride, &pixels[y * row..(y + 1) * row]);
        }
        self.crop(flatland, width, height, hotspot)?;
        Ok(true)
    }

    /// The fallback: a type glyph, `count > 1` drawn as a small stack.
    pub fn show_glyph(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        glyph: Glyph,
        count: u32,
        scale: f32,
    ) -> Result<(), Error> {
        let side = ((56.0 * scale).round() as u32).clamp(16, ENVELOPE);
        let mut pixmap = Pixmap::new(side, side).ok_or_else(|| anyhow!("drag glyph Pixmap"))?;
        draw_glyph(&mut pixmap, glyph, count, side as f32);
        // tiny-skia is RGBA; Flatland's image is BGRA (C0).
        let mut data = pixmap.take();
        for px in data.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let row = side as usize * 4;
        for y in 0..side as usize {
            self.mapping.write_at(y * self.stride, &data[y * row..(y + 1) * row]);
        }
        // The pointer sits at the glyph's top-left corner, a little inside.
        let hot = (side as f32 * 0.15) as i32;
        self.crop(flatland, side, side, (-hot, -hot))
    }

    fn crop(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        width: u32,
        height: u32,
        hotspot: (i32, i32),
    ) -> Result<(), Error> {
        self.size = (width, height);
        self.hotspot = hotspot;
        self.pos = (i32::MIN, i32::MIN);
        flatland
            .set_image_sample_region(
                &self.content_id,
                &RectF { x: 0.0, y: 0.0, width: width as f32, height: height as f32 },
            )
            .context("drag icon SetImageSampleRegion")?;
        flatland
            .set_image_destination_size(&self.content_id, &SizeU { width, height })
            .context("drag icon SetImageDestinationSize")
    }

    /// Follow the pointer.
    pub fn set_position(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        let want = (x - self.hotspot.0, y - self.hotspot.1);
        if want == self.pos {
            return Ok(());
        }
        self.pos = want;
        flatland
            .set_translation(&self.transform_id, &Vec_ { x: want.0, y: want.1 })
            .context("drag icon SetTranslation")
    }

    /// Shown (full when a drop would be taken, faded when not) or hidden.
    pub fn set_state(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        shown: bool,
        accepted: bool,
    ) -> Result<(), Error> {
        let want = match (shown, accepted) {
            (false, _) => 0.0,
            (true, true) => 1.0,
            (true, false) => REFUSED_OPACITY,
        };
        if (want - self.opacity).abs() < f32::EPSILON {
            return Ok(());
        }
        self.opacity = want;
        flatland.set_opacity(&self.transform_id, want).context("drag icon SetOpacity")
    }
}

/// A rounded card with the type's mark, light on a dark card (it sits over
/// anything, so it carries its own contrast); a stack for several items.
fn draw_glyph(pixmap: &mut Pixmap, glyph: Glyph, count: u32, side: f32) {
    let card = |pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, shade: u8| {
        let r = w * 0.12;
        let mut pb = PathBuilder::new();
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.quad_to(x + w, y, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.quad_to(x + w, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.quad_to(x, y + h, x, y + h - r);
        pb.line_to(x, y + r);
        pb.quad_to(x, y, x + r, y);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(shade, shade, shade + 4, 235);
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            let mut edge = Paint::default();
            edge.set_color_rgba8(255, 255, 255, 70);
            edge.anti_alias = true;
            let stroke = Stroke { width: (side / 48.0).max(1.0), ..Default::default() };
            pm.stroke_path(&path, &edge, &stroke, Transform::identity(), None);
        }
    };
    let (w, h) = (side * 0.62, side * 0.74);
    let (x0, y0) = (side * 0.15, side * 0.12);
    if count > 1 {
        let back = (count.min(3) - 1) as f32;
        for i in (1..=back as u32).rev() {
            let off = side * 0.06 * i as f32;
            card(pixmap, x0 + off, y0 - off * 0.2 + off, w, h, 52);
        }
    }
    card(pixmap, x0, y0, w, h, 40);

    let mut ink = Paint::default();
    ink.set_color_rgba8(235, 235, 240, 255);
    ink.anti_alias = true;
    let line = |pm: &mut Pixmap, x1: f32, y1: f32, x2: f32, y2: f32, width: f32| {
        let mut pb = PathBuilder::new();
        pb.move_to(x1, y1);
        pb.line_to(x2, y2);
        if let Some(path) = pb.finish() {
            let stroke =
                Stroke { width, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
            pm.stroke_path(&path, &ink, &stroke, Transform::identity(), None);
        }
    };
    let (ix, iy, iw, ih) = (x0 + w * 0.2, y0 + h * 0.2, w * 0.6, h * 0.6);
    let thick = (side / 22.0).max(1.0);
    match glyph {
        Glyph::Text => {
            for (i, frac) in [1.0, 0.8, 1.0, 0.6].iter().enumerate() {
                let y = iy + ih * (0.1 + 0.27 * i as f32);
                line(pixmap, ix, y, ix + iw * frac, y, thick);
            }
        }
        Glyph::Image => {
            // A frame, a sun and two hills.
            let mut pb = PathBuilder::new();
            pb.move_to(ix, iy + ih);
            pb.line_to(ix + iw * 0.35, iy + ih * 0.45);
            pb.line_to(ix + iw * 0.6, iy + ih * 0.75);
            pb.line_to(ix + iw * 0.78, iy + ih * 0.55);
            pb.line_to(ix + iw, iy + ih);
            pb.close();
            if let Some(path) = pb.finish() {
                pixmap.fill_path(&path, &ink, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(sun) = PathBuilder::from_circle(ix + iw * 0.75, iy + ih * 0.2, iw * 0.11) {
                pixmap.fill_path(&sun, &ink, FillRule::Winding, Transform::identity(), None);
            }
        }
        Glyph::File => {
            // A page with a folded corner.
            let f = iw * 0.32;
            let mut pb = PathBuilder::new();
            pb.move_to(ix, iy);
            pb.line_to(ix + iw - f, iy);
            pb.line_to(ix + iw, iy + f);
            pb.line_to(ix + iw, iy + ih);
            pb.line_to(ix, iy + ih);
            pb.close();
            pb.move_to(ix + iw - f, iy);
            pb.line_to(ix + iw - f, iy + f);
            pb.line_to(ix + iw, iy + f);
            if let Some(path) = pb.finish() {
                let stroke = Stroke {
                    width: thick,
                    line_join: tiny_skia::LineJoin::Round,
                    ..Default::default()
                };
                pixmap.stroke_path(&path, &ink, &stroke, Transform::identity(), None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_glyph_follows_the_type() {
        let t = |m: &str| vec![m.to_string()];
        assert_eq!(Glyph::for_types(false, &t("text/plain;charset=utf-8")), Glyph::Text);
        assert_eq!(Glyph::for_types(false, &t("image/png")), Glyph::Image);
        assert_eq!(Glyph::for_types(false, &t("application/pdf")), Glyph::File);
        assert_eq!(Glyph::for_types(true, &t("image/png")), Glyph::File);
        assert_eq!(Glyph::for_types(false, &[]), Glyph::File);
    }

    #[test]
    fn every_glyph_inks_its_card() {
        for glyph in [Glyph::Text, Glyph::Image, Glyph::File] {
            for count in [1, 3] {
                let mut pm = Pixmap::new(56, 56).unwrap();
                draw_glyph(&mut pm, glyph, count, 56.0);
                let lit = pm.data().chunks_exact(4).filter(|p| p[0] > 200 && p[3] > 200).count();
                assert!(lit > 20, "{glyph:?} x{count}: {lit} light pixels");
            }
        }
    }
}
