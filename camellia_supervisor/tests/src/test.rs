// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! H7 hermetic tests: the real supervisor, a window manager that crashes,
//! and a launcher that records (h7_wm_restart.md §6).

use fidl_camellia_apps as fapps;
use fidl_camellia_window as fwin;
use fuchsia_component::server::ServiceFs;
use fuchsia_component_test::{
    Capability, ChildOptions, LocalComponentHandles, RealmBuilder, RealmInstance, Ref, Route,
};
use futures::channel::mpsc;
use futures::{StreamExt, TryStreamExt};

const SUPERVISOR_URL: &str = "#meta/camellia_supervisor.cm";
const FAKE_WM_URL: &str = "#meta/fake_wm.cm";

async fn serve_launcher(
    launches: mpsc::UnboundedSender<String>,
    handles: LocalComponentHandles,
) -> Result<(), anyhow::Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|s: fapps::LauncherRequestStream| s);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |stream| {
        let launches = launches.clone();
        async move {
            let _ = stream
                .try_for_each(|request| {
                    let launches = launches.clone();
                    async move {
                        if let fapps::LauncherRequest::Launch { app_id, responder } = request {
                            let _ = launches.unbounded_send(app_id);
                            let _ = responder.send(Ok(()));
                        }
                        Ok(())
                    }
                })
                .await;
        }
    })
    .await;
    Ok(())
}

async fn realm(crash_runs: u32) -> (RealmInstance, mpsc::UnboundedReceiver<String>) {
    let (tx, rx) = mpsc::unbounded();
    let builder = RealmBuilder::new().await.unwrap();
    let wm = builder.add_child("camellia_wm", FAKE_WM_URL, ChildOptions::new()).await.unwrap();
    builder.init_mutable_config_from_package(&wm).await.unwrap();
    builder.set_config_value(&wm, "crash_runs", crash_runs.into()).await.unwrap();
    let launcher = builder
        .add_local_child(
            "launcher",
            move |handles| Box::pin(serve_launcher(tx.clone(), handles)),
            ChildOptions::new(),
        )
        .await
        .unwrap();
    let supervisor =
        builder.add_child("supervisor", SUPERVISOR_URL, ChildOptions::new().eager()).await.unwrap();
    builder
        .add_route(
            Route::new()
                .capability(
                    Capability::protocol_by_name("fuchsia.component.Binder")
                        .as_("camellia_wm.Binder"),
                )
                .capability(Capability::protocol::<fwin::WindowManagerMarker>())
                .from(&wm)
                .to(&supervisor),
        )
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::protocol::<fwin::WindowManagerMarker>())
                .from(&wm)
                .to(Ref::parent()),
        )
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::protocol::<fapps::LauncherMarker>())
                .from(&launcher)
                .to(&supervisor),
        )
        .await
        .unwrap();
    builder
        .add_route(Route::new().capability(Capability::storage("data")).from(Ref::parent()).to(&wm))
        .await
        .unwrap();
    builder
        .add_route(
            Route::new()
                .capability(Capability::dictionary("diagnostics"))
                .from(Ref::parent())
                .to(&wm)
                .to(&supervisor),
        )
        .await
        .unwrap();
    (builder.build().await.unwrap(), rx)
}

/// Waits until the window manager is on run `n` and stable: its first
/// `WatchWindows` answers `run-<n>`.
async fn wait_for_run(realm: &RealmInstance, n: u32) {
    let want = format!("run-{n}");
    for _ in 0..200 {
        let windows: fwin::WindowManagerProxy =
            realm.root.connect_to_protocol_at_exposed_dir().unwrap();
        if let Ok(list) = windows.watch_windows().await {
            match list.first().and_then(|w| w.app_id.as_deref()) {
                Some(id) if id == want => return,
                Some(id) if id.starts_with("run-") => panic!("on {id}, expected {want}"),
                _ => {}
            }
        }
        fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(100)).await;
    }
    panic!("the window manager never reached {want}");
}

/// Everything launched so far, without waiting for more.
fn drain(rx: &mut mpsc::UnboundedReceiver<String>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(Some(id)) = rx.try_next() {
        out.push(id);
    }
    out
}

#[fuchsia::test]
async fn a_crash_restarts_the_window_manager_and_relaunches_the_open_apps() {
    let (realm, mut launches) = realm(1).await;
    wait_for_run(&realm, 2).await;
    // Bottom-most first, each app once: the topmost (A) is launched last.
    let first = launches.next().await.unwrap();
    let second = launches.next().await.unwrap();
    assert_eq!([first.as_str(), second.as_str()], ["org.x.B", "org.x.A"]);
    fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(500)).await;
    assert_eq!(drain(&mut launches), Vec::<String>::new(), "nothing launched twice");
}

#[fuchsia::test]
async fn a_quick_second_crash_restarts_without_relaunching() {
    let (realm, mut launches) = realm(2).await;
    wait_for_run(&realm, 3).await;
    fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(500)).await;
    // The first crash relaunched B and A into run 2; run 2 crashed within the
    // minute, so run 3 is safe mode.
    assert_eq!(drain(&mut launches), ["org.x.B", "org.x.A"]);
}
