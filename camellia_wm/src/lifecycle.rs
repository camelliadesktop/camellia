// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A window's lifecycle: a view arriving (`create_child_tile`, and A8's
//! `create_toplevel`), entering the model at its saved or cascaded rect,
//! being watched, and leaving (`dismiss_tile_by_id`, `close_tile_now`,
//! `remove_tile`). Moved out of `wm.rs` unchanged (A21 step 3).

use anyhow::{Context, Error};
use fidl_camellia_window as fwin;
use fidl_fuchsia_element as element;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_async as fasync;
use fuchsia_scenic::flatland::ViewCreationTokenPair;
use futures::channel::mpsc::UnboundedSender;

use log::{error, info, warn};
use rand::distr::{Alphanumeric, SampleString};
use rand::rng;

use crate::layout::{Rect, TileId};
use crate::wm::*;

impl CamelliaWm {
    /// Create the Flatland side of one child window: its viewport, transform,
    /// and B3 title-bar chrome tile, plus the `ChildViewWatcher` pump that
    /// resolves its `ViewRef` and notices its death. The window is parked
    /// off-screen until a layout places it.
    ///
    /// Shared by both ways a window comes into being: `PresentView` (an
    /// element the session launched, which supplies the viewport token) and
    /// E0's `CreateToplevel` (an application asking for a second window, for
    /// which the WM mints the token pair itself). Keeping one path means a
    /// cooperatively-spawned toplevel is a first-class window — same chrome,
    /// same lifecycle, same stacking — rather than a parallel implementation
    /// that drifts.
    pub(crate) async fn create_child_tile(
        &mut self,
        viewport_creation_token: ui_views::ViewportCreationToken,
        component_url: Option<String>,
        app_id: Option<String>,
        title: Option<String>,
        decorations: crate::render::decorations::DecorationMode,
        view_controller: Option<element::ViewControllerControlHandle>,
    ) -> Result<TileId, Error> {
        let (tile_watcher, tile_watcher_request) =
            fidl::endpoints::create_proxy::<ui_comp::ChildViewWatcherMarker>();
        let viewport_content_id = self.id_generator.next_content_id();
        let initial_size = fidl_fuchsia_math::SizeU { width: 640, height: 480 };
        let viewport_properties =
            ui_comp::ViewportProperties { logical_size: Some(initial_size), ..Default::default() };
        self.flatland
            .create_viewport(
                &viewport_content_id,
                viewport_creation_token,
                &viewport_properties,
                tile_watcher_request,
            )
            .context("create_viewport")?;

        // C5a: this window's frame transform, created before anything that
        // hangs off it. It is the only child `viewports_transform` gets; the
        // body, title, shadow and ring are all its children in local
        // coordinates.
        let mut frame = crate::frame::WindowFrame::new(&self.flatland, &mut self.id_generator)?;
        frame
            .attach(&self.flatland, &self.viewports_transform_id)
            .context("add frame to viewports_transform")?;
        // Parked until the first layout places it, so a window never flashes
        // at the origin before its geometry is known.
        frame.park(&self.flatland)?;
        let frame_transform_id = frame.transform_id;

        let viewport_transform_id = self.id_generator.next_transform_id();
        self.flatland.create_transform(&viewport_transform_id).context("create_transform")?;
        self.flatland
            .set_content(&viewport_transform_id, &viewport_content_id)
            .context("set_content")?;
        // Attached below, once every surface exists: the frame's child order
        // *is* the within-window z-order, so it is established in one place
        // rather than falling out of creation order.

        let mut view_name = Alphanumeric.sample_string(&mut rng(), 16);
        view_name.make_ascii_lowercase();
        let new_tile_id = TileId(view_name);

        let scope = crate::scope::new_window(&new_tile_id.0);
        let tile_scope = scope.to_handle();
        let new_tile = ChildView {
            viewport_transform_id,
            viewport_content_id,
            view_ref: None,
            view_controller,
            component_url,
            app_id,
            element: None,
            title,
            decorations,
            client_title: None,
            scope,
        };
        self.tiles.insert(new_tile_id.clone(), new_tile);
        self.visuals.frames.insert(new_tile_id.clone(), frame);

        // B3: create this window's title-bar chrome tile (its own
        // Flatland transform + image). Allocated once here (async) at
        // `display_width × title_bar_height` and never reallocated; sized
        // to the display width so a resize just repaints the strip.
        let display_w = self.layout_info.logical_size.map(|s| s.width).unwrap_or(1920).max(1);
        let title_h = self.chrome.title_bar_height.max(1);
        // C6: a client-decorated window draws its own headerbar, so it gets no
        // tile — and, when the launcher declared it, never pays the ~645 KB
        // allocation in the first place.
        if decorations.has_title_tile() {
            match crate::chrome_tile::ChromeTile::new(
                &self.flatland,
                &self.allocator,
                &mut self.id_generator,
                display_w,
                title_h,
                self.chrome.metrics(),
            )
            .await
            {
                Ok(tile) => {
                    self.visuals.chrome_tiles.insert(new_tile_id.clone(), tile);
                }
                Err(e) => error!("failed to create chrome tile for {new_tile_id}: {e}"),
            }
        }

        // C3: this window's drop shadow -- one root transform plus eight
        // slices over the shared, already-blurred texture. Synchronous: the
        // buffer exists, so this is pure Flatland object creation. Attached
        // here in insertion order and put in its proper place (immediately
        // before its own viewport) by the next `layout_tiles` reorder.
        if let Some(texture) = self.visuals.shadow_texture.as_ref() {
            match crate::shadow_tile::WindowShadow::new(
                &self.flatland,
                &mut self.id_generator,
                texture,
            ) {
                Ok(shadow) => {
                    self.visuals.shadows.insert(new_tile_id.clone(), shadow);
                }
                Err(e) => error!("failed to create shadow for {new_tile_id}: {e}"),
            }
        }

        // C5: this window's accent ring -- one root plus two co-located slice
        // sets over the shared four-band texture. Synchronous, like the shadow.
        // Attached here in insertion order; `layout_tiles` puts it in its
        // proper place (immediately after its own title tile) on the next
        // reorder.
        if let Some(texture) = self.visuals.ring_texture.as_ref() {
            match crate::ring_tile::WindowRing::new(&self.flatland, &mut self.id_generator, texture)
            {
                Ok(ring) => {
                    self.visuals.rings.insert(new_tile_id.clone(), ring);
                }
                Err(e) => error!("failed to create ring for {new_tile_id}: {e}"),
            }
        }

        // C8: this window's hover chips -- only where the WM draws the header,
        // since a client-decorated window lights its own controls.
        if decorations.has_title_tile() {
            if let Some(texture) = self.visuals.chip_texture.as_ref() {
                match crate::chip_tile::WindowChips::new(
                    &self.flatland,
                    &mut self.id_generator,
                    texture,
                ) {
                    Ok(chips) => {
                        self.visuals.chips.insert(new_tile_id.clone(), chips);
                    }
                    Err(e) => error!("failed to create hover chips for {new_tile_id}: {e}"),
                }
            }
        }

        // C5a: **the frame's child order is the within-window z-order**, and
        // Flatland draws children in attachment order. Before the frame
        // existed, `layout_tiles`'s interleave re-attached every surface in the
        // right order on every pass, so creation order never mattered; now it
        // is established exactly once, here. Getting it wrong is silent and
        // subtle -- the first version of this attached in creation order, which
        // put the drop shadow *above* the titlebar and darkened its top ten
        // rows.
        self.attach_window_surfaces(&new_tile_id, &frame_transform_id);

        Self::watch_tile(
            new_tile_id.clone(),
            tile_watcher,
            self.internal_sender.clone(),
            &tile_scope,
        );
        Ok(new_tile_id)
    }

