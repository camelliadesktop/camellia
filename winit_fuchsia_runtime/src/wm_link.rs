// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! H7: the one door to the window manager's own protocols
//! (`camellia.window.WindowManager`, `WindowSelf`).
//!
//! **A component below the window manager must never open a new connection
//! to a protocol the window manager serves once it has gone away.** Shell
//! surfaces, applets and Settings are its descendants; while it stops, the
//! component framework destroys them, and a fresh open routed to the
//! stopping window manager queues an on-demand start of it behind the stop.
//! The open sits in the opener's execution scope, the opener's destroy waits
//! for that scope, and the window manager's stop waits for the destroy: a
//! deadlock that left the session with a dead window manager that could not
//! be restarted (h7_wm_restart.md §2.3).
//!
//! So every connection the runtime makes goes through [`connect`], and the
//! first sign that the window manager has gone ([`mark_gone`]: a long-lived
//! watch ended, a call on an open channel failed) closes the door for the
//! rest of the process. Nothing is lost: a window manager that restarts
//! starts its shell surfaces afresh, and an application's windows do not
//! survive it either (element_manager closes them).

use fidl::endpoints::{DiscoverableProtocolMarker, Proxy};
use std::sync::atomic::{AtomicBool, Ordering};

static GONE: AtomicBool = AtomicBool::new(false);

/// Whether this process has seen the window manager go away.
pub fn gone() -> bool {
    GONE.load(Ordering::SeqCst)
}

/// The window manager has gone away; never connect to it again. `why` is
/// logged once.
pub fn mark_gone(why: &str) {
    if !GONE.swap(true, Ordering::SeqCst) {
        log::info!("H7: the window manager has gone ({why}); no new connections to it");
    }
}

/// Marks the window manager gone if `error` is a closed channel, which on a
/// window manager protocol means it went away.
pub fn note_error(what: &str, error: &fidl::Error) {
    if matches!(error, fidl::Error::ClientChannelClosed { .. }) {
        mark_gone(what);
    }
}

#[derive(Debug)]
pub enum ConnectError {
    /// The window manager went away earlier in this process's life.
    Gone,
    Connect(anyhow::Error),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Gone => f.write_str("the window manager has gone"),
            ConnectError::Connect(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for ConnectError {}

/// `connect_to_protocol`, unless the window manager has gone.
pub fn connect<P: DiscoverableProtocolMarker>() -> Result<P::Proxy, ConnectError>
where
    P::Proxy: Proxy,
{
    if gone() {
        return Err(ConnectError::Gone);
    }
    fuchsia_component::client::connect_to_protocol::<P>().map_err(ConnectError::Connect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[fuchsia::test]
    async fn the_door_closes_once_and_stays_closed() {
        // One process-wide latch: this test owns it.
        assert!(!gone());
        assert!(connect::<fidl_camellia_window::WindowSelfMarker>().is_ok());
        note_error("a transport error", &fidl::Error::Invalid);
        assert!(!gone(), "only a closed channel means the window manager went away");
        note_error(
            "WatchLayout",
            &fidl::Error::ClientChannelClosed {
                epitaph: fidl::Epitaph::PeerClosed,
                protocol_name: "camellia.window.WindowManager",
            },
        );
        assert!(gone());
        assert!(matches!(
            connect::<fidl_camellia_window::WindowSelfMarker>(),
            Err(ConnectError::Gone)
        ));
    }
}
