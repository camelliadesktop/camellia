// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P1a step 2: the real `camellia_app_host` and `element_manager`, routed as
//! camellia_session routes them, start each app once by its app id, bring a
//! running one forward, and coalesce launches within Dt (1000 ms, the
//! packaged `launch_coalesce_ms`). See
//! //src/camellia/documentation/p1a_app_identity.md §9.5.

use anyhow::{Error, anyhow};
use fidl::endpoints::create_proxy;
use fidl_camellia_apps as fapps;
use fidl_camellia_files as ffiles;
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_io as fio;
use fuchsia_component::client::connect_to_protocol;
use std::time::Duration;

const A: &str = "org.camelliadesktop.ProbeA";
const B: &str = "org.camelliadesktop.ProbeB";
/// Longer than the packaged Dt.
const PAST_DT: Duration = Duration::from_millis(1200);

fn launcher() -> Result<fapps::LauncherProxy, Error> {
    Ok(connect_to_protocol::<fapps::LauncherMarker>()?)
}

/// The names of the children in `elements`.
const USER_LAYER_URL: &str = "#meta/test_user_layer.cm";

fn user_layer_ref() -> fdecl::ChildRef {
    fdecl::ChildRef { name: "session".into(), collection: Some("user".into()) }
}

/// U4: someone is logged in -- the user layer exists. Idempotent.
async fn log_in() -> Result<(), Error> {
    let realm = connect_to_protocol::<fcomponent::RealmMarker>()?;
    let created = realm
        .create_child(
            &fdecl::CollectionRef { name: "user".into() },
            &fdecl::Child {
                name: Some("session".into()),
                url: Some(USER_LAYER_URL.into()),
                startup: Some(fdecl::StartupMode::Lazy),
                ..Default::default()
            },
            fcomponent::CreateChildArgs::default(),
        )
        .await?;
    match created {
        Ok(()) | Err(fcomponent::Error::InstanceAlreadyExists) => Ok(()),
        Err(e) => Err(anyhow!("CreateChild(user:session): {e:?}")),
    }
}

/// U4: nobody is logged in -- the user layer and every app in it go.
async fn log_out() -> Result<(), Error> {
    let realm = connect_to_protocol::<fcomponent::RealmMarker>()?;
    match realm.destroy_child(&user_layer_ref()).await? {
        Ok(()) | Err(fcomponent::Error::InstanceNotFound) => Ok(()),
        Err(e) => Err(anyhow!("DestroyChild(user:session): {e:?}")),
    }
}

/// The apps running in the user layer.
async fn elements() -> Result<Vec<String>, Error> {
    let session = connect_to_protocol::<fcomponent::RealmMarker>()?;
    let (layer, server) = create_proxy::<fio::DirectoryMarker>();
    session.open_exposed_dir(&user_layer_ref(), server).await?.map_err(|e| anyhow!("{e:?}"))?;
    let realm = fuchsia_component::client::connect_to_protocol_at_dir_root::<
        fcomponent::RealmMarker,
    >(&layer)?;
    let (iterator, server) = create_proxy::<fcomponent::ChildIteratorMarker>();
    realm
        .list_children(&fdecl::CollectionRef { name: "elements".into() }, server)
        .await?
        .map_err(|e| anyhow!("ListChildren: {e:?}"))?;
    let mut names = Vec::new();
    loop {
        let batch = iterator.next().await?;
        if batch.is_empty() {
            break;
        }
        names.extend(batch.into_iter().map(|c| c.name));
    }
    names.sort();
    Ok(names)
}

