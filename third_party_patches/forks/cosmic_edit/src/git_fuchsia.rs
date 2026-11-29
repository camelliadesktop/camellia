// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! Camellia S3.6: `git.rs` on Fuchsia, where there is no `git` program to
//! run. The types are upstream's (`GitDiffHunk` without `patch`'s ranges,
//! which nothing outside `git.rs` reads); no folder is a repository, so the
//! git pane stays empty and nothing else is called.

use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitDiff {
    pub path: PathBuf,
    pub staged: bool,
    pub hunks: Vec<GitDiffHunk>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitDiffHunk {
    pub lines: Vec<GitDiffLine>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GitDiffLine {
    Context { old_line: u64, new_line: u64, text: String },
    Added { new_line: u64, text: String },
    Deleted { old_line: u64, text: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitStatus {
    pub path: PathBuf,
    pub old_path: Option<PathBuf>,
    pub staged: GitStatusKind,
    pub unstaged: GitStatusKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitStatusKind {
    Unmodified,
    Modified,
    FileTypeChanged,
    Added,
    Deleted,
    Renamed,
    Copied,
    Updated,
    Untracked,
    SubmoduleModified,
}

pub enum GitRepository {}

impl GitRepository {
    pub fn new<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{:?}: no git on Fuchsia", path.as_ref()),
        ))
    }

    pub async fn diff<P: AsRef<Path>>(&self, _path: P, _staged: bool) -> io::Result<GitDiff> {
        match *self {}
    }

    pub async fn status(&self) -> io::Result<Vec<GitStatus>> {
        match *self {}
    }

    pub async fn stage<P: AsRef<Path>>(&self, _path: P) -> io::Result<()> {
        match *self {}
    }

    pub async fn unstage<P: AsRef<Path>>(&self, _path: P) -> io::Result<()> {
        match *self {}
    }
}
