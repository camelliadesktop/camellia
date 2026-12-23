// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B12b -- what a window does while the compositor is not showing it.
//!
//! The window manager parks a minimized or inactive-workspace window by cutting
//! its frame out of the scene graph (**B12a**), which removes the subtree from
//! Scenic's global topology and so flips this client's `ParentViewportStatus`
//! to `DISCONNECTED_FROM_DISPLAY` (`link_system.cc:216-229`). That status is the
//! only hidden-ness signal Flatland has -- there is no occlusion query and no
//! `HIDDEN` value -- and this module is what the runtime does with it.
//!
//! Two savings, in order of how quickly they pay:
//!
//! 1. **Presents stop immediately.** The runtime declines to inject
//!    `RedrawRequested`, which is the only way this runtime ever renders, so an
//!    app that is animating -- a focused text field's blinking caret is the
//!    honest case, measured at ~7.9k presents on an otherwise idle window
//!    (A11) -- costs nothing at all while parked.
//! 2. **The buffers go back after a debounce.** At 4K a window holds ~100 MB
//!    across its three buffers; releasing them makes the desktop's sysmem
//!    footprint scale with *visible* windows rather than open ones. Debounced,
//!    because a workspace flip must not cost a collection round trip.
//!
//! The state machine is here, and pure, because the interesting cases are all
//! about *timing* -- a reconnect inside the debounce must cancel the release,
//! and the release must not re-arm itself -- and none of them are reproducible
//! on a device on demand.
//!
//! Design:
//! [documentation/b12b_client_parking.md](../../../documentation/b12b_client_parking.md).

/// Where this window stands with the compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    /// **Has never been shown.** The initial state, and it is not the same as
    /// `Visible`: it renders and presents exactly like a visible window, but a
    /// `DISCONNECTED` status leaves it here rather than parking it.
    ///
    /// It exists because the first `GetStatus` reply is normally
    /// `DISCONNECTED_FROM_DISPLAY` -- the client asks the instant it has a
    /// view, long before the window manager's `add_child` has been presented.
    /// Treating that as a park meant every window launch went *park -> release
    /// -> wake -> rebuild -> paint*, which on FEMU looked exactly like what it
    /// was: the frame's outline arriving on time and the content a second
    /// later. **You cannot park something that has never been shown**, and
    /// B10.4/B10.6 exist precisely to guarantee that first frame is painted
    /// before anyone is waiting for it.
    Starting,
    /// Attached to the display. Normal operation.
    Visible,
    /// Detached. Rendering is gated off; the buffers are still held, so a
    /// reconnect inside the debounce is free.
    Parked { since_ns: i64 },
    /// Detached for longer than the debounce: the buffer collection has been
    /// released and a reconnect must rebuild it.
    Released,
}

/// What the run loop must do about a change of state. One effect per
/// transition, so the loop matches rather than reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibilityEffect {
    /// Nothing changed.
    None,
    /// Became hidden: stop injecting redraws, tell winit the window is
    /// occluded, and (if the debounce is enabled) arm the release deadline.
    Park,
    /// The debounce elapsed: release the images and the buffer collection.
    Release,
    /// Became visible again. `rebuild` is true exactly when the collection was
    /// released and must be re-allocated before anything can be painted.
    Wake { rebuild: bool },
}

/// Tunables, read once from the environment (see [`policy_from_env`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibilityPolicy {
    /// `CAMELLIA_PARK=0` turns the whole mechanism off: the status is still
    /// tracked and reported, but nothing is gated and nothing is released.
    pub enabled: bool,
    /// How long a window must stay parked before its collection is released.
    /// **`0` never releases** -- presents still stop -- which is the documented
    /// fallback if reconnect ever shows a blank frame on this hardware.
    pub release_ms: u64,
}

impl Default for VisibilityPolicy {
    fn default() -> Self {
        Self { enabled: true, release_ms: 1_000 }
    }
}

