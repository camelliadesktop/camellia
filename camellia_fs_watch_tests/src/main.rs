// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! DEBT20: the notify fork's Fuchsia backend
//! (`//third_party/rust_crates/forks/notify/src/fuchsia.rs`), through
//! notify's public API, on device. The case numbers are the design's
//! (`documentation/debt20_native_folder_watching.md`, section 6).
//!
//! The test's `/tmp` is memfs, which serves `Directory.Watch` as Fxfs does;
//! `/pkg` refuses it (package-directory), as does [`NoWatch`], served here.

#![cfg(test)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use fidl_fuchsia_io as fio;
use fuchsia_async as fasync;
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{
    Config, ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, WatcherKind,
};
use vfs::directory::dirents_sink;
use vfs::directory::entry::{EntryInfo, GetEntryInfo};
use vfs::directory::entry_container::{Directory, DirectoryWatcher};
use vfs::directory::helper::DirectlyMutable;
use vfs::directory::immutable::connection::ImmutableConnection;
use vfs::directory::simple::Simple;
use vfs::directory::traversal_position::TraversalPosition;
use vfs::execution_scope::ExecutionScope;
use vfs::node::Node;
use vfs::object_request::ObjectRequestRef;
use zx::{Status, Task as _};

/// A folder watch reports within this (it is a FIDL message, not a poll).
const PROMPT: Duration = Duration::from_secs(1);
/// A poll (every 2 s) reports within this.
const POLLED: Duration = Duration::from_secs(4);
/// Long enough to see that nothing more comes.
const QUIET: Duration = Duration::from_secs(3);

type Events = mpsc::Receiver<notify::Result<Event>>;

fn watcher() -> (RecommendedWatcher, Events) {
    let (sender, events) = mpsc::channel();
    (RecommendedWatcher::new(sender, Config::default()).unwrap(), events)
}

/// The next event naming `path` whose kind passes `kind`, within `within`;
/// other events are skipped.
fn expect(events: &Events, path: &Path, kind: impl Fn(&EventKind) -> bool, within: Duration) {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(Ok(event)) if event.paths.iter().any(|p| p == path) && kind(&event.kind) => return,
            Ok(other) => seen.push(format!("{other:?}")),
            Err(_) => break,
        }
    }
    panic!("no matching event for {} within {within:?}; saw {seen:?}", path.display());
}

/// Every event in the next `within`.
fn drain(events: &Events, within: Duration) -> Vec<Event> {
    let deadline = Instant::now() + within;
    let mut out = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(Ok(event)) => out.push(event),
            Ok(Err(error)) => panic!("watcher error: {error:?}"),
            Err(_) => break,
        }
    }
    out
}

fn created(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Create(_))
}
fn removed(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Remove(_))
}
fn modified(kind: &EventKind) -> bool {
    matches!(kind, EventKind::Modify(ModifyKind::Data(_)))
}

fn folder() -> tempfile::TempDir {
    tempfile::tempdir_in("/tmp").unwrap()
}

#[test]
fn the_recommended_watcher_is_the_fuchsia_backend() {
    assert_eq!(RecommendedWatcher::kind(), WatcherKind::Fuchsia);
}

// 1.
#[test]
fn a_file_created_in_a_watched_folder_is_reported() {
    let dir = folder();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();
    let file = dir.path().join("new.txt");
    std::fs::write(&file, b"hello").unwrap();
    expect(&events, &file, created, PROMPT);
}

// 2.
#[test]
fn removes_and_renames_in_a_watched_folder_are_reported() {
    let dir = folder();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    std::fs::write(&a, b"x").unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();

    std::fs::rename(&a, &b).unwrap();
    expect(&events, &a, removed, PROMPT);
    expect(&events, &b, created, PROMPT);

    std::fs::remove_file(&b).unwrap();
    expect(&events, &b, removed, PROMPT);
}

// 3.
#[test]
fn an_atomic_save_over_a_watched_file_is_reported_for_that_file_only() {
    let dir = folder();
    let file = dir.path().join("doc.txt");
    let temporary = dir.path().join("doc.txt.tmp");
    std::fs::write(&file, b"one").unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(&file, RecursiveMode::NonRecursive).unwrap();

    std::fs::write(&temporary, b"two, longer").unwrap();
    std::fs::rename(&temporary, &file).unwrap();
    expect(&events, &file, created, PROMPT);

    let rest = drain(&events, QUIET);
    assert!(
        rest.iter().all(|e| e.paths.iter().all(|p| p == &file)),
        "events for other paths: {rest:?}"
    );
}

