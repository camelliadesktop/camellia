// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_store` (P0): the owner of the installed-app set.
//!
//! - At boot it hands pkg-cache the pinned version of every installed app
//!   and every preinstalled one (`PackageCache.SetUpgradableUrls`). pkg-cache's
//!   full resolver and GC wait for that call, so this runs eagerly, does
//!   nothing before it, and makes it even when the installed set cannot be
//!   read (§3.2).
//! - It serves the user layer's app collections their `fuchsia-pkg`
//!   resolver, handing each connection to pkg-cache's full resolver, which
//!   honours the pins (§4.5).
//! - It serves `camellia.apps.Installer`: install and update fetch under
//!   the staging name, persist, then pin (§3.3).
//! - P6: it checks for updates by itself on an armed timer, installs the
//!   logged-in account's app updates and starts a newer system release
//!   (documentation/p6_updates.md).
//!
//! See //src/camellia/documentation/p0_software_delivery_spike.md.

camellia_l10n::catalogue!();

mod catalog;
mod installed;
mod packaged;
mod permissions;
mod sizes;
mod space;
mod system_update;
mod updates;

// P7c: the daemon, by responsibility (p7c_review_fixes.md §6).
mod apps_service;
mod catalog_service;
mod check;
mod disk_space;
mod installer;

#[cfg(test)]
mod routing;

use anyhow::{Context, Error};
use fidl_camellia_apps as fapps;
use fidl_fuchsia_io as fio;
use fidl_fuchsia_pkg as fpkg;
use fuchsia_component::client::{connect_channel_to_protocol_at_path, connect_to_protocol};
use fuchsia_component::server::ServiceFs;
use fuchsia_inspect::{NumericProperty, Property};
use futures::channel::mpsc;
use futures::lock::Mutex;
use futures::{FutureExt, StreamExt, TryStreamExt};
use std::cell::{Cell, RefCell};

use crate::installed::{Installed, Rejected};
use crate::packaged::Packaged;
use crate::system_update::Phase;
use camellia_hanging_get::{WatchOutcome, Watchers};

/// The installed set, in the store's own storage.
const INSTALLED_PATH: &str = "/data/installed.ron";
/// Written first, then renamed over `INSTALLED_PATH`.
const INSTALLED_TMP: &str = "/data/installed.ron.tmp";

/// pkg-cache's full resolver as a package resolver, for fetching (§3.3).
const PKG_CACHE_PACKAGE_RESOLVER: &str = "/svc/fuchsia.pkg.PackageResolver-pkg-cache";

/// The app collections' `fuchsia-pkg` resolver, served from the outgoing
/// directory (the store's `camellia_app_resolver` capability).
const RESOLVER: &str = "fuchsia.component.resolution.Resolver";

/// pkg-cache's full resolver: base, then the upgradable pins, then TUF, then
/// the image's cache. Routed from bootstrap by blessed patches (P0 §4.5).
const PKG_CACHE_RESOLVER: &str = "/svc/fuchsia.component.resolution.Resolver-pkg-cache";

/// What became of the boot-time call, for Inspect.
fn outcome(result: Result<Result<(), fpkg::SetUpgradableUrlsError>, fidl::Error>) -> &'static str {
    match result {
        Ok(Ok(())) => {
            log::info!("P0: upgradable set handed to pkg-cache");
            "ok"
        }
        Ok(Err(fpkg::SetUpgradableUrlsError::PartialSet)) => {
            // pkg-cache refused some entries (a base package, a bad URL)
            // and kept the rest; resolution is unblocked either way.
            log::warn!("P0: pkg-cache kept only part of the upgradable set");
            "partial"
        }
        Ok(Err(e)) => {
            log::warn!("P0: pkg-cache refused the upgradable set: {e:?}");
            "refused"
        }
        Err(e) if e.is_closed() => {
            // The route is void: this image does not enable upgradable
            // packages, so nothing is blocked and nothing is pinned.
            log::info!("P0: no PackageCache (upgradable packages are off in this image)");
            "not_offered"
        }
        Err(e) => {
            log::error!("P0: SetUpgradableUrls failed: {e:?}");
            "error"
        }
    }
}

/// The image's cache packages, each pinned at the hash the image carries.
async fn cache_package_index(cache: &fpkg::PackageCacheProxy) -> Result<Vec<String>, Error> {
    let (iterator, server_end) =
        fidl::endpoints::create_proxy::<fpkg::PackageIndexIteratorMarker>();
    cache.cache_package_index(server_end)?;
    let mut urls = Vec::new();
    loop {
        let entries = iterator.next().await?;
        if entries.is_empty() {
            return Ok(urls);
        }
        for entry in entries {
            let hash = fuchsia_url::Hash::from(entry.meta_far_blob_id.merkle_root);
            urls.push(format!("{}?hash={hash}", entry.package_url.url));
        }
    }
}

