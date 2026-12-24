// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use anyhow::Error;
use fidl_fuchsia_input as fuchsia_input;
use fidl_fuchsia_ui_input3 as input3;
use fuchsia_component::client::connect_to_protocol;
use log::{error, info};

use crate::layout::{Dir, SnapEdge};
use crate::wm::CamelliaWm;

/// F3b: `Some(true)` for the power key's press (counted), `Some(false)`
/// for its other edges (swallowed too, so no app sees the key), `None` for
/// any other key.
pub(crate) fn power_key(
    key: Option<fuchsia_input::Key>,
    type_: input3::KeyEventType,
) -> Option<bool> {
    (key == Some(fuchsia_input::Key::Power)).then_some(type_ == input3::KeyEventType::Pressed)
}

/// F3b: one press to the accounts daemon (`camellia.accounts.PowerKey`),
/// which publishes it as a power button press. A fresh connection is fine:
/// the daemon is not below the window manager (H7's rule).
fn report_power_key() {
    crate::scope::jobs().spawn_local(async {
        match connect_to_protocol::<fidl_camellia_accounts::PowerKeyMarker>() {
            Ok(key) => match key.pressed().await {
                Ok(()) => info!("F3b: the power key, counted as a power button press"),
                Err(e) => info!("F3b: PowerKey.Pressed failed ({e:?}); the press is lost"),
            },
            Err(e) => info!("F3b: no camellia.accounts.PowerKey ({e:?}); the press is lost"),
        }
    });
}

impl CamelliaWm {
    pub(crate) fn walk_focus(&mut self, dir: Dir) -> Result<(), Error> {
        // `move_focus` commits the change to the model, so `focus_tile_by_id`
        // would see the window as already focused and skip the redraw it owes.
        // Apply the change directly instead.
        if let Some(focused) = self.model.move_focus(dir) {
            self.apply_focus_change(&focused);
        }
        Ok(())
    }

    /// D2e: swap the focused window with its neighbour in `dir`, animated.
    ///
    /// The swap itself predates this: `move_focus` names the target, focus goes
    /// straight back, and `Workspace::swap` exchanges the two leaves' payloads
    /// so the *cells* stay put and their occupants trade places. What D2e adds
    /// is that both windows **travel** there, and that the one being carried
    /// draws on top of the one it displaces while they cross.
    ///
    /// The animation is D2c's `prepare_layout_change` verbatim — a third
    /// trigger for one mechanism — which is what buys the three ordering fixes
    /// D2, D2c and D2d each paid a bug for: predict the after-rects *before*
    /// laying out, apply every window's entry values before any present, and
    /// start no tween until all of them are prepared.
    pub(crate) fn walk_swap(&mut self, dir: Dir) -> Result<(), Error> {
        let original_focused = match self.model.focused().cloned() {
            Some(id) => id,
            None => return Ok(()),
        };
        // The walk is only used to name the swap target; focus is put back
        // where it was immediately, so nothing is owed to the screen here.
        let target_focused = self.model.move_focus(dir);
        self.model.focus(original_focused.clone());

        let Some(target) = target_focused else { return Ok(()) };
        if target == original_focused {
            return Ok(());
        }

        // Where both windows are now; the layout below writes where they end
        // up, and the difference is what animates.
        let before = self.motion.laid_out_rects.clone();
        self.model.swap(&original_focused, &target);
        // The carried window goes on top of the one it displaces, for the
        // crossing. Consumed by the layout immediately below.
        self.motion.swap_raise = Some((original_focused.clone(), target));

        let prepared = self.prepare_layout_change(&before);
        self.layout_tiles()?;
        for (id, steps) in prepared {
            self.start_prepared_steps(&id, steps);
        }
        self.queue_present();
        // Focus never actually moved, so this is the no-op it looks like; kept
        // because it is also what answers an E0 attention request on the window.
        self.focus_tile_by_id(&original_focused);
        Ok(())
    }

    /// Keyboard resize step in pixels for floating windows.
    const RESIZE_STEP_PX: i32 = 40;
    /// Keyboard resize step (ratio) for tiled windows.
    const RESIZE_STEP_RATIO: f32 = 0.05;

    /// Resize the focused window. `grow` selects grow vs shrink; `horiz`
    /// selects the width vs height axis (used for floating windows).
    pub(crate) fn resize_focused(&mut self, grow: bool, horiz: bool) -> Result<(), Error> {
        let focused = match self.model.focused().cloned() {
            Some(id) => id,
            None => return Ok(()),
        };
        if self.model.is_floating(&focused) {
            let step = if grow { Self::RESIZE_STEP_PX } else { -Self::RESIZE_STEP_PX };
            if horiz {
                self.model.resize_floating_by(&focused, step, 0);
            } else {
                self.model.resize_floating_by(&focused, 0, step);
            }
            self.layout_tiles()?;
            self.queue_present();
            self.save_window_state(&focused);
        } else {
            // Tiled: nudge the focused leaf's split. The BSP grows the
            // focused leaf for a positive delta regardless of axis.
            let delta = if grow { Self::RESIZE_STEP_RATIO } else { -Self::RESIZE_STEP_RATIO };
            self.model.adjust_split(delta);
            self.layout_tiles()?;
            self.queue_present();
        }
        Ok(())
    }

    // --- A6 window-state actions --------------------------------------

    pub(crate) fn action_maximize(&mut self) -> Result<(), Error> {
        let id = match self.focused_floating_id() {
            Some(id) => id,
            None => return Ok(()),
        };
        self.maximize_tile(&id)
    }

    pub(crate) fn action_fullscreen(&mut self) -> Result<(), Error> {
        let id = match self.focused_floating_id() {
            Some(id) => id,
            None => return Ok(()),
        };
        let (work, disp) = (self.root_rect(), self.display_rect());
        self.model.toggle_fullscreen(&id, work, disp);
        self.finish_state_change(&id)
    }

