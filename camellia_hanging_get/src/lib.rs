// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The hanging-get bookkeeping behind every Camellia `Watch*` method: the
//! window manager's `camellia.window` (ROADMAP E0, where it started), the
//! settings service's `Config` / `Library` / `Theme`, and the notification
//! daemon's `WatchActive` / `WatchHistory` (R2).
//!
//! Every `Watch*` in the protocol has the same contract: the first call on a
//! connection returns immediately, and each later call blocks until the value
//! differs from the one that connection was last told. That is entirely a
//! function of (last value sent, currently parked responder, current value),
//! so it lives here as a pure state machine generic over the responder type —
//! the FIDL responders in `wm.rs` are just `R`, and the tests use integers.
//!
//! Hanging gets rather than event streams: a slow shell client self-throttles
//! (it simply asks again later and gets the newest state) instead of building
//! an unbounded queue of stale events in the window manager.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

/// What a `Watch` call should do, decided by [`HangingGet::watch`].
#[derive(Debug, PartialEq, Eq)]
pub enum WatchOutcome<T, R> {
    /// Answer the caller immediately with this value.
    Respond(R, T),
    /// The caller is up to date; its responder is parked until the value
    /// changes.
    Parked,
    /// The connection already had a call pending. This is a protocol
    /// violation; the caller should close the channel and drop the returned
    /// responder without replying.
    AlreadyPending(R),
}

/// One connection's view of one watched value.
#[derive(Debug)]
pub struct HangingGet<T, R> {
    last_sent: Option<T>,
    parked: Option<R>,
}

impl<T, R> Default for HangingGet<T, R> {
    fn default() -> Self {
        HangingGet { last_sent: None, parked: None }
    }
}

impl<T: Clone + PartialEq, R> HangingGet<T, R> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether a responder is currently parked (so the owner knows a change
    /// notification has somewhere to go). Asserted by the tests; the WM
    /// itself never needs to ask, because `on_change` is a no-op when
    /// nothing is parked.
    #[allow(dead_code)]
    pub fn is_parked(&self) -> bool {
        self.parked.is_some()
    }

    /// A client called `Watch`.
    pub fn watch(&mut self, responder: R, current: &T) -> WatchOutcome<T, R> {
        if self.parked.is_some() {
            return WatchOutcome::AlreadyPending(responder);
        }
        if self.last_sent.as_ref() == Some(current) {
            self.parked = Some(responder);
            return WatchOutcome::Parked;
        }
        self.last_sent = Some(current.clone());
        WatchOutcome::Respond(responder, current.clone())
    }

    /// The watched value may have changed. Returns the parked responder and
    /// the value to send it, if it is now out of date.
    pub fn on_change(&mut self, current: &T) -> Option<(R, T)> {
        if self.last_sent.as_ref() == Some(current) {
            return None;
        }
        let responder = self.parked.take()?;
        self.last_sent = Some(current.clone());
        Some((responder, current.clone()))
    }
}

/// One connection's watcher, for a service whose watched value is a
/// generation number (it builds the snapshot when it answers).
pub type Watcher<R> = Rc<RefCell<HangingGet<u64, R>>>;

/// Every connection's [`Watcher`] for one watched value, so a change can wake
/// each parked responder that is now out of date. The registry holds them
/// weakly: a connection's serving task owns its watcher, and when the
/// connection ends the watcher (and any responder parked in it) goes with it.
pub struct Watchers<R> {
    conns: Vec<Weak<RefCell<HangingGet<u64, R>>>>,
}

impl<R> Default for Watchers<R> {
    fn default() -> Self {
        Watchers { conns: Vec::new() }
    }
}

impl<R> Watchers<R> {
    /// A new connection's watcher, registered for [`Watchers::changed`].
    pub fn connect(&mut self) -> Watcher<R> {
        let watcher = Rc::new(RefCell::new(HangingGet::new()));
        self.conns.push(Rc::downgrade(&watcher));
        watcher
    }

