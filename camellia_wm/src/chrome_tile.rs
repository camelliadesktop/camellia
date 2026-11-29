// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B3 + B5 + D3a — per-window chrome tiles: the Flatland adapter for a window's
//! title bar.
//!
//! Each app window gets one [`ChromeTile`] carrying its **title bar**. Since
//! **D3a** that title bar is not one image but **four**, cut along the lines
//! that make each piece invariant under a width change and re-assembled with
//! `SetImageSampleRegion` + `SetImageDestinationSize`
//! ([`crate::render::header`] is the pure half, and the topology mirrors
//! [`crate::ring_tile`]'s):
//!
//! ```text
//! ChromeTile::transform_id      SetTranslation (constant since C5a), SetOpacity
//!   |- left cap                 rounded top-left corner
//!   |- mid                      one column of flat background, stretched
//!   |- right cap                the control row + rounded top-right corner
//!   \- title                    the shaped text, baked opaque over the header
//! ```
//!
//! What that buys, against the substrate B5 established:
//!
//! - **move** → [`ChromeTile::set_position`] (`SetTranslation`) — no raster;
//! - **focus** → [`ChromeTile::raster`] with [`PieceMask::FOCUS`] — the control
//!   glyphs and the title recolour, the background pieces do not;
//! - **hide** (minimize / workspace park) → carried by the C5a frame — no raster;
//! - **resize** → [`ChromeTile::set_geometry`]: two or three no-op-guarded
//!   Flatland calls and **zero bytes written**, where before D3a this
//!   re-rastered the whole display-width strip every frame;
//! - **create / retitle / restyle** → [`ChromeTile::raster`] of just the pieces
//!   that changed.
//!
//! The buffer is allocated **once** (async, at window insert) and never
//! reallocated — that half was already true, and is B11's principle; D3a adds
//! the other half, which is to *crop* rather than redraw. Every per-frame op is
//! synchronous, so it fits the sync `layout_tiles` (see
//! [documentation/b3_b5_per_window_chrome_tiles.md](../../../documentation/b3_b5_per_window_chrome_tiles.md)
//! §2 and
//! [documentation/d3a_sliced_title_bar.md](../../../documentation/d3a_sliced_title_bar.md)).

use anyhow::{Context, Error, anyhow};
use fidl_fuchsia_images2::PixelFormat;
use fidl_fuchsia_math::{RectF, SizeU, Vec_};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_async as fasync;
use fuchsia_framebuffer::FrameUsage;
use fuchsia_framebuffer::sysmem::BufferCollectionAllocator;
use fuchsia_scenic::BufferCollectionTokenPair;
use fuchsia_scenic::flatland::IdGenerator;
use futures::channel::mpsc::UnboundedSender;
use mapped_vmo::Mapping;
use tiny_skia::Pixmap;

use crate::chrome::{ChromePalette, duplicate_import_token};
use crate::chrome_fonts::ChromeFonts;
use crate::layout::{Rect, TileId};
use crate::render::buffer_ring::BufferRing;
use crate::render::control_icons;
use crate::render::corners::{CornerMask, CornerRounding};
use crate::render::header::{
    self, HeaderAtlas, HeaderPiece, HeaderSlice, HeaderSlot, PieceMask, TitleFit, TitlePlacement,
};
use crate::render::hover::ChromeMetrics;
use crate::render::title_text::TitleStyle;
use crate::wm::MessageInternal;

/// Triple-buffered (like the B1 shared surface): on-screen + one awaiting its
/// release fence + one free to draw.
///
/// Before D3a this was load-bearing under a different argument — a resize
/// re-rastered the strip *every frame*, so two buffers could exhaust and fall
/// back to overwriting the on-screen buffer. D3a removes that raster entirely,
/// so the remaining rasters are interaction-paced (focus, retitle, a state
/// change). Three is kept anyway: the cost is one buffer of a small surface and
/// the property it guarantees — the CPU never writes a buffer Scenic may be
/// scanning out — is not one to trade away for it.
const TILE_BUFFER_COUNT: usize = 3;

