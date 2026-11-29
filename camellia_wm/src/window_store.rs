// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A19 -- the A3.5 window-state store (`/data/window_states.json`, component
//! URL -> restore rect), held in memory and written back **off the compositor
//! thread**, debounced and atomically.
//!
//! Before A19 every save read, parsed and rewrote the whole file on the
//! executor (one per keyboard-resize auto-repeat), every window open re-read
//! it, and the write truncated first, so a crash mid-write lost every saved
//! position. Now the map is loaded once, a change hands the serialised map to
//! one writer thread, and the writer replaces the file with write + fsync +
//! rename once the changes have been quiet for a moment.
//!
//! The file stays the truth when *someone else* changes it: B8's harness and
//! the README both delete it under a running WM. So the store remembers the
//! file's [`Sig`] as of its own last load or write and re-reads when that
//! differs -- unless a write of ours is still in flight, which is newer by
//! construction.
//!
//! Design: [documentation/a19_window_state_persistence.md](../../documentation/a19_window_state_persistence.md).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::wm::SavedWindowState;

/// U6: on the logged-in account's volume (`user_state.rs`).
pub const PATH: &str = "/user_state/window_states.json";
/// Write once changes have been quiet this long...
pub const QUIET: Duration = Duration::from_secs(1);
/// ...or this long after the first unwritten change, whichever is first.
pub const CAP: Duration = Duration::from_secs(5);

/// What identifies one version of the file: its length and modification time,
/// or `None` when it does not exist.
pub type Sig = Option<(u64, i128)>;

/// The file system, narrowed to what the store needs (the unit-test package
/// has no `/tmp`, so the tests supply an in-memory one).
pub trait Disk: Send + Sync + 'static {
    fn stat(&self) -> Sig;
    fn read(&self) -> Option<String>;
    /// Replace the file atomically; returns the new signature.
    fn replace(&self, text: &str) -> std::io::Result<Sig>;
}

/// The real file, replaced by write-then-rename.
pub struct FileDisk {
    path: String,
}

impl FileDisk {
    pub fn new(path: &str) -> Self {
        Self { path: path.to_string() }
    }
}

impl Disk for FileDisk {
    fn stat(&self) -> Sig {
        let m = std::fs::metadata(&self.path).ok()?;
        let mtime = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i128)
            .unwrap_or(0);
        Some((m.len(), mtime))
    }

    fn read(&self) -> Option<String> {
        std::fs::read_to_string(&self.path).ok()
    }

    fn replace(&self, text: &str) -> std::io::Result<Sig> {
        use std::io::Write as _;
        let tmp = format!("{}.tmp", self.path);
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        // The one place in the WM a power cut matters: make the new bytes
        // durable before they replace the old ones.
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &self.path)?;
        Ok(self.stat())
    }
}

/// Shared between the store and its writer thread.
#[derive(Default)]
struct Shared {
    /// The newest generation the writer has put on disk.
    written: AtomicU64,
    /// The file's signature after that write (or the initial load).
    sig: Mutex<Sig>,
}

/// Collect `(generation, text)` updates and hand the latest to `write` once
/// the stream has been quiet for `quiet`, or `cap` after the first unwritten
/// update. Returns when the channel closes, writing anything pending first.
pub fn coalesce(
    rx: mpsc::Receiver<(u64, String)>,
    quiet: Duration,
    cap: Duration,
    mut write: impl FnMut(u64, &str),
) {
    while let Ok(first) = rx.recv() {
        let started = Instant::now();
        let mut latest = first;
        loop {
            let left = cap.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            match rx.recv_timeout(quiet.min(left)) {
                Ok(next) => latest = next,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    write(latest.0, &latest.1);
                    return;
                }
            }
        }
        write(latest.0, &latest.1);
    }
}

pub struct WindowStore {
    states: BTreeMap<String, SavedWindowState>,
    disk: Arc<dyn Disk>,
    shared: Arc<Shared>,
    tx: Option<mpsc::Sender<(u64, String)>>,
    /// U6: joined by [`WindowStore::close`], so the last write lands before
    /// the account's directory goes away.
    writer: Option<std::thread::JoinHandle<()>>,
    /// The newest generation handed to the writer.
    sent: u64,
}

impl WindowStore {
    /// The real store at [`PATH`].
    pub fn open() -> Self {
        Self::with_disk(Arc::new(FileDisk::new(PATH)), QUIET, CAP)
    }

    /// U6: a store with no file and no writer, held for the moment between
    /// closing one account's store and opening the next.
    pub fn detached() -> Self {
        let (tx, _) = mpsc::channel();
        Self {
            states: BTreeMap::new(),
            disk: Arc::new(FileDisk::new(PATH)),
            shared: Arc::new(Shared::default()),
            tx: Some(tx),
            writer: None,
            sent: 0,
        }
    }

