// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! C5a — the per-window frame transform.
//!
//! One Flatland transform per window, carrying the window's **position**, with
//! every one of its surfaces as a child in local coordinates:
//!
//! ```text
//! frame_transform            SetTranslation (move), SetScale / SetOpacity (D1)
//!   ├─ shadow root   (C3)    local (-margin, -margin + shadow_offset_y)
//!   ├─ viewport      (body)  local (floating_border or 0, title_bar_height)
//!   ├─ title tile    (B3)    local (0, 0)
//!   └─ ring root     (C5)    local (0, 0)
//! ```
//!
//! Two things fall out of that, and they are the whole reason it exists:
//!
//! - **A move is one `SetTranslation`.** Every child offset is a constant that
//!   depends only on the window's mode and the theme — not on its position and
//!   not on its size — so after the first layout nothing but the frame moves.
//! - **D1 gets one animation target per window.** Translating, scaling or
//!   fading the frame does it to the whole window (shadow, body, title, ring)
//!   at once, which is what D2's open/close and D4's focus fade need.
//!
//! The transform has no content of its own, so it needs no hit region: the
//! only default Flatland installs is an infinite one on the *root* transform
//! (`flatland.cc:512-513`). Design:
//! [documentation/c5a_window_frame_transform.md](../../../documentation/c5a_window_frame_transform.md).

use anyhow::{Context, Error};
use fidl_fuchsia_math::{Vec_, VecF};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_scenic::flatland::IdGenerator;

/// Where a parked window's frame is sent. Far enough off-screen that no
/// surface hanging off it — including C3's shadow, which extends outward —
/// can reach the display.
pub const PARKED_POSITION: (i32, i32) = (-9999, -9999);

/// One window's frame transform, plus the state last applied to it.
pub(crate) struct WindowFrame {
    /// Child of `viewports_transform`; parent of every one of this window's
    /// surfaces.
    pub transform_id: ui_comp::TransformId,
    // Cached applied state, so every setter is a no-op (issues no Flatland op)
    // when unchanged — the B5 pattern the per-surface setters already follow.
    pos: (i32, i32),
    scale: (f32, f32),
    opacity: f32,
    /// D2: the animation's contribution to the translation, kept apart from
    /// the layout position so the two authorities cannot clobber each other.
    ///
    /// `layout_tiles` writes `pos` on every pass; a transition writes this.
    /// The Flatland translation is their sum, so a layout landing mid-tween
    /// no longer snaps the window back, and a tween does not fight layout for
    /// the window's real place. See d2_d4_window_transitions.md §8.1.
    anim_offset: (f32, f32),
    /// A14: the **drag's** contribution, kept apart from both of the above for
    /// the same reason they are kept apart from each other.
    ///
    /// A tiled window has no floating rect to move, so a swap drag moves the
    /// frame and leaves the model alone entirely — no layout, no client resize.
    /// `layout_tiles` writes `pos`, a transition writes `anim_offset`, and the
    /// grab writes this; the Flatland translation is the sum of all three, so
    /// none of them has to know about the others. At release the drag hands
    /// over to a transition by zeroing this and setting `anim_offset` to the
    /// same value in the same frame, which is why the window does not move on
    /// the frame the drag ends (a14 §2.6).
    drag_offset: (f32, f32),
    /// B12a: whether this frame is currently a child of `viewports_transform`.
    ///
    /// Cached for the same reason every other field here is -- so the setter is
    /// a no-op when unchanged -- but unlike the others it is **load bearing for
    /// a protocol invariant**, not just for a Flatland call count.
    /// `RemoveChild` naming a child that is not attached is answered by Scenic
    /// closing the entire session (D5 §9.1 paid for that once already), so a
    /// detach must know whether there is an edge to cut.
    attached: bool,
}

impl WindowFrame {
    /// Create the transform. Synchronous and allocation-free: it carries no
    /// content, only children.
    pub fn new(flatland: &ui_comp::FlatlandProxy, id_gen: &mut IdGenerator) -> Result<Self, Error> {
        let transform_id = id_gen.next_transform_id();
        flatland.create_transform(&transform_id).context("frame create_transform")?;
        Ok(Self {
            transform_id,
            // Sentinels, so the first real call always issues its op.
            pos: (i32::MIN, i32::MIN),
            scale: (f32::NAN, f32::NAN),
            opacity: f32::NAN,
            anim_offset: (0.0, 0.0),
            drag_offset: (0.0, 0.0),
            attached: false,
        })
    }

    /// Move the window. **This is the one call a move costs** — every child
    /// sits at a constant local offset.
    pub fn set_position(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        if self.pos == (x, y) {
            return Ok(());
        }
        self.pos = (x, y);
        self.apply_translation(flatland)
    }

    /// D2: set the animation's offset from the layout position.
    ///
    /// Separate from [`Self::set_position`] on purpose — see the field's
    /// comment. A transition that ends at zero leaves the window exactly where
    /// layout put it, with no reconciliation step.
    pub fn set_anim_offset(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        dx: f32,
        dy: f32,
    ) -> Result<(), Error> {
        let next = (if dx.is_nan() { 0.0 } else { dx }, if dy.is_nan() { 0.0 } else { dy });
        if self.anim_offset == next {
            return Ok(());
        }
        self.anim_offset = next;
        self.apply_translation(flatland)
    }

    /// The live animation offset.
    pub fn anim_offset(&self) -> (f32, f32) {
        self.anim_offset
    }