/// Everything one [`ChromeTile::raster`] needs, gathered so the call site
/// reads as a description of the frame rather than a nine-argument function.
pub(crate) struct TileDraw<'a> {
    pub palette: &'a ChromePalette,
    /// Width of the window's cell. Since D3a this is a *geometry* input, not a
    /// raster input: it decides where the pieces land, never what is in them.
    pub cell_w: u32,
    /// C2/C7: the shared chrome geometry, used for the control layout.
    pub metrics: ChromeMetrics,
    /// C2: the corner mask for the current radius and scale, generated once
    /// per theme reload rather than per tile.
    pub corner_mask: &'a CornerMask,
    /// C2: which of the window's corners round, from its A6 state. Only `tl`
    /// and `tr` are consumed here — the WM owns no bottom pixels yet.
    pub rounding: CornerRounding,
    /// C2: whether a click on the maximize control would *restore* the window,
    /// which is what swaps its glyph (as libcosmic's header bar does).
    pub maximized: bool,
    /// Whether this window is the focused one. libcosmic's header bar colours
    /// its title *and* its control glyphs by focus — accent when focused, a
    /// muted grey when not (`theme/style/iced.rs`'s `Container::HeaderBar`) —
    /// so this is a raster input, not just an opacity.
    pub focused: bool,
    pub title: &'a str,
    pub style: TitleStyle,
}

struct TileBuffer {
    mapping: Mapping,
    /// B14: the buffer's VMO and coherency domain, for the clean after a copy.
    cleaner: camellia_coherency::Cleaner,
    /// One image per **slot**, all five views of this same buffer — the two
    /// mid slots share the atlas's one flat column but need separate images,
    /// because a sample region is a property of the image.
    /// `Flatland.CreateImage` places no uniqueness constraint on `vmo_index`
    /// (`flatland.cc:1452-1530`, verified in C3), which is what makes that
    /// legal.
    content_ids: Vec<ui_comp::ContentId>,
    /// Which pieces this buffer is missing relative to the CPU pixmap. B2's
    /// per-buffer damage rule at piece granularity: a raster dirties the piece
    /// in *every* buffer, and acquiring a buffer copies only what it lacks.
    dirty: PieceMask,
}

/// One piece's Flatland transform and the state last applied to it, so every
/// setter is a no-op when nothing changed.
struct PieceObjects {
    transform_id: ui_comp::TransformId,
    sample: Option<Rect>,
    dest: Option<Rect>,
    visible: bool,
    /// Which buffer's image is currently `SetContent` on this transform.
    content_index: Option<usize>,
}

pub(crate) struct ChromeTile {
    /// Positioned by `SetTranslation`; child of the window's C5a frame.
    pub transform_id: ui_comp::TransformId,
    buffers: Vec<TileBuffer>,
    /// One per [`HeaderSlot`]: the on-screen placements.
    pieces: Vec<PieceObjects>,
    /// One per [`HeaderPiece`]: the columns the last raster actually painted,
    /// which is the width the buffer copy has to carry. Narrowing a piece
    /// leaves stale pixels beyond it, which is safe because they are outside
    /// every slot's sample region.
    painted_w: [u32; 4],
    /// The whole atlas as CPU scratch, drawn in atlas coordinates.
    pixmap: Pixmap,
    stride_bytes: usize,
    atlas: HeaderAtlas,
    ring: BufferRing,
    presented_index: Option<usize>,
    pending_index: Option<usize>,
    /// What the title's last fitting produced. The tile owns it so
    /// `set_geometry` can place the title every frame without re-shaping it,
    /// and so [`header::needs_refit`] can answer "is a new fitting going to
    /// differ?" without shaping anything either.
    title_fit: Option<TitleFit>,
    /// The title's ink width as cosmic-text measured it. Kept as a float so the
    /// centring is bit-for-bit what C1 computed before the header was sliced;
    /// `title_px_w` is its ceiling, which is what a sample region can express.
    title_ink_px: f32,
    title_px_w: u32,
    /// Cached geometry inputs, so a layout pass that changed nothing issues no
    /// Flatland op at all.
    geom: Option<(u32, u32, u32)>,
    // Cached applied transform state.
    pos: (i32, i32),
    opacity: f32,
}

