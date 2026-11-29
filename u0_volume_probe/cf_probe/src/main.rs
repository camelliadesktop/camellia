// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `cf-probe` (U0 phase 2): one binary, three roles chosen by the
//! manifest's `program.args`. See `../meta/` and
//! //src/camellia/documentation/u0_encrypted_volumes_spike.md §7.4.

mod common;

use anyhow::{Context, Error, bail};
use fidl_fuchsia_io as fio;
use fuchsia_component::server::{ServiceFs, ServiceObjLocal};
use futures::StreamExt;

const APP_URL: &str = "#meta/cf_probe_app.cm";

#[fuchsia::main(logging_tags = ["cf-probe"])]
async fn main() -> Result<(), Error> {
    match std::env::args().nth(1).as_deref() {
        Some("volume") => volume().await,
        Some("user") => user().await,
        Some("app") => app(),
        other => bail!("unknown role {other:?}"),
    }
}

/// camellia_accounts' stand-in: serve a writable `user_root` with a `files`
/// subdirectory (the S0 documents tree) until stopped.
async fn volume() -> Result<(), Error> {
    std::fs::create_dir_all("/tmp/user_root/files").context("creating the user root")?;
    let root = fuchsia_fs::directory::open_in_namespace(
        "/tmp/user_root",
        fio::PERM_READABLE | fio::PERM_WRITABLE,
    )?;
    let mut fs: ServiceFs<ServiceObjLocal<'_, ()>> = ServiceFs::new_local();
    fs.add_remote("user_root", root);
    fs.take_and_serve_directory_handle()?;
    fs.collect::<()>().await;
    Ok(())
}

/// The per-login session's stand-in. Writes a report the test root reads:
/// one `PASS|FAIL <check> <detail>` line per check.
async fn user() -> Result<(), Error> {
    let mut report = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        report.push(format!("{} {name} {detail}", if ok { "PASS" } else { "FAIL" }));
    };

    // (a) A directory arrives by dynamic offer, writable.
    let wrote = std::fs::write("/user_root/from-user.txt", "from user");
    check("dynamic_rw_write", wrote.is_ok(), format!("{wrote:?}"));

    // (c) Attenuation: the `files` subdir offered r* refuses writes, and its
    // channel cannot be escaped with `..` (asked of the server, not fdio,
    // which would canonicalize the path client-side).
    let denied = std::fs::write("/user_files_ro/denied.txt", "x");
    check("ro_write_refused", denied.is_err(), format!("{denied:?}"));
    let files = fuchsia_fs::directory::open_in_namespace("/user_files_ro", fio::PERM_READABLE)?;
    let escape =
        fuchsia_fs::directory::open_file(&files, "../from-user.txt", fio::PERM_READABLE).await;
    check("dotdot_refused", escape.is_err(), format!("{:?}", escape.map(|_| "opened")));

    // (b) Storage backed by the dynamically offered directory, used by an
    // app in a collection of this dynamic component.
    let exit = common::run_child("elements", "app", APP_URL, vec![]).await;
    check("app_ran", matches!(exit, Ok(Some(0))), format!("{exit:?}"));

    std::fs::write("/user_root/report.txt", report.join("\n")).context("writing the report")?;
    Ok(())
}

/// An ordinary element: first run writes `hello.txt`; a later run (after its
/// user session was destroyed and recreated) records what it found.
fn app() -> Result<(), Error> {
    match std::fs::read_to_string("/data/hello.txt") {
        Ok(prior) => std::fs::write("/data/seen.txt", format!("seen: {prior}"))?,
        Err(_) => std::fs::write("/data/hello.txt", "from app")?,
    }
    Ok(())
}
