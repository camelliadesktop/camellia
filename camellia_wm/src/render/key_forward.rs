// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B25 -- which listener a forwarded key goes to, and what the previous
//! listener is owed when that changes. Pure: no FIDL I/O; the interposer
//! (`keyboard.rs`) hands [`ForwardLedger::route`] the target it resolved and
//! the event it is about to forward, and sends what comes back.
//!
//! The interposer replaces Scenic's keyboard service for every Camellia
//! client, so it inherits that service's contract (`events.fidl`,
//! `KeyEventType`): a listener that loses the keyboard with a key down gets
//! `CANCEL` for it, and one that gains the keyboard with a key down gets
//! `SYNC`. Before B25 the interposer delivered `PRESSED` to one window and the
//! matching `RELEASED` to the next, and the first kept the key held.
//!
//! Design: [documentation/b25_held_key_focus_change.md](../../../documentation/b25_held_key_focus_change.md).

use fidl_fuchsia_ui_input3 as input3;

/// One event to deliver, and to whom (a `ViewRef` koid).
#[derive(Clone, Debug, PartialEq)]
pub struct Routed {
    pub koid: u64,
    pub event: input3::KeyEvent,
}

/// The last forwarding target and the keys it currently holds.
#[derive(Debug, Default)]
pub struct ForwardLedger {
    target: Option<u64>,
    /// Every key forwarded as actuated and not yet de-actuated, as the event
    /// that actuated it. At most a handful; a `Vec` keeps the order the keys
    /// went down, which is the order they are cancelled and re-synced in.
    held: Vec<input3::KeyEvent>,
}

impl ForwardLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// The events to send for one incoming key event, given the listener it
    /// is addressed to now (`None`: there is no listener to forward to).
    ///
    /// When the target moved since the last key, every held key is first
    /// cancelled to the old target and synced to the new one. This is lazy --
    /// it happens on the first key after the move, usually the held key's own
    /// release -- which is enough because the old target is unfocused in the
    /// meantime, and keeps the interposer from needing a hook on every place
    /// focus can change.
    pub fn route(&mut self, target: Option<u64>, event: input3::KeyEvent) -> Vec<Routed> {
        let mut out = Vec::new();
        if target != self.target {
            let stamp = event.timestamp;
            if let Some(old) = self.target {
                for held in &self.held {
                    out.push(Routed {
                        koid: old,
                        event: restamp(held, input3::KeyEventType::Cancel, stamp),
                    });
                }
            }
            if let Some(new) = target {
                for held in &self.held {
                    out.push(Routed {
                        koid: new,
                        event: restamp(held, input3::KeyEventType::Sync, stamp),
                    });
                }
            }
            self.target = target;
        }

        if let Some(key) = event.key {
            match event.type_ {
                Some(input3::KeyEventType::Pressed) | Some(input3::KeyEventType::Sync) => {
                    match self.held.iter_mut().find(|h| h.key == Some(key)) {
                        Some(slot) => *slot = event.clone(),
                        None => self.held.push(event.clone()),
                    }
                }
                Some(input3::KeyEventType::Released) | Some(input3::KeyEventType::Cancel) => {
                    self.held.retain(|h| h.key != Some(key));
                }
                _ => {}
            }
        }

        if let Some(koid) = target {
            out.push(Routed { koid, event });
        }
        out
    }

    /// How many keys the current target holds (for logging).
    pub fn held_count(&self) -> usize {
        self.held.len()
    }
}

