// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S2 test: an element that opens files. It serves
//! `camellia.files.DocumentHandler` and appends each document's name to
//! `/reports/handled`.

use fidl_camellia_files as ffiles;
use fuchsia_component::server::ServiceFs;
use futures::{StreamExt, TryStreamExt};
use std::io::Write;

#[fuchsia::main(logging_tags = ["handler_probe"])]
async fn main() -> Result<(), anyhow::Error> {
    let mut fs = ServiceFs::new_local();
    fs.dir("svc").add_fidl_service(|s: ffiles::DocumentHandlerRequestStream| s);
    fs.take_and_serve_directory_handle()?;
    fs.for_each_concurrent(None, |mut stream| async move {
        while let Ok(Some(request)) = stream.try_next().await {
            if let ffiles::DocumentHandlerRequest::Open { documents, responder } = request {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("/reports/handled")
                    .expect("reports");
                for d in documents {
                    let _ = writeln!(log, "{}", d.name.unwrap_or_default());
                }
                let _ = responder.send();
            }
        }
    })
    .await;
    Ok(())
}
