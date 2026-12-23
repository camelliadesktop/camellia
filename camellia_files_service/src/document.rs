// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S2: a document -- one file given to one app (s0_files_design.md §4.5,
//! s2_open_with.md §3.2).
//!
//! A directory whose only entry is the file under its real name. Opening that
//! name is forwarded to the file's real directory, so the app's reads and
//! writes go straight to Fxfs. Any other single name is a temporary file in
//! this document's staging directory (`state/staging/<k>/`, never the user's
//! folders); renaming one onto the name moves it over the file in one Fxfs
//! rename. The name itself cannot be renamed away or unlinked, nothing deeper
//! than one component is reachable, and rights are the vfs connection's: a
//! read-only document refuses creates, renames and write opens before this
//! code sees them.

use fidl::endpoints::ServerEnd;
use fidl_fuchsia_io as fio;
use futures::StreamExt as _;
use futures::future::{AbortHandle, Abortable, BoxFuture};
use std::sync::{Arc, Mutex, Weak};
use vfs::directory::dirents_sink::{self, AppendResult};
use vfs::directory::entry::{EntryInfo, GetEntryInfo};
use vfs::directory::entry_container::{Directory, DirectoryWatcher, MutableDirectory};
use vfs::directory::mutable::connection::MutableConnection;
use vfs::directory::traversal_position::TraversalPosition;
use vfs::directory::watchers::Watchers;
use vfs::directory::watchers::event_producers::{SingleNameEventProducer, StaticVecEventProducer};
use vfs::execution_scope::ExecutionScope;
use vfs::node::Node;
use vfs::object_request::ObjectRequestRef;
use vfs::path::Path;
use vfs::{ObjectRequest, immutable_attributes};
use zx::Status;

/// Why a path cannot be opened with Open With.
#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    /// Empty, absolute, or with an empty, `.` or `..` component.
    Invalid,
}

/// Splits a path relative to `files/` into its parent directory and file
/// name, refusing anything that could leave `files/`.
pub fn split(path: &str) -> Result<(&str, &str), PathError> {
    if path.is_empty() || path.starts_with('/') || path.ends_with('/') {
        return Err(PathError::Invalid);
    }
    if path.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return Err(PathError::Invalid);
    }
    Ok(match path.rsplit_once('/') {
        Some((parent, name)) => (parent, name),
        None => ("", path),
    })
}

/// The directory an app is given.
pub struct DocumentDir {
    /// The file's name, the one entry.
    name: String,
    /// The file's real directory, read/write.
    parent: fio::DirectoryProxy,
    /// `state/staging/<k>/`, for the app's temporary files.
    staging: fio::DirectoryProxy,
    /// On-disk path of `state/staging/<k>/`, removed on drop so closed or
    /// failed documents do not accumulate temp files for the whole session.
    staging_path: Option<std::path::PathBuf>,
    /// Whether the app may change the file.
    writable: bool,
    /// DEBT20: the app's `Directory.Watch` connections.
    watch: Mutex<WatchState>,
}

/// DEBT20: who watches the document, and the task forwarding the real
/// folder's watch while anyone does.
struct WatchState {
    watchers: Watchers,
    count: usize,
    upstream: Option<AbortHandle>,
}

impl Drop for DocumentDir {
    fn drop(&mut self) {
        if let Some(path) = self.staging_path.take() {
            std::thread::spawn(move || {
                let _ = std::fs::remove_dir_all(path);
            });
        }
    }
}

/// What an open may ask for only in an editable document.
const WRITING: fio::Flags = fio::Flags::PERM_WRITE_BYTES
    .union(fio::Flags::PERM_UPDATE_ATTRIBUTES)
    .union(fio::Flags::PERM_MODIFY_DIRECTORY)
    .union(fio::Flags::FLAG_MAYBE_CREATE)
    .union(fio::Flags::FLAG_MUST_CREATE)
    .union(fio::Flags::FLAG_CREATE_AS_UNNAMED_TEMPORARY)
    .union(fio::Flags::FILE_TRUNCATE)
    .union(fio::Flags::FILE_APPEND);

impl DocumentDir {
    pub fn new_with_staging_path(
        name: String,
        parent: fio::DirectoryProxy,
        staging: fio::DirectoryProxy,
        writable: bool,
        staging_path: std::path::PathBuf,
    ) -> Arc<Self> {
        Arc::new(Self {
            name,
            parent,
            staging,
            staging_path: Some(staging_path),
            writable,
            watch: Mutex::new(WatchState { watchers: Watchers::new(), count: 0, upstream: None }),
        })
    }