    pub fn with_disk(disk: Arc<dyn Disk>, quiet: Duration, cap: Duration) -> Self {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel::<(u64, String)>();
        let writer = {
            let disk = disk.clone();
            let shared = shared.clone();
            let spawned =
                std::thread::Builder::new().name("window-store".into()).spawn(move || {
                    coalesce(rx, quiet, cap, |seq, text| match disk.replace(text) {
                        Ok(sig) => {
                            *shared.sig.lock().unwrap() = sig;
                            shared.written.store(seq, Ordering::Release);
                            log::info!("A19: persisted {PATH}");
                        }
                        Err(e) => {
                            // Leave `written` behind `sent`, so the in-memory map
                            // (the newer truth) is never replaced by the file.
                            log::warn!("A19: could not persist {PATH}: {e}");
                        }
                    })
                });
            match spawned {
                Ok(handle) => Some(handle),
                Err(e) => {
                    log::error!("A19: could not start the window-store writer: {e}");
                    None
                }
            }
        };
        let mut store =
            Self { states: BTreeMap::new(), disk, shared, tx: Some(tx), writer, sent: 0 };
        store.reload();
        store
    }

    fn reload(&mut self) {
        let sig = self.disk.stat();
        self.states = match self.disk.read() {
            None => BTreeMap::new(),
            Some(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("A19: {PATH} does not parse ({e}); starting empty");
                BTreeMap::new()
            }),
        };
        *self.shared.sig.lock().unwrap() = sig;
    }

    /// Re-read the file if someone other than us changed it since we last
    /// loaded or wrote it. Skipped while a write of ours is in flight.
    fn refresh(&mut self) {
        if self.shared.written.load(Ordering::Acquire) != self.sent {
            return;
        }
        let known = *self.shared.sig.lock().unwrap();
        if self.disk.stat() != known {
            log::info!("A19: {PATH} changed underneath the WM; re-reading it");
            self.reload();
        }
    }

    pub fn get(&mut self, url: &str) -> Option<SavedWindowState> {
        self.refresh();
        self.states.get(url).cloned()
    }

    /// Record `state` for `url`. Returns whether anything changed.
    pub fn set(&mut self, url: &str, state: SavedWindowState) -> bool {
        self.refresh();
        if self.states.get(url) == Some(&state) {
            return false;
        }
        self.states.insert(url.to_string(), state);
        match serde_json::to_string_pretty(&self.states) {
            Ok(text) => {
                self.sent += 1;
                if let Some(tx) = &self.tx {
                    let _ = tx.send((self.sent, text));
                }
            }
            Err(e) => log::error!("A19: could not serialise window states: {e}"),
        }
        true
    }

    /// U6: write anything pending now and stop the writer. Blocks until the
    /// write is done (or failed).
    pub fn close(mut self) {
        self.tx = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }

    #[cfg(test)]
    fn wait_written(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.shared.written.load(Ordering::Acquire) != self.sent {
            assert!(Instant::now() < deadline, "the writer never caught up");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: Duration = Duration::from_millis(30);

    fn rect(x: i32) -> SavedWindowState {
        SavedWindowState { x, y: 0, w: 400, h: 300 }
    }

    /// An in-memory file with a version counter standing in for the mtime.
    #[derive(Default)]
    struct MemDisk {
        file: Mutex<Option<(String, i128)>>,
        writes: AtomicU64,
    }

    impl MemDisk {
        fn external_write(&self, text: &str) {
            let mut f = self.file.lock().unwrap();
            let v = f.as_ref().map(|(_, v)| *v).unwrap_or(0) + 1000;
            *f = Some((text.to_string(), v));
        }
        fn external_delete(&self) {
            *self.file.lock().unwrap() = None;
        }
        fn text(&self) -> Option<String> {
            self.file.lock().unwrap().as_ref().map(|(t, _)| t.clone())
        }
    }

    impl Disk for MemDisk {
        fn stat(&self) -> Sig {
            self.file.lock().unwrap().as_ref().map(|(t, v)| (t.len() as u64, *v))
        }
        fn read(&self) -> Option<String> {
            self.text()
        }
        fn replace(&self, text: &str) -> std::io::Result<Sig> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            let mut f = self.file.lock().unwrap();
            let v = f.as_ref().map(|(_, v)| *v).unwrap_or(0) + 1;
            *f = Some((text.to_string(), v));
            Ok(Some((text.len() as u64, v)))
        }
    }

    fn run_coalesce(updates: impl FnOnce(&mpsc::Sender<(u64, String)>)) -> Vec<(u64, String)> {
        let (tx, rx) = mpsc::channel();
        let out = Arc::new(Mutex::new(Vec::new()));
        let sink = out.clone();
        let t = std::thread::spawn(move || {
            coalesce(rx, Q, Duration::from_millis(300), |g, s| {
                sink.lock().unwrap().push((g, s.to_string()))
            })
        });
        updates(&tx);
        drop(tx);
        t.join().unwrap();
        Arc::try_unwrap(out).unwrap().into_inner().unwrap()
    }

    /// The acceptance: a held key's fifty steps are one write of the last one.
    #[test]
    fn a_burst_is_one_write_of_the_last_value() {
        let w = run_coalesce(|tx| {
            for g in 1..=50u64 {
                tx.send((g, format!("v{g}"))).unwrap();
            }
            std::thread::sleep(Q * 4);
        });
        assert_eq!(w, vec![(50, "v50".to_string())]);
    }

    #[test]
    fn bursts_separated_by_quiet_are_separate_writes() {
        let w = run_coalesce(|tx| {
            tx.send((1, "a".into())).unwrap();
            std::thread::sleep(Q * 4);
            tx.send((2, "b".into())).unwrap();
            std::thread::sleep(Q * 4);
        });
        assert_eq!(w.iter().map(|(g, _)| *g).collect::<Vec<_>>(), vec![1, 2]);
    }

    /// A stream that never goes quiet is still written, by the cap.
    #[test]
    fn a_stream_that_never_pauses_is_written_by_the_cap() {
        let w = run_coalesce(|tx| {
            let start = Instant::now();
            let mut g = 0;
            while start.elapsed() < Duration::from_millis(700) {
                g += 1;
                tx.send((g, g.to_string())).unwrap();
                std::thread::sleep(Q / 3);
            }
        });
        assert!(w.len() >= 2, "the 300 ms cap forced writes mid-stream: {w:?}");
    }

    #[test]
    fn closing_the_channel_flushes_what_is_pending() {
        let w = run_coalesce(|tx| tx.send((7, "last".into())).unwrap());
        assert_eq!(w, vec![(7, "last".to_string())]);
    }

    fn store(disk: &Arc<MemDisk>) -> WindowStore {
        WindowStore::with_disk(disk.clone(), Q, Duration::from_secs(5))
    }

    #[test]
    fn a_set_is_visible_at_once_and_written_once() {
        let disk = Arc::new(MemDisk::default());
        let mut s = store(&disk);
        assert!(s.set("app", rect(1)));
        assert_eq!(s.get("app"), Some(rect(1)));
        assert!(!s.set("app", rect(1)), "an unchanged rect sends nothing");
        s.wait_written();
        assert_eq!(disk.writes.load(Ordering::SeqCst), 1);
        let on_disk: BTreeMap<String, SavedWindowState> =
            serde_json::from_str(&disk.text().unwrap()).unwrap();
        assert_eq!(on_disk.get("app"), Some(&rect(1)));
        assert_eq!(s.get("app"), Some(rect(1)), "our own write is not re-read as foreign");
    }

    /// B8 and the README delete the file under a running WM.
    #[test]
    fn a_file_deleted_underneath_reads_as_empty() {
        let disk = Arc::new(MemDisk::default());
        let mut s = store(&disk);
        s.set("app", rect(1));
        s.wait_written();
        disk.external_delete();
        assert_eq!(s.get("app"), None);
    }

    #[test]
    fn a_file_replaced_underneath_is_re_read() {
        let disk = Arc::new(MemDisk::default());
        let mut s = store(&disk);
        s.set("app", rect(1));
        s.wait_written();
        let other: BTreeMap<_, _> = [("app".to_string(), rect(9))].into_iter().collect();
        disk.external_write(&serde_json::to_string(&other).unwrap());
        assert_eq!(s.get("app"), Some(rect(9)));
    }

    /// Until our write lands, the file on disk is older than the map.
    #[test]
    fn a_pending_write_is_not_clobbered_by_the_stale_file() {
        let disk = Arc::new(MemDisk::default());
        let mut s =
            WindowStore::with_disk(disk.clone(), Duration::from_secs(10), Duration::from_secs(10));
        s.set("app", rect(1));
        disk.external_delete();
        assert_eq!(s.get("app"), Some(rect(1)));
    }

    #[test]
    fn it_loads_what_is_already_there() {
        let disk = Arc::new(MemDisk::default());
        let before: BTreeMap<_, _> = [("app".to_string(), rect(3))].into_iter().collect();
        disk.external_write(&serde_json::to_string(&before).unwrap());
        let mut s = store(&disk);
        assert_eq!(s.get("app"), Some(rect(3)));
        assert_eq!(disk.writes.load(Ordering::SeqCst), 0, "loading writes nothing");
    }

    /// U6: `close` is what makes logout's last positions reach the volume:
    /// it writes at once, however long the quiet period, and returns after.
    #[test]
    fn close_writes_what_is_pending_before_it_returns() {
        let disk = Arc::new(MemDisk::default());
        let mut s =
            WindowStore::with_disk(disk.clone(), Duration::from_secs(60), Duration::from_secs(60));
        assert!(s.set("app", rect(7)));
        s.close();
        assert_eq!(disk.writes.load(Ordering::SeqCst), 1);
        let on_disk: BTreeMap<String, SavedWindowState> =
            serde_json::from_str(&disk.text().unwrap()).unwrap();
        assert_eq!(on_disk.get("app"), Some(&rect(7)));
    }
}
