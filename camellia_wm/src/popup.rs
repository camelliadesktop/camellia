// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 3: the popup view class -- the Flatland and FIDL half.
//!
//! The pure half is [`crate::layout::popup`]: placement, chain shape and the
//! dismissal predicate. This file owns the resources and the lifetimes.
//!
//! A popup is **not a window**. It has its own map, no `Workspace`, no MRU, no
//! A6 state machine, no `Placement`, no chrome reconciler and no
//! [`WindowFrame`](crate::frame::WindowFrame). E1 established that a second
//! view class costs a placement function and an attach-order rule rather than
//! a parallel window model, and this is the third view class on the same
//! terms.
//!
//! Two things it does share with a window, both because of G4:
//!
//! * It carries a [`TileId`], because that is what `hover.rs` and the pointer
//!   router are keyed on. It is not a tile.
//! * It must be in `injection_view_refs`, or its client receives **no pointer
//!   events at all** -- the window manager owns an infinite hit region, so a
//!   surface the router has never heard of gets nothing rather than getting
//!   its own. That was the claim E1's design got wrong and its QA corrected,
//!   and a menu nobody can click is the same bug wearing a different hat.

use crate::layout::popup::{self as model, Positioner};
use crate::layout::tiling::{Rect, TileId};
use crate::shadow_tile::WindowShadow;
use crate::wm::{CamelliaWm, MessageInternal};
use anyhow::{Context, Error};
use fidl::endpoints::RequestStream;
use fidl_camellia_window as fwin;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_async as fasync;
use futures::TryStreamExt;
use futures::channel::mpsc::UnboundedSender;
use log::{error, info, warn};

/// Protocol limits, mirroring `camellia.window`.
const MAX_POPUPS_PER_APP: usize = 8;

/// How long to wait for a popup's first frame before showing it anyway.
/// Shared with D2's window path -- one number, one reason.
const CONTENT_DEADLINE_MS: i64 = crate::wm::CONTENT_DEADLINE_MS;
const MAX_POPUP_DEPTH: usize = 4;

/// One live popup's resources.
pub(crate) struct PopupSurface {
    /// Carries the popup's display position and its fade opacity. The
    /// viewport and the shadow are its children, in local coordinates -- C5a's
    /// frame shape, minus everything a popup does not have.
    pub transform_id: ui_comp::TransformId,
    viewport_transform_id: ui_comp::TransformId,
    viewport_content_id: ui_comp::ContentId,
    pub view_ref: Option<ui_views::ViewRef>,
    shadow: Option<WindowShadow>,
    /// Kept so a dismissal can be reported before the channel closes.
    control: fwin::PopupControlHandle,
    /// The application this popup is charged to (the A8 phase 2a quota fix:
    /// charge the application, not the immediate parent).
    pub owner_koid: u64,
    /// The koid the anchor rectangle is measured from.
    ///
    /// Usually the parent surface's own, and then this is redundant -- but for
    /// a **hosted** view (A8 phase 4d) the parent and the anchor are different
    /// surfaces, so a re-layout has to re-resolve *this* rather than the
    /// parent's origin. Without it an applet's menu would jump to the panel's
    /// corner on the first layout pass after it opened.
    pub anchor_koid: u64,
    pub positioner: Positioner,
    /// Where it currently is, in display coordinates.
    pub rect: Rect,
    /// Applied viewport size, so a layout pass that changes nothing is free.
    applied: Option<Rect>,
    /// Set once dismissal starts. The popup is un-interactive from that
    /// moment; its resources go when the fade lands.
    pub dismissing: bool,
    /// Whether the fade-in has been started.
    ///
    /// It waits for the client's **first frame**, not for its view. A view
    /// resolves as soon as the client binds it, which is several frames before
    /// it has drawn anything, and fading in over that gap shows the desktop
    /// through an empty viewport with the shadow ring around it -- a grey box
    /// that appears before the content does.
    pub shown: bool,
    /// DEBT14: owns this popup's FIDL server, view watcher, and content deadline.
    pub(crate) scope: fasync::Scope,
}

/// A popup's `TileId`, derived from its view-ref koid.
///
/// Prefixed so it can never collide with a window's id (a random string) or a
/// shell surface's (`shell:<child_name>`), and so a log line says what it is.
pub(crate) fn id_for(koid: u64) -> TileId {
    TileId(format!("popup:{koid}"))
}

impl CamelliaWm {
    /// Resolve a koid to any surface the window manager owns: a window, a
    /// shell surface, or another popup.
    ///
    /// The three-way lookup **is** the protocol's ownership rule ("a popup's
    /// parent must be a surface the window manager itself owns", SS2.2), so it
    /// lives in one function rather than being spelled out per call site.
    /// A8 phase 4d: record a view a surface hosts inside its own.
    pub(crate) fn register_hosted_surface(
        &mut self,
        koid: u64,
        host_koid: u64,
        rect: fidl_fuchsia_math::RectU,
        installed: bool,
    ) {
        let Some(host) = self.surface_for_koid(host_koid) else {
            warn!("A8: RegisterHostedSurface: {host_koid} is not a surface we own");
            return;
        };
        let rect = crate::layout::Rect {
            x: rect.x as i32,
            y: rect.y as i32,
            w: rect.width,
            h: rect.height,
        };
        match self.popups.hosted.register(koid, host_koid, host.clone(), rect) {
            Ok(()) => {
                info!(
                    "A8: view {koid} is hosted by {host} at {rect:?}{}",
                    if installed { " (installed)" } else { "" }
                );
                if installed {
                    self.popups.installed_hosted.insert(koid);
                } else {
                    self.popups.installed_hosted.remove(&koid);
                }
                // A17: a hosted view (an applet) is one the WM now knows, so
                // its registry record is live -- it declared scale awareness
                // at bootstrap -- and lasts until the view is withdrawn.
                let _ = self.views.resolve(koid);
            }
            Err(e) => warn!("A8: RegisterHostedSurface for {koid} on {host} refused: {e:?}"),
        }
    }

