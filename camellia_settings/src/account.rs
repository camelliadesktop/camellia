// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Following the logged-in account (U6): load its documents into the user
//! layer at login, drop them at logout. The account comes from
//! `camellia_session_client`; its directory is bound at [`USER_STATE`].

use crate::files::{USER_STATE, user_path};
use crate::{State, persist, theme};
use camellia_session_client::{Account, AccountWatch};
use std::cell::RefCell;
use std::rc::Rc;

/// U8: `account/loaded` -- 1 while a logged-in account's layer is in
/// memory, 0 after its logout (the logout audit reads it).
fn record_loaded(loaded: bool) {
    use fuchsia_inspect::Property;
    static LOADED: std::sync::OnceLock<fuchsia_inspect::UintProperty> = std::sync::OnceLock::new();
    LOADED
        .get_or_init(|| {
            let root = fuchsia_inspect::component::inspector().root();
            let node = root.create_child("account");
            let property = node.create_uint("loaded", 0);
            root.record(node);
            property
        })
        .set(u64::from(loaded));
}

impl State {
    /// U6: the account changed (login, logout, another account): drop what
    /// was loaded for the last one and load the new one's, or nothing.
    pub(crate) fn switch_account(&mut self, account: Option<Account>) {
        if account == self.account {
            return;
        }
        self.epoch += 1;
        self.account = account;
        match &self.account {
            None => {
                unbind_user_state();
                let _ = self.store.load_user(None);
                let _ = self.library.load_user(None);
                self.user_themes = None;
                log::info!("U6: logged out; serving the machine's settings");
            }
            Some(a) => {
                bind_user_state();
                let read = |kind: persist::Kind| match std::fs::read_to_string(user_path(kind)) {
                    Ok(text) => Some(text),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                    Err(e) => {
                        log::warn!(
                            "U6: {} is unreadable ({e}); starting from the machine's",
                            user_path(kind)
                        );
                        None
                    }
                };
                let config = read(persist::Kind::Config);
                if let Err(e) = self.store.load_user(Some(config.as_deref().unwrap_or("()"))) {
                    log::warn!("U6: the account's config.ron does not parse ({e:?}); ignored");
                }
                let library = read(persist::Kind::Library);
                if let Err(e) = self.library.load_user(Some(library.as_deref().unwrap_or("()"))) {
                    log::warn!("U6: the account's library.ron does not parse ({e:?}); ignored");
                }
                self.user_themes =
                    Some(match read(persist::Kind::Theme).map(|t| theme::Themes::from_ron(&t)) {
                        Some(Ok(t)) => t,
                        Some(Err(e)) => {
                            log::warn!("U6: the account's theme.ron does not parse ({e}); ignored");
                            self.machine_themes.clone()
                        }
                        None => self.machine_themes.clone(),
                    });
                log::info!(
                    "U6: serving the settings of {} ({}; own config {}, library {})",
                    a.id,
                    if a.admin { "admin" } else { "standard" },
                    config.is_some(),
                    library.is_some(),
                );
            }
        }
        record_loaded(self.account.is_some());
        // G8a: the profile follows the account (§4.2).
        crate::setui::wake(&self.intl_wake);
        self.theme_generation += 1;
        self.publish();
        self.publish_library();
        // G9: before anything is published, so the mode saved at the last
        // logout never shows, nor the new one without its wallpaper's hint.
        // It is not saved here: the next login works it out again.
        if self.account.is_some() {
            self.settle_auto();
        }
        self.refresh_hints();
        self.publish_theme();
        crate::setui::wake(&self.mode_wake);
    }
}

/// Follow the logged-in account. Without `SessionObserver` (a test realm)
/// nobody is ever logged in and everything is the machine's, as before U6.
pub(crate) async fn follow_account(state: Rc<RefCell<State>>) {
    let mut watch = match AccountWatch::connect() {
        Ok(w) => w,
        Err(e) => {
            log::warn!("U6: no SessionObserver ({e:#}); serving the machine's settings only");
            return;
        }
    };
    while let Some(account) = watch.next().await {
        state.borrow_mut().switch_account(account);
    }
    log::info!("U6: SessionObserver closed; serving the machine's settings only");
    state.borrow_mut().switch_account(None);
}

/// Bind the account's directory at [`USER_STATE`].
fn bind_user_state() {
    if let Err(e) = camellia_session_client::bind_user_state(USER_STATE) {
        log::warn!(
            "U6: could not bind {USER_STATE} ({e:#}); the account's settings will not persist"
        );
    }
}

fn unbind_user_state() {
    camellia_session_client::unbind_user_state(USER_STATE);
}