/// Read the policy from the component manifest's `program.environ`, once.
///
/// An environment variable rather than a live toggle for B17's reasons: a new
/// FIDL method would spend shell-protocol budget, and polling a config file
/// would cost B4's zero-work-when-idle property.
pub fn policy_from_env() -> VisibilityPolicy {
    static POLICY: std::sync::OnceLock<VisibilityPolicy> = std::sync::OnceLock::new();
    *POLICY.get_or_init(|| {
        let default = VisibilityPolicy::default();
        let enabled = !matches!(std::env::var("CAMELLIA_PARK").as_deref(), Ok("0"));
        let release_ms = std::env::var("CAMELLIA_PARK_RELEASE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(default.release_ms);
        if !enabled {
            log::warn!("B12b: visibility parking disabled by CAMELLIA_PARK=0");
        }
        VisibilityPolicy { enabled, release_ms }
    })
}

/// The visibility state machine.
#[derive(Clone, Copy, Debug)]
pub struct VisibilityState {
    state: Visibility,
    policy: VisibilityPolicy,
    /// Cumulative nanoseconds spent parked or released, for the Inspect gauge.
    parked_ns_total: i64,
}

impl VisibilityState {
    pub fn new(policy: VisibilityPolicy) -> Self {
        Self { state: Visibility::Starting, policy, parked_ns_total: 0 }
    }

    pub fn state(&self) -> Visibility {
        self.state
    }

    /// True while the compositor is showing this window -- the gate on both
    /// rendering and presenting. Always true with the policy disabled, which is
    /// what makes `CAMELLIA_PARK=0` a real kill switch rather than a partial
    /// one.
    pub fn is_visible(&self) -> bool {
        !self.policy.enabled || matches!(self.state, Visibility::Visible | Visibility::Starting)
    }

    /// Whether the buffer collection has been handed back.
    pub fn is_released(&self) -> bool {
        self.state == Visibility::Released
    }

    /// Total time spent not visible, in nanoseconds. Includes the open episode.
    pub fn parked_ns_total(&self, now_ns: i64) -> i64 {
        match self.state {
            Visibility::Parked { since_ns } => self.parked_ns_total + (now_ns - since_ns).max(0),
            // A released window's clock keeps running from the park that led to
            // it; `since_ns` was folded in at the release.
            Visibility::Released | Visibility::Visible | Visibility::Starting => {
                self.parked_ns_total
            }
        }
    }

    /// A `ParentViewportWatcher.GetStatus` reply arrived.
    pub fn on_status(&mut self, connected: bool, now_ns: i64) -> VisibilityEffect {
        match (self.state, connected) {
            // First shown: nothing to wake and nothing to rebuild -- the window
            // has been rendering all along.
            (Visibility::Starting, true) => {
                self.state = Visibility::Visible;
                VisibilityEffect::None
            }
            // Still not shown. Not a park: see `Visibility::Starting`.
            (Visibility::Starting, false) => VisibilityEffect::None,
            (Visibility::Visible, false) => {
                self.state = Visibility::Parked { since_ns: now_ns };
                VisibilityEffect::Park
            }
            (Visibility::Parked { since_ns }, true) => {
                self.parked_ns_total += (now_ns - since_ns).max(0);
                self.state = Visibility::Visible;
                VisibilityEffect::Wake { rebuild: false }
            }
            (Visibility::Released, true) => {
                self.state = Visibility::Visible;
                VisibilityEffect::Wake { rebuild: true }
            }
            // The hanging get only fires on a *change*, so these are
            // unreachable in practice; answered rather than asserted, because a
            // duplicate during the CreateView transition period is explicitly
            // allowed by the protocol (flatland.fidl:138-142).
            _ => VisibilityEffect::None,
        }
    }

    /// When the release should fire, if it should.
    ///
    /// `None` in every state but `Parked`, and in `Parked` only when the
    /// debounce is enabled -- which is what keeps a visible window and a
    /// released one holding **no timer at all**, so idle stays wake-free (the
    /// B11 pattern).
    pub fn release_deadline_ns(&self) -> Option<i64> {
        match self.state {
            Visibility::Parked { since_ns }
                if self.policy.enabled && self.policy.release_ms > 0 =>
            {
                Some(since_ns + (self.policy.release_ms as i64) * 1_000_000)
            }
            _ => None,
        }
    }

    /// The release deadline elapsed.
    pub fn on_deadline(&mut self, now_ns: i64) -> VisibilityEffect {
        match self.state {
            Visibility::Parked { since_ns } if self.release_deadline_ns().is_some() => {
                self.parked_ns_total += (now_ns - since_ns).max(0);
                self.state = Visibility::Released;
                VisibilityEffect::Release
            }
            _ => VisibilityEffect::None,
        }
    }
}

/// M1: whether the process's main window is on the display, for an app that
/// does work only while it is seen (the System Monitor stops sampling).
/// The run loop publishes each park and wake of the main window; a window
/// that was never parked counts as shown. iced drops winit's `Occluded`, so
/// this is how the state reaches an app.
struct MainShown {
    shown: bool,
    watchers: Vec<futures::channel::mpsc::UnboundedSender<bool>>,
}

fn main_shown() -> &'static std::sync::Mutex<MainShown> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<MainShown>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| std::sync::Mutex::new(MainShown { shown: true, watchers: Vec::new() }))
}

