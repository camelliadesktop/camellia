// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The application library (E4): the one list of what a user can start.
//!
//! Fuchsia has no `.desktop` analogue and `fuchsia.element.Manager` cannot
//! enumerate, so names, icons and URLs come from a document the settings
//! provider serves (`camellia.settings.Library`, defaults in
//! `camellia_settings/data/apps.ron` under per-user overrides). This crate
//! is its schema and the pure rules every reader shares -- the launcher's
//! filter, the dock's favourites, and "activate if running, else launch".
//! [`watch`] is the hanging-get pump for a libcosmic application.
//!
//! The window manager does not depend on this crate: it knows surfaces and
//! windows, not applications.

// The pump needs the client runtime; the `schema` target (the app host's)
// leaves it out.
#[cfg(feature = "watch")]
pub mod watch;

/// E4b: the launcher's categories.
mod category;
pub use category::Category;

// P1: package metadata (`data/app.ron`) and composing the library from it.
pub mod metadata;
/// P7: the permissions an app can declare.
pub mod permissions;

/// N3: names in the reader's language.
pub mod translate;
// P2: the repository's catalogue.
pub mod catalog;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppEntry {
    /// The app id (P1a): `org.camelliadesktop.<Name>`, the libcosmic
    /// `APP_ID` where there is one. It names the element, so it is the key of
    /// the app's storage, and the window manager reports it as each window's
    /// `app_id`, so a running window and its entry meet on it. Unique within a
    /// library.
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// N3: its name in other languages (`el`), until [`AppEntry::localize`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub names: std::collections::BTreeMap<String, String>,
    /// A name from the bundled icon set (K1). Empty or unknown renders the
    /// generic executable icon. P1: for a packaged app, its `icon.fallback`.
    #[serde(default)]
    pub icon: String,
    /// P1: the app's own icon, a file name in [`APP_ICONS_DIR`] (the store's
    /// copy of the package's icon). Empty: draw `icon`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon_file: String,
    /// A component URL for `ProposeElement`, or a `camellia:` verb the
    /// window manager performs itself ([`LaunchKind::Settings`]).
    pub url: String,
    /// Searched with the name.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// E4b: freedesktop's words for what it is ([`Self::category`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    /// Kept out of the launcher (a fixture, a stub).
    #[serde(default)]
    pub hidden: bool,
    /// S4: the file types it opens through Open With, as MIME essences
    /// (`text/plain`) or a whole family (`text/*`). Empty: offered only among
    /// the other apps.
    #[serde(default)]
    pub mime_types: Vec<String>,
    /// F8: the app's panel applet, when it declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applet: Option<AppletEntry>,
}

/// F8: an app's panel applet, as the library carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppletEntry {
    /// The applet's component URL: the app's package, its applet component.
    /// Only the app host reads it (a setting names the app id, never this).
    pub url: String,
    /// Its slot's width, logical pixels.
    pub width: u32,
}

impl Library {
    /// N3: every app's name in the first of `languages` it has.
    pub fn localize(&mut self, languages: &[String]) {
        for app in &mut self.apps {
            app.localize(languages);
        }
    }
}

impl AppEntry {
    /// N3: take the name in the first of `languages` there is one for; the
    /// English one is then found by a search only.
    pub fn localize(&mut self, languages: &[String]) {
        let names = std::mem::take(&mut self.names);
        if let Some(name) = translate::pick(&names, languages) {
            let english = std::mem::replace(&mut self.name, name.clone());
            self.keywords.push(english);
        }
    }

    /// S4: whether it declares `mime` exactly (`Exact`) or by its family
    /// (`text/*`, `Family`).
    pub fn declares(&self, mime: &str) -> Option<Declared> {
        let family = mime.split_once('/').map(|(t, _)| t)?;
        if self.mime_types.iter().any(|m| m.eq_ignore_ascii_case(mime)) {
            Some(Declared::Exact)
        } else if self
            .mime_types
            .iter()
            .any(|m| m.strip_suffix("/*").is_some_and(|t| t.eq_ignore_ascii_case(family)))
        {
            Some(Declared::Family)
        } else {
            None
        }
    }

