// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Window metadata extraction, saved-state persistence, window state verbs,
//! workspace switching, tiling toggle, and observer snapshot publishing.

use anyhow::Error;
use fidl_camellia_window as fwin;
use fidl_fuchsia_element as element;
use fidl_fuchsia_session_window as window;
use log::{info, warn};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::layout::{TileId, WindowState};
use crate::wm::*;

/// Per-tile metadata the layout model does not carry, for the snapshot.
/// Borrowed: A18 calls this once per window per message.
pub(crate) fn window_meta<'a>(
    tiles: &'a HashMap<TileId, ChildView>,
    attention: &std::collections::HashSet<TileId>,
    id: &TileId,
) -> crate::snapshot::MetaRef<'a> {
    let tile = tiles.get(id);
    crate::snapshot::MetaRef {
        app_id: tile.and_then(|t| t.app_id.as_deref()),
        attention: attention.contains(id),
        // C1b: the same title the chrome draws, so a dock or window switcher
        // and the titlebar never disagree.
        title: tile.and_then(|t| t.client_title.as_deref().or(t.title.as_deref())),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SavedWindowState {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// C1: the window title, by the priority the design records —
/// (1) a cooperating client's `camellia: title` annotation, (2) the element
/// `name` from `ffx session add --name`, (3) the component URL's basename.
///
/// Kept as a free function over `ViewSpec` so it is unit-testable without a
/// window manager: title selection is policy, and policy is worth pinning.
pub(crate) fn extract_title(view_spec: &element::ViewSpec) -> Option<String> {
    let annotations = view_spec.annotations.as_ref()?;
    let text = |namespace: &str, key: &str| -> Option<String> {
        annotations.iter().find_map(|a| {
            if a.key.namespace != namespace || a.key.value != key {
                return None;
            }
            match a.value {
                element::AnnotationValue::Text(ref t) if !t.trim().is_empty() => {
                    Some(t.trim().to_string())
                }
                _ => None,
            }
        })
    };
    // P1a: the element's `name` is its app id, an identity rather than a
    // title, so it is not a fallback here. The launcher titles what it
    // launches with `camellia`/`title`.
    text("camellia", "title").or_else(|| {
        text("element_manager", "url").as_deref().and_then(crate::snapshot::app_id_from_url)
    })
}

/// P1a: a window's app id. The element's name, which Camellia's launchers
/// set to the app id (the key of its storage), unless `element_manager`
/// generated it; otherwise the component URL's resource leaf. Every instance
/// of an app has the app's id (New Window), so they share its dock icon.
pub(crate) fn extract_app_id(view_spec: &element::ViewSpec) -> Option<String> {
    extract_element_name(view_spec).map(|n| camellia_apps::app_of(&n).to_string()).or_else(|| {
        manager_text(view_spec, element::ANNOTATION_KEY_URL)
            .as_deref()
            .and_then(crate::snapshot::app_id_from_url)
    })
}

/// New Window: the element's name, which tells an app's instances apart,
/// unless `element_manager` generated it.
pub(crate) fn extract_element_name(view_spec: &element::ViewSpec) -> Option<String> {
    manager_text(view_spec, element::ANNOTATION_KEY_NAME).filter(|n| !is_generated_element_name(n))
}

/// `element_manager`'s own text annotation `key`.
fn manager_text(view_spec: &element::ViewSpec, key: &str) -> Option<String> {
    view_spec.annotations.as_ref()?.iter().find_map(|a| {
        if a.key.namespace != element::MANAGER_NAMESPACE || a.key.value != key {
            return None;
        }
        match a.value {
            element::AnnotationValue::Text(ref t) if !t.trim().is_empty() => {
                Some(t.trim().to_string())
            }
            _ => None,
        }
    })
}

/// C1b: turn a client-supplied title into what the WM is willing to draw.
///
/// `None` means "no client title" — the caller falls back to the
/// launcher-supplied annotation title, which is what makes `SetTitle("")` a
/// *clear* rather than a blanking.
///
/// A title reaches a cosmic-text shaper and a shell's window list, so this
/// trims surrounding whitespace, drops control characters (a `\n` in a
/// titlebar is a rendering bug waiting to happen; a `\r` in a dock label is a
/// worse one), and clamps to C1's existing byte cap on a char boundary. FIDL
/// already caps the wire string at `MAX_TITLE_LENGTH`; the clamp here also
/// covers the annotation and `CreateToplevel` paths that share this function.
///
/// Pure, so the policy is pinned by unit tests rather than by a device run.
pub(crate) fn sanitize_client_title(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return None;
    }
    Some(crate::render::title_text::clamp_title(&cleaned).to_string())
}

/// Whether an element `name` annotation was invented by `element_manager`
/// rather than chosen by the launcher.
///
/// `element_manager` **synthesizes** a name when the caller omits one
/// (`element_manager.rs`: `Alphanumeric.sample_string(&mut rng(), 16)`
/// lowercased), and the annotation is indistinguishable from a real one by
/// key. Without this filter every unnamed window would report a random app
/// id that matches no library entry.
///
/// The test is the generator's exact shape: sixteen lowercase ASCII
/// alphanumerics, no separators. An app id always has separators.
fn is_generated_element_name(name: &str) -> bool {
    name.len() == 16 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

pub(crate) fn extract_component_url(view_spec: &element::ViewSpec) -> Option<String> {
    if let Some(ref annotations) = view_spec.annotations {
        for annotation in annotations {
            if annotation.key.namespace == "element_manager" && annotation.key.value == "url" {
                if let element::AnnotationValue::Text(ref url) = annotation.value {
                    return Some(url.clone());
                }
            }
        }
    }
    None
}

/// A6: parse a cooperating app's `camellia:window_state` annotation into an
/// initial [`WindowState`] (`maximized` / `fullscreen`). This is the only
/// app-facing state channel until the E0 `camellia.window` self-request
/// FIDL lands; unknown values are ignored.
pub(crate) fn extract_initial_window_state(view_spec: &element::ViewSpec) -> Option<WindowState> {
    if let Some(ref annotations) = view_spec.annotations {
        for annotation in annotations {
            if annotation.key.namespace == "camellia" && annotation.key.value == "window_state" {
                if let element::AnnotationValue::Text(ref v) = annotation.value {
                    return crate::layout::states::parse_initial_state(v);
                }
            }
        }
    }
    None
}

/// C6: a launcher's `camellia:decorations` annotation, if any.
///
/// This is the channel by which whoever *launches* a window declares its
/// decorations — useful for a foreign app a dock knows to be client-decorated,
/// and cheap because when it is present the title tile is never allocated at
/// all. It is **not** how our own runtime declares: C1b established that an
/// element cannot set its own launch-time annotation, which is why
/// `WindowSelf.SetDecorations` exists and wins over this.
pub(crate) fn extract_decorations(
    view_spec: &element::ViewSpec,
) -> Option<crate::render::decorations::DecorationMode> {
    let annotations = view_spec.annotations.as_ref()?;
    annotations.iter().find_map(|a| {
        if a.key.namespace != "camellia" || a.key.value != "decorations" {
            return None;
        }
        match a.value {
            element::AnnotationValue::Text(ref v) => {
                crate::render::decorations::parse_decorations(v)
            }
            _ => None,
        }
    })
}

impl CamelliaWm {
    /// A19: from the in-memory store (re-read only if the file changed
    /// underneath the WM).
    pub(crate) fn load_saved_window_state(&self, component_url: &str) -> Option<SavedWindowState> {
        self.window_store.borrow_mut().get(component_url)
    }

    pub(crate) fn save_window_state(&self, id: &TileId) {
        if self.motion.tiling_mode {
            return;
        }
        // A8 phase 2a: a spawned toplevel does not persist its geometry.
        //
        // A3.5's store is keyed by **component URL**, and every window an
        // application spawns shares that URL, so N windows collide on one
        // stored rect: whichever closes last wins the write, and the next
        // launch restores it for the main window. Until the key grows a
        // per-window discriminator (design doc section 9.3-5), only the
        // window the session launched persists -- which is the behaviour a
        // user can actually predict.
        if self.lifecycle.toplevel_owner.contains_key(id) {
            return;
        }
        let component_url = match self.tiles.get(id).and_then(|t| t.component_url.as_ref()) {
            Some(url) => url,
            None => return,
        };
        // Persist the *restore* geometry: a maximized/snapped/minimized
        // window saves its underlying Normal rect, not the managed rect.
        let rect = match self.model.saved_rect_for(id) {
            Some(r) => r,
            None => return,
        };
        // A19: an in-memory update; the file is written behind, off this
        // thread, once the changes go quiet.
        let state = SavedWindowState { x: rect.x, y: rect.y, w: rect.w, h: rect.h };
        if self.window_store.borrow_mut().set(component_url, state) {
            log::debug!("Saved window state for {}: {:?}", component_url, rect);
        }
    }

    pub(crate) fn toggle_tiling_mode(&mut self) -> Result<(), Error> {
        // D2c: every window is about to move from its floating rect into a
        // tiled cell, or back. Snapshot where they are now; the layout below
        // writes where they end up, and the difference is what animates.
        let before = self.motion.laid_out_rects.clone();
        // D2c: and the order the user is looking at. Both directions of the
        // toggle re-derive the whole stacking order -- leaving tiling mode
        // rebuilds the floating stack, entering it adopts the BSP tree's leaf
        // order -- and `layout_tiles` would apply that on the animation's first
        // frame. Armed below, once we know something is actually animating.
        let z_before = self.motion.laid_out_z.clone();
        // `toggle_float` sets `focused` to whatever it last touched, so without
        // this the toggle's own iteration order would decide focus -- and on the
        // way out, which window ends up on top of the floating stack. Captured
        // here and put back below.
        let focused_before = self.model.focused().cloned();
        if self.motion.tiling_mode {
            // Exiting tile mode: restore all windows to floating
            self.motion.tiling_mode = false;
            let tile_ids: Vec<TileId> = self.model.window_ids();
            for id in tile_ids {
                // If it is tiled, make it float
                if !self.model.is_floating(&id) {
                    self.model.toggle_float(&id);
                }
                // Restore its pre-tile rect if we have one
                if let Some(rect) = self.motion.pre_tile_states.remove(&id) {
                    self.model.set_floating_rect(&id, rect);
                    // Also save it to disk since we are exiting tile mode
                    self.save_window_state(&id);
                }
            }
            // D2c: and put the stacking order back. Without this the toggle
            // re-floats windows in `window_ids()` order, each landing on top of
            // the last, so `layout_tiles` reordered the scene on the animation's
            // **first frame** -- occluded windows jumping forward and only then
            // sliding to their floating rects.
            let order = std::mem::take(&mut self.motion.pre_tile_z);
            self.model.restore_floating_order(&order);
            // ...and the focused window comes back on top of it. `Workspace::
            // focus` raises as well as focuses, which is exactly the pair
            // wanted: leaving tiling mode should hand you the window you were
            // working in, unoccluded.
            if let Some(id) = focused_before {
                self.model.focus(id);
            }
            self.motion.pre_tile_states.clear();
            info!("Exited global tiling mode; all windows are now floating");
        } else {
            // Entering tile mode: make all windows tiled
            self.motion.tiling_mode = true;
            // D2c: remember the stacking order before the stack is emptied.
            self.motion.pre_tile_z = self.model.floating_order();
            let tile_ids: Vec<TileId> = self.model.window_ids();
            for id in tile_ids {
                // If it is floating, save its Normal rect and make it tiled
                if self.model.is_floating(&id) {
                    if let Some(rect) = self.model.saved_rect_for(&id) {
                        self.motion.pre_tile_states.insert(id.clone(), rect);
                    }
                    self.model.toggle_float(&id);
                }
            }
            if let Some(id) = focused_before {
                self.model.focus(id);
            }
            info!("Entered global tiling mode; all windows are now tiled");
        }
        // D2d: prepared before the layout, for the same reason as
        // `finish_state_change` -- the pin must beat the pass that resizes the
        // clients.
        let prepared = self.prepare_layout_change(&before);
        // Armed **before** the layout, which is the ordering rule D2c and D2d
        // each paid a bug to establish: anything a transition needs the layout
        // to know must be registered before `layout_tiles` runs. Only when
        // something is animating -- with motion off the toggle is one instant
        // layout and the new order is what should be shown.
        //
        // **Entering tiling mode only**, and the asymmetry is the point: the
        // pin exists to stop a z change being *seen*, and z is only visible
        // where windows overlap. Entering, the scene starts overlapping
        // (floating) and ends not (tiled), so the order to hold is the one
        // being left. Leaving, it starts not overlapping and ends overlapping,
        // so the destination order should apply from the first frame --
        // pinning there would hold the tiling-era order through the travel and
        // snap to the real one at the end, which is the artifact this whole
        // mechanism exists to remove, just moved to the other end.
        if !prepared.is_empty() && self.motion.tiling_mode {
            self.motion.z_pin = z_before;
        }
        self.publish_desktop();
        self.layout_tiles()?;
        for (id, steps) in prepared {
            self.start_prepared_steps(&id, steps);
        }
        self.queue_present();
        Ok(())
    }

    pub(crate) fn build_window_rows(&mut self) -> Vec<crate::snapshot::WindowRow> {
        let (tiles, attention) = (&self.tiles, &self.focus.attention);
        crate::snapshot::build_windows_with(&self.model, &mut self.lifecycle.window_ids, |id| {
            window_meta(tiles, attention, id)
        })
    }

    /// A18: a hash of everything [`Self::notify_observers`] publishes -- the
    /// window and workspace snapshots, the focused koid and every window's
    /// koid and state -- computed without building any of them.
    fn observer_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let (tiles, attention) = (&self.tiles, &self.focus.attention);
        crate::snapshot::fingerprint(&self.model, |id| window_meta(tiles, attention, id), &mut h);
        self.focused_koid().hash(&mut h);
        for id in self.tiles.keys() {
            (id, self.koid_of_tile(id), self.model.state_of(id)).hash(&mut h);
        }
        h.finish()
    }

    /// Wake any parked `Watch*` responder whose value changed.
    ///
    /// Called once per message from [`Self::handle_message`], rather than
    /// from every site that mutates window state: the message loop is the one
    /// place guaranteed to run after each mutation, so no future change can
    /// forget to notify. It returns immediately when nobody is watching, and
    /// only builds the snapshots that actually have watchers.
    ///
    /// A18: and it builds nothing when the inputs hash to what it last
    /// published, which is the case for almost every message (pointer samples,
    /// frame callbacks, buffer releases). Skipping is safe because a new
    /// watcher's first `Watch` is answered from a freshly built snapshot in its
    /// own handler, never from this one.
    pub(crate) fn notify_observers(&mut self) {
        // B36: the clipboard's focus feed, ahead of the fingerprint skip
        // below -- the curtain and the launcher change the keyboard's owner
        // without changing anything the fingerprint covers.
        let owner = self.keyboard_owner_koid().unwrap_or(0);
        self.lifecycle.observers.publish_keyboard_owner(owner);
        if self.lifecycle.observers.is_empty() {
            // Nobody saw what the state was while this ran, so the next
            // watcher must not be compared against a fingerprint from before.
            self.lifecycle.published_fingerprint = None;
            return;
        }
        let fingerprint = self.observer_fingerprint();
        if self.lifecycle.published_fingerprint == Some(fingerprint) {
            self.metrics.observer_publishes_skipped_total += 1;
            return;
        }
        self.lifecycle.published_fingerprint = Some(fingerprint);
        self.metrics.observer_publishes_total += 1;
        if self.lifecycle.observers.watches_windows() {
            let rows = self.build_window_rows();
            self.lifecycle.observers.publish_windows(&rows);
        }
        if self.lifecycle.observers.watches_workspaces() {
            let row = crate::snapshot::build_workspaces(&self.model);
            self.lifecycle.observers.publish_workspaces(&row);
        }
        let focused = self.focused_koid();
        self.lifecycle.observers.publish_focus(focused);
        if self.lifecycle.observers.watches_state() {
            // Borrow-splitting: `publish_state` needs to ask the model about
            // each watcher's koid while holding `&mut self.observers`, so the
            // answers are collected first.
            let states: HashMap<u64, fwin::WindowState> = self
                .tiles
                .keys()
                .filter_map(|id| {
                    let koid = self.koid_of_tile(id)?;
                    Some((
                        koid,
                        crate::window_service::window_state_to_fidl(self.model.state_of(id)),
                    ))
                })
                .collect();
            self.lifecycle.observers.publish_state(|koid| states.get(&koid).copied());
        }
    }

    /// `WindowManager.Activate`: focus + raise + un-minimize, switching to
    /// the window's workspace first if it is not the active one. One verb,
    /// because that is what a dock click means.
    pub(crate) fn activate_tile(&mut self, id: &TileId) -> Result<(), Error> {
        if !self.tiles.contains_key(id) {
            return Ok(());
        }
        if let Some(index) = self.model.workspace_of(id) {
            if index != self.model.active_index() {
                self.switch_workspace(index)?;
            }
        }
        if self.model.is_minimized(id) {
            let (work, disp) = (self.root_rect(), self.display_rect());
            self.model.restore(id, work, disp);
            self.focus.minimize_stack.retain(|t| t != id);
        }
        self.focus.attention.remove(id);
        self.focus_tile_by_id(id);
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    /// `AppActivator.ActivateApp` (P1a step 2): the app's most recently
    /// focused window, else any of its windows, activated as a dock click
    /// would. `false` when the app has no window (it is still starting; its
    /// first window opens focused on the active workspace). `instance`, if
    /// any, is the only one of the app's elements that counts.
    pub(crate) fn activate_app(&mut self, app_id: &str, instance: &str) -> Result<bool, Error> {
        let is_app = |id: &TileId| {
            self.tiles.get(id).is_some_and(|t| {
                t.app_id.as_deref() == Some(app_id)
                    && (instance.is_empty() || t.element.as_deref() == Some(instance))
            })
        };
        let target = self.focus.mru.ring(&is_app, None).into_iter().next().or_else(|| {
            let mut ids: Vec<&TileId> = self.tiles.keys().filter(|id| is_app(id)).collect();
            ids.sort();
            ids.first().map(|id| (*id).clone())
        });
        match target {
            Some(id) => {
                self.activate_tile(&id)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `WindowSelf.NewWindow`: the app host starts another instance of the
    /// app `koid` is a window of. The caller names no app, so it can only ask
    /// for its own, and one at a time: a request made before the last is
    /// answered is dropped.
    pub(crate) fn handle_new_window(&self, koid: u64, place: String) {
        let app_id = self
            .tile_for_koid(koid)
            .and_then(|id| self.tiles.get(&id))
            .and_then(|tile| tile.app_id.clone());
        let Some(app_id) = app_id else {
            warn!("NewWindow: koid {koid} is not an app's window; ignored");
            return;
        };
        let starting = self.lifecycle.starting_another.clone();
        if starting.borrow().contains(&app_id) {
            info!("NewWindow: another {app_id} is already starting; ignored");
            return;
        }
        let launcher = match fuchsia_component::client::connect_to_protocol::<
            fidl_camellia_apps::LauncherMarker,
        >() {
            Ok(l) => l,
            Err(e) => {
                warn!("NewWindow: no camellia.apps.Launcher: {e:?}");
                return;
            }
        };
        starting.borrow_mut().insert(app_id.clone());
        crate::scope::jobs().spawn_local(async move {
            match launcher.launch_another(&app_id, &place).await {
                Ok(Ok(())) => info!("NewWindow: started another {app_id}"),
                other => warn!("NewWindow: another {app_id}: {other:?}"),
            }
            starting.borrow_mut().remove(&app_id);
        });
    }

    /// `WindowManager.Minimize`, sharing the keyboard path's bookkeeping so
    /// `Mod+Shift+M` can restore a window a dock minimized.
    pub(crate) fn minimize_tile(&mut self, id: &TileId) -> Result<(), Error> {
        if !self.tiles.contains_key(id) || self.model.is_minimized(id) {
            return Ok(());
        }
        let (work, disp) = (self.root_rect(), self.display_rect());
        self.model.minimize(id, work, disp);
        if self.model.is_minimized(id) {
            self.focus.minimize_stack.push(id.clone());
            // D2: as in `action_restore_or_minimize` -- start before layout so
            // the park sweep defers to the transition.
            self.start_transition(id, crate::render::transitions::TransitionKind::Minimizing);
        }
        self.finish_state_change(id)
    }

    /// Hide the focused window instantly (macOS-style `Mod+H`): identical to
    /// [`Self::minimize_tile`] without starting a minimize animation, so the
    /// window is parked immediately and remains restorable from the dock or
    /// `Mod+Shift+M`.
    pub(crate) fn hide_tile(&mut self, id: &TileId) -> Result<(), Error> {
        if !self.tiles.contains_key(id) || self.model.is_minimized(id) {
            return Ok(());
        }
        let (work, disp) = (self.root_rect(), self.display_rect());
        self.model.minimize(id, work, disp);
        if self.model.is_minimized(id) {
            self.focus.minimize_stack.push(id.clone());
        }
        self.finish_state_change(id)
    }

    /// C2: the title bar's maximize control. Toggles maximize on the named
    /// window rather than the focused one — a click names its own target, and
    /// requiring focus first would make the first click a no-op.
    ///
    /// Shares `action_maximize`'s model call and `finish_state_change`
    /// bookkeeping; the only difference is where the id comes from. A managed
    /// window (maximized, fullscreen or snapped) restores instead, which is
    /// what makes the button's glyph and its behaviour agree.
    pub(crate) fn maximize_tile(&mut self, id: &TileId) -> Result<(), Error> {
        if !self.tiles.contains_key(id) || !self.model.is_floating(id) {
            return Ok(());
        }
        let (work, disp) = (self.root_rect(), self.display_rect());
        if self.model.state_of(id).is_managed() && !self.model.is_minimized(id) {
            self.model.restore(id, work, disp);
        } else {
            self.model.toggle_maximize(id, work, disp);
        }
        self.finish_state_change(id)
    }

    /// `WindowSelf.ActivateSelf` — advisory programmatic activation.
    ///
    /// v1 focus-stealing policy (documentation/e0_camellia_window_fidl.md §5):
    /// an interactive grab always wins, because yanking focus out from under
    /// a drag is never what the user asked for; a window on the active
    /// workspace is activated; a window on an inactive workspace is marked as
    /// requesting attention rather than dragging the user to another
    /// workspace. Deliberately loose while this is the only raise path —
    /// G4.2 makes clicks unforgeable and lets this tighten.
    pub(crate) fn handle_activate_self(&mut self, koid: u64) -> Result<(), Error> {
        use crate::self_requests::{ActivateDecision, DeclineReason, decide_activate_self};

        let id = self.tile_for_koid(koid);
        let on_active = id
            .as_ref()
            .is_some_and(|id| self.model.workspace_of(id) == Some(self.model.active_index()));
        match decide_activate_self(id.is_some(), self.pointer.grab.is_active(), on_active) {
            ActivateDecision::Activate => self.activate_tile(&id.expect("known window")),
            ActivateDecision::MarkAttention => {
                let id = id.expect("known window");
                info!("ActivateSelf for {id}: not on the active workspace; marking attention");
                self.focus.attention.insert(id);
                Ok(())
            }
            ActivateDecision::Decline(DeclineReason::UnknownWindow) => {
                warn!("ActivateSelf for unknown view_ref_koid {koid}; ignoring");
                Ok(())
            }
            ActivateDecision::Decline(DeclineReason::GrabInProgress) => {
                info!("ActivateSelf declined: an interactive grab is in progress");
                Ok(())
            }
        }
    }

    /// `WindowSelf.SetTitle` (C1b) — the live, client-driven window title.
    ///
    /// Unlike this protocol's other verbs, an unknown koid is *parked* rather
    /// than rejected: an application sends its title as soon as its toolkit
    /// first synchronizes, which races the WM's `ChildViewWatcher` resolving
    /// that view's `ViewRef`. See documentation/c1b_live_window_titles.md §3.2.
    pub(crate) fn handle_set_title(&mut self, koid: u64, raw: &str) -> Result<(), Error> {
        let title = sanitize_client_title(raw);
        let Some(id) = self.tile_for_koid(koid) else {
            // A17: park it on the koid's record (a popup or shell surface that
            // has resolved has no title to take; it is dropped).
            let owned = raw.to_string();
            match self.views.park(koid, move |p| p.title = Some(owned)) {
                crate::view_registry::ParkOutcome::AlreadyResolved => {
                    log::debug!("SetTitle: koid {koid} is not a window; ignored")
                }
                outcome => {
                    info!("SetTitle: view_ref_koid {koid} not resolved yet; holding title");
                    Self::log_park_eviction("SetTitle", outcome);
                }
            }
            return Ok(());
        };
        self.apply_client_title(&id, title)
    }

    /// `WindowSelf.SetDecorations` (C6) — the application declaring whether it
    /// draws its own titlebar.
    ///
    /// Parked on an unresolved koid exactly like `SetTitle`, and for exactly
    /// the same reason: a runtime declares as soon as it has a koid, which
    /// races the WM's `ChildViewWatcher`. Losing the declaration would leave a
    /// libcosmic app permanently double-decorated, which is the bug this task
    /// exists to fix.
    pub(crate) fn handle_set_decorations(
        &mut self,
        koid: u64,
        mode: crate::render::decorations::DecorationMode,
    ) -> Result<(), Error> {
        let Some(id) = self.tile_for_koid(koid) else {
            match self.views.park(koid, |p| p.decorations = Some(mode)) {
                crate::view_registry::ParkOutcome::AlreadyResolved => {
                    log::debug!("SetDecorations: koid {koid} is not a window; ignored")
                }
                outcome => {
                    info!(
                        "SetDecorations: view_ref_koid {koid} not resolved yet; holding {mode:?}"
                    );
                    Self::log_park_eviction("SetDecorations", outcome);
                }
            }
            return Ok(());
        };
        self.apply_decorations(&id, mode)
    }

    /// Apply a decoration mode to a resolved tile.
    ///
    /// C6 §1 lists mid-life *negotiation* as a non-goal, and there is none —
    /// no round trip, no way for the WM to ask. But a self-declaration
    /// necessarily arrives after `PresentView`, so applying it to a live
    /// window is not optional; it is this function, and handling it removes an
    /// ordering constraint between two asynchronous channels that would
    /// otherwise have to hold for every future client.
    ///
    /// In practice nothing is ever seen in the wrong mode: a runtime declares
    /// while its window is still waiting for its `ViewRef` to resolve, which
    /// is before the window enters the model and therefore before it is laid
    /// out or presented.
    pub(crate) fn apply_decorations(
        &mut self,
        id: &TileId,
        mode: crate::render::decorations::DecorationMode,
    ) -> Result<(), Error> {
        let Some(tile) = self.tiles.get_mut(id) else { return Ok(()) };
        if tile.decorations == mode {
            return Ok(());
        }
        tile.decorations = mode;
        info!("SetDecorations: {id} is now {mode:?}");
        // A window that no longer draws a WM titlebar has no use for its title
        // tile.
        //
        // **Detach it from its frame before releasing it.** `ReleaseTransform`
        // only marks a transform for destruction "once it is no longer
        // referenced"; a released transform that is still a child keeps
        // rendering its last content forever. The first version of this
        // released without detaching and left a *frozen* titlebar behind every
        // CSD window — rastered at whatever width the window had in the few
        // hundred milliseconds before the declaration arrived, and immune to
        // every later relayout and restyle because nothing owned it any more.
        // It was invisible while the window stayed that width and appeared the
        // moment tiling resized it.
        //
        // The dismiss path never hit this because it releases the whole frame,
        // which takes the subtree with it; here the frame survives.
        if !mode.has_title_tile() {
            if let Some(chrome_tile) = self.visuals.chrome_tiles.remove(id) {
                if let Some(frame) = self.visuals.frames.get(id) {
                    let _ =
                        self.flatland.remove_child(&frame.transform_id, &chrome_tile.transform_id);
                }
                chrome_tile.release_resources(&self.flatland);
            }
            self.visuals.rendered_titles.remove(id);
            self.visuals.rendered_caps.remove(id);
        } else {
            // Csd -> Ssd on a live window would need a title tile allocated
            // back, which is async (a sysmem buffer) and this path is not.
            // Nothing does it today: the runtime declares CLIENT_SIDE once and
            // a launcher declares before the window exists. Warn rather than
            // silently leaving a window with no titlebar at all.
            warn!(
                "SetDecorations: {id} asked to return to server-side decorations; \
                 re-decorating a live window is not supported, so it stays undecorated"
            );
        }
        // The client area's height changed, so this is a real relayout, not a
        // restyle.
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    // --- C6a: moving and resizing a client-decorated window ------------

    /// C6: who draws `id`'s titlebar. `Ssd` for anything unknown, which is the
    /// safe default — a window with neither a WM titlebar nor its own cannot
    /// be moved or closed.
    pub(crate) fn decorations_of(&self, id: &TileId) -> crate::render::decorations::DecorationMode {
        self.tiles.get(id).map(|t| t.decorations).unwrap_or_default()
    }

    /// The decoration mode that governs this window's **geometry and input**,
    /// as opposed to the one it declared.
    ///
    /// The two differ for a **fullscreen** window, which gets
    /// `DecorationMode::None`: no title strip, no gutter, no move band, no
    /// resize bands. Use this for anything that asks *where does the client
    /// area start* or *what is under the pointer*; use `decorations_of` for
    /// anything that asks *does this window own a title tile*, because that
    /// drives allocation and must not follow a transient state.
    pub(crate) fn effective_decorations_of(
        &self,
        id: &TileId,
    ) -> crate::render::decorations::DecorationMode {
        crate::render::decorations::effective(self.decorations_of(id), self.model.state_of(id))
    }

    /// Store a sanitized client title on a resolved tile and repaint if it
    /// actually changed. The change detection matters: `reconcile_chrome_tiles`
    /// would also catch it via `chrome_diff::retitled`, but a no-op title is
    /// then still paying for a whole `layout_tiles` + present.
    pub(crate) fn apply_client_title(
        &mut self,
        id: &TileId,
        title: Option<String>,
    ) -> Result<(), Error> {
        let Some(tile) = self.tiles.get_mut(id) else { return Ok(()) };
        if tile.client_title == title {
            return Ok(());
        }
        tile.client_title = title;
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    /// `WindowSelf.RequestState` — advisory. The WM stays authoritative:
    /// requests during a grab are dropped, `SNAPPED` is always ignored (its
    /// edge and fraction are WM policy, not client state), and a request for
    /// the state a window is already in is a no-op rather than a toggle.
    pub(crate) fn handle_request_state(
        &mut self,
        koid: u64,
        state: fwin::WindowState,
    ) -> Result<(), Error> {
        use crate::self_requests::{StateAction, decide_request_state};

        let id = self.tile_for_koid(koid);
        let current = id.as_ref().map(|id| self.model.state_of(id)).unwrap_or_default();
        let action =
            decide_request_state(id.is_some(), self.pointer.grab.is_active(), current, state);
        let id = match (action, id) {
            (StateAction::Ignore(reason), id) => {
                info!("RequestState({state:?}) for {id:?} ignored: {reason:?}");
                return Ok(());
            }
            (_, Some(id)) => id,
            (_, None) => return Ok(()),
        };

        let (work, disp) = (self.root_rect(), self.display_rect());
        match action {
            StateAction::Restore => {
                // D2: un-minimizing animates; returning from maximized or
                // snapped does not (that is D3/D4's territory). The transition
                // starts **before** `finish_state_change`, which lays out *and
                // presents* -- the ordering rule `action_restore_last` records.
                let was_minimized = self.model.is_minimized(&id);
                self.model.restore(&id, work, disp);
                self.focus.minimize_stack.retain(|t| t != &id);
                if was_minimized {
                    self.start_transition(
                        &id,
                        crate::render::transitions::TransitionKind::Restoring,
                    );
                }
            }
            StateAction::Minimize => {
                // Delegate rather than re-implement: `minimize_tile` is the
                // verb the C2 titlebar control, `Mod+Down` and E0's
                // `WindowManager.Minimize` all use, and it is where D2's
                // minimize transition is started. C6c shipped with this arm
                // duplicating the model call instead, so an application
                // minimizing itself was the one path that vanished without
                // animating -- a verb with two implementations, which is the
                // shape C6a's restore-under-cursor bug also had.
                return self.minimize_tile(&id);
            }
            // `toggle_*` goes to the target state from *any* other state,
            // including Minimized, so un-minimizing into it is one step —
            // but the minimize stack must let go of the window either way.
            StateAction::Maximize => {
                self.focus.minimize_stack.retain(|t| t != &id);
                self.model.toggle_maximize(&id, work, disp);
            }
            StateAction::Fullscreen => {
                self.focus.minimize_stack.retain(|t| t != &id);
                self.model.toggle_fullscreen(&id, work, disp);
            }
            StateAction::Ignore(_) => unreachable!("handled above"),
        }
        self.finish_state_change(&id)
    }

    /// Re-apply layout after an A6 state transition: push the new rects to
    /// Flatland (hiding minimized viewports), redraw chrome, present,
    /// follow Scenic focus to the model's focused window, and persist the
    /// affected window's restore geometry.
    pub(crate) fn finish_state_change(&mut self, id: &TileId) -> Result<(), Error> {
        // D2b: this function runs **before** the layout, so `laid_out_rects`
        // still holds where the window was. Capturing it here is what lets
        // maximize, restore, snap and fullscreen animate from every route --
        // `Mod+Up`, a titlebar control, a double-click, and a libcosmic app's
        // own button -- without any of them knowing about animation.
        //
        // The drag-to-restore gesture is excluded for free: it calls
        // `layout_tiles` directly and never comes through here, which is what
        // keeps a window following the pointer instead of animating away from
        // it.
        let before = self.motion.laid_out_rects.get(id).copied();
        // D2d: prepare **before** the layout. The entry values and, for a
        // shrink, the viewport pin have to be in place by the time
        // `layout_tiles` runs -- it is the pass that would otherwise tell the
        // client its new size, and a client that has repainted small cannot be
        // un-repainted.
        let after = self.predicted_rects().get(id).copied();
        let prepared = self.prepare_geometry_transition(id, before, after);
        self.layout_tiles()?;
        if let Some(steps) = prepared {
            self.start_prepared_steps(id, steps);
        }
        self.queue_present();
        // A15: the WM keeps Scenic focus (see `request_scenic_focus_to_wm`).
        self.request_scenic_focus_to_wm();
        self.save_window_state(id);
        Ok(())
    }

    /// A9: switch the active workspace. Shows the target workspace's windows,
    /// parks the rest (via `layout_tiles`), redraws chrome, and moves Scenic
    /// focus to the new active workspace's focused window (or the WM root).
    pub(crate) fn switch_workspace(&mut self, index: usize) -> Result<(), Error> {
        // E4: the launcher is per-display, not per-workspace; leaving takes
        // it down rather than carrying it along (design SS8.9).
        self.hide_toggled_surfaces()?;
        self.switch_workspace_carrying(index, None)
    }

    /// A9 + D5: switch workspaces, optionally **carrying** a window with you.
    ///
    /// `carried` is exempt from the swipe: it stays exactly where it is on
    /// screen while the rest of the desktop slides past it. That is what
    /// `Mod+Shift+N` should look like — the window came *with* the user, so
    /// having it fly in from the far edge alongside windows that were already
    /// there is the one reading of the animation that is untrue.
    pub(crate) fn switch_workspace_carrying(
        &mut self,
        index: usize,
        carried: Option<&TileId>,
    ) -> Result<(), Error> {
        // A13: a workspace switch commits any running cycle. The ring is the
        // active workspace's, so carrying it across would step onto windows
        // that are no longer on screen.
        self.end_cycle(/*commit=*/ true);
        // A8 phase 3: and dismisses every popup. A menu belongs to a moment as
        // much as to a window.
        self.dismiss_all_popups(crate::popup::DismissCause::WorkspaceSwitch)?;
        // D5: the direction and the outgoing set are both properties of the
        // world *before* the switch, so they are read first.
        let from = self.model.active_index();
        let leaving: Vec<TileId> = self
            .model
            .window_ids()
            .into_iter()
            .filter(|id| self.visuals.frames.contains_key(id) && !self.model.is_minimized(id))
            .collect();
        if !self.model.switch_to(index) {
            return Ok(());
        }
        info!("Switched to workspace {}", index);
        // Registered **before** the layout, so the park sweep defers to the
        // leaving windows, and the entry offsets are on the frames before the
        // present -- the ordering rule D2c and D2d each paid for once.
        let prepared = self.prepare_workspace_swipe(from, index, &leaving, carried);
        self.layout_tiles()?;
        for (id, step) in prepared {
            self.animate_property(id, step.kind, step.from, step.to, step.style);
        }
        self.queue_present();
        // A15: the WM keeps Scenic focus (see `request_scenic_focus_to_wm`).
        self.request_scenic_focus_to_wm();
        Ok(())
    }

    /// A9: move the focused window to another workspace, preserving its
    /// geometry and A6 state. The window leaves the current view (parked by
    /// `layout_tiles`) and focus falls to a survivor here.
    pub(crate) fn move_focused_to_workspace(&mut self, index: usize) -> Result<(), Error> {
        let id = match self.model.focused().cloned() {
            Some(id) => id,
            None => return Ok(()),
        };
        // End any active grab on the window being moved.
        if self.pointer.grab.target() == Some(&id) {
            self.pointer.grab.end();
            self.pointer.grab_button = None;
            self.pointer.pending_snap = None;
            self.visuals.chrome_layer.snap_preview = None;
        }
        if !self.model.move_window_to(&id, index) {
            return Ok(());
        }
        info!("Moved {id} to workspace {index}; following it");
        // A9: **follow the window**. Sending a window somewhere you cannot see
        // leaves nothing on screen to confirm it arrived, or where -- the
        // window simply vanishes and the user is left to check by hand. So the
        // move is one gesture with the switch, and focus lands on the window
        // that moved rather than on whatever the destination happened to be
        // focusing. `switch_workspace` does the layout, the present and the
        // Scenic focus request, so this must not repeat them.
        // D5: the moved window is **carried**, not entering -- it stays put on
        // screen while the rest of the desktop swipes past it.
        self.switch_workspace_carrying(index, Some(&id))?;
        self.focus_tile_by_id(&id);
        Ok(())
    }

    pub(crate) fn list_views(&self) -> Vec<window::ListedView> {
        self.model
            .leaves()
            .into_iter()
            .enumerate()
            .map(|(pos, (TileId(id), _))| window::ListedView { position: pos as u64, id })
            .collect()
    }

    pub(crate) fn set_tile_order(
        &mut self,
        old_position: usize,
        new_position: usize,
    ) -> Result<(), Error> {
        if old_position == new_position {
            return Ok(());
        }
        let ids: Vec<TileId> = self.model.leaves().into_iter().map(|(id, _)| id).collect();
        let len = ids.len();
        if old_position >= len || new_position >= len {
            warn!("SetOrder out-of-bounds: old={old_position} new={new_position} len={len}");
            return Ok(());
        }
        self.model.swap(&ids[old_position], &ids[new_position]);
        self.layout_tiles()
    }

    pub(crate) fn cycle_tiles(&mut self) -> Result<(), Error> {
        let ids: Vec<TileId> = self.model.leaves().into_iter().map(|(id, _)| id).collect();
        if ids.len() < 2 {
            return Ok(());
        }
        self.model.swap(&ids[0], &ids[ids.len() - 1]);
        self.layout_tiles()?;
        if let Some(id) = self.model.focused().cloned() {
            self.focus_tile_by_id(&id);
        }
        Ok(())
    }
}
