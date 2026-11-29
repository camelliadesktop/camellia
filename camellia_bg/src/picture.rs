// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The picture: decode + scale on a worker thread, then one sysmem buffer and
//! one Flatland image on the loop.
//!
//! Two halves, split by what may block. [`decode`] is CPU work -- a 4K JPEG is
//! tens of milliseconds natively and far more on FEMU -- and runs on a plain
//! `std::thread`, handing back a tightly packed BGRA frame at its final size.
//! [`Picture::upload`] is the Fuchsia half: allocate a single-buffer collection
//! at that size honouring the negotiated stride, copy the rows in, register the
//! image. It is the cursor atlas's exact sequence (`camellia_wm/src/cursor.rs`)
//! for a buffer the WM never sees.
//!
//! Pixels are sRGB bytes straight from the decoder. The buffer is declared
//! `B8G8R8A8`, which Scenic reads as sRGB and decodes on sample -- C0 decision 8
//! (linear floats) applies to `SetSolidFill`, not to images. The image is
//! opaque, so the blend mode is left at Flatland's default.

use anyhow::{Context, Error, anyhow};
use camellia_wallpapers::{Placement, Scaling, placement};
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::SizeU;
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use image::imageops::FilterType;
use mapped_vmo::Mapping;

/// A decoded, placed, tightly packed BGRA frame.
pub struct Frame {
    pub placement: Placement,
    /// `placement.dest.w * placement.dest.h * 4` bytes, B, G, R, A per pixel,
    /// alpha 255.
    pub bgra: Vec<u8>,
    pub decode_ms: u64,
    pub resize_ms: u64,
}

/// Decode `path` and scale it into a `view_w x view_h` view. CPU only; call
/// it off the executor thread.
pub fn decode(path: &str, scaling: Scaling, view_w: u32, view_h: u32) -> Result<Frame, Error> {
    let t0 = std::time::Instant::now();
    let img = image::open(path).with_context(|| format!("decode {path}"))?.into_rgb8();
    let decode_ms = t0.elapsed().as_millis() as u64;

    let (src_w, src_h) = img.dimensions();
    let placement = placement(scaling, src_w, src_h, view_w, view_h)
        .ok_or_else(|| anyhow!("{path}: degenerate size {src_w}x{src_h} into {view_w}x{view_h}"))?;

    let t1 = std::time::Instant::now();
    let crop = placement.crop;
    let dest = placement.dest;
    let sub = image::imageops::crop_imm(&img, crop.x, crop.y, crop.w, crop.h);
    // Triangle (bilinear, area-weighted when shrinking): a 4K source onto a
    // 1080p view wants an averaging filter, not a sharpening one, and it is
    // the cheapest of the separable filters -- this runs once per change.
    // `SubImage` derefs to the view that implements `GenericImageView`.
    let scaled = if (crop.w, crop.h) == (dest.w, dest.h) {
        sub.to_image()
    } else {
        image::imageops::resize(&*sub, dest.w, dest.h, FilterType::Triangle)
    };
    let mut bgra = Vec::with_capacity((dest.w * dest.h * 4) as usize);
    for px in scaled.pixels() {
        let [r, g, b] = px.0;
        bgra.extend_from_slice(&[b, g, r, 255]);
    }
    let resize_ms = t1.elapsed().as_millis() as u64;
    Ok(Frame { placement, bgra, decode_ms, resize_ms })
}

/// C14: the darkest and brightest relative luminance (linear, 0..1) of the
/// strip the panel sits on: the top 5% of the image cropped to 16:9 with
/// `zoom` (FEMU and the NUC are 16:9; 36 design px at 1.35 is 4.5% of 1080),
/// reduced to 64x4 cells with the layer's own triangle filter so a cell is a
/// local average and a stray pixel does not count. The bundled index carries
/// these numbers for the window manager, and the decode test holds them to
/// the packaged files.
// Read by the test only: the index carries the numbers to the window manager.
#[cfg_attr(not(test), allow(dead_code))]
pub fn panel_strip(img: &image::RgbImage) -> (f32, f32) {
    let (w, h) = img.dimensions();
    let crop = placement(Scaling::Zoom, w, h, 1920, 1080)
        .map(|p| p.crop)
        .unwrap_or(camellia_wallpapers::Rect { x: 0, y: 0, w, h });
    let strip_h = ((crop.h as f32 * 0.05).round() as u32).max(1);
    let strip = image::imageops::crop_imm(img, crop.x, crop.y, crop.w, strip_h);
    let cells = image::imageops::resize(&*strip, 64, 4, FilterType::Triangle);
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    cells.pixels().fold((f32::MAX, f32::MIN), |(lo, hi), px| {
        let [r, g, b] = px.0;
        let l = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
        (lo.min(l), hi.max(l))
    })
}

