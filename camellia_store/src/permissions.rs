// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P7: an account's permission decisions, and the grants they make
//! (documentation/p7_permissions.md §4). Pure.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Allow or deny, per app id, per permission name, for the logged-in
/// account (P7c: kept on its own volume, `UserState.store`). A permission
/// with no decision is **undecided** (`effective`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decisions {
    #[serde(default)]
    pub apps: BTreeMap<String, BTreeMap<String, bool>>,
}

impl Decisions {
    /// The permissions `app_id` is granted: those its running version
    /// `declared`, known to Camellia, and allowed -- explicitly, or, when
    /// undecided, because the **image's** version of the app declared it
    /// (`image_declared`; the image's apps keep what they shipped with). An
    /// update that declares something new is undecided and not in the
    /// image: not granted until the user allows it.
    pub fn effective(
        &self,
        app_id: &str,
        declared: &[String],
        image_declared: &[String],
    ) -> Vec<String> {
        let decided = self.apps.get(app_id);
        let mut granted: Vec<String> = declared
            .iter()
            .filter(|p| camellia_apps::permissions::get(p).is_some())
            .filter(|p| match decided.and_then(|d| d.get(p.as_str())) {
                Some(allowed) => *allowed,
                None => image_declared.contains(p),
            })
            .cloned()
            .collect();
        granted.sort();
        granted.dedup();
        granted
    }

    /// Install from the Store is consent: allow every undecided permission in
    /// `declared` without overriding an explicit decision (e.g. a prior
    /// revocation in Settings).
    pub fn allow_declared(&mut self, app_id: &str, declared: &[String]) {
        let app = self.apps.entry(app_id.to_string()).or_default();
        for p in declared.iter().filter(|p| camellia_apps::permissions::get(p).is_some()) {
            app.entry(p.clone()).or_insert(true);
        }
    }

    pub fn set(&mut self, app_id: &str, permission: &str, granted: bool) {
        self.apps.entry(app_id.to_string()).or_default().insert(permission.to_string(), granted);
    }

    /// Uninstall forgets the app's decisions.
    pub fn forget(&mut self, app_id: &str) {
        self.apps.remove(app_id);
    }
}

/// Parses the saved decisions; a corrupt file is reported and treated as
/// none (fail closed: only the image's own declarations are granted).
pub fn parse(text: Option<&str>) -> (Decisions, Option<String>) {
    match text {
        None => (Decisions::default(), None),
        Some(text) => match ron::from_str(text) {
            Ok(d) => (d, None),
            Err(e) => (Decisions::default(), Some(e.to_string())),
        },
    }
}

pub fn to_text(decisions: &Decisions) -> String {
    ron::ser::to_string_pretty(decisions, ron::ser::PrettyConfig::default())
        .expect("decisions always serialise")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    const APP: &str = "org.example.Player";

    #[test]
    fn the_image_apps_keep_what_their_image_version_declares() {
        let d = Decisions::default();
        let declared = v(&["files.music", "files.videos"]);
        assert_eq!(d.effective(APP, &declared, &declared), declared);
        // A store app with no decision gets nothing.
        assert!(d.effective(APP, &declared, &[]).is_empty());
    }

    #[test]
    fn install_is_consent_and_settings_revokes() {
        let mut d = Decisions::default();
        let declared = v(&["files.pictures"]);
        d.allow_declared(APP, &declared);
        assert_eq!(d.effective(APP, &declared, &[]), declared);
        assert!(Decisions::default().effective(APP, &declared, &[]).is_empty(), "nothing decided");
        d.set(APP, "files.pictures", false);
        assert!(d.effective(APP, &declared, &[]).is_empty());
        // Revoking an image app's permission sticks too.
        let image = v(&["files.music"]);
        d.set("org.example.Image", "files.music", false);
        assert!(d.effective("org.example.Image", &image, &image).is_empty());
    }

    #[test]
    fn an_update_declaring_something_new_does_not_get_it() {
        let mut d = Decisions::default();
        d.allow_declared(APP, &v(&["files.music"]));
        let updated = v(&["files.music", "files.pictures"]);
        assert_eq!(d.effective(APP, &updated, &[]), v(&["files.music"]));
        // Nor does an image app's update.
        let image = v(&["files.music"]);
        assert_eq!(Decisions::default().effective(APP, &updated, &image), v(&["files.music"]));
    }

    #[test]
    fn only_what_the_running_version_declares_and_camellia_knows() {
        let mut d = Decisions::default();
        d.set(APP, "files.videos", true);
        d.set(APP, "camera", true);
        // Allowed but no longer declared: not granted.
        assert!(d.effective(APP, &v(&["files.music"]), &[]).is_empty());
        // Unknown names are never granted, even declared and allowed.
        assert!(d.effective(APP, &v(&["camera"]), &v(&["camera"])).is_empty());
    }

    #[test]
    fn allow_declared_does_not_regrant_revoked_permissions() {
        let mut d = Decisions::default();
        let declared = v(&["files.music", "files.pictures"]);
        d.allow_declared(APP, &declared);
        d.set(APP, "files.pictures", false);
        // Updating the app via the Store must not undo the user's revocation.
        d.allow_declared(APP, &declared);
        assert_eq!(d.effective(APP, &declared, &[]), v(&["files.music"]));
    }

    #[test]
    fn uninstall_forgets_and_files_round_trip() {
        let mut d = Decisions::default();
        d.allow_declared(APP, &v(&["files.music"]));
        let (back, error) = parse(Some(&to_text(&d)));
        assert_eq!((back, error), (d.clone(), None));
        d.forget(APP);
        assert_eq!(d, Decisions::default());
        assert!(parse(Some("(accounts: {")).1.is_some(), "corrupt is reported");
        assert_eq!(parse(None), (Decisions::default(), None));
    }
}
