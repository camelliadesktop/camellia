// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Who can install, browse, decide permissions, grant and restart: the
//! component graph's answer, held by test (P6b, P7, P7b; P7c: from parsed
//! manifests, `camellia_cml`). Privilege in Camellia is routing, so the
//! routes are the thing to test.

use camellia_cml::Manifest;

fn manifest(text: &str) -> Manifest {
    Manifest::parse(text)
}

fn store() -> Manifest {
    manifest(include_str!("../meta/camellia_store.cml"))
}
fn session() -> Manifest {
    manifest(include_str!("../../session/meta/camellia_session.cml"))
}
fn user_session() -> Manifest {
    manifest(include_str!("../../session/meta/camellia_user_session.cml"))
}
fn wm() -> Manifest {
    manifest(include_str!("../../camellia_wm/meta/camellia_wm.cml"))
}
fn store_app() -> Manifest {
    manifest(include_str!("../../camellia_store_app/meta/camellia_store_app.cml"))
}
fn settings_app() -> Manifest {
    manifest(include_str!("../../camellia_settings_app/meta/camellia_settings_app.cml"))
}
fn app_host() -> Manifest {
    manifest(include_str!("../../camellia_app_host/meta/camellia_app_host.cml"))
}

const INSTALLER: &str = "camellia.apps.Installer";
const STORE_INSTALLER: &str = "camellia.apps.StoreInstaller";
const CATALOG: &str = "camellia.apps.Catalog";
const APPS: &str = "camellia.apps.Apps";
const GRANTS: &str = "camellia.apps.Grants";
const RESTARTER: &str = "camellia.apps.AppRestarter";
const ASSOCIATIONS: &str = "camellia.settings.AssociationsManager";

#[test]
fn the_store_declares_and_exposes_what_it_serves() {
    let s = store();
    for p in [INSTALLER, STORE_INSTALLER, CATALOG, APPS, GRANTS] {
        assert!(s.declares(p) && s.exposes(p), "{p}");
    }
}

/// P7c: one collection per privileged application, each offered exactly
/// what its application uses; there is no shared `#privileged`.
#[test]
fn each_privileged_app_has_its_own_collection_and_protocols() {
    let wm = wm();
    let collections = wm.collections();
    assert!(collections.contains(&"settings".into()) && collections.contains(&"store".into()));
    assert!(!collections.contains(&"privileged".into()));
    assert!(wm.targets_of("#privileged").is_empty());

    let to_store = wm.offered_to("#store");
    let to_settings = wm.offered_to("#settings");
    for p in [CATALOG, STORE_INSTALLER] {
        assert!(to_store.contains(&p.into()), "the Store needs {p}");
    }
    for p in [APPS, RESTARTER, ASSOCIATIONS, STORE_INSTALLER] {
        assert!(to_settings.contains(&p.into()), "Settings needs {p}");
    }
    for p in [
        APPS,
        RESTARTER,
        ASSOCIATIONS,
        "camellia.settings.ConfigManager",
        "camellia.accounts.AccountManager",
    ] {
        assert!(!to_store.contains(&p.into()), "the Store must not be offered {p}");
    }
    assert!(!to_settings.contains(&CATALOG.into()), "Settings does not browse the catalogue");
    for p in [INSTALLER, GRANTS] {
        assert!(wm.targets_of(p).is_empty(), "the WM must not pass on {p}");
    }
}

/// P6b: the Store app holds StoreInstaller, never the URL-taking Installer.
#[test]
fn the_apps_use_only_their_own() {
    let s = store_app();
    assert!(s.use_of(STORE_INSTALLER).is_some() && s.use_of(CATALOG).is_some());
    for p in [INSTALLER, APPS, GRANTS, RESTARTER] {
        assert!(s.use_of(p).is_none(), "the Store app uses {p}");
    }
    let st = settings_app();
    for p in [APPS, RESTARTER, ASSOCIATIONS, STORE_INSTALLER] {
        assert!(st.use_of(p).is_some(), "Settings uses {p}");
    }
    for p in [INSTALLER, GRANTS, CATALOG] {
        assert!(st.use_of(p).is_none(), "Settings uses {p}");
    }
}

