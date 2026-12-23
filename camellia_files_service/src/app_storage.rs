// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P3: an uninstalled app's folders (S0 section 4.6;
//! documentation/p3_store_per_account.md). The hidden one goes; the visible
//! one is kept, or deleted.
//!
//! P3b (p3b_store_hardening.md): kept documents go to
//! `files/AppData/Uninstalled/<name>`. Directly in Application Data, a folder
//! named like an app id would become that app's storage when it is installed,
//! and Files protects every folder there (the user could not delete it);
//! `Uninstalled` can never be an app id, and folders inside it are ordinary.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::layout;

#[derive(Debug, PartialEq, Eq)]
pub enum RemoveError {
    /// Not an app id, or not a folder name.
    Invalid,
    Io(io::ErrorKind),
}

impl From<io::Error> for RemoveError {
    fn from(e: io::Error) -> Self {
        RemoveError::Io(e.kind())
    }
}

/// Where kept documents go, in Application Data; never an app id.
pub const UNINSTALLED: &str = "Uninstalled";

/// A display name used as a folder name: one path segment, not hidden, and
/// not an app id.
fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && !name.starts_with('.')
        && name.len() <= 200
        && !name.contains(['/', '\\', '\0'])
        && name.chars().all(|c| !c.is_control())
        && !camellia_apps::is_app_id(name)
}

/// The first of `<base>/<name>`, `<base>/<name> (2)`, ... that does not exist.
fn free(base: &Path, name: &str) -> PathBuf {
    let first = base.join(name);
    if !first.exists() {
        return first;
    }
    (2..).map(|n| base.join(format!("{name} ({n})"))).find(|p| !p.exists()).expect("unbounded")
}

/// Removes `app_id`'s folders under `root`; returns where the documents went
/// when kept.
pub fn remove(
    root: &Path,
    app_id: &str,
    name: &str,
    keep_documents: bool,
) -> Result<Option<PathBuf>, RemoveError> {
    if !camellia_apps::is_app_id(app_id) || !valid_name(name) {
        return Err(RemoveError::Invalid);
    }
    let hidden = root.join(layout::APPS).join(app_id);
    if hidden.exists() {
        std::fs::remove_dir_all(&hidden)?;
    }
    let app_data = root.join(layout::APP_DATA);
    let visible = app_data.join(app_id);
    if !visible.exists() {
        return Ok(None);
    }
    if keep_documents {
        let uninstalled = app_data.join(UNINSTALLED);
        std::fs::create_dir_all(&uninstalled)?;
        let kept = free(&uninstalled, name.trim());
        std::fs::rename(&visible, &kept)?;
        Ok(Some(kept))
    } else {
        std::fs::remove_dir_all(&visible)?;
        Ok(None)
    }
}

/// M1: at most this many entries are walked in one app's two folders, for
/// at most `USAGE_MAX_TIME`; past either the walk stops with an error rather
/// than holding the caller (and the app host's queue behind it) for minutes.
pub const USAGE_MAX_ENTRIES: usize = 200_000;
pub const USAGE_MAX_TIME: Duration = Duration::from_secs(10);

/// How often (in entries) the walk reads the clock.
const CLOCK_EVERY: usize = 256;

/// M1 (m1_system_monitor.md §5.6): the bytes of file content in `app_id`'s
/// hidden folder and its visible one. A folder that does not exist holds 0,
/// and an entry that goes while it is walked (a running app's temporary
/// file) is skipped. Symbolic links are not followed.
pub fn usage(root: &Path, app_id: &str) -> Result<(u64, u64), RemoveError> {
    let limit = Limit { entries: USAGE_MAX_ENTRIES, until: Instant::now() + USAGE_MAX_TIME };
    usage_within(root, app_id, limit, &mut |_| {})
}

/// What one walk may spend.
struct Limit {
    entries: usize,
    until: Instant,
}

