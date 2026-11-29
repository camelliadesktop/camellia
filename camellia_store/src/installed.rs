// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The installed set (P0 §3.2): what `/data/installed.ron` holds, and the
//! list of pinned URLs it gives pkg-cache. Pure; no I/O.

use fuchsia_url::fuchsia_pkg::PinnedAbsolutePackageUrl;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The repository every installed app comes from (P0 §4.2). Base packages
/// are never upgradable, and nothing else is Camellia's to install.
pub const REPOSITORY: &str = "camelliadesktop.org";

/// The second name of the same repository (p0 §3.3). pkg-cache refuses a
/// pinned resolve of a URL it has a pin for, and a pin does not fetch; so a
/// new version of an installed app is fetched under this name, which has no
/// pin, and then pinned under `REPOSITORY`. Blobs are content-addressed, so
/// the name used to fetch them does not matter. Used by the store alone.
pub const STAGING: &str = "staging.camelliadesktop.org";

/// A pinned URL the store will install: its package name and its canonical
/// form.
#[derive(Debug, Clone, PartialEq)]
pub struct Package {
    pub name: String,
    pub url: String,
    /// The same package under `STAGING`, for fetching.
    pub staging_url: String,
}

/// Accepts only a pinned `fuchsia-pkg://camelliadesktop.org/<name>?hash=` URL.
pub fn package(url: &str) -> Option<Package> {
    let pinned = PinnedAbsolutePackageUrl::parse(url).ok()?;
    if pinned.repository().host() != REPOSITORY {
        return None;
    }
    let name = pinned.name().to_string();
    let hash = pinned.hash();
    Some(Package {
        url: pinned.to_string(),
        staging_url: format!("fuchsia-pkg://{STAGING}/{name}?hash={hash}"),
        name,
    })
}

/// `/data/installed.ron`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    /// The pinned URL of each installed package, system-wide (blobs are
    /// shared by every account).
    #[serde(default)]
    pub packages: Vec<String>,
    /// Each account's installed list, by package name. A package is in the
    /// upgradable set only while some account has it.
    #[serde(default)]
    pub accounts: BTreeMap<String, BTreeSet<String>>,
    /// P3b: each installed package's app id, recorded from its `app.ron` when
    /// it was installed: one id, one package. Uninstall names the folders by
    /// this record, not by what a later version says.
    #[serde(default)]
    pub ids: BTreeMap<String, String>,
}

/// P3b: may `package` be installed with app id `id`? `known` are the ids
/// already taken: every image app's and every installed package's, by
/// package. Refused when another package has the id, or when `package` is
/// known under another id (an update may not change its identity).
pub fn identity_ok(known: &BTreeMap<String, String>, package: &str, id: &str) -> bool {
    known.iter().all(|(p, known_id)| if p == package { known_id == id } else { known_id != id })
}

impl Installed {
    /// Records `package` as installed for `account`, replacing any other
    /// version of it (one version per package, system-wide).
    pub fn install(&mut self, package: &Package, account: &str, id: &str) {
        self.ids.insert(package.name.clone(), id.to_string());
        self.packages.retain(|url| {
            PinnedAbsolutePackageUrl::parse(url)
                .map(|p| p.name().to_string() != package.name)
                .unwrap_or(true)
        });
        self.packages.push(package.url.clone());
        self.accounts.entry(account.to_string()).or_default().insert(package.name.clone());
    }

    /// Removes `name` from `account`'s list. False if it was not there. The
    /// URL stays in `packages` while another account has it; `plan` leaves
    /// it out once none does, and `prune` drops it.
    pub fn uninstall(&mut self, name: &str, account: &str) -> bool {
        let removed = self.accounts.get_mut(account).is_some_and(|names| names.remove(name));
        if self.accounts.get(account).is_some_and(BTreeSet::is_empty) {
            self.accounts.remove(account);
        }
        removed
    }

    /// Drops the URLs no account uses, so the file does not grow forever.
    pub fn prune(&mut self) {
        let used: BTreeSet<String> = self.accounts.values().flatten().cloned().collect();
        self.packages.retain(|url| {
            PinnedAbsolutePackageUrl::parse(url)
                .map(|p| used.contains(&p.name().to_string()))
                .unwrap_or(false)
        });
        self.ids.retain(|package, _| used.contains(package));
    }
}

/// Why an entry of `packages` is not handed to pkg-cache.
#[derive(Debug, Clone, PartialEq)]
pub enum Rejected {
    /// Not a pinned `fuchsia-pkg://` package URL.
    NotPinned { url: String, error: String },
    /// A pinned URL from another repository.
    ForeignRepository { url: String },
    /// A second entry for a package already listed; the first wins.
    Duplicate { url: String },
    /// No account has it: uninstalled. Left out, so the first GC after
    /// this boot reclaims its blobs (the map cannot drop an entry, P0 §2).
    Unused { url: String },
}