/// The main window's shown state: now, then at each change.
pub fn watch_main_window() -> futures::channel::mpsc::UnboundedReceiver<bool> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    let mut state = main_shown().lock().unwrap();
    let _ = tx.unbounded_send(state.shown);
    state.watchers.push(tx);
    rx
}

/// Called by the run loop when the main window parks (`false`) or wakes.
pub(crate) fn publish_main_window(shown: bool) {
    let mut state = main_shown().lock().unwrap();
    if state.shown == shown {
        return;
    }
    state.shown = shown;
    state.watchers.retain(|tx| tx.unbounded_send(shown).is_ok());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_window_watchers_get_the_state_then_each_change() {
        let mut rx = watch_main_window();
        assert_eq!(rx.try_recv().ok(), Some(true), "shown until parked");
        publish_main_window(false);
        publish_main_window(false);
        publish_main_window(true);
        assert_eq!(rx.try_recv().ok(), Some(false));
        assert_eq!(rx.try_recv().ok(), Some(true), "a repeat is not a change");
        assert!(rx.try_recv().is_err(), "nothing more");
        drop(rx);
        publish_main_window(false);
        assert!(main_shown().lock().unwrap().watchers.is_empty(), "a dropped watcher goes");
        publish_main_window(true);
    }

    const MS: i64 = 1_000_000;

    fn state() -> VisibilityState {
        VisibilityState::new(VisibilityPolicy::default())
    }

    /// A window that has actually been shown once. Every test below starts
    /// here, because `Starting` is deliberately inert.
    fn shown() -> VisibilityState {
        let mut v = state();
        assert_eq!(v.on_status(true, 0), VisibilityEffect::None);
        v
    }

    #[test]
    fn a_window_that_has_never_been_shown_does_not_park() {
        // The launch path: the first `GetStatus` reply lands before the window
        // manager has presented its `add_child`, so it says DISCONNECTED. A
        // park there would gate off the very first paint, and the window would
        // show its chrome a second before its content.
        let mut v = state();
        assert!(v.is_visible());
        for t in 0..5 {
            assert_eq!(v.on_status(false, t * MS), VisibilityEffect::None);
            assert!(v.is_visible(), "a starting window must keep painting");
            assert_eq!(v.release_deadline_ns(), None, "and must never be released");
        }
        // Once it has been shown, the normal rules apply.
        assert_eq!(v.on_status(true, 10 * MS), VisibilityEffect::None);
        assert_eq!(v.on_status(false, 11 * MS), VisibilityEffect::Park);
        assert!(!v.is_visible());
    }

    #[test]
    fn a_park_arms_the_release_and_a_wake_disarms_it() {
        let mut v = shown();
        assert!(v.is_visible());
        assert_eq!(v.release_deadline_ns(), None);

        assert_eq!(v.on_status(false, 0), VisibilityEffect::Park);
        assert!(!v.is_visible());
        assert_eq!(v.release_deadline_ns(), Some(1_000 * MS));

        assert_eq!(v.on_status(true, 500 * MS), VisibilityEffect::Wake { rebuild: false });
        assert!(v.is_visible());
        assert_eq!(v.release_deadline_ns(), None, "a visible window holds no timer");
    }

    #[test]
    fn a_reconnect_inside_the_debounce_never_releases() {
        // Ten rapid workspace flips: the acceptance's "no release churn".
        let mut v = shown();
        let mut t = 0;
        for _ in 0..10 {
            assert_eq!(v.on_status(false, t), VisibilityEffect::Park);
            t += 100 * MS;
            assert_eq!(v.on_status(true, t), VisibilityEffect::Wake { rebuild: false });
            t += 100 * MS;
            assert!(!v.is_released());
        }
        assert_eq!(v.parked_ns_total(t), 10 * 100 * MS);
    }

    #[test]
    fn staying_parked_past_the_debounce_releases_exactly_once() {
        let mut v = shown();
        v.on_status(false, 0);
        assert_eq!(v.on_deadline(1_000 * MS), VisibilityEffect::Release);
        assert!(v.is_released());
        assert!(!v.is_visible());
        // No re-arming: a released window holds no timer either.
        assert_eq!(v.release_deadline_ns(), None);
        assert_eq!(v.on_deadline(2_000 * MS), VisibilityEffect::None);
    }

    #[test]
    fn waking_from_released_asks_for_a_rebuild() {
        let mut v = shown();
        v.on_status(false, 0);
        v.on_deadline(1_000 * MS);
        assert_eq!(v.on_status(true, 5_000 * MS), VisibilityEffect::Wake { rebuild: true });
        assert!(v.is_visible());
        // The clock stopped at the release, not at the wake: the released time
        // is still hidden time, and it is counted once.
        assert_eq!(v.parked_ns_total(5_000 * MS), 1_000 * MS);
    }

    #[test]
    fn a_zero_debounce_parks_presents_but_never_releases() {
        // The documented fallback for a blank-flash verdict on FEMU.
        let mut v = VisibilityState::new(VisibilityPolicy { enabled: true, release_ms: 0 });
        v.on_status(true, 0);
        assert_eq!(v.on_status(false, 0), VisibilityEffect::Park);
        assert!(!v.is_visible(), "presents still stop");
        assert_eq!(v.release_deadline_ns(), None, "but nothing is ever released");
        assert_eq!(v.on_deadline(10_000 * MS), VisibilityEffect::None);
        assert_eq!(v.on_status(true, 10_000 * MS), VisibilityEffect::Wake { rebuild: false });
    }

    #[test]
    fn the_kill_switch_keeps_the_window_visible_through_a_park() {
        let mut v = VisibilityState::new(VisibilityPolicy { enabled: false, release_ms: 1_000 });
        v.on_status(true, 0);
        assert_eq!(v.on_status(false, 0), VisibilityEffect::Park);
        assert!(v.is_visible(), "CAMELLIA_PARK=0 gates nothing");
        assert_eq!(v.release_deadline_ns(), None);
        assert_eq!(v.on_deadline(9_999 * MS), VisibilityEffect::None);
    }

    #[test]
    fn a_repeated_status_is_inert() {
        let mut v = shown();
        assert_eq!(v.on_status(true, 0), VisibilityEffect::None);
        v.on_status(false, MS);
        assert_eq!(v.on_status(false, 2 * MS), VisibilityEffect::None);
        assert_eq!(v.state(), Visibility::Parked { since_ns: MS }, "the clock is not restarted");
    }

    #[test]
    fn the_timer_exists_exactly_while_parked() {
        // The wake-free pin: `Some` in Parked and nowhere else.
        let mut v = shown();
        for (expect_timer, step) in [(false, None), (true, Some(false)), (false, Some(true))] {
            if let Some(connected) = step {
                v.on_status(connected, 0);
            }
            assert_eq!(v.release_deadline_ns().is_some(), expect_timer);
        }
        v.on_status(false, 0);
        v.on_deadline(1_000 * MS);
        assert!(v.release_deadline_ns().is_none(), "Released holds no timer");
    }
}