    /// A connection to the document, `PERM_READABLE` plus `PERM_WRITABLE`
    /// for an editable one, served on `scope`.
    pub fn serve(
        self: &Arc<Self>,
        scope: ExecutionScope,
        server_end: ServerEnd<fio::DirectoryMarker>,
    ) {
        let rights = if self.writable {
            fio::PERM_READABLE | fio::PERM_WRITABLE
        } else {
            fio::PERM_READABLE
        };
        vfs::directory::serve_on(
            self.clone(),
            fio::Flags::PROTOCOL_DIRECTORY | rights,
            scope,
            server_end,
        );
    }

    /// The names in staging, sorted.
    async fn staged(&self) -> Vec<String> {
        let mut names: Vec<String> = fuchsia_fs::directory::readdir(&self.staging)
            .await
            .map(|entries| entries.into_iter().map(|e| e.name).collect())
            .unwrap_or_default();
        names.sort();
        names
    }
}

impl GetEntryInfo for DocumentDir {
    fn entry_info(&self) -> EntryInfo {
        EntryInfo::new(fio::INO_UNKNOWN, fio::DirentType::Directory)
    }
}

impl Node for DocumentDir {
    async fn get_attributes(
        &self,
        requested_attributes: fio::NodeAttributesQuery,
    ) -> Result<fio::NodeAttributes2, Status> {
        Ok(immutable_attributes!(
            requested_attributes,
            Immutable {
                protocols: fio::NodeProtocolKinds::DIRECTORY,
                abilities: fio::Operations::GET_ATTRIBUTES
                    | fio::Operations::ENUMERATE
                    | fio::Operations::TRAVERSE
                    | fio::Operations::MODIFY_DIRECTORY,
                id: fio::INO_UNKNOWN,
            }
        ))
    }
}

impl Directory for DocumentDir {
    fn open(
        self: Arc<Self>,
        scope: ExecutionScope,
        path: Path,
        flags: fio::Flags,
        object_request: ObjectRequestRef<'_>,
    ) -> Result<(), Status> {
        if path.is_dot() {
            object_request
                .take()
                .create_connection_sync::<MutableConnection<_>, _>(scope, self, flags);
            return Ok(());
        }
        // One component only: nothing below the entry, nothing beside it in
        // the user's folders.
        if !path.is_single_component() {
            return Err(Status::NOT_FOUND);
        }
        // Files only: the document holds no directories.
        if flags.contains(fio::Flags::PROTOCOL_DIRECTORY) {
            return Err(Status::NOT_SUPPORTED);
        }
        // The forwarded open reaches a directory we hold read/write, so a
        // read-only document refuses anything that would write here, and
        // never lets `PERM_INHERIT_WRITE` inherit our rights.
        let mut flags = flags;
        if !self.writable {
            if flags.intersects(WRITING) {
                return Err(Status::ACCESS_DENIED);
            }
            flags.remove(fio::Flags::PERM_INHERIT_WRITE);
        }
        let target = if path.as_ref() == self.name { &self.parent } else { &self.staging };
        forward(target, path.as_ref(), flags, object_request.take());
        Ok(())
    }

    async fn read_dirents(
        &self,
        pos: &TraversalPosition,
        sink: Box<dyn dirents_sink::Sink>,
    ) -> Result<(TraversalPosition, Box<dyn dirents_sink::Sealed>), Status> {
        // `.`, the name, then the app's temporary files, by index.
        let mut entries = vec![
            (".".to_string(), fio::DirentType::Directory),
            (self.name.clone(), fio::DirentType::File),
        ];
        entries.extend(
            self.staged()
                .await
                .into_iter()
                .filter(|n| *n != self.name)
                .map(|n| (n, fio::DirentType::File)),
        );
        let start = match pos {
            TraversalPosition::Start => 0,
            TraversalPosition::Index(i) => *i as usize,
            TraversalPosition::End => return Ok((TraversalPosition::End, sink.seal())),
            _ => return Err(Status::BAD_STATE),
        };
        let mut sink = sink;
        for (i, (name, kind)) in entries.iter().enumerate().skip(start) {
            match sink.append(&EntryInfo::new(fio::INO_UNKNOWN, *kind), name) {
                AppendResult::Ok(next) => sink = next,
                AppendResult::Sealed(sealed) => {
                    return Ok((TraversalPosition::Index(i as u64), sealed));
                }
            }
        }
        Ok((TraversalPosition::End, sink.seal()))
    }