    /// `WindowSelf.CreateToplevel` — the cooperative multi-window spawn
    /// (A8 option 1 / W4). The WM owns the window: it mints the token pair,
    /// keeps the viewport half, and hands the caller the view half to bind
    /// its new view to.
    pub(crate) async fn create_toplevel(
        &mut self,
        parent_koid: u64,
        annotations: Vec<element::Annotation>,
    ) -> Result<(ui_views::ViewCreationToken, u64), fwin::CreateToplevelError> {
        let parent = match self.tile_for_koid(parent_koid) {
            Some(id) => id,
            None => {
                warn!("CreateToplevel from unknown view_ref_koid {parent_koid}");
                return Err(fwin::CreateToplevelError::NotAWindow);
            }
        };
        // A8 phase 2a: charge the **application**, not the immediate parent.
        //
        // This was keyed on `parent_koid`, which is not a quota at all: a
        // window spawns 16 children, each child is itself a live window with
        // its own koid and its own fresh count of zero, so the reachable total
        // is unbounded. Resolving the chain's root first makes the limit mean
        // what its name and its FIDL both say.
        let owner = self.toplevel_root(parent_koid);
        let count = self.lifecycle.toplevel_counts.entry(owner).or_insert(0);
        if *count >= MAX_TOPLEVELS_PER_APP {
            warn!(
                "CreateToplevel from {parent} refused: application {owner} is at the \
                 {MAX_TOPLEVELS_PER_APP} limit"
            );
            return Err(fwin::CreateToplevelError::LimitExceeded);
        }
        *count += 1;

        let ViewCreationTokenPair { view_creation_token, viewport_creation_token } =
            match ViewCreationTokenPair::new() {
                Ok(pair) => pair,
                Err(e) => {
                    error!("CreateToplevel: failed to mint a view token pair: {e:?}");
                    *self.lifecycle.toplevel_counts.entry(owner).or_insert(1) -= 1;
                    return Err(fwin::CreateToplevelError::NotAWindow);
                }
            };

        // The child inherits the parent's component URL and app id, so it
        // shows up under the same application in a dock or task list.
        let component_url = self.tiles.get(&parent).and_then(|t| t.component_url.clone());
        let app_id = self.tiles.get(&parent).and_then(|t| t.app_id.clone());
        let element = self.tiles.get(&parent).and_then(|t| t.element.clone());

        // A8 phase 2a: honour the annotations this method's own FIDL documents.
        // Before this it read `window_state` and dropped title, preferred size
        // and decorations, so a spawned window came up untitled and
        // server-decorated at the default size however it was asked for.
        use crate::layout::annotations as annos;
        let initial_state = annos::initial_state(&annotations);
        let title = annos::text(&annotations, "camellia", "title").and_then(sanitize_client_title);
        let decorations = annos::decorations(&annotations).unwrap_or_default();
        // G1: asked in the client's logical units, as `RegisterPreferredGeometry`
        // is; the window is that many device pixels at the desktop's scale.
        let preferred = annos::preferred_size(&annotations)
            .map(|(w, h)| (self.ui_scale.px(w), self.ui_scale.px(h)));

        let tile_id = match self
            .create_child_tile(
                viewport_creation_token,
                component_url,
                app_id,
                title,
                decorations,
                None,
            )
            .await
        {
            Ok(id) => id,
            Err(e) => {
                error!("CreateToplevel: failed to create the child tile: {e:?}");
                *self.lifecycle.toplevel_counts.entry(owner).or_insert(1) -= 1;
                return Err(fwin::CreateToplevelError::NotAWindow);
            }
        };
        if let Some(state) = initial_state {
            self.lifecycle.pending_initial_state.insert(tile_id.clone(), state);
        }
        if let Some(tile) = self.tiles.get_mut(&tile_id) {
            tile.element = element;
        }
        self.lifecycle.toplevel_owner.insert(tile_id.clone(), parent_koid);

        // Read the anchor **before** inserting.
        //
        // `Workspace::insert` sets `focused = Some(new_id)` (workspace.rs), so
        // reading focus afterwards returns the window being created, the
        // `*f != tile_id` guard below rejects it, and the fallback quietly
        // anchors on the caller's identity window -- which is the main one.
        // That is why the second attempt at this still cascaded everything off
        // the main window even though the focus rule was correct.
        //
        // The general shape, and the third time this codebase has paid for it
        // (D2 §10.2, C5's focus-flip): **a mutator that also changes state a
        // later read depends on must not run between the two.**
        let anchor = {
            let focused = self.model.focused().cloned();
            focused
                .filter(|f| {
                    self.tiles
                        .get(f)
                        .and_then(|t| t.view_ref.as_ref())
                        .and_then(|vr| vr.reference.as_handle_ref().koid().ok())
                        .is_some_and(|k| self.toplevel_root(k.raw_koid()) == owner)
                })
                .unwrap_or_else(|| parent.clone())
        };

        // **Insert into the model now**, then size and place.
        //
        // Not doing this was one bug with three faces, all found on the first
        // multi-window FEMU pass. An ordinary window is inserted by the
        // `ReceivedClientViewRef` path, which waits 100 ms for a preferred
        // geometry and otherwise falls back to `MaybeInsertDefaultTile`; a
        // *spawned* window already knows its geometry here, so waiting bought
        // nothing and cost three things: the placement below was a no-op on a
        // tile the model did not contain, so the window landed on A2's global
        // cascade instead of beside its parent; and for those 100 ms the tile
        // had a live view but no `Placement`, which B12a's parking sweep reads
        // as *hidden* -- so a brand-new window was detached from the scene
        // graph the instant it appeared, which then made G4's injector
        // registration fail (`|config.target| must be a descendant of
        // |config.context|`) because the target really was not in the scene.
        //
        // The general rule, which is D2 section 10.1's in another costume:
        // **a window that is on screen must be in `placements` before anything
        // that walks the scene graph runs.**
        self.insert_tile_to_model(&tile_id);

        // The origin cascades off **the window the user was in**, not off A2's
        // global counter and not off whichever window happens to identify the
        // application.
        //
        // `parent_koid` is the caller's *identity* -- the FIDL says "a live
        // window already owned by the caller", and the runtime has only one
        // koid to hand because `create_window` is called by iced with no idea
        // which window's button was pressed. Using it for placement put every
        // new window beside the main one however deep you were in the stack.
        // The window manager knows better than the client here: the window the
        // user just clicked a button in is the **focused** one, so prefer that
        // whenever it belongs to the same application, and fall back to the
        // stated parent otherwise.
        let root = self.root_rect();
        let anchor_rect = self
            .motion
            .laid_out_rects
            .get(&anchor)
            .copied()
            .or_else(|| self.model.floating_rect(&anchor));
        if let Some(anchor_rect) = anchor_rect {
            let (w, h) = preferred.unwrap_or((anchor_rect.w, anchor_rect.h));
            // ...then walk until the new window stops *completely hiding* an
            // existing one. Overlap is normal and a cascade is made of it; a
            // window with no visible pixel is one the user cannot click and
            // reads as never having opened. A2's cascade never met this because
            // it placed every window at the same default size, so a fixed
            // offset always left an edge showing; a spawned window carries its
            // caller's requested size and is routinely *larger* than the window
            // it cascades from.
            let occupied: Vec<Rect> = self.model.leaves().into_iter().map(|(_, r)| r).collect();
            let (x, y) = crate::layout::floating::cascade_origin(
                anchor_rect,
                (w, h),
                &occupied,
                root,
                crate::layout::workspace::CASCADE_STEP,
            );
            let placed = crate::layout::floating::clamp_rect(Rect { x, y, w, h }, root);
            self.model.set_floating_rect(&tile_id, placed);
        } else if let Some((w, h)) = preferred {
            self.model.set_floating_size(&tile_id, w, h);
        }
        // A layout failure here is a Flatland problem, not a reason to refuse
        // a window the client is already committed to; log and carry on -- the
        // next layout pass picks it up.
        if let Err(e) = self.layout_tiles() {
            error!("CreateToplevel: layout after insert failed: {e:?}");
        }

        let window_id = self.lifecycle.window_ids.id_for(&tile_id);
        info!("CreateToplevel: {parent} spawned window {window_id} ({tile_id})");
        self.queue_present();
        Ok((view_creation_token, window_id))
    }

