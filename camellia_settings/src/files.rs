// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Where each settings document lives, and how it is written (G3, U6): the
//! machine's copy in this component's `/data`, the logged-in account's in its
//! `state/system/settings`, bound at [`USER_STATE`] (`account.rs`).

use crate::{State, persist};

/// Where the machine's overrides live. Absent until something is set.
pub(crate) const OVERRIDES_PATH: &str = "/data/config.ron";
pub(crate) const LIBRARY_PATH: &str = "/data/library.ron";
/// Where the theme state lives. Absent until something is chosen.
pub(crate) const THEME_PATH: &str = "/data/theme.ron";

/// U6: the logged-in account's directory (`state/system/settings` on its
/// volume), bound into the namespace at each login and unbound at logout
/// (`account.rs`).
pub(crate) const USER_STATE: &str = "/user_state";

pub(crate) fn file_name(kind: persist::Kind) -> &'static str {
    match kind {
        persist::Kind::Config => "config.ron",
        persist::Kind::Library => "library.ron",
        persist::Kind::Theme => "theme.ron",
    }
}

pub(crate) fn machine_path(kind: persist::Kind) -> &'static str {
    match kind {
        persist::Kind::Config => OVERRIDES_PATH,
        persist::Kind::Library => LIBRARY_PATH,
        persist::Kind::Theme => THEME_PATH,
    }
}

pub(crate) fn user_path(kind: persist::Kind) -> String {
    format!("{USER_STATE}/{}", file_name(kind))
}

/// Write-then-rename, so a crash mid-write leaves the previous file rather
/// than half of the new one.
pub(crate) fn write_atomically(path: &str, text: &str) {
    let tmp = format!("{path}.tmp");
    match std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, path)) {
        // G7: one line per write, so a drag's write count can be read off the log.
        Ok(()) => log::info!("G7: persisted {path}"),
        Err(e) => log::warn!("G3: could not persist {path}: {e}"),
    }
}

impl State {
    /// Write one document now. Called by the write-behind task only.
    pub(crate) fn write_now(&self, doc: persist::Doc) {
        use persist::Kind;
        match doc.scope {
            persist::Scope::Machine => {
                let text = match doc.kind {
                    Kind::Config => self.store.overrides(),
                    Kind::Library => self.library.overrides(),
                    Kind::Theme => self.machine_themes.to_ron(),
                };
                write_atomically(machine_path(doc.kind), &text);
            }
            persist::Scope::User(epoch) => {
                if epoch != self.epoch || self.account.is_none() {
                    log::info!(
                        "U6: dropped a write of {} for an account no longer logged in",
                        file_name(doc.kind)
                    );
                    return;
                }
                let text = match doc.kind {
                    Kind::Config => self.store.user_overrides(),
                    Kind::Library => self.library.user_overrides(),
                    Kind::Theme => match &self.user_themes {
                        Some(t) => t.to_ron(),
                        None => return,
                    },
                };
                write_atomically(&user_path(doc.kind), &text);
            }
        }
    }
}
