// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P1a step 2 test: the library camellia_settings would serve, and an
//! `AppActivator` that appends each app id it is asked for to
//! `/tmp/log`, exposed read-only as `activations`; and `reports`, read/write,
//! where the S2 handler probe records the documents it was given. DEBT18: a
//! `SessionObserver` reporting `ALICE` logged in.

use anyhow::{Context, Error};
use fidl_camellia_accounts as faccounts;
use fidl_camellia_settings as fsettings;
use fidl_camellia_window as fwin;
use fidl_fuchsia_io as fio;
use fuchsia_component::server::ServiceFs;
use futures::{StreamExt, TryStreamExt};
use std::io::Write;

const LIBRARY: &str = r##"(
    apps: [
        (id: "org.camelliadesktop.ProbeA", name: "Probe A", url: "#meta/app_probe.cm"),
        (id: "org.camelliadesktop.ProbeB", name: "Probe B", url: "#meta/app_probe.cm"),
        (id: "org.camelliadesktop.Broken", name: "Broken", url: "#meta/missing.cm"),
        (id: "org.camelliadesktop.Handler", name: "Handler", url: "#meta/handler_probe.cm"),
        (id: "org.camelliadesktop.Settings", name: "Settings", url: "camellia:settings"),
    ],
)"##;

/// DEBT18: the account the fake `SessionObserver` reports logged in.
const ALICE: &str = "alice";

enum Incoming {
    Library(fsettings::LibraryRequestStream),
    Activator(fwin::AppActivatorRequestStream),
    Observer(faccounts::SessionObserverRequestStream),
}

/// DEBT18: `ALICE` is logged in, and stays so. A hanging get: the first call
/// on a connection answers at once, later ones park (nothing changes). The
/// app host opens a connection per check.
async fn serve_observer(mut stream: faccounts::SessionObserverRequestStream) -> Result<(), Error> {
    let mut answered = false;
    let mut parked = Vec::new();
    while let Some(request) = stream.try_next().await? {
        match request {
            faccounts::SessionObserverRequest::WatchState { responder } => {
                if answered {
                    parked.push(responder);
                    continue;
                }
                answered = true;
                responder.send(&faccounts::SessionStatus {
                    state: Some(faccounts::SessionState::Active),
                    account: Some(faccounts::AccountInfo {
                        id: Some(ALICE.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                })?;
            }
            faccounts::SessionObserverRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("fakes: unknown SessionObserver method {ordinal}");
            }
        }
    }
    Ok(())
}

async fn serve_library(mut stream: fsettings::LibraryRequestStream) -> Result<(), Error> {
    let mut answered = false;
    let mut parked = Vec::new();
    while let Some(fsettings::LibraryRequest::Watch { responder }) = stream.try_next().await? {
        if answered {
            // A hanging get: nothing changes after the first answer.
            parked.push(responder);
            continue;
        }
        answered = true;
        let vmo = zx::Vmo::create(LIBRARY.len() as u64)?;
        vmo.write(LIBRARY.as_bytes(), 0)?;
        responder.send(fsettings::LibrarySnapshot {
            generation: Some(1),
            library: Some(fidl_fuchsia_mem::Buffer { vmo, size: LIBRARY.len() as u64 }),
            ..Default::default()
        })?;
    }
    Ok(())
}

async fn serve_activator(mut stream: fwin::AppActivatorRequestStream) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fwin::AppActivatorRequest::ActivateApp { app_id, instance: _, responder } => {
                let mut log =
                    std::fs::OpenOptions::new().create(true).append(true).open("/tmp/log")?;
                writeln!(log, "{app_id}")?;
                responder.send()?;
            }
            // P3b: the app's windows close at once. M1: except ProbeB's,
            // which stands for an app with unsaved work that says no.
            fwin::AppActivatorRequest::CloseApp { app_id, responder } => {
                responder.send(app_id == "org.camelliadesktop.ProbeB")?
            }
        }
    }
    Ok(())
}

#[fuchsia::main(logging_tags = ["app_host_fakes"])]
async fn main() -> Result<(), Error> {
    std::fs::write("/tmp/log", "")?;
    let tmp = fuchsia_fs::directory::open_in_namespace("/tmp", fio::PERM_READABLE)
        .context("opening /tmp")?;
    // S2: where the handler probe (an element) reports what it was given.
    std::fs::create_dir_all("/tmp/reports")?;
    let reports = fuchsia_fs::directory::open_in_namespace(
        "/tmp/reports",
        fio::PERM_READABLE | fio::PERM_WRITABLE,
    )
    .context("opening /tmp/reports")?;
    let mut fs = ServiceFs::new_local();
    fs.dir("svc")
        .add_fidl_service(Incoming::Library)
        .add_fidl_service(Incoming::Activator)
        .add_fidl_service(Incoming::Observer);
    fs.add_remote("activations", tmp);
    fs.add_remote("reports", reports);
    fs.take_and_serve_directory_handle()?;
    fs.for_each_concurrent(None, |incoming| async move {
        let result = match incoming {
            Incoming::Library(s) => serve_library(s).await,
            Incoming::Activator(s) => serve_activator(s).await,
            Incoming::Observer(s) => serve_observer(s).await,
        };
        if let Err(e) = result {
            log::warn!("fakes: {e:?}");
        }
    })
    .await;
    Ok(())
}