impl Limit {
    /// Spends one entry; an error once the entries or the time are spent.
    fn spend(&mut self) -> Result<(), RemoveError> {
        self.entries = self.entries.checked_sub(1).ok_or(RemoveError::Io(io::ErrorKind::Other))?;
        if self.entries % CLOCK_EVERY == 0 && Instant::now() >= self.until {
            return Err(RemoveError::Io(io::ErrorKind::TimedOut));
        }
        Ok(())
    }
}

/// `usage`, with its limit and a hook called with each entry's path before
/// it is examined (the tests remove the file there).
fn usage_within(
    root: &Path,
    app_id: &str,
    mut limit: Limit,
    before: &mut dyn FnMut(&Path),
) -> Result<(u64, u64), RemoveError> {
    if !camellia_apps::is_app_id(app_id) {
        return Err(RemoveError::Invalid);
    }
    let data = folder_bytes(&root.join(layout::APPS).join(app_id), &mut limit, before)?;
    let documents = folder_bytes(&root.join(layout::APP_DATA).join(app_id), &mut limit, before)?;
    Ok((data, documents))
}

/// `Ok(None)` for a thing that is not there (any more), else `r`'s value.
fn present<T>(r: io::Result<T>) -> Result<Option<T>, RemoveError> {
    match r {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The content bytes under `dir`, walked without recursion; each entry
/// spends one of `limit`.
fn folder_bytes(
    dir: &Path,
    limit: &mut Limit,
    before: &mut dyn FnMut(&Path),
) -> Result<u64, RemoveError> {
    let mut total = 0u64;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Some(entries) = present(std::fs::read_dir(&dir))? else { continue };
        for entry in entries {
            let Some(entry) = present(entry)? else { continue };
            limit.spend()?;
            before(&entry.path());
            let Some(kind) = present(entry.file_type())? else { continue };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                let Some(metadata) = present(entry.metadata())? else { continue };
                total = total.saturating_add(metadata.len());
            }
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "org.camelliadesktop.Sample";

    /// A user root with the app's two folders, under the test's `/tmp`.
    fn scratch(name: &str) -> PathBuf {
        let root = PathBuf::from("/tmp").join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(layout::APPS).join(ID)).unwrap();
        std::fs::write(root.join(layout::APPS).join(ID).join("state"), "x").unwrap();
        std::fs::create_dir_all(root.join(layout::APP_DATA).join(ID)).unwrap();
        std::fs::write(root.join(layout::APP_DATA).join(ID).join("note.txt"), "mine").unwrap();
        root
    }

    #[test]
    fn keep_moves_the_documents_under_the_apps_name() {
        let root = scratch("p3_keep");
        let kept = remove(&root, ID, "Sample", true).unwrap().unwrap();
        assert_eq!(kept, root.join(layout::APP_DATA).join(UNINSTALLED).join("Sample"));
        assert_eq!(std::fs::read_to_string(kept.join("note.txt")).unwrap(), "mine");
        assert!(!root.join(layout::APPS).join(ID).exists());
        assert!(!root.join(layout::APP_DATA).join(ID).exists());
    }

    #[test]
    fn keep_does_not_overwrite_a_folder_of_that_name() {
        let root = scratch("p3_taken");
        let uninstalled = root.join(layout::APP_DATA).join(UNINSTALLED);
        std::fs::create_dir_all(uninstalled.join("Sample")).unwrap();
        std::fs::create_dir_all(uninstalled.join("Sample (2)")).unwrap();
        let kept = remove(&root, ID, "Sample", true).unwrap().unwrap();
        assert_eq!(kept, uninstalled.join("Sample (3)"));
    }

    #[test]
    fn delete_removes_both() {
        let root = scratch("p3_delete");
        assert_eq!(remove(&root, ID, "Sample", false).unwrap(), None);
        assert!(!root.join(layout::APPS).join(ID).exists());
        assert!(!root.join(layout::APP_DATA).join(ID).exists());
        assert!(root.join(layout::APP_DATA).exists(), "Application Data itself stays");
    }

    #[test]
    fn missing_folders_are_not_an_error() {
        let root = PathBuf::from("/tmp/p3_missing");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(remove(&root, ID, "Sample", true), Ok(None));
    }

    #[test]
    fn usage_sums_each_folder_down_to_its_files() {
        let root = scratch("m1_usage");
        let docs = root.join(layout::APP_DATA).join(ID).join("deep").join("er");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("a.bin"), vec![0u8; 1000]).unwrap();
        // "x" (1) in the hidden folder; "mine" (4) + 1000 in the visible one.
        assert_eq!(usage(&root, ID), Ok((1, 1004)));
        // Another app's folder is not counted.
        let other = root.join(layout::APPS).join("org.camelliadesktop.Other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("big"), vec![0u8; 5000]).unwrap();
        assert_eq!(usage(&root, ID), Ok((1, 1004)));
    }

    #[test]
    fn usage_of_missing_folders_is_zero_and_a_bad_id_is_refused() {
        let root = PathBuf::from("/tmp/m1_usage_missing");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(usage(&root, ID), Ok((0, 0)));
        for id in ["..", "a/b", "", "org.cosmic.OpenDialogDemo"] {
            assert_eq!(usage(&root, id), Err(RemoveError::Invalid), "{id:?}");
        }
    }

    fn limit(entries: usize, time: Duration) -> Limit {
        Limit { entries, until: Instant::now() + time }
    }

    #[test]
    fn usage_stops_past_its_entry_budget() {
        let root = scratch("m1_usage_budget");
        let hour = Duration::from_secs(3600);
        // Two entries in all: the walk needs both.
        assert_eq!(usage_within(&root, ID, limit(2, hour), &mut |_| {}), Ok((1, 4)));
        let short = usage_within(&root, ID, limit(1, hour), &mut |_| {});
        assert_eq!(short, Err(RemoveError::Io(io::ErrorKind::Other)));
    }

    #[test]
    fn usage_stops_past_its_time() {
        let root = scratch("m1_usage_time");
        let many = root.join(layout::APPS).join(ID).join("many");
        std::fs::create_dir_all(&many).unwrap();
        for i in 0..CLOCK_EVERY {
            std::fs::write(many.join(i.to_string()), "").unwrap();
        }
        let late = usage_within(&root, ID, limit(USAGE_MAX_ENTRIES, Duration::ZERO), &mut |_| {});
        assert_eq!(late, Err(RemoveError::Io(io::ErrorKind::TimedOut)));
        let on_time =
            usage_within(&root, ID, limit(USAGE_MAX_ENTRIES, USAGE_MAX_TIME), &mut |_| {});
        assert_eq!(on_time, Ok((1, 4)));
    }

    #[test]
    fn a_file_that_goes_mid_walk_is_skipped() {
        let root = scratch("m1_usage_vanish");
        let gone = root.join(layout::APP_DATA).join(ID).join("temp.tmp");
        std::fs::write(&gone, vec![0u8; 500]).unwrap();
        let tmp = gone.clone();
        let mut remove = |path: &Path| {
            if path == tmp {
                std::fs::remove_file(path).unwrap();
            }
        };
        let walked = usage_within(&root, ID, limit(USAGE_MAX_ENTRIES, USAGE_MAX_TIME), &mut remove);
        assert_eq!(walked, Ok((1, 4)), "the rest still counts");
        assert!(!gone.exists());
    }

    #[test]
    fn nothing_outside_the_apps_folders_can_be_named() {
        let root = scratch("p3_invalid");
        for (id, name) in [
            ("..", "Sample"),
            ("a/b", "Sample"),
            ("", "Sample"),
            (ID, "../../escape"),
            (ID, ".hidden"),
            (ID, " "),
            (ID, "a/b"),
            // P3b: a name that is an app id could become that app's folder.
            (ID, "org.camelliadesktop.Files"),
            // Not a Camellia app id (an element name, but no prefix).
            ("org.cosmic.OpenDialogDemo", "Sample"),
        ] {
            assert_eq!(remove(&root, id, name, true), Err(RemoveError::Invalid), "{id:?} {name:?}");
        }
        assert!(root.join(layout::APPS).join(ID).exists(), "nothing was touched");
    }
}
