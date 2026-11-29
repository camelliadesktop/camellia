// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! Camellia S3.6: Fuchsia stand-ins for platform crates cosmic-edit uses.

/// The `open` crate's surface cosmic-edit calls. Fuchsia has no xdg-open;
/// links will go through the app host.
pub mod open {
    use std::ffi::OsStr;
    use std::io;

    pub fn that_detached(_path: impl AsRef<OsStr>) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "no URL handler on Fuchsia yet"))
    }
}

/// S6b: whether Open Recent can reopen `path`. An Open With document is
/// mounted at `/open/<n>` only while this run lasts (S2), so it is neither
/// recorded nor kept; everything else the app reached is its own folder or
/// a media folder, there next time.
pub fn reopenable(path: &std::path::Path) -> bool {
    !path.starts_with("/open")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn documents_given_for_one_run_are_not_recents() {
        assert!(!reopenable(Path::new("/open/0/notes.txt")));
        assert!(!reopenable(Path::new("/open")));
        assert!(reopenable(Path::new("/documents/notes.txt")));
        assert!(reopenable(Path::new("/music/song.txt")));
        assert!(reopenable(Path::new("/opener/a.txt")));
    }
}