/// C16: the wallpaper's hint colour, sRGB -- the chroma-weighted mean in
/// OKLab of the image cropped to 16:9 with `zoom` and reduced to 96x54 with
/// the layer's triangle filter. Each cell's `L`, `a`, `b` is weighted by its
/// chroma, so a mostly black wallpaper still yields the colour of what is in
/// it. The bundled index carries it for the settings provider, and the decode
/// test holds it to the packaged files.
#[cfg_attr(not(test), allow(dead_code))]
pub fn wallpaper_hint(img: &image::RgbImage) -> (u8, u8, u8) {
    let (w, h) = img.dimensions();
    let crop = placement(Scaling::Zoom, w, h, 1920, 1080)
        .map(|p| p.crop)
        .unwrap_or(camellia_wallpapers::Rect { x: 0, y: 0, w, h });
    let sub = image::imageops::crop_imm(img, crop.x, crop.y, crop.w, crop.h);
    let cells = image::imageops::resize(&*sub, 96, 54, FilterType::Triangle);
    let lin = |c: u8| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (mut sw, mut sl, mut sa, mut sb) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for px in cells.pixels() {
        let [r, g, b] = px.0;
        let (r, g, b) = (lin(r), lin(g), lin(b));
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        let ll = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
        let aa = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
        let bb = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
        let wgt = (aa * aa + bb * bb).sqrt();
        sw += wgt;
        sl += wgt * ll;
        sa += wgt * aa;
        sb += wgt * bb;
    }
    if sw == 0.0 {
        return (0, 0, 0);
    }
    let (ll, aa, bb) = (sl / sw, sa / sw, sb / sw);
    let l = (ll + 0.3963377774 * aa + 0.2158037573 * bb).powi(3);
    let m = (ll - 0.1055613458 * aa - 0.0638541728 * bb).powi(3);
    let s = (ll - 0.0894841775 * aa - 1.2914855480 * bb).powi(3);
    let enc = |v: f64| {
        let v = v.clamp(0.0, 1.0);
        let e = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (e * 255.0).round() as u8
    };
    (
        enc(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
        enc(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
        enc(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
    )
}

/// One uploaded picture: the buffer, its mapping and its Flatland image. Held
/// until the present that replaces it has been issued, then dropped.
pub struct Picture {
    pub content_id: ui_comp::ContentId,
    pub placement: Placement,
    /// Kept so the VMO stays mapped while Scenic samples it; the allocator is
    /// kept so the collection stays alive for the same span.
    _mapping: Mapping,
    _allocator: BufferCollectionAllocator,
    pub upload_ms: u64,
}

impl Picture {
    /// Allocate a single-buffer collection at the frame's size, copy the frame
    /// in at the negotiated stride, and create the Flatland image. The image is
    /// not attached to anything here; the caller sets it as content.
    pub async fn upload(
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        content_id: ui_comp::ContentId,
        frame: &Frame,
    ) -> Result<Self, Error> {
        let t0 = std::time::Instant::now();
        let width = frame.placement.dest.w;
        let height = frame.placement.dest.h;
        let mut buffer_allocator = BufferCollectionAllocator::new(
            width,
            height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            /*buffer_count=*/ 1,
        )
        .map_err(|e| anyhow!("BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaWallpaper")
            .map_err(|e| anyhow!("set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        allocator
            .register_buffer_collection(ui_comp::RegisterBufferCollectionArgs {
                export_token: Some(tokens.export_token),
                buffer_collection_token2: Some(scenic_token),
                ..Default::default()
            })
            .await
            .context("RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("RegisterBufferCollection: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("allocate_buffers: {e}"))?;

        // The negotiated stride, never `width * 4`: the divisor is 64 on FEMU
        // and a row copied at the wrong pitch shears the whole image.
        let settings = buffers_resp.settings.as_ref().ok_or_else(|| anyhow!("missing settings"))?;
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (width * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;
        let vmo_size = stride_bytes * height as usize;

        let mut raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("empty buffer collection"));
        }
        let vmo = raw_buffers.remove(0).vmo.ok_or_else(|| anyhow!("buffer missing vmo"))?;
        let mapping = Mapping::create_from_vmo(
            &vmo,
            vmo_size,
            zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
        )
        .map_err(|e| anyhow!("mmap: {e}"))?;

        let row_bytes = width as usize * 4;
        if frame.bgra.len() != row_bytes * height as usize {
            return Err(anyhow!(
                "frame is {} bytes, expected {}",
                frame.bgra.len(),
                row_bytes * height as usize
            ));
        }
        for row in 0..height as usize {
            mapping
                .write_at(row * stride_bytes, &frame.bgra[row * row_bytes..(row + 1) * row_bytes]);
        }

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
            .context("Flatland.CreateImage")?;
        // The image is exactly the picture's size; `SetImageDestinationSize`
        // is set explicitly rather than trusting a default, because the
        // transform it hangs from is reused across pictures of different sizes.
        flatland
            .set_image_destination_size(&content_id, &SizeU { width, height })
            .context("SetImageDestinationSize")?;

        Ok(Self {
            content_id,
            placement: frame.placement,
            _mapping: mapping,
            _allocator: buffer_allocator,
            upload_ms: t0.elapsed().as_millis() as u64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// K9: every bundled wallpaper decodes with the decoder that ships and
    /// places at the FEMU display size. The set is converted offline (JPEG XL
    /// and SVG originals become JPEG), so this is what proves the conversion
    /// produced files this component can read -- a file it cannot is a
    /// desktop showing nothing, with only a log line to say why.
    #[test]
    fn every_bundled_wallpaper_decodes() {
        const DIR: &str = "/pkg/data/wallpapers";
        let text = std::fs::read_to_string(format!("{DIR}/{}", camellia_wallpapers::INDEX_FILE))
            .expect("the index is packaged with the test");
        let index = camellia_wallpapers::parse_index(&text).expect("index parses");
        assert!(!index.is_empty());
        // C14: every entry's panel strip, measured here and compared with the
        // index; on a mismatch the message is the corrected index values.
        let mut stale = Vec::new();
        let mut measured = Vec::new();
        for e in &index {
            let img = image::open(e.path(DIR)).expect("decodes").into_rgb8();
            let (lo, hi) = panel_strip(&img);
            let (r, g, b) = wallpaper_hint(&img);
            measured.push(format!(
                "{}: panel_strip: Some(({lo:.4}, {hi:.4})), hint: \"#{r:02x}{g:02x}{b:02x}\",",
                e.name
            ));
            let strip_ok = matches!(e.panel_strip,
                Some((a, b)) if (a - lo).abs() <= 0.002 && (b - hi).abs() <= 0.002);
            // C16: within 2 per channel, for the filter's float noise.
            let hint_ok = e.hint_rgb().is_some_and(|(hr, hg, hb)| {
                [(hr, r), (hg, g), (hb, b)].iter().all(|(x, y)| (*x as i16 - *y as i16).abs() <= 2)
            });
            if !(strip_ok && hint_ok) {
                stale.push(e.name.clone());
            }
        }
        assert!(
            stale.is_empty(),
            "index.ron panel_strip / hint is stale for {stale:?}; measured:\n{}",
            measured.join("\n")
        );
        for e in &index {
            let f = decode(&e.path(DIR), Scaling::Zoom, 1920, 1080)
                .unwrap_or_else(|err| panic!("{}: {err:#}", e.name));
            assert_eq!((f.placement.dest.w, f.placement.dest.h), (1920, 1080), "{}", e.name);
            assert_eq!(f.bgra.len(), 1920 * 1080 * 4, "{}", e.name);
            println!("{}: decode {} ms, resize {} ms", e.name, f.decode_ms, f.resize_ms);
        }
    }
}
