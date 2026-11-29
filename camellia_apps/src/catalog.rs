// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P2: the catalogue, `data/catalog.ron` in the `catalog` package of
//! Camellia's repository: every app the repository offers, at the exact
//! version, with that version's listing. See
//! //src/camellia/documentation/p2_catalogue.md.

use serde::{Deserialize, Serialize};

use crate::metadata::{AppMetadata, parse_version, validate};

/// The catalogue's package, never pinned: each fetch asks the repository.
pub const CATALOG_URL: &str = "fuchsia-pkg://camelliadesktop.org/catalog";
/// Its document within the package.
pub const CATALOG_PATH: &str = "data/catalog.ron";
/// The format this code reads.
pub const FORMAT: u32 = 1;

const PREFIX: &str = "fuchsia-pkg://camelliadesktop.org/";

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub format: u32,
    #[serde(default)]
    pub apps: Vec<CatalogApp>,
    /// The current system release, when the publisher added it.
    #[serde(default)]
    pub system: Option<SystemRelease>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CatalogApp {
    pub package: String,
    /// The version on offer: `fuchsia-pkg://camelliadesktop.org/<package>?hash=<meta.far>`.
    pub url: String,
    /// The icon, in the catalogue package.
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    /// That version's `app.ron`.
    pub metadata: AppMetadata,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Screenshot {
    /// In the catalogue package.
    pub file: String,
    #[serde(default)]
    pub caption: String,
    /// `light` or `dark`; empty: either.
    #[serde(default)]
    pub theme: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SystemRelease {
    pub version: String,
    /// The pinned update package.
    pub update: String,
}

impl Catalog {
    pub fn by_package(&self, package: &str) -> Option<&CatalogApp> {
        self.apps.iter().find(|a| a.package == package)
    }
}

/// `fuchsia-pkg://camelliadesktop.org/<name>?hash=<64 hex>` -> `<name>`.
fn pinned_package(url: &str) -> Option<&str> {
    let (name, hash) = url.strip_prefix(PREFIX)?.split_once("?hash=")?;
    let name_ok = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b));
    let hash_ok =
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    (name_ok && hash_ok).then_some(name)
}

fn in_data(path: &str) -> bool {
    path.strip_prefix("data/")
        .is_some_and(|p| !p.is_empty() && !p.split('/').any(|c| c.is_empty() || c == ".."))
}

/// Parses and validates the catalogue; one bad entry refuses it whole.
pub fn parse_catalog(text: &str) -> Result<Catalog, String> {
    let catalog: Catalog = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(text)
        .map_err(|e| format!("catalog does not parse: {e}"))?;
    if catalog.format != FORMAT {
        return Err(format!("catalog format {} (this store reads {FORMAT})", catalog.format));
    }
    let mut packages = Vec::new();
    let mut ids = Vec::new();
    for app in &catalog.apps {
        let what = &app.package;
        match pinned_package(&app.url) {
            Some(name) if name == app.package => {}
            _ => {
                return Err(format!(
                    "{what}: url {:?} is not this package, pinned, in Camellia's repository",
                    app.url
                ));
            }
        }
        validate(&app.metadata).map_err(|e| format!("{what}: {e}"))?;
        if !app.icon.is_empty() && !in_data(&app.icon) {
            return Err(format!("{what}: icon {:?} is not under data/", app.icon));
        }
        if let Some(s) = app.screenshots.iter().find(|s| !in_data(&s.file)) {
            return Err(format!("{what}: screenshot {:?} is not under data/", s.file));
        }
        if packages.contains(&app.package) || ids.contains(&app.metadata.id) {
            return Err(format!("{what}: listed twice"));
        }
        packages.push(app.package.clone());
        ids.push(app.metadata.id.clone());
    }
    if let Some(system) = &catalog.system {
        if parse_version(&system.version).is_none() || pinned_package(&system.update).is_none() {
            return Err(format!(
                "system release {system:?} is not a version and a pinned update URL"
            ));
        }
    }
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn app_ron(id: &str) -> String {
        format!(
            r#"(id: "org.camelliadesktop.{id}", name: "{id}", summary: "s", version: "0.2.0",
                component: "meta/{id}.cm", icon: (file: "data/icon.svg"), license: "BSD-3-Clause",
                developer: (name: "Camellia Desktop contributors"))"#
        )
    }

    fn entry(package: &str, id: &str) -> String {
        format!(
            r#"(package: "{package}", url: "{PREFIX}{package}?hash={H}", icon: "data/icons/{package}.svg",
                metadata: {})"#,
            app_ron(id)
        )
    }

    fn catalog(entries: &[String], system: &str) -> String {
        format!("(format: 1, apps: [{}], {system})", entries.join(", "))
    }

    #[test]
    fn a_valid_catalogue_parses() {
        let c = parse_catalog(&catalog(
            &[entry("edit", "Edit"), entry("play", "Play")],
            &format!(r#"system: Some((version: "0.1.0", update: "{PREFIX}update?hash={H}"))"#),
        ))
        .unwrap();
        assert_eq!(c.apps.len(), 2);
        assert_eq!(c.by_package("play").unwrap().metadata.version, "0.2.0");
        assert_eq!(c.system.unwrap().version, "0.1.0");
        assert!(parse_catalog("(format: 1)").unwrap().apps.is_empty());
    }

    #[test]
    fn a_bad_catalogue_is_refused_whole() {
        let good = entry("edit", "Edit");
        let bad = [
            "(format: 2)".to_string(),
            catalog(&[good.clone(), entry("edit", "Other")], ""),
            catalog(&[good.clone(), entry("other", "Edit")], ""),
            catalog(&[good.replace("?hash=", "?nohash=")], ""),
            catalog(&[good.replace(PREFIX, "fuchsia-pkg://fuchsia.com/")], ""),
            catalog(&[good.replace(r#"package: "edit""#, r#"package: "play""#)], ""),
            catalog(&[good.replace("data/icons/edit.svg", "../icons/edit.svg")], ""),
            catalog(&[good.replace(r#"version: "0.2.0""#, r#"version: "2""#)], ""),
            catalog(&[good.clone()], r#"system: Some((version: "x", update: "y"))"#),
            "(format: 1, apps: [".to_string(),
        ];
        for text in bad {
            assert!(parse_catalog(&text).is_err(), "{text}");
        }
    }

    #[test]
    fn screenshots_must_be_in_the_package() {
        let with = |file: &str| {
            entry("edit", "Edit")
                .replace("metadata:", &format!(r#"screenshots: [(file: "{file}")], metadata:"#))
        };
        assert!(parse_catalog(&catalog(&[with("data/screenshots/edit/1.png")], "")).is_ok());
        assert!(parse_catalog(&catalog(&[with("/data/x.png")], "")).is_err());
    }
}
