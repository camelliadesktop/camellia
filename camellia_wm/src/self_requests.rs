// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Policy for `camellia.window/WindowSelf`'s advisory requests (ROADMAP E0).
//!
//! Both `ActivateSelf` and `RequestState` are requests, not commands: the
//! window manager stays authoritative. *Whether* to honor one is a decision
//! with no I/O in it, so it lives here as a pure function and is unit-tested
//! directly — `wm.rs` only carries it out.
//!
//! See documentation/e0_camellia_window_fidl.md §5 for why the v1 policy is
//! deliberately permissive: until G4.2 makes clicks unforgeable in the window
//! manager, `ActivateSelf` is the *only* way a window body can raise itself,
//! so tightening it now would cost real usability to prevent a nuisance.

use fidl_camellia_window as fwin;

use crate::layout::WindowState;

/// What to do about an `ActivateSelf` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivateDecision {
    /// Honor it: focus, raise, un-minimize.
    Activate,
    /// Decline, but record that the window wants attention so a shell can
    /// highlight it (`WindowInfo.attention`).
    MarkAttention,
    /// Decline silently, with a reason for the log.
    Decline(DeclineReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclineReason {
    /// The koid does not name a live window.
    UnknownWindow,
    /// An interactive move/resize grab is in progress.
    GrabInProgress,
}

/// Decide an `ActivateSelf`.
///
/// - An unknown koid is rejected outright — this is the whole of `WindowSelf`'s
///   access control.
/// - A grab always wins: pulling focus out from under a drag is never what
///   the user asked for, and this is also what stops a click-to-raise call
///   from fighting a title-bar drag that is already moving the window.
/// - On the active workspace, honor it.
/// - Elsewhere, mark attention rather than yanking the user to another
///   workspace. A window that wants the front is not permission to redraw the
///   whole screen.
pub fn decide_activate_self(
    known_window: bool,
    grab_active: bool,
    on_active_workspace: bool,
) -> ActivateDecision {
    if !known_window {
        return ActivateDecision::Decline(DeclineReason::UnknownWindow);
    }
    if grab_active {
        return ActivateDecision::Decline(DeclineReason::GrabInProgress);
    }
    if on_active_workspace { ActivateDecision::Activate } else { ActivateDecision::MarkAttention }
}

/// What to do about a `RequestState` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateAction {
    /// Return the window to its pre-managed geometry.
    Restore,
    Minimize,
    Maximize,
    Fullscreen,
    /// Do nothing, with a reason for the log.
    Ignore(IgnoreReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoreReason {
    UnknownWindow,
    GrabInProgress,
    /// The window is already in the requested state.
    AlreadyInState,
    /// The requested state is window-manager policy, not client state
    /// (`SNAPPED` carries an edge and a fraction the client cannot choose),
    /// or is a value from a newer version of the protocol.
    WmPolicyState,
}

/// Decide a `RequestState`.
///
/// A request for the state a window is already in is a no-op rather than a
/// toggle: the underlying model verbs are toggles, and treating a repeated
/// "please be maximized" as "un-maximize" would make an idempotent-looking
/// request destructive.
pub fn decide_request_state(
    known_window: bool,
    grab_active: bool,
    current: WindowState,
    requested: fwin::WindowState,
) -> StateAction {
    if !known_window {
        return StateAction::Ignore(IgnoreReason::UnknownWindow);
    }
    if grab_active {
        return StateAction::Ignore(IgnoreReason::GrabInProgress);
    }
    match requested {
        fwin::WindowState::Normal => {
            if current == WindowState::Normal {
                StateAction::Ignore(IgnoreReason::AlreadyInState)
            } else {
                StateAction::Restore
            }
        }
        fwin::WindowState::Minimized => {
            if current == WindowState::Minimized {
                StateAction::Ignore(IgnoreReason::AlreadyInState)
            } else {
                StateAction::Minimize
            }
        }
        fwin::WindowState::Maximized => {
            if current == WindowState::Maximized {
                StateAction::Ignore(IgnoreReason::AlreadyInState)
            } else {
                StateAction::Maximize
            }
        }
        fwin::WindowState::Fullscreen => {
            if current == WindowState::Fullscreen {
                StateAction::Ignore(IgnoreReason::AlreadyInState)
            } else {
                StateAction::Fullscreen
            }
        }
        // SNAPPED, and any value a future protocol version adds.
        _ => StateAction::Ignore(IgnoreReason::WmPolicyState),
    }
}

// --- C6a: StartMove / StartResize --------------------------------------

/// What to do about a `StartMove` or `StartResize` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartGrabDecision {
    /// Begin the grab at the window manager's own pointer position.
    Begin,
    /// A14: the window is **tiled**, and the request is a *move*. A tiled
    /// window cannot be moved — it has no floating rect — but it can be
    /// **swapped**, so the request becomes a swap drag rather than a refusal.
    ///
    /// C6a refused this outright, correctly at the time: before A14 there was
    /// nothing a tiled window's headerbar drag could do. The refusal is what
    /// made a libcosmic window draggable by its 10 px WM band and dead on its
    /// own headerbar, because only the first reaches `ChromeHit::TitleBar` —
    /// the second is client-side and arrives here.
    BeginSwapDrag,
    /// Decline silently, with a reason for the log. Both verbs are one-way, so
    /// a refusal is never reported to the caller: a client has no useful
    /// fallback, and a reply would only tell an ill-behaved one whether its
    /// probe landed.
    Refuse(RefuseReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefuseReason {
    /// The koid does not name a live window.
    UnknownWindow,
    /// No button is held, so no drag is in progress to hand over. This is the
    /// case a Wayland serial exists to catch.
    NoPress,
    /// A press is live, but on a different window.
    PressOnAnotherWindow,
    /// A grab is already running (C6a design decision 6: one at a time,
    /// first wins), which also makes a client that spams the verb harmless.
    GrabInProgress,
    /// The window is tiled. A6's model says moving a tiled window is a swap,
    /// not a free drag, and that is a layout feature rather than an input one
    /// (C6a §9).
    NotFloating,
}

/// Decide a `StartMove`/`StartResize`.
///
/// `latched_here` is the window manager's answer to its own question — *is
/// there a live press latched to this window, right now?* — from
/// [`crate::render::injection::Router::latched_tile`]. C6a §6 records why that
/// replaces Wayland's input serial outright: the window manager is the party
/// that decided whether to deliver the press, so a client cannot fabricate one
/// it never received. No token, no nonce, no replay window.
pub fn decide_start_grab(
    known_window: bool,
    grab_active: bool,
    latched_here: LatchState,
    floating: bool,
    moving: bool,
) -> StartGrabDecision {
    if !known_window {
        return StartGrabDecision::Refuse(RefuseReason::UnknownWindow);
    }
    if grab_active {
        return StartGrabDecision::Refuse(RefuseReason::GrabInProgress);
    }
    match latched_here {
        LatchState::None => return StartGrabDecision::Refuse(RefuseReason::NoPress),
        LatchState::OtherWindow => {
            return StartGrabDecision::Refuse(RefuseReason::PressOnAnotherWindow);
        }
        LatchState::ThisWindow => {}
    }
    if !floating {
        // A14: a tiled window's headerbar drag swaps it. A tiled *resize* is
        // still refused — dragging a tiled edge would mean "change the split
        // ratio", which is `Mod+R` resize mode's job and a different gesture
        // with a different target.
        return if moving {
            StartGrabDecision::BeginSwapDrag
        } else {
            StartGrabDecision::Refuse(RefuseReason::NotFloating)
        };
    }
    StartGrabDecision::Begin
}

/// Where the press-drag latch stands relative to the requesting window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatchState {
    /// No button is held, or the press is on window-manager chrome.
    None,
    ThisWindow,
    OtherWindow,
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{SnapEdge, SnapFraction};

    #[test]
    fn activate_self_honors_a_window_on_the_active_workspace() {
        assert_eq!(decide_activate_self(true, false, true), ActivateDecision::Activate);
    }

    #[test]
    fn activate_self_marks_attention_instead_of_switching_workspaces() {
        // The documented advisory behavior: the request is not honored, the
        // active workspace does not change, and a shell learns the window
        // wants the user.
        assert_eq!(decide_activate_self(true, false, false), ActivateDecision::MarkAttention);
    }

    #[test]
    fn activate_self_is_dropped_during_a_grab() {
        assert_eq!(
            decide_activate_self(true, true, true),
            ActivateDecision::Decline(DeclineReason::GrabInProgress)
        );
        // Even from another workspace: a grab is not an attention-worthy
        // moment, it is a moment to stay out of the way.
        assert_eq!(
            decide_activate_self(true, true, false),
            ActivateDecision::Decline(DeclineReason::GrabInProgress)
        );
    }

    #[test]
    fn activate_self_rejects_a_foreign_or_stale_koid() {
        assert_eq!(
            decide_activate_self(false, false, true),
            ActivateDecision::Decline(DeclineReason::UnknownWindow)
        );
        // Unknown wins over every other consideration.
        assert_eq!(
            decide_activate_self(false, true, false),
            ActivateDecision::Decline(DeclineReason::UnknownWindow)
        );
    }

    #[test]
    fn request_state_maps_each_state_to_its_action() {
        let cases = [
            (WindowState::Normal, fwin::WindowState::Maximized, StateAction::Maximize),
            (WindowState::Normal, fwin::WindowState::Fullscreen, StateAction::Fullscreen),
            (WindowState::Normal, fwin::WindowState::Minimized, StateAction::Minimize),
            (WindowState::Maximized, fwin::WindowState::Normal, StateAction::Restore),
            (WindowState::Fullscreen, fwin::WindowState::Normal, StateAction::Restore),
            (WindowState::Minimized, fwin::WindowState::Normal, StateAction::Restore),
            // Un-minimizing straight into a managed state is one step.
            (WindowState::Minimized, fwin::WindowState::Maximized, StateAction::Maximize),
            (WindowState::Fullscreen, fwin::WindowState::Maximized, StateAction::Maximize),
        ];
        for (current, requested, expected) in cases {
            assert_eq!(
                decide_request_state(true, false, current, requested),
                expected,
                "{current:?} -> {requested:?}"
            );
        }
    }

    #[test]
    fn request_state_is_idempotent_not_a_toggle() {
        // The model's verbs are toggles; the protocol's are assertions. Asking
        // twice for MAXIMIZED must not un-maximize.
        for state in [
            WindowState::Normal,
            WindowState::Minimized,
            WindowState::Maximized,
            WindowState::Fullscreen,
        ] {
            let requested = match state {
                WindowState::Normal => fwin::WindowState::Normal,
                WindowState::Minimized => fwin::WindowState::Minimized,
                WindowState::Maximized => fwin::WindowState::Maximized,
                _ => fwin::WindowState::Fullscreen,
            };
            assert_eq!(
                decide_request_state(true, false, state, requested),
                StateAction::Ignore(IgnoreReason::AlreadyInState),
                "{state:?}"
            );
        }
    }

    #[test]
    fn request_state_ignores_snapped_and_unknown_values() {
        assert_eq!(
            decide_request_state(true, false, WindowState::Normal, fwin::WindowState::Snapped),
            StateAction::Ignore(IgnoreReason::WmPolicyState)
        );
        // A snapped window can still be restored or maximized.
        let snapped = WindowState::Snapped(SnapEdge::Left, SnapFraction::Half);
        assert_eq!(
            decide_request_state(true, false, snapped, fwin::WindowState::Normal),
            StateAction::Restore
        );
        // A value from a newer protocol version is ignored, not guessed at.
        assert_eq!(
            decide_request_state(true, false, WindowState::Normal, fwin::WindowState::unknown()),
            StateAction::Ignore(IgnoreReason::WmPolicyState)
        );
    }

    #[test]
    fn request_state_is_dropped_during_a_grab_and_for_unknown_windows() {
        assert_eq!(
            decide_request_state(true, true, WindowState::Normal, fwin::WindowState::Maximized),
            StateAction::Ignore(IgnoreReason::GrabInProgress)
        );
        assert_eq!(
            decide_request_state(false, false, WindowState::Normal, fwin::WindowState::Maximized),
            StateAction::Ignore(IgnoreReason::UnknownWindow)
        );
    }

    // --- C6a ---------------------------------------------------------

    /// C6a §7.3: granted only when the latch names the requesting window.
    /// The three refusals are the whole of the protection, so each is pinned.
    #[test]
    fn start_grab_is_granted_only_against_a_live_press_on_the_caller() {
        // The happy path: this window is holding a press the WM delivered.
        assert_eq!(
            decide_start_grab(true, false, LatchState::ThisWindow, true, /*moving=*/ true),
            StartGrabDecision::Begin
        );

        // No press at all. This is the case a Wayland serial exists to catch,
        // and the one an application would hit by calling the verb out of the
        // blue -- it is refused without the window manager holding any token.
        assert_eq!(
            decide_start_grab(true, false, LatchState::None, true, /*moving=*/ true),
            StartGrabDecision::Refuse(RefuseReason::NoPress)
        );

        // A press exists, but on someone else's window: a client cannot ride
        // another window's drag.
        assert_eq!(
            decide_start_grab(true, false, LatchState::OtherWindow, true, /*moving=*/ true),
            StartGrabDecision::Refuse(RefuseReason::PressOnAnotherWindow)
        );

        // An unknown koid, which is all of WindowSelf's access control.
        assert_eq!(
            decide_start_grab(false, false, LatchState::ThisWindow, true, /*moving=*/ true),
            StartGrabDecision::Refuse(RefuseReason::UnknownWindow)
        );
    }

    /// Design decision 6 -- one grab at a time, first wins -- and it outranks
    /// a valid latch, which is what makes a client that spams the verb during
    /// its own drag harmless.
    #[test]
    fn a_running_grab_beats_a_valid_request() {
        assert_eq!(
            decide_start_grab(true, true, LatchState::ThisWindow, true, /*moving=*/ true),
            StartGrabDecision::Refuse(RefuseReason::GrabInProgress)
        );
    }

    /// **A14.** C6a refused a tiled window outright, and its own comment said
    /// why that was interim: *"A6's model makes moving one a swap, which is a
    /// layout feature rather than an input one"*. A14 built the swap, so the
    /// request now becomes one.
    ///
    /// This is the fix for the gap FEMU found: a libcosmic window was draggable
    /// by the 10 px WM band above its headerbar and dead on the headerbar
    /// itself, because only the band reaches `ChromeHit::TitleBar` — the
    /// headerbar is the client's own pixels, so its drag arrives here instead.
    #[test]
    fn a_tiled_window_moves_by_swapping() {
        assert_eq!(
            decide_start_grab(true, false, LatchState::ThisWindow, false, /*moving=*/ true),
            StartGrabDecision::BeginSwapDrag
        );
    }

    /// A tiled **resize** is still refused. Dragging a tiled edge would mean
    /// "change the split ratio", which is `Mod+R` resize mode's gesture with a
    /// different target — not something to infer from a headerbar verb.
    #[test]
    fn a_tiled_window_is_still_refused_a_resize() {
        assert_eq!(
            decide_start_grab(true, false, LatchState::ThisWindow, false, /*moving=*/ false),
            StartGrabDecision::Refuse(RefuseReason::NotFloating)
        );
    }

    /// And every earlier refusal still outranks the new decision: a swap drag
    /// is only reachable once the latch, the window and the grab state all
    /// agree, exactly as a move is.
    #[test]
    fn the_swap_drag_decision_does_not_bypass_any_guard() {
        for latch in [LatchState::None, LatchState::OtherWindow] {
            assert!(matches!(
                decide_start_grab(true, false, latch, false, /*moving=*/ true),
                StartGrabDecision::Refuse(_)
            ));
        }
        assert!(matches!(
            decide_start_grab(true, true, LatchState::ThisWindow, false, /*moving=*/ true),
            StartGrabDecision::Refuse(RefuseReason::GrabInProgress)
        ));
        assert!(matches!(
            decide_start_grab(false, false, LatchState::ThisWindow, false, /*moving=*/ true),
            StartGrabDecision::Refuse(RefuseReason::UnknownWindow)
        ));
    }
}