impl ChromeTile {
    /// Allocate the header atlas as `TILE_BUFFER_COUNT` sysmem buffers, plus
    /// one Flatland image per (buffer, piece) and one transform per piece. The
    /// only async method — runs at window insert. The root transform is created
    /// but not yet parented; the caller adds it to the window's C5a frame.
    ///
    /// The atlas is one column wider than the display (`render::header`), so
    /// this is the same allocation the pre-D3a strip made, to within 47 x 4
    /// bytes per buffer.
    pub async fn new(
        flatland: &ui_comp::FlatlandProxy,
        allocator: &ui_comp::AllocatorProxy,
        id_gen: &mut IdGenerator,
        display_w: u32,
        title_h: u32,
        metrics: ChromeMetrics,
    ) -> Result<Self, Error> {
        let reserved_max = control_icons::controls_reserved_width(
            Rect { x: 0, y: 0, w: display_w, h: title_h },
            metrics,
        );
        let atlas = HeaderAtlas::new(display_w, title_h, reserved_max);
        let width = atlas.width();
        let height = atlas.height;

        let mut buffer_allocator = BufferCollectionAllocator::new(
            width,
            height,
            PixelFormat::B8G8R8A8,
            FrameUsage::Cpu,
            TILE_BUFFER_COUNT,
        )
        .map_err(|e| anyhow!("chrome tile BufferCollectionAllocator::new: {e}"))?;
        buffer_allocator
            .set_name(100, "CamelliaChromeTile")
            .map_err(|e| anyhow!("chrome tile set_name: {e}"))?;

        let scenic_token = buffer_allocator
            .duplicate_token()
            .await
            .map_err(|e| anyhow!("chrome tile duplicate_token: {e}"))?;
        let tokens = BufferCollectionTokenPair::new();
        let args = ui_comp::RegisterBufferCollectionArgs {
            export_token: Some(tokens.export_token),
            buffer_collection_token2: Some(scenic_token),
            ..Default::default()
        };
        allocator
            .register_buffer_collection(args)
            .await
            .context("chrome tile RegisterBufferCollection FIDL")?
            .map_err(|e| anyhow!("chrome tile RegisterBufferCollection: {e:?}"))?;

        let buffers_resp = buffer_allocator
            .allocate_buffers(true)
            .await
            .map_err(|e| anyhow!("chrome tile allocate_buffers: {e}"))?;
        let raw_buffers = buffers_resp.buffers.ok_or_else(|| anyhow!("chrome tile: no buffers"))?;
        if raw_buffers.is_empty() {
            return Err(anyhow!("chrome tile: empty buffer collection"));
        }

        let settings = buffers_resp
            .settings
            .as_ref()
            .ok_or_else(|| anyhow!("chrome tile: missing settings"))?;
        let constraints = settings
            .image_format_constraints
            .as_ref()
            .ok_or_else(|| anyhow!("chrome tile: missing image_format_constraints"))?;
        let min_bytes_per_row = constraints.min_bytes_per_row.unwrap_or(0);
        let divisor = constraints.bytes_per_row_divisor.unwrap_or(1).max(1);
        let raw_stride = (width * 4).max(min_bytes_per_row);
        let stride_bytes = (raw_stride.div_ceil(divisor) * divisor) as usize;
        let vmo_size = stride_bytes * (height as usize);
        // B14: logged at debug -- one of these is allocated per window.
        let domain = camellia_coherency::domain_of!(settings);
        log::debug!("B14: chrome tile: coherency domain {}", domain.as_str());

        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("chrome tile create_transform")?;

        let mut buffers = Vec::with_capacity(raw_buffers.len());
        for (idx, vmo_buffer) in raw_buffers.into_iter().enumerate() {
            let vmo =
                vmo_buffer.vmo.ok_or_else(|| anyhow!("chrome tile buffer {idx} missing vmo"))?;
            let mapping = Mapping::create_from_vmo(
                &vmo,
                vmo_size,
                zx::VmarFlags::PERM_READ | zx::VmarFlags::PERM_WRITE,
            )
            .map_err(|e| anyhow!("chrome tile mmap buffer {idx}: {e}"))?;

            let mut content_ids = Vec::with_capacity(HeaderSlot::ALL.len());
            for piece in HeaderSlot::ALL {
                let content_id = id_gen.next_content_id();
                let image_props = ui_comp::ImageProperties {
                    size: Some(SizeU { width, height }),
                    ..Default::default()
                };
                let import_token = duplicate_import_token(&tokens.import_token)?;
                flatland
                    .create_image(&content_id, import_token, idx as u32, &image_props)
                    .with_context(|| format!("chrome tile CreateImage({piece:?})"))?;
                // SrcOver, not Src: a rounded corner's cut-away pixels are
                // transparent and must reveal the desktop rather than punch a
                // black hole in it (C2 §12's finding, in the WM's own surface).
                flatland
                    .set_image_blending_function(&content_id, ui_comp::BlendMode::SrcOver)
                    .context("chrome tile SetImageBlendingFunction")?;
                content_ids.push(content_id);
            }
            // Every buffer starts owing every piece.
            buffers.push(TileBuffer {
                mapping,
                cleaner: camellia_coherency::Cleaner::new(vmo, domain),
                content_ids,
                dirty: PieceMask::ALL,
            });
        }

        // One transform per piece, attached in `HeaderPiece::ALL` order — which
        // is the within-header z-order, and the reason the title (last) draws
        // over the mid. C5a §10.1's lesson applied deliberately rather than by
        // accident: the attachment order here is load bearing, and says so.
        let mut pieces = Vec::with_capacity(HeaderSlot::ALL.len());
        for _ in HeaderSlot::ALL {
            let child = id_gen.next_transform_id();
            flatland.create_transform(&child).context("chrome tile piece create_transform")?;
            // Image content gets no default hit region (C5a corrected C3's
            // belief here); the chrome's hit regions are published by the WM
            // from `render::hover`, which stays the single hit truth.
            flatland.set_hit_regions(&child, &[]).context("chrome tile piece SetHitRegions")?;
            flatland.add_child(&transform_id, &child).context("chrome tile piece add_child")?;
            pieces.push(PieceObjects {
                transform_id: child,
                sample: None,
                dest: None,
                visible: true,
                content_index: None,
            });
        }

        let pixmap = Pixmap::new(width, height)
            .ok_or_else(|| anyhow!("chrome tile Pixmap::new({width}, {height}) failed"))?;

        let mut ring = BufferRing::new(buffers.len());
        let first = ring.acquire_next().expect("fresh ring has a free buffer");
        for (i, obj) in pieces.iter_mut().enumerate() {
            flatland
                .set_content(&obj.transform_id, &buffers[first].content_ids[i])
                .context("chrome tile slot set_content")?;
            obj.content_index = Some(first);
        }

        Ok(Self {
            transform_id,
            buffers,
            pieces,
            pixmap,
            stride_bytes,
            atlas,
            ring,
            presented_index: None,
            pending_index: Some(first),
            painted_w: [0; 4],
            title_fit: None,
            title_ink_px: 0.0,
            title_px_w: 0,
            geom: None,
            // Sentinels so the first real set_* always issues its Flatland op.
            pos: (i32::MIN, i32::MIN),
            opacity: f32::NAN,
        })
    }

