// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P2: the store fetches the catalogue, keeps the last good copy, and
//! answers what it offers against what is pinned. See
//! //src/camellia/documentation/p2_catalogue.md.

use anyhow::{Context, Error, anyhow};
use camellia_apps::catalog::{CATALOG_PATH, CATALOG_URL, Catalog, parse_catalog};
use camellia_apps::metadata::{PackagedApp, parse_version};
use fidl_camellia_apps as fapps;
use fidl_fuchsia_io as fio;
use fidl_fuchsia_pkg as fpkg;

/// The last good catalogue.
pub const SAVED: &str = "/data/catalog.ron";
const SAVED_TMP: &str = "/data/catalog.ron.tmp";
const PACKAGE_RESOLVER: &str = "/svc/fuchsia.pkg.PackageResolver-pkg-cache";

/// Why a refresh failed; the last good copy is kept either way.
#[derive(Debug)]
pub enum RefreshError {
    Unavailable(Error),
    Invalid(String),
}

/// The saved copy, if there is a valid one.
pub fn load_saved() -> Option<Catalog> {
    let text = std::fs::read_to_string(SAVED).ok()?;
    match parse_catalog(&text) {
        Ok(c) => Some(c),
        Err(e) => {
            log::warn!("P2: the saved catalogue no longer validates ({e}); ignoring it");
            None
        }
    }
}

/// P5: each app's icon from the last good catalogue, `<package>.svg`.
pub const ICONS: &str = "/data/catalog_icons";

/// P6b: the largest icon kept (and so served); `make_catalog.py` and the
/// Store app hold the same limit.
pub const MAX_ICON: usize = 64 * 1024;

/// Fetches the catalogue (unpinned: TUF), validates it, and saves it with
/// its icons (P5).
pub async fn fetch() -> Result<Catalog, RefreshError> {
    let (text, dir) = fetch_text().await.map_err(RefreshError::Unavailable)?;
    let catalog = parse_catalog(&text).map_err(RefreshError::Invalid)?;
    if let Err(e) =
        std::fs::write(SAVED_TMP, &text).and_then(|()| std::fs::rename(SAVED_TMP, SAVED))
    {
        log::warn!("P2: could not save the catalogue: {e}");
    }
    save_icons(&catalog, &dir).await;
    Ok(catalog)
}

/// P5: copies every listed icon (a validated `data/...` path in the
/// catalogue package) to `ICONS/<package>.svg`, atomically each. A missing
/// icon is logged; the Store draws the app's fallback name.
async fn save_icons(catalog: &Catalog, dir: &fio::DirectoryProxy) {
    if let Err(e) = std::fs::create_dir_all(ICONS) {
        log::warn!("P5: cannot create {ICONS}: {e}");
        return;
    }
    for app in catalog.apps.iter().filter(|a| !a.icon.is_empty()) {
        let copied = async {
            let file = fuchsia_fs::directory::open_file(dir, &app.icon, fio::PERM_READABLE).await?;
            let bytes = fuchsia_fs::file::read(&file).await?;
            anyhow::ensure!(
                bytes.len() <= MAX_ICON,
                "{} bytes, over the {MAX_ICON} limit",
                bytes.len()
            );
            let tmp = format!("{ICONS}/.{}.svg.tmp", app.package);
            std::fs::write(&tmp, &bytes)?;
            std::fs::rename(&tmp, icon_path(&app.package))?;
            Ok::<(), Error>(())
        };
        if let Err(e) = copied.await {
            log::warn!("P5: the catalogue's icon for {}: {e:#}", app.package);
        }
    }
}

/// Where `package`'s catalogue icon is kept (a catalogue package name, so a
/// single path segment: `parse_catalog` checked it).
pub fn icon_path(package: &str) -> String {
    format!("{ICONS}/{package}.svg")
}

