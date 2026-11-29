// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U6: the logged-in account's directory for the window manager
//! (`state/system/wm` on its volume), bound at [`DIR`] at each login and
//! unbound at logout. Opened through `camellia.accounts.UserState` rather
//! than routed as a directory: a routed directory is opened once and cached,
//! and the first logout closes it for good (u6_per_user_state.md §8).

use log::{info, warn};

/// Where the account's files are, while one is logged in.
pub const DIR: &str = "/user_state";

/// Bind the current account's directory at [`DIR`] (`logged_in`), or leave
/// nothing there.
pub fn rebind(logged_in: bool) {
    if !logged_in {
        camellia_session_client::unbind_user_state(DIR);
        record_bound(false);
        info!("U6: logged out; no per-user state");
        return;
    }
    match camellia_session_client::bind_user_state(DIR) {
        Ok(()) => {
            record_bound(true);
            info!("U6: the account's state is at {DIR}")
        }
        Err(e) => {
            record_bound(false);
            warn!("U6: no per-user state ({e:#}); window positions will not persist")
        }
    }
}

/// U8: `user_state/bound` -- 1 while an account's directory is bound at
/// [`DIR`], read by the logout audit.
fn record_bound(bound: bool) {
    use fuchsia_inspect::Property;
    static BOUND: std::sync::OnceLock<fuchsia_inspect::UintProperty> = std::sync::OnceLock::new();
    BOUND
        .get_or_init(|| {
            let root = fuchsia_inspect::component::inspector().root();
            let node = root.create_child("user_state");
            let property = node.create_uint("bound", 0);
            root.record(node);
            property
        })
        .set(u64::from(bound));
}

impl crate::CamelliaWm {
    /// U6: write the window store's pending changes now (joining its
    /// writer), then reopen it on the same directory.
    pub(crate) fn flush_window_store(&mut self) {
        let old = self.window_store.replace(crate::window_store::WindowStore::detached());
        old.close();
        self.window_store.replace(crate::window_store::WindowStore::open());
    }

    /// U6: the account changed. Finish the old account's writes, put the new
    /// one's directory in place (or none), and load its window positions and
    /// keyboard layout.
    pub(crate) fn switch_user_state(&mut self, account: Option<String>) {
        if self.session.user_state_account == Some(account.clone()) {
            return;
        }
        self.session.user_state_account = Some(account.clone());
        let old = self.window_store.replace(crate::window_store::WindowStore::detached());
        old.close();
        crate::user_state::rebind(account.is_some());
        self.window_store.replace(crate::window_store::WindowStore::open());
        // The account's last layout, or the configuration's first.
        let persisted = Self::load_persisted_layout();
        self.kbd.layouts = match &persisted {
            Some(active) => {
                crate::render::keyboard_layout::Selection::new(
                    std::slice::from_ref(active),
                    Some(active),
                )
                .0
            }
            None => crate::render::keyboard_layout::Selection::new(&[], None).0,
        };
        let _ = self.kbd.layouts.reconfigure(&self.config.input.layouts);
        self.kbd.compose.clear();
        self.publish_layout();
        info!("U6: per-user state switched; keyboard layout {}", self.kbd.layouts.active().name);
    }
}