    /// The atlas this tile was allocated with. `wm.rs` reads it to decide
    /// whether a title needs re-fitting.
    pub fn atlas(&self) -> &HeaderAtlas {
        &self.atlas
    }

    /// Whether a slot of `avail` pixels needs the title fitted again. Shapes
    /// nothing — see [`header::needs_refit`] for why the answer is usually no.
    pub fn needs_refit(&self, avail: u32) -> bool {
        header::needs_refit(self.title_fit, avail)
    }

    /// **The resize path.** Place the four pieces for a `cell_w`-wide strip:
    /// sample regions, destination sizes and translations, all no-op-guarded.
    ///
    /// Writes **no pixels**. This is the whole of D3a: what used to be a
    /// display-width re-raster every frame of a drag is two or three Flatland
    /// calls, and none at all once the window stops moving.
    pub fn set_geometry(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        cell_w: u32,
        metrics: ChromeMetrics,
        radius: u32,
    ) -> Result<(), Error> {
        if self.geom == Some((cell_w, radius, self.title_px_w)) {
            return Ok(());
        }
        self.geom = Some((cell_w, radius, self.title_px_w));

        let strip = Rect { x: 0, y: 0, w: cell_w, h: self.atlas.height };
        let reserved = control_icons::controls_reserved_width(strip, metrics);
        let (l_w, _) = header::cap_widths(&self.atlas, cell_w, reserved, radius);
        let placement = (self.title_px_w > 0).then(|| TitlePlacement {
            x: header::title_x(cell_w, self.title_ink_px, metrics, l_w, reserved),
            w: self.title_px_w,
        });
        let wanted = header::slices(&self.atlas, cell_w, reserved, radius, placement);

        for (i, slot) in wanted.iter().enumerate() {
            match slot {
                Some(slice) => self.apply_slice(flatland, i, slice)?,
                None => self.hide_piece(flatland, i)?,
            }
        }
        Ok(())
    }

