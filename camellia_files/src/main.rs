// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! The Files app (S3.1, S3.2, S4): cosmic-files, started the Camellia way.
//! The client runtime serves the view first; then cosmic-files runs as on
//! Linux, from its own Fuchsia entry point (`cosmic_files::fuchsia::run`).
//!
//! The fork speaks no FIDL. This file feeds it the app library (names for
//! Application Data; apps, file types and the user's defaults for Open With)
//! and installs its two outward calls: Open With (`camellia.files.OpenWith`)
//! and a new default (`camellia.settings.AssociationsManager`),
//! documentation/s4_file_associations.md section 4.5. S6a: and the Trash
//! (`camellia.files.Trash`, s6_trash_recents_dnd.md section 4.1). S6d: files
//! dragged onto another app open there (s6d_cross_app_dnd.md section 4.6).

use fidl_camellia_files as ffiles;
use fidl_camellia_settings as fsettings;
use fuchsia_component::client::{connect_to_protocol, connect_to_protocol_sync};
use std::time::Duration;

fn decode(snapshot: fsettings::LibrarySnapshot) -> Result<camellia_apps::Library, String> {
    let buffer = snapshot.library.ok_or("the snapshot carries no document")?;
    let mut bytes = vec![0u8; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0).map_err(|e| format!("reading the library: {e:?}"))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("the library is not UTF-8: {e}"))?;
    let (mut library, warnings) = camellia_apps::parse(&text);
    // N3: the names Files shows, in its language.
    library.localize(&camellia_l10n::process_languages());
    for w in warnings {
        log::warn!("library: {w}");
    }
    Ok(library)
}

/// The library as it is when Files starts, so the first listing already has
/// the app names.
async fn first_library() {
    let library = match connect_to_protocol::<fsettings::LibraryMarker>() {
        Ok(library) => library,
        Err(e) => {
            log::warn!("S3.2: camellia.settings.Library is not routed ({e:?}); app ids shown");
            return;
        }
    };
    match library.watch().await.map_err(|e| format!("{e:?}")).and_then(decode) {
        Ok(library) => cosmic_files::fuchsia::set_library(library),
        Err(e) => log::warn!("S3.2: no app library ({e}); app ids shown"),
    }
}

/// S4: every later library (a new default, an app installed) while Files
/// runs, on the runtime's worker.
fn follow_library() {
    let pump = || async {
        let Ok(library) = connect_to_protocol::<fsettings::LibraryMarker>() else { return };
        loop {
            match library.watch().await {
                Ok(snapshot) => match decode(snapshot) {
                    Ok(library) => cosmic_files::fuchsia::set_library(library),
                    Err(e) => log::warn!("S4: a library snapshot could not be read ({e})"),
                },
                Err(e) => {
                    log::warn!("S4: the settings provider went away ({e:?}); keeping the library");
                    return;
                }
            }
        }
    };
    if let Err(e) = winit_fuchsia_runtime::shell::run_on_worker(pump) {
        log::warn!("S4: cannot follow the library ({e})");
    }
}

/// S4: hand `paths` (relative to the user's `files/`) to `app_id`, through
/// the files service and the app host (S2).
async fn open_with(app_id: String, paths: Vec<String>) {
    let result = match connect_to_protocol::<ffiles::OpenWithMarker>() {
        Ok(open_with) => open_with.open(&paths, &app_id, true).await.map_err(|e| format!("{e:?}")),
        Err(e) => Err(format!("camellia.files.OpenWith is not routed ({e:?})")),
    };
    match result {
        Ok(Ok(())) => log::info!("S4: opened {paths:?} with {app_id}"),
        Ok(Err(e)) => log::warn!("S4: opening {paths:?} with {app_id} failed: {e:?}"),
        Err(e) => log::warn!("S4: opening {paths:?} with {app_id} failed: {e}"),
    }
}

/// S4: the user's default app for `mime`; the library comes back with it.
async fn set_default(mime: String, app_id: String) {
    let result = match connect_to_protocol::<fsettings::AssociationsManagerMarker>() {
        Ok(m) => m.set_default(&mime, &app_id).await.map_err(|e| format!("{e:?}")),
        Err(e) => Err(format!("camellia.settings.AssociationsManager is not routed ({e:?})")),
    };
    match result {
        Ok(Ok(())) => log::info!("S4: {mime} opens with {app_id}"),
        Ok(Err(e)) => log::warn!("S4: default for {mime} refused: {e:?}"),
        Err(e) => log::warn!("S4: default for {mime} not set: {e}"),
    }
}

/// S6a: how long a Trash call may take. Moves and restores are renames;
/// emptying a large Trash is not, so it waits for as long as it takes.
const TRASH_DEADLINE: Duration = Duration::from_secs(30);

/// S6a: `camellia.files.Trash`, for the fork's operations (blocking tasks,
/// never the UI thread). One connection per call: they are rare, and a
/// connection never outlives a failure.
struct Trash;

fn trash_proxy() -> Result<ffiles::TrashSynchronousProxy, String> {
    connect_to_protocol_sync::<ffiles::TrashMarker>()
        .map_err(|e| format!("camellia.files.Trash is not routed ({e:?})"))
}

fn deadline() -> zx::MonotonicInstant {
    zx::MonotonicInstant::after(TRASH_DEADLINE.into())
}

