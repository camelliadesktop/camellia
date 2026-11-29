// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_shell_probe` — the on-device exercise for the privileged half of
//! `camellia.window` (ROADMAP E0 §6.6 QA).
//!
//! It stands in for the shell components that do not exist yet (E2 panel, E3
//! dock, F6 applets): it connects to `WindowManager`, watches windows and
//! workspaces, logs every snapshot, and — once, a few seconds in — calls
//! `Activate` on the bottom-most window so the raise is visible on screen.
//!
//! It is deliberately **not** eager: nothing starts it during normal
//! operation. Run it by hand with
//!
//! ```
//! ffx component start core/session-manager/session:session/camellia_shell_probe
//! ffx log --filter camellia_shell_probe
//! ```
//!
//! Its real value is that it is the only thing that exercises hanging-get
//! park/unpark against a *live* window manager rather than a unit test, and
//! that it proves the shell-only routing works from the privileged side (the
//! negative half — `#elements` cannot reach `WindowManager` — is an
//! `ffx component capability` check, not code).

use anyhow::Error;
use fidl_camellia_window as fwin;
use fuchsia_component::client::connect_to_protocol;
use log::info;

/// How long to wait before the one-shot `Activate`, so the operator has time
/// to see the starting stacking order.
const ACTIVATE_AFTER_SNAPSHOTS: usize = 2;

async fn watch_windows() -> Result<(), Error> {
    let wm = connect_to_protocol::<fwin::WindowManagerMarker>()?;
    let mut seen = 0usize;
    let mut activated = false;
    loop {
        let windows = wm.watch_windows().await?;
        seen += 1;
        info!("WatchWindows #{seen}: {} window(s)", windows.len());
        for w in &windows {
            info!(
                "  id={:?} title={:?} app_id={:?} state={:?} workspace={:?} focused={:?} \
                 decorations={:?} attention={:?}",
                w.id,
                w.title,
                w.app_id,
                w.state,
                w.workspace,
                w.focused,
                w.decorations,
                w.attention
            );
        }
        // Once, activate the bottom-most window: with two windows open this
        // visibly raises the one behind, which is what a dock click does.
        if !activated && seen >= ACTIVATE_AFTER_SNAPSHOTS {
            if let Some(id) = windows.first().and_then(|w| w.id) {
                info!("Activate({id}) — raising the bottom-most window");
                wm.activate(id).await?;
                activated = true;
            }
        }
    }
}

async fn watch_workspaces() -> Result<(), Error> {
    // A second connection on purpose: two shell clients watching independently
    // is the E2 + E3 shape, and each keeps its own hanging-get position.
    let wm = connect_to_protocol::<fwin::WindowManagerMarker>()?;
    loop {
        let info = wm.watch_workspaces().await?;
        info!(
            "WatchWorkspaces: count={:?} active={:?} occupancy={:?}",
            info.count, info.active, info.occupancy
        );
    }
}

#[fuchsia::main(logging = true)]
async fn main() -> Result<(), Error> {
    info!("camellia_shell_probe starting (E0 WindowManager QA)");
    let (windows, workspaces) = futures::join!(watch_windows(), watch_workspaces());
    windows?;
    workspaces?;
    Ok(())
}
