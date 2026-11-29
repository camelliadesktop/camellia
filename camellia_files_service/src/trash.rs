// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S6a: the Trash (documentation/s6_trash_recents_dnd.md §4.1). It lives on
//! the user's volume beside `files/`, never inside it:
//!
//! ```text
//! state/trash/files/<id>      the item, renamed here whole
//! state/trash/info/<id>.ron   where it was and when it went
//! ```
//!
//! Every move is a rename on one volume: atomic, and free whatever the
//! item's size. The info is written first, so a crash between the two
//! leaves an info with no item, which `sweep` drops; an item with no info is
//! kept and offered back under `Recovered/`, so nothing is lost silently.
//!
//! Pure file-system logic over a root path, so it is tested on a scratch
//! directory; the protocol is in `main.rs`.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{document, layout};

/// The items.
pub const ITEMS: &str = "state/trash/files";
/// One record per item.
pub const INFO: &str = "state/trash/info";
/// Where an item that lost its record is restored to.
const RECOVERED: &str = "Recovered";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotFound,
    InvalidPath,
    Collision,
    Io,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => Error::NotFound,
            _ => Error::Io,
        }
    }
}

/// What the record of an item says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Info {
    name: String,
    /// Relative to `files/`, the name included.
    original: String,
    /// Seconds since the Unix epoch.
    deleted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub original: String,
    pub deleted_at: i64,
    pub is_dir: bool,
    /// A file's bytes, a directory's entries.
    pub size: u64,
}

/// The Trash of one user root.
pub struct Trash {
    root: PathBuf,
    /// Makes ids unique within one nanosecond.
    counter: u64,
}

/// A path the Trash may take: what S2 accepts, but not Application Data or
/// an app's folder in it (S3.2b: those belong to the apps).
fn check(path: &str) -> Result<(), Error> {
    document::split(path).map_err(|_| Error::InvalidPath)?;
    let app_data = layout::APP_DATA.strip_prefix("files/").unwrap_or(layout::APP_DATA);
    match path.strip_prefix(app_data) {
        Some("") => Err(Error::InvalidPath),
        Some(rest) if rest.starts_with('/') && !rest[1..].contains('/') => Err(Error::InvalidPath),
        _ => Ok(()),
    }
}

/// An id is ours only if it has the shape we make: digits and one dash. It
/// is joined to a path, so nothing else is accepted.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_digit() || b == b'-')
        && id.bytes().filter(|&b| b == b'-').count() == 1
}

fn now() -> (i64, u128) {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (since.as_secs() as i64, since.as_nanos())
}