async fn fetch_text() -> Result<(String, fio::DirectoryProxy), Error> {
    let resolver = fuchsia_component::client::connect_to_protocol_at_path::<
        fpkg::PackageResolverMarker,
    >(PACKAGE_RESOLVER)?;
    let (dir, server_end) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
    resolver
        .resolve(CATALOG_URL, server_end)
        .await
        .context("Resolve")?
        .map_err(|e| anyhow!("resolving {CATALOG_URL}: {e:?}"))?;
    let file = fuchsia_fs::directory::open_file(&dir, CATALOG_PATH, fio::PERM_READABLE).await?;
    Ok((fuchsia_fs::file::read_to_string(&file).await?, dir))
}

/// The catalogue's apps against the pinned ones (`packaged`).
pub fn entries(
    catalog: &Catalog,
    packaged: &[PackagedApp],
    pinned: &[String],
    languages: &[String],
) -> Vec<fapps::CatalogEntry> {
    catalog
        .apps
        .iter()
        .map(|app| {
            let installed = packaged.iter().find(|p| p.package == app.package);
            let pinned_here = pinned.contains(&app.url);
            // P6b: an update is a strictly newer version. Another build at
            // the same version is not one: taken, it could replace a newer
            // build of the image with an older one of the repository.
            let newer = installed.is_some_and(|i| {
                matches!(
                    (parse_version(&app.metadata.version), parse_version(&i.metadata.version)),
                    (Some(offered), Some(running)) if offered > running
                )
            });
            let mut shown = app.metadata.clone();
            shown.localize(languages);
            fapps::CatalogEntry {
                package: Some(app.package.clone()),
                name: Some(shown.name),
                summary: Some(shown.summary),
                version: Some(app.metadata.version.clone()),
                app_id: Some(app.metadata.id.clone()),
                installed_version: installed.map(|i| i.metadata.version.clone()),
                update_available: Some(!pinned_here && newer),
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use camellia_apps::catalog::CatalogApp;
    use camellia_apps::metadata::AppMetadata;

    const H1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn url(package: &str, hash: &str) -> String {
        format!("fuchsia-pkg://camelliadesktop.org/{package}?hash={hash}")
    }

    fn metadata(version: &str) -> AppMetadata {
        AppMetadata { name: "App".into(), version: version.into(), ..Default::default() }
    }

    fn catalog(apps: &[(&str, &str, &str)]) -> Catalog {
        Catalog {
            format: 1,
            apps: apps
                .iter()
                .map(|(package, hash, version)| CatalogApp {
                    package: package.to_string(),
                    url: url(package, hash),
                    metadata: metadata(version),
                    ..Default::default()
                })
                .collect(),
            system: None,
        }
    }

    fn packaged(package: &str, version: &str) -> PackagedApp {
        PackagedApp {
            package: package.into(),
            url: String::new(),
            icon_file: String::new(),
            metadata: metadata(version),
        }
    }

    #[test]
    fn an_update_is_a_strictly_newer_version() {
        let c = catalog(&[
            ("same", H1, "1.0.0"),
            ("newer", H2, "1.1.0"),
            ("older", H2, "0.9.0"),
            ("rebuilt", H2, "1.0.0"),
            ("new", H1, "1.0.0"),
        ]);
        let pinned = [url("same", H1), url("newer", H1), url("older", H1), url("rebuilt", H1)];
        let installed = [
            packaged("same", "1.0.0"),
            packaged("newer", "1.0.0"),
            packaged("older", "1.0.0"),
            packaged("rebuilt", "1.0.0"),
        ];
        let e = entries(&c, &installed, &pinned, &[]);
        let updates: Vec<_> = e
            .iter()
            .map(|e| (e.package.as_deref().unwrap(), e.update_available.unwrap()))
            .collect();
        assert_eq!(
            updates,
            [
                ("same", false),
                ("newer", true),
                ("older", false),
                ("rebuilt", false),
                ("new", false)
            ]
        );
        assert_eq!(e[4].installed_version, None);
        assert_eq!(e[1].installed_version.as_deref(), Some("1.0.0"));
    }
}
