// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U5: the curtain -- what the window manager does while nobody is logged in
//! or the session is locked -- and the idle lock (u5_greeter_lock.md §3.1).
//!
//! While the curtain is up the greeter is shown, no window is placed (every
//! frame is detached, B12a), popups are dismissed and new ones refused except
//! the greeter's, every key goes to the greeter and no hotkey runs.

use fidl_camellia_accounts::SessionState;
use std::time::Duration;

/// The curtain's policy: **every** rule about what may get past the lock
/// screen, in one place, so "what can get past it?" is answered by this type
/// and its tests rather than by reading every call site (R2). The window
/// manager asks it; it decides nothing about *when* the curtain is up
/// ([`is_up`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Curtain {
    pub up: bool,
}

impl Curtain {
    /// The window manager's own shortcuts run -- not even the lock key does
    /// behind the curtain: every key is the greeter's.
    pub fn runs_shortcuts(self) -> bool {
        !self.up
    }

    /// Where a key goes: behind the curtain the greeter alone, or nowhere
    /// while there is none (it crashed) -- never the focused window. Otherwise
    /// wherever `otherwise` says.
    pub fn key_target<T>(
        self,
        greeter: Option<T>,
        otherwise: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        if self.up { greeter } else { otherwise() }
    }

    /// The view that has the keyboard: behind the curtain the greeter;
    /// otherwise a shown `exclusive` shell surface (the launcher, E4), then
    /// the `on_demand` surface the user pressed on (E6), then the focused
    /// window. Key routing and the clipboard's focus feed (B36) both ask
    /// this, so the view that types is the view that may paste.
    pub fn keyboard_owner(
        self,
        greeter: Option<u64>,
        exclusive: Option<u64>,
        on_demand: Option<u64>,
        focused: Option<u64>,
    ) -> Option<u64> {
        self.key_target(greeter, || exclusive.or(on_demand).or(focused))
    }

    /// Windows are laid out. Behind the curtain none is: every frame is
    /// detached, so there are no pixels of the session to show.
    pub fn places_windows(self) -> bool {
        !self.up
    }

    /// The opaque fill covers the session (below the greeter, or over
    /// everything when there is no greeter).
    pub fn covers_session(self) -> bool {
        self.up
    }

    /// The greeter is shown.
    pub fn shows_greeter(self) -> bool {
        self.up
    }

    /// A popup may open, given whether its parent is the greeter. Behind
    /// the curtain only the greeter's: no toast, menu or tooltip of the
    /// session.
    pub fn allows_popup(self, from_greeter: bool) -> bool {
        !self.up || from_greeter
    }

    /// S6d: a drag may start or continue. Never behind the curtain: no
    /// content moves between apps while the session is locked or logged out.
    pub fn allows_drag(self) -> bool {
        !self.up
    }

    /// A shell surface is a pointer target. Behind the curtain only the
    /// greeter; otherwise everything but the greeter (hidden then).
    pub fn pointer_reaches(self, greeter: bool) -> bool {
        self.up == greeter
    }
}

/// U5 fix 2: what is on screen where the session was, if the greeter is not
/// (it crashed and is being relaunched): opaque, plain, nobody's theme.
pub(crate) const FILL: crate::chrome::Rgba =
    crate::chrome::Rgba { r: 0x12, g: 0x12, b: 0x12, a: 0xff };

/// U5 fix 2: where the curtain's fill goes in the bottom-to-top child list:
/// immediately below the greeter, or on top when the greeter is not there.
pub(crate) fn fill_slot<T: PartialEq>(order: &[T], greeter: Option<&T>) -> usize {
    greeter.and_then(|g| order.iter().position(|t| t == g)).unwrap_or(order.len())
}

