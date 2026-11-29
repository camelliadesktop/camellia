// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_wallpapers` -- the bundled wallpaper set, served as a directory.
//!
//! K3. The files under `data/wallpapers/` (a subset of cosmic-wallpapers, credits
//! in the top-level NOTICE) are packaged **once** and forwarded as a read-only
//! `wallpapers` directory capability, exactly as `camellia_icons` forwards the
//! icon set: every file is one content-addressed blob, and which component may
//! read it is decided by routing (`camellia_bg` draws from it, the Settings
//! application lists it), not by copying it into either.
//!
//! A static session child rather than part of `camellia_bg` because a directory
//! exposed by a *dynamic* child (a `#shell` collection member) cannot be
//! statically routed to a second consumer.

use fidl_fuchsia_io as fio;
use fuchsia_async as fasync;
use futures::stream::StreamExt as _;

#[fasync::run_singlethreaded]
async fn main() {
    let mut fs = fuchsia_component::server::ServiceFs::new_local();
    fs.add_remote(
        "wallpapers",
        fuchsia_fs::directory::open_in_namespace("/pkg/data/wallpapers", fio::PERM_READABLE)
            .expect("open /pkg/data/wallpapers"),
    );
    fs.take_and_serve_directory_handle().expect("take startup handle");
    let () = fs.collect().await;
}