    /// Withdraw a hosted declaration, and take any popup it owns with it.
    pub(crate) fn unregister_hosted_surface(&mut self, koid: u64) -> Result<(), Error> {
        self.popups.installed_hosted.remove(&koid);
        if self.popups.hosted.remove(koid).is_none() {
            return Ok(());
        }
        info!("A8: view {koid} is no longer hosted");
        self.forget_view(koid);
        self.dismiss_popups_of_owner(koid)
    }

    /// Dismiss every live popup an application owns.
    ///
    /// Keyed on the **owner**, not the parent: an applet's popup hangs off the
    /// panel (§25.2), so "the panel's popups" is the wrong set when it is the
    /// applet that died.
    pub(crate) fn dismiss_popups_of_owner(&mut self, owner_koid: u64) -> Result<(), Error> {
        let doomed: Vec<TileId> = self
            .popups
            .surfaces
            .iter()
            .filter(|(_, p)| p.owner_koid == owner_koid && !p.dismissing)
            .map(|(id, _)| id.clone())
            .collect();
        if doomed.is_empty() {
            return Ok(());
        }
        self.dismiss_popups(&doomed, DismissCause::ParentGone)
    }

    fn surface_for_koid(&self, koid: u64) -> Option<TileId> {
        if let Some(id) = self.tile_for_koid(koid) {
            return Some(id);
        }
        for id in self.live_shell_ids() {
            if let Some(vr) = self.shell_view_ref(&id) {
                if vr.reference.as_handle_ref().koid().map(|k| k.raw_koid()) == Ok(koid) {
                    return Some(id);
                }
            }
        }
        let popup_id = id_for(koid);
        self.popups.surfaces.contains_key(&popup_id).then_some(popup_id)
    }

    /// A surface's resolved top-left in display coordinates -- what a popup's
    /// parent-relative `anchor_rect` is measured from.
    pub(crate) fn surface_origin(&self, id: &TileId) -> Option<(i32, i32)> {
        if let Some(p) = self.popups.surfaces.get(id) {
            return Some((p.rect.x, p.rect.y));
        }
        if let Some(r) = self.shell_surface_rect(id) {
            return Some((r.x, r.y));
        }
        // A window's *content* origin, not its cell's: an application reports
        // an anchor rectangle in the coordinates it draws in, which start
        // inside the ring and below any window-manager titlebar.
        let cell = self.motion.laid_out_rects.get(id).copied()?;
        let mode = self.model.mode_of(id).unwrap_or(crate::layout::WindowMode::Floating);
        let content = self.viewport_rect_for_rect(cell, mode, self.effective_decorations_of(id));
        Some((content.x, content.y))
    }

    /// The surface a popup asked for by `koid` should hang off, and the origin
    /// its anchor rectangle is measured from.
    ///
    /// **Two halves of one question, answered in one place.** For a window, a
    /// shell surface or another popup they are the same surface. For a
    /// **hosted** view (A8 phase 4d) they are not: the popup joins the
    /// *host's* chain and sits immediately above it, while the anchor is
    /// measured from the *hosted view's own* origin, because that is the
    /// coordinate space the client that asked measured its button in.
    pub(crate) fn resolve_parent(&self, koid: u64) -> Option<(TileId, (i32, i32))> {
        if let Some(id) = self.surface_for_koid(koid) {
            let origin = self.surface_origin(&id)?;
            return Some((id, origin));
        }
        self.popups.hosted.resolve(koid, |host| self.surface_origin(host))
    }

    /// Serve `WindowSelf.CreatePopup`.
    pub(crate) async fn create_popup(
        &mut self,
        parent_view_ref_koid: u64,
        positioner: fwin::Positioner,
        popup: fidl::endpoints::ServerEnd<fwin::PopupMarker>,
    ) -> Result<ui_views::ViewCreationToken, fwin::CreatePopupError> {
        let Some((parent, _)) = self.resolve_parent(parent_view_ref_koid) else {
            warn!("A8: CreatePopup from unknown view_ref_koid {parent_view_ref_koid}");
            return Err(fwin::CreatePopupError::NotASurface);
        };
        // U5: behind the curtain only the greeter may open one; a toast or a
        // menu from the session must not appear over the lock screen.
        let from_greeter = Some(self.toplevel_root(parent_view_ref_koid)) == self.greeter_koid();
        if !self.curtain().allows_popup(from_greeter) {
            info!("U5: CreatePopup from {parent} refused: the session is behind the curtain");
            return Err(fwin::CreatePopupError::LimitExceeded);
        }
        let Some(p) = decode_positioner(&positioner) else {
            warn!("A8: CreatePopup from {parent} refused: invalid positioner");
            return Err(fwin::CreatePopupError::InvalidPositioner);
        };
        let p = self.bound_popup(parent_view_ref_koid, p);
        if self.popups.tree.depth_below(&parent) >= MAX_POPUP_DEPTH {
            warn!("A8: CreatePopup from {parent} refused: chain is {MAX_POPUP_DEPTH} deep");
            return Err(fwin::CreatePopupError::LimitExceeded);
        }
        // Charged to the application, not the parent surface -- the A8 phase
        // 2a fix, applied here from the start rather than repeated as a bug.
        let owner = self.toplevel_root(parent_view_ref_koid);
        let live = self
            .popups
            .surfaces
            .values()
            .filter(|s| s.owner_koid == owner && !s.dismissing)
            .count();
        if live >= MAX_POPUPS_PER_APP {
            warn!(
                "A8: CreatePopup refused: application {owner} is at the {MAX_POPUPS_PER_APP} limit"
            );
            return Err(fwin::CreatePopupError::LimitExceeded);
        }

        let pair = match fuchsia_scenic::flatland::ViewCreationTokenPair::new() {
            Ok(pair) => pair,
            Err(e) => {
                error!("A8: CreatePopup failed to mint a view token pair: {e:?}");
                return Err(fwin::CreatePopupError::NotASurface);
            }
        };
        let stream = popup.into_stream();
        let control = stream.control_handle();

        let popup_id = match self.embed_popup(
            &parent,
            p,
            owner,
            parent_view_ref_koid,
            pair.viewport_creation_token,
            control,
        ) {
            Ok(id) => id,
            Err(e) => {
                error!("A8: CreatePopup failed to embed: {e:?}");
                return Err(fwin::CreatePopupError::NotASurface);
            }
        };
        let popup_scope = self
            .popups
            .surfaces
            .get(&popup_id)
            .map(|p| p.scope.to_handle())
            .unwrap_or_else(crate::scope::services);
        serve_popup(popup_id.clone(), stream, self.internal_sender.clone(), &popup_scope);
        info!("A8: popup {popup_id} created on {parent} (owner {owner})");
        Ok(pair.view_creation_token)
    }