    /// P1: the app's own icon file, when it has one ([`Library::resolve_icons`]
    /// clears those not on disk); else draw [`Self::icon_name`].
    pub fn icon_file_path(&self) -> Option<std::path::PathBuf> {
        if self.icon_file.is_empty() || self.icon_file.contains('/') {
            return None;
        }
        Some(std::path::Path::new(APP_ICONS_DIR).join(&self.icon_file))
    }

    /// The icon to draw: the entry's, or the generic one.
    pub fn icon_name(&self) -> &str {
        if self.icon.is_empty() { "application-x-executable" } else { &self.icon }
    }

    /// E4b: the launcher's category for it.
    pub fn category(&self) -> Category {
        Category::of(&self.categories)
    }

    /// Whether `url` is a window-manager verb rather than a component.
    pub fn is_verb(&self) -> bool {
        self.url.starts_with("camellia:")
    }
}

/// The document.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Library {
    #[serde(default)]
    pub apps: Vec<AppEntry>,
    /// P1: the default order of `apps`, by id (`metadata::compose`); apps
    /// not listed follow by name. Readers use document order and ignore it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    /// The dock's favourites, in order, by id.
    #[serde(default)]
    pub favorites: Vec<String>,
    /// S4: the user's default app per file type (MIME essence to app id),
    /// written only through `camellia.settings.AssociationsManager`.
    #[serde(default)]
    pub default_apps: BTreeMap<String, String>,
}

/// S4: how an app declares a type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Declared {
    Exact,
    Family,
}

impl Library {
    pub fn by_id(&self, id: &str) -> Option<&AppEntry> {
        self.apps.iter().find(|a| a.id == id)
    }

    /// The entries the launcher lists, in document order.
    pub fn visible(&self) -> impl Iterator<Item = &AppEntry> {
        self.apps.iter().filter(|a| !a.hidden)
    }

    /// The favourites, resolved, in order. An unknown id is skipped (the
    /// caller may warn) and a duplicate collapses to its first mention.
    pub fn favorites(&self) -> Vec<&AppEntry> {
        let mut out: Vec<&AppEntry> = Vec::with_capacity(self.favorites.len());
        for id in &self.favorites {
            if out.iter().any(|a| &a.id == id) {
                continue;
            }
            if let Some(a) = self.by_id(id) {
                out.push(a);
            }
        }
        out
    }

    /// S4: the apps that open a file of type `mime`, best first: the user's
    /// default (if it is still in the library), then for `mime` and each of
    /// its `parents` in turn (nearest first, `camellia_mime::parents`), the
    /// apps declaring it exactly, then those declaring its family. Hidden
    /// apps are never offered; each app appears once.
    pub fn handlers_for(&self, mime: &str, parents: &[&str]) -> Vec<&AppEntry> {
        let mut chosen: Vec<&AppEntry> = Vec::new();
        if let Some(app) = self.user_default(mime) {
            chosen.push(app);
        }
        for m in std::iter::once(mime).chain(parents.iter().copied()) {
            for want in [Declared::Exact, Declared::Family] {
                for app in self.visible().filter(|a| a.declares(m) == Some(want)) {
                    if !chosen.iter().any(|c| c.id == app.id) {
                        chosen.push(app);
                    }
                }
            }
        }
        chosen
    }

    /// S4: the app a double-click uses: the user's default, else the first
    /// app [`Self::handlers_for`] offers.
    pub fn default_for(&self, mime: &str, parents: &[&str]) -> Option<&AppEntry> {
        self.handlers_for(mime, parents).into_iter().next()
    }

    /// S4: the user's default for `mime` exactly, when it names an app still
    /// in the library and not hidden. A stale default is ignored, not an
    /// error: the user changes it when they next choose.
    pub fn user_default(&self, mime: &str) -> Option<&AppEntry> {
        let id = self.default_apps.get(&mime.to_ascii_lowercase())?;
        self.by_id(id).filter(|a| !a.hidden)
    }

    /// P1: forget the icon files that are not on disk (no `app_icons` route,
    /// a copy the store could not make), so their fallback names are drawn.
    /// Checks the file system: call it when a library arrives, not per frame.
    pub fn resolve_icons(&mut self) {
        for app in &mut self.apps {
            if app.icon_file_path().is_some_and(|p| !p.is_file()) {
                app.icon_file.clear();
            }
        }
    }