/// What the fake WM was asked to bring forward, in order.
fn activations() -> Vec<String> {
    std::fs::read_to_string("/activations/log")
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

async fn sleep(d: Duration) {
    fuchsia_async::Timer::new(fuchsia_async::MonotonicInstant::after(d.into())).await;
}

#[fuchsia::test]
async fn launches_once_per_app_and_brings_a_running_app_forward() -> Result<(), Error> {
    log_in().await?;
    let launcher = launcher()?;
    // The log is the realm's: other tests write to it too.
    let before = activations().len();
    let activations = || activations().split_off(before);

    // First launch: the element is named with the app id.
    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A): {e:?}"))?;
    assert_eq!(elements().await?, [A]);
    assert!(activations().is_empty(), "a fresh launch is not an activation");

    // Three launches at once (a triple click): one element, one answer, no
    // activation -- they joined the launch in flight.
    let (r1, r2, r3) = futures::join!(launcher.launch(B), launcher.launch(B), launcher.launch(B));
    for r in [r1, r2, r3] {
        r?.map_err(|e| anyhow!("Launch(B): {e:?}"))?;
    }
    assert_eq!(elements().await?, [A, B]);
    assert!(activations().is_empty(), "joined launches are answered by the first");

    // Within Dt of B's launch: still joined, not brought forward.
    launcher.launch(B).await?.map_err(|e| anyhow!("Launch(B) again: {e:?}"))?;
    assert!(activations().is_empty());

    // After Dt, launching a running app brings it forward, and starts nothing.
    sleep(PAST_DT).await;
    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A) running: {e:?}"))?;
    assert_eq!(activations(), [A]);
    assert_eq!(elements().await?.len(), 2);

    // Not apps: an unknown id and a `camellia:` verb. A bad URL fails.
    assert_eq!(
        launcher.launch("org.camelliadesktop.Nope").await?,
        Err(fapps::LaunchError::UnknownApp)
    );
    assert_eq!(
        launcher.launch("org.camelliadesktop.Settings").await?,
        Err(fapps::LaunchError::UnknownApp)
    );
    assert_eq!(
        launcher.launch("org.camelliadesktop.Broken").await?,
        Err(fapps::LaunchError::Failed)
    );
    assert_eq!(elements().await?.len(), 2, "failures leave nothing behind");
    sleep(PAST_DT).await;
    assert_eq!(
        launcher.launch("org.camelliadesktop.Broken").await?,
        Err(fapps::LaunchError::Failed),
        "a second attempt fails the same way, not 'already running'"
    );

    // Quitting is the WM closing the element's view, which element_manager
    // turns into destroying the child; there is no view here, so quit and
    // relaunch are checked on device (destroying the child behind
    // element_manager's back is not a path the session has).
    Ok(())
}

/// A document over a directory of our own (its contents do not matter here:
/// the files service's tests cover what a document is).
/// New Window: another instance is an element of its own; launching brings
/// the app forward while any instance is left; Quit and Force Quit end all.
#[fuchsia::test]
async fn another_instance_is_the_same_app() -> Result<(), Error> {
    log_in().await?;
    let launcher = launcher()?;
    let second = format!("{A}.2");
    let third = format!("{A}.3");

    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A): {e:?}"))?;
    // Two at once take two numbers.
    let (r1, r2) =
        futures::join!(launcher.launch_another(A, ""), launcher.launch_another(A, "file:///x"));
    for r in [r1, r2] {
        r?.map_err(|e| anyhow!("LaunchAnother(A): {e:?}"))?;
    }
    assert_eq!(elements().await?, [A, &second, &third]);
    assert_eq!(
        launcher.launch_another("org.camelliadesktop.NoSuchApp", "").await?,
        Err(fapps::LaunchError::UnknownApp)
    );

    // The app is still running when only another instance is left.
    let control = connect_to_protocol::<fapps::AppControlMarker>()?;
    let manager = connect_to_protocol::<fidl_fuchsia_element::ManagerMarker>()?;
    manager.remove_element(A).await?.map_err(|e| anyhow!("RemoveElement(A): {e:?}"))?;
    while elements().await?.iter().any(|n| n == A) {
        sleep(Duration::from_millis(50)).await;
    }
    sleep(PAST_DT).await;
    let before = activations().len();
    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A) running: {e:?}"))?;
    assert_eq!(activations().len(), before + 1);
    assert_eq!(elements().await?, [second, third]);

    // Quit ends every one, and one asked for meanwhile: started before it, or
    // not at all.
    let (quit, _) = futures::join!(control.quit(A), launcher.launch_another(A, ""));
    assert_eq!(quit?, Ok(false));
    assert!(elements().await?.is_empty());
    log_out().await
}

