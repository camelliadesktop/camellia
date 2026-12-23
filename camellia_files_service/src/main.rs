// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_files_service` (S1, S2): holds the user root and exposes it as
//! the `user_root` directory, from which `camellia_session` routes each app's
//! two folders and the read-only media folders; and serves the privileged
//! `camellia.files.OpenWith`, which gives one file to one app as a document.
//! S3.2a: serves the backing directories of the apps' storage, so an app's
//! folders on disk are named by its app id (`app_folders.rs`). See
//! //src/camellia/documentation/s1_files_service.md, s2_open_with.md,
//! s3_file_chooser.md §4.10 and s0_files_design.md. S6a: serves the
//! privileged `camellia.files.Trash` and a read-only view of the items
//! (`trash.rs`, s6_trash_recents_dnd.md §4.1).
//!
//! The user root is the logged-in user's volume (U4: the accounts daemon
//! offers it to the user layer at login). The layout is ensured before the
//! directory is served, so a route that starts this component never sees it
//! half-made.

mod app_folders;
mod app_storage;
mod document;
mod layout;
mod trash;

use anyhow::{Context, Error};
use camellia_hanging_get::{WatchOutcome, Watchers};
use fidl::endpoints::create_endpoints;
use fidl_camellia_apps as fapps;
use fidl_camellia_files as ffiles;
use fidl_fuchsia_io as fio;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::{ServiceFs, ServiceObjLocal};
use futures::{StreamExt, TryStreamExt};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use vfs::execution_scope::ExecutionScope;

use crate::app_folders::AppFolders;
use crate::document::DocumentDir;

/// U4: the logged-in user's volume root, routed in from the accounts daemon.
const USER_ROOT: &str = "/user_root";

enum Incoming {
    OpenWith(ffiles::OpenWithRequestStream),
    Trash(ffiles::TrashRequestStream),
    AppStorage(ffiles::AppStorageRequestStream),
}

/// P3: `camellia.files.AppStorage`: an uninstalled app's folders.
async fn serve_app_storage(mut stream: ffiles::AppStorageRequestStream) -> Result<(), Error> {
    use futures::TryStreamExt as _;
    while let Some(request) = stream.try_next().await? {
        match request {
            ffiles::AppStorageRequest::Remove { app_id, name, documents, responder } => {
                let keep = match documents {
                    ffiles::AppDocuments::Keep => true,
                    ffiles::AppDocuments::Delete => false,
                    other => {
                        log::warn!("P3b: unknown AppDocuments {other:?}; refusing");
                        responder.send(Err(ffiles::AppStorageError::Invalid))?;
                        continue;
                    }
                };
                let app_id_bg = app_id.clone();
                let name_bg = name.clone();
                let result = fuchsia_async::unblock(move || {
                    app_storage::remove(Path::new(USER_ROOT), &app_id_bg, &name_bg, keep)
                })
                .await;
                match &result {
                    Ok(Some(kept)) => log::info!(
                        "P3: removed {app_id}'s folders; its documents are in {}",
                        kept.display()
                    ),
                    Ok(None) => log::info!("P3: removed {app_id}'s folders"),
                    Err(e) => log::warn!("P3: removing {app_id}'s folders: {e:?}"),
                }
                responder.send(result.map(|_| ()).map_err(|e| match e {
                    app_storage::RemoveError::Invalid => ffiles::AppStorageError::Invalid,
                    app_storage::RemoveError::Io(_) => ffiles::AppStorageError::Io,
                }))?;
            }
            ffiles::AppStorageRequest::Usage { app_id, responder } => {
                let app_id_bg = app_id.clone();
                let result = fuchsia_async::unblock(move || {
                    app_storage::usage(Path::new(USER_ROOT), &app_id_bg)
                })
                .await;
                if let Err(e) = &result {
                    log::warn!("M1: measuring {app_id}'s folders: {e:?}");
                }
                // `AppStorageUsage`, as the bindings flatten it: (data,
                // documents).
                responder.send(result.map_err(|e| match e {
                    app_storage::RemoveError::Invalid => ffiles::AppStorageError::Invalid,
                    app_storage::RemoveError::Io(_) => ffiles::AppStorageError::Io,
                }))?;
            }
            ffiles::AppStorageRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("P3: unknown AppStorage method {ordinal}");
            }
        }
    }
    Ok(())
}