    pub(crate) fn action_snap(&mut self, edge: SnapEdge) -> Result<(), Error> {
        let id = match self.focused_floating_id() {
            Some(id) => id,
            None => return Ok(()),
        };
        let (work, disp) = (self.root_rect(), self.display_rect());
        self.model.snap(&id, edge, work, disp);
        self.finish_state_change(&id)
    }

    pub(crate) fn action_restore_or_minimize(&mut self) -> Result<(), Error> {
        let id = match self.focused_floating_id() {
            Some(id) => id,
            None => return Ok(()),
        };
        let (work, disp) = (self.root_rect(), self.display_rect());
        let was_normal = self.model.state_of(&id) == crate::layout::WindowState::Normal;
        self.model.restore_or_minimize(&id, work, disp);
        if was_normal && self.model.is_minimized(&id) {
            self.focus.minimize_stack.push(id.clone());
            info!("Minimized {id}");
            // D2: start the shrink *before* laying out, so the park sweep in
            // `layout_tiles` sees the transition and leaves the window on
            // screen for it. It parks itself when the tween lands.
            self.start_transition(&id, crate::render::transitions::TransitionKind::Minimizing);
        }
        // Deliberately no `Restoring` transition here. `restore_or_minimize`
        // does nothing to an already-minimized window (`Minimized => {}`), so
        // the only "restore" it performs is maximized/snapped -> Normal, where
        // the window is already on screen at full size: growing it from the
        // minimize entry values would fade it in from nowhere. Un-minimizing
        // is `Mod+Shift+M` alone.
        self.finish_state_change(&id)
    }

    pub(crate) fn action_restore_last(&mut self) -> Result<(), Error> {
        // Restore the most-recently-minimized window *on the active
        // workspace*. `minimize_stack` is global, so a window minimized on
        // another workspace must stay queued (restorable once the user
        // switches there) rather than being consumed here (the WorkspaceSet
        // derefs `is_minimized` to the active workspace only).
        let active = self.model.active_index();
        let pos = self.focus.minimize_stack.iter().rposition(|id| {
            self.tiles.contains_key(id)
                && self.model.workspace_of(id) == Some(active)
                && self.model.is_minimized(id)
        });
        if let Some(pos) = pos {
            let id = self.focus.minimize_stack.remove(pos);
            let (work, disp) = (self.root_rect(), self.display_rect());
            self.model.restore(&id, work, disp);
            info!("Restored minimized {id}");
            // D2: **before** the layout, not after. `finish_state_change` lays
            // out *and presents*, so a transition started after it would let
            // one frame reach the screen with the window already un-parked at
            // full size and full opacity -- a visible flash of the finished
            // state, immediately before the animation that builds up to it.
            // Starting first means the entry values (scale 0.85, opacity 0) are
            // already applied when that present happens.
            //
            // `model.restore` has already raised and focused the window, so the
            // layout this precedes puts it at the front of the z-order for the
            // whole animation.
            self.start_transition(&id, crate::render::transitions::TransitionKind::Restoring);
            return self.finish_state_change(&id);
        }
        // Drop entries for windows that no longer exist so the stack stays
        // bounded; leave still-minimized windows on other workspaces queued.
        self.focus.minimize_stack.retain(|id| self.tiles.contains_key(id));
        Ok(())
    }

    /// Handle a key while the keyboard resize sub-mode is active. Returns
    /// `true` if the key was consumed by the mode (resize step or exit),
    /// `false` if it should fall through to normal handling (which also
    /// exits the mode).
    pub(crate) fn handle_resize_key(&mut self, key: fuchsia_input::Key) -> Result<bool, Error> {
        use fuchsia_input::Key;
        match key {
            Key::Escape | Key::Enter | Key::R => {
                self.kbd.resize_mode = false;
                info!("Left resize mode");
                Ok(true)
            }
            Key::H | Key::Left => {
                self.resize_focused(/*grow=*/ false, /*horiz=*/ true)?;
                Ok(true)
            }
            Key::L | Key::Right => {
                self.resize_focused(true, true)?;
                Ok(true)
            }
            Key::K | Key::Up => {
                self.resize_focused(false, false)?;
                Ok(true)
            }
            Key::J | Key::Down => {
                self.resize_focused(true, false)?;
                Ok(true)
            }
            _ => {
                // Unknown key: leave the mode and let normal handling run.
                self.kbd.resize_mode = false;
                Ok(false)
            }
        }
    }