    /// `WindowSelf.CreateTransient` (S3.3): a modal dialog for the window
    /// whose `ViewRef` the caller holds (s3_file_chooser.md §4.5).
    ///
    /// The window is A8's spawned toplevel in every respect but four: its
    /// parent is named by possession of its `ViewRef`, not by the caller's own
    /// window; it is not charged to the caller (who may own no window at all,
    /// and is bounded by one dialog per window instead); it carries the
    /// **parent's** app identity, so it is the parent app's dialog to a dock
    /// or switcher; and the model links it to the parent, which is what makes
    /// it modal, keeps it above the parent and moves it with the parent.
    pub(crate) async fn create_transient(
        &mut self,
        parent: ui_views::ViewRef,
        annotations: Vec<element::Annotation>,
    ) -> Result<(ui_views::ViewCreationToken, u64, Option<String>), fwin::CreateTransientError>
    {
        let parent_koid = parent.reference.as_handle_ref().koid().map(|k| k.raw_koid());
        // Only the koid is needed: holding the handle was the proof.
        drop(parent);
        let Some(parent_id) = parent_koid.ok().and_then(|k| self.tile_for_koid(k)) else {
            warn!("S3.3: CreateTransient for a ViewRef that is not a live window");
            return Err(fwin::CreateTransientError::NotAWindow);
        };
        if self.is_shell_surface(&parent_id)
            || self.popups.surfaces.contains_key(&parent_id)
            || !self.model.contains(&parent_id)
        {
            warn!("S3.3: CreateTransient for {parent_id}, which is not a window");
            return Err(fwin::CreateTransientError::NotAWindow);
        }
        // The dialog is inserted into the active workspace, which is where a
        // parent the user just asked something of is.
        if self.model.workspace_of(&parent_id) != Some(self.model.active_index()) {
            warn!("S3.3: CreateTransient for {parent_id}, which is not on the active workspace");
            return Err(fwin::CreateTransientError::NotAWindow);
        }
        if self.model.transient_child(&parent_id).is_some() {
            info!("S3.3: CreateTransient for {parent_id}, which already has a dialog");
            return Err(fwin::CreateTransientError::Busy);
        }
        if self.model.transient_group(&parent_id).len() >= MAX_TRANSIENT_DEPTH {
            warn!("S3.3: CreateTransient for {parent_id}: {MAX_TRANSIENT_DEPTH} dialogs deep");
            return Err(fwin::CreateTransientError::Busy);
        }

        let ViewCreationTokenPair { view_creation_token, viewport_creation_token } =
            ViewCreationTokenPair::new().map_err(|e| {
                error!("S3.3: CreateTransient: failed to mint a view token pair: {e:?}");
                fwin::CreateTransientError::NotAWindow
            })?;
        // The parent's identity, not the caller's: a file dialog is the
        // asking app's dialog, whoever draws it.
        let component_url = self.tiles.get(&parent_id).and_then(|t| t.component_url.clone());
        let app_id = self.tiles.get(&parent_id).and_then(|t| t.app_id.clone());
        let element = self.tiles.get(&parent_id).and_then(|t| t.element.clone());
        use crate::layout::annotations as annos;
        let title = annos::text(&annotations, "camellia", "title").and_then(sanitize_client_title);
        let decorations = annos::decorations(&annotations).unwrap_or_default();
        // G1: asked in the client's logical units, as `RegisterPreferredGeometry`
        // is; the window is that many device pixels at the desktop's scale.
        let preferred = annos::preferred_size(&annotations)
            .map(|(w, h)| (self.ui_scale.px(w), self.ui_scale.px(h)));

        // S3.5: what the dialog's maker is told of the app: the name it was
        // launched under (its root window's launch title, not whatever the
        // window has set since), else its app id.
        let app_name = self
            .application_root(&parent_id)
            .and_then(|root| self.tile_for_koid(root))
            .and_then(|root| self.tiles.get(&root))
            .and_then(|t| t.title.clone())
            .or_else(|| app_id.clone());
        let tile_id = self
            .create_child_tile(
                viewport_creation_token,
                component_url,
                app_id,
                title,
                decorations,
                None,
            )
            .await
            .map_err(|e| {
                error!("S3.3: CreateTransient: failed to create the child tile: {e:?}");
                fwin::CreateTransientError::NotAWindow
            })?;

        // In the model at once, for create_toplevel's reasons (a window on
        // screen must be in `placements` before anything walks the scene),
        // then linked: the link floats it and hands it the focus.
        self.insert_tile_to_model(&tile_id);
        if let Some(tile) = self.tiles.get_mut(&tile_id) {
            tile.element = element;
        }
        if !self.model.set_transient(&tile_id, &parent_id) {
            // Checked above; only a parent that vanished in between lands here,
            // and the dialog is then an ordinary window its client will close.
            warn!("S3.3: CreateTransient: could not link {tile_id} to {parent_id}");
        }
        let root = self.root_rect();
        let parent_rect = self
            .motion
            .laid_out_rects
            .get(&parent_id)
            .copied()
            .or_else(|| self.model.floating_rect(&parent_id))
            .unwrap_or(root);
        let size = preferred.unwrap_or_else(|| (parent_rect.w.min(640), parent_rect.h.min(480)));
        self.model.set_floating_rect(
            &tile_id,
            crate::layout::floating::centered_on(parent_rect, size, root),
        );
        if let Err(e) = self.layout_tiles() {
            error!("S3.3: CreateTransient: layout after insert failed: {e:?}");
        }
        let window_id = self.lifecycle.window_ids.id_for(&tile_id);
        info!("S3.3: {tile_id} (window {window_id}) is a dialog of {parent_id}");
        self.queue_present();
        Ok((view_creation_token, window_id, app_name))
    }