/// `held` re-typed, re-timed, and stripped of anything that describes a
/// keystroke rather than a key: a `SYNC`/`CANCEL` states that a key is or is
/// no longer down, it does not type anything, so it carries no `key_meaning`
/// and no repeat sequence.
fn restamp(
    held: &input3::KeyEvent,
    type_: input3::KeyEventType,
    timestamp: Option<i64>,
) -> input3::KeyEvent {
    input3::KeyEvent {
        timestamp,
        type_: Some(type_),
        key: held.key,
        modifiers: held.modifiers,
        lock_state: held.lock_state,
        device_id: held.device_id,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fidl_fuchsia_input::Key;
    use input3::KeyEventType as T;

    const A: u64 = 11;
    const B: u64 = 22;

    fn ev(key: Key, type_: T, ts: i64) -> input3::KeyEvent {
        input3::KeyEvent {
            timestamp: Some(ts),
            type_: Some(type_),
            key: Some(key),
            key_meaning: Some(input3::KeyMeaning::Codepoint('x' as u32)),
            ..Default::default()
        }
    }

    /// (koid, key, type) triples, which is everything the tests care about.
    fn summary(out: &[Routed]) -> Vec<(u64, Key, T)> {
        out.iter().map(|r| (r.koid, r.event.key.unwrap(), r.event.type_.unwrap())).collect()
    }

    #[test]
    fn same_target_forwards_only_the_event() {
        let mut l = ForwardLedger::new();
        assert_eq!(
            summary(&l.route(Some(A), ev(Key::LeftShift, T::Pressed, 1))),
            vec![(A, Key::LeftShift, T::Pressed)]
        );
        assert_eq!(
            summary(&l.route(Some(A), ev(Key::LeftShift, T::Released, 2))),
            vec![(A, Key::LeftShift, T::Released)]
        );
    }

    /// The defect itself: Shift held in A, focus moves to B, Shift released.
    /// A must be told the key is gone and B that it was down.
    #[test]
    fn target_change_cancels_to_the_old_and_syncs_to_the_new() {
        let mut l = ForwardLedger::new();
        l.route(Some(A), ev(Key::LeftShift, T::Pressed, 1));
        let out = l.route(Some(B), ev(Key::LeftShift, T::Released, 5));
        assert_eq!(
            summary(&out),
            vec![
                (A, Key::LeftShift, T::Cancel),
                (B, Key::LeftShift, T::Sync),
                (B, Key::LeftShift, T::Released),
            ]
        );
        // Synthesized events carry the incoming timestamp and no text.
        assert_eq!(out[0].event.timestamp, Some(5));
        assert_eq!(out[0].event.key_meaning, None);
        assert_eq!(out[1].event.key_meaning, None);
        // And nothing is held any more.
        assert_eq!(l.held_count(), 0);
    }

    #[test]
    fn several_held_keys_move_in_press_order() {
        let mut l = ForwardLedger::new();
        l.route(Some(A), ev(Key::LeftCtrl, T::Pressed, 1));
        l.route(Some(A), ev(Key::LeftShift, T::Pressed, 2));
        let out = l.route(Some(B), ev(Key::K, T::Pressed, 3));
        assert_eq!(
            summary(&out),
            vec![
                (A, Key::LeftCtrl, T::Cancel),
                (A, Key::LeftShift, T::Cancel),
                (B, Key::LeftCtrl, T::Sync),
                (B, Key::LeftShift, T::Sync),
                (B, Key::K, T::Pressed),
            ]
        );
        assert_eq!(l.held_count(), 3);
    }

    #[test]
    fn a_released_key_is_not_cancelled_later() {
        let mut l = ForwardLedger::new();
        l.route(Some(A), ev(Key::LeftShift, T::Pressed, 1));
        l.route(Some(A), ev(Key::LeftShift, T::Released, 2));
        assert_eq!(
            summary(&l.route(Some(B), ev(Key::A, T::Pressed, 3))),
            vec![(B, Key::A, T::Pressed)]
        );
    }

    /// No listener: nothing is delivered, but the key is still down, so a
    /// listener that appears while it is held is synced.
    #[test]
    fn no_target_delivers_nothing_but_keeps_state() {
        let mut l = ForwardLedger::new();
        assert!(l.route(None, ev(Key::LeftShift, T::Pressed, 1)).is_empty());
        assert_eq!(
            summary(&l.route(Some(B), ev(Key::A, T::Pressed, 2))),
            vec![(B, Key::LeftShift, T::Sync), (B, Key::A, T::Pressed),]
        );
    }

    #[test]
    fn losing_the_target_cancels_without_a_sync() {
        let mut l = ForwardLedger::new();
        l.route(Some(A), ev(Key::LeftShift, T::Pressed, 1));
        assert_eq!(
            summary(&l.route(None, ev(Key::LeftShift, T::Released, 2))),
            vec![(A, Key::LeftShift, T::Cancel)]
        );
        assert_eq!(l.held_count(), 0);
    }

    /// A hotkey whose modifier was let go first forwards its key's release
    /// with no press ever forwarded. That is today's behaviour; the ledger
    /// must neither swallow it nor start holding anything.
    #[test]
    fn an_orphan_release_passes_through() {
        let mut l = ForwardLedger::new();
        assert_eq!(
            summary(&l.route(Some(A), ev(Key::F, T::Released, 1))),
            vec![(A, Key::F, T::Released)]
        );
        assert_eq!(l.held_count(), 0);
    }

    /// A repeated press of a held key replaces its record rather than holding
    /// it twice, so it is cancelled once.
    #[test]
    fn a_repeated_press_is_held_once() {
        let mut l = ForwardLedger::new();
        l.route(Some(A), ev(Key::J, T::Pressed, 1));
        l.route(Some(A), ev(Key::J, T::Pressed, 2));
        assert_eq!(l.held_count(), 1);
        let out = l.route(Some(B), ev(Key::J, T::Released, 3));
        assert_eq!(summary(&out).iter().filter(|(_, _, t)| *t == T::Cancel).count(), 1);
    }
}