    pub(crate) fn process_key_event(
        &mut self,
        event: input3::KeyEvent,
        responder: input3::KeyboardListenerOnKeyEventResponder,
    ) -> Result<(), Error> {
        // G3: the configuration used to be re-read from a file here -- which
        // is why B8 found live reload was keyboard-gated (H8). It now arrives
        // by hanging get, as `MessageInternal::ConfigUpdated`.
        let type_ = event.type_.unwrap_or(input3::KeyEventType::Released);
        self.note_input();
        // F3: a key that wakes the screen, and its release, reach nothing.
        if self.screen_key(
            event.key.map(|k| k.into_primitive()),
            crate::screen_power::KeyEdge::of(type_),
        )? {
            let _ = responder.send(input3::KeyEventStatus::Handled);
            return Ok(());
        }
        // F3b: the power key is the power button's stand-in on machines whose
        // button never reaches `fuchsia.power.button` (x64). Whatever the
        // curtain: the accounts daemon decides who answers a press.
        if let Some(press) = power_key(event.key, type_) {
            if press {
                report_power_key();
            }
            let _ = responder.send(input3::KeyEventStatus::Handled);
            return Ok(());
        }
        // U5: behind the curtain the window manager handles nothing itself --
        // no hotkey, not even the lock key -- and every key goes to the greeter.
        let curtain = self.curtain();

        if let Some(key) = event.key.filter(|_| curtain.runs_shortcuts()) {
            // Track state of mod_key if it matches. The predicate is
            // `is_mod_key`, not `parse_key`, because the default `mod_key`
            // ("Mod") names a policy rather than a key and parses to `None` --
            // see `is_mod_key`.
            if is_mod_key(&self.config.mod_key, key) {
                self.kbd.mod_pressed = mod_latch(self.kbd.mod_pressed, type_);
                // C6a: the one line that answers "did the modifier key itself
                // ever reach the window manager?". A chord never needs to know
                // -- it reads the modifier bits carried on the event that
                // completes it -- so `Mod+T` working proves nothing about this.
                // The event *type* is logged too, because `SYNC`/`CANCEL` were
                // what the stuck-modifier bug was made of and they are
                // indistinguishable from a repeated press without it.
                info!(
                    "C6a: modifier {key:?} {type_:?} -> {} (mod_pressed={})",
                    if self.kbd.mod_pressed { "down" } else { "up" },
                    self.kbd.mod_pressed
                );
                // If it is a custom modifier key (like CapsLock), consume it.
                if self.config.mod_key != "Mod"
                    && self.config.mod_key != "Alt"
                    && self.config.mod_key != "Meta"
                    && self.config.mod_key != "Ctrl"
                {
                    let _ = responder.send(input3::KeyEventStatus::Handled);
                    return Ok(());
                }
            }

            // A13 §2.4: the reachability probe. `Mod` alone does not usefully
            // reach the guest (C6a) and `Alt+Tab` is a chord the *host*
            // desktop may claim before AEMU ever sees it, so one line per Tab
            // separates the three outcomes a failed hand test leaves tangled:
            // no line (the host swallowed it), a line with no ALT/META bit
            // (the chord never formed), or a line with the bit and no focus
            // change (the defect is ours). Kept, like C6a's `mod_pressed`
            // line, because the question comes back on every new machine.
            if key == fuchsia_input::Key::Tab {
                info!(
                    "A13 probe: Tab {type_:?} modifiers={:?} mod_pressed={}",
                    event.modifiers, self.kbd.mod_pressed
                );
            }
            if key == fuchsia_input::Key::Space {
                info!(
                    "Space probe: {type_:?} modifiers={:?} mod_pressed={} mod_key={}",
                    event.modifiers, self.kbd.mod_pressed, self.config.mod_key
                );
            }

            // S6d: Escape cancels a drag -- the innermost transient thing of
            // all, since the pointer is held for it.
            if key == fuchsia_input::Key::Escape
                && type_ == input3::KeyEventType::Pressed
                && self.dnd.drag.is_some()
            {
                self.cancel_drag("Escape");
                let _ = responder.send(input3::KeyEventStatus::Handled);
                return Ok(());
            }

            // A8 phase 3: Escape dismisses every open popup, and is consumed
            // when it does. Checked before the grab-mode cancel and before the
            // hotkey table for the same reason C6b is checked before the
            // resize sub-mode: two handlers must not both claim one key, and
            // the innermost transient thing wins.
            if key == fuchsia_input::Key::Escape
                && type_ == input3::KeyEventType::Pressed
                && self.has_popups()
            {
                self.dismiss_all_popups(crate::popup::DismissCause::Escape)?;
                let _ = responder.send(input3::KeyEventStatus::Handled);
                return Ok(());
            }

            // E4: Escape hides a shown toggleable surface (the launcher),
            // after the popups (innermost transient first) and before grab
            // mode, for the reason above.
            if key == fuchsia_input::Key::Escape
                && type_ == input3::KeyEventType::Pressed
                && self.any_toggle_shown()
            {
                self.hide_toggled_surfaces()?;
                let _ = responder.send(input3::KeyEventStatus::Handled);
                return Ok(());
            }

            // C6b: Escape cancels an armed grab mode. Checked before the
            // resize sub-mode so the two cannot both claim the key, and only
            // on the press edge so the release does not re-arm anything.
            if self.pointer.grab_armed
                && key == fuchsia_input::Key::Escape
                && type_ == input3::KeyEventType::Pressed
            {
                self.disarm_grab_mode();
                info!("C6b: grab mode cancelled by Escape");
                let _ = responder.send(input3::KeyEventStatus::Handled);
                return Ok(());
            }

            // Keyboard resize sub-mode intercepts movement keys (and the
            // exit keys) regardless of modifiers; unknown keys leave the
            // mode and fall through to normal handling.
            if self.kbd.resize_mode {
                if type_ == input3::KeyEventType::Pressed {
                    if self.handle_resize_key(key)? {
                        let _ = responder.send(input3::KeyEventStatus::Handled);
                        return Ok(());
                    }
                } else {
                    let _ = responder.send(input3::KeyEventStatus::Handled);
                    return Ok(());
                }
            }

            // Check configuration keybindings: active mode table first, then
            // shared bindings.
            let mode_bindings = if self.motion.tiling_mode {
                &self.config.tiling_keybindings
            } else {
                &self.config.floating_keybindings
            };
            let mut is_hotkey = false;
            let mut matched_action = None;
            for (combo_str, action_str) in
                mode_bindings.iter().chain(self.config.keybindings.iter())
            {
                if let Some(combo) = KeyCombo::parse(combo_str) {
                    if combo.matches(&event, self.kbd.mod_pressed, &self.config.mod_key) {
                        is_hotkey = true;
                        if type_ == input3::KeyEventType::Pressed {
                            matched_action = Action::parse(action_str);
                        }
                        break;
                    }
                }
            }

            // A13: end the cycle session on the first key that is not another
            // step. Decided **after** the keybinding match, because *which key
            // steps is a config question* -- the first version tested `key ==
            // Tab` and the moment the chord was rebound to `Mod+A` every step
            // committed the session, so the ring was rebuilt from the origin
            // each press and `Mod+A` alternated between two windows forever.
            // (Backwards still walked the whole set, which is what made it look
            // like a FEMU quirk rather than a bug: a one-step-from-scratch walk
            // is degenerate forwards and correct backwards.)
            if self.focus.cycle.is_some() && type_ == input3::KeyEventType::Pressed {
                match cycle_key_effect(key, matched_action.as_ref()) {
                    CycleKey::Step | CycleKey::Ignore => {}
                    CycleKey::Cancel => {
                        self.end_cycle(/*commit=*/ false);
                        let _ = responder.send(input3::KeyEventStatus::Handled);
                        return Ok(());
                    }
                    CycleKey::Commit => self.end_cycle(/*commit=*/ true),
                }
            }

            if is_hotkey {
                if let Some(action) = matched_action {
                    self.execute_action(&action)?;
                }
                let _ = responder.send(input3::KeyEventStatus::Handled);
                return Ok(());
            }
        }

        // A12: translate through the active layout. After the chords (which
        // match on the physical key and are layout-independent), before the
        // forward. A consumed event (a dead key) is answered here and never
        // reaches the client; a rewritten one carries the layout's character
        // in `key_meaning`, which is the one field a client reads for text.
        let translation = {
            use crate::render::keyboard_layout::{KeyPress, Translation};
            match event.key {
                Some(key) => {
                    let press = KeyPress {
                        usage: (key.into_primitive() & 0xffff) as u16,
                        pressed: matches!(type_, input3::KeyEventType::Pressed),
                        mods: key_mods(&event),
                        shortcut: is_shortcut(&event),
                    };
                    crate::render::keyboard_layout::translate(
                        self.kbd.layouts.active(),
                        &mut self.kbd.compose,
                        press,
                    )
                }
                None => Translation::Passthrough,
            }
        };
        let events: Vec<input3::KeyEvent> = {
            use crate::render::keyboard_layout::Translation;
            match translation {
                Translation::Consume => {
                    let _ = responder.send(input3::KeyEventStatus::Handled);
                    return Ok(());
                }
                Translation::Passthrough => vec![event],
                Translation::Rewrite(c) => vec![with_codepoint(event, c)],
                Translation::Two { first, then } => {
                    // A dead key that did not compose: its standalone form as
                    // a press-release pair of its own, then the character.
                    let mut pressed = with_codepoint(event.clone(), first);
                    pressed.type_ = Some(input3::KeyEventType::Pressed);
                    let mut released = pressed.clone();
                    released.type_ = Some(input3::KeyEventType::Released);
                    vec![pressed, released, with_codepoint(event, then)]
                }
            }
        };

        // Forward keys to client. E4: while a toggleable shell surface (the
        // launcher) is shown, *its* listener is the target -- a routing
        // fact, not a focus change: the focused window keeps its focus and
        // gets no `WatchFocused` edge, so dismissing the launcher hands
        // typing straight back to it.
        // B36: one answer for "who has the keyboard", shared with the
        // clipboard's focus feed (`keyboard_owner_koid`).
        let koid = self.keyboard_owner_koid().map(zx::Koid::from_raw);
        // B25: only a target with a listener can be delivered to, so that is
        // what the ledger tracks -- a window that has not registered one yet
        // is "no target", and a key held across its arrival is synced to it.
        let target =
            koid.filter(|k| self.kbd.client_listeners.contains_key(k)).map(|k| k.raw_koid());
        // G4b: typing into an application hides the pointer until it moves;
        // not into one that does not respond, whose spinner says so (G4c).
        if target.is_some_and(|k| self.lifecycle.pings.is_responding(k))
            && events.iter().any(is_typing)
        {
            self.hide_cursor_for_typing();
        }

        // G4c: the client has something to handle.
        if let Some(koid) = target
            && events.iter().any(|e| e.type_ == Some(input3::KeyEventType::Pressed))
        {
            self.ping(koid);
        }

        // B25: route through the ledger, which prefixes a `CANCEL` to the
        // previous target and a `SYNC` to this one for every key still held
        // when the target moved. Grouped by listener, in order, so a prefix
        // reaches its listener before the event it prefixes.
        let mut batches: Vec<(u64, Vec<input3::KeyEvent>)> = Vec::new();
        for ev in events {
            for routed in self.kbd.key_forward.route(target, ev) {
                match batches.iter_mut().find(|(k, _)| *k == routed.koid) {
                    Some((_, evs)) => evs.push(routed.event),
                    None => batches.push((routed.koid, vec![routed.event])),
                }
            }
        }
        for (k, evs) in &batches {
            if Some(*k) != target {
                let cancels =
                    evs.iter().filter(|e| e.type_ == Some(input3::KeyEventType::Cancel)).count();
                info!("B25: cancel {cancels} held key(s) to koid {k} (lost the keyboard)");
            }
        }

        let mut responder = Some(responder);
        for (k, evs) in batches {
            let Some(listener) = self.kbd.client_listeners.get(&zx::Koid::from_raw(k)).cloned()
            else {
                continue;
            };
            let reply = if Some(k) == target { responder.take() } else { None };
            crate::scope::jobs().spawn_local(async move {
                let mut last = input3::KeyEventStatus::NotHandled;
                for ev in &evs {
                    match listener.on_key_event(ev).await {
                        Ok(status) => last = status,
                        Err(e) => {
                            error!("Failed to forward key event to client: {:?}", e);
                            last = input3::KeyEventStatus::NotHandled;
                            break;
                        }
                    }
                }
                if let Some(reply) = reply {
                    let _ = reply.send(last);
                }
            });
        }
        if let Some(responder) = responder {
            let _ = responder.send(input3::KeyEventStatus::NotHandled);
        }

        Ok(())
    }