    /// Favourite ids that name no entry.
    pub fn unknown_favorites(&self) -> Vec<&str> {
        self.favorites.iter().filter(|id| self.by_id(id).is_none()).map(String::as_str).collect()
    }
}

/// Parse the document. A document that does not parse yields an empty
/// library and the error. Duplicate ids keep the first entry (reported in
/// the returned warnings); an entry whose `id` is not a valid app id is
/// kept but reported, since launching it would fail.
pub fn parse(document: &str) -> (Library, Vec<String>) {
    let parsed: Result<Library, _> = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(document);
    let mut lib = match parsed {
        Ok(l) => l,
        Err(e) => return (Library::default(), vec![format!("library does not parse: {e}")]),
    };
    let mut warnings = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    lib.apps.retain(|a| {
        if seen.contains(&a.id) {
            warnings.push(format!("duplicate app id {:?} dropped", a.id));
            false
        } else {
            seen.push(a.id.clone());
            true
        }
    });
    for a in &lib.apps {
        if a.id.is_empty() {
            warnings.push(format!("app {:?} has an empty id", a.name));
        } else if !is_app_id(&a.id) {
            warnings.push(format!(
                "app {:?}: id {:?} is not {APP_ID_PREFIX}<Name> made of [A-Za-z0-9_.-]",
                a.name, a.id
            ));
        }
    }
    for id in lib.unknown_favorites() {
        warnings.push(format!("favourite {id:?} is not in the library"));
    }
    (lib, warnings)
}

/// P1: where the shell sees the applications' own icons (the store's
/// `app_icons` directory, routed read-only).
pub const APP_ICONS_DIR: &str = "/app_icons";

/// Every Camellia app id starts with this.
pub const APP_ID_PREFIX: &str = "org.camelliadesktop.";

/// Whether `id` is a Camellia app id: the prefix, then a name, and only the
/// characters a component name allows, since the id becomes the element's
/// component name. It may not end in `.<number>`: that is another instance of
/// an app ([`instance_name`]).
pub fn is_app_id(id: &str) -> bool {
    id.strip_prefix(APP_ID_PREFIX)
        .is_some_and(|name| name.starts_with(|c: char| c.is_ascii_alphanumeric()))
        && is_component_name(id)
        && app_of(id) == id
}

/// New Window: the element name of an app's `n`th instance; the first is named
/// with the app id itself. See
/// //src/camellia/documentation/new_window.md.
pub fn instance_name(app_id: &str, n: u32) -> String {
    format!("{app_id}.{n}")
}

/// The app id of the element `name`, whichever instance of the app it is.
pub fn app_of(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((id, n))
            if !id.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            id
        }
        _ => name,
    }
}

/// P3b: whether `name` can be an element (component) name, and so a single
/// folder name a path cannot be built from: `[A-Za-z0-9_.-]`, at most
/// `MAX_APP_ID_LEN`, not `.` or `..`. Every element name is one (a test
/// fixture's `org.cosmic.OpenDialogDemo` too); an app id is one with the
/// Camellia prefix ([`is_app_id`]). The one validator: the files service
/// uses these.
pub fn is_component_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= MAX_APP_ID_LEN
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// A dynamic child's name may be up to 1024 bytes (`cm_types::LongName`);
/// an app id is held far below that.
pub const MAX_APP_ID_LEN: usize = 255;

/// The entries `query` finds, ignoring case, best first: its name starts with
/// it, then a word of the name does, then the name contains it, then a keyword
/// does. Alike ones are by name. A blank query finds every one.
pub fn search<'a>(
    entries: impl IntoIterator<Item = &'a AppEntry>,
    query: &str,
) -> Vec<&'a AppEntry> {
    let q = query.trim().to_lowercase();
    let mut found: Vec<(u8, String, &AppEntry)> = entries
        .into_iter()
        .filter_map(|a| {
            let name = a.name.to_lowercase();
            let rank = if name.starts_with(&q) {
                0
            } else if name.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) {
                1
            } else if name.contains(&q) {
                2
            } else if a.keywords.iter().any(|k| k.to_lowercase().contains(&q)) {
                3
            } else {
                return None;
            };
            Some((rank, name, a))
        })
        .collect();
    found.sort_by(|a, b| (a.0, &a.1, &a.2.id).cmp(&(b.0, &b.1, &b.2.id)));
    found.into_iter().map(|(_, _, a)| a).collect()
}

