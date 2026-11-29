// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S1: the real `camellia_files_service`, wired as camellia_session wires it,
//! gives each app a hidden and a visible folder of its own and the media
//! folders read-only. See //src/camellia/documentation/s1_files_service.md.

use anyhow::{Error, anyhow, bail};
use fidl::endpoints::create_proxy;
use fidl_camellia_files as ffiles;
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use futures::TryStreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const PROBE_URL: &str = "#meta/files_probe_app.cm";
const COLLECTION: &str = "elements";

fn realm() -> Result<fcomponent::RealmProxy, Error> {
    Ok(fuchsia_component::client::connect_to_protocol::<fcomponent::RealmMarker>()?)
}

/// Launches the probe as `elements:<name>` and waits for it to exit.
async fn run(name: &str) -> Result<(), Error> {
    let (controller, controller_server) = create_proxy::<fcomponent::ControllerMarker>();
    realm()?
        .create_child(
            &fdecl::CollectionRef { name: COLLECTION.into() },
            &fdecl::Child {
                name: Some(name.into()),
                url: Some(PROBE_URL.into()),
                startup: Some(fdecl::StartupMode::Lazy),
                ..Default::default()
            },
            fcomponent::CreateChildArgs {
                controller: Some(controller_server),
                ..Default::default()
            },
        )
        .await?
        .map_err(|e| anyhow!("CreateChild({name}) refused: {e:?}"))?;
    let (execution, execution_server) = create_proxy::<fcomponent::ExecutionControllerMarker>();
    controller
        .start(fcomponent::StartChildArgs::default(), execution_server)
        .await?
        .map_err(|e| anyhow!("Start({name}) refused: {e:?}"))?;
    let mut events = execution.take_event_stream();
    while let Some(event) = events.try_next().await? {
        if let fcomponent::ExecutionControllerEvent::OnStop { stopped_payload } = event {
            if stopped_payload.exit_code != Some(0) {
                bail!("{name} exited with {:?}", stopped_payload.exit_code);
            }
            return Ok(());
        }
    }
    bail!("{name}: ExecutionController closed without OnStop")
}

/// Quitting the app: its component is destroyed, as the app host does.
async fn destroy(name: &str) -> Result<(), Error> {
    realm()?
        .destroy_child(&fdecl::ChildRef { name: name.into(), collection: Some(COLLECTION.into()) })
        .await?
        .map_err(|e| anyhow!("DestroyChild({name}) refused: {e:?}"))
}

/// The app's folder under one of the storage roots: named by the app's
/// element name, its app id (S3.2a, s3_file_chooser.md §4.10), with none of
/// CF's moniker levels (`elements:<name>:0/data`) on disk.
fn app_dir(storage_root: &str, name: &str) -> Result<PathBuf, Error> {
    let root = Path::new("/user_root").join(storage_root);
    let dir = root.join(name);
    if !dir.is_dir() {
        bail!("no {}", dir.display());
    }
    let moniker_levels: Vec<String> = std::fs::read_dir(&root)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(':'))
        .collect();
    if !moniker_levels.is_empty() {
        bail!("CF's layout under {}: {moniker_levels:?}", root.display());
    }
    Ok(dir)
}

fn report(name: &str) -> Result<HashMap<String, String>, Error> {
    let text = std::fs::read_to_string(app_dir("files/AppData", name)?.join("report.txt"))?;
    println!("{name}:\n{text}");
    Ok(text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect())
}