/// SEC2 §5: the greeter is the topmost shell surface, whatever order the
/// surfaces were launched in. The curtain's fill goes directly below the
/// greeter ([`fill_slot`]); if anything came after the greeter in its band,
/// it would draw over the lock screen -- and `relaunch_shell_fleet`, at
/// every login and logout, re-appends every other surface after it. A
/// stable partition: everything else keeps its order.
pub(crate) fn greeter_last<T>(surfaces: Vec<T>, is_greeter: impl Fn(&T) -> bool) -> Vec<T> {
    let (mut rest, greeter): (Vec<T>, Vec<T>) = surfaces.into_iter().partition(|s| !is_greeter(s));
    rest.extend(greeter);
    rest
}

/// How often the idle lock is looked at.
pub(crate) const IDLE_TICK: Duration = Duration::from_secs(15);

/// Whether the curtain is up. **Fails closed**: until the accounts daemon
/// has reported, the session may be locked -- a window manager restarted
/// (H7) behind a lock screen must never place a window or deliver a key
/// before it knows -- so only `ACTIVE` lowers it. The one exception is a
/// realm with no accounts daemon at all (`accounts_absent`, a test realm),
/// where there is nothing to wait for.
pub(crate) fn is_up(state: Option<SessionState>, accounts_absent: bool) -> bool {
    match state {
        Some(SessionState::Active) => false,
        Some(_) => true,
        None => !accounts_absent,
    }
}

/// F10: whether the user's switch holds back the idle lock and the screen-off.
/// Not once the session is locked: the screen may then go off as usual.
pub(crate) fn held_awake(state: Option<SessionState>, keep_screen_on: bool) -> bool {
    keep_screen_on && state == Some(SessionState::Active)
}

/// Whether the idle lock is due: an active session, a timeout, that much
/// time since the last input, and not already asked.
pub(crate) fn idle_due(
    state: Option<SessionState>,
    idle_minutes: u32,
    idle_for: Duration,
    already_sent: bool,
) -> bool {
    state == Some(SessionState::Active)
        && idle_minutes > 0
        && !already_sent
        && idle_for >= Duration::from_secs(u64::from(idle_minutes) * 60)
}

/// `camellia.accounts.Session.Lock`, fire and log. The window manager is not
/// below the accounts daemon, so a fresh connection is fine (H7's rule is
/// about the window manager's own descendants).
pub(crate) fn request_lock(why: &'static str) {
    crate::scope::jobs().spawn_local(async move {
        match fuchsia_component::client::connect_to_protocol::<
            fidl_camellia_accounts::SessionMarker,
        >() {
            Ok(session) => match session.lock().await {
                Ok(Ok(())) => log::info!("U5: locked ({why})"),
                other => log::warn!("U5: Session.Lock ({why}): {other:?}"),
            },
            Err(e) => log::warn!("U5: no camellia.accounts.Session to lock ({why}): {e:?}"),
        }
    });
}

/// Starts the idle tick.
pub(crate) fn start_idle_tick(
    sender: futures::channel::mpsc::UnboundedSender<crate::MessageInternal>,
) {
    crate::scope::feeds().spawn_local(async move {
        loop {
            fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_nanos(
                IDLE_TICK.as_nanos() as i64,
            ))
            .await;
            if sender.unbounded_send(crate::MessageInternal::IdleTick).is_err() {
                return;
            }
        }
    });
}

impl crate::CamelliaWm {
    pub(crate) fn curtain(&self) -> Curtain {
        Curtain { up: is_up(self.session.session_state, self.session.accounts_absent) }
    }

    /// The koid of the view keys go to now ([`Curtain::keyboard_owner`]).
    pub(crate) fn keyboard_owner_koid(&self) -> Option<u64> {
        self.curtain().keyboard_owner(
            self.greeter_koid(),
            self.shown_toggle_koid(),
            self.shell_keyboard_koid(),
            self.focused_koid(),
        )
    }