    /// A14: displace the window by a live drag, without touching the model.
    pub fn set_drag_offset(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        dx: f32,
        dy: f32,
    ) -> Result<(), Error> {
        let next = (if dx.is_nan() { 0.0 } else { dx }, if dy.is_nan() { 0.0 } else { dy });
        if self.drag_offset == next {
            return Ok(());
        }
        self.drag_offset = next;
        self.apply_translation(flatland)
    }

    /// The live drag offset.
    pub fn drag_offset(&self) -> (f32, f32) {
        self.drag_offset
    }

    /// Push `layout position + animation offset` to Flatland.
    ///
    /// Rounded, because Flatland's translation is integral; the fractional
    /// part lives in `anim_offset` so a slow tween still moves smoothly rather
    /// than quantising its own accumulator.
    fn apply_translation(&mut self, flatland: &ui_comp::FlatlandProxy) -> Result<(), Error> {
        let (bx, by) = self.position();
        let x = bx + (self.anim_offset.0 + self.drag_offset.0).round() as i32;
        let y = by + (self.anim_offset.1 + self.drag_offset.1).round() as i32;
        flatland
            .set_translation(&self.transform_id, &Vec_ { x, y })
            .context("frame SetTranslation")?;
        Ok(())
    }

    /// Park the window off-screen (A6 minimize, A9 workspace switch).
    /// Resources are kept, so the app keeps running and reappears instantly.
    ///
    /// B12a: this is no longer what *hides* a parked window -- [`Self::detach`]
    /// is -- but it is kept, and cheaply: it is the belt for any path that
    /// re-attaches a frame without laying it out first, which lands it
    /// off-screen rather than at the origin.
    pub fn park(&mut self, flatland: &ui_comp::FlatlandProxy) -> Result<(), Error> {
        self.set_position(flatland, PARKED_POSITION.0, PARKED_POSITION.1)
    }

    /// B12a: make this window a child of `parent`, if it is not one already.
    ///
    /// Idempotent, which is what lets the caller state the *intent* ("this
    /// window is on screen this frame") rather than track the edge itself.
    pub fn attach(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        parent: &ui_comp::TransformId,
    ) -> Result<(), Error> {
        if self.attached {
            return Ok(());
        }
        flatland.add_child(parent, &self.transform_id).context("frame add_child")?;
        self.attached = true;
        Ok(())
    }

    /// B12a: cut this window's edge to `parent`, which removes its whole
    /// subtree from Scenic's global topology -- and so flips its client's
    /// `ParentViewportStatus` to `DISCONNECTED_FROM_DISPLAY`
    /// (`link_system.cc:216-229`). Nothing is released: the viewport, the
    /// client's channel, its `ViewRef` and its keyboard registration all
    /// survive, so re-attaching is instant.
    pub fn detach(&mut self, flatland: &ui_comp::FlatlandProxy, parent: &ui_comp::TransformId) {
        if !self.attached {
            return;
        }
        let _ = flatland.remove_child(parent, &self.transform_id);
        self.attached = false;
    }

    /// Whether the frame currently has an edge to `viewports_transform`.
    pub fn is_attached(&self) -> bool {
        self.attached
    }

    /// The applied translation. `(0, 0)` before the first `set_position`, so
    /// D1 can animate one axis a frame has never touched without reading the
    /// `i32::MIN` cache sentinel.
    pub fn position(&self) -> (i32, i32) {
        if self.pos.0 == i32::MIN { (0, 0) } else { self.pos }
    }

    /// The applied opacity back on the **perceptual** scale D1 animates in
    /// (C0 decision 4), defaulting to fully opaque before the first
    /// `set_opacity`. Used to continue an interrupted fade from its live value.
    pub fn perceptual_opacity(&self) -> f32 {
        if self.opacity.is_nan() {
            1.0
        } else {
            crate::render::color::linear_to_perceptual_alpha(self.opacity)
        }
    }

    /// The applied scale, defaulting to identity before the first `set_scale`.
    pub fn scale(&self) -> (f32, f32) {
        if self.scale.0.is_nan() { (1.0, 1.0) } else { self.scale }
    }

    /// `SetScale` on the whole window (D1/D2 open/close). No-op if unchanged.
    pub fn set_scale(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        sx: f32,
        sy: f32,
    ) -> Result<(), Error> {
        if self.scale == (sx, sy) {
            return Ok(());
        }
        flatland.set_scale(&self.transform_id, &VecF { x: sx, y: sy }).context("frame SetScale")?;
        self.scale = (sx, sy);
        Ok(())
    }

    /// `SetOpacity` on the whole window. Clamped to `[0, 1]`, because anything
    /// outside it is a Flatland error that would take the session's channel
    /// down.
    pub fn set_opacity(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        opacity: f32,
    ) -> Result<(), Error> {
        let o = if opacity.is_nan() { 0.0 } else { opacity.clamp(0.0, 1.0) };
        if self.opacity == o {
            return Ok(());
        }
        flatland.set_opacity(&self.transform_id, o).context("frame SetOpacity")?;
        self.opacity = o;
        Ok(())
    }

    /// Release the transform (on window dismiss). The caller detaches it from
    /// `viewports_transform` and releases each child's own resources first —
    /// releasing a parent does not release its children.
    pub fn release_resources(&self, flatland: &ui_comp::FlatlandProxy) {
        let _ = flatland.release_transform(&self.transform_id);
    }
}