    /// DEBT20: a watch sees the document's one name: `EXISTING` for `.` and
    /// it, `IDLE`, then `ADDED` / `REMOVED` of it from the real folder's
    /// watch (a save that renames a new file over it is both), and `DELETED`
    /// if that folder goes. The app's temporary files are not reported.
    /// `Watchers` honours each watcher's mask. The forwarding task runs on
    /// the connection's `scope` and is aborted when the last watcher goes.
    fn register_watcher(
        self: Arc<Self>,
        scope: ExecutionScope,
        mask: fio::WatchMask,
        watcher: DirectoryWatcher,
    ) -> Result<(), Status> {
        let mut state = self.watch.lock().unwrap();
        let controller = state.watchers.add(scope.clone(), self.clone(), mask, watcher);
        controller.send_event(&mut StaticVecEventProducer::existing(vec![
            ".".to_string(),
            self.name.clone(),
        ]));
        controller.send_event(&mut SingleNameEventProducer::idle());
        state.count += 1;
        if state.upstream.is_none() {
            let (handle, registration) = AbortHandle::new_pair();
            let forward = forward_watch(Arc::downgrade(&self), Clone::clone(&self.parent));
            scope.spawn(async move {
                let _ = Abortable::new(forward, registration).await;
            });
            state.upstream = Some(handle);
        }
        Ok(())
    }

    fn unregister_watcher(self: Arc<Self>, key: usize) {
        let mut state = self.watch.lock().unwrap();
        state.watchers.remove(key);
        state.count = state.count.saturating_sub(1);
        if state.count == 0 {
            if let Some(handle) = state.upstream.take() {
                handle.abort();
            }
        }
    }
}

impl MutableDirectory for DocumentDir {
    async fn update_attributes(
        &self,
        _attributes: fio::MutableNodeAttributes,
    ) -> Result<(), Status> {
        Err(Status::NOT_SUPPORTED)
    }

    async fn unlink(self: Arc<Self>, name: &str, must_be_directory: bool) -> Result<(), Status> {
        if name == self.name {
            // The user's file is not the app's to delete.
            return Err(Status::ACCESS_DENIED);
        }
        if must_be_directory {
            return Err(Status::NOT_DIR);
        }
        self.staging
            .unlink(name, &fio::UnlinkOptions::default())
            .await
            .map_err(|_| Status::PEER_CLOSED)?
            .map_err(Status::err_from_raw)
    }

    async fn sync(&self) -> Result<(), Status> {
        self.parent.sync().await.map_err(|_| Status::PEER_CLOSED)?.map_err(Status::err_from_raw)
    }

    fn rename(
        self: Arc<Self>,
        src_dir: Arc<dyn MutableDirectory>,
        src_name: Path,
        dst_name: Path,
    ) -> BoxFuture<'static, Result<(), Status>> {
        // Only within this document: the token registry gives us any
        // directory in the same scope, and documents share the service's.
        let same = Arc::ptr_eq(&(self.clone() as Arc<dyn MutableDirectory>), &src_dir);
        Box::pin(async move {
            if !same {
                return Err(Status::NOT_SUPPORTED);
            }
            let (src, dst) = (src_name.into_string(), dst_name.into_string());
            if src == self.name {
                // Renaming the user's file away (to a backup, say) is refused
                // (S0 §4.5); the app saves by temporary file + rename, or in
                // place.
                return Err(Status::ACCESS_DENIED);
            }
            let dst_parent = if dst == self.name { &self.parent } else { &self.staging };
            // F33: `Node.GetToken` (the old `Directory.GetToken` is
            // `DeprecatedGetToken` from API level 33).
            let token = dst_parent
                .get_token()
                .await
                .map_err(|_| Status::PEER_CLOSED)?
                .map_err(Status::err_from_raw)?;
            self.staging
                .rename(&src, token, &dst)
                .await
                .map_err(|_| Status::PEER_CLOSED)?
                .map_err(Status::err_from_raw)
        })
    }
}

/// Opens `name` in `dir` on the app's own channel: the connection is the
/// filesystem's, not ours.
fn forward(dir: &fio::DirectoryProxy, name: &str, flags: fio::Flags, request: ObjectRequest) {
    let options = request.options();
    let _ = dir.open(name, flags, &options, request.into_channel());
}

