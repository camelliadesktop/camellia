// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Close arbitration (A8 phase 2b): asking a client before killing it.
//!
//! Before this the window manager's close was unconditional — `dismiss_tile`
//! sent the element's `ViewController` an epitaph and started D2's fade, for
//! every route, with no way for an application to say "you have unsaved work".
//! There was nowhere to put the question: nothing on Fuchsia delivers
//! `CloseRequested` to a client, so `window::Settings::exit_on_close_request`
//! has always been inert here.
//!
//! The policy lives here, pure, because every interesting part of it is a rule
//! rather than a mechanism: who may be asked, how long they get, and what a
//! second press means. `wm.rs` supplies the clock and the channels.

/// What the window manager should do about a close right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    /// Close it. Either nobody asked to be consulted, they had their chance,
    /// or the user insisted.
    CloseNow,
    /// Ask, and wait. The window stays exactly as it is meanwhile — no
    /// epitaph, no fade — because it may well survive.
    Ask,
}

/// How long a client has to answer before the window manager stops waiting.
///
/// Live-reloadable from `[layout] close_deadline_ms` so it can be tuned against
/// a real confirmation dialog rather than guessed at. 5 s is deliberately
/// generous: the cost of being too short is overriding a dialog the user is
/// reading, and the cost of being too long is a window that lingers a moment
/// after a client has already wedged.
pub const DEFAULT_CLOSE_DEADLINE_MS: u64 = 5_000;

/// One window's outstanding close request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingClose {
    /// When the window manager asked, in monotonic nanoseconds.
    pub asked_at_ns: i64,
}

/// Decide what a close gesture means for this window.
///
/// * `watching` — the client has an outstanding `WatchCloseRequested`, which is
///   the opt-in. A client that never asked is closed immediately, which keeps
///   every existing and foreign application working exactly as before.
/// * `pending` — a request already outstanding, if any.
///
/// The clock is deliberately absent: expiry is a *sweep*, not a gesture, so it
/// lives in [`expired`] and is driven by the process-wide deadline timer.
///
/// The second-gesture rule is the important one: pressing close again on a
/// window that is already being asked means *close it*. Every desktop has that
/// escape hatch, and without it a client that answers slowly is
/// indistinguishable from one that has hung.
pub fn decide(watching: bool, pending: Option<PendingClose>) -> CloseDecision {
    match (watching, pending) {
        // Already asking, and the user pressed close again: they are insisting.
        (_, Some(_)) => CloseDecision::CloseNow,
        // Opted in, nothing outstanding: ask.
        (true, None) => CloseDecision::Ask,
        // Never opted in: closed immediately, exactly as before phase 2b.
        (false, None) => CloseDecision::CloseNow,
    }
}

/// Has this window's outstanding request run out of time?
///
/// Separate from [`decide`] because it is driven by the clock rather than by a
/// gesture: the window manager sweeps pending closes on its own deadline timer,
/// the same one B11's trim and B12b's release share.
#[cfg(test)]
pub fn expired(pending: PendingClose, now_ns: i64, deadline_ms: u64) -> bool {
    now_ns.saturating_sub(pending.asked_at_ns) >= (deadline_ms as i64) * 1_000_000
}

/// When a pending close will expire, for the process-wide deadline timer.
#[cfg(test)]
pub fn deadline_ns(pending: PendingClose, deadline_ms: u64) -> i64 {
    pending.asked_at_ns.saturating_add((deadline_ms as i64) * 1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;
    const D: u64 = 5_000;

    #[test]
    fn a_client_that_never_asked_is_closed_immediately() {
        // The opt-in property: everything that existed before phase 2b keeps
        // closing exactly as it did.
        assert_eq!(decide(false, None), CloseDecision::CloseNow);
    }

    #[test]
    fn a_watching_client_is_asked_first() {
        assert_eq!(decide(true, None), CloseDecision::Ask);
    }

    #[test]
    fn a_second_press_closes_even_a_watching_client() {
        // The "not responding" escape hatch. Without it a slow client and a
        // hung one are indistinguishable to the user.
        let pending = PendingClose { asked_at_ns: 0 };
        assert_eq!(decide(true, Some(pending)), CloseDecision::CloseNow);
    }

    #[test]
    fn the_deadline_bounds_a_client_that_never_answers() {
        let pending = PendingClose { asked_at_ns: 0 };
        assert!(!expired(pending, 4_999 * MS, D));
        assert!(expired(pending, 5_000 * MS, D), "exactly at the deadline counts");
        assert!(expired(pending, 60_000 * MS, D));
    }

    #[test]
    fn the_deadline_is_measured_from_the_ask_not_from_boot() {
        // A window asked late in a long session must get the full deadline,
        // not none of it.
        let late = PendingClose { asked_at_ns: 3_600_000 * MS };
        assert!(!expired(late, 3_600_100 * MS, D));
        assert!(expired(late, 3_605_000 * MS, D));
        assert_eq!(deadline_ns(late, D), 3_605_000 * MS);
    }

    #[test]
    fn a_zero_deadline_closes_at_once() {
        // `close_deadline_ms = 0` is the escape hatch for an operator who wants
        // the old unconditional behaviour back without rebuilding.
        let pending = PendingClose { asked_at_ns: 42 * MS };
        assert!(expired(pending, 42 * MS, 0));
    }
}
