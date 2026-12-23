// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P5: the Store's calls to the store daemon (`camellia.apps.Catalog`,
//! `StoreInstaller`, P6b: never the URL-taking `Installer`) and the app host
//! (`Launcher`). FIDL lives on the runtime's
//! worker thread (`winit_fuchsia_runtime::shell::run_on_worker`); each call's
//! answer comes back as an application message, as in the Settings app.

use camellia_apps::catalog::CatalogApp;
use camellia_l10n::fl;
use fidl_camellia_apps as fapps;
use fidl_camellia_files as ffiles;
use fuchsia_component::client::connect_to_protocol;

/// The catalogue against this account, and the system update it names.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub entries: Vec<fapps::CatalogEntry>,
    pub installed: Vec<fapps::InstalledPackage>,
    pub system_update: String,
}

/// Run `f` on the worker and deliver its answer as the message `map` makes
/// (P7c: through the runtime's one helper).
fn call<T, M, F, Fut>(
    f: F,
    map: impl Fn(Result<T, String>) -> M + Send + 'static,
) -> cosmic::app::Task<M>
where
    T: Send + 'static,
    M: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, String>> + 'static,
{
    cosmic::app::Task::perform(winit_fuchsia_runtime::shell::call_on_worker(f), move |r| {
        cosmic::Action::App(map(r))
    })
}

fn catalog() -> Result<fapps::CatalogProxy, String> {
    connect_to_protocol::<fapps::CatalogMarker>().map_err(failed)
}

fn installer() -> Result<fapps::StoreInstallerProxy, String> {
    connect_to_protocol::<fapps::StoreInstallerMarker>().map_err(failed)
}

/// P6b: the largest icon the Store draws (the catalogue tool and the store
/// refuse larger ones too).
const MAX_ICON: u64 = 64 * 1024;
/// Upper bound for an app's RON listing VMO.
const MAX_LISTING: u64 = 1024 * 1024;

fn read(buffer: fidl_fuchsia_mem::Buffer, max_bytes: u64) -> Result<Vec<u8>, String> {
    if buffer.size > max_bytes {
        return Err(failed(format!(
            "payload of {} bytes exceeds {max_bytes} byte limit",
            buffer.size
        )));
    }
    let len = usize::try_from(buffer.size).map_err(failed)?;
    let mut bytes = vec![0; len];
    buffer.vmo.read(&mut bytes, 0).map_err(failed)?;
    Ok(bytes)
}

/// A failure that is not the user's to fix: the log has the detail.
fn failed(e: impl std::fmt::Display) -> String {
    log::warn!("P5: the Store's call failed: {e}");
    fl!("store-failed")
}

fn catalog_error(e: fapps::CatalogError) -> String {
    match e {
        fapps::CatalogError::Unavailable => fl!("store-unreachable"),
        fapps::CatalogError::Invalid => fl!("store-unverified"),
        fapps::CatalogError::NoneYet => fl!("store-not-yet"),
        fapps::CatalogError::NotListed => fl!("no-longer-offered"),
        other => failed(format!("{other:?}")),
    }
}

/// What an install or uninstall error means to the user.
pub fn install_error(e: fapps::InstallError, name: &str) -> String {
    let app = name.to_string();
    match e {
        fapps::InstallError::FetchFailed => fl!("download-failed", app = app),
        fapps::InstallError::NotLoggedIn => fl!("log-in-first"),
        fapps::InstallError::AppBusy => fl!("app-busy", app = app),
        fapps::InstallError::IdTaken => fl!("app-conflict", app = app),
        fapps::InstallError::NotListed => fl!("app-not-offered", app = app),
        fapps::InstallError::CleanupFailed => fl!("app-cleanup-failed", app = app),
        fapps::InstallError::NotInstalled => fl!("app-not-installed", app = app),
        fapps::InstallError::NoSpace => fl!("no-space", app = app),
        other => {
            log::warn!("P5: {name}: {other:?}");
            fl!("app-failed", app = app)
        }
    }
}

/// Refresh the catalogue (if the network allows), then read it and the
/// account's view. A failed refresh still answers with the last good list,
/// and says why.
pub fn load<M: Send + 'static>(
    refresh: bool,
    map: impl Fn(Result<(Snapshot, Option<String>), String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            let catalog = catalog()?;
            let warning = if refresh {
                match catalog.refresh().await.map_err(failed)? {
                    Ok(_) => None,
                    Err(e) => Some(catalog_error(e)),
                }
            } else {
                None
            };
            let (entries, system_update) =
                catalog.list().await.map_err(failed)?.map_err(catalog_error)?;
            let installed = installer()?.list().await.map_err(failed)?;
            Ok((Snapshot { entries, installed, system_update }, warning))
        },
        map,
    )
}

/// An app's icon from the catalogue (SVG bytes).
pub fn icon<M: Send + 'static>(
    package: String,
    map: impl Fn(Result<Vec<u8>, String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            let buffer =
                catalog()?.get_icon(&package).await.map_err(failed)?.map_err(catalog_error)?;
            read(buffer, MAX_ICON)
        },
        map,
    )
}

/// An app's whole listing.
pub fn listing<M: Send + 'static>(
    package: String,
    map: impl Fn(Result<CatalogApp, String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            let buffer =
                catalog()?.get_listing(&package).await.map_err(failed)?.map_err(catalog_error)?;
            let text = String::from_utf8(read(buffer, MAX_LISTING)?).map_err(failed)?;
            ron::from_str(&text).map_err(failed)
        },
        map,
    )
}

/// Install (or update) the catalogue's version of `package`.
pub fn install<M: Send + 'static>(
    package: String,
    name: String,
    map: impl Fn(Result<(), String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            installer()?
                .install_from_catalog(&package)
                .await
                .map_err(failed)?
                .map_err(|e| install_error(e, &name))
        },
        map,
    )
}

/// Uninstall `package`, keeping or deleting its documents.
pub fn uninstall<M: Send + 'static>(
    package: String,
    name: String,
    keep: bool,
    map: impl Fn(Result<(), String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            let documents =
                if keep { ffiles::AppDocuments::Keep } else { ffiles::AppDocuments::Delete };
            installer()?
                .uninstall(&package, documents)
                .await
                .map_err(failed)?
                .map_err(|e| install_error(e, &name))
        },
        map,
    )
}

/// Open an installed app, through the app host (it brings a running one
/// forward).
pub fn open<M: Send + 'static>(
    app_id: String,
    map: impl Fn(Result<(), String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            connect_to_protocol::<fapps::LauncherMarker>()
                .map_err(failed)?
                .launch(&app_id)
                .await
                .map_err(failed)?
                .map_err(|e| {
                    log::warn!("P5: cannot open the app: {e:?}");
                    fl!("open-failed")
                })
        },
        map,
    )
}

/// Start the system update the device should take (P0b: staged, then
/// "Restart to update"; P6b: only the catalogue's, when it is newer).
pub fn system_update<M: Send + 'static>(
    map: impl Fn(Result<(), String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    call(
        move || async move {
            installer()?
                .start_system_update()
                .await
                .map_err(failed)?
                .map_err(|e| install_error(e, &fl!("system-update")))
        },
        map,
    )
}