/// A closed channel: the route is void (upgradable packages are off).
fn is_closed(e: &Error) -> bool {
    e.downcast_ref::<fidl::Error>().is_some_and(fidl::Error::is_closed)
}

enum Incoming {
    Resolver(zx::Channel),
    Installer(fapps::InstallerRequestStream),
    PackagedApps(fapps::PackagedAppsRequestStream),
    Catalog(fapps::CatalogRequestStream),
    StoreInstaller(fapps::StoreInstallerRequestStream),
    Apps(fapps::AppsRequestStream),
    Grants(fapps::GrantsRequestStream),
}

/// The installed set and what changes it. One change at a time (`lock`):
/// each is fetch, persist, pin, and two must not interleave.
struct Store {
    /// N3: the desktop's languages, for the apps' names.
    languages: RefCell<Vec<String>>,
    installed: RefCell<Installed>,
    /// The image's cache packages, pinned at their hashes (from boot).
    image: Vec<String>,
    cache: Option<fpkg::PackageCacheProxy>,
    lock: Mutex<()>,
    installs: fuchsia_inspect::UintProperty,
    uninstalls: fuchsia_inspect::UintProperty,
    install_failures: fuchsia_inspect::UintProperty,
    /// P0b: the system update in progress, if any.
    update_phase: Cell<Phase>,
    update_phase_inspect: fuchsia_inspect::StringProperty,
    update_state_inspect: fuchsia_inspect::StringProperty,
    /// P1: each pinned app's metadata, served as `PackagedApps`.
    packaged: RefCell<Packaged>,
    packaged_watchers: RefCell<Watchers<fapps::PackagedAppsWatchResponder>>,
    packaged_count: fuchsia_inspect::UintProperty,
    /// P3: the logged-in account; installs and uninstalls are its own.
    account: RefCell<Option<String>>,
    /// P2: the last good catalogue.
    catalog: RefCell<Option<camellia_apps::catalog::Catalog>>,
    catalog_apps: fuchsia_inspect::UintProperty,
    catalog_refreshes: fuchsia_inspect::UintProperty,
    catalog_failures: fuchsia_inspect::UintProperty,
    catalog_last_error: fuchsia_inspect::StringProperty,
    /// P7c: the logged-in account's permission decisions, read from its
    /// own volume at login, none while nobody is logged in.
    decisions: RefCell<permissions::Decisions>,
    /// U8's audit: 1 while an account's decisions are held.
    decisions_bound: fuchsia_inspect::UintProperty,
    /// P6: the running release (`fuchsia.buildinfo`), if known.
    running_version: Option<String>,
    /// P6: a login re-arms the update timer.
    logins: mpsc::UnboundedSender<()>,
    /// P6b: system updates started, followed by `system_updates` (an update
    /// runs until the user answers, so not inside a check).
    system_updates_in: mpsc::UnboundedSender<fidl_fuchsia_update_installer::MonitorRequestStream>,
    update_checks: fuchsia_inspect::UintProperty,
    update_last_result: fuchsia_inspect::StringProperty,
    update_next_check_s: fuchsia_inspect::UintProperty,
    apps_updated: fuchsia_inspect::UintProperty,
    app_update_failures: fuchsia_inspect::UintProperty,
    /// M1: the free-space check (`disk_space.rs`).
    disk_space: disk_space::DiskSpace,
}

impl Store {
    /// P3: the pinned versions the logged-in account sees.
    fn visible_urls(&self) -> Vec<String> {
        let installed = self.installed.borrow();
        let pinned = installed::plan(&installed, &self.image).urls;
        installed::visible(&installed, &self.image, &pinned, self.account.borrow().as_deref())
    }