    pub(crate) fn execute_action(&mut self, action: &Action) -> Result<(), Error> {
        match action {
            Action::FocusLeft => self.walk_focus(Dir::Left)?,
            Action::FocusRight => self.walk_focus(Dir::Right)?,
            Action::FocusUp => self.walk_focus(Dir::Up)?,
            Action::FocusDown => self.walk_focus(Dir::Down)?,
            Action::FocusNext => self.focus_cycle(/*forward=*/ true)?,
            Action::FocusPrev => self.focus_cycle(/*forward=*/ false)?,
            Action::SwapLeft => self.walk_swap(Dir::Left)?,
            Action::SwapRight => self.walk_swap(Dir::Right)?,
            Action::SwapUp => self.walk_swap(Dir::Up)?,
            Action::SwapDown => self.walk_swap(Dir::Down)?,
            Action::Close => {
                if let Some(focused) = self.model.focused().cloned() {
                    self.dismiss_tile_by_id(&focused)?;
                }
            }
            Action::ToggleFloat => {
                self.toggle_tiling_mode()?;
            }
            Action::ResizeMode => {
                self.kbd.resize_mode = true;
                info!("Entered resize mode (h/j/k/l or arrows resize; Esc/Enter/Mod+R to exit)");
            }
            Action::GrabMode => self.arm_grab_mode(),
            Action::Lock => crate::curtain::request_lock("the lock key"),
            Action::Monitor => {
                let _ = self.internal_sender.unbounded_send(
                    crate::messages::MessageInternal::WindowOpenMonitor { responder: None },
                );
            }
            Action::CycleLayout => self.cycle_layout(),
            Action::Maximize => self.action_maximize()?,
            Action::Fullscreen => self.action_fullscreen()?,
            Action::RestoreOrMinimize => self.action_restore_or_minimize()?,
            Action::Minimize => {
                // `minimize_tile` is the one implementation -- the same verb
                // the C2 titlebar control, E0's `WindowManager.Minimize` and
                // C6c's `RequestState` all call, and where D2's minimize
                // transition is started. It also covers tiled windows, which
                // `Mod+Down` deliberately does not.
                if let Some(id) = self.model.focused().cloned() {
                    self.minimize_tile(&id)?;
                }
            }
            Action::Hide => {
                if let Some(id) = self.model.focused().cloned() {
                    self.hide_tile(&id)?;
                }
            }
            Action::SnapLeft => self.action_snap(SnapEdge::Left)?,
            Action::SnapRight => self.action_snap(SnapEdge::Right)?,
            Action::RestoreLast => self.action_restore_last()?,
            Action::Launcher => self.toggle_shell_surface(crate::wm::LAUNCHER_NAME)?,
            Action::SwitchWorkspace(i) => self.switch_workspace(*i)?,
            Action::MoveToWorkspace(i) => self.move_focused_to_workspace(*i)?,
            Action::Launch(id) => {
                let id = id.clone();
                let launcher = match connect_to_protocol::<fidl_camellia_apps::LauncherMarker>() {
                    Ok(l) => l,
                    Err(e) => {
                        error!("Failed to connect to camellia.apps.Launcher: {e:?}");
                        return Ok(());
                    }
                };
                crate::scope::jobs().spawn_local(async move {
                    match launcher.launch(&id).await {
                        Ok(Ok(())) => info!("P1a: hotkey launched {id}"),
                        other => error!("P1a: hotkey launch of {id} failed: {other:?}"),
                    }
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    /// A13: step forward through the most-recently-used order (`Mod+Tab`).
    FocusNext,
    /// A13: step backwards through it (`Mod+Shift+Tab`).
    FocusPrev,
    SwapLeft,
    SwapRight,
    SwapUp,
    SwapDown,
    Close,
    ToggleFloat,
    ResizeMode,
    /// C6b: latch the pointer grab gesture until the next mouse press
    /// (`Mod+G`). The chord-armed twin of C6a's held-modifier drag.
    GrabMode,
    /// U5: lock the session (`Mod+Escape`).
    Lock,
    /// M1: open or raise the System Monitor (`Mod+Shift+Escape`). In the
    /// hotkey table, so it works while the focused app is frozen.
    Monitor,
    /// Toggle Maximized ↔ Normal (Mod+Up).
    Maximize,
    /// Toggle Fullscreen ↔ Normal (Mod+F).
    Fullscreen,
    /// E4: show or hide the launcher (`Mod+Return`).
    Launcher,
    /// Win11 Mod+Down: restore a managed window, else minimize a Normal one.
    RestoreOrMinimize,
    /// Minimize the focused window outright (`Mod+M`), whatever state it is
    /// in.
    Minimize,
    /// Hide the focused window instantly without animation (`Mod+H`), like
    /// macOS Hide; restorable via the dock or `Mod+Shift+M`.
    Hide,
    /// Snap the focused window to the left edge (Mod+Left); repeat cycles
    /// half → third → two-thirds.
    SnapLeft,
    /// Snap the focused window to the right edge (Mod+Right).
    SnapRight,
    /// Un-minimize and focus the most-recently minimized window (Mod+Shift+M).
    RestoreLast,
    /// A12: the next installed keyboard layout (Mod+Shift+Space).
    CycleLayout,
    /// A9: switch to workspace N (0-indexed internally).
    SwitchWorkspace(usize),
    /// A9: move the focused window to workspace N (0-indexed internally).
    MoveToWorkspace(usize),
    /// `launch:<app id>` (P1a §9): start the app, or bring it forward,
    /// through the app host.
    Launch(String),
}

impl Action {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "focus_left" => Some(Self::FocusLeft),
            "focus_right" => Some(Self::FocusRight),
            "focus_up" => Some(Self::FocusUp),
            "focus_down" => Some(Self::FocusDown),
            "focus_next" => Some(Self::FocusNext),
            "focus_prev" => Some(Self::FocusPrev),
            "swap_left" => Some(Self::SwapLeft),
            "swap_right" => Some(Self::SwapRight),
            "swap_up" => Some(Self::SwapUp),
            "swap_down" => Some(Self::SwapDown),
            "close" => Some(Self::Close),
            "toggle_float" => Some(Self::ToggleFloat),
            "resize_mode" => Some(Self::ResizeMode),
            "grab_mode" => Some(Self::GrabMode),
            "lock" => Some(Self::Lock),
            "monitor" => Some(Self::Monitor),
            "cycle_layout" => Some(Self::CycleLayout),
            "maximize" => Some(Self::Maximize),
            "fullscreen" => Some(Self::Fullscreen),
            "launcher" => Some(Self::Launcher),
            "restore_or_minimize" => Some(Self::RestoreOrMinimize),
            "minimize" => Some(Self::Minimize),
            "hide" => Some(Self::Hide),
            "snap_left" => Some(Self::SnapLeft),
            "snap_right" => Some(Self::SnapRight),
            "restore_last" => Some(Self::RestoreLast),
            s if s.starts_with("workspace:") => {
                // 1-indexed for users; stored 0-indexed.
                let n: usize = s.strip_prefix("workspace:").unwrap().trim().parse().ok()?;
                if n >= 1 { Some(Self::SwitchWorkspace(n - 1)) } else { None }
            }
            s if s.starts_with("move_to_workspace:") => {
                let n: usize = s.strip_prefix("move_to_workspace:").unwrap().trim().parse().ok()?;
                if n >= 1 { Some(Self::MoveToWorkspace(n - 1)) } else { None }
            }
            s if s.starts_with("launch:") => {
                let id = s.strip_prefix("launch:").unwrap().trim().to_string();
                Some(Self::Launch(id))
            }
            _ => None,
        }
    }
}

pub fn parse_key(s: &str) -> Option<fuchsia_input::Key> {
    use fuchsia_input::Key;
    match s.to_uppercase().as_str() {
        "A" => Some(Key::A),
        "B" => Some(Key::B),
        "C" => Some(Key::C),
        "D" => Some(Key::D),
        "E" => Some(Key::E),
        "F" => Some(Key::F),
        "G" => Some(Key::G),
        "H" => Some(Key::H),
        "I" => Some(Key::I),
        "J" => Some(Key::J),
        "K" => Some(Key::K),
        "L" => Some(Key::L),
        "M" => Some(Key::M),
        "N" => Some(Key::N),
        "O" => Some(Key::O),
        "P" => Some(Key::P),
        "Q" => Some(Key::Q),
        "R" => Some(Key::R),
        "S" => Some(Key::S),
        "T" => Some(Key::T),
        "U" => Some(Key::U),
        "V" => Some(Key::V),
        "W" => Some(Key::W),
        "X" => Some(Key::X),
        "Y" => Some(Key::Y),
        "Z" => Some(Key::Z),
        "0" => Some(Key::Key0),
        "1" => Some(Key::Key1),
        "2" => Some(Key::Key2),
        "3" => Some(Key::Key3),
        "4" => Some(Key::Key4),
        "5" => Some(Key::Key5),
        "6" => Some(Key::Key6),
        "7" => Some(Key::Key7),
        "8" => Some(Key::Key8),
        "9" => Some(Key::Key9),
        "ENTER" | "RETURN" => Some(Key::Enter),
        "SPACE" => Some(Key::Space),
        "TAB" => Some(Key::Tab),
        "ESCAPE" | "ESC" => Some(Key::Escape),
        "LEFT" => Some(Key::Left),
        "RIGHT" => Some(Key::Right),
        "UP" => Some(Key::Up),
        "DOWN" => Some(Key::Down),
        "CAPSLOCK" | "CAPS" => Some(Key::CapsLock),
        "GRAVE" | "GRAVEACCENT" | "`" | "~" | "BACKTICK" => Some(Key::GraveAccent),
        "LEFTALT" | "LALT" => Some(Key::LeftAlt),
        "RIGHTALT" | "RALT" => Some(Key::RightAlt),
        "LEFTCTRL" | "LCTRL" => Some(Key::LeftCtrl),
        "RIGHTCTRL" | "RCTRL" => Some(Key::RightCtrl),
        "LEFTMETA" | "LMETA" | "LEFTSUPER" | "LSUPER" => Some(Key::LeftMeta),
        "RIGHTMETA" | "RMETA" | "RIGHTSUPER" | "RSUPER" => Some(Key::RightMeta),
        _ => None,
    }
}

/// What a key press does to a running A13 cycle session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleKey {
    /// The key is bound to `focus_next`/`focus_prev`: another step, so the
    /// session survives and the keybinding machinery below walks it.
    Step,
    /// Escape: return focus to where the cycle started.
    Cancel,
    /// A modifier key. Emphatically **not** an end: on FEMU the `Mod`
    /// release arrives 0.345 ms after its press (C6a §12), bracketing only
    /// the chord it completes, so ending on it would collapse the gesture to
    /// "toggle the two most recent" and put the third window out of reach.
    Ignore,
    /// Anything else: the user has moved on, so the walk is what they meant.
    Commit,
}

/// Classify a key press against a live cycle session, given the action the A4
/// keybindings resolved it to (`None` if it is bound to nothing).
///
/// `action` first, and `key` only for the two keys that are not bindings:
/// **the step key is whatever the config says it is**. Hard-coding `Tab` here
/// is what broke forward cycling the moment the chord moved to `Mod+A` -- the
/// session committed on its own step key, so every press started a fresh
/// one-step walk from the new origin. Pure, so the rule is pinned by unit
/// tests rather than by a hand pass on a machine that cannot synthesise input.
pub fn cycle_key_effect(key: fuchsia_input::Key, action: Option<&Action>) -> CycleKey {
    use fuchsia_input::Key;
    if matches!(action, Some(Action::FocusNext) | Some(Action::FocusPrev)) {
        return CycleKey::Step;
    }
    match key {
        Key::Escape => CycleKey::Cancel,
        Key::LeftAlt
        | Key::RightAlt
        | Key::LeftMeta
        | Key::RightMeta
        | Key::LeftShift
        | Key::RightShift
        | Key::LeftCtrl
        | Key::RightCtrl
        | Key::CapsLock => CycleKey::Ignore,
        _ => CycleKey::Commit,
    }
}

/// The `mod_pressed` latch, as a function of the event type that arrived.
///
/// **All four `input3` event types move it**, which is the whole point. The
/// latch used to be driven by `PRESSED`/`RELEASED` alone, and a lost
/// `RELEASED` left it stuck on forever -- every subsequent bare key then
/// matched a `Mod+` binding (`F` went fullscreen, `M` minimized) and was
/// swallowed instead of forwarded, because the packaged `mod_key` is
/// `LEFTALT`, a *custom* modifier, and `KeyCombo::matches` resolves a custom
/// modifier through this flag rather than through the event's modifier bits.
///
/// A `RELEASED` was genuinely lost on some focus changes. `input3` notifies
/// only the focused leaf, and until A15 (2026-09-13) the window manager
/// handed Scenic focus to a child on each focus change before its focus-chain
/// listener pulled it straight back -- so the interposer was keyboard-dead for
/// the length of that round trip, and a key de-actuated inside it never
/// arrived as `RELEASED`. A15 removed the hand-off; this latch stays total
/// over all four event types because a system view can still take focus.
///
/// The protocol already answers this, and `events.fidl` says so in as many
/// words: a recipient that "keeps track of the keyboard state" should read
/// `SYNC` as actuated and `CANCEL` as de-actuated. `CANCEL` is exactly what
/// arrives when focus leaves with a key down, and `SYNC` is what re-states the
/// key on the way back, so honouring both closes the gap at its source rather
/// than timing it out. The window manager was ignoring both -- and they were
/// arriving all along, logged as spurious extra "down" lines because the
/// old line printed the *flag* and never the event type.
pub fn mod_latch(current: bool, type_: input3::KeyEventType) -> bool {
    match type_ {
        input3::KeyEventType::Pressed | input3::KeyEventType::Sync => true,
        input3::KeyEventType::Released | input3::KeyEventType::Cancel => false,
        // Strict enum today; if it ever grows a type, holding the latch is the
        // conservative reading.
        #[allow(unreachable_patterns)]
        _ => current,
    }
}

/// Whether `key` is *the* modifier, for the configured `mod_key`.
///
/// C6a needs this and `KeyCombo::matches` does not: a hotkey is a chord, so it
/// reads the modifier state carried **on the event that completes it**, and
/// never has to know when the modifier alone went down. A modifier-held mouse
/// drag has no such event — the only thing that ever says the modifier is down
/// is the modifier's own key event — so the window manager has to track it.
///
/// It did not. `mod_pressed` was set only when `parse_key(mod_key)` matched,
/// and `parse_key("Mod")` — the default — is `None`, because "Mod" is a
/// *policy* name (either Meta or Alt) rather than a key. So `mod_pressed` was
/// permanently `false` on a default config, and had been since A4: nothing read
/// it except the `_ =>` arm of `KeyCombo::matches`, which only custom modifiers
/// like CapsLock reach. C6a is the first feature that depends on it, and the
/// first FEMU pass is what exposed it.
pub fn is_mod_key(config_mod_key: &str, key: fuchsia_input::Key) -> bool {
    use fuchsia_input::Key;
    match config_mod_key.to_uppercase().as_str() {
        // The same "either" rule `KeyCombo::matches` applies to a chord.
        "MOD" => matches!(key, Key::LeftMeta | Key::RightMeta | Key::LeftAlt | Key::RightAlt),
        "META" | "SUPER" | "WIN" => matches!(key, Key::LeftMeta | Key::RightMeta),
        "ALT" => matches!(key, Key::LeftAlt | Key::RightAlt),
        "CTRL" | "CONTROL" => matches!(key, Key::LeftCtrl | Key::RightCtrl),
        other => parse_key(other) == Some(key),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub alt: bool,
    pub ctrl: bool,
    pub meta: bool,
    pub shift: bool,
    pub mod_key: bool,
    pub key: fuchsia_input::Key,
}

impl KeyCombo {
    pub fn parse(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.split('+').map(|p| p.trim()).collect();
        if parts.is_empty() {
            return None;
        }

        let mut alt = false;
        let mut ctrl = false;
        let mut meta = false;
        let mut shift = false;
        let mut mod_key = false;
        let mut key_opt = None;

        for (i, &part) in parts.iter().enumerate() {
            if i == parts.len() - 1 {
                key_opt = parse_key(part);
            } else {
                match part.to_uppercase().as_str() {
                    "ALT" => alt = true,
                    "CTRL" | "CONTROL" => ctrl = true,
                    "META" | "SUPER" | "WIN" => meta = true,
                    "SHIFT" => shift = true,
                    "MOD" => mod_key = true,
                    _ => return None,
                }
            }
        }

        let key = key_opt?;
        Some(Self { alt, ctrl, meta, shift, mod_key, key })
    }

    pub fn matches(
        &self,
        event: &input3::KeyEvent,
        mod_pressed: bool,
        active_mod_key: &str,
    ) -> bool {
        if event.key != Some(self.key) {
            return false;
        }

        let modifiers = event.modifiers.unwrap_or(input3::Modifiers::empty());
        let has_meta = modifiers.contains(input3::Modifiers::META)
            || modifiers.contains(input3::Modifiers::LEFT_META)
            || modifiers.contains(input3::Modifiers::RIGHT_META);
        let has_alt = modifiers.contains(input3::Modifiers::ALT)
            || modifiers.contains(input3::Modifiers::LEFT_ALT)
            || modifiers.contains(input3::Modifiers::RIGHT_ALT);
        let has_ctrl = modifiers.contains(input3::Modifiers::CTRL)
            || modifiers.contains(input3::Modifiers::LEFT_CTRL)
            || modifiers.contains(input3::Modifiers::RIGHT_CTRL);
        let has_shift = modifiers.contains(input3::Modifiers::SHIFT)
            || modifiers.contains(input3::Modifiers::LEFT_SHIFT)
            || modifiers.contains(input3::Modifiers::RIGHT_SHIFT);

        let active_mod_upper = active_mod_key.to_uppercase();
        if self.mod_key {
            match active_mod_upper.as_str() {
                "MOD" => {
                    if !(has_meta || has_alt) {
                        return false;
                    }
                }
                "ALT" => {
                    if !has_alt {
                        return false;
                    }
                }
                "LEFTALT" | "LALT" => {
                    if !(mod_pressed || modifiers.contains(input3::Modifiers::LEFT_ALT)) {
                        return false;
                    }
                }
                "RIGHTALT" | "RALT" => {
                    if !(mod_pressed || modifiers.contains(input3::Modifiers::RIGHT_ALT)) {
                        return false;
                    }
                }
                "META" | "SUPER" | "WIN" => {
                    if !has_meta {
                        return false;
                    }
                }
                "LEFTMETA" | "LMETA" | "LEFTSUPER" | "LSUPER" => {
                    if !(mod_pressed || modifiers.contains(input3::Modifiers::LEFT_META)) {
                        return false;
                    }
                }
                "RIGHTMETA" | "RMETA" | "RIGHTSUPER" | "RSUPER" => {
                    if !(mod_pressed || modifiers.contains(input3::Modifiers::RIGHT_META)) {
                        return false;
                    }
                }
                "CTRL" | "CONTROL" => {
                    if !has_ctrl {
                        return false;
                    }
                }
                "LEFTCTRL" | "LCTRL" => {
                    if !(mod_pressed || modifiers.contains(input3::Modifiers::LEFT_CTRL)) {
                        return false;
                    }
                }
                "RIGHTCTRL" | "RCTRL" => {
                    if !(mod_pressed || modifiers.contains(input3::Modifiers::RIGHT_CTRL)) {
                        return false;
                    }
                }
                _ => {
                    if !mod_pressed {
                        return false;
                    }
                }
            }
        }

        if self.shift != has_shift {
            return false;
        }
        let mod_is_ctrl = self.mod_key
            && matches!(
                active_mod_upper.as_str(),
                "CTRL" | "CONTROL" | "LEFTCTRL" | "LCTRL" | "RIGHTCTRL" | "RCTRL"
            );
        if !mod_is_ctrl && self.ctrl != has_ctrl {
            return false;
        }
        if self.alt && !has_alt {
            return false;
        }
        if self.meta && !has_meta {
            return false;
        }

        true
    }
}

/// A12: the level-selecting modifiers of an event, as the layout tables are
/// keyed. `Shift` is either shift key; AltGr is the right Alt (what a PC
/// keyboard's AltGr key reports) or the pipeline's `ALT_GRAPH`; Caps is the
/// **lock state**, not the key being held.
pub(crate) fn key_mods(event: &input3::KeyEvent) -> crate::layout_data::Mods {
    use input3::Modifiers as M;
    let m = event.modifiers.unwrap_or_else(M::empty);
    crate::layout_data::Mods {
        shift: m.intersects(M::SHIFT | M::LEFT_SHIFT | M::RIGHT_SHIFT),
        altgr: m.intersects(M::ALT_GRAPH | M::RIGHT_ALT),
        caps: event
            .lock_state
            .unwrap_or_else(input3::LockState::empty)
            .contains(input3::LockState::CAPS_LOCK),
    }
}

/// A12 design §3.4: a `Ctrl`- or `Meta`-held press is a shortcut and keeps
/// its Latin meaning in every layout.
pub(crate) fn is_shortcut(event: &input3::KeyEvent) -> bool {
    use input3::Modifiers as M;
    let m = event.modifiers.unwrap_or_else(M::empty);
    m.intersects(M::CTRL | M::LEFT_CTRL | M::RIGHT_CTRL | M::META | M::LEFT_META | M::RIGHT_META)
}

/// G4b: whether `event` is typing, for hide-while-typing: a press, not a
/// shortcut (`Ctrl`/`Meta` held), that types a character or is Enter, Tab or
/// Backspace. Modifiers, arrows and function keys alone are not typing.
pub(crate) fn is_typing(event: &input3::KeyEvent) -> bool {
    if event.type_ != Some(input3::KeyEventType::Pressed) || is_shortcut(event) {
        return false;
    }
    match event.key_meaning {
        Some(input3::KeyMeaning::Codepoint(c)) => c >= 0x20 && c != 0x7f,
        Some(input3::KeyMeaning::NonPrintableKey(k)) => matches!(
            k,
            input3::NonPrintableKey::Enter
                | input3::NonPrintableKey::Tab
                | input3::NonPrintableKey::Backspace
        ),
        _ => false,
    }
}

fn with_codepoint(mut event: input3::KeyEvent, c: char) -> input3::KeyEvent {
    event.key_meaning = Some(input3::KeyMeaning::Codepoint(c as u32));
    event
}

#[cfg(test)]
mod typing_tests {
    use super::*;

    fn key(type_: input3::KeyEventType, meaning: input3::KeyMeaning) -> input3::KeyEvent {
        input3::KeyEvent { type_: Some(type_), key_meaning: Some(meaning), ..Default::default() }
    }

    /// G4b §14 test 3: what hides the pointer.
    #[test]
    fn typing_is_a_character_or_an_editing_key_without_a_shortcut_modifier() {
        use input3::{KeyEventType as T, KeyMeaning as M, NonPrintableKey as N};
        assert!(is_typing(&key(T::Pressed, M::Codepoint('a' as u32))));
        assert!(is_typing(&key(T::Pressed, M::Codepoint(' ' as u32))));
        assert!(is_typing(&key(T::Pressed, M::NonPrintableKey(N::Backspace))));
        assert!(is_typing(&key(T::Pressed, M::NonPrintableKey(N::Enter))));
        assert!(!is_typing(&key(T::Released, M::Codepoint('a' as u32))), "a release");
        assert!(!is_typing(&key(T::Pressed, M::NonPrintableKey(N::Shift))), "a modifier");
        assert!(!is_typing(&key(T::Pressed, M::NonPrintableKey(N::Up))), "an arrow");
        let mut ctrl_c = key(T::Pressed, M::Codepoint('c' as u32));
        ctrl_c.modifiers = Some(input3::Modifiers::CTRL);
        assert!(!is_typing(&ctrl_c), "a shortcut");
    }
}