    /// A window's preferred size (device pixels), whichever arrived first:
    /// its registration or its `ViewRef`. S3.5: a dialog always floats, also
    /// in tiling mode, and is re-centred on its parent at its new size: a
    /// client's late registration used to grow it from its top-left corner.
    pub(crate) fn apply_preferred_size(
        &mut self,
        tile_id: &TileId,
        width: u32,
        height: u32,
    ) -> Result<(), anyhow::Error> {
        if !self.model.contains(tile_id) {
            self.insert_tile_to_model(tile_id);
        }
        let root = self.root_rect();
        if let Some(parent) = self.model.transient_parent(tile_id) {
            let parent_rect = self
                .motion
                .laid_out_rects
                .get(&parent)
                .copied()
                .or_else(|| self.model.floating_rect(&parent))
                .unwrap_or(root);
            self.model.set_floating_rect(
                tile_id,
                crate::layout::floating::centered_on(parent_rect, (width, height), root),
            );
        } else if self.motion.tiling_mode {
            if let Some(rect) = self.motion.pre_tile_states.get_mut(tile_id) {
                rect.w = width;
                rect.h = height;
                *rect = crate::layout::floating::clamp_rect(*rect, root);
            }
        } else {
            self.model.set_floating_size(tile_id, width, height);
        }
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    /// How many live windows the application owning `id` still has.
    ///
    /// A8 phase 2b: `shutdown_with_epitaph` kills the *component*, so it takes
    /// every window that component owns. That is right for the last one and
    /// wrong while siblings are open -- before multi-window it could not be
    /// wrong, because there was only ever one. `toplevel_owner` already records
    /// the grouping, so this is a count over the chain root rather than a new
    /// relation.
    pub(crate) fn application_window_count(&self, id: &TileId) -> usize {
        let Some(mine) = self.application_root(id) else { return 1 };
        self.tiles
            .keys()
            .filter(|t| {
                !self
                    .motion
                    .transitions
                    .get(*t)
                    .is_some_and(|x| x.kind == crate::render::transitions::TransitionKind::Closing)
                    && self.application_root(t) == Some(mine)
            })
            .count()
    }

    /// The koid of the application `id` belongs to; `None` before its
    /// `ViewRef` resolves.
    fn application_root(&self, id: &TileId) -> Option<u64> {
        let koid = self
            .tiles
            .get(id)
            .and_then(|x| x.view_ref.as_ref())
            .and_then(|vr| vr.reference.as_handle_ref().koid().ok())?
            .raw_koid();
        Some(self.toplevel_root(koid))
    }

    /// Another window of the application owning `id`, preferring one that is
    /// not closing: the heir to `id`'s element `ViewController`.
    fn sibling_window(&self, id: &TileId) -> Option<TileId> {
        let mine = self.application_root(id)?;
        let closing = |t: &TileId| {
            self.motion
                .transitions
                .get(t)
                .is_some_and(|x| x.kind == crate::render::transitions::TransitionKind::Closing)
        };
        let mut siblings: Vec<&TileId> = self
            .tiles
            .keys()
            .filter(|t| *t != id && self.application_root(t) == Some(mine))
            .collect();
        siblings.sort_by_key(|t| closing(t));
        siblings.first().map(|t| (*t).clone())
    }

    /// The koid of the application a spawn chain belongs to.
    ///
    /// `toplevel_owner` maps a spawned tile to the koid that asked for it, so
    /// walking it backwards reaches the window the session launched -- the one
    /// that is nobody's child. That is the subject a per-application quota has
    /// to be charged against; charging the immediate parent bounds nothing
    /// (§0.3). Bounded by the map's own size so a corrupt cycle cannot hang the
    /// window manager.
    pub(crate) fn toplevel_root(&self, koid: u64) -> u64 {
        let mut cur = koid;
        for _ in 0..=self.lifecycle.toplevel_owner.len() {
            let Some(tile) = self.tile_for_koid(cur) else { return cur };
            match self.lifecycle.toplevel_owner.get(&tile) {
                Some(&parent) if parent != cur => cur = parent,
                _ => return cur,
            }
        }
        cur
    }

    /// Put a window into the model at its **persisted** rect.
    ///
    /// The two `has_saved_state` branches (a view resolving with a geometry
    /// already queued, and a geometry arriving for an already-resolved view)
    /// are the same decision reached from opposite sides of a race, so they
    /// run the same code. They did not: one inserted the window and restored
    /// its rect, the other only logged, leaving the window outside the model
    /// until `MaybeInsertDefaultTile`'s 100 ms timeout picked it up -- at its
    /// default size, and late enough that its first frame usually beat its own
    /// open transition into existence.
    pub(crate) fn insert_tile_with_saved_geometry(
        &mut self,
        tile_id: &TileId,
    ) -> Result<(), Error> {
        if self.model.contains(tile_id) {
            return Ok(());
        }
        self.insert_tile_to_model(tile_id);
        let url = self.tiles.get(tile_id).and_then(|t| t.component_url.clone());
        if let Some(state) = url.and_then(|url| self.load_saved_window_state(&url)) {
            let root = self.root_rect();
            let (x, y) = self.find_non_overlapping_position(state.x, state.y);
            let clamped =
                crate::layout::floating::clamp_rect(Rect { x, y, w: state.w, h: state.h }, root);
            info!("Restoring saved window state for {tile_id} (non-overlapping): {clamped:?}");
            if self.motion.tiling_mode {
                self.motion.pre_tile_states.insert(tile_id.clone(), clamped);
            } else {
                self.model.set_floating_rect(tile_id, clamped);
            }
        }
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    pub(crate) fn insert_tile_to_model(&mut self, tile_id: &TileId) {
        if !self.model.contains(tile_id) {
            let root = self.root_rect();
            self.model.insert(tile_id.clone(), root);
            if self.motion.tiling_mode {
                if let Some(rect) = self.model.floating_rect(tile_id) {
                    self.motion.pre_tile_states.insert(tile_id.clone(), rect);
                }
                self.model.toggle_float(tile_id);
            } else {
                self.apply_pending_initial_state(tile_id);
            }
            // D2: one open transition per window. This is still the single
            // point where a window enters the layout -- the four `PresentView`
            // paths all funnel through it -- but the transition is **armed**
            // here and started when the client's first frame lands.
            //
            // Starting it here faded the window's chrome up around an **empty
            // viewport**: a view resolves when the client binds it, several
            // frames before it has drawn into it, so the ring, shadow and
            // titlebar animated in around a rectangle of bare desktop. At
            // `duration_scale = 5.0` that is a second of it.
            //
            // The frame is hidden immediately so the gap shows nothing at all,
            // and a deadline covers a client that never draws -- an invisible
            // window would still be in the layout and still take clicks.
            //
            // The client may have drawn already -- the frame lands on the
            // watcher's channel, which is not ordered against whatever put the
            // window in the model -- in which case there is nothing to wait
            // for and the fade starts now.
            if self.lifecycle.content_presented.contains(tile_id) {
                self.start_transition(tile_id, crate::render::transitions::TransitionKind::Opening);
            } else {
                if let Some(frame) = self.visuals.frames.get_mut(tile_id) {
                    let _ = frame.set_opacity(&self.flatland, 0.0);
                }
                self.lifecycle.pending_open.insert(tile_id.clone());
                let sender = self.internal_sender.clone();
                let id = tile_id.clone();
                let scope = self
                    .tiles
                    .get(tile_id)
                    .map(|t| t.scope.to_handle())
                    .unwrap_or_else(crate::scope::jobs);
                scope.spawn_local(async move {
                    fasync::Timer::new(fasync::MonotonicDuration::from_millis(CONTENT_DEADLINE_MS))
                        .await;
                    let _ = sender
                        .unbounded_send(MessageInternal::TileContentPresented { tile_id: id });
                });
            }
        }
    }

    /// D2: the client drew its first frame (or the deadline expired), so the
    /// open transition has something to fade in.
    ///
    /// Idempotent through `pending_open`: the watcher's first status and the
    /// deadline both send this, and whichever arrives first wins.
    pub(crate) fn on_tile_content_presented(&mut self, tile_id: &TileId) -> Result<(), Error> {
        if !self.tiles.contains_key(tile_id) {
            return Ok(());
        }
        // Recorded whether or not anyone is waiting: this can arrive before the
        // window is in the model, and `GetStatus` reports the transition to
        // `CONTENT_HAS_PRESENTED` exactly once, so a discarded signal never
        // comes back.
        self.lifecycle.content_presented.insert(tile_id.clone());
        if !self.lifecycle.pending_open.remove(tile_id) {
            return Ok(());
        }
        self.start_transition(tile_id, crate::render::transitions::TransitionKind::Opening);
        Ok(())
    }

    /// A6: apply an app-suggested `camellia:window_state` (maximized/
    /// fullscreen) to a window as it enters the model. Only for floating
    /// windows (not the opt-in tiling mode); a saved persisted state takes
    /// precedence and never reaches here.
    pub(crate) fn apply_pending_initial_state(&mut self, tile_id: &TileId) {
        if let Some(state) = self.lifecycle.pending_initial_state.remove(tile_id) {
            let (work, disp) = (self.root_rect(), self.display_rect());
            info!("Applying initial window_state {:?} for {tile_id}", state);
            self.model.set_initial_state(tile_id, state, work, disp);
        }
    }

    /// C5a: attach a window's surfaces to its frame in the canonical
    /// bottom-to-top order.
    ///
    /// `shadow -> viewport -> title tile -> ring`: the shadow sits under the
    /// body, the titlebar over it, and the accent ring over everything so it
    /// wraps the titlebar's outer edge. Flatland draws children in attachment
    /// order, so this ordering is the z-order, and because a frame's children
    /// never change after insert it only has to be done once.
    fn attach_window_surfaces(&mut self, id: &TileId, frame_transform_id: &ui_comp::TransformId) {
        let order = [
            self.visuals.shadows.get(id).map(|s| s.transform_id),
            self.tiles.get(id).map(|t| t.viewport_transform_id),
            self.visuals.chrome_tiles.get(id).map(|t| t.transform_id),
            // C8: over the header's pixels, under the ring.
            self.visuals.chips.get(id).map(|c| c.transform_id),
            self.visuals.rings.get(id).map(|r| r.transform_id),
        ];
        for transform in order.into_iter().flatten() {
            if let Err(e) = self.flatland.add_child(frame_transform_id, &transform) {
                error!("C5a: attaching a surface of {id} to its frame: {e}");
            }
        }
    }

    fn find_non_overlapping_position(&self, start_x: i32, start_y: i32) -> (i32, i32) {
        let mut x = start_x;
        let mut y = start_y;
        loop {
            let mut overlap = false;
            for (_id, rect) in self.model.leaves() {
                if rect.x == x && rect.y == y {
                    overlap = true;
                    break;
                }
            }
            if !overlap {
                break;
            }
            x += 30;
            y += 30;
        }
        (x, y)
    }

    /// `id` stops being a pointer target: hover, the injection router's open
    /// stream and latch, and the injector device, always together (DEBT15).
    ///
    /// They are one fact. Dropping the device but not the router's stream
    /// left the router believing a stream was still open, so the next sample
    /// over the same target -- the greeter, hidden at login and shown again
    /// at logout with no pointer motion between -- was sent as a `Change` to
    /// a freshly registered device. Scenic rejects a stream that does not
    /// start with `Add` (`invalid-start`) and closes the device, and the
    /// target never received a click again. The router's `Remove` is not
    /// sent: dropping the device closes its channel, which ends the stream.
    pub(crate) fn forget_pointer_target(&mut self, id: &TileId) {
        let _ = self.pointer.hover.forget(id);
        let _ = self.pointer.router.forget(id);
        self.pointer.interposer.forget(id);
        // G4b: the cursor that view asked for (a spinner, hidden) must not
        // outlive it on screen.
        self.update_cursor();
    }

    /// Release a tile's Flatland resources. Does **not** present — the
    /// caller is responsible for a credit-gated `queue_present` (or, at
    /// teardown, a direct present) so we never present without a credit.
    /// A17: a client view is gone -- a window removed, a popup destroyed, a
    /// shell surface released. Drop everything held for its koid: its
    /// registry record (parked facts, scale awareness) and its keyboard
    /// listener. The single removal point, so no koid-keyed table can outlive
    /// the view again.
    pub(crate) fn forget_view(&mut self, koid: u64) {
        self.views.forget(koid);
        self.kbd.client_listeners.remove(&zx::Koid::from_raw(koid));
        self.dnd.drag_targets.remove(&koid);
    }

    /// A17: the one warning a full parking lot produces.
    pub(crate) fn log_park_eviction(what: &str, outcome: crate::view_registry::ParkOutcome) {
        if let crate::view_registry::ParkOutcome::Evicted(koid) = outcome {
            warn!(
                "{what}: {} unresolved koids already parked; dropped the oldest ({koid})",
                crate::view_registry::MAX_UNRESOLVED
            );
        }
    }

    pub(crate) fn release_tile_resources(
        flatland: &ui_comp::FlatlandProxy,
        tile: &ChildView,
    ) -> Result<(), Error> {
        let _ = flatland.release_viewport(&tile.viewport_content_id);
        flatland.release_transform(&tile.viewport_transform_id)?;
        Ok(())
    }

    pub(crate) fn remove_tile(&mut self, tile_id: &TileId) -> Result<(), Error> {
        // A8 phase 2b: whoever is holding its view open for the fade can let go
        // -- and the component, if this was its last window, can go now. Both
        // are done here rather than in `complete_transition` because this is
        // the one place a window actually goes away: a close that skipped the
        // fade, a crash and a forced teardown all pass through it, and a client
        // left waiting for a reply would hold a dead view forever.
        let shutdown = self.lifecycle.pending_shutdown.remove(tile_id);
        // S6d: a drag's source or target going away.
        self.drag_window_gone(tile_id);
        for responder in self.lifecycle.close_replies.remove(tile_id).unwrap_or_default() {
            let _ = responder.send();
        }
        // The element's `ViewController` lives on the window
        // `element_manager` presented, and closing it is the only thing that
        // makes `element_manager` destroy the element. A window that goes
        // without an armed close -- the app quit on its own, or crashed --
        // must still let go of it, or the element outlives its windows and
        // the app host keeps "bringing forward" an app with none. So: a
        // sibling inherits it, and the last window closes it.
        let heir = self
            .tiles
            .get(tile_id)
            .filter(|t| t.view_controller.is_some())
            .and_then(|_| self.sibling_window(tile_id));
        if let Some(mut tile) = self.tiles.remove(tile_id) {
            if let Some(control) = tile.view_controller.take() {
                match heir.as_ref().and_then(|h| Some(h).zip(self.tiles.get_mut(h))) {
                    Some((heir, sibling)) if !shutdown => {
                        info!("A8: {tile_id} is gone; its element passes to {heir}");
                        sibling.view_controller = Some(control);
                    }
                    _ => {
                        if !shutdown {
                            info!("A8: {tile_id} was its app's last window; releasing the element");
                        }
                        control.shutdown_with_epitaph(Ok(()));
                    }
                }
            }
            if let Some(ref vr) = tile.view_ref {
                if let Ok(koid) = vr.reference.as_handle_ref().koid() {
                    // A17: the one place a window's koid-keyed state goes.
                    self.forget_view(koid.raw_koid());
                }
            }
            // D1: a window that is gone has nothing left to animate.
            self.motion.tweener.cancel_window(tile_id);
            // A client that exits during its closing fade: the transition goes
            // with the tweens that would have ended it, or it stays "active"
            // with no frame to time it out. (The layout below settles z_pin.)
            self.motion.transitions.remove(tile_id);
            if self.motion.transitions.is_empty() {
                self.motion.z_pin.clear();
            }
            // D4: and nothing left to be focused. Left behind, these would
            // resurrect a stale level if a future window reused the id.
            self.focus.focus_levels.remove(tile_id);
            self.focus.focus_targets.remove(tile_id);
            if self.pointer.grab.target() == Some(tile_id) {
                info!("Ending active grab on tile {tile_id} because it was removed");
                self.pointer.grab.end();
                self.pointer.grab_button = None;
                self.pointer.drag_dirty = false;
                self.pointer.pending_snap = None;
                self.visuals.chrome_layer.snap_preview = None;
            }
            // C7 / G4: forget every piece of pointer state that names this
            // window. The router's returned action is dropped deliberately —
            // the client is gone, so there is nobody left to send a REMOVE to,
            // and the injector channel closes itself when the target leaves the
            // view tree (the pointerinjector connectivity invariant).
            self.forget_pointer_target(tile_id);
            self.focus.minimize_stack.retain(|id| id != tile_id);
            // A13: forget the focus slot, and end a cycle that was walking
            // this window. Ending rather than repairing the ring: the next
            // press rebuilds it from the MRU order anyway, and a half-repaired
            // ring is a worse thing to hand a user mid-gesture than a fresh one.
            self.focus.mru.remove(tile_id);
            if self.focus.cycle.as_ref().is_some_and(|c| c.ring.contains(tile_id)) {
                self.end_cycle(/*commit=*/ true);
            }
            self.lifecycle.pending_initial_state.remove(tile_id);
            // D2: a window that dies before its first frame leaves an armed
            // open transition behind; the same shape as A8 phase 2b's
            // `pending_closes`, and the same fix.
            self.lifecycle.pending_open.remove(tile_id);
            self.lifecycle.content_presented.remove(tile_id);
            // A8 phase 2b: a window can die while we are still waiting for its
            // answer to a close request (it closed itself, or its component
            // exited). The outstanding ask dies with it -- otherwise the
            // deadline timer fires against a tile that is already gone and
            // reports it as an unanswered close.
            self.lifecycle.pending_closes.remove(tile_id);
            // A8 phase 3: a popup cannot outlive the surface it is anchored
            // to. Destroyed rather than dismissed -- there is nothing left to
            // fade away from, and the client is being told by its own channel.
            let orphans = self.popups.tree.chains_rooted_at(tile_id);
            if !orphans.is_empty() {
                if let Err(e) = self.destroy_popups(&orphans, /*notify=*/ true) {
                    warn!("A8: destroying {tile_id}'s popups failed: {e}");
                }
            }
            // E0: retire the window's public id (never reissued), drop any
            // attention marker, and return the toplevel slot to whichever
            // application spawned it via `CreateToplevel`.
            self.lifecycle.window_ids.forget(tile_id);
            self.focus.attention.remove(tile_id);
            // G6: a privileged window takes its component with it.
            self.on_privileged_tile_removed(tile_id);
            if let Some(owner) = self.lifecycle.toplevel_owner.remove(tile_id) {
                if let Some(count) = self.lifecycle.toplevel_counts.get_mut(&owner) {
                    *count = count.saturating_sub(1);
                    // A17: a count of zero is no count; drop the entry.
                    if *count == 0 {
                        self.lifecycle.toplevel_counts.remove(&owner);
                    }
                }
            }
            let was_focused = self.model.focused() == Some(tile_id);
            // S3.3: a window that dies without a close (a crash) still takes
            // its dialog with it; one that closed already asked.
            let orphaned_dialog = self.model.transient_child(tile_id);
            self.model.remove(tile_id);
            // D2 recorded these two per-window maps and nothing ever dropped
            // from them, so a long session accumulated one entry per window it
            // had *ever* opened. Small, but unbounded, and this is the one
            // place a window stops existing.
            self.motion.laid_out_rects.remove(tile_id);
            self.motion.laid_out_z.remove(tile_id);
            // B3: release this window's chrome tile before relayout so the diff
            // does not try to touch it.
            // C5a: every surface below hangs off this window's frame, so each
            // one releases its own resources (releasing a parent does not
            // release its children) and only the frame is detached from
            // `viewports_transform`.
            if let Some(chrome_tile) = self.visuals.chrome_tiles.remove(tile_id) {
                chrome_tile.release_resources(&self.flatland);
            }
            // C3: its shadow's nine transforms + eight images.
            if let Some(shadow) = self.visuals.shadows.remove(tile_id) {
                shadow.release_resources(&self.flatland);
            }
            // C5: its ring's nineteen transforms + sixteen images.
            if let Some(ring) = self.visuals.rings.remove(tile_id) {
                ring.release_resources(&self.flatland);
            }
            // C8: its three chips.
            if let Some(chips) = self.visuals.chips.remove(tile_id) {
                chips.release_resources(&self.flatland);
            }
            if let Some(mut frame) = self.visuals.frames.remove(tile_id) {
                // B12a: **guarded**, because a parked frame is genuinely
                // detached now and a `RemoveChild` naming a child that is not
                // attached takes the whole Flatland session down (D5 SS9.1).
                frame.detach(&self.flatland, &self.viewports_transform_id);
                frame.release_resources(&self.flatland);
            }
            if let Some(child) = orphaned_dialog {
                info!("S3.3: {tile_id} is gone; asking its dialog {child} to close");
                if let Err(e) = self.dismiss_tile_by_id(&child) {
                    warn!("S3.3: closing {child}: {e}");
                }
            }
            self.layout_tiles()?;
            Self::release_tile_resources(&self.flatland, &tile)?;
            if was_focused {
                // A15: the WM keeps Scenic focus; the model's focus reaches the
                // client through `WatchFocused`.
                self.request_scenic_focus_to_wm();
            }
            self.queue_present();
        }
        Ok(())
    }

    pub(crate) fn dismiss_tile_by_id(&mut self, id: &TileId) -> Result<(), Error> {
        use crate::render::transitions::TransitionKind;
        // D2 §8.4: a second dismiss while the first is still fading is a no-op.
        // Without this, closing an already-closing window would restart the
        // fade and defer teardown indefinitely.
        if self.motion.transitions.get(id).is_some_and(|t| t.kind == TransitionKind::Closing) {
            return Ok(());
        }
        // A8 phase 2b: ask before killing, if the client asked to be asked.
        //
        // Nothing visible happens while we wait -- no epitaph, no fade --
        // because the window may well survive. A second gesture, or the
        // deadline, closes it anyway; `layout::closing` owns that policy and is
        // tested off-device.
        {
            use crate::layout::closing::{self, CloseDecision, PendingClose};
            let koid = self
                .tiles
                .get(id)
                .and_then(|t| t.view_ref.as_ref())
                .and_then(|vr| vr.reference.as_handle_ref().koid().ok())
                .map(|k| k.raw_koid());
            let watching = koid.is_some_and(|k| self.lifecycle.observers.watches_close(k));
            let pending = self.lifecycle.pending_closes.get(id).copied();
            if closing::decide(watching, pending) == CloseDecision::Ask {
                let now_ns = zx::MonotonicInstant::get().into_nanos();
                if let Some(k) = koid {
                    if self.lifecycle.observers.notify_close(k) > 0 {
                        self.lifecycle
                            .pending_closes
                            .insert(id.clone(), PendingClose { asked_at_ns: now_ns });
                        let ms = self.config.layout.close_deadline_ms;
                        info!("A8: asked {id} to close; waiting up to {ms} ms for its answer");
                        let sender = self.internal_sender.clone();
                        let tile = id.clone();
                        let scope = self
                            .tiles
                            .get(id)
                            .map(|t| t.scope.to_handle())
                            .unwrap_or_else(crate::scope::jobs);
                        scope.spawn_local(async move {
                            fasync::Timer::new(fasync::MonotonicDuration::from_millis(ms as i64))
                                .await;
                            let _ = sender.unbounded_send(MessageInternal::CloseDeadlineExpired {
                                tile_id: tile,
                                asked_at_ns: now_ns,
                            });
                        });
                        return Ok(());
                    }
                }
            }
            // Either nobody is watching, the user insisted, or the client's
            // channel went away between the check and the send.
            self.lifecycle.pending_closes.remove(id);
        }

        self.close_tile_now(id)
    }

    /// The close itself, with the arbitration already settled: stop the window
    /// being interactive, hand focus on, and fade it out.
    ///
    /// Split out of `dismiss_tile_by_id` because a client accepting a close
    /// (`WindowSelf.DismissSelf`) must reach exactly this and must *not* be
    /// asked again -- it has just answered.
    pub(crate) fn close_tile_now(&mut self, id: &TileId) -> Result<(), Error> {
        use crate::render::transitions::TransitionKind;
        if self.motion.transitions.get(id).is_some_and(|t| t.kind == TransitionKind::Closing) {
            return Ok(());
        }
        if !self.tiles.contains_key(id) || self.visuals.frames.get(id).is_none() {
            return self.remove_tile(id);
        }
        // S3.4: a window whose `ViewRef` has not resolved has nothing on the
        // screen to fade, and a fade started now was undone when it resolved
        // ("applying pending geometry" re-placed it as a live window). Seen
        // as a dialog closed with its parent a moment after it opened. Gone at
        // once instead; its client hears it as its viewport closing.
        if self.tiles.get(id).is_some_and(|t| t.view_ref.is_none()) {
            info!("S3.4: {id} closes before its view resolved; removing it");
            if let Some(child) = self.model.transient_child(id) {
                self.dismiss_tile_by_id(&child)?;
            }
            self.model.forget_transient(id);
            return self.remove_tile(id);
        }
        // S3.3: a closing window stops being a dialog, or a dialog's owner, at
        // once -- so focus handed on below does not bounce back to it through
        // the modal redirect while it fades -- and its own dialog is asked to
        // close (an ordinary close request, which the dialog may answer).
        let transient_parent = self.model.transient_parent(id);
        let transient_child = self.model.transient_child(id);
        self.model.forget_transient(id);
        if let Some(child) = transient_child {
            info!("S3.3: {id} is closing; asking its dialog {child} to close");
            self.dismiss_tile_by_id(&child)?;
        }
        // A8 phase 2a/2b: killing the *component* takes every window it owns
        // with it, which is right for the last one and wrong while siblings are
        // still open. `toplevel_owner` already groups them.
        //
        // **Armed here, sent when the fade lands.** The epitaph destroys the
        // client, and a destroyed client's view leaves the scene on the next
        // frame -- so sending it now means the closing animation has nothing
        // left to animate. It is the same fact `Popup.Dismiss` exists for,
        // reached from the window manager's side rather than the client's.
        if self.application_window_count(id) <= 1
            && self.tiles.get(id).is_some_and(|t| t.view_controller.is_some())
        {
            self.lifecycle.pending_shutdown.insert(id.clone());
        }
        // The window stops being *interactive* now -- hit regions, pointer
        // state and focus all move immediately. Only the teardown waits for
        // the fade, so a closing window can never be clicked or focused while
        // it is on its way out.
        // G4: and its injector device. `Router::forget` **returns** the
        // `Remove` that ends the open stream and this call site has no sample
        // to send it with, so the honest way to end the stream is to close the
        // channel -- which is what dropping the device does, and what
        // `remove_tile` has always done a moment later anyway. Leaving the
        // device registered is what produced Scenic's `double-add`: the router
        // had forgotten the stream, the device had not, and the next sample
        // over the fading window opened a second one.
        self.forget_pointer_target(id);
        if self.model.focused() == Some(id) {
            // A8 phase 2a: hand focus to the **most recently used** window, not
            // to whichever happens to sort first in the model.
            //
            // `leaves().find(..)` was arbitrary: it ignored the MRU the window
            // manager already maintains for A13's cycling, so closing a window
            // focused -- and raised -- a window the user may not have touched in
            // minutes. With one window it was unobservable and with two it was a
            // coin flip; multi-window is what made it visible. `is_cycle_candidate`
            // is reused deliberately, so "what closing falls back to" and "what
            // Alt-Tab offers" cannot drift apart: both exclude minimized,
            // off-workspace and already-closing windows.
            // S3.3: a closing dialog hands focus back to its window.
            let this = &*self;
            let successor = transient_parent
                .filter(|p| this.is_cycle_candidate(p))
                .or_else(|| {
                    this.focus
                        .mru
                        .ring(|t| t != id && this.is_cycle_candidate(t), None)
                        .into_iter()
                        .next()
                })
                .or_else(|| {
                    // Nothing in the MRU is eligible (every other window is
                    // minimized or on another workspace). Fall back to model
                    // order rather than dropping focus to the desktop.
                    self.model.leaves().into_iter().map(|(t, _)| t).find(|t| t != id)
                });
            match successor {
                Some(next) => self.focus_tile_by_id(&next),
                None => self.request_scenic_focus_to_wm(),
            }
        }
        self.start_transition(id, TransitionKind::Closing);
        Ok(())
    }

    pub(crate) fn watch_tile(
        tile_id: TileId,
        watcher: ui_comp::ChildViewWatcherProxy,
        internal_sender: UnboundedSender<MessageInternal>,
        scope: &fasync::ScopeHandle,
    ) {
        scope.spawn_local(async move {
            match watcher.get_view_ref().await {
                Ok(view_ref) => {
                    if let Err(e) =
                        internal_sender.unbounded_send(MessageInternal::ReceivedClientViewRef {
                            tile_id: tile_id.clone(),
                            view_ref,
                        })
                    {
                        error!("Failed to send ReceivedClientViewRef for {tile_id}: {e:?}");
                    }
                }
                Err(e) => {
                    error!("watcher.get_view_ref failed for {tile_id}: {e:?}");
                }
            }
            // `GetStatus` is a **hanging get** that fires only when the status
            // *changes* (flatland.fidl:180-188 -- and `ChildViewStatus` has
            // exactly one variant, so after the first fire it never changes
            // again). That makes the second call the death watch: it parks
            // until the client's channel closes, and the error is the signal.
            //
            // This used to be a single `await`, which meant `ClientDied` could
            // only fire if the client died in the narrow window *before* its
            // first status arrived. A client that died later left a ghost:
            // titlebar, controls, ring and shadow all still composited for a
            // component that no longer existed. Found by B8's harness while it
            // was trying to clear the desktop between scenarios.
            let mut announced = false;
            loop {
                match watcher.get_status().await {
                    Ok(status) => {
                        info!("watcher.get_status for {tile_id}: {:?}", status);
                        // D2: the only status Flatland reports is
                        // `CONTENT_HAS_PRESENTED`, so the first reply *is* the
                        // client's first frame -- the moment there is something
                        // to fade in. The loop continues because its real job
                        // is noticing the channel close.
                        if !announced {
                            announced = true;
                            let _ = internal_sender.unbounded_send(
                                MessageInternal::TileContentPresented { tile_id: tile_id.clone() },
                            );
                        }
                    }
                    Err(e) => {
                        info!("Child tile {tile_id} died (channel closed): {:?}", e);
                        if let Err(send_err) =
                            internal_sender.unbounded_send(MessageInternal::ClientDied { tile_id })
                        {
                            error!("Failed to send ClientDied for target: {send_err:?}");
                        }
                        break;
                    }
                }
            }
        });
    }
}