    /// P1: read the metadata of every pinned version not read yet, rebuild
    /// the list, and answer the parked watchers if it changed.
    async fn refresh_packaged(&self) {
        use fuchsia_inspect::Property;
        // P3: what the logged-in account sees, of the pinned versions.
        let visible = self.visible_urls();
        // P7: the image's versions too: what they declare is an image app's
        // default grant.
        let mut wanted = visible.clone();
        wanted.extend(self.image.iter().filter(|u| !visible.contains(u)).cloned());
        let unread = self.packaged.borrow().unread(&wanted);
        for url in unread {
            let metadata = Packaged::read_version(&url).await;
            self.packaged.borrow_mut().record(url, metadata);
        }
        let image = self.image_names();
        let changed = self.packaged.borrow_mut().rebuild(&visible, &image);
        if !changed {
            return;
        }
        let (generation, count) = {
            let p = self.packaged.borrow();
            (p.generation, p.apps.len())
        };
        self.packaged_count.set(count as u64);
        log::info!("P1: {count} packaged app(s), generation {generation}");
        for responder in self.packaged_watchers.borrow_mut().changed(generation) {
            match self.packaged_snapshot() {
                Ok(snapshot) => {
                    let _ = responder.send(snapshot);
                }
                Err(e) => log::warn!("P1: snapshot: {e:#}"),
            }
        }
    }

    fn packaged_snapshot(&self) -> Result<fapps::PackagedAppsSnapshot, Error> {
        let p = self.packaged.borrow();
        let text = p.to_ron();
        let vmo = zx::Vmo::create(text.len() as u64)?;
        vmo.write(text.as_bytes(), 0)?;
        Ok(fapps::PackagedAppsSnapshot {
            generation: Some(p.generation),
            apps: Some(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 }),
            ..Default::default()
        })
    }

    async fn serve_packaged(&self, mut stream: fapps::PackagedAppsRequestStream) {
        let watcher = self.packaged_watchers.borrow_mut().connect();
        while let Ok(Some(fapps::PackagedAppsRequest::Watch { responder })) =
            stream.try_next().await
        {
            let generation = self.packaged.borrow().generation;
            match watcher.borrow_mut().watch(responder, &generation) {
                WatchOutcome::Respond(responder, _) => match self.packaged_snapshot() {
                    Ok(snapshot) => {
                        let _ = responder.send(snapshot);
                    }
                    Err(e) => log::warn!("P1: snapshot: {e:#}"),
                },
                WatchOutcome::Parked => {}
                WatchOutcome::AlreadyPending(_) => {
                    log::warn!("P1: PackagedApps.Watch called while one was pending; closing");
                    return;
                }
            }
        }
    }

    /// P3: the logged-in account, if any.
    fn current_account(&self) -> Option<String> {
        self.account.borrow().clone()
    }

    /// P3: follow the logged-in account; each change republishes the apps it
    /// sees (settings recomposes the library). If `SessionObserver` disconnects,
    /// fail closed (drop the active account and its decisions) and reconnect
    /// with backoff.
    async fn follow_account(&self) {
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let mut watch = match camellia_session_client::AccountWatch::connect() {
                Ok(w) => {
                    connected_once = true;
                    w
                }
                Err(e) if !connected_once => {
                    log::warn!("P3: no SessionObserver ({e:#}); listing the image's apps only");
                    return;
                }
                Err(e) => {
                    log::warn!("P3: SessionObserver reconnect failed ({e:#}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
                    continue;
                }
            };
            while let Some(account) = watch.next().await {
                backoff = std::time::Duration::from_millis(500);
                let id = account.map(|a| a.id);
                log::info!("P3: account {}", id.as_deref().unwrap_or("(nobody)"));
                let login = id.is_some();
                // P7c: the account's own decisions, before anything asks for a
                // grant on its behalf.
                self.load_decisions(id.as_deref());
                *self.account.borrow_mut() = id;
                self.reset_disk_space().await;
                self.refresh_packaged().await;
                if login {
                    let _ = self.logins.unbounded_send(());
                }
            }
            // Fail closed on disconnect so the previous account's decisions
            // and app list do not remain active.
            log::warn!("P3: SessionObserver closed; clearing active account and reconnecting");
            self.load_decisions(None);
            *self.account.borrow_mut() = None;
            self.reset_disk_space().await;
            self.refresh_packaged().await;
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
        }
    }
}

/// P6: the running release: the product version, else the build's.
async fn running_version() -> Option<String> {
    let provider = connect_to_protocol::<fidl_fuchsia_buildinfo::ProviderMarker>().ok()?;
    match provider.get_build_info().await {
        Ok(info) => info.product_version.filter(|v| !v.is_empty()).or(info.version),
        Err(e) => {
            log::info!("P6: no build info ({e}); the system updates only by hand");
            None
        }
    }
}