    fn apply_slice(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        index: usize,
        slice: &HeaderSlice,
    ) -> Result<(), Error> {
        // Sample region and destination size are properties of the **image**,
        // not of the transform, so they must be applied to whichever buffer's
        // image this piece is currently showing. A rotation therefore
        // invalidates them, which `flush` records.
        let buffer = self.pieces[index].content_index.unwrap_or(0);
        let content_id = self.buffers[buffer].content_ids[index].clone();
        let obj = &mut self.pieces[index];
        if obj.sample != Some(slice.sample) {
            flatland
                .set_image_sample_region(
                    &content_id,
                    &RectF {
                        x: slice.sample.x as f32,
                        y: slice.sample.y as f32,
                        width: slice.sample.w as f32,
                        height: slice.sample.h as f32,
                    },
                )
                .context("chrome tile SetImageSampleRegion")?;
            obj.sample = Some(slice.sample);
        }
        if obj.dest != Some(slice.dest) {
            flatland
                .set_image_destination_size(
                    &content_id,
                    &SizeU { width: slice.dest.w, height: slice.dest.h },
                )
                .context("chrome tile SetImageDestinationSize")?;
            flatland
                .set_translation(&obj.transform_id, &Vec_ { x: slice.dest.x, y: slice.dest.y })
                .context("chrome tile piece SetTranslation")?;
            obj.dest = Some(slice.dest);
        }
        if !obj.visible {
            flatland.set_opacity(&obj.transform_id, 1.0).context("chrome tile piece show")?;
            obj.visible = true;
        }
        Ok(())
    }

    /// Hide a piece the geometry dropped (a mid with no room, a title with
    /// nothing to draw). Flatland has no zero-sized image, so this is an
    /// opacity, as `ring_tile.rs` does for the same reason.
    fn hide_piece(&mut self, flatland: &ui_comp::FlatlandProxy, index: usize) -> Result<(), Error> {
        let obj = &mut self.pieces[index];
        if obj.visible {
            flatland.set_opacity(&obj.transform_id, 0.0).context("chrome tile piece hide")?;
            obj.visible = false;
        }
        Ok(())
    }