fn remove(path: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

impl Trash {
    /// Makes the Trash's folders if needed.
    pub fn open(root: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(root.join(ITEMS))?;
        std::fs::create_dir_all(root.join(INFO))?;
        Ok(Trash { root: root.to_path_buf(), counter: 0 })
    }

    fn item(&self, id: &str) -> PathBuf {
        self.root.join(ITEMS).join(id)
    }

    fn info(&self, id: &str) -> PathBuf {
        self.root.join(INFO).join(format!("{id}.ron"))
    }

    fn files(&self) -> PathBuf {
        self.root.join(layout::FILES)
    }

    /// Puts `files/<path>` in the Trash; its id.
    pub fn trash(&mut self, path: &str) -> Result<String, Error> {
        use std::io::Write as _;
        check(path)?;
        let from = self.files().join(path);
        std::fs::symlink_metadata(&from)?;
        let (secs, nanos) = now();
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let info = Info { name, original: path.to_string(), deleted_at: secs };
        let encoded = ron::to_string(&info).map_err(|_| Error::Io)?;
        // Claim a unique id atomically (`create_new`) so an unsynced/backstop
        // clock across restarts can never overwrite an existing trashed item.
        let id = loop {
            self.counter += 1;
            let candidate = format!("{nanos:039}-{}", self.counter);
            if self.item(&candidate).exists() {
                continue;
            }
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.info(&candidate))
            {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(encoded.as_bytes()) {
                        let _ = std::fs::remove_file(self.info(&candidate));
                        return Err(e.into());
                    }
                    break candidate;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        };
        if let Err(e) = std::fs::rename(&from, self.item(&id)) {
            let _ = std::fs::remove_file(self.info(&id));
            return Err(e.into());
        }
        Ok(id)
    }

    fn read_info(&self, id: &str) -> Option<Info> {
        ron::from_str(&std::fs::read_to_string(self.info(id)).ok()?).ok()
    }

    /// Every item, newest first.
    pub fn list(&self) -> Result<Vec<Entry>, Error> {
        let mut entries = Vec::new();
        for dirent in std::fs::read_dir(self.root.join(ITEMS))? {
            let dirent = dirent?;
            let Some(id) = dirent.file_name().to_str().map(String::from) else { continue };
            if !valid_id(&id) {
                continue;
            }
            let Some(info) = self.read_info(&id) else { continue };
            let meta = std::fs::symlink_metadata(dirent.path())?;
            let size = if meta.is_dir() {
                std::fs::read_dir(dirent.path()).map(|d| d.count() as u64).unwrap_or(0)
            } else {
                meta.len()
            };
            entries.push(Entry {
                id,
                name: info.name,
                original: info.original,
                deleted_at: info.deleted_at,
                is_dir: meta.is_dir(),
                size,
            });
        }
        entries.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(entries)
    }

    /// How many items there are.
    pub fn count(&self) -> u64 {
        std::fs::read_dir(self.root.join(ITEMS))
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_str().is_some_and(valid_id))
                    .count() as u64
            })
            .unwrap_or(0)
    }

    /// Puts the item back where it was, making missing folders on the way.
    pub fn restore(&mut self, id: &str) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(Error::NotFound);
        }
        let info = self.read_info(id).ok_or(Error::NotFound)?;
        check(&info.original).map_err(|_| Error::InvalidPath)?;
        let to = self.files().join(&info.original);
        if std::fs::symlink_metadata(&to).is_ok() {
            return Err(Error::Collision);
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(self.item(id), &to)?;
        let _ = std::fs::remove_file(self.info(id));
        Ok(())
    }

    /// Deletes the item for good.
    pub fn delete(&mut self, id: &str) -> Result<(), Error> {
        if !valid_id(id) {
            return Err(Error::NotFound);
        }
        remove(&self.item(id))?;
        let _ = std::fs::remove_file(self.info(id));
        Ok(())
    }

    /// Deletes every item for good. The first failure is returned after the
    /// rest have been tried.
    pub fn empty(&mut self) -> Result<(), Error> {
        let mut result = Ok(());
        for dirent in std::fs::read_dir(self.root.join(ITEMS))? {
            let id = dirent?.file_name().to_string_lossy().into_owned();
            if let Err(e) = remove(&self.item(&id))
                && result.is_ok()
            {
                result = Err(Error::from(e));
            }
        }
        for dirent in std::fs::read_dir(self.root.join(INFO))? {
            let _ = std::fs::remove_file(dirent?.path());
        }
        result
    }

    /// At start: records with no item are dropped; an item with no record
    /// gets one, so it can be restored (under `Recovered/`).
    pub fn sweep(&mut self) -> io::Result<(usize, usize)> {
        let (mut dropped, mut recovered) = (0, 0);
        for dirent in std::fs::read_dir(self.root.join(INFO))? {
            let path = dirent?.path();
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
            let is_record = path.extension().is_some_and(|e| e == "ron");
            if !is_record || !valid_id(&id) || !self.item(&id).exists() {
                std::fs::remove_file(&path)?;
                dropped += 1;
            }
        }
        for dirent in std::fs::read_dir(self.root.join(ITEMS))? {
            let dirent = dirent?;
            let name = dirent.file_name().to_string_lossy().into_owned();
            let id = if valid_id(&name) {
                if self.info(&name).exists() {
                    continue;
                }
                name
            } else {
                // Not a name this service makes: give it one.
                let id = loop {
                    self.counter += 1;
                    let candidate = format!("{:039}-{}", now().1, self.counter);
                    if !self.item(&candidate).exists() && !self.info(&candidate).exists() {
                        break candidate;
                    }
                };
                std::fs::rename(dirent.path(), self.item(&id))?;
                id
            };
            let info = Info {
                name: id.clone(),
                original: format!("{RECOVERED}/{id}"),
                deleted_at: now().0,
            };
            crate::layout::write_atomically(
                &self.info(&id),
                &ron::to_string(&info).map_err(io::Error::other)?,
            )?;
            recovered += 1;
        }
        Ok((dropped, recovered))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A user root with `files/` under the test's `/tmp`.
    fn scratch(name: &str) -> (PathBuf, Trash) {
        let root = PathBuf::from("/tmp").join(format!("trash-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("files/Music")).unwrap();
        let trash = Trash::open(&root).unwrap();
        (root, trash)
    }

    fn put(root: &Path, path: &str, text: &str) {
        let p = root.join("files").join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn a_file_goes_to_the_trash_and_comes_back() {
        let (root, mut t) = scratch("roundtrip");
        put(&root, "Music/a song.txt", "la");
        let id = t.trash("Music/a song.txt").unwrap();
        assert!(!root.join("files/Music/a song.txt").exists());
        let list = t.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].name, "a song.txt");
        assert_eq!(list[0].original, "Music/a song.txt");
        assert_eq!((list[0].is_dir, list[0].size), (false, 2));
        assert_eq!(t.count(), 1);
        t.restore(&id).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("files/Music/a song.txt")).unwrap(), "la");
        assert_eq!(t.count(), 0);
        assert!(t.list().unwrap().is_empty());
    }

    #[test]
    fn a_folder_moves_whole_and_counts_its_entries() {
        let (root, mut t) = scratch("folder");
        put(&root, "Notes/one.txt", "1");
        put(&root, "Notes/two.txt", "2");
        let id = t.trash("Notes").unwrap();
        let list = t.list().unwrap();
        assert_eq!((list[0].is_dir, list[0].size), (true, 2));
        assert!(root.join(ITEMS).join(&id).join("one.txt").exists());
    }

    #[test]
    fn names_are_never_part_of_the_id() {
        let (root, mut t) = scratch("names");
        let odd = "Music/-- é \u{202e}txt.exe, 100% (1).txt";
        put(&root, odd, "x");
        let id = t.trash(odd).unwrap();
        assert!(valid_id(&id), "{id}");
        assert_eq!(t.list().unwrap()[0].original, odd);
        t.restore(&id).unwrap();
        assert!(root.join("files").join(odd).exists());
    }

    #[test]
    fn newest_first() {
        let (root, mut t) = scratch("order");
        put(&root, "a", "a");
        put(&root, "b", "b");
        t.trash("a").unwrap();
        t.trash("b").unwrap();
        let names: Vec<_> = t.list().unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["b", "a"]);
    }

    #[test]
    fn restore_refuses_to_overwrite_and_makes_missing_folders() {
        let (root, mut t) = scratch("restore");
        put(&root, "Deep/er/x.txt", "old");
        let id = t.trash("Deep/er/x.txt").unwrap();
        put(&root, "Deep/er/x.txt", "new");
        assert_eq!(t.restore(&id), Err(Error::Collision));
        assert_eq!(std::fs::read_to_string(root.join("files/Deep/er/x.txt")).unwrap(), "new");
        std::fs::remove_dir_all(root.join("files/Deep")).unwrap();
        t.restore(&id).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("files/Deep/er/x.txt")).unwrap(), "old");
    }

    #[test]
    fn delete_and_empty_are_for_good() {
        let (root, mut t) = scratch("delete");
        put(&root, "a", "a");
        put(&root, "D/b", "b");
        put(&root, "c", "c");
        let a = t.trash("a").unwrap();
        t.trash("D").unwrap();
        t.trash("c").unwrap();
        t.delete(&a).unwrap();
        assert_eq!(t.count(), 2);
        assert_eq!(t.delete(&a), Err(Error::NotFound));
        t.empty().unwrap();
        assert_eq!(t.count(), 0);
        assert_eq!(std::fs::read_dir(root.join(INFO)).unwrap().count(), 0);
    }

    #[test]
    fn paths_and_ids_are_checked() {
        let (root, mut t) = scratch("checks");
        put(&root, "AppData/org.example/notes.txt", "n");
        for bad in
            ["", "/Music", "../state", "Music/../../x", "Music/", "AppData", "AppData/org.example"]
        {
            assert_eq!(t.trash(bad), Err(Error::InvalidPath), "{bad:?}");
        }
        // Inside an app's folder is the user's to trash.
        t.trash("AppData/org.example/notes.txt").unwrap();
        assert_eq!(t.trash("Music/missing"), Err(Error::NotFound));
        for bad in ["", "../info", "1/2", "abc-1", "1", "1-2-3"] {
            assert_eq!(t.restore(bad), Err(Error::NotFound), "{bad:?}");
            assert_eq!(t.delete(bad), Err(Error::NotFound), "{bad:?}");
        }
    }

    #[test]
    fn the_sweep_drops_orphan_records_and_recovers_orphan_items() {
        let (root, mut t) = scratch("sweep");
        put(&root, "a", "a");
        let id = t.trash("a").unwrap();
        // A crash after the record, before the rename.
        std::fs::write(t.info("5-1"), "garbage").unwrap();
        // An item whose record was lost, and one with a name we never make.
        std::fs::remove_file(t.info(&id)).unwrap();
        std::fs::write(root.join(ITEMS).join("stray name"), "s").unwrap();
        assert_eq!(t.sweep().unwrap(), (1, 2));
        let list = t.list().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|e| e.original.starts_with("Recovered/")));
        // Restorable.
        for e in list {
            t.restore(&e.id).unwrap();
        }
        assert_eq!(std::fs::read_dir(root.join("files/Recovered")).unwrap().count(), 2);
    }
}
