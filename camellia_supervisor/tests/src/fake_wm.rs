// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! H7 test: a window manager that crashes. Counts its runs in `/data`; on the
//! first `crash_runs` runs it answers `WatchWindows` with two apps and exits
//! with an error, as a crash would; after that it answers `run-<n>` and
//! stays up.

use fidl_camellia_window as fwin;
use fuchsia_component::server::ServiceFs;
use futures::StreamExt;

enum Incoming {
    Windows(fwin::WindowManagerRequestStream),
}

fn window(app_id: &str) -> fwin::WindowInfo {
    fwin::WindowInfo { app_id: Some(app_id.to_string()), ..Default::default() }
}

#[fuchsia::main(logging_tags = ["fake_wm"])]
async fn main() {
    let config = fake_wm_config::Config::take_from_startup_handle();
    let runs: u32 =
        std::fs::read_to_string("/data/runs").ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
            + 1;
    std::fs::write("/data/runs", runs.to_string()).expect("writing /data/runs");
    let crash = runs <= config.crash_runs;
    log::info!("fake_wm: run {runs} (crashing: {crash})");

    let mut fs = ServiceFs::new_local();
    fs.dir("svc").add_fidl_service(Incoming::Windows);
    fs.take_and_serve_directory_handle().expect("serving");
    fs.for_each_concurrent(None, |Incoming::Windows(mut stream)| async move {
        let mut parked = Vec::new();
        let mut answered = false;
        while let Some(Ok(request)) = stream.next().await {
            if let fwin::WindowManagerRequest::WatchWindows { responder } = request {
                if answered {
                    // A hanging get with nothing new: hold it.
                    parked.push(responder);
                    continue;
                }
                answered = true;
                let list = if crash {
                    // Bottom-to-top (topmost last): the supervisor relaunches B, then A.
                    vec![window("org.x.A"), window("org.x.B"), window("org.x.A")]
                } else {
                    vec![window(&format!("run-{runs}"))]
                };
                let _ = responder.send(&list);
                if crash {
                    fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(200))
                        .await;
                    log::info!("fake_wm: crashing");
                    std::process::exit(1);
                }
            }
        }
    })
    .await;
}
