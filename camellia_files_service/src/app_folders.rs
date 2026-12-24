// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.2a: the directories behind the apps' `data` and `documents` storage
//! (s3_file_chooser.md §4.10), so an app's folder on disk is `<base>/<app id>`
//! rather than CF's `<base>/<collection>:<app id>:0/data`.
//!
//! component_manager reaches a storage folder only through its backing
//! directory: once per app it creates `<collection>:<id>:0`, then `data` in
//! it, and every open of the app's storage is an open of
//! `<collection>:<id>:0/data/<rest>`. Here the first level is a virtual
//! directory whose one entry is `data`, and `data/<rest>` is forwarded to
//! `<base>/<id>/<rest>` on the real volume, on the app's own channel, so the
//! app's I/O goes straight to Fxfs. Nothing else is reachable.

use fidl_fuchsia_io as fio;
use std::path::PathBuf;
use std::sync::Arc;
use vfs::directory::dirents_sink::{self, AppendResult};
use vfs::directory::entry::{DirectoryEntry, EntryInfo, GetEntryInfo, OpenRequest};
use vfs::directory::entry_container::{Directory, DirectoryWatcher};
use vfs::directory::immutable::connection::ImmutableConnection;
use vfs::directory::traversal_position::TraversalPosition;
use vfs::execution_scope::ExecutionScope;
use vfs::node::Node;
use vfs::object_request::ObjectRequestRef;
use vfs::path::Path;
use vfs::{ObjectRequest, immutable_attributes};
use zx::Status;

/// The level CF names after a moniker; the only entry in it.
const DATA: &str = "data";

/// The app id in a CF storage folder name, `<collection>:<app id>:0`. Element
/// names are app ids (P1a), so the name is checked as one: no separators, no
/// `.` or `..`, nothing a path could be built from. Every instance of an app
/// has its app's folder (New Window).
pub fn app_id(name: &str) -> Option<&str> {
    let (collection, id) = name.strip_suffix(":0")?.split_once(':')?;
    // P3b: the one validator (camellia_apps).
    let valid = camellia_apps::is_component_name;
    // The app id is what names the folder, so it is what is checked: `...2`
    // is a component name, and its app is `..`.
    let app = camellia_apps::app_of(id);
    (valid(collection) && valid(app)).then_some(app)
}

/// What a path in a backing directory names.
#[derive(Debug, PartialEq, Eq)]
enum Target<'a> {
    /// The backing directory itself.
    Root,
    /// `<collection>:<id>:0`: the virtual level.
    App(&'a str),
    /// `<collection>:<id>:0/data[/<rest>]`: the app's real folder, or a path
    /// in it (`.` for the folder).
    Folder(&'a str, &'a str),
}

/// `path` is already validated by vfs: no empty, `.` or `..` components.
fn resolve(path: &str) -> Option<Target<'_>> {
    if path.is_empty() || path == "." {
        return Some(Target::Root);
    }
    let (first, below) = match path.split_once('/') {
        Some((first, below)) => (first, Some(below)),
        None => (path, None),
    };
    let id = app_id(first)?;
    let Some(below) = below else {
        return Some(Target::App(id));
    };
    match below.split_once('/') {
        None if below == DATA => Some(Target::Folder(id, ".")),
        Some((DATA, rest)) => Some(Target::Folder(id, rest)),
        // A deeper moniker (`children/...`: an app's own child components).
        _ => None,
    }
}

/// Creating is the real folder's business, or ours; never forwarded for a
/// level that already exists.
const CREATING: fio::Flags = fio::Flags::FLAG_MAYBE_CREATE.union(fio::Flags::FLAG_MUST_CREATE);

/// A backing directory: `apps/` or `files/AppData/` of the user root.
pub struct AppFolders {
    /// Where the real folders live, in this component's namespace.
    base: PathBuf,
    /// For the logs: `app_data` or `app_documents`.
    name: &'static str,
}

impl AppFolders {
    pub fn new(base: PathBuf, name: &'static str) -> Arc<Self> {
        Arc::new(Self { base, name })
    }

    /// The app's real folder, made if it is new.
    fn folder(&self, id: &str) -> Result<fio::DirectoryProxy, Status> {
        let path = self.base.join(id);
        std::fs::create_dir_all(&path).map_err(|e| {
            log::warn!("S3.2a: {}: making the folder of {id}: {e}", self.name);
            Status::IO
        })?;
        fuchsia_fs::directory::open_in_namespace(
            &path.to_string_lossy(),
            fio::PERM_READABLE | fio::PERM_WRITABLE,
        )
        .map_err(|e| {
            log::warn!("S3.2a: {}: opening the folder of {id}: {e:?}", self.name);
            Status::IO
        })
    }

