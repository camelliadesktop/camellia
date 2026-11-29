// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The user root's layout (S0 §4.1, S1 §2): what must exist before the
//! session's routes into it can resolve, and the standard folders, created
//! once each so a folder the user deleted stays deleted.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// Backs the apps' `data` storage: each app's hidden folder, `apps/<app id>`
/// (S3.2a).
pub const APPS: &str = "apps";
/// What the Files app shows.
pub const FILES: &str = "files";
/// Backs `#elements`' `documents` storage: each app's visible folder,
/// `files/AppData/<app id>` (S3.2a), shown as "Application Data".
pub const APP_DATA: &str = "files/AppData";
/// Shell state: the record below, and staging.
pub const STATE: &str = "state";
/// S2: Open With temporary files, one directory per document. Emptied at
/// every start (S0 §4.5).
pub const STAGING: &str = "state/staging";
/// Which standard folders this service has created.
pub const RECORD: &str = "state/files.ron";

/// Shared with every app read-only, written only by the Files app. On-disk
/// names are fixed; display names are the Files app's business.
pub const STANDARD_FOLDERS: [&str; 3] = ["Music", "Pictures", "Videos"];

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    /// Standard folders created at some point, by on-disk name.
    created: Vec<String>,
}

/// Empties `state/staging/`: temporary files of documents from a previous
/// run, which no app can reach any more.
pub fn sweep_staging(root: &Path) -> io::Result<()> {
    let staging = root.join(STAGING);
    match std::fs::remove_dir_all(&staging) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    std::fs::create_dir_all(&staging)
}

/// Ensures the layout under `root` and returns the standard folders created
/// by this call. The structural directories are always ensured, since routes
/// depend on them; a standard folder only if it has never been created. An
/// unreadable record counts as empty, so a damaged one recreates the folders
/// rather than leaving the user without them.
pub fn ensure(root: &Path) -> io::Result<Vec<String>> {
    for dir in [APPS, FILES, APP_DATA, STATE] {
        std::fs::create_dir_all(root.join(dir))?;
    }
    let record_path = root.join(RECORD);
    let mut record = std::fs::read_to_string(&record_path)
        .ok()
        .and_then(|text| ron::from_str::<Record>(&text).ok())
        .unwrap_or_default();

    let mut created = Vec::new();
    for folder in STANDARD_FOLDERS {
        if record.created.iter().any(|c| c == folder) {
            continue;
        }
        std::fs::create_dir_all(root.join(FILES).join(folder))?;
        record.created.push(folder.to_string());
        created.push(folder.to_string());
    }
    if !created.is_empty() {
        write_atomically(&record_path, &ron::to_string(&record).map_err(io::Error::other)?)?;
    }
    Ok(created)
}

/// S3.2a: moves app folders from CF's layout, `<base>/<collection>:<id>:0/data`,
/// to `<base>/<id>` (s3_file_chooser.md §4.10), under both storage roots, and
/// returns what moved. One Fxfs rename each, so a crash leaves a folder in
/// one place or the other; the next start finishes the job. A clash (both
/// exist) is left alone and logged: never merged.
pub fn migrate_app_folders(root: &Path) -> io::Result<Vec<String>> {
    let mut moved = Vec::new();
    for base in [APPS, APP_DATA] {
        let base = root.join(base);
        for entry in std::fs::read_dir(&base)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(crate::app_folders::app_id) else {
                continue;
            };
            let old = entry.path();
            let new = base.join(id);
            if old.join("data").is_dir() {
                if new.exists() {
                    log::warn!(
                        "S3.2a: both {} and {} exist; left alone",
                        old.display(),
                        new.display()
                    );
                    continue;
                }
                std::fs::rename(old.join("data"), &new)?;
                moved.push(format!("{}/{id}", base.strip_prefix(root).unwrap_or(&base).display()));
            }
            // The moniker level, now empty; kept if anything else is in it.
            if let Err(e) = std::fs::remove_dir(&old) {
                log::warn!("S3.2a: {} not removed: {e}", old.display());
            }
        }
    }
    Ok(moved)
}

