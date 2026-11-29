// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! Camellia S4: the mime-app cache from the app library
//! (`documentation/s4_file_associations.md` §4.5). On Linux it comes from
//! `.desktop` files and `mimeapps.list`; here every app is a library entry,
//! its types are the entry's `mime_types` and the user's defaults are the
//! library's `default_apps`. An app's "command" is Open With
//! (`crate::fuchsia::OPEN_WITH`), which `spawn_detached` hands to the files
//! service instead of starting a process.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};

use super::{Mime, MimeApp, MimeAppCache};

/// The key a family declaration (`text/*`) is cached under, for `key`.
pub(super) fn family(key: &Mime) -> Option<Mime> {
    format!("{}/*", key.type_()).parse().ok()
}

impl MimeAppCache {
    pub(super) fn reload_from_library(&mut self) {
        self.apps.clear();
        self.cache.clear();
        self.terminals.clear();
        let library = crate::fuchsia::library();
        for entry in library.visible() {
            let app = Arc::new(MimeApp {
                id: entry.id.clone(),
                path: None,
                name: entry.name.clone(),
                exec: Some(crate::fuchsia::open_with_exec(&entry.id)),
                // P5 (Camellia): the app's own icon (the store's copy, at
                // /app_icons) when it is there; upstream draws a name that
                // starts with '/' as a file. Else the system icon name.
                icon_name: match entry.icon_file_path().filter(|p| p.is_file()) {
                    Some(path) => path.to_string_lossy().into(),
                    None => entry.icon_name().into(),
                },
                icon: std::sync::OnceLock::new(),
                is_default: Arc::new(RwLock::default()),
                // S2's rule: an app that takes no documents is never offered,
                // not even among the other apps. In the library that is an
                // app declaring no types (Files itself) or a WM verb
                // (Settings).
                no_display: Arc::new(AtomicBool::new(
                    entry.mime_types.is_empty() || entry.is_verb(),
                )),
            });
            self.apps.push(app.clone());
            for mime in entry.mime_types.iter().filter_map(|m| m.parse::<Mime>().ok()) {
                let apps = self.cache.entry(mime).or_default();
                if apps.iter().all(|a| a.id != app.id) {
                    apps.push(app.clone());
                }
            }
        }
        // The user's default for a type comes first, and is marked.
        for (mime, id) in &library.default_apps {
            let (Ok(mime), Some(app)) =
                (mime.parse::<Mime>(), self.apps.iter().find(|a| &a.id == id).cloned())
            else {
                continue;
            };
            app.is_default.write().unwrap().insert(mime.essence_str().into());
            let apps = self.cache.entry(mime).or_default();
            apps.retain(|a| a.id != app.id);
            apps.insert(0, app);
        }
        log::info!(
            "S4: {} apps, {} file types from the app library",
            self.apps.len(),
            self.cache.len()
        );
    }
}