fn document(name: &str) -> Result<ffiles::Document, Error> {
    let dir = fuchsia_fs::directory::open_in_namespace("/pkg", fio::PERM_READABLE)?;
    Ok(ffiles::Document {
        name: Some(name.to_string()),
        directory: Some(fidl::endpoints::ClientEnd::new(
            fidl::endpoints::Proxy::into_channel(dir).expect("sole owner").into_zx_channel(),
        )),
        writable: Some(false),
        ..Default::default()
    })
}

#[fuchsia::test]
async fn open_hands_documents_to_an_app_that_opens_files() -> Result<(), Error> {
    log_in().await?;
    let launcher = launcher()?;
    const HANDLER: &str = "org.camelliadesktop.Handler";

    // Not running: started, then given both documents in one call.
    launcher
        .open(HANDLER, vec![document("a.txt")?, document("b.txt")?])
        .await?
        .map_err(|e| anyhow!("Open(Handler): {e:?}"))?;
    assert!(elements().await?.contains(&HANDLER.to_string()));
    assert_eq!(std::fs::read_to_string("/reports/handled")?, "a.txt\nb.txt\n");

    // Running: given another, and brought forward.
    launcher
        .open(HANDLER, vec![document("c.txt")?])
        .await?
        .map_err(|e| anyhow!("Open(Handler) again: {e:?}"))?;
    assert_eq!(std::fs::read_to_string("/reports/handled")?, "a.txt\nb.txt\nc.txt\n");
    assert!(activations().contains(&HANDLER.to_string()));

    // An app that does not open files, and one that is not an app.
    assert_eq!(
        launcher.open("org.camelliadesktop.ProbeB", vec![document("x.txt")?]).await?,
        Err(fapps::OpenError::NoHandler)
    );
    assert_eq!(
        launcher.open("org.camelliadesktop.Nope", vec![document("x.txt")?]).await?,
        Err(fapps::OpenError::UnknownApp)
    );
    Ok(())
}

#[fuchsia::test]
async fn nothing_launches_with_nobody_logged_in_and_a_new_login_starts_clean() -> Result<(), Error>
{
    log_out().await?;
    let launcher = launcher()?;
    assert_eq!(launcher.launch(A).await?, Err(fapps::LaunchError::NotLoggedIn));
    assert_eq!(
        launcher.open(A, vec![document("x.txt")?]).await?,
        Err(fapps::OpenError::NotLoggedIn)
    );
    // An unknown id is still unknown: the library is answered first.
    assert_eq!(
        launcher.launch("org.camelliadesktop.Nope").await?,
        Err(fapps::LaunchError::UnknownApp)
    );

    log_in().await?;
    sleep(PAST_DT).await;
    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A) after login: {e:?}"))?;
    assert_eq!(elements().await?, [A], "only what this login launched");

    // The session's `fuchsia.element.Manager` (`ffx session add`) reaches
    // the user layer's element_manager through the app host.
    let manager = connect_to_protocol::<fidl_fuchsia_element::ManagerMarker>()?;
    let spec = fidl_fuchsia_element::Spec {
        component_url: Some("#meta/app_probe.cm".into()),
        annotations: Some(vec![fidl_fuchsia_element::Annotation {
            key: fidl_fuchsia_element::AnnotationKey {
                namespace: fidl_fuchsia_element::MANAGER_NAMESPACE.into(),
                value: fidl_fuchsia_element::ANNOTATION_KEY_NAME.into(),
            },
            value: fidl_fuchsia_element::AnnotationValue::Text("proposed".into()),
        }]),
        ..Default::default()
    };
    manager.propose_element(spec, None).await?.map_err(|e| anyhow!("ProposeElement: {e:?}"))?;
    assert!(elements().await?.contains(&"proposed".to_string()));
    log_out().await?;
    Ok(())
}

