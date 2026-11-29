// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Window focus, MRU order, `Mod+Tab` cycling, and Scenic root-focus invariant.

use anyhow::Error;
use log::{error, warn};

use crate::layout::TileId;
use crate::wm::*;

/// A13: a live `Mod+Tab` cycle.
///
/// `ring` is a **snapshot** of the MRU order taken when the session started,
/// rotated so `origin` is index 0. Snapshotting is what makes repeated presses
/// walk deeper instead of ping-ponging: the order cannot change under the
/// user's fingers while they are walking it.
///
/// The state a v1 switcher overlay would render from is exactly this struct;
/// it is kept in one place for that reason (design §1, non-goals).
#[derive(Clone, Debug)]
pub(crate) struct CycleSession {
    /// Where the cycle started, and where Escape goes back to.
    pub(crate) origin: TileId,
    pub(crate) ring: Vec<TileId>,
    pub(crate) ix: usize,
}

impl CamelliaWm {
    /// A13: keep the MRU focus order in step with the model.
    ///
    /// Deliberately **not** a call site per focus verb, for D4 §11.2's reason
    /// verbatim: focus changes from at least eight places (a keyboard walk,
    /// click-to-raise, a close handing focus on, a workspace switch, E0's
    /// `Activate`/`ActivateSelf`, un-minimize, the legacy `Manager.Cycle`), and
    /// C6c's QA is on record for what happens to a verb that gains a step at
    /// only some of its callers. Every focus change ends in a layout or a
    /// chrome redraw, so noticing it here catches all of them -- including ones
    /// written after this task -- and costs one comparison on the pass where
    /// nothing changed, which is nearly every pass.
    ///
    /// While a cycle session is live this does nothing: the preview focus of a
    /// `Mod+Tab` walk must not reorder the ring being walked.
    pub(crate) fn sync_focus_mru(&mut self) {
        if self.focus.cycle.is_some() {
            return;
        }
        if let Some(focused) = self.model.focused().cloned() {
            self.focus.mru.bump(&focused);
        }
    }

    /// A13: is `id` a window `Mod+Tab` may land on right now?
    ///
    /// Live, on the active workspace, not minimized, and not on its way out --
    /// D2 already refuses focus to a closing window in `focus_tile_by_id`, so
    /// including one here would produce a step that visibly does nothing.
    pub(crate) fn is_cycle_candidate(&self, id: &TileId) -> bool {
        self.tiles.contains_key(id)
            && self.model.workspace_of(id) == Some(self.model.active_index())
            && !self.model.is_minimized(id)
            && !self
                .motion
                .transitions
                .get(id)
                .is_some_and(|t| t.kind == crate::render::transitions::TransitionKind::Closing)
    }

    /// A13: focus `id` **and put it on top**.
    ///
    /// Two operations, not one, and the difference is the whole of A13's
    /// second QA defect. `focus_tile_by_id` commits the raise to the *model*
    /// (`Workspace::focus` calls `floating.raise`), but the change it applies
    /// to the screen is `redraw_chrome`, which reconciles chrome, shadows and
    /// rings and **does not restack**: the Flatland child order is rewritten
    /// only by `layout_tiles`. So a keyboard focus change moved the ring onto a
    /// window that stayed buried, and cycling walked through windows the user
    /// could not see.
    ///
    /// Click-to-raise never showed this because it has always written the pair
    /// out inline. It now calls this instead -- one function, both entry
    /// points, which is C6c's rule and A14's `begin_swap_drag_on` again.
    ///
    /// Not folded into `apply_focus_change` (which would give every focus verb
    /// a raise for free) on purpose: that seam has 18 call sites, several of
    /// them inside transition sequences where D2/D2c/D2d each paid a bug for
    /// the exact position of a layout pass relative to a present. A raise is
    /// also only meaningful for floating windows, and the tiled walk that uses
    /// that seam has no z to change.
    pub(crate) fn focus_and_raise(&mut self, id: &TileId) -> Result<(), Error> {
        // E1: a press on a shell surface reaches the surface, but must not
        // restack anything and must not move keyboard focus. A shell surface is
        // not in the window model, and A7's whole guarantee is that raising
        // cannot lift anything across a band.
        if self.is_shell_surface(id) {
            return Ok(());
        }
        // A8 phase 3: and a press on a popup, for the same reason and one
        // more. **A popup never takes focus** -- so routing one here made
        // `apply_focus_change` dismiss every chain not rooted at the popup,
        // and since a popup's root is its *parent window*, the press that
        // landed inside a menu dismissed that menu. The press must still
        // reach the client, which it does: dismissal and routing are separate
        // steps, and only the raise is refused.
        if self.popups.surfaces.contains_key(id) {
            return Ok(());
        }
        // E6: activating a window takes the keyboard back from an on-demand
        // surface (a press, `Mod+Tab`, `ActivateSelf`, the dock).
        self.set_shell_keyboard(None);
        self.focus_tile_by_id(id);
        self.layout_tiles()
    }