    /// SEC3 §4: an installed app's applet's popup -- opened by the applet,
    /// or by a popup of its -- is bounded (`bounded_for_installed`).
    fn bound_popup(&self, parent_koid: u64, p: Positioner) -> Positioner {
        let parent_popup_owner =
            self.popups.surfaces.get(&id_for(parent_koid)).map(|s| s.owner_koid);
        let installed = self.popups.installed_hosted.contains(&parent_koid)
            || parent_popup_owner.is_some_and(|o| self.popups.installed_hosted.contains(&o));
        if !installed {
            return p;
        }
        let display = self.display_rect();
        let bounded = p.bounded_for_installed(display.w, display.h);
        if bounded != p {
            info!(
                "SEC3: an installed applet's popup bounded from {}x{}{} to {}x{}",
                p.width,
                p.height,
                if p.sticky { " sticky" } else { "" },
                bounded.width,
                bounded.height
            );
        }
        bounded
    }

    /// Create the popup's Flatland objects and enter it in the model.
    ///
    /// Parked off-screen until its view resolves, so it never flashes at the
    /// origin at 1x1 before it is placed -- E1's rule, and the reason a menu
    /// does not blink in the top-left corner on the way to its button.
    fn embed_popup(
        &mut self,
        parent: &TileId,
        positioner: Positioner,
        owner_koid: u64,
        anchor_koid: u64,
        token: ui_views::ViewportCreationToken,
        control: fwin::PopupControlHandle,
    ) -> Result<TileId, Error> {
        let (watcher, watcher_request) =
            fidl::endpoints::create_proxy::<ui_comp::ChildViewWatcherMarker>();
        let viewport_content_id = self.id_generator.next_content_id();
        self.flatland
            .create_viewport(
                &viewport_content_id,
                token,
                &ui_comp::ViewportProperties {
                    logical_size: Some(fidl_fuchsia_math::SizeU {
                        width: positioner.width.max(1),
                        height: positioner.height.max(1),
                    }),
                    ..Default::default()
                },
                watcher_request,
            )
            .context("popup create_viewport")?;

        let viewport_transform_id = self.id_generator.next_transform_id();
        self.flatland
            .create_transform(&viewport_transform_id)
            .context("popup viewport transform")?;
        self.flatland
            .set_content(&viewport_transform_id, &viewport_content_id)
            .context("popup set_content")?;
        // C17: the content's own translucency, under the root's fade.
        self.flatland
            .set_opacity(&viewport_transform_id, self.popup_opacity())
            .context("popup content opacity")?;

        let transform_id = self.id_generator.next_transform_id();
        self.flatland.create_transform(&transform_id).context("popup root transform")?;

        // A8 SS9.2: the fade is **opacity only**, so the popup starts fully
        // transparent and is tweened up once its content is on screen.
        self.flatland.set_opacity(&transform_id, 0.0).context("popup initial opacity")?;

        let mut shadow = self.popups.shadow_texture.as_ref().and_then(|texture| {
            match WindowShadow::new(&self.flatland, &mut self.id_generator, texture) {
                Ok(s) => Some(s),
                Err(e) => {
                    error!("A8: failed to create a popup shadow: {e}");
                    None
                }
            }
        });
        // **Join the shadow to the focus pipeline's *value*, if not its
        // machinery.** `WindowShadow` does not choose its own strength -- a
        // window's is set every layout pass by `reconcile_shadows` from
        // `focus::visuals(...).shadow_linear` (0.49 focused, 0.27 unfocused at
        // the packaged perceptual 0.72/0.55). A popup has no focus level, so
        // nothing set it and the transform sat at Flatland's default **1.0**:
        // more than twice a focused window's shadow, and the reason a menu's
        // outline read as heavy.
        //
        // A popup is always the active surface, so the focused value is the
        // honest one and makes a menu's shadow match a focused window's
        // exactly.
        if let Some(shadow) = shadow.as_mut() {
            let v = crate::render::focus::visuals(1.0, self.shadow_levels());
            if let Err(e) = shadow.set_opacity(&self.flatland, v.shadow_linear) {
                warn!("A8: failed to set the popup shadow's opacity: {e}");
            }
        }
        // Order is z-order within the popup: the shadow draws under its own
        // content. C5a SS(2) made this load-bearing for windows the hard way --
        // attaching children at creation silently promoted creation order to
        // the within-window stacking order -- so it is stated once, here.
        if let Some(shadow) = shadow.as_ref() {
            self.flatland.add_child(&transform_id, &shadow.transform_id).context("popup shadow")?;
        }
        self.flatland
            .add_child(&transform_id, &viewport_transform_id)
            .context("popup add_child")?;
        self.flatland
            .add_child(&self.viewports_transform_id, &transform_id)
            .context("popup attach")?;
        self.flatland
            .set_translation(&transform_id, &fidl_fuchsia_math::Vec_ { x: -20000, y: -20000 })
            .context("popup park")?;

        // The id is provisional until the view ref resolves -- there is no
        // koid yet -- so it is minted from the content id, which is unique for
        // the life of the session, and never re-derived afterwards.
        let popup_id = TileId(format!("popup:{}", viewport_content_id.value));
        let rect = Rect { x: -20000, y: -20000, w: positioner.width, h: positioner.height };
        let scope = crate::scope::new_popup(&popup_id.0);
        let popup_scope = scope.to_handle();
        self.popups.surfaces.insert(
            popup_id.clone(),
            PopupSurface::new(
                transform_id,
                viewport_transform_id,
                viewport_content_id,
                control,
                owner_koid,
                anchor_koid,
                positioner,
                rect,
                shadow,
                scope,
            ),
        );
        self.popups.tree.insert_with(popup_id.clone(), parent.clone(), rect, positioner.sticky);
        watch_popup(popup_id.clone(), watcher, self.internal_sender.clone(), &popup_scope);
        // Attached above everything a moment ago; moved to its place in the
        // scene (over its parent, or under `overlay` for a raised toast)
        // now, from its first frame, since the hit list already reads it
        // there. Left on top until some later layout, a menu of a window
        // under a fullscreen one drew over it, and a toast over the launcher,
        // while presses went to what they covered.
        self.restack(false)?;
        // **Flatland acts only on `Present()`** (B12b's release rule, in a
        // second place). A `CreateViewport` that is never flushed never links,
        // so the child's `ChildViewWatcher.GetViewRef` never resolves, so the
        // popup is never placed and stays parked off-screen forever.
        //
        // Nothing else was going to do it: `is_dirtying` is B7's *metrics*
        // timeline and issues no present, and unlike `CreateToplevel` this
        // path does not lay out (a popup cannot be placed until its view
        // resolves, which is what needs the present). On device the popup
        // appeared the moment any unrelated input made the window manager
        // present for its own reasons -- which is why it looked like "it needs
        // a mouse nudge" rather than "it is waiting for a flush".
        self.queue_present();
        Ok(popup_id)
    }