/// What `OpenWith` needs: the scope documents are served on, and the next
/// staging directory number.
struct Documents {
    scope: ExecutionScope,
    next: Cell<u64>,
}

impl Documents {
    /// One document for `path` (relative to `files/`).
    fn make(&self, path: &str, writable: bool) -> Result<ffiles::Document, ffiles::OpenWithError> {
        let (parent, name) =
            document::split(path).map_err(|_| ffiles::OpenWithError::InvalidPath)?;
        let files = Path::new(USER_ROOT).join(layout::FILES);
        if !files.join(path).is_file() {
            log::info!("S2: OpenWith: no file at files/{path}");
            return Err(ffiles::OpenWithError::NotFound);
        }
        let rw = fio::PERM_READABLE | fio::PERM_WRITABLE;
        let parent_dir = files.join(parent);
        let parent = fuchsia_fs::directory::open_in_namespace(&parent_dir.to_string_lossy(), rw)
            .map_err(|e| {
                log::warn!("S2: opening the directory of files/{path}: {e:?}");
                ffiles::OpenWithError::NotFound
            })?;
        let k = self.next.get();
        self.next.set(k + 1);
        let staging_dir = Path::new(USER_ROOT).join(layout::STAGING).join(k.to_string());
        std::fs::create_dir_all(&staging_dir).map_err(|e| {
            log::warn!("S2: making {}: {e}", staging_dir.display());
            ffiles::OpenWithError::LaunchFailed
        })?;
        let staging = fuchsia_fs::directory::open_in_namespace(&staging_dir.to_string_lossy(), rw)
            .map_err(|e| {
                log::warn!("S2: opening {}: {e:?}", staging_dir.display());
                ffiles::OpenWithError::LaunchFailed
            })?;
        let (client, server) = create_endpoints::<fio::DirectoryMarker>();
        DocumentDir::new_with_staging_path(
            name.to_string(),
            parent,
            staging,
            writable,
            staging_dir,
        )
        .serve(self.scope.clone(), server);
        log::debug!("S2: document {k} for files/{path} (writable: {writable})");
        Ok(ffiles::Document {
            name: Some(name.to_string()),
            directory: Some(client),
            writable: Some(writable),
            ..Default::default()
        })
    }

    async fn open_with(
        &self,
        paths: Vec<String>,
        app_id: &str,
        writable: bool,
    ) -> Result<(), ffiles::OpenWithError> {
        let documents =
            paths.iter().map(|p| self.make(p, writable)).collect::<Result<Vec<_>, _>>()?;
        let launcher = connect_to_protocol::<fapps::LauncherMarker>().map_err(|e| {
            log::warn!("S2: no camellia.apps.Launcher ({e:?})");
            ffiles::OpenWithError::LaunchFailed
        })?;
        match launcher.open(app_id, documents).await {
            Ok(Ok(())) => {
                log::info!("S2: opened {} file(s) with {app_id}", paths.len());
                Ok(())
            }
            Ok(Err(fapps::OpenError::NoHandler)) => Err(ffiles::OpenWithError::NoHandler),
            other => {
                log::warn!("S2: opening with {app_id}: {other:?}");
                Err(ffiles::OpenWithError::LaunchFailed)
            }
        }
    }
}

async fn serve_open_with(
    documents: Rc<Documents>,
    mut stream: ffiles::OpenWithRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            ffiles::OpenWithRequest::Open { paths, app_id, writable, responder } => {
                let result = documents.open_with(paths, &app_id, writable).await;
                let _ = responder.send(result);
            }
            ffiles::OpenWithRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("S2: unknown camellia.files.OpenWith method {ordinal}");
            }
        }
    }
    Ok(())
}

/// S6a: the Trash and who watches its count. The file-system work runs off
/// the protocol loop (`fasync::unblock`): emptying a large Trash takes a
/// while.
struct TrashService {
    trash: Arc<Mutex<trash::Trash>>,
    watchers: RefCell<Watchers<ffiles::TrashWatchCountResponder>>,
}

/// One page of `List` stays well under a channel message's 64 KiB.
const PAGE_BYTES: usize = 32 * 1024;

fn trash_error(e: trash::Error) -> ffiles::TrashError {
    match e {
        trash::Error::NotFound => ffiles::TrashError::NotFound,
        trash::Error::InvalidPath => ffiles::TrashError::InvalidPath,
        trash::Error::Collision => ffiles::TrashError::Collision,
        trash::Error::Io => ffiles::TrashError::Io,
    }
}