    /// Repaint the named pieces and publish them. Returns the bytes copied into
    /// the buffer VMO, for the B7 counters.
    ///
    /// `which` is D3a's answer to "does this tile need a raster?" — the caller
    /// names the parts that changed, and everything else keeps the pixels it
    /// already has. `PieceMask::NONE` is a legal and common answer.
    pub fn raster(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        draw: &TileDraw<'_>,
        fonts: &mut ChromeFonts,
        which: PieceMask,
    ) -> Result<u64, Error> {
        if which.is_empty() {
            return Ok(0);
        }
        {
            let atlas = self.atlas;
            let mut pix = self.pixmap.as_mut();
            if which.contains(HeaderPiece::LeftCap) {
                header::paint_left_cap(
                    &mut pix,
                    &atlas,
                    draw.palette,
                    draw.corner_mask,
                    draw.rounding,
                );
            }
            if which.contains(HeaderPiece::Mid) {
                header::paint_mid(&mut pix, &atlas, draw.palette);
            }
            if which.contains(HeaderPiece::RightCap) {
                header::paint_right_cap(
                    &mut pix,
                    &atlas,
                    draw.palette,
                    draw.corner_mask,
                    draw.rounding,
                    draw.metrics,
                    draw.maximized,
                    draw.focused,
                );
            }
        }
        if which.contains(HeaderPiece::Title) {
            self.draw_title(draw, fonts);
        }

        // Painted widths decide how much of each piece the buffer copy carries.
        for piece in which.iter() {
            let w = match piece {
                HeaderPiece::Title => self.title_px_w.min(self.atlas.title_w),
                other => self.atlas.bake(other).w,
            };
            self.painted_w[piece.index()] = w;
        }
        // Every buffer now owes these pieces; the one we publish into pays now.
        for b in &mut self.buffers {
            b.dirty.insert(which);
        }
        // A piece's raster may have changed the title's ink width, which the
        // geometry depends on -- so invalidate the geometry cache.
        self.geom = None;
        self.flush(flatland)
    }

    /// Shape and raster the title into its atlas piece.
    ///
    /// The fitting width is **quantised** (`header::fit_avail`): the B6 cache
    /// keys on it, and an unquantised `avail` misses once per frame of a
    /// horizontal drag. The tile keeps the resulting fit so
    /// [`Self::set_geometry`] can place the title without re-shaping it and
    /// [`Self::needs_refit`] can decline to shape it again.
    fn draw_title(&mut self, draw: &TileDraw<'_>, fonts: &mut ChromeFonts) {
        let avail =
            header::title_avail(&self.atlas, draw.cell_w, draw.metrics, draw.corner_mask.radius());
        let fit = header::fit_avail(avail);
        self.title_px_w = 0;
        self.title_ink_px = 0.0;
        if draw.title.is_empty() {
            // Genuinely nothing to draw, at any width: never re-fit.
            self.title_fit = Some(TitleFit { avail_q: fit, ink: 0, ellipsized: false });
            return;
        }
        // There *is* text and it is not being shown -- no room, or the font
        // database is not up yet. `ellipsized` is literally true of that state,
        // and recording it is what lets the title come back when the window is
        // widened again: with `ellipsized: false` the re-fit rule would see
        // `ink = 0`, never fire, and the title would be gone for good.
        let withheld = TitleFit { avail_q: fit, ink: 0, ellipsized: true };
        if fit == 0 {
            self.title_fit = Some(withheld);
            return;
        }
        let Some(shaped) = fonts.shape_title(draw.title, fit, draw.style) else {
            self.title_fit = Some(withheld);
            return;
        };
        let ink = (shaped.width_px.ceil().max(0.0) as u32).min(self.atlas.title_w);
        // Whether the fitting had to shorten the text is what decides if a
        // *wider* slot could ever show more of it -- the whole of the re-fit
        // rule's second clause.
        self.title_fit = Some(TitleFit {
            avail_q: fit,
            ink,
            ellipsized: shaped.text.contains(crate::render::title_text::ELLIPSIS),
        });
        if ink == 0 {
            return;
        }
        self.title_px_w = ink;
        self.title_ink_px = shaped.width_px;
        let bake = self.atlas.bake(HeaderPiece::Title);
        let colour = if draw.focused { draw.style.color } else { draw.palette.unfocused };
        let mut pix = self.pixmap.as_mut();
        // The background goes down first, so the glyph antialiasing blends into
        // the header colour through tiny-skia exactly as C1 established
        // (design §4.4) rather than through Scenic's linear-light compositor.
        header::paint_title_bg(&mut pix, &self.atlas, draw.palette, ink);
        fonts.raster_title(&shaped, &mut pix, bake.x, self.atlas.height, colour);
    }