/// DEBT20: forwards the real folder's events for the document's name to its
/// watchers, until aborted or the folder's watch ends.
async fn forward_watch(document: Weak<DocumentDir>, parent: fio::DirectoryProxy) {
    let mask = fio::WatchMask::ADDED | fio::WatchMask::REMOVED | fio::WatchMask::DELETED;
    let mut upstream = match fuchsia_fs::directory::Watcher::new_with_mask(&parent, mask).await {
        Ok(upstream) => upstream,
        Err(error) => {
            log::warn!("document watch: cannot watch the document's folder: {error}");
            // Not left set: the next watcher tries again.
            if let Some(document) = document.upgrade() {
                document.watch.lock().unwrap().upstream = None;
            }
            return;
        }
    };
    use fuchsia_fs::directory::WatchEvent;
    while let Some(Ok(message)) = upstream.next().await {
        let Some(document) = document.upgrade() else { return };
        let mut state = document.watch.lock().unwrap();
        if message.event == WatchEvent::DELETED {
            state.watchers.send_event(&mut SingleNameEventProducer::deleted());
        } else if message.filename.as_os_str() == document.name.as_str() {
            if message.event == WatchEvent::ADD_FILE {
                state.watchers.send_event(&mut SingleNameEventProducer::added(&document.name));
            } else if message.event == WatchEvent::REMOVE_FILE {
                state.watchers.send_event(&mut SingleNameEventProducer::removed(&document.name));
            }
        }
    }
    // The folder's watch ended: a later watcher starts another.
    if let Some(document) = document.upgrade() {
        document.watch.lock().unwrap().upstream = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_accepts_paths_inside_files() {
        assert_eq!(split("hello.txt"), Ok(("", "hello.txt")));
        assert_eq!(split("Notes/hello.txt"), Ok(("Notes", "hello.txt")));
        assert_eq!(split("Music/Live/a b.ogg"), Ok(("Music/Live", "a b.ogg")));
        assert_eq!(split("AppData/x/y.txt"), Ok(("AppData/x", "y.txt")));
    }

    /// DEBT20: a document in a fresh folder under the test's `/tmp`, served
    /// on its own scope; the proxy is the app's view of it.
    fn document(case: &str) -> (std::path::PathBuf, fio::DirectoryProxy, Arc<DocumentDir>) {
        let root = std::path::PathBuf::from("/tmp").join(case);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("parent")).unwrap();
        std::fs::create_dir_all(root.join("staging")).unwrap();
        std::fs::write(root.join("parent/doc.txt"), b"one").unwrap();
        let open = |dir: &str| {
            let path = root.join(dir);
            fuchsia_fs::directory::open_in_namespace(
                path.to_str().unwrap(),
                fio::PERM_READABLE | fio::PERM_WRITABLE,
            )
            .unwrap()
        };
        let document = DocumentDir::new_with_staging_path(
            "doc.txt".to_string(),
            open("parent"),
            open("staging"),
            true,
            root.join("staging"),
        );
        let (proxy, server) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
        document.serve(ExecutionScope::new(), server);
        (root, proxy, document)
    }

    async fn next(watcher: &mut fuchsia_fs::directory::Watcher) -> (WatchEvent, String) {
        let message = watcher.next().await.expect("the watch ended").expect("a watch message");
        (message.event, message.filename.to_string_lossy().into_owned())
    }

    /// Writes `doc.txt` as an editor saves: a new file renamed over it.
    fn save(root: &std::path::Path) {
        std::fs::write(root.join("parent/doc.tmp"), b"two, longer").unwrap();
        std::fs::rename(root.join("parent/doc.tmp"), root.join("parent/doc.txt")).unwrap();
    }

    use fuchsia_fs::directory::WatchEvent;

    #[fuchsia::test]
    async fn a_watch_lists_the_document_then_reports_its_saves_only() {
        let (root, proxy, _document) = document("debt20_document_watch");
        let mut watcher = fuchsia_fs::directory::Watcher::new(&proxy).await.unwrap();
        assert_eq!(next(&mut watcher).await, (WatchEvent::EXISTING, ".".to_string()));
        assert_eq!(next(&mut watcher).await, (WatchEvent::EXISTING, "doc.txt".to_string()));
        assert_eq!(next(&mut watcher).await.0, WatchEvent::IDLE);

        // A neighbour in the real folder, and the save's temporary name, are
        // not the document's to report.
        std::fs::write(root.join("parent/other.txt"), b"x").unwrap();
        save(&root);
        let mut seen = Vec::new();
        while !seen.contains(&(WatchEvent::ADD_FILE, "doc.txt".to_string())) {
            let (event, name) = next(&mut watcher).await;
            assert_eq!(name, "doc.txt", "{event:?} for a name that is not the document");
            seen.push((event, name));
        }
    }

    #[fuchsia::test]
    async fn a_watch_honours_its_mask() {
        let (root, proxy, _document) = document("debt20_document_watch_mask");
        let mut watcher =
            fuchsia_fs::directory::Watcher::new_with_mask(&proxy, fio::WatchMask::ADDED)
                .await
                .unwrap();
        // No EXISTING or IDLE, no REMOVED: the save's ADDED is the first.
        save(&root);
        assert_eq!(next(&mut watcher).await, (WatchEvent::ADD_FILE, "doc.txt".to_string()));
    }

    #[test]
    fn split_refuses_anything_that_could_leave_files() {
        for bad in ["", "/etc/x", "../x", "a/../b", "./x", "a//b", "a/", "..", "."] {
            assert_eq!(split(bad), Err(PathError::Invalid), "{bad:?}");
        }
    }
}