    /// A13: one step of the `Mod+Tab` cycle, starting a session if none is
    /// running.
    ///
    /// The preview is **real** focus (`focus_tile_by_id`), so it raises (A7),
    /// crossfades (D4) and reaches the application (E0 `WatchFocused`). With no
    /// switcher overlay in v1 that is the only feedback the gesture has, and it
    /// is the right one.
    pub(crate) fn focus_cycle(&mut self, forward: bool) -> Result<(), Error> {
        use crate::layout::mru;
        if let Some(session) = self.focus.cycle.as_mut() {
            session.ix = mru::step(session.ring.len(), session.ix, forward);
            let Some(target) = session.ring.get(session.ix).cloned() else {
                self.focus.cycle = None;
                return Ok(());
            };
            return self.focus_and_raise(&target);
        }

        let origin = self.model.focused().cloned();
        let ring = {
            // `is_cycle_candidate` borrows `self`, so the ring is built before
            // anything mutable is taken out. S3.3: a dialog is reached through
            // its window (focusing the window focuses the dialog), so it is
            // not a stop of its own.
            let this = &*self;
            self.focus.mru.ring(
                |id| this.is_cycle_candidate(id) && this.model.transient_parent(id).is_none(),
                origin.as_ref(),
            )
        };
        if ring.len() < 2 {
            // Nothing to cycle to. No session, so the MRU order stays live.
            return Ok(());
        }
        let origin = origin.unwrap_or_else(|| ring[0].clone());
        let ix = mru::step(ring.len(), 0, forward);
        let target = ring[ix].clone();
        self.focus.cycle = Some(CycleSession { origin, ring, ix });
        self.focus_and_raise(&target)
    }

    /// A13: end a running cycle, if any.
    ///
    /// `commit` bumps whatever is focused now to the front of the MRU order;
    /// `!commit` is Escape, which puts focus back where the cycle started. The
    /// origin needs no bump -- it was already at the front, which is what made
    /// it the origin.
    pub(crate) fn end_cycle(&mut self, commit: bool) {
        let Some(session) = self.focus.cycle.take() else { return };
        if commit {
            if let Some(focused) = self.model.focused().cloned() {
                self.focus.mru.bump(&focused);
            }
        } else if self.is_cycle_candidate(&session.origin) {
            // Escape must put the window *back on top* too: every preview step
            // raised, so the origin is now buried under the ones walked past.
            if let Err(e) = self.focus_and_raise(&session.origin) {
                error!("A13: restoring focus to {} after Escape failed: {e}", session.origin);
            }
        }
    }

