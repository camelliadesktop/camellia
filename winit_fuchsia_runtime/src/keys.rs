// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B25 -- the keys this window believes are held, and what each input3 event
//! means to winit. Pure: no FIDL, no injection; `input.rs` feeds it and turns
//! its answers into `WindowEvent`s.
//!
//! The held set used to be a local of the keyboard listener, driven by
//! `PRESSED`/`RELEASED` alone, so a key released after focus moved away stayed
//! held here for good -- and the set is what `ModifiersChanged` is computed
//! from. Two things now clear it: the input3 contract (`SYNC` means actuated,
//! `CANCEL` means de-actuated, `events.fidl`), and winit's own convention of
//! releasing every held key synthetically on focus loss. The dedup rules below
//! are what let both arrive without double-releasing anything.
//!
//! Design: [documentation/b25_held_key_focus_change.md](../../documentation/b25_held_key_focus_change.md).

use fidl_fuchsia_input::Key;
use fidl_fuchsia_ui_input3::KeyEventType;
use std::collections::HashSet;
use winit_core::event::ElementState;

/// What one input3 event becomes for winit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEdge {
    pub state: ElementState,
    /// winit's `is_synthetic`: the key did not move, the window's view of it
    /// did (a focus change).
    pub synthetic: bool,
}

#[derive(Debug, Default)]
pub struct KeyTracker {
    held: HashSet<Key>,
}

impl KeyTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply one input3 event; `None` means winit is told nothing.
    ///
    /// `PRESSED`/`RELEASED` always pass (an orphan release is delivered, as it
    /// was before B25). `SYNC`/`CANCEL` pass only when they change what this
    /// window believes, so a `CANCEL` for a key already released by
    /// [`KeyTracker::focus_lost`] is silent.
    pub fn on_event(&mut self, key: Key, type_: KeyEventType) -> Option<KeyEdge> {
        let edge = |state, synthetic| Some(KeyEdge { state, synthetic });
        match type_ {
            KeyEventType::Pressed => {
                self.held.insert(key);
                edge(ElementState::Pressed, false)
            }
            KeyEventType::Released => {
                self.held.remove(&key);
                edge(ElementState::Released, false)
            }
            KeyEventType::Sync => {
                if self.held.insert(key) {
                    edge(ElementState::Pressed, true)
                } else {
                    None
                }
            }
            KeyEventType::Cancel => {
                if self.held.remove(&key) {
                    edge(ElementState::Released, true)
                } else {
                    None
                }
            }
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    /// The window lost the keyboard: forget every held key, returning them in
    /// a stable order so each can be released synthetically.
    pub fn focus_lost(&mut self) -> Vec<Key> {
        let mut keys: Vec<Key> = self.held.drain().collect();
        keys.sort_by_key(|k| k.into_primitive());
        keys
    }

    pub fn held(&self) -> &HashSet<Key> {
        &self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyEventType as T;

    fn press(synthetic: bool) -> Option<KeyEdge> {
        Some(KeyEdge { state: ElementState::Pressed, synthetic })
    }
    fn release(synthetic: bool) -> Option<KeyEdge> {
        Some(KeyEdge { state: ElementState::Released, synthetic })
    }

    #[test]
    fn pressed_and_released_always_pass() {
        let mut t = KeyTracker::new();
        assert_eq!(t.on_event(Key::A, T::Pressed), press(false));
        assert!(t.held().contains(&Key::A));
        assert_eq!(t.on_event(Key::A, T::Released), release(false));
        assert!(t.held().is_empty());
        // An orphan release still reaches winit, as before B25.
        assert_eq!(t.on_event(Key::B, T::Released), release(false));
    }

    #[test]
    fn sync_is_a_synthetic_press_once() {
        let mut t = KeyTracker::new();
        assert_eq!(t.on_event(Key::LeftShift, T::Sync), press(true));
        assert_eq!(t.on_event(Key::LeftShift, T::Sync), None);
        assert!(t.held().contains(&Key::LeftShift));
    }

    #[test]
    fn cancel_is_a_synthetic_release_only_if_held() {
        let mut t = KeyTracker::new();
        assert_eq!(t.on_event(Key::LeftShift, T::Cancel), None);
        t.on_event(Key::LeftShift, T::Pressed);
        assert_eq!(t.on_event(Key::LeftShift, T::Cancel), release(true));
        assert!(t.held().is_empty());
    }

    /// The composition the design depends on: focus loss releases first, and
    /// the window manager's later `CANCEL` for the same key is silent.
    #[test]
    fn focus_loss_then_cancel_releases_once() {
        let mut t = KeyTracker::new();
        t.on_event(Key::LeftShift, T::Pressed);
        t.on_event(Key::LeftCtrl, T::Pressed);
        let released = t.focus_lost();
        assert_eq!(released.len(), 2);
        assert!(released.contains(&Key::LeftShift) && released.contains(&Key::LeftCtrl));
        assert!(t.held().is_empty());
        assert_eq!(t.on_event(Key::LeftShift, T::Cancel), None);
        assert!(t.focus_lost().is_empty(), "idempotent");
    }

    #[test]
    fn focus_lost_order_is_stable() {
        let mut a = KeyTracker::new();
        let mut b = KeyTracker::new();
        for k in [Key::Z, Key::LeftShift, Key::A] {
            a.on_event(k, T::Pressed);
        }
        for k in [Key::A, Key::Z, Key::LeftShift] {
            b.on_event(k, T::Pressed);
        }
        assert_eq!(a.focus_lost(), b.focus_lost());
    }
}