/// What the store sends at boot.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Pinned URLs for `SetUpgradableUrls`, sorted by package name.
    pub urls: Vec<String>,
    /// How many of `urls` are the image's own (preinstalled) versions.
    pub from_image: usize,
    pub rejected: Vec<Rejected>,
}

/// Reads `installed.ron`. A missing file is an empty set; a corrupt one is
/// an empty set *and* an error to log: the store must still unblock
/// resolution (P0 §3.2), and the image's own copies then run.
pub fn parse(text: Option<&str>) -> (Installed, Option<String>) {
    match text {
        None => (Installed::default(), None),
        Some(text) => match ron::from_str::<Installed>(text) {
            Ok(installed) => (installed, None),
            Err(e) => (Installed::default(), Some(e.to_string())),
        },
    }
}

/// The upgradable set, one pinned URL per package name:
/// - every valid pinned URL of `REPOSITORY` in `installed` that some
///   account uses;
/// - for every other package of `REPOSITORY` the image carries (`image`:
///   its cache packages, pinned at their hashes), the image's version.
///
/// Pinning the preinstalled versions is what keeps a launch offline and on
/// the version the store chose: an unpinned cache package would resolve
/// from the TUF repository first, so every launch would take the
/// repository's newest (p0 §3.4). Entries of `image` from another
/// repository (the platform's own cache packages) are not Camellia's.
pub fn plan(installed: &Installed, image: &[String]) -> Plan {
    let used: BTreeSet<&str> = installed.accounts.values().flatten().map(String::as_str).collect();
    let mut chosen: BTreeMap<String, String> = BTreeMap::new();
    let mut rejected = Vec::new();
    for url in &installed.packages {
        let pinned = match PinnedAbsolutePackageUrl::parse(url) {
            Ok(pinned) => pinned,
            Err(e) => {
                rejected.push(Rejected::NotPinned { url: url.clone(), error: e.to_string() });
                continue;
            }
        };
        if pinned.repository().host() != REPOSITORY {
            rejected.push(Rejected::ForeignRepository { url: url.clone() });
            continue;
        }
        let name = pinned.name().to_string();
        if chosen.contains_key(&name) {
            rejected.push(Rejected::Duplicate { url: url.clone() });
            continue;
        }
        if !used.contains(name.as_str()) {
            rejected.push(Rejected::Unused { url: url.clone() });
            continue;
        }
        chosen.insert(name, pinned.to_string());
    }
    let mut from_image = 0;
    for url in image {
        let Ok(pinned) = PinnedAbsolutePackageUrl::parse(url) else { continue };
        if pinned.repository().host() != REPOSITORY {
            continue;
        }
        let name = pinned.name().to_string();
        if let std::collections::btree_map::Entry::Vacant(entry) = chosen.entry(name) {
            entry.insert(pinned.to_string());
            from_image += 1;
        }
    }
    Plan { urls: chosen.into_values().collect(), from_image, rejected }
}