    fn open_path(
        self: Arc<Self>,
        scope: ExecutionScope,
        path: &str,
        flags: fio::Flags,
        object_request: ObjectRequestRef<'_>,
    ) -> Result<(), Status> {
        match resolve(path) {
            Some(Target::Root) => {
                let flags = flags.difference(CREATING);
                object_request
                    .take()
                    .create_connection_sync::<ImmutableConnection<_>, _>(scope, self, flags);
                Ok(())
            }
            Some(Target::App(id)) => {
                // The real folder exists from the moment CF makes this level,
                // so the app's first open finds it.
                let _ = self.folder(id)?;
                let level = Arc::new(AppLevel { folders: self, moniker: path.to_string() });
                let flags = flags.difference(CREATING);
                object_request
                    .take()
                    .create_connection_sync::<ImmutableConnection<_>, _>(scope, level, flags);
                Ok(())
            }
            Some(Target::Folder(id, rest)) => {
                let folder = self.folder(id)?;
                let flags = if rest == "." { flags.difference(CREATING) } else { flags };
                forward(&folder, rest, flags, object_request.take());
                Ok(())
            }
            None => {
                log::warn!("S3.2a: {}: refused an open of {path:?}", self.name);
                Err(Status::NOT_FOUND)
            }
        }
    }
}

/// `<collection>:<id>:0`, holding `data`.
struct AppLevel {
    folders: Arc<AppFolders>,
    /// Its name in the backing directory.
    moniker: String,
}

/// Opens `path` in `dir` on the app's own channel: the connection is the
/// filesystem's, not ours.
fn forward(dir: &fio::DirectoryProxy, path: &str, flags: fio::Flags, request: ObjectRequest) {
    let options = request.options();
    let _ = dir.open(path, flags, &options, request.into_channel());
}

impl DirectoryEntry for AppFolders {
    fn open_entry(self: Arc<Self>, request: OpenRequest<'_>) -> Result<(), Status> {
        request.open_dir(self)
    }
}

impl GetEntryInfo for AppFolders {
    fn entry_info(&self) -> EntryInfo {
        EntryInfo::new(fio::INO_UNKNOWN, fio::DirentType::Directory)
    }
}

impl GetEntryInfo for AppLevel {
    fn entry_info(&self) -> EntryInfo {
        EntryInfo::new(fio::INO_UNKNOWN, fio::DirentType::Directory)
    }
}

/// Both levels are directories nobody may change: CF only creates and
/// traverses them.
async fn attributes(query: fio::NodeAttributesQuery) -> Result<fio::NodeAttributes2, Status> {
    Ok(immutable_attributes!(
        query,
        Immutable {
            protocols: fio::NodeProtocolKinds::DIRECTORY,
            abilities: fio::Operations::GET_ATTRIBUTES
                | fio::Operations::ENUMERATE
                | fio::Operations::TRAVERSE,
            id: fio::INO_UNKNOWN,
        }
    ))
}

impl Node for AppFolders {
    async fn get_attributes(
        &self,
        query: fio::NodeAttributesQuery,
    ) -> Result<fio::NodeAttributes2, Status> {
        attributes(query).await
    }
}

impl Node for AppLevel {
    async fn get_attributes(
        &self,
        query: fio::NodeAttributesQuery,
    ) -> Result<fio::NodeAttributes2, Status> {
        attributes(query).await
    }
}

/// Lists `entries` after `.`, by index.
fn list(
    entries: &[&str],
    pos: &TraversalPosition,
    sink: Box<dyn dirents_sink::Sink>,
) -> Result<(TraversalPosition, Box<dyn dirents_sink::Sealed>), Status> {
    let names: Vec<(&str, fio::DirentType)> = std::iter::once(".")
        .chain(entries.iter().copied())
        .map(|n| (n, fio::DirentType::Directory))
        .collect();
    let start = match pos {
        TraversalPosition::Start => 0,
        TraversalPosition::Index(i) => *i as usize,
        TraversalPosition::End => return Ok((TraversalPosition::End, sink.seal())),
        _ => return Err(Status::BAD_STATE),
    };
    let mut sink = sink;
    for (i, (name, kind)) in names.iter().enumerate().skip(start) {
        match sink.append(&EntryInfo::new(fio::INO_UNKNOWN, *kind), name) {
            AppendResult::Ok(next) => sink = next,
            AppendResult::Sealed(sealed) => {
                return Ok((TraversalPosition::Index(i as u64), sealed));
            }
        }
    }
    Ok((TraversalPosition::End, sink.seal()))
}

