// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P1: the library's defaults are `apps.ron` (the system part) composed with
//! the applications the store has pinned, each described by its own
//! `data/app.ron` (`camellia.apps.PackagedApps`). See
//! //src/camellia/documentation/p1_app_metadata.md.

use std::cell::RefCell;
use std::rc::Rc;

use camellia_apps::metadata::{PackagedApp, compose, to_ron};
use fidl_camellia_apps as fapps;
use fuchsia_component::client::connect_to_protocol;

use crate::State;

/// The library defaults for `packaged`: the system part of `apps.ron`
/// composed with it.
pub fn defaults(system_ron: &str, packaged: &[PackagedApp]) -> String {
    let (system, _) = camellia_apps::parse(system_ron);
    let (library, warnings) = compose(&system, packaged);
    for w in warnings {
        log::warn!("P1: {w}");
    }
    to_ron(&library)
}

fn read(snapshot: fapps::PackagedAppsSnapshot) -> Result<Vec<PackagedApp>, String> {
    let buffer = snapshot.apps.ok_or("no buffer")?;
    let mut bytes = vec![0; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0).map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    ron::from_str(&text).map_err(|e| e.to_string())
}

/// Follows the store's list for as long as it serves it, re-composing the
/// library defaults on each change.
pub async fn follow(state: Rc<RefCell<State>>, system_ron: &'static str) {
    let packaged = match connect_to_protocol::<fapps::PackagedAppsMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("P1: no PackagedApps ({e:#}); the library is apps.ron alone");
            return;
        }
    };
    loop {
        let snapshot = match packaged.watch().await {
            Ok(s) => s,
            Err(e) => {
                // Closed: the route is void (no store), or the store went.
                log::warn!("P1: PackagedApps: {e:?}; keeping the last library");
                return;
            }
        };
        let generation = snapshot.generation.unwrap_or(0);
        let apps = match read(snapshot) {
            Ok(apps) => apps,
            Err(e) => {
                log::warn!("P1: unreadable PackagedApps snapshot {generation}: {e}");
                continue;
            }
        };
        let text = defaults(system_ron, &apps);
        let mut s = state.borrow_mut();
        match s.library.set_defaults(&text) {
            Ok(true) => {
                log::info!("P1: library composed from {} packaged app(s)", apps.len());
                drop(s);
                state.borrow_mut().publish_library();
            }
            Ok(false) => {}
            Err(e) => log::error!("P1: the composed library does not parse: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camellia_apps::metadata::AppMetadata;

    const SYSTEM: &str = include_str!("../data/apps.ron");

    #[test]
    fn the_defaults_list_packaged_apps_under_the_system_order() {
        let edit = PackagedApp {
            package: "camellia_edit".into(),
            url: "fuchsia-pkg://camelliadesktop.org/camellia_edit#meta/camellia_edit.cm".into(),
            icon_file: "org.camelliadesktop.Edit.svg".into(),
            metadata: AppMetadata {
                id: "org.camelliadesktop.Edit".into(),
                name: "Text Editor".into(),
                version: "0.1.0".into(),
                component: "meta/camellia_edit.cm".into(),
                ..Default::default()
            },
        };
        let (lib, _) = camellia_apps::parse(&defaults(SYSTEM, &[edit]));
        let ids: Vec<_> = lib.apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "org.camelliadesktop.Edit",
                "org.camelliadesktop.Store",
                "org.camelliadesktop.SystemMonitor",
                "org.camelliadesktop.Settings"
            ]
        );
        assert_eq!(lib.apps[0].icon_file, "org.camelliadesktop.Edit.svg");
        // And the settings store takes it as its defaults.
        let mut store = crate::store::Store::new(SYSTEM);
        assert_eq!(store.set_defaults(&defaults(SYSTEM, &[])), Ok(true));
    }

    /// The library passes through the settings store untyped: what it serves
    /// must read back as what was composed, map fields included (N3: `names`
    /// written as a struct left the dock and the launcher with no apps).
    #[test]
    fn the_served_library_reads_back_as_composed() {
        let files = PackagedApp {
            package: "camellia_files".into(),
            url: "fuchsia-pkg://camelliadesktop.org/camellia_files#meta/camellia_files.cm".into(),
            icon_file: "org.camelliadesktop.Files.svg".into(),
            metadata: camellia_apps::metadata::parse_metadata(include_str!(
                "../../camellia_files/app.ron"
            ))
            .unwrap(),
        };
        let composed = defaults(SYSTEM, &[files]);
        let mut store = crate::store::Store::new(SYSTEM);
        assert_eq!(store.set_defaults(&composed), Ok(true));
        // With the warnings: the favourites this test does not package.
        let served = camellia_apps::parse(&store.effective());
        assert_eq!(served, camellia_apps::parse(&composed));
        let (served, _) = served;
        assert!(served.apps.iter().all(|a| a.names.contains_key("el")));
    }
}