/// P3: of the pinned URLs (`plan(..).urls`), those the account sees: every
/// image app (preinstalled for everyone; an update of one is system-wide),
/// and the packages the account installed. Nobody logged in: the image's.
pub fn visible(
    installed: &Installed,
    image: &[String],
    pinned: &[String],
    account: Option<&str>,
) -> Vec<String> {
    let image_names: BTreeSet<String> =
        image.iter().filter_map(|u| package(u)).map(|p| p.name).collect();
    let own = account.and_then(|a| installed.accounts.get(a));
    pinned
        .iter()
        .filter(|url| {
            package(url).is_some_and(|p| {
                image_names.contains(&p.name) || own.is_some_and(|o| o.contains(&p.name))
            })
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn url(host: &str, name: &str, hash: &str) -> String {
        format!("fuchsia-pkg://{host}/{name}?hash={hash}")
    }

    fn installed(packages: &[String], accounts: &[(&str, &[&str])]) -> Installed {
        Installed {
            packages: packages.to_vec(),
            accounts: accounts
                .iter()
                .map(|(a, names)| (a.to_string(), names.iter().map(|n| n.to_string()).collect()))
                .collect(),
            ids: Default::default(),
        }
    }

    #[test]
    fn missing_file_is_an_empty_set() {
        assert_eq!(parse(None), (Installed::default(), None));
        assert_eq!(plan(&Installed::default(), &[]), Plan::default());
    }

    #[test]
    fn corrupt_file_is_an_empty_set_and_an_error() {
        let (installed, error) = parse(Some("(packages: [unterminated"));
        assert_eq!(installed, Installed::default());
        assert!(error.is_some());
    }

    #[test]
    fn round_trips_through_ron() {
        let one =
            installed(&[url(REPOSITORY, "camellia_play", H1)], &[("alice", &["camellia_play"])]);
        let text = ron::to_string(&one).unwrap();
        assert_eq!(parse(Some(&text)), (one, None));
    }

    #[test]
    fn fields_default_when_absent() {
        assert_eq!(parse(Some("()")), (Installed::default(), None));
    }

    #[test]
    fn used_packages_are_planned_sorted_by_name() {
        let set = installed(
            &[url(REPOSITORY, "zeta", H1), url(REPOSITORY, "alpha", H2)],
            &[("alice", &["zeta"]), ("bob", &["alpha", "zeta"])],
        );
        assert_eq!(
            plan(&set, &[]),
            Plan {
                urls: vec![url(REPOSITORY, "alpha", H2), url(REPOSITORY, "zeta", H1)],
                from_image: 0,
                rejected: vec![],
            }
        );
    }

    #[test]
    fn unused_packages_are_left_out() {
        let set = installed(&[url(REPOSITORY, "gone", H1)], &[("alice", &[])]);
        let p = plan(&set, &[]);
        assert!(p.urls.is_empty());
        assert_eq!(p.rejected, vec![Rejected::Unused { url: url(REPOSITORY, "gone", H1) }]);
    }

    #[test]
    fn foreign_repositories_are_refused() {
        let set =
            installed(&[url("fuchsia.com", "camellia_play", H1)], &[("a", &["camellia_play"])]);
        assert_eq!(
            plan(&set, &[]).rejected,
            vec![Rejected::ForeignRepository { url: url("fuchsia.com", "camellia_play", H1) }]
        );
    }

    #[test]
    fn unpinned_and_malformed_urls_are_refused() {
        let set = installed(
            &[format!("fuchsia-pkg://{REPOSITORY}/camellia_play"), "not a url".into()],
            &[("a", &["camellia_play"])],
        );
        let p = plan(&set, &[]);
        assert!(p.urls.is_empty());
        assert_eq!(p.rejected.len(), 2);
        assert!(p.rejected.iter().all(|r| matches!(r, Rejected::NotPinned { .. })));
    }

    #[test]
    fn the_first_entry_for_a_package_wins() {
        let set = installed(
            &[url(REPOSITORY, "camellia_play", H1), url(REPOSITORY, "camellia_play", H2)],
            &[("a", &["camellia_play"])],
        );
        let p = plan(&set, &[]);
        assert_eq!(p.urls, vec![url(REPOSITORY, "camellia_play", H1)]);
        assert_eq!(
            p.rejected,
            vec![Rejected::Duplicate { url: url(REPOSITORY, "camellia_play", H2) }]
        );
    }

    #[test]
    fn preinstalled_apps_are_pinned_at_the_image_version() {
        let image = [url(REPOSITORY, "camellia_files", H1), url(REPOSITORY, "camellia_play", H1)];
        let p = plan(&Installed::default(), &image);
        assert_eq!(p.urls, image.to_vec());
        assert_eq!(p.from_image, 2);
    }

    #[test]
    fn an_installed_version_replaces_the_image_version() {
        let set = installed(&[url(REPOSITORY, "camellia_play", H2)], &[("a", &["camellia_play"])]);
        let image = [url(REPOSITORY, "camellia_files", H1), url(REPOSITORY, "camellia_play", H1)];
        let p = plan(&set, &image);
        assert_eq!(
            p.urls,
            vec![url(REPOSITORY, "camellia_files", H1), url(REPOSITORY, "camellia_play", H2)]
        );
        assert_eq!(p.from_image, 1);
    }

    #[test]
    fn an_uninstalled_update_falls_back_to_the_image_version() {
        let set = installed(&[url(REPOSITORY, "camellia_play", H2)], &[("a", &[])]);
        let p = plan(&set, &[url(REPOSITORY, "camellia_play", H1)]);
        assert_eq!(p.urls, vec![url(REPOSITORY, "camellia_play", H1)]);
    }

    #[test]
    fn package_accepts_only_pinned_camellia_urls() {
        let p = package(&url(REPOSITORY, "camellia_play", H1)).unwrap();
        assert_eq!(p.name, "camellia_play");
        assert_eq!(p.url, url(REPOSITORY, "camellia_play", H1));
        assert_eq!(p.staging_url, url(STAGING, "camellia_play", H1));
        assert_eq!(package(&url("fuchsia.com", "camellia_play", H1)), None);
        assert_eq!(package(&format!("fuchsia-pkg://{REPOSITORY}/camellia_play")), None);
    }

    #[test]
    fn install_replaces_the_version_and_adds_the_account() {
        let mut set =
            installed(&[url(REPOSITORY, "camellia_play", H1)], &[("alice", &["camellia_play"])]);
        set.install(
            &package(&url(REPOSITORY, "camellia_play", H2)).unwrap(),
            "bob",
            "org.camelliadesktop.Play",
        );
        assert_eq!(set.ids["camellia_play"], "org.camelliadesktop.Play");
        assert_eq!(set.packages, vec![url(REPOSITORY, "camellia_play", H2)]);
        assert_eq!(plan(&set, &[]).urls, vec![url(REPOSITORY, "camellia_play", H2)]);
        assert!(set.accounts["alice"].contains("camellia_play"));
        assert!(set.accounts["bob"].contains("camellia_play"));
    }

    #[test]
    fn uninstall_by_the_last_account_unpins_at_the_next_plan() {
        let mut set = Installed::default();
        set.install(
            &package(&url(REPOSITORY, "camellia_play", H2)).unwrap(),
            "alice",
            "org.camelliadesktop.Play",
        );
        assert!(set.uninstall("camellia_play", "alice"));
        assert!(!set.uninstall("camellia_play", "alice"));
        assert!(set.accounts.is_empty());
        let p = plan(&set, &[url(REPOSITORY, "camellia_play", H1)]);
        assert_eq!(p.urls, vec![url(REPOSITORY, "camellia_play", H1)]);
        set.prune();
        assert!(set.packages.is_empty());
    }

    #[test]
    fn uninstall_keeps_what_another_account_uses() {
        let mut set = Installed::default();
        let play = package(&url(REPOSITORY, "camellia_play", H2)).unwrap();
        set.install(&play, "alice", "org.camelliadesktop.X");
        set.install(&play, "bob", "org.camelliadesktop.X");
        assert!(set.uninstall("camellia_play", "alice"));
        set.prune();
        assert_eq!(plan(&set, &[]).urls, vec![url(REPOSITORY, "camellia_play", H2)]);
    }

    #[test]
    fn an_account_sees_the_image_and_its_own_apps() {
        let mut set = Installed::default();
        set.install(
            &package(&url(REPOSITORY, "sample", H1)).unwrap(),
            "alice",
            "org.camelliadesktop.Sample",
        );
        set.install(
            &package(&url(REPOSITORY, "counter", H2)).unwrap(),
            "bob",
            "org.camelliadesktop.HelloWorld",
        );
        let image = [url(REPOSITORY, "counter", H1), url(REPOSITORY, "files", H1)];
        let pinned = plan(&set, &image).urls;
        assert_eq!(pinned.len(), 3, "pins are the union: {pinned:?}");
        let names = |account| -> Vec<String> {
            visible(&set, &image, &pinned, account)
                .iter()
                .map(|u| package(u).unwrap().name)
                .collect()
        };
        assert_eq!(names(Some("alice")), ["counter", "files", "sample"]);
        assert_eq!(
            names(Some("bob")),
            ["counter", "files"],
            "bob's update of an image app is the image app"
        );
        assert_eq!(names(None), ["counter", "files"]);
        assert_eq!(names(Some("carol")), ["counter", "files"]);
    }

    #[test]
    fn one_id_one_package() {
        let known: BTreeMap<String, String> = [
            ("camellia_files".to_string(), "org.camelliadesktop.Files".to_string()),
            ("camellia_sample".to_string(), "org.camelliadesktop.Sample".to_string()),
        ]
        .into();
        // A new package with a new id; an update keeping its id.
        assert!(identity_ok(&known, "camellia_new", "org.camelliadesktop.New"));
        assert!(identity_ok(&known, "camellia_sample", "org.camelliadesktop.Sample"));
        // Another package's id (the image's Files); an update changing id.
        assert!(!identity_ok(&known, "evil", "org.camelliadesktop.Files"));
        assert!(!identity_ok(&known, "camellia_sample", "org.camelliadesktop.Other"));
    }

    #[test]
    fn prune_forgets_the_ids_of_what_nobody_has() {
        let mut set = Installed::default();
        set.install(
            &package(&url(REPOSITORY, "sample", H1)).unwrap(),
            "alice",
            "org.camelliadesktop.Sample",
        );
        assert!(set.uninstall("sample", "alice"));
        set.prune();
        assert!(set.ids.is_empty());
    }

    #[test]
    fn other_repositories_in_the_image_are_not_pinned() {
        let p = plan(&Installed::default(), &[url("fuchsia.com", "platform_thing", H1)]);
        assert_eq!(p, Plan::default());
    }
}