    /// Copy every dirty piece into a free buffer and point the four pieces'
    /// transforms at it. Returns the bytes written.
    fn flush(&mut self, flatland: &ui_comp::FlatlandProxy) -> Result<u64, Error> {
        // Coalesce a raster burst into the not-yet-presented buffer; else take
        // a free one (falling back to the on-screen buffer only if exhausted,
        // which triple buffering makes unreachable in practice).
        let idx = match self.pending_index {
            Some(p) => p,
            None => self.ring.acquire_next().or(self.presented_index).unwrap_or(0),
        };
        let owed = self.buffers[idx].dirty;
        let mut bytes = 0u64;
        for piece in owed.iter() {
            let bake = self.atlas.bake(piece);
            let w = self.painted_w[piece.index()].min(bake.w);
            if w > 0 {
                self.copy_columns(idx, bake.x as u32, w);
                bytes += header::piece_copy_bytes(&self.atlas, w);
            }
        }
        self.buffers[idx].dirty = PieceMask::NONE;

        // Re-point every piece at this buffer's images. One `SetContent` per
        // piece on a rotation, none when the buffer did not change.
        for (i, obj) in self.pieces.iter_mut().enumerate() {
            if obj.content_index != Some(idx) {
                flatland
                    .set_content(&obj.transform_id, &self.buffers[idx].content_ids[i])
                    .context("chrome tile slot set_content")?;
                obj.content_index = Some(idx);
            }
        }
        // The sample region and destination size are properties of the *image*,
        // so a buffer rotation invalidates what we applied to the old one.
        if !self.pieces.is_empty() && self.pending_index != Some(idx) {
            for obj in self.pieces.iter_mut() {
                obj.sample = None;
                obj.dest = None;
            }
            self.geom = None;
        }
        self.pending_index = Some(idx);
        Ok(bytes)
    }

    /// Copy `[x, x + w)` of every row from the CPU pixmap into buffer `idx`.
    /// Damage-scoped by construction: a piece nobody repainted is never copied,
    /// and a piece that narrowed leaves stale pixels outside its own sample
    /// region, where nothing can read them.
    fn copy_columns(&self, idx: usize, x: u32, w: u32) {
        let atlas_row = self.atlas.width() as usize * 4;
        let mapping = &self.buffers[idx].mapping;
        let data = self.pixmap.data();
        let off = x as usize * 4;
        let len = w as usize * 4;
        for row in 0..self.atlas.height as usize {
            let src = row * atlas_row + off;
            let _ = mapping.write_at(row * self.stride_bytes + off, &data[src..src + len]);
        }
        // B14: every row of the atlas was touched (a no-op on x64).
        self.buffers[idx].cleaner.clean(0, (self.stride_bytes * self.atlas.height as usize) as u64);
    }

    /// `SetTranslation` to `(x, y)`; no-op (no Flatland call) if unchanged.
    /// Since C5a the title strip sits at its frame's origin, so this is a
    /// constant after the first layout and a move costs nothing here.
    pub fn set_position(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        if self.pos == (x, y) {
            return Ok(());
        }
        flatland.set_translation(&self.transform_id, &Vec_ { x, y })?;
        self.pos = (x, y);
        Ok(())
    }

    /// `SetOpacity` on the header as a whole; no-op if unchanged. Clamped to
    /// [0, 1]. Focus is a *recolour* since C2 §11, not a dim, so this stays at
    /// 1.0 in normal operation.
    pub fn set_opacity(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        opacity: f32,
    ) -> Result<(), Error> {
        let o = opacity.clamp(0.0, 1.0);
        if self.opacity == o {
            return Ok(());
        }
        flatland.set_opacity(&self.transform_id, o)?;
        self.opacity = o;
        Ok(())
    }

