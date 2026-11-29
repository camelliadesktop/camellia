// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The desktop background: one solid colour behind every window.
//!
//! Until now the WM painted nothing at the root, so the desktop was whatever
//! Scenic clears to — black. That is not merely plain: it made C3's drop
//! shadows **invisible**, because a black shadow over a black backdrop is a
//! no-op. Depth cues need something to fall on.
//!
//! It is a Flatland **filled rect** (`CreateFilledRect` + `SetSolidFill`), not
//! an image: no sysmem buffer, no VMO, no raster, no memory beyond the
//! transform. Resizing it is one call, and so is recolouring it, because
//! `SetSolidFill` carries both.
//!
//! Attached as the **first** child of the WM's root transform, so it is below
//! every window, every piece of chrome and the cursor.

use anyhow::{Context, Error};
use fidl_fuchsia_math::SizeU;
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_scenic::flatland::IdGenerator;

use crate::chrome::Rgba;

/// A solid-colour backdrop for the whole display.
pub(crate) struct DesktopBackground {
    /// The first child of the root transform.
    pub transform_id: ui_comp::TransformId,
    content_id: ui_comp::ContentId,
    /// Cached applied state. `SetSolidFill` carries colour *and* size together,
    /// so both are tracked and one call re-applies whichever changed.
    applied: Option<(Rgba, u32, u32)>,
}

impl DesktopBackground {
    /// Create the backdrop. Synchronous and allocation-free — a filled rect
    /// has no buffer behind it.
    pub fn new(
        flatland: &ui_comp::FlatlandProxy,
        id_gen: &mut IdGenerator,
        colour: Rgba,
        width: u32,
        height: u32,
    ) -> Result<Self, Error> {
        let content_id = id_gen.next_content_id();
        flatland.create_filled_rect(&content_id).context("desktop CreateFilledRect")?;
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("desktop create_transform")?;
        flatland.set_content(&transform_id, &content_id).context("desktop set_content")?;
        let mut bg = Self { transform_id, content_id, applied: None };
        bg.set(flatland, colour, width, height)?;
        Ok(bg)
    }

    /// Apply a colour and size. One Flatland call, and a no-op when neither
    /// changed — so this is safe to call from every layout pass.
    pub fn set(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        colour: Rgba,
        width: u32,
        height: u32,
    ) -> Result<(), Error> {
        let want = (colour, width.max(1), height.max(1));
        if self.applied == Some(want) {
            return Ok(());
        }
        // Two C0 points, and they pull in opposite directions:
        //
        // * **No channel reorder** (decision 7). That swap exists because
        //   tiny-skia lays a pixel out as `[r,g,b,a]` while Scenic reads our
        //   buffers as `B8G8R8A8`; a struct with a `red` field has no byte
        //   order to get wrong.
        // * **But the channels must be linear** (decision 8). Unlike an image
        //   buffer, which is declared sRGB and decoded by Vulkan on sample,
        //   `SetSolidFill` has no format attached and Scenic reads its floats
        //   as linear. Passing sRGB straight through rendered `#808080` at
        //   **188** on FEMU — measurably, not subtly, wrong.
        let lin = crate::render::color::srgb_to_linear;
        flatland
            .set_solid_fill(
                &self.content_id,
                &ui_comp::ColorRgba {
                    red: lin(colour.r),
                    green: lin(colour.g),
                    blue: lin(colour.b),
                    alpha: colour.a as f32 / 255.0,
                },
                &SizeU { width: want.1, height: want.2 },
            )
            .context("desktop SetSolidFill")?;
        self.applied = Some(want);
        Ok(())
    }
}