fn describe(e: ffiles::TrashError) -> String {
    match e {
        ffiles::TrashError::NotFound => "not found".into(),
        ffiles::TrashError::InvalidPath => "cannot be moved to the Trash".into(),
        ffiles::TrashError::Collision => "something with that name is already there".into(),
        ffiles::TrashError::Io => "the disk refused".into(),
        other => format!("{other:?}"),
    }
}

fn outcomes(results: Vec<ffiles::TrashResult>) -> Vec<Result<String, String>> {
    results
        .into_iter()
        .map(|r| match r {
            ffiles::TrashResult::Id(id) => Ok(id),
            ffiles::TrashResult::Error(e) => Err(describe(e)),
            other => Err(format!("{other:?}")),
        })
        .collect()
}

impl cosmic_files::trash_fuchsia::Backend for Trash {
    fn trash(&self, paths: Vec<String>) -> Result<Vec<Result<String, String>>, String> {
        let results = trash_proxy()?.r#move(&paths, deadline()).map_err(|e| format!("{e:?}"))?;
        Ok(outcomes(results))
    }

    fn list(&self) -> Result<Vec<cosmic_files::trash_fuchsia::Record>, String> {
        let (client, server) = fidl::endpoints::create_endpoints::<ffiles::TrashIteratorMarker>();
        trash_proxy()?.list(server).map_err(|e| format!("{e:?}"))?;
        let iterator = ffiles::TrashIteratorSynchronousProxy::new(client.into_channel());
        let mut records = Vec::new();
        loop {
            let page = iterator.get_next(deadline()).map_err(|e| format!("{e:?}"))?;
            if page.is_empty() {
                return Ok(records);
            }
            records.extend(page.into_iter().filter_map(|e| {
                Some(cosmic_files::trash_fuchsia::Record {
                    id: e.id?,
                    name: e.name?,
                    original: e.original?,
                    deleted_at: e.deleted_at.unwrap_or(0),
                    is_dir: e.kind == Some(ffiles::TrashItemKind::Directory),
                    size: e.size.unwrap_or(0),
                })
            }));
        }
    }

    fn restore(&self, ids: Vec<String>) -> Result<Vec<Result<(), String>>, String> {
        let results = trash_proxy()?.restore(&ids, deadline()).map_err(|e| format!("{e:?}"))?;
        Ok(outcomes(results).into_iter().map(|r| r.map(|_| ())).collect())
    }

    fn delete(&self, ids: Vec<String>) -> Result<Vec<Result<(), String>>, String> {
        let results = trash_proxy()?.delete(&ids, deadline()).map_err(|e| format!("{e:?}"))?;
        Ok(outcomes(results).into_iter().map(|r| r.map(|_| ())).collect())
    }

    fn empty(&self) -> Result<(), String> {
        trash_proxy()?.empty(zx::MonotonicInstant::INFINITE).map_err(|e| format!("{e:?}"))
    }
}

/// S6a: the Trash's count, for the sidebar's icon and an open Trash tab.
fn follow_trash() {
    let pump = || async {
        let trash = match connect_to_protocol::<ffiles::TrashMarker>() {
            Ok(trash) => trash,
            Err(e) => return log::warn!("S6a: camellia.files.Trash is not routed ({e:?})"),
        };
        loop {
            match trash.watch_count().await {
                Ok(count) => cosmic_files::trash_fuchsia::set_count(count),
                Err(e) => return log::warn!("S6a: the Trash's count went away ({e:?})"),
            }
        }
    };
    if let Err(e) = winit_fuchsia_runtime::shell::run_on_worker(pump) {
        log::warn!("S6a: cannot follow the Trash ({e})");
    }
}

fn on_worker<Fut: std::future::Future<Output = ()> + 'static>(
    what: &str,
    job: impl FnOnce() -> Fut + Send + 'static,
) {
    if let Err(e) = winit_fuchsia_runtime::shell::run_on_worker(job) {
        log::warn!("S4: {what}: {e}");
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_files"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("camellia_files starting");
    first_library().await;
    cosmic_files::fuchsia::set_hooks(cosmic_files::fuchsia::Hooks {
        open_with: Box::new(|app_id, paths| {
            on_worker("Open With", move || open_with(app_id, paths));
        }),
        set_default: Box::new(|mime, app_id| {
            on_worker("set a default", move || set_default(mime, app_id));
        }),
        new_window: Box::new(winit_fuchsia_runtime::shell::new_window),
    });
    cosmic_files::trash_fuchsia::set_backend(Box::new(Trash));
    // S6d: files dragged onto another app open there (Open With, as the
    // menu); the library says which apps would, for the drag's icon.
    winit_fuchsia_runtime::dnd::set_file_drops(
        |app_id, paths| {
            let relative: Vec<String> = paths
                .iter()
                .filter_map(|p| p.strip_prefix("/files/").map(str::to_string))
                .collect();
            log::info!("S6d: {} file(s) dropped on {app_id}", relative.len());
            on_worker("Open With (a drop)", move || open_with(app_id, relative));
        },
        |paths| cosmic_files::fuchsia::apps_opening(paths),
    );
    winit_fuchsia_runtime::bootstrap().await?;
    follow_library();
    follow_trash();

    // winit must run on the main thread, and cosmic::app::run blocks it.
    cosmic_files::fuchsia::run().map_err(|e| anyhow::anyhow!("cosmic-files: {e}"))
}
