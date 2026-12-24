// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4c: which windows have stopped answering
//! (documentation/g4c_unresponsive_window.md).
//!
//! Pure: `R` is the parked `WatchPing` responder, answered to ask "are you
//! there?". The next `WatchPing` is the "yes".

use std::collections::HashMap;

use crate::window_service::ConnectionId;

/// How long a window may take to answer. The dimmed or spinning window of
/// other desktops comes at 3 to 5 s; a single slow `update` is well below it.
pub const ANSWER_WITHIN_MS: i64 = 3_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing asked, or the last question answered.
    Quiet,
    /// Asked at this time, not yet answered.
    Asked(i64),
    NotResponding,
}

#[derive(Debug)]
struct Window<R> {
    conn: ConnectionId,
    /// The parked question; `None` once asked.
    question: Option<R>,
    state: State,
}

/// Every window whose client takes the question, by `ViewRef` koid.
#[derive(Debug)]
pub struct Pings<R> {
    windows: HashMap<u64, Window<R>>,
}

impl<R> Default for Pings<R> {
    fn default() -> Self {
        Self { windows: HashMap::new() }
    }
}

impl<R> Pings<R> {
    /// A `WatchPing` came in: the window's client is there. Whether the
    /// window had been judged not to respond. A connection is one window's, as
    /// every other watch's is, so a client cannot fill this with views of its
    /// own making.
    pub fn watch(&mut self, conn: ConnectionId, koid: u64, question: R) -> bool {
        self.windows.retain(|k, w| w.conn != conn || *k == koid);
        let now = Window { conn, question: Some(question), state: State::Quiet };
        self.windows.insert(koid, now).is_some_and(|w| w.state == State::NotResponding)
    }

    /// Input went to the window: the question to answer now, if none is open.
    pub fn ask(&mut self, koid: u64, now_ns: i64) -> Option<R> {
        let window = self.windows.get_mut(&koid)?;
        let question = window.question.take()?;
        window.state = State::Asked(now_ns);
        Some(question)
    }

    /// The time for the question asked at `asked_ns` is up. Whether the
    /// window is thereby judged not to respond.
    pub fn expire(&mut self, koid: u64, asked_ns: i64) -> bool {
        match self.windows.get_mut(&koid) {
            Some(w) if w.state == State::Asked(asked_ns) => {
                w.state = State::NotResponding;
                true
            }
            _ => false,
        }
    }

    pub fn is_responding(&self, koid: u64) -> bool {
        self.windows.get(&koid).is_none_or(|w| w.state != State::NotResponding)
    }

    /// Forget a departing client's windows.
    pub fn disconnect(&mut self, conn: ConnectionId) {
        self.windows.retain(|_, w| w.conn != conn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u64 = 7;

    #[test]
    fn a_window_that_never_asked_is_never_judged() {
        let mut p = Pings::<()>::default();
        assert_eq!(p.ask(W, 1), None);
        assert!(!p.expire(W, 1));
        assert!(p.is_responding(W));
    }

    #[test]
    fn one_question_at_a_time_and_the_next_call_answers_it() {
        let mut p = Pings::default();
        assert!(!p.watch(1, W, ()));
        assert_eq!(p.ask(W, 10), Some(()));
        assert_eq!(p.ask(W, 11), None, "one is open");
        assert!(!p.watch(1, W, ()));
        assert!(!p.expire(W, 10), "answered in time");
        assert!(p.is_responding(W));
        // An old question's timer says nothing about a new one.
        assert_eq!(p.ask(W, 20), Some(()));
        assert!(!p.expire(W, 10));
        assert!(p.expire(W, 20));
    }

    #[test]
    fn a_silent_window_is_judged_until_it_answers() {
        let mut p = Pings::default();
        p.watch(1, W, ());
        p.ask(W, 10);
        assert!(p.expire(W, 10));
        assert!(!p.is_responding(W));
        assert_eq!(p.ask(W, 30), None, "the question is still open");
        assert!(p.watch(1, W, ()), "it recovered");
        assert!(p.is_responding(W));
    }

    #[test]
    fn a_connection_is_one_windows() {
        let mut p = Pings::default();
        for koid in 0..100 {
            p.watch(1, koid, ());
        }
        p.watch(2, W, ());
        assert_eq!(p.windows.len(), 2);
        assert_eq!(p.ask(99, 1), Some(()));
        assert_eq!(p.ask(W, 1), Some(()));
    }

    #[test]
    fn a_departed_client_leaves_nothing() {
        let mut p = Pings::default();
        p.watch(1, W, ());
        p.ask(W, 10);
        p.expire(W, 10);
        p.disconnect(2);
        assert!(!p.is_responding(W));
        p.disconnect(1);
        assert!(p.is_responding(W));
    }
}