    /// A popup's view resolved: it can be placed, injected into, and faded in.
    pub(crate) fn on_popup_view_ref(
        &mut self,
        popup_id: TileId,
        view_ref: ui_views::ViewRef,
    ) -> Result<(), Error> {
        if !self.popups.surfaces.contains_key(&popup_id) {
            return Ok(());
        }
        // A17: a popup has no title, decorations or preferred geometry; any
        // its runtime sent before this are discarded here, and the record now
        // lives until the popup is destroyed. Only for a popup that still
        // exists -- resolving a gone one would leave a live record nothing
        // ever forgets.
        if let Ok(koid) = view_ref.reference.as_handle_ref().koid() {
            let _ = self.views.resolve(koid.raw_koid());
        }
        let Some(popup) = self.popups.surfaces.get_mut(&popup_id) else { return Ok(()) };
        popup.view_ref = Some(view_ref);
        info!("A8: popup {popup_id} view resolved; placing, waiting for content");
        self.layout_popups()?;
        // **Deliberately no fade yet.** A view resolves when the client binds
        // it, which is several frames before it has drawn into it, and the
        // fade-in used to start here -- so the popup faded up around an *empty*
        // viewport and what appeared first was the desktop showing through the
        // hole in the shadow ring. `ContentHasPresented` is the honest signal.
        //
        // Armed with a deadline, because "never shown" is a worse failure than
        // "shown empty": an invisible popup is still in the hit list, so it
        // would silently eat presses.
        let sender = self.internal_sender.clone();
        let id = popup_id.clone();
        let scope = self
            .popups
            .surfaces
            .get(&popup_id)
            .map(|p| p.scope.to_handle())
            .unwrap_or_else(crate::scope::jobs);
        scope.spawn_local(async move {
            fasync::Timer::new(fasync::MonotonicDuration::from_millis(CONTENT_DEADLINE_MS)).await;
            let _ = sender.unbounded_send(MessageInternal::PopupContentPresented { popup_id: id });
        });
        Ok(())
    }

    /// The client has drawn its first frame (or the deadline expired). Fade in.
    pub(crate) fn on_popup_content_presented(&mut self, popup_id: TileId) -> Result<(), Error> {
        let Some(popup) = self.popups.surfaces.get_mut(&popup_id) else { return Ok(()) };
        if popup.shown || popup.dismissing {
            return Ok(());
        }
        popup.shown = true;
        info!("A8: popup {popup_id} has content; fading in");
        // D1/D2: opacity only -- D2's scale drives translation off the
        // transform origin, and a popup's origin is its anchor rather than its
        // centre, so a scaling popup slides out of the button that spawned it.
        self.animate_property(
            popup_id,
            crate::render::animate::PropertyKind::Opacity,
            0.0,
            1.0,
            crate::render::animate::Style::default(),
        );
        Ok(())
    }

