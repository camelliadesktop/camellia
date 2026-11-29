// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S2 test: stands in for the app host. Given documents, it mounts each one
//! with fdio, as `winit_fuchsia_runtime` does, and does what an app would
//! through `std::fs`; the app id names the case. Each case writes
//! `/tmp/<app id>` (exposed as `reports`) as `key=value` lines.

use anyhow::Error;
use fidl::endpoints::Proxy as _;
use fidl_camellia_apps as fapps;
use fidl_camellia_files as ffiles;
use fidl_fuchsia_io as fio;
use fuchsia_component::server::ServiceFs;
use futures::{StreamExt, TryStreamExt};
use std::cell::Cell;
use std::fmt::Write as _;
use std::io::Write as _;

fn outcome<T>(r: std::io::Result<T>) -> String {
    match r {
        Ok(_) => "ok".into(),
        Err(e) => format!("refused({:?})", e.kind()),
    }
}

fn listing(dir: &str) -> String {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|it| it.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names.join(",")
}

/// What an editor does with an editable document.
fn editable(dir: &str, name: &str, out: &mut String) {
    // `..` never reaches the document through fdio (it resolves paths on the
    // client), so the escape attempt is made at the fuchsia.io level in
    // `check`, before binding.
    let file = format!("{dir}/{name}");
    let tmp = format!("{dir}/{name}.tmp");
    let _ = writeln!(out, "listing={}", listing(dir));
    let _ = writeln!(
        out,
        "read={}",
        std::fs::read_to_string(&file).unwrap_or_else(|e| format!("error {e}"))
    );
    // Save in place.
    let _ = writeln!(out, "in_place={}", outcome(std::fs::write(&file, "saved in place")));
    let _ = writeln!(out, "after_in_place={}", std::fs::read_to_string(&file).unwrap_or_default());
    // Save by temporary file + rename.
    let _ = writeln!(out, "tmp_write={}", outcome(std::fs::write(&tmp, "saved by rename")));
    let _ = writeln!(out, "listing_with_tmp={}", listing(dir));
    let _ = writeln!(out, "rename={}", outcome(std::fs::rename(&tmp, &file)));
    let _ = writeln!(out, "listing_after_rename={}", listing(dir));
    let _ = writeln!(out, "after_rename={}", std::fs::read_to_string(&file).unwrap_or_default());
    // A temporary file the app gives up on.
    let _ = std::fs::write(&tmp, "abandoned");
    let _ = writeln!(out, "unlink_tmp={}", outcome(std::fs::remove_file(&tmp)));
    // What a document refuses.
    let _ =
        writeln!(out, "rename_away={}", outcome(std::fs::rename(&file, format!("{dir}/{name}~"))));
    let _ = writeln!(out, "unlink_name={}", outcome(std::fs::remove_file(&file)));
    let _ = writeln!(out, "mkdir={}", outcome(std::fs::create_dir(format!("{dir}/sub"))));
    let _ = writeln!(out, "deeper={}", outcome(std::fs::write(format!("{dir}/sub/x"), "x")));
    let _ = writeln!(out, "still={}", std::fs::read_to_string(&file).unwrap_or_default());
}

/// What a viewer can and cannot do with a read-only document.
fn read_only(dir: &str, name: &str, out: &mut String) {
    let file = format!("{dir}/{name}");
    let _ = writeln!(
        out,
        "read={}",
        std::fs::read_to_string(&file).unwrap_or_else(|e| format!("error {e}"))
    );
    let _ = writeln!(out, "write={}", outcome(std::fs::OpenOptions::new().write(true).open(&file)));
    let _ = writeln!(out, "create={}", outcome(std::fs::write(format!("{dir}/x.tmp"), "x")));
}

async fn check(case: &str, n: u64, document: ffiles::Document) -> String {
    let mut out = String::new();
    let name = document.name.unwrap_or_default();
    let _ = writeln!(out, "writable={}", document.writable.unwrap_or(false));
    let Some(directory) = document.directory else {
        return "error=no directory\n".into();
    };
    // Up and out, on the wire: `../<sibling>` and `..`.
    let proxy = directory.into_proxy();
    for (key, path) in [("parent_sibling", "../neighbour.txt"), ("parent", "..")] {
        let (node, server) = fidl::endpoints::create_proxy::<fio::NodeMarker>();
        let _ = proxy.open(path, fio::PERM_READABLE, &Default::default(), server.into_channel());
        let reached = node.get_attributes(Default::default()).await;
        let _ =
            writeln!(out, "{key}={}", if matches!(reached, Ok(Ok(_))) { "ok" } else { "refused" });
    }
    let directory = fidl::endpoints::ClientEnd::<fio::DirectoryMarker>::new(
        proxy.into_channel().expect("sole owner").into_zx_channel(),
    );
    let mount = format!("/doc{n}");
    let ns = fdio::Namespace::installed().expect("namespace");
    if let Err(e) = ns.bind(&mount, directory) {
        return format!("error=bind {e:?}\n");
    }
    match case {
        "check.rw" => editable(&mount, &name, &mut out),
        "check.ro" => read_only(&mount, &name, &mut out),
        other => {
            let _ = writeln!(out, "error=unknown case {other}");
        }
    }
    let _ = ns.unbind(&mount);
    out
}

#[fuchsia::main(logging_tags = ["files_checker"])]
async fn main() -> Result<(), Error> {
    let tmp = fuchsia_fs::directory::open_in_namespace("/tmp", fio::PERM_READABLE)?;
    let mut fs = ServiceFs::new_local();
    fs.dir("svc").add_fidl_service(|s: fapps::LauncherRequestStream| s);
    fs.add_remote("reports", tmp);
    // U4: the files service's `user_root`, as the user's volume is in the
    // session (the accounts daemon's, through the user layer).
    std::fs::create_dir_all("/tmp/volume")?;
    fs.add_remote(
        "volume",
        fuchsia_fs::directory::open_in_namespace(
            "/tmp/volume",
            fio::PERM_READABLE | fio::PERM_WRITABLE,
        )?,
    );
    fs.take_and_serve_directory_handle()?;
    let mounts = Cell::new(0u64);
    fs.for_each_concurrent(None, |mut stream| {
        let mounts = &mounts;
        async move {
            while let Ok(Some(request)) = stream.try_next().await {
                match request {
                    fapps::LauncherRequest::Open { app_id, documents, responder } => {
                        let mut report = String::new();
                        for d in documents {
                            let n = mounts.get();
                            mounts.set(n + 1);
                            // Blocking std::fs on the executor thread: fine in a
                            // test fake, and it is what an app's own code does.
                            report.push_str(&check(&app_id, n, d).await);
                        }
                        let mut f = std::fs::File::create(format!("/tmp/{app_id}")).unwrap();
                        f.write_all(report.as_bytes()).unwrap();
                        let _ = responder.send(Ok(()));
                    }
                    fapps::LauncherRequest::Launch { responder, .. } => {
                        let _ = responder.send(Ok(()));
                    }
                    _ => {}
                }
            }
        }
    })
    .await;
    Ok(())
}