// 4.
#[test]
fn a_watched_file_written_in_place_is_reported_by_its_poll() {
    let dir = folder();
    let file = dir.path().join("log.txt");
    std::fs::write(&file, b"one").unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(&file, RecursiveMode::NonRecursive).unwrap();

    // Written in place: no folder event, only the poll sees it.
    std::fs::write(&file, b"one two three").unwrap();
    expect(&events, &file, modified, POLLED);
}

// 4b. Review: the poll's deadline is stored, so events arriving more often
// than it never put it off.
#[test]
fn a_busy_folder_does_not_starve_the_file_poll() {
    let dir = folder();
    let busy = dir.path().join("busy");
    std::fs::create_dir(&busy).unwrap();
    let file = dir.path().join("log.txt");
    std::fs::write(&file, b"one").unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(&busy, RecursiveMode::NonRecursive).unwrap();
    watcher.watch(&file, RecursiveMode::NonRecursive).unwrap();

    std::fs::write(&file, b"one two three").unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let churn = {
        let (stop, busy) = (stop.clone(), busy.clone());
        thread::spawn(move || {
            let mut n = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::fs::write(busy.join(format!("{n}")), b"x").unwrap();
                n += 1;
                thread::sleep(Duration::from_millis(300));
            }
        })
    };
    let deadline = Instant::now() + POLLED;
    let mut found = false;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(Ok(e)) if e.paths.contains(&file) && modified(&e.kind) => {
                found = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    churn.join().unwrap();
    assert!(found, "the in-place write was not reported while the folder was busy");
}

// 5.
#[test]
fn nothing_is_reported_after_unwatch_and_the_thread_ends_with_the_watcher() {
    let dir = folder();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();
    watcher.unwatch(dir.path()).unwrap();
    std::fs::write(dir.path().join("late.txt"), b"x").unwrap();
    assert_eq!(drain(&events, QUIET), vec![]);

    // The handler (the sender) is dropped with the watcher's thread.
    drop(watcher);
    let deadline = Instant::now() + PROMPT;
    loop {
        match events.try_recv() {
            Err(mpsc::TryRecvError::Disconnected) => break,
            _ if Instant::now() > deadline => panic!("the watcher's thread did not end"),
            _ => thread::sleep(Duration::from_millis(20)),
        }
    }
}

// 6.
#[test]
fn errors_are_notifys_own() {
    let dir = folder();
    let (mut watcher, _events) = watcher();
    let missing = dir.path().join("missing");
    let error = watcher.watch(&missing, RecursiveMode::NonRecursive).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::PathNotFound), "{error:?}");
    let error = watcher.unwatch(dir.path()).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::WatchNotFound), "{error:?}");
}

// 6b. cosmic-config and the Editor's projects watch recursively.
#[test]
fn a_recursive_watch_follows_new_folders() {
    let dir = folder();
    let old = dir.path().join("old");
    std::fs::create_dir(&old).unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::Recursive).unwrap();

    let in_old = old.join("a.txt");
    std::fs::write(&in_old, b"x").unwrap();
    expect(&events, &in_old, created, PROMPT);

    let new = dir.path().join("new");
    std::fs::create_dir(&new).unwrap();
    expect(&events, &new, created, PROMPT);
    let in_new = new.join("b.txt");
    std::fs::write(&in_new, b"x").unwrap();
    expect(&events, &in_new, created, PROMPT);
}

// 6c. One folder watch shared by a folder and a file in it (review).
#[test]
fn unwatching_a_file_keeps_its_folders_watch() {
    let dir = folder();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();
    watcher.watch(&file, RecursiveMode::NonRecursive).unwrap();
    watcher.unwatch(&file).unwrap();

    let other = dir.path().join("b.txt");
    std::fs::write(&other, b"x").unwrap();
    expect(&events, &other, created, PROMPT);
}

// 6d.
#[test]
fn a_watched_folder_removed_is_reported() {
    let dir = folder();
    let inner = dir.path().join("inner");
    std::fs::create_dir(&inner).unwrap();
    let (mut watcher, events) = watcher();
    watcher.watch(&inner, RecursiveMode::NonRecursive).unwrap();
    std::fs::remove_dir(&inner).unwrap();
    expect(&events, &inner, |k| matches!(k, EventKind::Remove(RemoveKind::Folder)), PROMPT);
}

