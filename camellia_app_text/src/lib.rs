// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N3: what the Store and Settings both say about an app, in the reader's
//! language (documentation/g8_n0_intl_design.md §7).
//!
//! A crate of its own because `camellia_apps`, which defines the
//! permissions, is also built without a user interface.

camellia_l10n::catalogue!();

use camellia_l10n::fl;

/// The title of the permission called `name`; `english`, its title in
/// `camellia_apps::permissions`, for one this build does not know.
pub fn permission_title(name: &str, english: &str) -> String {
    match name {
        "files.music" => fl!("read-music"),
        "files.music.write" => fl!("change-music"),
        "files.pictures" => fl!("read-pictures"),
        "files.pictures.write" => fl!("change-pictures"),
        "files.videos" => fl!("read-videos"),
        "files.videos.write" => fl!("change-videos"),
        "network" => fl!("network"),
        "panel.applet" => fl!("panel-applet"),
        "web.content" => fl!("web-content"),
        _ => english.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every permission has a translatable title, and its English is the one
    /// `camellia_apps` defines.
    #[test]
    fn every_permission_has_its_title() {
        for p in camellia_apps::permissions::ALL {
            assert_eq!(permission_title(p.name, "not translated"), p.title, "{}", p.name);
        }
        assert_eq!(permission_title("camera", "Use the camera"), "Use the camera");
    }
}