    /// The value moved to `generation`: every responder parked on an older
    /// one, to be answered now with the current snapshot. Ended connections
    /// are dropped from the registry.
    pub fn changed(&mut self, generation: u64) -> Vec<R> {
        self.conns.retain(|w| w.strong_count() > 0);
        self.conns
            .iter()
            .filter_map(|w| w.upgrade())
            .filter_map(|w| w.borrow_mut().on_change(&generation).map(|(r, _)| r))
            .collect()
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Responders are opaque to this module; integers stand in for them.
    type Hg = HangingGet<u32, u8>;

    fn responded<T, R>(outcome: WatchOutcome<T, R>) -> (R, T) {
        match outcome {
            WatchOutcome::Respond(r, v) => (r, v),
            WatchOutcome::Parked => panic!("expected an immediate response, got Parked"),
            WatchOutcome::AlreadyPending(_) => {
                panic!("expected an immediate response, got AlreadyPending")
            }
        }
    }

    #[test]
    fn first_call_returns_immediately() {
        let mut hg = Hg::new();
        let (responder, value) = responded(hg.watch(1, &7));
        assert_eq!((responder, value), (1, 7));
        assert!(!hg.is_parked());
    }

    #[test]
    fn second_call_parks_until_the_value_changes() {
        let mut hg = Hg::new();
        responded(hg.watch(1, &7));

        assert_eq!(hg.watch(2, &7), WatchOutcome::Parked);
        assert!(hg.is_parked());

        // An identical value does not unpark it.
        assert_eq!(hg.on_change(&7), None);
        assert!(hg.is_parked());

        // A real change does, delivering the parked responder.
        assert_eq!(hg.on_change(&9), Some((2, 9)));
        assert!(!hg.is_parked());
    }

    #[test]
    fn a_change_while_unparked_is_delivered_on_the_next_call() {
        let mut hg = Hg::new();
        responded(hg.watch(1, &7));
        // Value moves while the client is not watching: no responder to wake.
        assert_eq!(hg.on_change(&9), None);
        // The client's next call returns straight away with the new value,
        // rather than parking and missing the edge.
        assert_eq!(responded(hg.watch(2, &9)), (2, 9));
    }

    #[test]
    fn value_that_changes_and_changes_back_leaves_the_watcher_parked() {
        let mut hg = Hg::new();
        responded(hg.watch(1, &7));
        assert_eq!(hg.watch(2, &7), WatchOutcome::Parked);
        // Observed only after it settled back: nothing to report.
        assert_eq!(hg.on_change(&9), Some((2, 9)));
        assert_eq!(hg.watch(3, &9), WatchOutcome::Parked);
        assert_eq!(hg.on_change(&9), None);
        assert!(hg.is_parked());
    }

    #[test]
    fn concurrent_watch_is_reported_as_a_protocol_violation() {
        let mut hg = Hg::new();
        responded(hg.watch(1, &7));
        assert_eq!(hg.watch(2, &7), WatchOutcome::Parked);
        // Second concurrent call: the responder comes back so the caller can
        // drop it and close the channel; the parked one is untouched.
        assert_eq!(hg.watch(3, &7), WatchOutcome::AlreadyPending(3));
        assert_eq!(hg.on_change(&9), Some((2, 9)));
    }

    #[test]
    fn a_change_wakes_every_out_of_date_connection_once() {
        let mut watchers = Watchers::<u8>::default();
        let a = watchers.connect();
        let b = watchers.connect();
        responded(a.borrow_mut().watch(1, &5));
        responded(b.borrow_mut().watch(2, &5));
        assert_eq!(a.borrow_mut().watch(3, &5), WatchOutcome::Parked);
        assert_eq!(b.borrow_mut().watch(4, &5), WatchOutcome::Parked);
        let mut woken = watchers.changed(6);
        woken.sort();
        assert_eq!(woken, vec![3, 4]);
        assert!(watchers.changed(6).is_empty(), "nothing parked any more");
    }

    #[test]
    fn an_ended_connection_is_forgotten() {
        let mut watchers = Watchers::<u8>::default();
        let a = watchers.connect();
        responded(a.borrow_mut().watch(1, &5));
        assert_eq!(a.borrow_mut().watch(2, &5), WatchOutcome::Parked);
        drop(a);
        assert!(watchers.changed(6).is_empty());
        assert!(watchers.conns.is_empty());
    }
}