    /// Re-place every live popup from its positioner and its parent's current
    /// origin. Called from `layout_tiles`, so a popup follows a window that
    /// moves for any reason at all.
    pub(crate) fn layout_popups(&mut self) -> Result<(), Error> {
        if self.popups.surfaces.is_empty() {
            return Ok(());
        }
        let work = self.root_rect();
        let geom = self.popups.shadow_geometry;
        let offset_y = self.chrome.shadow_offset_y;
        // Creation order, so a submenu is placed after -- and therefore
        // against the resolved origin of -- the menu it hangs from.
        let ids: Vec<TileId> = self.popups.tree.ids().cloned().collect();
        for id in ids {
            // **The anchor, not the parent.** They are the same surface for
            // every popup but a hosted one (A8 phase 4d), where the chain
            // hangs off the panel and the anchor is measured from the applet.
            let Some(anchor_koid) = self.popups.surfaces.get(&id).map(|p| p.anchor_koid) else {
                continue;
            };
            let Some((_, origin)) = self.resolve_parent(anchor_koid) else {
                // The anchor is not on screen (another workspace, or gone).
                // Placement is skipped; `interleave` drops it from the scene
                // and the dismissal paths take it away.
                continue;
            };
            let Some(popup) = self.popups.surfaces.get_mut(&id) else { continue };
            if popup.view_ref.is_none() {
                continue;
            }
            let rect = model::place(origin, &popup.positioner, work);
            popup.rect = rect;
            popup.apply_rect(&self.flatland, geom, offset_y)?;
            self.popups.tree.set_rect(&id, rect);
        }
        Ok(())
    }

    /// Serve `Popup.Reposition`.
    pub(crate) fn reposition_popup(
        &mut self,
        popup_id: &TileId,
        positioner: fwin::Positioner,
    ) -> Result<(), Error> {
        let Some(p) = decode_positioner(&positioner) else {
            warn!("A8: Reposition for {popup_id} refused: invalid positioner");
            return Ok(());
        };
        let Some(popup) = self.popups.surfaces.get(popup_id) else { return Ok(()) };
        if popup.dismissing {
            return Ok(());
        }
        // E5: stickiness is fixed at creation; a reposition carries it over
        // whatever the new table says, so the tree and the positioner agree.
        // SEC3 §4: and an installed applet's stays bounded.
        let p = if self.popups.installed_hosted.contains(&popup.owner_koid) {
            let display = self.display_rect();
            p.bounded_for_installed(display.w, display.h)
        } else {
            p
        };
        let Some(popup) = self.popups.surfaces.get_mut(popup_id) else { return Ok(()) };
        popup.positioner = Positioner { sticky: popup.positioner.sticky, ..p };
        popup.applied = None;
        self.layout_popups()?;
        self.queue_present();
        Ok(())
    }

    /// Begin dismissing `ids` and everything below them.
    ///
    /// A dismissed popup is **un-interactive immediately** -- forgotten by the
    /// hover tracker and the pointer router here, not when the fade lands --
    /// exactly as a closing window is (D2 SS9.4). Its resources go when the
    /// opacity tween reports done.
    pub(crate) fn dismiss_popups(
        &mut self,
        ids: &[TileId],
        cause: DismissCause,
    ) -> Result<(), Error> {
        let mut all: Vec<TileId> = Vec::new();
        for id in ids {
            for descendant in self.popups.tree.subtree(id) {
                if !all.contains(&descendant) {
                    all.push(descendant);
                }
            }
        }
        let mut any = false;
        for id in &all {
            let Some(popup) = self.popups.surfaces.get_mut(id) else { continue };
            if popup.dismissing {
                continue;
            }
            popup.dismissing = true;
            // **The client is told when the fade lands, not now.** Telling it
            // here makes it drop its view immediately, so its content vanishes
            // on frame one and the fade animates an empty rectangle -- the
            // closing half of the same defect as the fade-in above.
            self.forget_pointer_target(id);
            any = true;
            info!("A8: dismissing popup {id} on {}", cause.as_str());
            self.animate_property(
                id.clone(),
                crate::render::animate::PropertyKind::Opacity,
                1.0,
                0.0,
                crate::render::animate::Style::default(),
            );
        }
        if any {
            self.queue_present();
        }
        Ok(())
    }

    /// Release `ids` outright: Flatland resources, model entries, channel.
    ///
    /// `notify` is false when the *client* closed the channel -- it already
    /// knows, and an `OnDismissed` into a closing channel is noise.
    pub(crate) fn destroy_popups(&mut self, ids: &[TileId], notify: bool) -> Result<(), Error> {
        let mut all: Vec<TileId> = Vec::new();
        for id in ids {
            for descendant in self.popups.tree.subtree(id) {
                if !all.contains(&descendant) {
                    all.push(descendant);
                }
            }
        }
        for id in &all {
            let Some(popup) = self.popups.surfaces.remove(id) else { continue };
            // A17: the popup's view is gone.
            if let Some(koid) =
                popup.view_ref.as_ref().and_then(|v| v.reference.as_handle_ref().koid().ok())
            {
                self.forget_view(koid.raw_koid());
            }
            if notify && !popup.dismissing {
                popup.notify_dismissed();
            }
            // B12a SS9.1: `RemoveChild` naming a child that is not attached
            // closes the whole Flatland session. A popup is never detached by
            // the parking sweep (it is dismissed first), so this is
            // unconditional -- but it is detached **before** being released,
            // which is C6's own defect: `ReleaseTransform` only destroys a
            // transform once nothing references it, so releasing an attached
            // one leaves it on screen rendering its last frame forever.
            let _ = self.flatland.remove_child(&self.viewports_transform_id, &popup.transform_id);
            popup.release_resources(&self.flatland);
            self.popups.tree.remove(id);
            self.forget_pointer_target(id);
            self.motion.tweener.cancel_window(id);
        }
        if !all.is_empty() {
            // The scene order holds only what is attached (the hit list
            // skips an id it cannot find, but the order stays the scene's).
            self.motion.stack.retain(|id| !all.contains(id));
            self.queue_present();
        }
        Ok(())
    }