    /// Keep (or take back) Scenic focus on the WM's own root view.
    ///
    /// A15 (2026-09-13): this is the **only** focus request the WM makes. It
    /// used to hand Scenic focus to the focused child on every focus change
    /// and let the focus-chain listener yank it back; that hand-off carried
    /// no information (E0's `WatchFocused` is what tells a client it is
    /// focused, and G4 means no child can acquire Scenic focus by being
    /// clicked) and cost a keyboard-dead round trip per focus change.
    pub(crate) fn request_scenic_focus_to_wm(&self) {
        if let Ok(dup) = fuchsia_scenic::duplicate_view_ref(&self.wm_view_ref) {
            let result = self.view_focuser.request_focus(dup);
            crate::scope::jobs().spawn_local(async move {
                if let Err(e) = result.await {
                    warn!("request_focus back to WM root failed: {e:?}");
                }
            });
        }
    }

    pub(crate) fn focus_tile_by_id(&mut self, id: &TileId) {
        // D2: a window on its way out is not a focus target. It is still in the
        // model (its animation needs a layout rect), so a focus walk or a
        // click-to-raise could otherwise land on it and hand the user a window
        // that is fading away. Dismiss already moved focus to a survivor.
        if self
            .motion
            .transitions
            .get(id)
            .is_some_and(|t| t.kind == crate::render::transitions::TransitionKind::Closing)
        {
            return;
        }
        // E0: focusing a window answers whatever it was asking attention for.
        // Done before the early return so a window that is already focused
        // still clears (it can be marked while focus sits elsewhere and then
        // regain focus by another route).
        self.focus.attention.remove(id);
        if self.model.focused() == Some(id) {
            return;
        }
        self.model.focus(id.clone());
        self.apply_focus_change(id);
    }

    /// Everything a focus change owes the rest of the system, once the model
    /// already reflects it: Scenic focus, and a redraw so the C5 accent ring
    /// and the B5 focus dim follow.
    ///
    /// Split out from [`Self::focus_tile_by_id`] because that function's
    /// early-out ("already focused, nothing to do") is only correct for callers
    /// that have *not* already committed the change. `walk_focus` had, so it
    /// tripped the early-out and left the ring behind on the old window.
    pub(crate) fn apply_focus_change(&mut self, id: &TileId) {
        // A8 phase 3: a popup never takes focus, so a focus change always
        // means something else was clicked or walked to. Every chain that does
        // not hang off the newly focused window goes. Checked here rather than
        // per call site because focus changes from at least eight places --
        // D4's `sync_focus_levels` lesson, applied to a different property.
        if self.has_popups() {
            let doomed: Vec<TileId> = self
                .popups
                .tree
                .ids()
                .filter(|p| self.popups.tree.root_of(p).as_ref() != Some(id))
                .cloned()
                .collect();
            if let Err(e) =
                self.dismiss_popups(&doomed, crate::popup::DismissCause::ParentUnfocused)
            {
                warn!("A8: dismissing popups on a focus change failed: {e}");
            }
        }
        self.focus.attention.remove(id);
        // A12: a pending dead key never crosses a window.
        self.kbd.compose.clear();
        // A15: deliberately **no** Scenic focus hand-off to the child. The
        // client learns it is focused through E0's `WatchFocused`
        // (`publish_focus`), and `input3` notifies only the focused leaf, so
        // handing Scenic focus to a child made the keyboard interposer dead
        // until the focus-chain listener pulled it back -- one round trip per
        // focus change, in which a `RELEASED` could be lost (C6a section 14).
        // The WM holds Scenic focus permanently; the listener stays as the
        // safety net for a system view that takes it.
        if let Err(e) = self.redraw_chrome() {
            error!("redraw_chrome after focusing {id} failed: {e}");
        }
    }

    pub(crate) fn focus_position(&mut self, position: usize) {
        let ids: Vec<TileId> = self.model.leaves().into_iter().map(|(id, _)| id).collect();
        let id = match ids.get(position) {
            Some(id) => id.clone(),
            None => return,
        };
        self.focus_tile_by_id(&id);
    }
}
