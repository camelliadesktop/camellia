// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The exposed `user_root` directory: the unlocked account's volume root,
//! or nothing (u2_accounts_daemon.md §3). Opens are forwarded on the
//! client's own channel, so connections are Fxfs's, and the volume's
//! shutdown at logout closes them all.

use fidl_fuchsia_io as fio;
use std::sync::{Arc, Mutex};
use vfs::remote::GetRemoteDir;
use zx::Status;

#[derive(Default)]
pub struct UserRoot {
    current: Mutex<Option<fio::DirectoryProxy>>,
}

impl UserRoot {
    pub fn new() -> Arc<Self> {
        Arc::new(UserRoot::default())
    }

    /// The root to forward to, from login until logout.
    pub fn set(&self, root: Option<fio::DirectoryProxy>) {
        *self.current.lock().unwrap() = root;
    }

    /// U6: open `path` under the current root on `server`, read-write.
    /// `UNAVAILABLE` while nobody is logged in.
    pub fn open_dir(
        &self,
        path: &str,
        server: fidl::endpoints::ServerEnd<fio::DirectoryMarker>,
    ) -> Result<(), Status> {
        let current = self.current.lock().unwrap();
        let root = current.as_ref().ok_or(Status::UNAVAILABLE)?;
        root.open(
            path,
            fio::PERM_READABLE | fio::PERM_WRITABLE | fio::Flags::PROTOCOL_DIRECTORY,
            &fio::Options::default(),
            server.into_channel(),
        )
        .map_err(|_| Status::PEER_CLOSED)
    }
}

impl GetRemoteDir for UserRoot {
    fn get_remote_dir(&self) -> Result<fio::DirectoryProxy, Status> {
        self.current.lock().unwrap().clone().ok_or(Status::UNAVAILABLE)
    }
}