    /// What a press at `(x, y)` dismisses, if anything. One comparison per
    /// press: G4 made the window manager the pointer authority, so "is this
    /// outside the chain" is arithmetic rather than a Wayland-style grab.
    pub(crate) fn dismiss_popups_for_press(
        &mut self,
        target: &crate::render::hover::HoverTarget,
    ) -> Result<(), Error> {
        if self.popups.surfaces.is_empty() {
            return Ok(());
        }
        // What the press landed on, as the hit list resolved it -- not the
        // popups' own rectangles, since a window, a raised toast or an
        // `overlay` surface can be in front of a popup there.
        let hit = match target {
            crate::render::hover::HoverTarget::Body(id) => Some(id),
            _ => None,
        };
        let doomed = self.popups.tree.dismiss_for_hit(hit);
        if doomed.is_empty() {
            return Ok(());
        }
        self.dismiss_popups(&doomed, DismissCause::PressOutside)
    }

    /// Dismiss every chain hanging off `surface`. The trigger for a parent
    /// dying, losing focus, being dragged, animating, or leaving the workspace.
    pub(crate) fn dismiss_popups_of(
        &mut self,
        surface: &TileId,
        cause: DismissCause,
    ) -> Result<(), Error> {
        if self.popups.surfaces.is_empty() {
            return Ok(());
        }
        let doomed = self.popups.tree.chains_rooted_at(surface);
        if doomed.is_empty() {
            return Ok(());
        }
        self.dismiss_popups(&doomed, cause)
    }

    /// Dismiss everything the user's "elsewhere" gestures may: Escape, and a
    /// workspace switch. **E5:** a sticky popup is not in that set -- a toast
    /// must outlive both -- so this is every non-sticky popup, not every
    /// popup. A sticky popup under a normal one still goes with its parent's
    /// subtree.
    pub(crate) fn dismiss_all_popups(&mut self, cause: DismissCause) -> Result<(), Error> {
        if self.popups.surfaces.is_empty() {
            return Ok(());
        }
        let all = self.popups.tree.non_sticky_ids();
        if all.is_empty() {
            return Ok(());
        }
        self.dismiss_popups(&all, cause)
    }

    pub(crate) fn has_popups(&self) -> bool {
        self.popups.surfaces.values().any(|p| !p.dismissing)
    }

    /// Popups as pointer targets, topmost first.
    ///
    /// `WindowMode::Tiled` + `DecorationMode::None` is already the encoding of
    /// "the window manager owns no pixels in this rect", so `classify_window`
    /// can only answer `Body` and `hover.rs` needs no new branch. E1's finding,
    /// reused whole.
    /// A popup as a pointer hit target, if `id` names one whose view has
    /// resolved and that is not on its way out. Behind the curtain only a
    /// chain hanging from the greeter is: a toast survives a lock (it is
    /// sticky, and the applet would only ask to open it again), and the
    /// curtain's fill covers it -- or, with the greeter gone, covers
    /// everything -- so it must not take a press either.
    pub(crate) fn popup_hit_window(
        &self,
        id: &TileId,
        curtain: crate::curtain::Curtain,
    ) -> Option<crate::render::hover::HitWindow> {
        let popup = self.popups.surfaces.get(id)?;
        if popup.dismissing || popup.view_ref.is_none() {
            return None;
        }
        // The chain walk only behind the curtain: this runs per mouse sample.
        let allowed = curtain.allows_popup(false)
            || self
                .popups
                .tree
                .root_of(id)
                .and_then(|root| self.shell.surfaces.get(self.shell_child_name_of(&root)?))
                .is_some_and(|s| s.spec.greeter);
        if !allowed {
            return None;
        }
        Some(crate::render::hover::HitWindow::new(
            id.clone(),
            self.popups.tree.rect_of(id)?,
            crate::layout::WindowMode::Tiled,
            crate::render::decorations::DecorationMode::None,
        ))
    }