/// A running window, as much of it as the launch rule needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningWindow {
    pub id: u64,
    pub app_id: String,
}

/// What choosing an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchKind {
    /// Focus, raise and un-minimize this window (`WindowManager.Activate`).
    Activate(u64),
    /// `camellia.apps.Launcher.Launch` this app id (P1a §9): the app host
    /// looks up its URL and display name and names the element with the id.
    Launch(String),
    /// `WindowManager.OpenSettings` (G6).
    Settings,
    /// P5: `WindowManager.OpenStore`.
    Store,
    /// M1: `WindowManager.OpenMonitor`.
    Monitor,
    /// A `camellia:` verb nobody implements.
    UnknownVerb(String),
}

/// A running application is activated -- its topmost window, `windows`
/// being bottom-to-top in stacking order as `WatchWindows` lists them;
/// otherwise it is launched. The dock's click rule, minus the cycling.
pub fn launch_kind(entry: &AppEntry, windows: &[RunningWindow]) -> LaunchKind {
    if let Some(w) = windows.iter().rev().find(|w| w.app_id == entry.id) {
        return LaunchKind::Activate(w.id);
    }
    match entry.url.strip_prefix("camellia:") {
        Some("settings") => LaunchKind::Settings,
        Some("store") => LaunchKind::Store,
        Some("monitor") => LaunchKind::Monitor,
        Some(other) => LaunchKind::UnknownVerb(other.to_string()),
        None => LaunchKind::Launch(entry.id.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGED: &str = include_str!("../../camellia_settings/data/apps.ron");
    const ICONS: &str = include_str!("../../camellia_icons/icon_sources.gni");

    /// P1: every bundled application's `data/app.ron`, by package name. A
    /// new application adds its file here (and to BUILD.gn's inputs).
    const APP_RONS: &[(&str, &str)] = &[
        ("cosmic_gallery_app_pkg", include_str!("../../cosmic_gallery_app/app.ron")),
        ("cosmic_gallery_gpu_app_pkg", include_str!("../../cosmic_gallery_app/gpu_app.ron")),
        ("camellia_files", include_str!("../../camellia_files/app.ron")),
        ("camellia_edit", include_str!("../../camellia_edit/app.ron")),
        ("camellia_calculator", include_str!("../../camellia_calculator/app.ron")),
        ("cosmic_hello_app_pkg", include_str!("../../cosmic_hello_app/app.ron")),
        ("cosmic_multi_window_app_pkg", include_str!("../../cosmic_multi_window_app/app.ron")),
        (
            "cosmic_multi_window_gpu_app_pkg",
            include_str!("../../cosmic_multi_window_app/gpu_app.ron"),
        ),
        ("camellia_play", include_str!("../../camellia_play/app.ron")),
        ("hello_world_app_pkg", include_str!("../../hello_world_app/app.ron")),
    ];

    /// The library as an image without installed apps composes it: the
    /// system part of `apps.ron` and every bundled `app.ron`, with the URLs
    /// the store composes.
    fn bundled() -> Library {
        let (system, _) = parse(PACKAGED);
        let packaged: Vec<_> = APP_RONS
            .iter()
            .map(|(package, text)| {
                let metadata = metadata::parse_metadata(text)
                    .unwrap_or_else(|e| panic!("{package}/app.ron: {e}"));
                metadata::PackagedApp {
                    package: package.to_string(),
                    url: format!(
                        "fuchsia-pkg://camelliadesktop.org/{package}#{}",
                        metadata.component
                    ),
                    icon_file: format!("{}.svg", metadata.id),
                    metadata,
                }
            })
            .collect();
        let (lib, warnings) = metadata::compose(&system, &packaged);
        assert!(warnings.is_empty(), "{warnings:?}");
        lib
    }

    /// N3: what the shell shows as an app's name is Camellia's language or
    /// English, and both find it in the launcher.
    #[test]
    fn a_localized_app_is_found_by_either_name() {
        let mut library = bundled();
        let id = format!("{APP_ID_PREFIX}Files");
        library.localize(&["el-GR".into(), "en-US".into()]);
        assert_eq!(library.by_id(&id).unwrap().name, "Αρχεία");
        for query in ["αρχεία", "files"] {
            let found = search(library.visible(), query);
            assert!(found.iter().any(|a| a.id == id), "{query}");
        }
        let mut english = bundled();
        english.localize(&["en-US".into(), "el".into()]);
        assert_eq!(english.by_id(&id).unwrap().name, "Files");
    }

    /// P3: apps offered only by the repository: their metadata is held to the
    /// same rules, though no image lists them.
    #[test]
    fn repository_only_apps_have_valid_metadata() {
        for (package, text) in [("camellia_sample", include_str!("../../camellia_sample/app.ron"))]
        {
            let m = metadata::parse_metadata(text).unwrap_or_else(|e| panic!("{package}: {e}"));
            assert_eq!(m.icon.file, "data/icon.svg", "{package}");
            assert!(ICONS.contains(&format!("\"icons/{}.svg\"", m.icon.fallback)), "{package}");
            assert!(APP_RONS.iter().all(|(p, _)| *p != package), "{package} is not in the image");
        }
    }

    /// P1: every bundled app names the icon `camellia_app_package()` installs
    /// (`data/icon.svg`), and a fallback the system icon set has.
    #[test]
    fn every_bundled_app_names_its_packaged_icon() {
        for (package, text) in APP_RONS {
            let m = metadata::parse_metadata(text).unwrap();
            assert_eq!(m.icon.file, "data/icon.svg", "{package}");
            assert!(
                ICONS.contains(&format!("\"icons/{}.svg\"", m.icon.fallback)),
                "{package}: fallback icon {:?} is not in camellia_icons",
                m.icon.fallback
            );
            if matches!(*package, "camellia_files" | "camellia_edit") {
                assert!(
                    m.developer.name.contains("COSMIC Project")
                        && m.developer.name.contains("Camellia Contributors"),
                    "{package}: expected COSMIC + Camellia attribution, got {:?}",
                    m.developer.name
                );
            } else {
                assert_eq!(m.developer.name, "Camellia Desktop contributors", "{package}");
            }
        }
    }

    /// P1 moved every application's entry into its package; the library an
    /// image composes is the one `apps.ron` listed before (ids, order,
    /// names, icons, URLs, keywords, types, favourites), so nothing a user
    /// sees moves.
    #[test]
    fn the_composed_library_is_the_library_before_p1() {
        let (before, warnings) = parse(include_str!("../testdata/apps_before_p1.ron"));
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut now = bundled();
        // P1 added each app's own icon file; the fallback is the old name.
        for a in &mut now.apps {
            a.icon_file.clear();
            // N3 added the other languages' names.
            a.names.clear();
            // E4b added the launcher's categories.
            a.categories.clear();
        }
        // P5 added the Store (a verb, like Settings).
        now.apps.retain(|a| a.id != format!("{APP_ID_PREFIX}Store"));
        // M1 added the System Monitor (a verb too).
        now.apps.retain(|a| a.id != format!("{APP_ID_PREFIX}SystemMonitor"));
        now.apps.retain(|a| a.id != format!("{APP_ID_PREFIX}Calculator"));
        // W3a added the Gallery built for the GPU.
        now.apps.retain(|a| a.id != format!("{APP_ID_PREFIX}CosmicGalleryGpu"));
        // W4 added the multi-window fixture built for the GPU (hidden).
        now.apps.retain(|a| a.id != format!("{APP_ID_PREFIX}CosmicMultiWindowGpu"));
        assert_eq!(now.apps, before.apps);
        assert_eq!(
            now.favorites,
            vec![
                format!("{APP_ID_PREFIX}Files"),
                format!("{APP_ID_PREFIX}Edit"),
                format!("{APP_ID_PREFIX}Play"),
            ]
        );
        assert_eq!(now.default_apps, before.default_apps);
    }

    fn entry(id: &str, name: &str, keywords: &[&str]) -> AppEntry {
        AppEntry {
            id: format!("{APP_ID_PREFIX}{id}"),
            name: name.into(),
            names: Default::default(),
            icon: String::new(),
            icon_file: String::new(),
            url: format!("fuchsia-pkg://fuchsia.com/{id}_pkg#meta/{id}.cm"),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            categories: Vec::new(),
            hidden: false,
            mime_types: Vec::new(),
            applet: None,
        }
    }

    fn handler(id: &str, types: &[&str]) -> AppEntry {
        AppEntry { mime_types: types.iter().map(|t| t.to_string()).collect(), ..entry(id, id, &[]) }
    }

    fn ids(apps: Vec<&AppEntry>) -> Vec<&str> {
        apps.into_iter().map(|a| a.id.strip_prefix(APP_ID_PREFIX).unwrap()).collect()
    }

    #[test]
    fn the_packaged_library_is_sound() {
        let (lib, warnings) = parse(&metadata::to_ron(&bundled()));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(lib.apps.len() >= 5);
        for a in &lib.apps {
            assert!(!a.name.is_empty(), "{}: needs a name", a.id);
            assert!(
                ICONS.contains(&format!("\"icons/{}.svg\"", a.icon)),
                "{}: icon {:?} is not in camellia_icons",
                a.id,
                a.icon
            );
            if !a.is_verb() {
                assert!(a.url.contains("#meta/"), "{}: not a component URL", a.id);
            }
        }
        assert!(lib.by_id("org.camelliadesktop.Settings").is_some_and(|a| a.is_verb()));
        assert_eq!(lib.favorites().len(), lib.favorites.len());
    }

    #[test]
    fn parse_reports_duplicates_bad_ids_and_unknown_favourites() {
        let doc = r#"(apps: [
            (id: "org.camelliadesktop.A", name: "A", url: "fuchsia-pkg://x/a#meta/a.cm"),
            (id: "org.camelliadesktop.A", name: "A2", url: "fuchsia-pkg://x/a#meta/a.cm"),
            (id: "b", name: "B", url: "fuchsia-pkg://x/b#meta/c.cm"),
        ], favorites: ["org.camelliadesktop.A", "zzz", "org.camelliadesktop.A"])"#;
        let (lib, warnings) = parse(doc);
        assert_eq!(lib.apps.len(), 2);
        assert_eq!(lib.apps[0].name, "A");
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(lib.favorites().len(), 1, "unknown skipped, duplicate collapsed");
        let (empty, w) = parse("nope");
        assert_eq!(empty, Library::default());
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn visible_excludes_hidden_and_keeps_order() {
        let mut lib = Library {
            apps: vec![entry("a", "A", &[]), entry("b", "B", &[])],
            ..Default::default()
        };
        lib.apps[0].hidden = true;
        let v: Vec<&str> = lib.visible().map(|a| a.name.as_str()).collect();
        assert_eq!(v, vec!["B"]);
    }

    #[test]
    fn a_search_ignores_case_and_puts_the_best_match_first() {
        let apps = vec![
            entry("play", "Play", &["video", "edit"]),
            entry("credit", "Credits", &[]),
            entry("text", "Text Editor", &["notes"]),
            entry("edit", "Edit", &[]),
            entry("hello", "Hello", &["counter"]),
        ];
        let names = |q: &str| search(&apps, q).iter().map(|a| a.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("EDIT"), vec!["Edit", "Text Editor", "Credits", "Play"]);
        assert_eq!(names(" vid "), vec!["Play"]);
        assert_eq!(names("  "), vec!["Credits", "Edit", "Hello", "Play", "Text Editor"]);
        assert!(names("zzz").is_empty());
    }

    /// E4b: where the apps Camellia ships are in the launcher.
    #[test]
    fn every_bundled_app_is_in_its_category() {
        let library = bundled();
        let of = |id: &str| library.by_id(&format!("{APP_ID_PREFIX}{id}")).unwrap().category();
        assert_eq!(of("Edit"), Category::Productivity);
        assert_eq!(of("Play"), Category::Media);
        for id in ["Files", "Settings", "Store", "SystemMonitor"] {
            assert_eq!(of(id), Category::System, "{id}");
        }
        assert_eq!(of("Calculator"), Category::Utilities);
    }

    #[test]
    fn launch_kind_activates_the_topmost_running_window_else_launches() {
        let e = entry("Hello", "Hello", &[]);
        let windows = vec![
            RunningWindow { id: 1, app_id: e.id.clone() },
            RunningWindow { id: 2, app_id: "other".into() },
            RunningWindow { id: 3, app_id: e.id.clone() },
        ];
        assert_eq!(launch_kind(&e, &windows), LaunchKind::Activate(3));
        assert_eq!(launch_kind(&e, &[]), LaunchKind::Launch(e.id.clone()), "a launch is by app id");
        let mut s = entry("Settings", "Settings", &[]);
        s.url = "camellia:settings".into();
        assert_eq!(launch_kind(&s, &[]), LaunchKind::Settings);
        let store = AppEntry {
            url: "camellia:store".into(),
            id: format!("{APP_ID_PREFIX}Store"),
            ..s.clone()
        };
        assert_eq!(launch_kind(&store, &[]), LaunchKind::Store);
        let monitor = AppEntry {
            url: "camellia:monitor".into(),
            id: format!("{APP_ID_PREFIX}SystemMonitor"),
            ..s.clone()
        };
        assert_eq!(launch_kind(&monitor, &[]), LaunchKind::Monitor);
        assert_eq!(
            launch_kind(&s, &[RunningWindow { id: 9, app_id: s.id.clone() }]),
            LaunchKind::Activate(9),
            "a running Settings window is activated, not relaunched"
        );
        s.url = "camellia:lock".into();
        assert_eq!(launch_kind(&s, &[]), LaunchKind::UnknownVerb("lock".into()));
    }

    #[test]
    fn app_ids_are_prefixed_component_names() {
        assert!(is_app_id("org.camelliadesktop.CosmicHello"));
        assert!(is_app_id("org.camelliadesktop.a_b-c.D"));
        for bad in [
            "cosmic_hello_app",
            "org.camelliadesktop.",
            "org.camelliadesktop..X",
            "org.camelliadesktop.Has Space",
            "org.camelliadesktop.Sl/ash",
            "com.example.CosmicHello",
        ] {
            assert!(!is_app_id(bad), "{bad}");
        }
        assert!(!is_app_id(&format!("{APP_ID_PREFIX}{}", "x".repeat(MAX_APP_ID_LEN))));
    }

    /// New Window: an instance's name gives its app back, and no app id can
    /// be taken for one.
    #[test]
    fn an_instance_name_is_its_apps() {
        let id = "org.camelliadesktop.Files";
        assert_eq!(instance_name(id, 2), "org.camelliadesktop.Files.2");
        assert_eq!(app_of(&instance_name(id, 2)), id);
        assert_eq!(app_of(id), id);
        assert_eq!(app_of("org.camelliadesktop.Mp3"), "org.camelliadesktop.Mp3");
        assert_eq!(app_of("plain"), "plain");
        assert_eq!(app_of(".2"), ".2");
        assert_eq!(app_of("x."), "x.");
        assert!(!is_app_id("org.camelliadesktop.Files.2"));
        assert!(!is_app_id("org.camelliadesktop.7"));
    }

    #[test]
    fn component_names_are_single_safe_segments() {
        for good in
            ["org.camelliadesktop.Edit", "org.cosmic.OpenDialogDemo", "elements", "a_b-c.d", "..."]
        {
            assert!(is_component_name(good), "{good}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "has space", "é", &"x".repeat(MAX_APP_ID_LEN + 1)]
        {
            assert!(!is_component_name(bad), "{bad:?}");
        }
    }

    /// For a libcosmic app, `Application::APP_ID` is the source of its id
    /// and its `app.ron` (or, for Settings, `apps.ron`) repeats it; this
    /// keeps the two in step.
    #[test]
    fn libcosmic_apps_declare_their_library_id() {
        let sources = [
            (
                "org.camelliadesktop.CosmicGallery",
                include_str!("../../cosmic_gallery_app/src/main.rs"),
            ),
            (
                "org.camelliadesktop.CosmicGalleryGpu",
                include_str!("../../cosmic_gallery_app/src/main.rs"),
            ),
            ("org.camelliadesktop.CosmicHello", include_str!("../../cosmic_hello_app/src/main.rs")),
            (
                "org.camelliadesktop.Calculator",
                include_str!("../../camellia_calculator/src/app.rs"),
            ),
            (
                "org.camelliadesktop.CosmicMultiWindow",
                include_str!("../../cosmic_multi_window_app/src/main.rs"),
            ),
            (
                "org.camelliadesktop.CosmicMultiWindowGpu",
                include_str!("../../cosmic_multi_window_app/src/main.rs"),
            ),
            (
                "org.camelliadesktop.Settings",
                include_str!("../../camellia_settings_app/src/main.rs"),
            ),
        ];
        let lib = bundled();
        for (id, source) in sources {
            assert!(lib.by_id(id).is_some(), "{id} is not in the library");
            assert!(
                source.contains(&format!("const APP_ID: &'static str = \"{id}\";")),
                "the app listed as {id} does not declare it as its APP_ID"
            );
        }
    }

    #[test]
    fn handlers_come_exact_then_family_then_parents() {
        let lib = Library {
            apps: vec![
                handler("Plain", &["text/plain"]),
                handler("Family", &["text/*"]),
                handler("Rust", &["text/x-rust"]),
                handler("Image", &["image/png"]),
                AppEntry { hidden: true, ..handler("Hidden", &["text/x-rust"]) },
            ],
            ..Default::default()
        };
        // A Rust file: its own type exactly, then its family, then text/plain.
        assert_eq!(
            ids(lib.handlers_for("text/x-rust", &["text/plain"])),
            ["Rust", "Family", "Plain"]
        );
        assert_eq!(ids(lib.handlers_for("text/plain", &[])), ["Plain", "Family"]);
        // JSON is text underneath: only through its parent.
        assert_eq!(ids(lib.handlers_for("application/json", &["text/plain"])), ["Plain", "Family"]);
        assert!(lib.handlers_for("application/pdf", &[]).is_empty());
        assert_eq!(lib.default_for("image/png", &[]).map(|a| a.name.as_str()), Some("Image"));
        assert_eq!(lib.default_for("application/pdf", &[]), None);
    }

    #[test]
    fn the_users_default_comes_first_once() {
        let mut lib = Library {
            apps: vec![
                handler("Plain", &["text/plain"]),
                handler("Other", &[]),
                handler("Edit", &["text/*"]),
            ],
            ..Default::default()
        };
        lib.default_apps.insert("text/plain".into(), format!("{APP_ID_PREFIX}Edit"));
        assert_eq!(ids(lib.handlers_for("text/plain", &[])), ["Edit", "Plain"]);
        // Any app may be chosen, declared or not.
        lib.default_apps.insert("text/plain".into(), format!("{APP_ID_PREFIX}Other"));
        assert_eq!(ids(lib.handlers_for("text/plain", &[])), ["Other", "Plain", "Edit"]);
        // A default for another type does not apply; a stale one is ignored.
        assert_eq!(ids(lib.handlers_for("text/x-rust", &["text/plain"])), ["Edit", "Plain"]);
        lib.default_apps.insert("text/plain".into(), format!("{APP_ID_PREFIX}Gone"));
        assert_eq!(ids(lib.handlers_for("text/plain", &[])), ["Plain", "Edit"]);
    }

    #[test]
    fn mime_types_and_defaults_parse_and_are_optional() {
        let (lib, warnings) = parse(
            r#"(apps: [(id: "org.camelliadesktop.A", url: "x#meta/a.cm", mime_types: ["text/plain"])],
                default_apps: {"text/plain": "org.camelliadesktop.A"})"#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(lib.apps[0].mime_types, ["text/plain"]);
        assert_eq!(
            lib.user_default("text/plain").map(|a| a.id.as_str()),
            Some("org.camelliadesktop.A")
        );
        let (old, _) = parse(r#"(apps: [(id: "org.camelliadesktop.A", url: "x#meta/a.cm")])"#);
        assert!(old.apps[0].mime_types.is_empty() && old.default_apps.is_empty());
    }

    /// The packaged library opens a `.txt` file in the Text Editor.
    #[test]
    fn the_packaged_library_opens_text_in_the_editor() {
        let lib = bundled();
        let txt = lib.default_for("text/plain", &[]).map(|a| a.id.as_str());
        assert_eq!(txt, Some("org.camelliadesktop.Edit"));
        let rust = lib.default_for("text/x-rust", &["text/plain"]).map(|a| a.id.as_str());
        assert_eq!(rust, Some("org.camelliadesktop.Edit"));
        assert!(ids(lib.handlers_for("text/plain", &[])).contains(&"CosmicHello"));
    }
}
