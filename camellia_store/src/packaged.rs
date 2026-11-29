// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P1: the store reads each pinned application's `data/app.ron` and serves
//! the list as `camellia.apps.PackagedApps`, from which `camellia_settings`
//! composes the library. See //src/camellia/documentation/p1_app_metadata.md.

use anyhow::{Context, Error, anyhow};
use camellia_apps::metadata::{AppMetadata, METADATA_PATH, PackagedApp, parse_metadata};
use fidl_fuchsia_io as fio;
use fidl_fuchsia_pkg as fpkg;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::installed;

/// pkg-cache's full resolver, which answers an unpinned URL with the pinned
/// version (p0 §4.5).
const PACKAGE_RESOLVER: &str = "/svc/fuchsia.pkg.PackageResolver-pkg-cache";

/// Reads `data/app.ron` from the version of `package` the store pinned: the
/// unpinned URL resolves to it (a pinned URL of a pinned name is refused).
/// Where the store keeps a copy of each listed app's icon, by app id; served
/// read-only to the shell as the `app_icons` directory.
pub const ICONS_DIR: &str = "/data/app_icons";

/// `Ok(None)`: the package has no `app.ron` (a test fixture launched by URL).
/// Also copies the app's icon into `ICONS_DIR`; the icon's file name there,
/// or empty if it could not be copied (the fallback name is drawn).
async fn read(package: &str) -> Result<Option<(AppMetadata, String)>, Error> {
    let resolver = fuchsia_component::client::connect_to_protocol_at_path::<
        fpkg::PackageResolverMarker,
    >(PACKAGE_RESOLVER)?;
    let (dir, server_end) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
    let url = format!("fuchsia-pkg://{}/{package}", installed::REPOSITORY);
    resolver
        .resolve(&url, server_end)
        .await
        .context("Resolve")?
        .map_err(|e| anyhow!("resolving {url}: {e:?}"))?;
    let file = match fuchsia_fs::directory::open_file(&dir, METADATA_PATH, fio::PERM_READABLE).await
    {
        Ok(file) => file,
        Err(e) if e.is_not_found_error() => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("opening {METADATA_PATH}")),
    };
    let text = fuchsia_fs::file::read_to_string(&file).await.context("reading")?;
    let metadata = parse_metadata(&text).map_err(|e| anyhow!("{package}: {e}"))?;
    let icon_file = match copy_icon(&dir, &metadata).await {
        Ok(name) => name,
        Err(e) => {
            log::warn!(
                "P1: {package}: its icon could not be copied ({e:#}); the fallback is drawn"
            );
            String::new()
        }
    };
    Ok(Some((metadata, icon_file)))
}

/// Copies `icon.file` from the package to `ICONS_DIR/<app id>.svg`,
/// atomically. Returns that file name.
async fn copy_icon(dir: &fio::DirectoryProxy, metadata: &AppMetadata) -> Result<String, Error> {
    let file =
        fuchsia_fs::directory::open_file(dir, &metadata.icon.file, fio::PERM_READABLE).await?;
    let bytes = fuchsia_fs::file::read(&file).await?;
    let name = format!("{}.svg", metadata.id);
    let tmp = format!("{ICONS_DIR}/.{name}.tmp");
    std::fs::write(&tmp, &bytes).context("writing")?;
    std::fs::rename(&tmp, format!("{ICONS_DIR}/{name}")).context("renaming")?;
    Ok(name)
}

/// The metadata of every pinned version, read once per version.
#[derive(Default)]
pub struct Packaged {
    /// By pinned URL (a version): its metadata and its icon's name in
    /// `ICONS_DIR`; `None` when it has no usable `app.ron`.
    by_version: HashMap<String, Option<(AppMetadata, String)>>,
    /// What `PackagedApps` sends, sorted by package.
    pub apps: Vec<PackagedApp>,
    pub generation: u64,
}

impl Packaged {
    /// The versions in `pinned` (pinned URLs) whose metadata is not known yet.
    pub fn unread(&self, pinned: &[String]) -> Vec<String> {
        pinned.iter().filter(|url| !self.by_version.contains_key(*url)).cloned().collect()
    }

    /// Reads one version. A package without a usable `app.ron` is logged and
    /// left out of the list; it still launches by URL.
    pub async fn read_version(pinned_url: &str) -> Option<(AppMetadata, String)> {
        let package = installed::package(pinned_url)?;
        match read(&package.name).await {
            Ok(Some(read)) => Some(read),
            Ok(None) => {
                log::info!("P1: {} has no {METADATA_PATH}; not listed", package.name);
                None
            }
            Err(e) => {
                log::warn!("P1: {pinned_url}: {e:#}; not listed");
                None
            }
        }
    }

    /// P7: the metadata of one version already read.
    pub fn metadata_of(&self, pinned_url: &str) -> Option<&AppMetadata> {
        self.by_version.get(pinned_url)?.as_ref().map(|(m, _)| m)
    }

    pub fn record(&mut self, pinned_url: String, metadata: Option<(AppMetadata, String)>) {
        self.by_version.insert(pinned_url, metadata);
    }

