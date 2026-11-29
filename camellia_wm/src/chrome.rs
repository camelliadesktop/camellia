// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The WM's chrome **layer**: one transform above the windows, carrying the
//! WM's hit regions and the drag-to-edge / swap-drag snap preview.
//!
//! Until B33 this was a display-sized, triple-buffered sysmem surface plus a
//! CPU pixmap (four full frames, ~33 MB at 1080p) that tiny-skia painted and
//! copied into. B3 moved window chrome into per-window tiles and C2 stopped
//! damaging it, which left one translucent rectangle as its only content. That
//! rectangle is now a Flatland **filled rect** -- `desktop.rs`'s mechanism --
//! so the layer owns no buffer at all.
//!
//! Design: [documentation/b33_snap_preview_filled_rect.md](../../documentation/b33_snap_preview_filled_rect.md).

use anyhow::{Context, Error};
use fidl_fuchsia_math::{SizeU, Vec_};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_scenic::flatland::IdGenerator;

use crate::layout::Rect;

/// RGBA color, 8 bits per channel. tiny_skia's API uses RGBA premul or
/// non-premul; for opaque fills we use non-premul `set_color_rgba8`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn opaque(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
}

/// Per-color palette for chrome.
///
/// The defaults are **libcosmic's own**, measured off a CSD header bar rendered
/// by the toolkit itself rather than re-derived from the palette RON: the
/// header background is `#1B1B1B` (cosmic-dark's `background.base`), focused
/// title text `#E7E7E7` (`background.on`), focused control glyphs `#63D0DF`
/// (`accent_blue`), and everything unfocused `#6E6E6E` (`component.on` blended
/// halfway into the base). So an SSD titlebar and a CSD one match.
#[derive(Clone, Copy, Debug)]
pub struct ChromePalette {
    /// The header bar background. Not focus-dependent — libcosmic's header
    /// keeps one background and recolours its *contents* by focus.
    pub focused: Rgba,
    /// Title text **and** control glyphs when the window is not focused.
    pub unfocused: Rgba,
    /// The close glyph when the window is focused. Defaults to the control
    /// accent, which is what a libcosmic header bar shows; set it to a red for
    /// a destructive tint.
    pub close_button: Rgba,
    /// The minimize/maximize glyphs when the window is focused.
    pub control_accent: Rgba,
    /// C1: titlebar text colour when the window is **focused**. Unfocused text
    /// and glyphs both use `unfocused`, as libcosmic's header bar does.
    pub title_text: Rgba,
    /// The snap preview's colour, drawn at [`PREVIEW_ALPHA`] (the config key
    /// predates B33 and is kept for compatibility; Catppuccin lavender).
    pub resize_handle: Rgba,
}

impl Default for ChromePalette {
    fn default() -> Self {
        Self {
            focused: Rgba::opaque(0x1b, 0x1b, 0x1b),
            unfocused: Rgba::opaque(0x6e, 0x6e, 0x6e),
            close_button: Rgba::opaque(0x63, 0xd0, 0xdf),
            control_accent: Rgba::opaque(0x63, 0xd0, 0xdf),
            title_text: Rgba::opaque(0xe7, 0xe7, 0xe7),
            resize_handle: Rgba::opaque(0xb4, 0xbe, 0xfe),
        }
    }
}

/// The preview's alpha: the translucency it has always had.
pub const PREVIEW_ALPHA: u8 = 0x66;

pub struct ChromeLayer {
    /// Above every window frame. Carries the WM's hit regions (G4's infinite
    /// region, or the fallback per-chrome regions) -- hit regions belong to a
    /// transform, not to its content.
    pub transform_id: ui_comp::TransformId,
    pub palette: ChromePalette,
    /// A6 drag-to-edge snap / A14 swap-drag target preview. When set,
    /// [`Self::apply`] shows a translucent accent rectangle over it.
    pub snap_preview: Option<Rect>,
    /// A child of `transform_id`, so placing the preview never moves the hit
    /// regions.
    preview_transform: ui_comp::TransformId,
    preview_content: ui_comp::ContentId,
    /// What Flatland currently shows, so an unchanged preview issues no call.
    applied: Option<(Rect, Rgba)>,
}

impl ChromeLayer {
    /// Create the layer and its (hidden) preview. Synchronous and
    /// allocation-free. The caller attaches `transform_id` above the windows.
    pub fn new(flatland: &ui_comp::FlatlandProxy, id_gen: &mut IdGenerator) -> Result<Self, Error> {
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("chrome create_transform")?;

        let preview_transform = id_gen.next_transform_id();
        flatland.create_transform(&preview_transform).context("preview create_transform")?;
        flatland.add_child(&transform_id, &preview_transform).context("preview add_child")?;
        let preview_content = id_gen.next_content_id();
        flatland.create_filled_rect(&preview_content).context("preview CreateFilledRect")?;
        // A filled rect defaults to SRC, which would punch an opaque hole in
        // the windows below; the preview is meant to be seen through.
        flatland
            .set_image_blending_function(&preview_content, ui_comp::BlendMode::SrcOver)
            .context("preview SetImageBlendingFunction")?;

        Ok(Self {
            transform_id,
            palette: ChromePalette::default(),
            snap_preview: None,
            preview_transform,
            preview_content,
            applied: None,
        })
    }

    /// Bring the on-screen preview in line with `snap_preview`. A no-op when
    /// nothing changed, so it is safe on every layout pass.
    pub fn apply(&mut self, flatland: &ui_comp::FlatlandProxy) -> Result<(), Error> {
        let colour = Rgba { a: PREVIEW_ALPHA, ..self.palette.resize_handle };
        let want = self.snap_preview.filter(|r| r.w > 0 && r.h > 0).map(|r| (r, colour));
        if want == self.applied {
            return Ok(());
        }
        match want {
            Some((r, c)) => {
                let (red, green, blue, alpha) = crate::render::color::premultiplied_fill(c);
                flatland
                    .set_solid_fill(
                        &self.preview_content,
                        &ui_comp::ColorRgba { red, green, blue, alpha },
                        &SizeU { width: r.w, height: r.h },
                    )
                    .context("preview SetSolidFill")?;
                flatland
                    .set_translation(&self.preview_transform, &Vec_ { x: r.x, y: r.y })
                    .context("preview SetTranslation")?;
                if self.applied.is_none() {
                    flatland
                        .set_content(&self.preview_transform, &self.preview_content)
                        .context("preview SetContent")?;
                }
            }
            // Content id 0 clears a transform's content (`SetContent`).
            None => flatland
                .set_content(&self.preview_transform, &ui_comp::ContentId { value: 0 })
                .context("preview clear")?,
        }
        self.applied = want;
        Ok(())
    }
}

pub(crate) fn duplicate_import_token(
    token: &ui_comp::BufferCollectionImportToken,
) -> Result<ui_comp::BufferCollectionImportToken, Error> {
    let value = token.value.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
    Ok(ui_comp::BufferCollectionImportToken { value })
}

/// Fills `r` with `c`. Colour goes through the C0 policy module — `c` is true
/// RGB, `to_ts_color` reorders it for the target format (C0 decision 7).
pub(crate) fn fill_rect(pix: &mut tiny_skia::PixmapMut<'_>, r: Rect, c: Rgba) {
    let ts_rect = match tiny_skia::Rect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32) {
        Some(r) => r,
        None => return,
    };
    let (r0, g0, b0) = crate::render::color::to_ts_color(c);
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(r0, g0, b0, c.a);
    paint.anti_alias = false;
    pix.fill_rect(ts_rect, &paint, tiny_skia::Transform::identity(), None);
}
