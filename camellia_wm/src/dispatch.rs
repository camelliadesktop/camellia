// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The message loop's families. `handle_message_inner` (in `wm.rs`) routes
//! each `MessageInternal` here by what it is about; every arm is unchanged
//! from the single 750-line match it came from (A21 step 5). A new message is
//! added to one family's match and to that family's route, and the compiler
//! forces the route: `handle_message_inner`'s match stays exhaustive.

use anyhow::{Context, Error};
use fidl::endpoints::RequestStream;
use fidl_camellia_window as fwin;
use fuchsia_async as fasync;

use log::{error, info, warn};

use crate::run_tile_controller_request_stream;
use crate::wm::*;

impl CamelliaWm {
    /// Element lifecycle: a view presented, dismissed or dead, its ViewRef, its
    /// geometry and keyboard listener, its first frame.
    pub(crate) async fn handle_views(&mut self, message: MessageInternal) -> Result<(), Error> {
        match message {
            MessageInternal::GraphicalPresenterPresentView {
                view_spec,
                annotation_controller,
                view_controller_request_stream,
                responder,
            } => {
                let component_url = extract_component_url(&view_spec);
                let element = extract_element_name(&view_spec);
                let app_id = extract_app_id(&view_spec);
                let initial_window_state = extract_initial_window_state(&view_spec);
                // Read before `view_spec.viewport_creation_token` is moved out
                // below, or this borrows a partially-moved value.
                let title = extract_title(&view_spec);
                // C6: the launcher's declaration, if it made one. When it is
                // `Csd` no title tile is allocated below at all.
                let decorations = extract_decorations(&view_spec).unwrap_or_default();
                let viewport_creation_token = match view_spec.viewport_creation_token {
                    Some(token) => token,
                    None => {
                        warn!(
                            "Client attempted to present Gfx component but only Flatland is \
                             supported."
                        );
                        return Ok(());
                    }
                };

                // If element_manager attached a ViewController, latch
                // its control_handle so we can dismiss the view later
                // (e.g. from the close button).
                let view_controller =
                    view_controller_request_stream.as_ref().map(|s| s.control_handle());

                let new_tile_id = self
                    .create_child_tile(
                        viewport_creation_token,
                        component_url.clone(),
                        app_id,
                        title,
                        decorations,
                        view_controller,
                    )
                    .await?;
                if let Some(tile) = self.tiles.get_mut(&new_tile_id) {
                    tile.element = element;
                }

                // A6: stash an app-suggested initial window state; applied
                // when the tile enters the model (unless a saved state wins).
                if let Some(state) = initial_window_state {
                    self.lifecycle.pending_initial_state.insert(new_tile_id.clone(), state);
                }

                // A window whose rect is remembered can be laid out now, with
                // no wait for its view or its preferred size. It goes in
                // through `insert_tile_with_saved_geometry` like the other two
                // saved-state sites: this used to call `model.insert` itself,
                // which is the **only** way into the layout that skipped
                // `insert_tile_to_model` -- and with it D2's open transition,
                // so a remembered window appeared with no fade at all.
                let mut has_saved_state = false;
                if let Some(ref url) = component_url {
                    if self.load_saved_window_state(url).is_some() {
                        // A6: an app-suggested initial state loses to a
                        // rect the user actually left the window at.
                        self.lifecycle.pending_initial_state.remove(&new_tile_id);
                        self.insert_tile_with_saved_geometry(&new_tile_id)?;
                        has_saved_state = true;
                    }
                }

                if !has_saved_state {
                    info!(
                        "PresentView: no saved state for {:?}, postponing layout until view_ref resolves or preferred geometry is registered",
                        new_tile_id
                    );
                    self.queue_present();
                }

                if let Some(view_controller_request_stream) = view_controller_request_stream {
                    view_controller_request_stream
                        .control_handle()
                        .send_on_presented()
                        .context("send_on_presented")?;
                    let tile_scope = self
                        .tiles
                        .get(&new_tile_id)
                        .map(|t| t.scope.to_handle())
                        .unwrap_or_else(crate::scope::services);
                    run_tile_controller_request_stream(
                        new_tile_id,
                        view_controller_request_stream,
                        self.internal_sender.clone(),
                        &tile_scope,
                    );
                }

                let _ = annotation_controller;

                if let Err(e) = responder.send(Ok(())) {
                    error!("Failed to send response for GraphicalPresenter.PresentView(): {}", e);
                }

                Ok(())
            }
            MessageInternal::DismissClient { tile_id, control_handle } => {
                control_handle.shutdown_with_epitaph(Ok(()));
                if !self.tiles.contains_key(&tile_id) {
                    info!("Tile already removed when client requested dismiss: {tile_id}");
                } else {
                    self.inspect.record_closed("vanished");
                    self.remove_tile(&tile_id).context("DismissClient remove_tile")?;
                }
                Ok(())
            }
            MessageInternal::ClientDied { tile_id } => {
                if !self.tiles.contains_key(&tile_id) {
                    info!("Tile already removed when client died: {tile_id}");
                } else {
                    self.inspect.record_closed("vanished");
                    self.remove_tile(&tile_id).context("ClientDied remove_tile")?;
                }
                Ok(())
            }
            MessageInternal::ReceivedClientViewRef { tile_id, view_ref } => {
                // Store a duplicate so we can get its koid later.
                let mut koid_opt = None;
                if let Some(tile) = self.tiles.get_mut(&tile_id) {
                    let dup = fuchsia_scenic::duplicate_view_ref(&view_ref).ok();
                    if let Some(ref d) = dup {
                        if let Ok(koid) = d.reference.as_handle_ref().koid() {
                            koid_opt = Some(koid.raw_koid());
                        }
                    }
                    tile.view_ref = dup;
                }
                if let Some(koid) = koid_opt {
                    // A17: everything the client sent before its view resolved,
                    // handed over once.
                    let parked = self.views.resolve(koid);
                    // C1b: a title that arrived before this view resolved.
                    if let Some(raw) = parked.title {
                        let title = sanitize_client_title(&raw);
                        self.apply_client_title(&tile_id, title)?;
                    }
                    // C6: and a decoration declaration, same race, same remedy.
                    if let Some(mode) = parked.decorations {
                        self.apply_decorations(&tile_id, mode)?;
                    }
                    if let Some((width, height)) = parked.geometry {
                        // A8 phase 2a: a spawned toplevel was already sized and
                        // cascaded off its parent by `create_toplevel`, before
                        // its viewport existed. Restoring the *application's*
                        // saved rect here would stomp that placement and put
                        // every window of the app on top of the same one.
                        let spawned = self.lifecycle.toplevel_owner.contains_key(&tile_id);
                        let has_saved_state = !spawned
                            && self
                                .tiles
                                .get(&tile_id)
                                .and_then(|t| t.component_url.as_ref())
                                .and_then(|url| self.load_saved_window_state(url))
                                .is_some();
                        if has_saved_state {
                            info!(
                                "Applying pending geometry: ignoring size {}x{} for newly resolved tile {:?} because saved state exists",
                                width, height, tile_id
                            );
                            self.insert_tile_with_saved_geometry(&tile_id)?;
                        } else {
                            info!(
                                "Applying pending geometry ({}x{}) for newly resolved tile {:?}",
                                width, height, tile_id
                            );
                            self.apply_preferred_size(&tile_id, width, height)?;
                        }
                    } else {
                        // No pending geometry yet. Wait to see if one is registered within a short timeout.
                        if !self.model.contains(&tile_id) {
                            info!(
                                "ReceivedClientViewRef: tile {:?} is not in model and has no pending geometry; starting 100ms timeout",
                                tile_id
                            );
                            let sender = self.internal_sender.clone();
                            let tile_id_clone = tile_id.clone();
                            let scope = self
                                .tiles
                                .get(&tile_id)
                                .map(|t| t.scope.to_handle())
                                .unwrap_or_else(crate::scope::jobs);
                            scope.spawn_local(async move {
                                fasync::Timer::new(fasync::MonotonicDuration::from_millis(100))
                                    .await;
                                let _ = sender.unbounded_send(
                                    MessageInternal::MaybeInsertDefaultTile {
                                        tile_id: tile_id_clone,
                                    },
                                );
                            });
                        }
                    }
                }
                self.focus_tile_by_id(&tile_id);
                Ok(())
            }
            MessageInternal::MaybeInsertDefaultTile { tile_id } => {
                if self.tiles.contains_key(&tile_id) && !self.model.contains(&tile_id) {
                    info!(
                        "MaybeInsertDefaultTile: no preferred geometry received within timeout, inserting tile {:?} with default size",
                        tile_id
                    );
                    self.insert_tile_to_model(&tile_id);
                    self.layout_tiles()?;
                    self.queue_present();
                    self.focus_tile_by_id(&tile_id);
                }
                Ok(())
            }
            MessageInternal::RegisterPreferredGeometry { view_ref_koid, width, height } => {
                // G1: a client asks in **its own** logical units -- 800x600
                // means 800x600 of what it draws -- so the window it gets is
                // that many device pixels at the desktop's scale.
                let (width, height) = (self.ui_scale.px(width), self.ui_scale.px(height));
                let mut found_tile_id = None;
                for (tile_id, tile) in &self.tiles {
                    if let Some(ref vr) = tile.view_ref {
                        if let Ok(koid) = vr.reference.as_handle_ref().koid() {
                            if koid.raw_koid() == view_ref_koid {
                                found_tile_id = Some(tile_id.clone());
                                break;
                            }
                        }
                    }
                }
                // A17: no "the only unresolved tile" fallback. It handed a
                // popup's or a toast's size to whichever application happened
                // to be launching; parking below plus apply-on-resolve
                // (`ReceivedClientViewRef`) already covers the race it was
                // written for.
                if let Some(tile_id) = found_tile_id {
                    // A8 phase 2a: a spawned toplevel was placed at spawn time
                    // and does not share the application's saved rect (see
                    // `save_window_state`). This is the site the first FEMU
                    // pass actually hit; the other one below carries the same
                    // rule, and both are needed -- two call sites, one policy.
                    let spawned = self.lifecycle.toplevel_owner.contains_key(&tile_id);
                    let has_saved_state = !spawned
                        && self
                            .tiles
                            .get(&tile_id)
                            .and_then(|t| t.component_url.as_ref())
                            .and_then(|url| self.load_saved_window_state(url))
                            .is_some();
                    if has_saved_state {
                        info!(
                            "RegisterPreferredGeometry: ignoring preferred size {}x{} for tile {:?} because saved state exists",
                            width, height, tile_id
                        );
                        self.insert_tile_with_saved_geometry(&tile_id)?;
                    } else {
                        info!(
                            "RegisterPreferredGeometry: applying size {}x{} immediately for tile {:?}",
                            width, height, tile_id
                        );
                        self.apply_preferred_size(&tile_id, width, height)?;
                    }
                } else {
                    // A17: parked until the koid resolves. A popup's or shell
                    // surface's registration is discarded when *its* view
                    // resolves (only a window has a preferred geometry), and
                    // the client runtime no longer sends one for them.
                    match self.views.park(view_ref_koid, |p| p.geometry = Some((width, height))) {
                        crate::view_registry::ParkOutcome::AlreadyResolved => log::debug!(
                            "RegisterPreferredGeometry: koid {view_ref_koid} is not a window; ignored"
                        ),
                        outcome => {
                            info!(
                                "RegisterPreferredGeometry: view_ref_koid {} not resolved yet; queueing size {}x{}",
                                view_ref_koid, width, height
                            );
                            Self::log_park_eviction("RegisterPreferredGeometry", outcome);
                        }
                    }
                }
                Ok(())
            }
            MessageInternal::RegisterKeyboardListener { view_ref_koid, listener } => {
                info!("Registered client keyboard listener for koid {:?}", view_ref_koid);
                let raw = view_ref_koid.raw_koid();
                if !self.kbd.client_listeners.contains_key(&view_ref_koid)
                    && !self.views.is_resolved(raw)
                {
                    let unresolved = self
                        .kbd
                        .client_listeners
                        .keys()
                        .filter(|k| !self.views.is_resolved(k.raw_koid()))
                        .count();
                    if unresolved >= crate::view_registry::MAX_UNRESOLVED {
                        if let Some(&evict) = self
                            .kbd
                            .client_listeners
                            .keys()
                            .find(|k| !self.views.is_resolved(k.raw_koid()))
                        {
                            self.kbd.client_listeners.remove(&evict);
                            warn!(
                                "RegisterKeyboardListener: {} unresolved listeners already parked; evicted {:?}",
                                crate::view_registry::MAX_UNRESOLVED,
                                evict
                            );
                        }
                    }
                }
                self.kbd.client_listeners.insert(view_ref_koid, listener);
                Ok(())
            }
            MessageInternal::TileContentPresented { tile_id } => {
                self.on_tile_content_presented(&tile_id)
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_views", other.kind())),
        }
    }

    /// The legacy `fuchsia.session.window.Manager` verbs.
    pub(crate) async fn handle_legacy_manager(
        &mut self,
        message: MessageInternal,
    ) -> Result<(), Error> {
        match message {
            MessageInternal::WindowManagerListViews { responder } => {
                let views = self.list_views();
                if let Err(e) = responder.send(&views) {
                    error!("Failed to send response for window.Manager.List(): {}", e);
                }
                Ok(())
            }
            MessageInternal::WindowManagerSetOrder { old_position, new_position, responder } => {
                self.set_tile_order(old_position, new_position)?;
                self.queue_present();
                if let Err(e) = responder.send() {
                    error!("Failed to send response for window.Manager.SetOrder(): {}", e);
                }
                Ok(())
            }
            MessageInternal::WindowManagerCycle { responder } => {
                self.cycle_tiles()?;
                self.queue_present();
                if let Err(e) = responder.send() {
                    error!("Failed to send response for window.Manager.Cycle(): {}", e);
                }
                Ok(())
            }
            MessageInternal::WindowManagerFocusView { position, responder } => {
                self.focus_position(position);
                if let Err(e) = responder.send() {
                    error!("Failed to send response for window.Manager.Focus(): {}", e);
                }
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_legacy_manager", other.kind())),
        }
    }

    /// Pointer, mouse, keyboard and Scenic focus.
    pub(crate) async fn handle_input(&mut self, message: MessageInternal) -> Result<(), Error> {
        match message {
            MessageInternal::PointerMove { x, y } => {
                self.note_input();
                // D7 design decision 3: the touch pump carries no device
                // timestamp, so arrival time stands in. The resampler is
                // agnostic to which clock stamped a sample, as long as one
                // clock stamped all of them.
                self.pointer.pointer_ring.push(crate::render::resample::PointerSample::new(
                    zx::MonotonicInstant::get().into_nanos(),
                    x,
                    y,
                ));
                self.on_pointer_move(x, y)?;
                Ok(())
            }
            MessageInternal::PointerButton { button, pressed, x, y } => {
                self.note_input();
                self.on_pointer_button(button, pressed, x, y)?;
                Ok(())
            }

            MessageInternal::MouseSample(sample) => {
                // U5: the mouse is activity too -- its samples arrive here,
                // not as `PointerMove`/`PointerButton`.
                self.note_input();
                // F3: a sample that wakes the screen, and the click it may
                // begin, reach nothing.
                if self.screen_pointer(sample.pressed_mask != 0)? {
                    return Ok(());
                }
                let result = self.handle_mouse_sample(sample).await;
                // T2: published after the handler, so "the WM shows the
                // pointer at (x, y)" means "the WM has acted on that sample".
                self.inspect.record_mouse_sample(
                    sample.x as i32,
                    sample.y as i32,
                    sample.pressed_mask,
                );
                result
            }
            MessageInternal::MouseDeviceInfo { info } => {
                info!(
                    "G4: mouse device {:?} announced ({} buttons)",
                    info.id,
                    info.buttons.as_ref().map(|b| b.len()).unwrap_or(0)
                );
                self.pointer.interposer.set_device_info(info);
                Ok(())
            }
            MessageInternal::KeyEvent { event, responder } => {
                let result = self.process_key_event(event, responder);
                // T2: counted once the event is handled, success or not.
                self.inspect.record_key();
                result?;
                Ok(())
            }
            MessageInternal::FocusChanged { focus_chain, responder } => {
                let _ = responder.send();
                if let Some(ref chain) = focus_chain.focus_chain {
                    let mut found_tile_id = None;
                    for view_ref in chain.iter().rev() {
                        if let Ok(koid) = view_ref.reference.as_handle_ref().koid() {
                            for (tile_id, tile) in &self.tiles {
                                if let Some(ref tile_vr) = tile.view_ref {
                                    if let Ok(tile_koid) = tile_vr.reference.as_handle_ref().koid()
                                    {
                                        if tile_koid == koid {
                                            found_tile_id = Some(tile_id.clone());
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        if found_tile_id.is_some() {
                            break;
                        }
                    }
                    if let Some(tile_id) = found_tile_id {
                        if self.model.focused() != Some(&tile_id) {
                            info!("Focus chain update → focusing {tile_id}");
                            self.model.focus(tile_id);
                            if let Err(e) = self.redraw_chrome() {
                                error!(
                                    "redraw_chrome after focus chain listener update failed: {e}"
                                );
                            }
                        }
                    }

                    // Keyboard-first interposer: the WM must always own Scenic
                    // focus, because input3 only notifies the focused leaf -- not
                    // ancestors (confirmed by the Option A spike: once a child
                    // held focus, the WM and the child both went keyboard-dead).
                    // Whenever focus lands on anything other than our own root,
                    // pull it straight back. Unconditional -- not gated on
                    // recognizing the tile -- so a child whose view_ref we have
                    // not recorded yet, or any transient system view, cannot trap
                    // focus and permanently kill the keyboard (the original bug).
                    let leaf_koid =
                        chain.last().and_then(|vr| vr.reference.as_handle_ref().koid().ok());
                    let wm_koid = self.wm_view_ref.reference.as_handle_ref().koid().ok();
                    if leaf_koid.is_some() && leaf_koid != wm_koid {
                        if let Ok(dup) = fuchsia_scenic::duplicate_view_ref(&self.wm_view_ref) {
                            let result = self.view_focuser.request_focus(dup);
                            crate::scope::jobs().spawn_local(async move {
                                match result.await {
                                    Ok(Ok(())) => {}
                                    Ok(Err(e)) => {
                                        warn!("request_focus back to WM root rejected: {e:?}")
                                    }
                                    Err(e) => {
                                        warn!("request_focus back to WM root FIDL error: {e:?}")
                                    }
                                }
                            });
                        }
                    }
                }
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_input", other.kind())),
        }
    }

    /// The present pipeline: frame credits, chrome buffer releases, the dock's
    /// auto-hide clock.
    pub(crate) async fn handle_frame(&mut self, message: MessageInternal) -> Result<(), Error> {
        match message {
            MessageInternal::FlatlandOnNextFrameBegin {
                additional_credits,
                future_presentation_times,
            } => {
                let now = zx::MonotonicInstant::get().into_nanos();
                let decision = self.present_sched.on_credits(
                    additional_credits,
                    &future_presentation_times,
                    now,
                );
                self.metrics.on_credits(self.present_sched.credits());
                // Fires every frame -- keep at debug so it does not flood INFO.
                log::debug!(
                    "OnNextFrameBegin +{additional_credits} credits → {} (pending={})",
                    self.present_sched.credits(),
                    self.present_sched.needs_present()
                );
                self.apply_present_decision(decision);
                Ok(())
            }
            MessageInternal::ChromeTileBufferReleased { id, index } => {
                if let Some(tile) = self.visuals.chrome_tiles.get_mut(&id) {
                    tile.release_buffer(index);
                }
                Ok(())
            }
            MessageInternal::AutohideTick { name, deadline_ms } => {
                self.on_autohide_tick(&name, deadline_ms);
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_frame", other.kind())),
        }
    }

    /// E0 `WindowManager`: what the shell fleet may watch and do.
    pub(crate) async fn handle_shell_verbs(
        &mut self,
        message: MessageInternal,
    ) -> Result<(), Error> {
        match message {
            // --- E0: camellia.window/WindowManager (shell-only) ----------
            MessageInternal::WindowWatchWindows { conn, responder } => {
                let rows = self.build_window_rows();
                self.lifecycle.observers.watch_windows(conn, responder, &rows);
                Ok(())
            }
            MessageInternal::WindowWatchWorkspaces { conn, responder } => {
                let row = crate::snapshot::build_workspaces(&self.model);
                self.lifecycle.observers.watch_workspaces(conn, responder, &row);
                Ok(())
            }
            MessageInternal::WindowActivate { id, responder } => {
                match self.lifecycle.window_ids.tile_for(id).cloned() {
                    Some(tile) => self.activate_tile(&tile)?,
                    None => info!("camellia.window Activate: unknown window id {id}"),
                }
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window Activate: {e}");
                }
                Ok(())
            }
            MessageInternal::AppActivate { app_id, instance, responder } => {
                if self.activate_app(&app_id, &instance)? {
                    info!("AppActivator: brought {app_id} forward");
                } else {
                    info!("AppActivator: {app_id} has no window yet");
                }
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window ActivateApp: {e}");
                }
                Ok(())
            }
            MessageInternal::AppClose { app_id, responder } => {
                self.close_app_start(app_id, responder)
            }
            MessageInternal::WindowClose { id, responder } => {
                match self.lifecycle.window_ids.tile_for(id).cloned() {
                    // Same path as the title-bar close button (D2).
                    Some(tile) => self.dismiss_tile_by_id(&tile)?,
                    None => info!("camellia.window Close: unknown window id {id}"),
                }
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window Close: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowCloseApps { responder } => self.close_apps_start(responder),
            MessageInternal::CloseAppsTick => self.close_apps_tick(),
            MessageInternal::WindowMinimize { id, responder } => {
                match self.lifecycle.window_ids.tile_for(id).cloned() {
                    Some(tile) => self.minimize_tile(&tile)?,
                    None => info!("camellia.window Minimize: unknown window id {id}"),
                }
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window Minimize: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowSwitchWorkspace { index, responder } => {
                self.switch_workspace(index as usize)?;
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window SwitchWorkspace: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowRegisterHostedSurface {
                view_ref_koid,
                host_view_ref_koid,
                rect,
                installed,
                responder,
            } => {
                self.register_hosted_surface(view_ref_koid, host_view_ref_koid, rect, installed);
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window RegisterHostedSurface: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowUnregisterHostedSurface { view_ref_koid, responder } => {
                self.unregister_hosted_surface(view_ref_koid)?;
                if let Err(e) = responder.send() {
                    error!("Failed to respond to camellia.window UnregisterHostedSurface: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowWatchLayout { conn, responder } => {
                let row = self.layout_row();
                self.lifecycle.observers.watch_layout(conn, responder, &row);
                Ok(())
            }
            MessageInternal::DesktopWatch { conn, responder } => {
                let row = self.desktop_row();
                self.lifecycle.observers.watch_desktop(conn, responder, &row);
                Ok(())
            }
            MessageInternal::DesktopSetTiling { on } => {
                if self.motion.tiling_mode != on {
                    self.toggle_tiling_mode()?;
                }
                Ok(())
            }
            MessageInternal::DesktopSetKeepScreenOn { conn, on } => {
                self.set_keep_screen_on(on.then_some(conn));
                Ok(())
            }
            MessageInternal::WindowSetLayout { name, responder } => {
                let result = self.set_layout(&name).map_err(|()| {
                    info!("A12: SetLayout({name:?}): not an installed layout");
                    fwin::SetLayoutError::NotInstalled
                });
                if let Err(e) = responder.send(result) {
                    error!("Failed to respond to camellia.window SetLayout: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowOpenSettings { responder } => {
                let result = match self.open_settings().await {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        error!("G6: OpenSettings failed: {e:?}");
                        Err(fwin::OpenSettingsError::LaunchFailed)
                    }
                };
                if let Err(e) = responder.send(result) {
                    error!("Failed to respond to camellia.window OpenSettings: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowOpenStore { responder } => {
                let result = match self.open_store().await {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        error!("P5: OpenStore failed: {e:?}");
                        Err(fwin::OpenSettingsError::LaunchFailed)
                    }
                };
                if let Err(e) = responder.send(result) {
                    error!("Failed to respond to camellia.window OpenStore: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowOpenAbout { responder } => {
                let result = match self.open_about().await {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        error!("OpenAbout failed: {e:?}");
                        Err(fwin::OpenSettingsError::LaunchFailed)
                    }
                };
                if let Err(e) = responder.send(result) {
                    error!("Failed to respond to camellia.window OpenAbout: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowOpenMonitor { responder } => {
                let result = match self.open_monitor().await {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        error!("M1: OpenMonitor failed: {e:?}");
                        Err(fwin::OpenSettingsError::LaunchFailed)
                    }
                };
                if let Some(responder) = responder {
                    if let Err(e) = responder.send(result) {
                        error!("Failed to respond to camellia.window OpenMonitor: {e}");
                    }
                }
                Ok(())
            }
            MessageInternal::ShellSetVisible { name, visible } => match visible {
                Some(v) => self.set_shell_surface_visible(&name, v),
                None => self.toggle_shell_surface(&name),
            },
            MessageInternal::WindowObserverDisconnected { conn } => {
                self.lifecycle.observers.disconnect(conn);
                self.lifecycle.pings.disconnect(conn);
                if self.session.keep_screen_on == Some(conn) {
                    self.set_keep_screen_on(None);
                }
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_shell_verbs", other.kind())),
        }
    }

    /// E0 `WindowSelf`: what a window may ask about or of itself.
    pub(crate) async fn handle_window_self(
        &mut self,
        message: MessageInternal,
    ) -> Result<(), Error> {
        match message {
            // --- E0: camellia.window/WindowSelf (application-facing) -----
            MessageInternal::WindowActivateSelf { view_ref_koid } => {
                self.handle_activate_self(view_ref_koid)
            }
            MessageInternal::WindowRequestState { view_ref_koid, state } => {
                self.handle_request_state(view_ref_koid, state)
            }
            MessageInternal::WindowSetDecorations { view_ref_koid, decorations } => {
                self.handle_set_decorations(view_ref_koid, decorations)
            }
            MessageInternal::ShellSetSize { view_ref_koid, size } => {
                self.handle_shell_set_size(view_ref_koid, size)
            }
            MessageInternal::ShellSetProperties { view_ref_koid, request, responder } => {
                // Client sizes are logical; the WM works in device pixels,
                // with the scale applied once, as the configuration's is.
                let s = self.config.scale.ui_scale();
                let request = crate::layout::shell::PropertyRequest {
                    margin: request.margin.map(|v| s.px(v)),
                    exclusive_zone: request.exclusive_zone.map(|v| s.px(v)),
                    ..request
                };
                self.handle_shell_set_properties(view_ref_koid, request, responder)
            }
            MessageInternal::WindowSetTitle { view_ref_koid, title } => {
                self.handle_set_title(view_ref_koid, &title)
            }
            MessageInternal::WindowNewWindow { view_ref_koid, place } => {
                self.handle_new_window(view_ref_koid, place);
                Ok(())
            }
            MessageInternal::WindowSetCursor { view_ref_koid, cursor } => {
                self.handle_set_cursor(view_ref_koid, cursor);
                Ok(())
            }
            MessageInternal::CursorAtlasReady { size, image } => {
                let Some(cursor) = self.pointer.cursor.as_mut() else { return Ok(()) };
                let changed = cursor.finish_rebuild(
                    size,
                    image,
                    &self.flatland,
                    &self.allocator,
                    &mut self.id_generator,
                    self.internal_sender.clone(),
                )?;
                if changed {
                    info!(
                        "G4b: pointer size {} drawn in {:.2} ms ({} px cells)",
                        cursor.size().name(),
                        cursor.raster_ns() as f64 / 1.0e6,
                        cursor.cell_px()
                    );
                    self.inspect.set_cursor_atlas(
                        cursor.size().name(),
                        cursor.cell_px(),
                        cursor.raster_ns(),
                    );
                    self.queue_present();
                }
                Ok(())
            }
            MessageInternal::WindowStartMove { view_ref_koid } => {
                self.handle_start_grab(view_ref_koid, None).await
            }
            MessageInternal::WindowStartResize { view_ref_koid, edge } => {
                self.handle_start_grab(view_ref_koid, Some(edge)).await
            }
            MessageInternal::WindowWatchState { conn, view_ref_koid, responder } => {
                // Same access control as WatchFocused, and the same reason for
                // dropping the responder rather than answering: parking a
                // watcher that could never fire leaves a client hanging
                // forever, and answering with someone else's state leaks.
                let Some(state) = self.wire_state_of_koid(view_ref_koid) else {
                    warn!("WatchState for unknown view_ref_koid {view_ref_koid}; rejecting");
                    return Ok(());
                };
                self.lifecycle.observers.watch_state(conn, view_ref_koid, responder, state);
                Ok(())
            }
            MessageInternal::WindowWatchCloseRequested { conn, view_ref_koid, responder } => {
                // Parks; there is nothing to report until a close is wanted.
                // Holding the responder *is* the opt-in.
                self.lifecycle.observers.watch_close(conn, view_ref_koid, responder);
                info!("A8: {view_ref_koid} will be consulted before closing");
                Ok(())
            }
            MessageInternal::WindowWatchPing { conn, view_ref_koid, responder } => {
                if self.lifecycle.pings.watch(conn, view_ref_koid, responder) {
                    info!("G4c: {view_ref_koid} responds again");
                    self.update_cursor();
                }
                Ok(())
            }
            MessageInternal::PingExpired { view_ref_koid, asked_at_ns } => {
                if self.lifecycle.pings.expire(view_ref_koid, asked_at_ns) {
                    warn!("G4c: {view_ref_koid} does not respond");
                    // Typing into it had hidden the pointer.
                    self.pointer.hidden_by_typing = false;
                    self.update_cursor();
                }
                Ok(())
            }
            MessageInternal::CloseDeadlineExpired { tile_id, asked_at_ns } => {
                // Only if *this* ask is still the outstanding one. A cancel
                // followed by a fresh request installs a new timestamp, and the
                // old timer must not close the window the new request is still
                // waiting on.
                let stale = self
                    .lifecycle
                    .pending_closes
                    .get(&tile_id)
                    .is_none_or(|p| p.asked_at_ns != asked_at_ns);
                if !stale {
                    warn!(
                        "A8: {tile_id} did not answer within {} ms; closing anyway",
                        self.config.layout.close_deadline_ms
                    );
                    self.lifecycle.pending_closes.remove(&tile_id);
                    self.dismiss_tile_by_id(&tile_id)?;
                }
                Ok(())
            }
            MessageInternal::WindowDismissSelf { view_ref_koid, responder } => {
                match self.tile_for_koid(view_ref_koid) {
                    Some(id) => {
                        // This *is* the answer to any outstanding ask, so the
                        // deadline sweep must not also fire on it.
                        self.lifecycle.pending_closes.remove(&id);
                        info!("A8: {id} closing itself; fading out");
                        self.lifecycle.close_replies.entry(id.clone()).or_default().push(responder);
                        self.close_tile_now(&id)?;
                    }
                    // Not a live window: a client racing its own teardown, or
                    // a popup (which has `Popup.Dismiss` of its own). Answer
                    // rather than leave it waiting.
                    None => {
                        let _ = responder.send();
                    }
                }
                Ok(())
            }
            MessageInternal::WindowCancelClose { view_ref_koid } => {
                match self.tile_for_koid(view_ref_koid) {
                    Some(id) if self.lifecycle.pending_closes.remove(&id).is_some() => {
                        info!("A8: {id} declined the close");
                        // U4's CloseApps and P3b's CloseApp runs.
                        self.close_runs_decline(&id);
                    }
                    // Advisory, like ActivateSelf: a cancel with no outstanding
                    // request is a client racing its own state, not an error.
                    _ => log::debug!("A8: CancelClose for {view_ref_koid} with nothing pending"),
                }
                Ok(())
            }
            MessageInternal::WindowWatchShellVisible { conn, view_ref_koid, responder } => {
                // Not rejected for an unresolved koid: the launcher asks at
                // bootstrap, before its `ChildViewWatcher` has resolved
                // (C1b's race, met a fourth time). An unknown koid is
                // answered `false` -- a toggleable surface starts hidden --
                // and re-published when the view resolves, so the answer is
                // right by the time it could matter.
                let current = self.toggle_surface_visible(view_ref_koid).unwrap_or(false);
                self.lifecycle.observers.watch_shell_visible(
                    conn,
                    view_ref_koid,
                    responder,
                    current,
                );
                Ok(())
            }
            MessageInternal::WindowWatchScale { conn, view_ref_koid, responder } => {
                // Deliberately **not** rejected for an unresolved koid, unlike
                // WatchFocused and WatchState. Both of those answer a question
                // about a window, so they need one; this answers a question
                // about the *desktop*, and the runtime asks it during bootstrap
                // -- before its view has been presented, let alone resolved --
                // because it must know the scale before it creates a window at
                // all. The koid is here to carry the scale-aware declaration.
                //
                // A17: on the koid's registry record, which goes with the view
                // -- the old set was capped at 32 and never pruned, so after 32
                // views in a session new windows stopped being recorded.
                if let Some(evicted) = self.views.declare_scale_aware(view_ref_koid) {
                    warn!(
                        "G1: parking full; dropped unresolved koid {evicted} to record {view_ref_koid}"
                    );
                }
                let scale = self.ui_scale.get();
                self.lifecycle.observers.watch_scale(conn, view_ref_koid, responder, scale);
                Ok(())
            }
            MessageInternal::WindowWatchFocused { conn, view_ref_koid, responder } => {
                if self.tile_for_koid(view_ref_koid).is_none() {
                    // A koid that is not a live window is rejected on the
                    // same path as ActivateSelf. Dropping the responder
                    // unreplied closes the channel, which is a *visible*
                    // rejection: parking a watcher that could never fire
                    // would instead leave a client hanging forever, and
                    // answering `false` would leak whether someone else's
                    // window is focused. The runtime reconnects, which also
                    // covers the start-up race where an app asks before the
                    // WM has resolved its ViewRef.
                    warn!("WatchFocused for unknown view_ref_koid {view_ref_koid}; rejecting");
                    return Ok(());
                }
                let focused = self.focused_koid() == Some(view_ref_koid);
                self.lifecycle.observers.watch_focused(conn, view_ref_koid, responder, focused);
                Ok(())
            }
            MessageInternal::WindowCreateToplevel {
                parent_view_ref_koid,
                annotations,
                responder,
            } => {
                let result = self.create_toplevel(parent_view_ref_koid, annotations).await;
                if let Err(e) = responder.send(result) {
                    error!("Failed to respond to camellia.window CreateToplevel: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowCreateTransient { parent, annotations, responder } => {
                let sent = match self.create_transient(parent, annotations).await {
                    Ok((token, window_id, app_name)) => {
                        responder.send(Ok((token, window_id, app_name.as_deref())))
                    }
                    Err(e) => responder.send(Err(e)),
                };
                if let Err(e) = sent {
                    error!("Failed to respond to camellia.window CreateTransient: {e}");
                }
                Ok(())
            }
            MessageInternal::WindowCreatePopup {
                parent_view_ref_koid,
                positioner,
                popup,
                responder,
            } => {
                let result = self.create_popup(parent_view_ref_koid, positioner, popup).await;
                if let Err(e) = responder.send(result) {
                    error!("Failed to respond to camellia.window CreatePopup: {e}");
                }
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_window_self", other.kind())),
        }
    }

    /// A8 phase 3 popups.
    pub(crate) async fn handle_popups(&mut self, message: MessageInternal) -> Result<(), Error> {
        match message {
            MessageInternal::PopupViewRef { popup_id, view_ref } => {
                self.on_popup_view_ref(popup_id, view_ref)
            }
            MessageInternal::PopupContentPresented { popup_id } => {
                self.on_popup_content_presented(popup_id)
            }
            MessageInternal::PopupReposition { popup_id, positioner } => {
                self.reposition_popup(&popup_id, positioner)
            }
            MessageInternal::PopupClosed { popup_id } => {
                // The client destroyed it, so it is owed no `OnDismissed`.
                self.destroy_popups(&[popup_id], /*notify=*/ false)
            }
            MessageInternal::PopupDismissRequested { popup_id } => {
                self.dismiss_popups(&[popup_id], crate::popup::DismissCause::ClientRequest)
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_popups", other.kind())),
        }
    }

    /// E1 shell surfaces.
    pub(crate) async fn handle_shell_surfaces(
        &mut self,
        message: MessageInternal,
    ) -> Result<(), Error> {
        match message {
            MessageInternal::ShellSurfaceViewRef { child_name, view_ref } => {
                self.on_shell_view_ref(child_name, view_ref);
                Ok(())
            }
            MessageInternal::ShellSurfaceDied { child_name } => {
                self.on_shell_surface_died(child_name);
                Ok(())
            }
            MessageInternal::ShellSurfaceRelaunch { child_name } => {
                self.relaunch_shell_surface(child_name).await;
                Ok(())
            }
            MessageInternal::AccountChanged { account, state } => {
                // The first report is the state at bring-up, when the shell
                // has just been launched; only a change relaunches it.
                let previous = self.session.account.replace(account.clone());
                // U6: before the shell relaunches, so it finds the new
                // account's state in place.
                self.switch_user_state(account.clone());
                if previous.is_some_and(|p| p != account) {
                    self.close_privileged_windows();
                    self.set_keep_screen_on(None);
                    // G8a: once the profile holds the account's languages
                    // (`layout/intl_gate.rs`).
                    info!("U4: the account changed; relaunching the shell");
                    self.on_intl_account_changed(account.is_some()).await;
                }
                if self.session.session_state != state {
                    self.session.session_state = state;
                    self.session.idle_lock_sent = false;
                    self.session.last_input = zx::MonotonicInstant::get();
                    self.apply_curtain()?;
                }
                Ok(())
            }
            MessageInternal::IntlProfile { locales } => {
                // N5: titles take the language's Han shapes, live.
                let language = crate::layout::intl_gate::key_of(&locales).into_iter().next();
                self.on_intl_profile(locales).await;
                if language.is_some_and(|l| self.visuals.chrome_fonts.set_language(&l)) {
                    self.visuals.chrome_fonts.on_style_changed();
                    self.visuals.chrome_restyle_pending = true;
                    self.layout_tiles()?;
                    self.redraw_chrome()?;
                }
                Ok(())
            }
            MessageInternal::IntlDeadline => {
                self.on_intl_deadline().await;
                Ok(())
            }
            MessageInternal::IdleTick => self.idle_tick(),
            MessageInternal::DisplayPower(outcome) => {
                self.inspect.record_display_power(outcome);
                Ok(())
            }
            MessageInternal::AccountsAbsent => {
                if self.session.session_state.is_none() && !self.session.accounts_absent {
                    info!("U5: no accounts daemon; the curtain comes down");
                    self.session.accounts_absent = true;
                    self.apply_curtain()?;
                }
                Ok(())
            }
            MessageInternal::AccountsGone => {
                self.session.accounts_gone_at = Some(zx::MonotonicInstant::get());
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_shell_surfaces", other.kind())),
        }
    }

    /// G3: the settings provider.
    pub(crate) async fn handle_config(&mut self, message: MessageInternal) -> Result<(), Error> {
        match message {
            MessageInternal::ConfigUpdated { generation, text } => {
                info!("G3: configuration generation {generation} received; applying");
                match self.apply_config_text(&text) {
                    Ok(()) => {
                        // What the keyboard-gated file reload used to do
                        // after a successful re-read, now on push.
                        self.layout_tiles()?;
                        self.redraw_chrome()?;
                        self.on_intl_config(&text).await;
                    }
                    Err(e) => error!("G3: configuration generation {generation} rejected: {e:?}"),
                }
                Ok(())
            }
            MessageInternal::FontSetChanged(change) => {
                // K4d: a new family can now match a title, and a removed one
                // no longer can, so every title re-shapes -- the same restyle
                // a theme change does.
                if self.visuals.chrome_fonts.refresh_library(change).await {
                    self.visuals.chrome_fonts.on_style_changed();
                    self.visuals.chrome_restyle_pending = true;
                    self.layout_tiles()?;
                    self.redraw_chrome()?;
                }
                Ok(())
            }
            MessageInternal::ThemeUpdated { generation, name, chrome, fonts } => {
                info!("G3: theme {name:?} (generation {generation}) received; restyling");
                match self.apply_theme(chrome, fonts.map(|f| *f)) {
                    Ok(()) => {
                        self.layout_tiles()?;
                        self.redraw_chrome()?;
                    }
                    Err(e) => error!("G3: theme generation {generation} rejected: {e:?}"),
                }
                Ok(())
            }
            other => Err(anyhow::anyhow!("{} was routed to handle_config", other.kind())),
        }
    }
}