fn trash_result(r: Result<String, trash::Error>) -> ffiles::TrashResult {
    match r {
        Ok(id) => ffiles::TrashResult::Id(id),
        Err(e) => ffiles::TrashResult::Error(trash_error(e)),
    }
}

fn entry(e: trash::Entry) -> ffiles::TrashEntry {
    ffiles::TrashEntry {
        id: Some(e.id),
        name: Some(e.name),
        original: Some(e.original),
        deleted_at: Some(e.deleted_at),
        kind: Some(if e.is_dir {
            ffiles::TrashItemKind::Directory
        } else {
            ffiles::TrashItemKind::File
        }),
        size: Some(e.size),
        ..Default::default()
    }
}

impl TrashService {
    /// Runs `f` on the Trash, off the loop, then wakes the count's watchers.
    async fn with<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut trash::Trash) -> T + Send + 'static,
    ) -> T {
        let trash = self.trash.clone();
        let (out, count) = fuchsia_async::unblock(move || {
            let mut t = trash.lock().unwrap();
            let out = f(&mut t);
            (out, t.count())
        })
        .await;
        for responder in self.watchers.borrow_mut().changed(count) {
            let _ = responder.send(count);
        }
        out
    }

    async fn count(&self) -> u64 {
        let trash = self.trash.clone();
        fuchsia_async::unblock(move || trash.lock().unwrap().count()).await
    }
}

async fn serve_trash_list(
    entries: Vec<trash::Entry>,
    iterator: fidl::endpoints::ServerEnd<ffiles::TrashIteratorMarker>,
) -> Result<(), Error> {
    let mut stream = iterator.into_stream();
    let mut entries = entries.into_iter().peekable();
    while let Some(request) = stream.try_next().await? {
        match request {
            ffiles::TrashIteratorRequest::GetNext { responder } => {
                let mut page = Vec::new();
                let mut bytes = 0;
                while let Some(e) = entries.peek() {
                    let size = 128 + e.id.len() + e.name.len() + e.original.len();
                    if !page.is_empty() && bytes + size > PAGE_BYTES {
                        break;
                    }
                    bytes += size;
                    page.push(entry(entries.next().unwrap()));
                }
                responder.send(&page)?;
            }
            ffiles::TrashIteratorRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("S6a: unknown camellia.files.TrashIterator method {ordinal}");
            }
        }
    }
    Ok(())
}

async fn serve_trash(
    service: Rc<TrashService>,
    mut stream: ffiles::TrashRequestStream,
) -> Result<(), Error> {
    // The watcher (and anything parked in it) ends with the connection.
    let watcher = service.watchers.borrow_mut().connect();
    while let Some(request) = stream.try_next().await? {
        match request {
            ffiles::TrashRequest::Move { paths, responder } => {
                let n = paths.len();
                let results = service
                    .with(move |t| paths.iter().map(|p| t.trash(p)).collect::<Vec<_>>())
                    .await;
                let failed = results.iter().filter(|r| r.is_err()).count();
                log::info!("S6a: {} item(s) to the Trash, {failed} refused", n - failed);
                responder.send(&results.into_iter().map(trash_result).collect::<Vec<_>>())?;
            }
            ffiles::TrashRequest::List { iterator, .. } => match service.with(|t| t.list()).await {
                Ok(entries) => {
                    fuchsia_async::Scope::current().spawn_local(async move {
                        if let Err(e) = serve_trash_list(entries, iterator).await {
                            log::debug!("S6a: a Trash listing ended: {e:?}");
                        }
                    });
                }
                Err(e) => log::warn!("S6a: listing the Trash: {e:?}"),
            },
            ffiles::TrashRequest::Restore { ids, responder } => {
                let results = service
                    .with(move |t| {
                        ids.iter().map(|id| t.restore(id).map(|()| id.clone())).collect::<Vec<_>>()
                    })
                    .await;
                responder.send(&results.into_iter().map(trash_result).collect::<Vec<_>>())?;
            }
            ffiles::TrashRequest::Delete { ids, responder } => {
                let results = service
                    .with(move |t| {
                        ids.iter().map(|id| t.delete(id).map(|()| id.clone())).collect::<Vec<_>>()
                    })
                    .await;
                responder.send(&results.into_iter().map(trash_result).collect::<Vec<_>>())?;
            }
            ffiles::TrashRequest::Empty { responder } => {
                if let Err(e) = service.with(|t| t.empty()).await {
                    log::warn!("S6a: emptying the Trash: {e:?}");
                }
                responder.send()?;
            }
            ffiles::TrashRequest::WatchCount { responder } => {
                let count = service.count().await;
                match watcher.borrow_mut().watch(responder, &count) {
                    WatchOutcome::Respond(r, c) => r.send(c)?,
                    WatchOutcome::Parked => {}
                    WatchOutcome::AlreadyPending(_) => {
                        log::warn!("S6a: Trash.WatchCount called while one was pending; closing");
                        return Ok(());
                    }
                }
            }
            ffiles::TrashRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("S6a: unknown camellia.files.Trash method {ordinal}");
            }
        }
    }
    Ok(())
}

