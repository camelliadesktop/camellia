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