#[fuchsia::main(logging_tags = ["camellia_store"])]
async fn main() -> Result<(), Error> {
    let inspector = fuchsia_inspect::component::inspector();
    let _inspect = inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
    let root = inspector.root();

    let text = match std::fs::read_to_string(INSTALLED_PATH) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            log::info!("P0: no {INSTALLED_PATH}: nothing installed beyond the image");
            None
        }
        Err(e) => {
            log::error!("P0: cannot read {INSTALLED_PATH}: {e}; using the image's apps only");
            None
        }
    };
    let (installed, parse_error) = installed::parse(text.as_deref());
    if let Some(e) = &parse_error {
        log::error!("P0: {INSTALLED_PATH} is corrupt ({e}); using the image's apps only");
    }
    let start = zx::MonotonicInstant::get();
    let cache = match connect_to_protocol::<fpkg::PackageCacheMarker>() {
        Ok(cache) => Some(cache),
        Err(e) => {
            log::info!("P0: no PackageCache to connect to ({e:#})");
            None
        }
    };
    // The image's preinstalled versions (its cache packages). A failure
    // here leaves them unpinned: they then resolve from the repository,
    // or from the image when it is unreachable, which is still a working
    // desktop, so it is logged and not fatal.
    let image = match &cache {
        Some(cache) => match cache_package_index(cache).await {
            Ok(image) => image,
            Err(e) if is_closed(&e) => Vec::new(),
            Err(e) => {
                log::warn!("P0: cannot read the image's cache packages: {e:#}");
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    let plan = installed::plan(&installed, &image);
    for rejected in &plan.rejected {
        match rejected {
            Rejected::Unused { url } => log::info!("P0: {url} is uninstalled; leaving it out"),
            other => log::warn!("P0: not pinning {other:?}"),
        }
    }
    log::info!(
        "P0: pinning {} package(s), {} of them the image's own",
        plan.urls.len(),
        plan.from_image
    );

    let result = match &cache {
        Some(cache) => {
            let urls: Vec<_> =
                plan.urls.iter().map(|url| fpkg::PackageUrl { url: url.clone() }).collect();
            outcome(cache.set_upgradable_urls(&urls).await)
        }
        None => "not_offered",
    };
    let elapsed_ms = (zx::MonotonicInstant::get() - start).into_millis();

    let boot = root.create_child("boot");
    boot.record_string("set_upgradable_urls", result);
    boot.record_int("set_latency_ms", elapsed_ms);
    boot.record_bool("installed_file_corrupt", parse_error.is_some());
    boot.record_uint("rejected", plan.rejected.len() as u64);
    boot.record_uint("image_packages", image.len() as u64);
    boot.record_uint("pinned_from_image", plan.from_image as u64);
    let pinned = boot.create_child("pinned");
    for (i, url) in plan.urls.iter().enumerate() {
        pinned.record_string(i.to_string(), url.as_str());
    }
    boot.record(pinned);
    root.record(boot);

    let running_version = running_version().await;
    log::info!("P6: running release {}", running_version.as_deref().unwrap_or("(unknown)"));
    let (logins, login_events) = mpsc::unbounded();
    let (system_updates_in, system_updates_started) = mpsc::unbounded();
    let updates_node = root.create_child("updates");
    let account_node = root.create_child("account");
    updates_node.record_string("running_version", running_version.as_deref().unwrap_or(""));
    let store = Store {
        installed: RefCell::new(installed),
        image,
        cache,
        languages: RefCell::default(),
        lock: Mutex::new(()),
        installs: root.create_uint("installs", 0),
        uninstalls: root.create_uint("uninstalls", 0),
        install_failures: root.create_uint("install_failures", 0),
        update_phase: Cell::new(Phase::Idle),
        update_phase_inspect: root.create_string("system_update", Phase::Idle.name()),
        update_state_inspect: root.create_string("system_update_installer_state", ""),
        packaged: RefCell::new(Packaged::default()),
        packaged_watchers: RefCell::new(Watchers::default()),
        packaged_count: root.create_uint("packaged_apps", 0),
        account: RefCell::new(None),
        catalog: RefCell::new(None),
        catalog_apps: root.create_uint("catalog_apps", 0),
        catalog_refreshes: root.create_uint("catalog_refreshes", 0),
        catalog_failures: root.create_uint("catalog_failures", 0),
        catalog_last_error: root.create_string("catalog_last_error", ""),
        decisions: RefCell::new(permissions::Decisions::default()),
        decisions_bound: account_node.create_uint("decisions_bound", 0),
        running_version,
        logins,
        system_updates_in,
        update_checks: updates_node.create_uint("checks", 0),
        update_last_result: updates_node.create_string("last_result", ""),
        update_next_check_s: updates_node.create_uint("next_check_s", 0),
        apps_updated: updates_node.create_uint("apps_updated", 0),
        app_update_failures: updates_node.create_uint("app_update_failures", 0),
        disk_space: disk_space::DiskSpace::new(&root),
    };
    root.record(updates_node);
    root.record(account_node);
    // P2: the last good catalogue, until a refresh replaces it.
    if let Some(c) = catalog::load_saved() {
        log::info!("P2: loaded the saved catalogue ({} app(s))", c.apps.len());
        store.catalog_apps.set(c.apps.len() as u64);
        *store.catalog.borrow_mut() = Some(c);
    }

    // P1: the apps' icons, served read-only as `app_icons`.
    std::fs::create_dir_all(packaged::ICONS_DIR).context("creating the icons folder")?;
    let icons = fuchsia_fs::directory::open_in_namespace(packaged::ICONS_DIR, fio::PERM_READABLE)
        .context("opening the icons folder")?;

    // P1: read the pinned apps' metadata before serving, so `PackagedApps`
    // always answers with a list. The packages are pinned and on disk (no
    // network); the timeout keeps a stuck resolve from holding up the
    // resolver below, and the list is completed by the next refresh.
    {
        use fuchsia_async::TimeoutExt;
        let start = zx::MonotonicInstant::get();
        store
            .refresh_packaged()
            .on_timeout(zx::MonotonicDuration::from_seconds(10), || {
                log::error!("P1: reading the pinned apps' metadata took over 10 s; serving anyway");
            })
            .await;
        root.record_int("packaged_read_ms", (zx::MonotonicInstant::get() - start).into_millis());
        if store.packaged.borrow().generation == 0 {
            store.packaged.borrow_mut().rebuild(&[], &Default::default());
        }
    }

    // P0 §4.5: the app collections resolve `fuchsia-pkg` through the store,
    // which hands each connection to pkg-cache's full resolver unchanged, so
    // a launch runs the pinned version. Served only after the pins are set.
    let mut fs = ServiceFs::new_local();
    fs.dir("svc")
        .add_service_at(RESOLVER, |channel: zx::Channel| Some(Incoming::Resolver(channel)))
        .add_fidl_service(Incoming::Installer)
        .add_fidl_service(Incoming::PackagedApps)
        .add_fidl_service(Incoming::Catalog)
        .add_fidl_service(Incoming::StoreInstaller)
        .add_fidl_service(Incoming::Apps)
        .add_fidl_service(Incoming::Grants);
    fs.add_remote("app_icons", icons);
    fs.take_and_serve_directory_handle()?;
    let forwarded = root.create_uint("resolver_connections", 0);
    let failed = root.create_uint("resolver_forward_failures", 0);
    let serving = fs.for_each_concurrent(None, |incoming| async {
        match incoming {
            Incoming::Resolver(channel) => {
                match connect_channel_to_protocol_at_path(channel, PKG_CACHE_RESOLVER) {
                    Ok(()) => {
                        forwarded.add(1);
                    }
                    Err(e) => {
                        // Without it no app launches: say so every time.
                        log::error!("P0: cannot reach pkg-cache's full resolver: {e:#}");
                        failed.add(1);
                    }
                }
            }
            Incoming::Installer(stream) => {
                if let Err(e) = store.serve(stream).await {
                    log::warn!("P0: Installer connection: {e:#}");
                }
            }
            Incoming::PackagedApps(stream) => store.serve_packaged(stream).await,
            Incoming::Apps(stream) => {
                if let Err(e) = store.serve_apps(stream).await {
                    log::warn!("P7: Permissions connection: {e:#}");
                }
            }
            Incoming::Grants(stream) => {
                if let Err(e) = store.serve_grants(stream).await {
                    log::warn!("P7: Grants connection: {e:#}");
                }
            }
            Incoming::StoreInstaller(stream) => {
                if let Err(e) = store.serve_store(stream).await {
                    log::warn!("P6b: StoreInstaller connection: {e:#}");
                }
            }
            Incoming::Catalog(stream) => {
                if let Err(e) = store.serve_catalog(stream).await {
                    log::warn!("P3: Catalog connection: {e:#}");
                }
            }
        }
    });
    // P2: refresh the catalogue in the background; neither the pins nor the
    // resolver wait for it (it may need the network).
    // P6: the update timer's first check refreshes it again later.
    let _ = futures::join!(
        // N3: the notifications in the desktop's language.
        l10n::CATALOGUE.follow(|languages| *store.languages.borrow_mut() = languages),
        serving,
        store.refresh_catalog(),
        store.follow_account(),
        store.update_timer(login_events),
        store.system_updates(system_updates_started),
    );
    Ok(())
}