    /// P3b: the app id of every package whose metadata has been read, by
    /// package (an image app's, an installed one's).
    pub fn known_ids(&self) -> BTreeMap<String, String> {
        self.by_version
            .iter()
            .filter_map(|(url, read)| {
                let (metadata, _) = read.as_ref()?;
                Some((installed::package(url)?.name, metadata.id.clone()))
            })
            .collect()
    }

    /// Rebuilds the list from `pinned`; true (and a new generation) if it
    /// changed. P3b: one entry per app id: an image app (`image`, by package)
    /// keeps its id against any other package claiming it, otherwise the
    /// first package by name; the store refuses such installs, so this is
    /// defence in depth.
    pub fn rebuild(&mut self, pinned: &[String], image: &BTreeSet<String>) -> bool {
        let mut apps: Vec<PackagedApp> = pinned
            .iter()
            .filter_map(|url| {
                let package = installed::package(url)?;
                let (metadata, icon_file) = self.by_version.get(url)?.clone()?;
                Some(PackagedApp {
                    url: format!(
                        "fuchsia-pkg://{}/{}#{}",
                        installed::REPOSITORY,
                        package.name,
                        metadata.component
                    ),
                    package: package.name,
                    icon_file,
                    metadata,
                })
            })
            .collect();
        apps.sort_by(|a, b| {
            (!image.contains(&a.package), &a.package)
                .cmp(&(!image.contains(&b.package), &b.package))
        });
        let mut seen = BTreeSet::new();
        apps.retain(|a| {
            let first = seen.insert(a.metadata.id.clone());
            if !first {
                log::warn!(
                    "P3b: {} claims {}, which another package has; not listed",
                    a.package,
                    a.metadata.id
                );
            }
            first
        });
        apps.sort_by(|a, b| a.package.cmp(&b.package));
        if apps == self.apps && self.generation > 0 {
            return false;
        }
        self.apps = apps;
        self.generation += 1;
        true
    }

    /// The RON `PackagedApps` sends.
    pub fn to_ron(&self) -> String {
        ron::to_string(&self.apps).expect("PackagedApps always serialise")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn metadata(id: &str) -> AppMetadata {
        AppMetadata {
            id: format!("org.camelliadesktop.{id}"),
            name: id.into(),
            version: "0.1.0".into(),
            component: format!("meta/{}.cm", id.to_lowercase()),
            ..Default::default()
        }
    }

    fn pinned(package: &str) -> String {
        format!("fuchsia-pkg://camelliadesktop.org/{package}?hash={H1}")
    }

    #[test]
    fn rebuild_lists_read_versions_with_composed_urls() {
        let mut p = Packaged::default();
        let urls = vec![pinned("zed_pkg"), pinned("edit_pkg"), pinned("broken_pkg")];
        assert_eq!(p.unread(&urls).len(), 3);
        p.record(urls[0].clone(), Some((metadata("Zed"), "z.svg".into())));
        p.record(urls[1].clone(), Some((metadata("Edit"), String::new())));
        p.record(urls[2].clone(), None);
        assert!(p.unread(&urls).is_empty());
        assert!(p.rebuild(&urls, &BTreeSet::new()));
        let listed: Vec<_> = p.apps.iter().map(|a| (a.package.as_str(), a.url.as_str())).collect();
        assert_eq!(
            listed,
            [
                ("edit_pkg", "fuchsia-pkg://camelliadesktop.org/edit_pkg#meta/edit.cm"),
                ("zed_pkg", "fuchsia-pkg://camelliadesktop.org/zed_pkg#meta/zed.cm"),
            ]
        );
        assert_eq!(p.generation, 1);
        assert_eq!((p.apps[0].icon_file.as_str(), p.apps[1].icon_file.as_str()), ("", "z.svg"));
        assert!(!p.rebuild(&urls, &BTreeSet::new()), "no change, no new generation");
        assert_eq!(p.generation, 1);
    }

    #[test]
    fn an_image_app_keeps_its_id_against_an_impostor() {
        let mut p = Packaged::default();
        let urls = vec![pinned("aaa_impostor"), pinned("files_pkg")];
        p.record(urls[0].clone(), Some((metadata("Files"), String::new())));
        p.record(urls[1].clone(), Some((metadata("Files"), String::new())));
        p.rebuild(&urls, &BTreeSet::from(["files_pkg".to_string()]));
        let listed: Vec<_> = p.apps.iter().map(|a| a.package.as_str()).collect();
        assert_eq!(listed, ["files_pkg"]);
        assert_eq!(p.known_ids().len(), 2);
    }

    #[test]
    fn an_empty_first_list_is_still_a_generation() {
        let mut p = Packaged::default();
        assert!(p.rebuild(&[], &BTreeSet::new()));
        assert_eq!(p.generation, 1);
    }

    #[test]
    fn the_wire_form_round_trips() {
        let mut p = Packaged::default();
        p.record(pinned("edit_pkg"), Some((metadata("Edit"), "e.svg".into())));
        p.rebuild(&[pinned("edit_pkg")], &BTreeSet::new());
        let back: Vec<PackagedApp> = ron::from_str(&p.to_ron()).unwrap();
        assert_eq!(back, p.apps);
    }
}