/// The session's offers: the operator's Installer to store-ctl alone; Grants
/// to the app host alone; the restart verb to the WM alone.
#[test]
fn the_session_routes_each_protocol_to_its_holders() {
    let s = session();
    assert_eq!(s.targets_of(INSTALLER), ["#camellia_store_ctl"]);
    assert_eq!(s.targets_of(GRANTS), ["#camellia_app_host"]);
    assert_eq!(s.targets_of(RESTARTER), ["#camellia_wm"]);
    assert_eq!(s.targets_of(APPS), ["#camellia_store_ctl", "#camellia_wm"]);
    assert_eq!(s.targets_of(STORE_INSTALLER), ["#camellia_wm"]);
    assert!(app_host().use_of(GRANTS).is_some() && app_host().exposes(RESTARTER));
}

/// P7/P7b: nothing reaches every app that a grant should decide, and no
/// ambient platform authority reaches the user layer at all.
#[test]
fn apps_get_no_ambient_authority() {
    let us = user_session();
    let to_apps = us.offered_to("#elements");
    for p in [
        "fuchsia.posix.socket.Provider",
        "fuchsia.net.name.Lookup",
        "fuchsia.net.interfaces.State",
        "root-ssl-certificates",
        "media_music",
        "media_pictures",
        "media_videos",
        // W3a: only an app built for the GPU, by declaration.
        "fuchsia.vulkan.loader.Loader",
    ] {
        assert!(!to_apps.contains(&p.into()), "{p} is offered to every app");
    }
    assert!(!us.offered_to("#files_app").contains(&"fuchsia.vulkan.loader.Loader".into()));
    // W3a: the user layer still has the loader, as the dynamic offers' source.
    assert!(session().offered_to("#user").contains(&"fuchsia.vulkan.loader.Loader".into()));

    // Folder offers are renamed (`as`): none of the media targets either.
    for o in us.offers() {
        if o.to.iter().any(|t| t == "#elements") {
            assert!(!o.renamed.as_deref().is_some_and(|r| r.starts_with("media_")), "{o:?}");
        }
    }
    let to_user = session().offered_to("#user");
    for p in [
        "fuchsia.paver.Paver",
        "fuchsia.update.installer.Installer",
        "fuchsia.net.stack.Stack",
        "fuchsia.wlan.wlanix.Wlanix",
        "fuchsia.power.battery.BatteryManager",
        "fuchsia.update.CommitStatusProvider",
        "fuchsia.net.routes.StateV4",
        "fuchsia.hardware.bluetooth.Service",
        "dev-bt-hci",
    ] {
        assert!(!to_user.contains(&p.into()), "{p} reaches the user layer");
        assert!(!to_apps.contains(&p.into()), "{p} reaches every app");
    }
    // Grants arrive as dynamic offers, in both app collections (W5: Files is
    // granted the Vulkan loader; a collection that refuses dynamic offers
    // fails the launch).
    assert_eq!(us.collection("elements").unwrap()["allowed_offers"], "static_and_dynamic");
    assert_eq!(us.collection("files_app").unwrap()["allowed_offers"], "static_and_dynamic");
}

/// W5: the cpu+gpu apps outside `#elements` are routed the Vulkan loader
/// statically, each by name -- Settings and the Store in the WM's own
/// collections, the file chooser in the user layer -- and the shell, whose
/// surfaces draw on the CPU, is not.
#[test]
fn the_gpu_apps_outside_elements_have_the_loader_and_the_shell_does_not() {
    let loader = String::from("fuchsia.vulkan.loader.Loader");
    let wm = wm();
    assert!(wm.offered_to("#settings").contains(&loader));
    assert!(wm.offered_to("#store").contains(&loader));
    assert!(!wm.offered_to("#shell").contains(&loader), "shell surfaces draw on the CPU");
    assert!(!wm.offered_to("#greeter").contains(&loader), "the greeter draws on the CPU");
    assert!(session().offered_to("#camellia_wm").contains(&loader));
    assert!(user_session().offered_to("#camellia_file_chooser").contains(&loader));
}