// 7. A directory that refuses Watch: served here, bound into the namespace.

/// A directory that serves `Simple`'s entries but refuses `Watch`, as the
/// files service's Open With documents did and `/pkg` does.
struct NoWatch(Arc<Simple>);

impl GetEntryInfo for NoWatch {
    fn entry_info(&self) -> EntryInfo {
        self.0.entry_info()
    }
}

impl Node for NoWatch {
    async fn get_attributes(
        &self,
        query: fio::NodeAttributesQuery,
    ) -> Result<fio::NodeAttributes2, Status> {
        self.0.get_attributes(query).await
    }
}

impl Directory for NoWatch {
    fn open(
        self: Arc<Self>,
        scope: ExecutionScope,
        path: vfs::path::Path,
        flags: fio::Flags,
        object_request: ObjectRequestRef<'_>,
    ) -> Result<(), Status> {
        if path.is_dot() {
            object_request
                .take()
                .create_connection_sync::<ImmutableConnection<_>, _>(scope, self, flags);
            return Ok(());
        }
        self.0.clone().open(scope, path, flags, object_request)
    }

    async fn read_dirents(
        &self,
        pos: &TraversalPosition,
        sink: Box<dyn dirents_sink::Sink>,
    ) -> Result<(TraversalPosition, Box<dyn dirents_sink::Sealed>), Status> {
        self.0.read_dirents(pos, sink).await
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

/// Serves a [`NoWatch`] at `at` in the namespace, on its own thread.
fn serve_no_watch(at: &str) -> Arc<Simple> {
    let inner = Simple::new();
    inner.add_entry("a", vfs::file::vmo::read_only(b"one")).unwrap();
    let (client, server) = fidl::endpoints::create_endpoints::<fio::DirectoryMarker>();
    let served = Arc::new(NoWatch(inner.clone()));
    thread::spawn(move || {
        let mut executor = fasync::LocalExecutor::default();
        executor.run_singlethreaded(async move {
            let scope = ExecutionScope::new();
            vfs::directory::serve_on(served, fio::PERM_READABLE, scope.clone(), server);
            scope.wait().await;
        });
    });
    fdio::Namespace::installed().unwrap().bind(at, client).unwrap();
    inner
}

#[test]
fn a_folder_that_refuses_watch_is_polled() {
    let inner = serve_no_watch("/nowatch");
    let root = PathBuf::from("/nowatch");
    let (mut watcher, events) = watcher();
    watcher.watch(&root, RecursiveMode::NonRecursive).unwrap();
    // Its listing is taken when it is opened: no flood of creates.
    assert_eq!(drain(&events, QUIET), vec![]);

    inner.add_entry("b", vfs::file::vmo::read_only(b"x")).unwrap();
    expect(&events, &root.join("b"), created, POLLED);
    inner.remove_entry("a", false).unwrap();
    expect(&events, &root.join("a"), removed, POLLED);
}

#[test]
fn pkg_refuses_watch_and_is_watched_quietly() {
    let (mut watcher, events) = watcher();
    watcher.watch(Path::new("/pkg"), RecursiveMode::NonRecursive).unwrap();
    assert_eq!(drain(&events, QUIET), vec![]);
}

// 8.
#[test]
fn an_idle_folder_watch_uses_no_cpu() {
    let dir = folder();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();
    thread::sleep(Duration::from_millis(200));

    // The whole process: this thread sleeps, the watcher's should block.
    let process = fuchsia_runtime::process_self();
    let before = process.get_runtime_info().unwrap().cpu_time;
    thread::sleep(Duration::from_secs(1));
    let used = Duration::from_nanos((process.get_runtime_info().unwrap().cpu_time - before) as u64);
    println!("idle folder watch: {used:?} of CPU in 1 s");
    assert!(used < Duration::from_millis(2), "{used:?} of CPU in 1 s");
    assert_eq!(drain(&events, Duration::ZERO), vec![]);
}

#[test]
fn creating_a_kind_is_reported_as_any() {
    // The backend cannot know a new entry's kind without a stat it does not
    // need; inotify users (cosmic-files) treat Any as a rescan.
    let dir = folder();
    let (mut watcher, events) = watcher();
    watcher.watch(dir.path(), RecursiveMode::NonRecursive).unwrap();
    let file = dir.path().join("k");
    std::fs::write(&file, b"x").unwrap();
    expect(&events, &file, |k| *k == EventKind::Create(CreateKind::Any), PROMPT);
}