/// A crash leaves either the old record or the new one, never half of one.
pub(crate) fn write_atomically(path: &Path, contents: &str) -> io::Result<()> {
    let tmp = path.with_extension("ron.tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh directory under the test's `/tmp` (meta/unittests.cml).
    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from("/tmp").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn first_start_creates_everything_and_records_it() {
        let root = scratch("first");
        assert_eq!(ensure(&root).unwrap(), STANDARD_FOLDERS.map(String::from).to_vec());
        for dir in [APPS, FILES, APP_DATA, STATE, "files/Music", "files/Pictures", "files/Videos"] {
            assert!(root.join(dir).is_dir(), "{dir}");
        }
        let record: Record =
            ron::from_str(&std::fs::read_to_string(root.join(RECORD)).unwrap()).unwrap();
        assert_eq!(record.created, STANDARD_FOLDERS.map(String::from).to_vec());
        assert!(!root.join("state/files.ron.tmp").exists(), "the temporary record is renamed away");
    }

    #[test]
    fn a_second_start_creates_nothing() {
        let root = scratch("second");
        ensure(&root).unwrap();
        assert_eq!(ensure(&root).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_deleted_standard_folder_stays_deleted() {
        let root = scratch("deleted");
        ensure(&root).unwrap();
        std::fs::remove_dir(root.join("files/Music")).unwrap();
        assert_eq!(ensure(&root).unwrap(), Vec::<String>::new());
        assert!(!root.join("files/Music").exists());
        assert!(root.join("files/Pictures").is_dir());
    }

    #[test]
    fn structural_directories_are_always_restored() {
        let root = scratch("structural");
        ensure(&root).unwrap();
        std::fs::remove_dir(root.join(APP_DATA)).unwrap();
        ensure(&root).unwrap();
        assert!(root.join(APP_DATA).is_dir(), "a route depends on it");
    }

    #[test]
    fn a_damaged_record_recreates_the_folders() {
        let root = scratch("damaged");
        ensure(&root).unwrap();
        std::fs::remove_dir(root.join("files/Videos")).unwrap();
        std::fs::write(root.join(RECORD), "not ron").unwrap();
        assert_eq!(ensure(&root).unwrap(), STANDARD_FOLDERS.map(String::from).to_vec());
        assert!(root.join("files/Videos").is_dir());
    }

    #[test]
    fn existing_folders_and_their_files_are_kept() {
        let root = scratch("existing");
        std::fs::create_dir_all(root.join("files/Music")).unwrap();
        std::fs::write(root.join("files/Music/song.ogg"), "x").unwrap();
        ensure(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("files/Music/song.ogg")).unwrap(), "x");
    }

    #[test]
    fn app_folders_move_out_of_the_cf_layout() {
        let root = scratch("migrate");
        ensure(&root).unwrap();
        for base in [APPS, APP_DATA] {
            let old = root.join(base).join("elements:org.x.Hello:0/data");
            std::fs::create_dir_all(old.join("sub")).unwrap();
            std::fs::write(old.join("sub/a.txt"), base).unwrap();
        }
        std::fs::create_dir_all(root.join(APPS).join("files_app:org.x.Files:0/data")).unwrap();
        let mut moved = migrate_app_folders(&root).unwrap();
        moved.sort();
        assert_eq!(moved, ["apps/org.x.Files", "apps/org.x.Hello", "files/AppData/org.x.Hello"]);
        for base in [APPS, APP_DATA] {
            assert_eq!(
                std::fs::read_to_string(root.join(base).join("org.x.Hello/sub/a.txt")).unwrap(),
                base
            );
            assert!(!root.join(base).join("elements:org.x.Hello:0").exists(), "{base}");
        }
        assert!(root.join(APPS).join("org.x.Files").is_dir());
        // A second start moves nothing.
        assert_eq!(migrate_app_folders(&root).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_clash_is_left_alone() {
        let root = scratch("clash");
        ensure(&root).unwrap();
        let base = root.join(APP_DATA);
        std::fs::create_dir_all(base.join("elements:org.x.A:0/data")).unwrap();
        std::fs::write(base.join("elements:org.x.A:0/data/old.txt"), "old").unwrap();
        std::fs::create_dir_all(base.join("org.x.A")).unwrap();
        std::fs::write(base.join("org.x.A/new.txt"), "new").unwrap();
        assert_eq!(migrate_app_folders(&root).unwrap(), Vec::<String>::new());
        assert_eq!(
            std::fs::read_to_string(base.join("elements:org.x.A:0/data/old.txt")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read_to_string(base.join("org.x.A/new.txt")).unwrap(), "new");
    }

    #[test]
    fn user_folders_and_new_layout_folders_are_untouched() {
        let root = scratch("untouched");
        ensure(&root).unwrap();
        let base = root.join(APP_DATA);
        std::fs::create_dir_all(base.join("org.x.B")).unwrap();
        std::fs::create_dir_all(base.join("Mine:stuff")).unwrap();
        assert_eq!(migrate_app_folders(&root).unwrap(), Vec::<String>::new());
        assert!(base.join("org.x.B").is_dir() && base.join("Mine:stuff").is_dir());
    }

    #[test]
    fn staging_is_emptied_at_start() {
        let root = scratch("staging");
        std::fs::create_dir_all(root.join(STAGING).join("3")).unwrap();
        std::fs::write(root.join(STAGING).join("3/x.tmp"), "left over").unwrap();
        sweep_staging(&root).unwrap();
        assert!(root.join(STAGING).is_dir());
        assert_eq!(std::fs::read_dir(root.join(STAGING)).unwrap().count(), 0);
        // And on a first start, when there is none.
        let fresh = scratch("staging_fresh");
        sweep_staging(&fresh).unwrap();
        assert!(fresh.join(STAGING).is_dir());
    }
}