    /// Release fences for the WM's next present (same swap-scoped rotation as the
    /// shared surface, B1). Empty when this tile did not swap buffers since the
    /// last present. Posts [`MessageInternal::ChromeTileBufferReleased`] on signal.
    pub fn take_release_fence(
        &mut self,
        sender: &UnboundedSender<MessageInternal>,
        id: &TileId,
        scope: &fasync::ScopeHandle,
    ) -> Vec<zx::Event> {
        let pending = match self.pending_index.take() {
            Some(p) => p,
            None => return Vec::new(),
        };
        let mut fences = Vec::new();
        if let Some(old) = self.presented_index {
            if old != pending {
                match make_tile_release_fence(id.clone(), old, sender.clone(), scope) {
                    Ok(evt) => fences.push(evt),
                    Err(e) => log::error!("chrome tile {id} release fence for buffer {old}: {e}"),
                }
            }
        }
        self.presented_index = Some(pending);
        fences
    }

    pub fn release_buffer(&mut self, idx: usize) {
        self.ring.release(idx);
    }

    /// Release this tile's Flatland images + transforms (on window dismiss).
    pub fn release_resources(&self, flatland: &ui_comp::FlatlandProxy) {
        for b in &self.buffers {
            for content_id in &b.content_ids {
                let _ = flatland.release_image(content_id);
            }
        }
        for p in &self.pieces {
            let _ = flatland.release_transform(&p.transform_id);
        }
        let _ = flatland.release_transform(&self.transform_id);
    }
}

fn make_tile_release_fence(
    id: TileId,
    free_idx: usize,
    sender: UnboundedSender<MessageInternal>,
    scope: &fasync::ScopeHandle,
) -> Result<zx::Event, Error> {
    let event = zx::Event::create();
    let watch = event.duplicate_handle(zx::Rights::SAME_RIGHTS)?;
    scope.spawn_local(async move {
        let _ = fasync::OnSignals::new(&watch, zx::Signals::EVENT_SIGNALED).await;
        let _ = sender
            .unbounded_send(MessageInternal::ChromeTileBufferReleased { id, index: free_idx });
    });
    Ok(event)
}

/// Where a title of `text_w` pixels starts in a `strip_w`-wide header.
///
/// libcosmic centres its header title on the **whole bar** and then clamps it
/// so it can neither cross the left padding nor collide with the control row
/// (`widget/header_bar.rs`'s layout: `ideal_x`, clamped to `[slot_start,
/// max_x]`). Reproduced here, so a long title slides left out of the buttons'
/// way instead of being centred into them.
///
/// `pad` is the left inset and `reserved` is what the controls occupy at the
/// right, both measured the same way the caller measured them. Since D3a the
/// caller raises `pad` to the left cap's width when that is larger, so an
/// opaque title piece can never overlap a rounded corner (design §4.4).
pub(crate) fn centred_title_x(strip_w: u32, text_w: f32, pad: u32, reserved: u32) -> i32 {
    let ideal = (strip_w as f32 - text_w) / 2.0;
    let left = pad as f32;
    // The rightmost start that still clears the controls; never left of `left`,
    // so a strip too narrow to centre in degenerates to left-aligned rather
    // than to a negative origin.
    let right = (strip_w as f32 - reserved as f32 - text_w).max(left);
    ideal.clamp(left, right).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A short title is centred on the whole bar, not on the space left over
    /// after the controls — that is what makes it look centred to the eye.
    #[test]
    fn title_short_title_is_centred_on_the_whole_strip() {
        // 400 wide, 100 px of text, 16 left pad, 120 reserved on the right.
        assert_eq!(centred_title_x(400, 100.0, 16, 120), 150);
    }

    /// A long one slides left out of the controls' way rather than being
    /// centred into them.
    #[test]
    fn title_long_title_stops_short_of_the_controls() {
        // Centring would put it at (400-260)/2 = 70, which would end at 330 --
        // inside the 120 px the controls reserve (they start at 280).
        assert_eq!(centred_title_x(400, 260.0, 16, 120), 20);
    }

    /// And when there is no room at all it degenerates to the left pad rather
    /// than to a negative origin that would draw off the strip.
    #[test]
    fn title_never_starts_left_of_the_padding() {
        assert_eq!(centred_title_x(400, 500.0, 16, 120), 16);
        assert_eq!(centred_title_x(40, 500.0, 16, 120), 16);
        assert_eq!(centred_title_x(0, 0.0, 16, 120), 16);
    }
}
