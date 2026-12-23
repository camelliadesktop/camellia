// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! M1 (documentation/m1_system_monitor.md §5.6): how big each app's package
//! is, for Settings > Apps. A package's files are blobs named by their
//! content hash (`meta/contents`: `path=hash`, one line per file), stored
//! once however many packages list them. An app's size counts each of its
//! blobs once; the part of it another pinned package also lists is
//! "shared", since removing this app alone does not free it.
//!
//! These are the files' **uncompressed** sizes (M0.6: a package file
//! reports its content size as its storage size; Fxfs's compressed size is
//! not exposed per blob), so the disk holds less.

use anyhow::{Context, Error, anyhow};
use fidl_fuchsia_io as fio;
use std::collections::BTreeMap;

/// Where a package lists its files.
const CONTENTS: &str = "meta/contents";

/// A package's blobs: content hash to size in bytes.
pub type Blobs = BTreeMap<String, u64>;

/// `meta/contents`' lines, `path=hash`, as (path, hash); a line that is not
/// one is skipped.
pub fn parse_contents(text: &str) -> Vec<(&str, &str)> {
    text.lines()
        .filter_map(|line| line.rsplit_once('='))
        .filter(|(path, hash)| !path.is_empty() && !hash.is_empty())
        .collect()
}

/// `package`'s size and the part of it shared with any of `others`.
pub fn sizes<'a>(package: &Blobs, others: impl IntoIterator<Item = &'a Blobs>) -> (u64, u64) {
    let others: Vec<&Blobs> = others.into_iter().collect();
    let mut total = 0u64;
    let mut shared = 0u64;
    for (hash, bytes) in package {
        total = total.saturating_add(*bytes);
        if others.iter().any(|o| o.contains_key(hash)) {
            shared = shared.saturating_add(*bytes);
        }
    }
    (total, shared)
}

/// Reads `dir`'s (a resolved package's) blobs: one `GetAttributes` per
/// distinct blob, through the first path that names it.
pub async fn read_blobs(dir: &fio::DirectoryProxy) -> Result<Blobs, Error> {
    let file = fuchsia_fs::directory::open_file(dir, CONTENTS, fio::PERM_READABLE)
        .await
        .with_context(|| format!("opening {CONTENTS}"))?;
    let text = fuchsia_fs::file::read_to_string(&file).await.context("reading")?;
    let mut blobs = Blobs::new();
    for (path, hash) in parse_contents(&text) {
        if blobs.contains_key(hash) {
            continue;
        }
        let file = fuchsia_fs::directory::open_file(dir, path, fio::PERM_READABLE)
            .await
            .with_context(|| format!("opening {path}"))?;
        let (_, immutable) = file
            .get_attributes(fio::NodeAttributesQuery::CONTENT_SIZE)
            .await
            .context("GetAttributes")?
            .map_err(|s| anyhow!("GetAttributes on {path}: {s}"))?;
        blobs.insert(hash.to_string(), immutable.content_size.unwrap_or(0));
    }
    Ok(blobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blobs(entries: &[(&str, u64)]) -> Blobs {
        entries.iter().map(|(h, b)| (h.to_string(), *b)).collect()
    }

    #[test]
    fn contents_lines_are_path_and_hash() {
        let text = "bin/app=aaaa\nlib/libstd.so=bbbb\n\nbroken\ndata/a=b=cccc\n=dddd\n";
        assert_eq!(
            parse_contents(text),
            [("bin/app", "aaaa"), ("lib/libstd.so", "bbbb"), ("data/a=b", "cccc")]
        );
    }

    #[test]
    fn a_blob_counts_once_and_is_shared_if_another_package_lists_it() {
        let app = blobs(&[("bin", 1000), ("libstd", 300), ("icon", 7)]);
        let other = blobs(&[("libstd", 300), ("their_bin", 9000)]);
        let third = blobs(&[("icon", 7)]);
        assert_eq!(sizes(&app, [&other, &third]), (1307, 307));
        assert_eq!(sizes(&app, []), (1307, 0), "alone, nothing is shared");
    }

    #[test]
    fn hostile_sizes_saturate() {
        let app = blobs(&[("a", u64::MAX), ("b", 1)]);
        assert_eq!(sizes(&app, [&app.clone()]), (u64::MAX, u64::MAX));
    }
}
