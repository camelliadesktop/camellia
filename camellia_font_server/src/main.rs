// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_font_server` (ROADMAP_WM K4a): Camellia's font source.
//!
//! At start-up every file in `/pkg/data/assets` is opened **once**, parsed
//! into the [`index::Index`] and its VMO kept for the server's lifetime;
//! every response hands out a duplicate of that one VMO. Serves the platform's
//! `fuchsia.fonts.Provider` and `fuchsia.fonts.experimental.Provider`, so a
//! client needs nothing Camellia-specific. Design:
//! `documentation/k4a_camellia_font_server.md`.

mod catalog;
mod charset;
mod font_file;
mod groups;
mod index;
mod matcher;
mod service;
mod store;

use anyhow::{Context, Error};
use fidl_fuchsia_fonts as fonts;
use fidl_fuchsia_fonts_experimental as fonts_exp;
use fuchsia_async as fasync;
use fuchsia_component::server::ServiceFs;
use futures::StreamExt;
use service::{Counters, Server};
use std::cell::RefCell;

const ASSETS: &str = "/pkg/data/assets";
const CATALOG: &str = "/pkg/data/catalog.ron";
/// U6: installed fonts are the logged-in account's, on its volume
/// (`state/system/fonts`), bound here at each login.
const USER_FONTS: &str = "/user_state";

enum Incoming {
    Provider(fonts::ProviderRequestStream),
    Experimental(fonts_exp::ProviderRequestStream),
    Manager(fidl_camellia_fonts::ManagerRequestStream),
}

fn now_ms() -> i64 {
    zx::MonotonicInstant::get().into_nanos() / 1_000_000
}

/// U6: follow the logged-in account; at each change, bind its directory at
/// [`USER_FONTS`] (or nothing, logged out), swap the installed fonts and tell
/// every client the set changed.
async fn follow_account(server: &Server) {
    let mut watch = match camellia_session_client::AccountWatch::connect() {
        Ok(w) => w,
        Err(e) => {
            log::warn!("U6: no SessionObserver ({e:#}); no installed fonts");
            return;
        }
    };
    while let Some(account) = watch.next().await {
        let dir = match account {
            None => {
                camellia_session_client::unbind_user_state(USER_FONTS);
                None
            }
            Some(_) => match camellia_session_client::bind_user_state(USER_FONTS) {
                Ok(()) => Some(std::path::PathBuf::from(USER_FONTS)),
                Err(e) => {
                    log::warn!("U6: no directory for the account's fonts ({e:#})");
                    None
                }
            },
        };
        let loaded = server.state.borrow_mut().switch_user(dir);
        log::info!("U6: the account changed; {loaded} installed font file(s)");
        server.after_font_set_change();
    }
}

#[fuchsia::main(logging_tags = ["camellia_font_server"])]
async fn main() -> Result<(), Error> {
    let inspector = fuchsia_inspect::component::inspector();
    let _inspect = inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());

    let started = now_ms();
    let text = std::fs::read_to_string(CATALOG).context("read catalog")?;
    let catalog = catalog::Catalog::parse(&text).context("parse catalog")?;
    for problem in catalog.validate() {
        log::warn!("catalog: {problem}");
    }
    // U6: no installed fonts until someone logs in (`follow_account`).
    let state = store::Collection::load(catalog, std::path::Path::new(ASSETS), None);
    let elapsed = now_ms() - started;
    let (files, bytes) = state.file_stats();
    log::info!(
        "index built in {elapsed} ms: {files} files ({} installed), {} faces, {} families, {bytes} bytes",
        state.installed().len(),
        state.index.faces().len(),
        state.index.families().len(),
    );

    let collection = inspector.root().create_child("collection");
    collection.record_uint("files", files as u64);
    collection.record_uint("faces", state.index.faces().len() as u64);
    collection.record_uint("families", state.index.families().len() as u64);
    collection.record_uint("bytes", bytes);
    collection.record_int("index_build_ms", elapsed);
    collection.record_uint("catalog_problems", state.index.catalog_problems().len() as u64);
    collection.record_uint(
        "starred_families",
        state.index.families().iter().filter(|f| f.starred).count() as u64,
    );
    let requests = inspector.root().create_child("requests");

    let server = Server {
        state: RefCell::new(state),
        counters: Counters::new(&requests),
        listeners: RefCell::new(Vec::new()),
        tasks: fasync::Scope::new_with_name("font_server_tasks"),
    };

    let mut fs = ServiceFs::new_local();
    fs.dir("svc")
        .add_fidl_service(Incoming::Provider)
        .add_fidl_service(Incoming::Experimental)
        .add_fidl_service(Incoming::Manager);
    fs.take_and_serve_directory_handle().context("serve directory")?;
    let serve = fs.for_each_concurrent(None, |incoming| {
        let server = &server;
        async move {
            match incoming {
                Incoming::Provider(stream) => server.serve_provider(stream).await,
                Incoming::Experimental(stream) => server.serve_experimental(stream).await,
                Incoming::Manager(stream) => server.serve_manager(stream).await,
            }
        }
    });
    futures::join!(serve, follow_account(&server));
    Ok(())
}