impl Directory for AppFolders {
    fn open(
        self: Arc<Self>,
        scope: ExecutionScope,
        path: Path,
        flags: fio::Flags,
        object_request: ObjectRequestRef<'_>,
    ) -> Result<(), Status> {
        let path = path.into_string();
        self.open_path(scope, &path, flags, object_request)
    }

    async fn read_dirents(
        &self,
        pos: &TraversalPosition,
        sink: Box<dyn dirents_sink::Sink>,
    ) -> Result<(TraversalPosition, Box<dyn dirents_sink::Sealed>), Status> {
        // Not a listing of the apps: nothing needs one, and the real folders
        // are under their own names.
        list(&[], pos, sink)
    }

    fn register_watcher(
        self: Arc<Self>,
        _scope: ExecutionScope,
        _mask: fio::WatchMask,
        _watcher: DirectoryWatcher,
    ) -> Result<(), Status> {
        Err(Status::NOT_SUPPORTED)
    }

    fn unregister_watcher(self: Arc<Self>, _key: usize) {}
}

impl Directory for AppLevel {
    fn open(
        self: Arc<Self>,
        scope: ExecutionScope,
        path: Path,
        flags: fio::Flags,
        object_request: ObjectRequestRef<'_>,
    ) -> Result<(), Status> {
        let path = if path.is_dot() {
            self.moniker.clone()
        } else {
            format!("{}/{}", self.moniker, path.into_string())
        };
        self.folders.clone().open_path(scope, &path, flags, object_request)
    }

    async fn read_dirents(
        &self,
        pos: &TraversalPosition,
        sink: Box<dyn dirents_sink::Sink>,
    ) -> Result<(TraversalPosition, Box<dyn dirents_sink::Sealed>), Status> {
        list(&[DATA], pos, sink)
    }

    fn register_watcher(
        self: Arc<Self>,
        _scope: ExecutionScope,
        _mask: fio::WatchMask,
        _watcher: DirectoryWatcher,
    ) -> Result<(), Status> {
        Err(Status::NOT_SUPPORTED)
    }

    fn unregister_watcher(self: Arc<Self>, _key: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_ids_come_from_cf_storage_names() {
        assert_eq!(
            app_id("elements:org.camelliadesktop.CosmicHello:0"),
            Some("org.camelliadesktop.CosmicHello")
        );
        assert_eq!(
            app_id("files_app:org.camelliadesktop.Files:0"),
            Some("org.camelliadesktop.Files")
        );
        assert_eq!(app_id("elements:a-b_c:0"), Some("a-b_c"));
        // New Window: a second instance opens its app's folders.
        assert_eq!(
            app_id("files_app:org.camelliadesktop.Files.2:0"),
            Some("org.camelliadesktop.Files")
        );
    }

    #[test]
    fn anything_else_is_not_an_app_folder() {
        for bad in [
            "",
            "org.camelliadesktop.CosmicHello",
            "elements:x",
            "elements:x:1",
            "elements::0",
            ":x:0",
            "elements:..:0",
            "elements:.:0",
            // Another instance (New Window) of `.` and of `..`.
            "elements:..2:0",
            "elements:...2:0",
            "elements:..../2:0",
            "elements:a:b:0",
            "elements:a b:0",
            "elements:a\\b:0",
        ] {
            assert_eq!(app_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn paths_resolve_to_the_virtual_level_or_the_real_folder() {
        assert_eq!(resolve(""), Some(Target::Root));
        assert_eq!(resolve("."), Some(Target::Root));
        assert_eq!(resolve("elements:a:0"), Some(Target::App("a")));
        assert_eq!(resolve("elements:a:0/data"), Some(Target::Folder("a", ".")));
        assert_eq!(resolve("elements:a:0/data/x.txt"), Some(Target::Folder("a", "x.txt")));
        assert_eq!(resolve("elements:a:0/data/d/x.txt"), Some(Target::Folder("a", "d/x.txt")));
    }

    #[test]
    fn nothing_else_is_reachable() {
        for bad in [
            "a",
            "a/data",
            "elements:a:0/other",
            "elements:a:0/datax",
            "elements:a:0/children/b:0/data",
            "elements:../data",
        ] {
            assert_eq!(resolve(bad), None, "{bad:?}");
        }
    }
}
