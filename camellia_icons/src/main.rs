// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_icons` — the shared icon source for the Camellia shell.
//!
//! Camellia ships COSMIC's full symbolic icon set (vendored under `data/icons/`,
//! CC-BY-SA-4.0 — see the top-level NOTICE) **once**, in this single package, and
//! exposes it as a read-only `icons` directory capability. Every Camellia
//! component (the shell apps via libcosmic, and `camellia_wm`) reads
//! `/icons/<name>.svg` at runtime instead of embedding icons in its binary, so
//! the icon bytes live in exactly one content-addressed blob and only the icons
//! actually used are ever mapped into a process.
//!
//! Mirrors the in-tree `package-directory-exposer`: a `ServiceFs` forwards the
//! packaged `/pkg/data/icons` directory onto the outgoing directory as `icons`,
//! which `meta/camellia_icons.cml` declares + exposes.

use fidl_fuchsia_io as fio;
use fuchsia_async as fasync;
use futures::stream::StreamExt as _;

#[fasync::run_singlethreaded]
async fn main() {
    let mut fs = fuchsia_component::server::ServiceFs::new_local();
    fs.add_remote(
        "icons",
        fuchsia_fs::directory::open_in_namespace("/pkg/data/icons", fio::PERM_READABLE)
            .expect("open /pkg/data/icons"),
    );
    fs.take_and_serve_directory_handle().expect("take startup handle");
    let () = fs.collect().await;
}