    pub(crate) fn live_popup_ids(&self) -> Vec<TileId> {
        self.popups
            .surfaces
            .iter()
            .filter(|(_, p)| !p.dismissing && p.view_ref.is_some())
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(crate) fn popup_view_ref(&self, id: &TileId) -> Option<ui_views::ViewRef> {
        self.popups
            .surfaces
            .get(id)
            .and_then(|p| p.view_ref.as_ref())
            .and_then(|vr| fuchsia_scenic::duplicate_view_ref(vr).ok())
    }

    /// The popups drawn (and hit) just under the `overlay` band rather than
    /// with their parent (`layout::shell::stack_order`): a **sticky popup of
    /// a `top`-band shell surface** -- a toast, which hangs off the panel --
    /// so a notification shows over a fullscreen window. A window's sticky
    /// popup is not raised, so no application draws over a fullscreen window
    /// this way, and neither does an installed app's applet: its popups are
    /// never sticky (`Positioner::bounded_for_installed`, SEC3 §4, applied in
    /// `bound_popup`).
    pub(crate) fn raised_popups(&self) -> Vec<TileId> {
        self.popups.tree.sticky_children(|parent| {
            self.shell_child_name_of(parent)
                .and_then(|name| self.shell.surfaces.get(name))
                .is_some_and(|s| s.spec.layer() == crate::layout::stacking::Layer::Top)
        })
    }

    /// C17: the content opacity of every popup and toggleable shell surface
    /// (the launcher), linear, from `popup.opacity`.
    pub(crate) fn popup_opacity(&self) -> f32 {
        self.config.popup.opacity.clamp(0.0, 1.0)
    }

    /// C17: re-apply `popup.opacity` to every live popup and toggleable shell
    /// surface after a configuration change.
    pub(crate) fn reapply_popup_opacity(&mut self) -> Result<(), Error> {
        let a = self.popup_opacity();
        for popup in self.popups.surfaces.values() {
            self.flatland
                .set_opacity(&popup.viewport_transform_id, a)
                .context("popup content opacity")?;
        }
        for spec in self.config.shell_surfaces.iter().filter(|s| s.toggle) {
            let name = crate::layout::shell::child_name(spec);
            if let Some(surface) = self.shell.surfaces.get(&name) {
                self.flatland
                    .set_opacity(&surface.viewport_transform_id, a)
                    .context("toggle content opacity")?;
            }
        }
        self.inspect.record_popup_opacity(a);
        Ok(())
    }

    /// Apply a popup's fade value, and release it when a fade-out lands.
    ///
    /// Completion is keyed on the opacity tick because opacity is the only
    /// property a popup animates -- which is why D2b SS14.12's "signal on a
    /// step that actually moves" hazard cannot arise here.
    pub(crate) fn apply_popup_opacity(
        &mut self,
        id: &TileId,
        value: f32,
        done: bool,
    ) -> Result<(), Error> {
        let Some(popup) = self.popups.surfaces.get(id) else { return Ok(()) };
        let dismissing = popup.dismissing;
        let transform_id = popup.transform_id;
        let linear = crate::render::color::perceptual_to_linear_alpha(value.clamp(0.0, 1.0));
        self.flatland.set_opacity(&transform_id, linear).context("popup SetOpacity")?;
        if done && dismissing {
            // Now the pixels are gone, so dropping the client's view costs
            // nothing visible.
            if let Some(popup) = self.popups.surfaces.get(id) {
                popup.notify_dismissed();
            }
            self.destroy_popups(std::slice::from_ref(&id), /*notify=*/ false)?;
        }
        Ok(())
    }
}

fn decode_positioner(p: &fwin::Positioner) -> Option<Positioner> {
    let rect = p.anchor_rect?;
    let size = p.size?;
    let out = Positioner {
        anchor_rect: Rect { x: rect.x as i32, y: rect.y as i32, w: rect.width, h: rect.height },
        width: size.width,
        height: size.height,
        anchor: decode_anchor(p.anchor.unwrap_or(fwin::PopupAnchor::BottomLeft)),
        gravity: decode_gravity(p.gravity.unwrap_or(fwin::PopupGravity::BottomRight)),
        offset_x: p.offset.map(|o| o.x).unwrap_or(0),
        offset_y: p.offset.map(|o| o.y).unwrap_or(0),
        adjust: p
            .constraint_adjustment
            .map(|c| model::Adjust::from_bits(c.bits()))
            .unwrap_or(model::Adjust::MENU),
        sticky: p.sticky.unwrap_or(false),
    };
    out.is_valid().then_some(out)
}

fn decode_anchor(a: fwin::PopupAnchor) -> model::Corner {
    use model::Corner as C;
    match a {
        fwin::PopupAnchor::Center => C::Center,
        fwin::PopupAnchor::Top => C::Top,
        fwin::PopupAnchor::Bottom => C::Bottom,
        fwin::PopupAnchor::Left => C::Left,
        fwin::PopupAnchor::Right => C::Right,
        fwin::PopupAnchor::TopLeft => C::TopLeft,
        fwin::PopupAnchor::BottomLeft => C::BottomLeft,
        fwin::PopupAnchor::TopRight => C::TopRight,
        fwin::PopupAnchor::BottomRight => C::BottomRight,
    }
}

fn decode_gravity(g: fwin::PopupGravity) -> model::Corner {
    use model::Corner as C;
    match g {
        fwin::PopupGravity::Center => C::Center,
        fwin::PopupGravity::Top => C::Top,
        fwin::PopupGravity::Bottom => C::Bottom,
        fwin::PopupGravity::Left => C::Left,
        fwin::PopupGravity::Right => C::Right,
        fwin::PopupGravity::TopLeft => C::TopLeft,
        fwin::PopupGravity::BottomLeft => C::BottomLeft,
        fwin::PopupGravity::TopRight => C::TopRight,
        fwin::PopupGravity::BottomRight => C::BottomRight,
    }
}

/// Pump one popup's `Popup` request stream, and report the channel closing.
///
/// A closed channel is a **destroy**, not a dismissal: the client already
/// knows, so no `OnDismissed` is owed and none is sent.
pub(crate) fn serve_popup(
    popup_id: TileId,
    stream: fwin::PopupRequestStream,
    internal_sender: UnboundedSender<MessageInternal>,
    scope: &fasync::ScopeHandle,
) {
    scope.spawn_local(async move {
        let mut stream = stream;
        loop {
            match stream.try_next().await {
                Ok(Some(fwin::PopupRequest::Reposition { positioner, .. })) => {
                    if internal_sender
                        .unbounded_send(MessageInternal::PopupReposition {
                            popup_id: popup_id.clone(),
                            positioner,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(Some(fwin::PopupRequest::Dismiss { .. })) => {
                    if internal_sender
                        .unbounded_send(MessageInternal::PopupDismissRequested {
                            popup_id: popup_id.clone(),
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    info!("A8: popup {popup_id} channel error: {e:?}");
                    break;
                }
            }
        }
        let _ = internal_sender.unbounded_send(MessageInternal::PopupClosed { popup_id });
    });
}

/// Watch a popup's view: resolve its `ViewRef`, then report its death.
///
/// Pumped in a loop rather than awaited once -- B8's ghost defect (an A5
/// amendment): `GetStatus` is a hanging get that fires only on *change*, so a
/// single await can only ever observe the first status and a client that dies
/// later is never noticed.
pub(crate) fn watch_popup(
    popup_id: TileId,
    watcher: ui_comp::ChildViewWatcherProxy,
    internal_sender: UnboundedSender<MessageInternal>,
    scope: &fasync::ScopeHandle,
) {
    scope.spawn_local(async move {
        match watcher.get_view_ref().await {
            Ok(view_ref) => {
                if internal_sender
                    .unbounded_send(MessageInternal::PopupViewRef {
                        popup_id: popup_id.clone(),
                        view_ref,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Err(e) => {
                warn!("A8: get_view_ref failed for popup {popup_id}: {e:?}");
                let _ = internal_sender.unbounded_send(MessageInternal::PopupClosed { popup_id });
                return;
            }
        }
        let mut announced = false;
        loop {
            match watcher.get_status().await {
                Ok(_) => {
                    // The only status Flatland reports is
                    // `CONTENT_HAS_PRESENTED`, so the first reply *is* the
                    // client's first frame. Announced once; the loop continues
                    // because its real job is noticing the channel close.
                    if !announced {
                        announced = true;
                        if internal_sender
                            .unbounded_send(MessageInternal::PopupContentPresented {
                                popup_id: popup_id.clone(),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                Err(e) => {
                    info!("A8: popup {popup_id} died (channel closed): {e:?}");
                    let _ =
                        internal_sender.unbounded_send(MessageInternal::PopupClosed { popup_id });
                    break;
                }
            }
        }
    });
}

/// Why a popup went away, for the log line that is the only way to tell these
/// apart on device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DismissCause {
    PressOutside,
    Escape,
    ParentGone,
    ParentUnfocused,
    ParentMoved,
    WorkspaceSwitch,
    /// The client asked, because a menu item was chosen or the button that
    /// opened it was clicked again. The only cause the *client* originates,
    /// and the reason `Popup.Dismiss` exists: a client that closes a popup by
    /// dropping its view leaves nothing to fade.
    ClientRequest,
}

impl DismissCause {
    pub fn as_str(self) -> &'static str {
        match self {
            DismissCause::PressOutside => "a press outside the chain",
            DismissCause::Escape => "Escape",
            DismissCause::ParentGone => "its parent going away",
            DismissCause::ParentUnfocused => "its parent losing focus",
            DismissCause::ParentMoved => "its parent being dragged or animated",
            DismissCause::WorkspaceSwitch => "a workspace switch",
            DismissCause::ClientRequest => "the client asking",
        }
    }
}

impl PopupSurface {
    pub(crate) fn new(
        transform_id: ui_comp::TransformId,
        viewport_transform_id: ui_comp::TransformId,
        viewport_content_id: ui_comp::ContentId,
        control: fwin::PopupControlHandle,
        owner_koid: u64,
        anchor_koid: u64,
        positioner: Positioner,
        rect: Rect,
        shadow: Option<WindowShadow>,
        scope: fasync::Scope,
    ) -> Self {
        Self {
            transform_id,
            viewport_transform_id,
            viewport_content_id,
            view_ref: None,
            shadow,
            control,
            owner_koid,
            anchor_koid,
            positioner,
            rect,
            applied: None,
            dismissing: false,
            shown: false,
            scope,
        }
    }

    /// Tell the client it was dismissed. One-shot: the window manager closes
    /// the channel straight afterwards, which is what makes a dismissal
    /// impossible to miss.
    pub(crate) fn notify_dismissed(&self) {
        use fidl::endpoints::ControlHandle;
        let _ = self.control.send_on_dismissed();
        self.control.shutdown();
    }

    pub(crate) fn release_resources(&self, flatland: &ui_comp::FlatlandProxy) {
        if let Some(shadow) = self.shadow.as_ref() {
            shadow.release_resources(flatland);
        }
        let _ = flatland.release_viewport(&self.viewport_content_id);
        let _ = flatland.release_transform(&self.viewport_transform_id);
        let _ = flatland.release_transform(&self.transform_id);
    }

    /// Apply this popup's rect to Flatland: position on the root, size on the
    /// viewport, and the shadow's nine-patch around it.
    pub(crate) fn apply_rect(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        geom: crate::render::shadow::ShadowGeometry,
        shadow_offset_y: i32,
    ) -> Result<(), Error> {
        if self.applied == Some(self.rect) {
            return Ok(());
        }
        flatland
            .set_translation(
                &self.transform_id,
                &fidl_fuchsia_math::Vec_ { x: self.rect.x, y: self.rect.y },
            )
            .context("popup SetTranslation")?;
        flatland
            .set_viewport_properties(
                &self.viewport_content_id,
                &ui_comp::ViewportProperties {
                    logical_size: Some(fidl_fuchsia_math::SizeU {
                        width: self.rect.w.max(1),
                        height: self.rect.h.max(1),
                    }),
                    ..Default::default()
                },
            )
            .context("popup SetViewportProperties")?;
        if let Some(shadow) = self.shadow.as_mut() {
            // The shadow is a child of the popup's root, so it is placed in
            // local coordinates -- the rect's own origin is already carried by
            // the translation above.
            let local = Rect { x: 0, y: 0, w: self.rect.w, h: self.rect.h };
            shadow.set_rect(flatland, local, geom, shadow_offset_y)?;
        }
        self.applied = Some(self.rect);
        Ok(())
    }
}
