// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U0 phase 2: can a per-login user session that is a DYNAMIC child receive
//! the user volume by dynamic offer, and back its apps' storage with it?
//! See //src/camellia/documentation/u0_encrypted_volumes_spike.md §7.4.

mod common;

use anyhow::{Error, anyhow};
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_io as fio;
use std::path::{Path, PathBuf};

const USER_URL: &str = "#meta/cf_probe_user.cm";

/// Logout, as far as CF is concerned: the user session and everything in it
/// is destroyed.
async fn destroy_child(collection: &str, name: &str) -> Result<(), Error> {
    fuchsia_component::client::connect_to_protocol::<fcomponent::RealmMarker>()?
        .destroy_child(&fdecl::ChildRef { name: name.into(), collection: Some(collection.into()) })
        .await?
        .map_err(|e| anyhow!("DestroyChild({collection}:{name}) refused: {e:?}"))
}

fn from_volume(subdir: Option<&str>, rights: fio::Operations, target: &str) -> fdecl::Offer {
    fdecl::Offer::Directory(fdecl::OfferDirectory {
        source: Some(fdecl::Ref::Child(fdecl::ChildRef {
            name: "volume".into(),
            collection: None,
        })),
        source_name: Some("user_root".into()),
        target_name: Some(target.into()),
        rights: Some(rights),
        subdir: subdir.map(Into::into),
        dependency_type: Some(fdecl::DependencyType::Strong),
        availability: Some(fdecl::Availability::Required),
        ..Default::default()
    })
}

fn user_offers() -> Vec<fdecl::Offer> {
    vec![
        from_volume(None, fio::RW_STAR_DIR, "user_root"),
        from_volume(Some("files"), fio::R_STAR_DIR, "user_files_ro"),
    ]
}

fn find(dir: &Path, file: &str, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            find(&path, file, out);
        } else if path.file_name().is_some_and(|n| n == file) {
            out.push(path);
        }
    }
}

fn find_one(file: &str) -> PathBuf {
    let mut found = Vec::new();
    find(Path::new("/user_root/apps"), file, &mut found);
    assert_eq!(found.len(), 1, "{file} under /user_root/apps: {found:?}");
    found.remove(0)
}

#[fuchsia::test]
async fn user_volume_reaches_a_dynamic_user_session_and_backs_app_storage() -> Result<(), Error> {
    // Login 1.
    let exit = common::run_child("user", "user-1", USER_URL, user_offers()).await?;
    let report = std::fs::read_to_string("/user_root/report.txt")?;
    println!("user-1 (login 1) exit={exit:?}\n{report}");
    assert_eq!(exit, Some(0));
    assert!(!report.contains("FAIL"), "{report}");
    assert_eq!(std::fs::read_to_string("/user_root/from-user.txt")?, "from user");
    let hello = find_one("hello.txt");
    println!("app storage landed at {}", hello.display());
    assert_eq!(std::fs::read_to_string(&hello)?, "from app");

    // Logout: destroy the user session. Its app's storage is on the user
    // volume, so it must survive.
    destroy_child("user", "user-1").await?;
    assert!(hello.exists(), "app storage deleted with the user session");

    // Login 2: same user, fresh session; the app must find its state.
    let exit = common::run_child("user", "user-1", USER_URL, user_offers()).await?;
    println!("user-1 (login 2) exit={exit:?}");
    assert_eq!(exit, Some(0));
    let seen = find_one("seen.txt");
    assert_eq!(std::fs::read_to_string(&seen)?, "seen: from app");
    assert_eq!(seen.parent(), hello.parent(), "a new login moved the app's storage");
    destroy_child("user", "user-1").await?;
    Ok(())
}