/// M1: the System Monitor's Quit and Force Quit
/// (documentation/m1_system_monitor.md §5.3).
#[fuchsia::test]
async fn quit_and_force_quit_end_an_app_and_it_can_start_again_at_once() -> Result<(), Error> {
    log_out().await?;
    log_in().await?;
    // Past any launch an earlier test made (a finished launch is joined
    // within Dt).
    sleep(PAST_DT).await;
    let launcher = launcher()?;
    let control = connect_to_protocol::<fapps::AppControlMarker>()?;

    // Force Quit ends a running app without asking.
    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A): {e:?}"))?;
    assert_eq!(elements().await?, [A]);
    control.force_quit(A).await?.map_err(|e| anyhow!("ForceQuit(A): {e:?}"))?;
    assert!(elements().await?.is_empty(), "A ended");
    assert_eq!(control.force_quit(A).await?, Err(fapps::AppControlError::NotRunning));

    // It starts again at once: the ended launch is not joined (within Dt).
    launcher.launch(A).await?.map_err(|e| anyhow!("Launch(A) again: {e:?}"))?;
    assert_eq!(elements().await?, [A], "a fresh launch, not the old one joined");

    // Quit: the app's windows close (the fake WM agrees), then it ends.
    assert_eq!(control.quit(A).await?, Ok(false));
    assert!(elements().await?.is_empty());
    assert_eq!(control.quit(A).await?, Err(fapps::AppControlError::NotRunning));

    // Quit on an app that says no (unsaved work: the fake WM declines for
    // ProbeB) leaves it running; Force Quit then ends it.
    launcher.launch(B).await?.map_err(|e| anyhow!("Launch(B): {e:?}"))?;
    assert_eq!(control.quit(B).await?, Ok(true), "declined");
    assert_eq!(elements().await?, [B], "still running");
    control.force_quit(B).await?.map_err(|e| anyhow!("ForceQuit(B): {e:?}"))?;
    assert!(elements().await?.is_empty());

    // Not app ids: nothing outside the user layer's apps can be named.
    for bad in ["../camellia_wm", "camellia_wm", "org.camelliadesktop.", ""] {
        assert_eq!(control.force_quit(bad).await?, Err(fapps::AppControlError::NotRunning));
    }

    // Nobody logged in.
    log_out().await?;
    assert_eq!(control.force_quit(A).await?, Err(fapps::AppControlError::NotLoggedIn));
    assert_eq!(control.quit(A).await?, Err(fapps::AppControlError::NotLoggedIn));
    Ok(())
}

/// DEBT18: `AppRemover` acts for the logged-in account only
/// (documentation/debt18_app_host_account_checks.md). The fake
/// `SessionObserver` reports "alice"; the store would send a stale account
/// after a switch in flight.
#[fuchsia::test]
async fn app_remover_refuses_another_account_and_nobody_logged_in() -> Result<(), Error> {
    let remover = connect_to_protocol::<fapps::AppRemoverMarker>()?;

    // Nobody logged in: no user layer.
    log_out().await?;
    assert_eq!(
        remover.remove_app("alice", A, "Probe A", ffiles::AppDocuments::Keep).await?,
        Err(fapps::RemoveAppError::NotLoggedIn)
    );
    assert_eq!(
        remover.storage_usage("alice", A).await?.map(|_| ()),
        Err(fapps::RemoveAppError::NotLoggedIn)
    );

    log_in().await?;
    // Past any launch an earlier test made (a finished launch is joined
    // within Dt).
    sleep(PAST_DT).await;
    launcher()?.launch(B).await?.map_err(|e| anyhow!("Launch(B): {e:?}"))?;
    assert_eq!(elements().await?, [B]);

    // Another account: refused, and nothing touched.
    assert_eq!(
        remover.remove_app("bob", B, "Probe B", ffiles::AppDocuments::Delete).await?,
        Err(fapps::RemoveAppError::WrongAccount)
    );
    assert_eq!(
        remover.storage_usage("bob", B).await?.map(|_| ()),
        Err(fapps::RemoveAppError::WrongAccount)
    );
    assert_eq!(elements().await?, [B], "not asked to close, not stopped");

    // The logged-in account passes the check (positive controls, so the
    // refusals above test the comparison, not a check that cannot pass).
    // RemoveApp asks B to close; the fake WM says no for ProbeB.
    assert_eq!(
        remover.remove_app("alice", B, "Probe B", ffiles::AppDocuments::Keep).await?,
        Err(fapps::RemoveAppError::Declined)
    );
    assert_eq!(elements().await?, [B], "declined: still running");
    // StorageUsage reaches the user layer, which has no files service here.
    assert_eq!(
        remover.storage_usage("alice", B).await?.map(|_| ()),
        Err(fapps::RemoveAppError::StorageFailed)
    );

    log_out().await?;
    Ok(())
}