#[fuchsia::test]
async fn each_app_gets_its_own_folders_and_the_media_read_only() -> Result<(), Error> {
    // Opening the user root starts the service, which lays it out first.
    for dir in ["apps", "files/AppData", "files/Music", "files/Pictures", "files/Videos", "state"] {
        assert!(Path::new("/user_root").join(dir).is_dir(), "{dir} missing from the layout");
    }
    assert!(Path::new("/user_root/state/files.ron").is_file(), "the creation record");
    // The Files app's job, done here by hand.
    std::fs::write("/user_root/files/Music/song.ogg", "music")?;

    // App A, first launch: empty folders, the shared music visible, read-only.
    run("a").await?;
    let a = report("a")?;
    assert_eq!(a["data_before"], "");
    assert_eq!(a["documents_before"], "");
    assert_eq!(a["music"], "song.ogg");
    assert_eq!(a["pictures"], "");
    assert!(a["music_write"].starts_with("refused"), "{}", a["music_write"]);
    assert_eq!(a["user_root_visible"], "false", "no app is given the user root");
    assert!(!Path::new("/user_root/files/Music/from-app.txt").exists());

    // App B sees none of A's files, in either folder.
    run("b").await?;
    let b = report("b")?;
    assert_eq!(b["data_before"], "", "B sees A's hidden folder");
    assert_eq!(b["documents_before"], "", "B sees A's visible folder");

    // The folders are where S0 says: hidden under apps/, visible under
    // files/AppData/, one each, named by the app id.
    assert_eq!(std::fs::read_to_string(app_dir("apps", "a")?.join("mine.txt"))?, "hidden");
    assert_eq!(
        std::fs::read_to_string(app_dir("files/AppData", "a")?.join("mine.txt"))?,
        "visible"
    );
    assert_ne!(app_dir("apps", "a")?, app_dir("apps", "b")?);

    // A quits and is launched again under the same name: same folders.
    destroy("a").await?;
    run("a").await?;
    let again = report("a")?;
    assert_eq!(again["data_before"], "mine.txt");
    assert_eq!(again["documents_before"], "mine.txt,report.txt");

    destroy("a").await?;
    destroy("b").await?;
    Ok(())
}

/// The report the checker wrote for `case`.
fn checked(case: &str) -> Result<HashMap<String, String>, Error> {
    let text = std::fs::read_to_string(format!("/reports/{case}"))?;
    println!("{case}:\n{text}");
    Ok(text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect())
}

#[fuchsia::test]
async fn a_document_gives_one_file_and_both_ways_of_saving_work() -> Result<(), Error> {
    let open_with = fuchsia_component::client::connect_to_protocol::<ffiles::OpenWithMarker>()?;
    std::fs::create_dir_all("/user_root/files/Notes")?;
    std::fs::write("/user_root/files/Notes/a.txt", "original")?;
    std::fs::write("/user_root/files/Notes/neighbour.txt", "not given")?;

    // Editable.
    open_with
        .open(&["Notes/a.txt".to_string()], "check.rw", true)
        .await?
        .map_err(|e| anyhow!("OpenWith rw: {e:?}"))?;
    let r = checked("check.rw")?;
    assert_eq!(r["writable"], "true");
    assert_eq!(r["listing"], "a.txt", "only the file, not its neighbours");
    assert_eq!(r["read"], "original");
    assert_eq!(r["in_place"], "ok");
    assert_eq!(r["after_in_place"], "saved in place");
    assert_eq!(r["tmp_write"], "ok");
    assert_eq!(r["listing_with_tmp"], "a.txt,a.txt.tmp");
    assert_eq!(r["rename"], "ok");
    assert_eq!(r["listing_after_rename"], "a.txt");
    assert_eq!(r["after_rename"], "saved by rename");
    assert_eq!(r["unlink_tmp"], "ok");
    for refused in ["rename_away", "unlink_name", "mkdir", "deeper", "parent", "parent_sibling"] {
        assert!(r[refused].starts_with("refused"), "{refused}: {}", r[refused]);
    }
    assert_eq!(r["still"], "saved by rename");
    // The user's file has the saved contents; nothing landed beside it.
    assert_eq!(std::fs::read_to_string("/user_root/files/Notes/a.txt")?, "saved by rename");
    let mut notes: Vec<String> = std::fs::read_dir("/user_root/files/Notes")?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    notes.sort();
    assert_eq!(notes, ["a.txt", "neighbour.txt"]);
    assert_eq!(std::fs::read_to_string("/user_root/files/Notes/neighbour.txt")?, "not given");

    // Read-only.
    open_with
        .open(&["Notes/a.txt".to_string()], "check.ro", false)
        .await?
        .map_err(|e| anyhow!("OpenWith ro: {e:?}"))?;
    let r = checked("check.ro")?;
    assert_eq!(r["writable"], "false");
    assert_eq!(r["read"], "saved by rename");
    assert!(r["write"].starts_with("refused"), "{}", r["write"]);
    assert!(r["create"].starts_with("refused"), "{}", r["create"]);
    assert_eq!(std::fs::read_to_string("/user_root/files/Notes/a.txt")?, "saved by rename");

    // Paths that do not name a file under files/.
    assert_eq!(
        open_with.open(&["../state/files.ron".to_string()], "check.rw", true).await?,
        Err(ffiles::OpenWithError::InvalidPath)
    );
    assert_eq!(
        open_with.open(&["Notes/missing.txt".to_string()], "check.rw", true).await?,
        Err(ffiles::OpenWithError::NotFound)
    );
    assert_eq!(
        open_with.open(&["Notes".to_string()], "check.rw", true).await?,
        Err(ffiles::OpenWithError::NotFound),
        "a folder is not a file"
    );
    Ok(())
}

