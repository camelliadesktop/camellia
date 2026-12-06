// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! BR1/BR8: hand a window's raw keys to a view the app embeds, keyed per
//! window (`koid`).
//!
//! The window manager sends keys to the listener registered for the focused
//! *window's* view (`camellia_wm/src/keyboard.rs`). A view the app embeds
//! inside its window (Camellia Browser's page, an interactive child
//! viewport) registers its own listener, which the window manager never
//! picks. While a sink is installed for a window's `koid`, each `input3` event
//! that window receives is offered to its sink first; an event the sink takes
//! never becomes a toolkit event. The app decides what it keeps (its own
//! shortcuts) and installs or clears the sink as the keyboard moves between
//! its toolkit and the child.
//!
//! A key held when the sink changes (BR6, #8): the toolkit's held keys are
//! released (B25's synthetic releases) on the first event after a sink is
//! installed for that window, as the release itself goes to the sink; the
//! sink's owner releases what it handed on when it clears the sink (the
//! browser sends its page `CANCEL`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// Takes an event (returns `true`) or leaves it to the toolkit (`false`).
/// Called on the runtime's worker thread, once per event, in order.
pub type KeySink = Arc<dyn Fn(&fidl_fuchsia_ui_input3::KeyEvent) -> bool + Send + Sync>;

#[derive(Default)]
struct WindowSink {
    sink: Option<KeySink>,
    /// Bumped by every install on this window, so its keyboard listener can
    /// tell a new sink from the one it last saw.
    generation: u64,
}

static SINKS: LazyLock<Mutex<HashMap<u64, WindowSink>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Install (`Some`) or clear (`None`) the sink for the window with `koid`.
pub fn set_key_sink_for(koid: u64, sink: Option<KeySink>) {
    let installing = sink.is_some();
    let mut map = SINKS.lock().unwrap();
    let entry = map.entry(koid).or_default();
    entry.sink = sink;
    if installing {
        entry.generation = entry.generation.wrapping_add(1);
    }
}

/// Install (`Some`) or clear (`None`) the sink for this process's main window.
pub fn set_key_sink(sink: Option<KeySink>) {
    set_key_sink_for(crate::views::main_koid(), sink);
}

/// The install count for `koid`: it changes when a sink is installed on it.
pub(crate) fn generation(koid: u64) -> u64 {
    SINKS.lock().unwrap().get(&koid).map_or(0, |s| s.generation)
}

/// Whether a sink is installed for `koid`.
pub fn has_key_sink_for(koid: u64) -> bool {
    SINKS.lock().unwrap().get(&koid).is_some_and(|s| s.sink.is_some())
}

/// Whether a sink is installed for this process's main window.
pub fn has_key_sink() -> bool {
    has_key_sink_for(crate::views::main_koid())
}

/// Offer `event` to `koid`'s sink; `true` if it took it.
pub(crate) fn offer(koid: u64, event: &fidl_fuchsia_ui_input3::KeyEvent) -> bool {
    // Cloned out of the lock: the sink may itself install or clear one.
    let sink = SINKS.lock().unwrap().get(&koid).and_then(|s| s.sink.clone());
    sink.is_some_and(|f| f(event))
}

/// Forget the sink for a window that has closed.
pub(crate) fn forget_window(koid: u64) {
    SINKS.lock().unwrap().remove(&koid);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sinks_are_isolated_per_window_koid() {
        let k1 = 0x1001;
        let k2 = 0x1002;
        let ev = fidl_fuchsia_ui_input3::KeyEvent::default();

        assert!(!has_key_sink_for(k1));
        assert!(!has_key_sink_for(k2));
        let g1_0 = generation(k1);
        let g2_0 = generation(k2);

        set_key_sink_for(k1, Some(Arc::new(|_| true)));
        assert!(has_key_sink_for(k1));
        assert!(!has_key_sink_for(k2));
        assert_ne!(generation(k1), g1_0);
        assert_eq!(generation(k2), g2_0);
        assert!(offer(k1, &ev));
        assert!(!offer(k2, &ev));

        set_key_sink_for(k2, Some(Arc::new(|_| false)));
        assert!(has_key_sink_for(k2));
        assert!(!offer(k2, &ev));
        assert!(offer(k1, &ev));

        forget_window(k1);
        assert!(!has_key_sink_for(k1));
        assert!(has_key_sink_for(k2));
        forget_window(k2);
    }
}
