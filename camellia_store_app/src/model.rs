// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P5: what each app's row offers, from the catalogue and the account's
//! installed list (documentation/p5_store_app.md §4). Pure.

use fidl_camellia_apps as fapps;

/// One app, as the Store shows it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct AppRow {
    pub package: String,
    pub app_id: String,
    pub name: String,
    pub summary: String,
    /// The catalogue's version.
    pub version: String,
    /// The version this account runs, if any.
    pub installed_version: Option<String>,
    pub update_available: bool,
    /// One of the image's apps (preinstalled for everyone).
    pub in_image: bool,
    /// This account installed it (or an update of it).
    pub installed_by_me: bool,
}

/// The row's main button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Install,
    Update,
    Open,
}

/// What removing it means, if anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// A repository app: ask about its files.
    Uninstall,
    /// An image app this account updated: back to the image's version.
    RemoveUpdate,
}

impl AppRow {
    pub fn primary(&self) -> Primary {
        match (&self.installed_version, self.update_available) {
            (None, _) => Primary::Install,
            (Some(_), true) => Primary::Update,
            (Some(_), false) => Primary::Open,
        }
    }

    /// An image app nobody updated has none: it is part of the system.
    pub fn removal(&self) -> Option<Removal> {
        match (self.installed_by_me, self.in_image) {
            (true, false) => Some(Removal::Uninstall),
            (true, true) => Some(Removal::RemoveUpdate),
            (false, _) => None,
        }
    }

    pub fn is_installed(&self) -> bool {
        self.installed_version.is_some()
    }
}

/// The package a pinned URL names: `fuchsia-pkg://<host>/<package>?hash=...`.
fn package_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let path = rest.split_once('/')?.1;
    Some(path.split(['?', '#']).next().unwrap_or(path))
}

/// Joins the catalogue (`List`) with the account's view (`Installer.List`).
pub fn rows(entries: &[fapps::CatalogEntry], installed: &[fapps::InstalledPackage]) -> Vec<AppRow> {
    let mine = |package: &str| {
        installed.iter().find(|i| i.url.as_deref().and_then(package_of) == Some(package))
    };
    let mut rows: Vec<AppRow> = entries
        .iter()
        .map(|e| {
            let package = e.package.clone().unwrap_or_default();
            let pinned = mine(&package);
            AppRow {
                app_id: e.app_id.clone().unwrap_or_default(),
                name: e.name.clone().unwrap_or_default(),
                summary: e.summary.clone().unwrap_or_default(),
                version: e.version.clone().unwrap_or_default(),
                installed_version: e.installed_version.clone(),
                update_available: e.update_available.unwrap_or(false),
                in_image: pinned.and_then(|p| p.in_image).unwrap_or(false),
                installed_by_me: pinned.and_then(|p| p.installed).unwrap_or(false),
                package,
            }
        })
        .collect();
    rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    rows
}

/// The Installed page: what this account runs.
pub fn installed(rows: &[AppRow]) -> Vec<&AppRow> {
    rows.iter().filter(|r| r.is_installed()).collect()
}

/// The Updates page.
pub fn updates(rows: &[AppRow]) -> Vec<&AppRow> {
    rows.iter().filter(|r| r.primary() == Primary::Update).collect()
}

/// P7: what an app will be able to do, one line per permission Camellia
/// knows: its title and the app's reason ("Read your Pictures: To show
/// them"). Shown before an install, which is the consent.
pub fn permission_lines(permissions: &[camellia_apps::metadata::Permission]) -> Vec<String> {
    permissions
        .iter()
        .filter_map(|p| {
            let known = camellia_apps::permissions::get(&p.name)?;
            Some(format!(
                "{}: {}",
                camellia_app_text::permission_title(known.name, known.title),
                p.reason
            ))
        })
        .collect()
}

/// The description in paragraphs; a line starting with `- ` is a bullet.
pub fn paragraphs(description: &str) -> Vec<String> {
    description
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            p.lines()
                .map(|l| {
                    l.strip_prefix("- ").map(|b| format!("•  {b}")).unwrap_or_else(|| l.to_string())
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(package: &str, installed: Option<&str>, update: bool) -> fapps::CatalogEntry {
        fapps::CatalogEntry {
            package: Some(package.into()),
            name: Some(package.to_uppercase()),
            version: Some("0.2.0".into()),
            installed_version: installed.map(String::from),
            update_available: Some(update),
            app_id: Some(format!("org.camelliadesktop.{package}")),
            ..Default::default()
        }
    }

    fn pinned(package: &str, installed: bool, in_image: bool) -> fapps::InstalledPackage {
        fapps::InstalledPackage {
            url: Some(format!("fuchsia-pkg://camelliadesktop.org/{package}?hash=00")),
            installed: Some(installed),
            in_image: Some(in_image),
            ..Default::default()
        }
    }

    #[test]
    fn each_state_has_its_action() {
        let entries = [
            entry("new", None, false),
            entry("mine", Some("0.2.0"), false),
            entry("old", Some("0.1.0"), true),
            entry("system", Some("0.2.0"), false),
            entry("updated", Some("0.2.0"), false),
        ];
        let installed = [
            pinned("mine", true, false),
            pinned("old", true, false),
            pinned("system", false, true),
            pinned("updated", true, true),
        ];
        let rows = rows(&entries, &installed);
        let by = |p: &str| rows.iter().find(|r| r.package == p).unwrap().clone();
        assert_eq!((by("new").primary(), by("new").removal()), (Primary::Install, None));
        assert_eq!(
            (by("mine").primary(), by("mine").removal()),
            (Primary::Open, Some(Removal::Uninstall))
        );
        assert_eq!(by("old").primary(), Primary::Update);
        assert_eq!((by("system").primary(), by("system").removal()), (Primary::Open, None));
        assert_eq!(by("updated").removal(), Some(Removal::RemoveUpdate));
        assert_eq!(installed_names(&rows), ["MINE", "OLD", "SYSTEM", "UPDATED"]);
        assert_eq!(updates(&rows).len(), 1);
    }

    fn installed_names(rows: &[AppRow]) -> Vec<&str> {
        installed(rows).iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn package_names_come_from_pinned_urls() {
        assert_eq!(
            package_of("fuchsia-pkg://camelliadesktop.org/camellia_sample?hash=ab"),
            Some("camellia_sample")
        );
        assert_eq!(package_of("fuchsia-pkg://camelliadesktop.org/x#meta/x.cm"), Some("x"));
        assert_eq!(package_of("nonsense"), None);
    }

    #[test]
    fn permissions_read_as_titles_with_reasons() {
        use camellia_apps::metadata::Permission;
        let p = |n: &str, r: &str| Permission { name: n.into(), reason: r.into() };
        assert_eq!(
            permission_lines(&[p("files.pictures", "To show them"), p("camera", "x")]),
            ["Read your Pictures: To show them"]
        );
        assert!(permission_lines(&[]).is_empty());
    }

    #[test]
    fn descriptions_become_paragraphs_and_bullets() {
        assert_eq!(paragraphs("One.\n\n- a\n- b\n\n\nTwo."), ["One.", "•  a\n•  b", "Two."]);
    }
}