/// Every entry of a Trash listing, page by page.
async fn list_all(trash: &ffiles::TrashProxy) -> Result<Vec<ffiles::TrashEntry>, Error> {
    let (iterator, server) = create_proxy::<ffiles::TrashIteratorMarker>();
    trash.list(server)?;
    let (mut all, mut pages) = (Vec::new(), 0);
    loop {
        let page = iterator.get_next().await?;
        if page.is_empty() {
            break;
        }
        pages += 1;
        all.extend(page);
    }
    assert!(pages >= 1 || all.is_empty());
    Ok(all)
}

/// S6a: the Trash over its protocol: a move takes the item out of `files/`,
/// the listing pages, the count is a hanging get, the items are visible
/// read-only, restore puts it back, and empty deletes for good.
#[fuchsia::test]
async fn the_trash_moves_lists_watches_restores_and_empties() -> Result<(), Error> {
    let trash = fuchsia_component::client::connect_to_protocol::<ffiles::TrashMarker>()?;
    std::fs::create_dir_all("/user_root/files/Bin")?;
    // Long names, so the listing needs more than one 32 KiB page.
    let names: Vec<String> = (0..40).map(|i| format!("{i:03}-{}.txt", "n".repeat(240))).collect();
    for name in &names {
        std::fs::write(format!("/user_root/files/Bin/{name}"), "x")?;
    }

    // The count answers at once, then waits for a change.
    assert_eq!(trash.watch_count().await?, 0);
    let watch = trash.watch_count();

    let paths: Vec<String> = names.iter().map(|n| format!("Bin/{n}")).collect();
    let mut asked = paths.clone();
    asked.push("../state/files.ron".into());
    asked.push("Bin/missing.txt".into());
    let results = trash.r#move(&asked).await?;
    assert_eq!(results.len(), 42);
    assert!(results[..40].iter().all(|r| matches!(r, ffiles::TrashResult::Id(_))));
    assert_eq!(results[40], ffiles::TrashResult::Error(ffiles::TrashError::InvalidPath));
    assert_eq!(results[41], ffiles::TrashResult::Error(ffiles::TrashError::NotFound));
    assert_eq!(watch.await?, 40);
    assert_eq!(std::fs::read_dir("/user_root/files/Bin")?.count(), 0);

    let entries = list_all(&trash).await?;
    assert_eq!(entries.len(), 40);
    let newest = &entries[0];
    assert_eq!(newest.original.as_deref(), Some(paths[39].as_str()));
    assert_eq!(newest.kind, Some(ffiles::TrashItemKind::File));
    assert_eq!(newest.size, Some(1));

    // The items are there to look at, not to change.
    let id = newest.id.clone().unwrap();
    assert_eq!(std::fs::read_to_string(format!("/trash/{id}"))?, "x");
    assert!(std::fs::write(format!("/trash/{id}"), "changed").is_err());

    let restored = trash.restore(&[id.clone(), "1-1".into()]).await?;
    assert_eq!(restored[0], ffiles::TrashResult::Id(id));
    assert_eq!(restored[1], ffiles::TrashResult::Error(ffiles::TrashError::NotFound));
    assert_eq!(std::fs::read_to_string(format!("/user_root/files/{}", paths[39]))?, "x");
    assert_eq!(trash.watch_count().await?, 39);

    trash.empty().await?;
    assert_eq!(trash.watch_count().await?, 0);
    assert!(list_all(&trash).await?.is_empty());
    assert_eq!(std::fs::read_dir("/user_root/state/trash/info")?.count(), 0);
    Ok(())
}