    /// Raise or lower the curtain to match the session state.
    pub(crate) fn apply_curtain(&mut self) -> Result<(), anyhow::Error> {
        let up = self.curtain().up;
        log::info!(
            "U5: curtain {} ({:?})",
            if up { "up" } else { "down" },
            self.session.session_state
        );
        // A modifier held across the change must not stay latched.
        self.kbd.mod_pressed = false;
        if up {
            // Toasts, menus, tooltips: nothing of the session stays on screen.
            self.dismiss_all_popups(crate::popup::DismissCause::Escape)?;
        }
        self.sync_greeter()?;
        self.layout_tiles()?;
        // G4b: no app's cursor (or typing-hide) carries across a lock or a
        // login. What is under the pointer is decided afresh, so the greeter's
        // own request -- or the arrow -- shows at once.
        self.pointer.hidden_by_typing = false;
        if let Some(sample) = self.pointer.last_mouse_sample {
            self.reclassify_hover(sample.x, sample.y);
        }
        self.update_cursor();
        self.queue_present();
        Ok(())
    }

    /// Any key or pointer event.
    pub(crate) fn note_input(&mut self) {
        self.session.last_input = zx::MonotonicInstant::get();
    }

    pub(crate) fn idle_tick(&mut self) -> Result<(), anyhow::Error> {
        if held_awake(self.session.session_state, self.session.keep_screen_on.is_some()) {
            return Ok(());
        }
        let idle_for = Duration::from_nanos(
            (zx::MonotonicInstant::get() - self.session.last_input).into_nanos().max(0) as u64,
        );
        if idle_due(
            self.session.session_state,
            self.config.lock.idle_minutes,
            idle_for,
            self.session.idle_lock_sent,
        ) {
            self.session.idle_lock_sent = true;
            request_lock("idle");
        }
        // F3: the screen off rides the same tick.
        self.screen_tick(idle_for)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curtain_is_down_only_for_an_active_session() {
        assert!(is_up(Some(SessionState::LoggedOut), false));
        assert!(is_up(Some(SessionState::Locked), false));
        assert!(!is_up(Some(SessionState::Active), false));
        // A state report wins over "no daemon".
        assert!(is_up(Some(SessionState::Locked), true));
    }

    /// F10: "Keep the screen on" holds for an active session only; a locked
    /// one's screen still goes off.
    #[test]
    fn the_screen_is_kept_on_only_for_an_active_session() {
        assert!(held_awake(Some(SessionState::Active), true));
        assert!(!held_awake(Some(SessionState::Active), false));
        for state in [None, Some(SessionState::Locked), Some(SessionState::LoggedOut)] {
            assert!(!held_awake(state, true), "{state:?}");
        }
    }

    /// S6d: no drag behind the curtain.
    #[test]
    fn drags_only_while_the_curtain_is_down() {
        assert!(Curtain { up: false }.allows_drag());
        assert!(!Curtain { up: true }.allows_drag());
    }

    /// Fix 1: a window manager that has not heard from the accounts daemon
    /// yet -- a restart behind the lock screen -- keeps the curtain up.
    #[test]
    fn the_curtain_fails_closed_until_the_daemon_reports() {
        assert!(is_up(None, false));
        // Only a realm with no daemon at all lowers it (test realms).
        assert!(!is_up(None, true));
    }

    #[test]
    fn the_idle_lock_needs_an_active_session_a_timeout_and_the_time() {
        let five = Duration::from_secs(300);
        assert!(idle_due(Some(SessionState::Active), 5, five, false));
        assert!(!idle_due(Some(SessionState::Active), 5, five - Duration::from_secs(1), false));
        assert!(!idle_due(Some(SessionState::Active), 0, five * 100, false), "0 is never");
        assert!(!idle_due(Some(SessionState::Active), 5, five, true), "asked once");
        assert!(!idle_due(Some(SessionState::Locked), 5, five, false));
        assert!(!idle_due(Some(SessionState::LoggedOut), 5, five, false));
        assert!(!idle_due(None, 5, five, false));
    }

    /// Fix 2: the fill covers everything but the greeter -- and everything,
    /// when the greeter is gone.
    #[test]
    fn the_fill_goes_just_below_the_greeter_or_on_top() {
        let order = ["bg", "window", "panel", "greeter"];
        assert_eq!(fill_slot(&order, Some(&"greeter")), 3);
        assert_eq!(fill_slot(&order, None), 4, "no greeter: on top");
        assert_eq!(fill_slot(&order, Some(&"absent")), 4, "a greeter not attached: on top");
    }

    /// R2: the whole policy, both ways. Behind the curtain: no shortcut, keys
    /// to the greeter or nowhere, no window placed, the fill over the
    /// session, only the greeter's popups, only the greeter under the
    /// pointer. Otherwise the opposite of each.
    #[test]
    fn behind_the_curtain_only_the_greeter_gets_through() {
        let up = Curtain { up: true };
        assert!(!up.runs_shortcuts());
        assert_eq!(up.key_target(Some("greeter"), || Some("focused window")), Some("greeter"));
        assert_eq!(
            up.key_target(None::<&str>, || Some("focused window")),
            None,
            "no greeter: nowhere"
        );
        assert!(!up.places_windows());
        assert!(up.covers_session());
        assert!(up.shows_greeter());
        assert!(up.allows_popup(true));
        assert!(!up.allows_popup(false));
        assert!(up.pointer_reaches(true));
        assert!(!up.pointer_reaches(false));
    }

    /// B36: the keyboard's owner, which is also who may use the clipboard.
    /// SEC2 §5: after a fleet relaunch the overlay surfaces come back
    /// after the greeter; the greeter is still the last shell surface, and
    /// so the topmost thing on screen, its fill directly below it.
    #[test]
    fn nothing_is_ever_above_the_greeter() {
        use crate::layout::stacking::Layer;
        // (name, layer, greeter) in launch order after a relaunch.
        let relaunched = vec![
            ("greeter", Layer::Overlay, true),
            ("panel", Layer::Top, false),
            ("bg", Layer::Background, false),
            ("launcher", Layer::Overlay, false),
            ("osd", Layer::Overlay, false),
        ];
        let ordered = greeter_last(relaunched, |s| s.2);
        assert_eq!(ordered.last().map(|s| s.0), Some("greeter"));
        let names: Vec<&str> = ordered.iter().map(|s| s.0).collect();
        assert_eq!(names, ["panel", "bg", "launcher", "osd", "greeter"], "a stable partition");
        // Through the band sort and the windows, the greeter is on top and
        // the fill directly beneath it.
        let bands: Vec<(Layer, &str)> = ordered.iter().map(|s| (s.1, s.0)).collect();
        let attach = crate::layout::shell::attach_order(&bands, &[("w1", false), ("w2", true)]);
        assert_eq!(attach.last(), Some(&"greeter"));
        assert_eq!(fill_slot(&attach, Some(&"greeter")), attach.len() - 1);
    }

    #[test]
    fn the_keyboard_owner_is_the_greeter_the_launcher_or_the_focused_window() {
        let up = Curtain { up: true };
        let down = Curtain { up: false };
        assert_eq!(up.keyboard_owner(Some(1), Some(2), Some(4), Some(3)), Some(1));
        assert_eq!(up.keyboard_owner(None, Some(2), Some(4), Some(3)), None, "no greeter: nobody");
        assert_eq!(
            down.keyboard_owner(Some(1), Some(2), Some(4), Some(3)),
            Some(2),
            "the launcher over all"
        );
        // E6: an on-demand surface the user pressed on, over the window.
        assert_eq!(down.keyboard_owner(Some(1), None, Some(4), Some(3)), Some(4));
        assert_eq!(down.keyboard_owner(Some(1), None, None, Some(3)), Some(3));
        assert_eq!(down.keyboard_owner(Some(1), None, None, None), None);
    }

    #[test]
    fn without_the_curtain_the_session_is_as_usual() {
        let down = Curtain { up: false };
        assert!(down.runs_shortcuts());
        assert_eq!(
            down.key_target(Some("greeter"), || Some("focused window")),
            Some("focused window")
        );
        assert!(down.places_windows());
        assert!(!down.covers_session());
        assert!(!down.shows_greeter());
        assert!(down.allows_popup(false));
        assert!(down.pointer_reaches(false));
        assert!(!down.pointer_reaches(true), "the hidden greeter is no target");
    }
}