#[fuchsia::main(logging_tags = ["camellia_files_service"])]
async fn main() -> Result<(), Error> {
    let root = Path::new(USER_ROOT);
    let created = layout::ensure(root).with_context(|| format!("laying out {USER_ROOT}"))?;
    if created.is_empty() {
        log::info!("S1: user root ready");
    } else {
        log::info!("S1: user root ready; created {}", created.join(", "));
    }
    let moved = layout::migrate_app_folders(root).context("moving app folders")?;
    if !moved.is_empty() {
        log::info!("S3.2a: app folders moved to their app ids: {}", moved.join(", "));
    }
    layout::sweep_staging(root).context("emptying state/staging")?;
    let mut trash = trash::Trash::open(root).context("opening the Trash")?;
    match trash.sweep() {
        Ok((0, 0)) => {}
        Ok((dropped, recovered)) => log::warn!(
            "S6a: Trash swept: {dropped} record(s) without an item, {recovered} item(s) recovered"
        ),
        Err(e) => log::warn!("S6a: sweeping the Trash: {e}"),
    }
    let trash_service = Rc::new(TrashService {
        trash: Arc::new(Mutex::new(trash)),
        watchers: RefCell::new(Watchers::default()),
    });

    let dir = fuchsia_fs::directory::open_in_namespace(
        USER_ROOT,
        fio::PERM_READABLE | fio::PERM_WRITABLE,
    )
    .context("opening the user root")?;
    let documents = Rc::new(Documents { scope: ExecutionScope::new(), next: Cell::new(0) });
    let mut fs: ServiceFs<ServiceObjLocal<'_, Incoming>> = ServiceFs::new_local();
    fs.add_remote("user_root", dir);
    // S3.2a: the backing directories of the apps' storage, so an app's folder
    // on disk is named by its app id.
    fs.add_entry_at("app_data", AppFolders::new(root.join(layout::APPS), "app_data"));
    fs.add_entry_at("app_documents", AppFolders::new(root.join(layout::APP_DATA), "app_documents"));
    // S6a: the items, read-only, for the Files app to look inside.
    let items = fuchsia_fs::directory::open_in_namespace(
        &root.join(trash::ITEMS).to_string_lossy(),
        fio::PERM_READABLE,
    )
    .context("opening the Trash's items")?;
    fs.add_remote("trash", items);
    fs.dir("svc")
        .add_fidl_service(Incoming::OpenWith)
        .add_fidl_service(Incoming::Trash)
        .add_fidl_service(Incoming::AppStorage);
    fs.take_and_serve_directory_handle().context("serving the outgoing directory")?;
    fs.for_each_concurrent(None, |incoming| {
        let documents = documents.clone();
        let trash_service = trash_service.clone();
        async move {
            match incoming {
                Incoming::OpenWith(stream) => {
                    if let Err(e) = serve_open_with(documents, stream).await {
                        log::warn!("S2: an OpenWith connection failed: {e:?}");
                    }
                }
                Incoming::Trash(stream) => {
                    if let Err(e) = serve_trash(trash_service, stream).await {
                        log::warn!("S6a: a Trash connection failed: {e:?}");
                    }
                }
                Incoming::AppStorage(stream) => {
                    if let Err(e) = serve_app_storage(stream).await {
                        log::warn!("P3: an AppStorage connection failed: {e:?}");
                    }
                }
            }
        }
    })
    .await;
    Ok(())
}
