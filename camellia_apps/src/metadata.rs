// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! P1: an application package describes itself in `data/app.ron`, and the
//! library is composed from those files and the system part of `apps.ron`.
//! See //src/camellia/documentation/p1_app_metadata.md.

use serde::{Deserialize, Serialize};

use crate::translate::{self, Translation};
use crate::{AppEntry, Library, is_app_id};

/// Where a package keeps its metadata.
pub const METADATA_PATH: &str = "data/app.ron";

/// `data/app.ron`. Modelled on AppStream (freedesktop), the metadata behind
/// Flathub and COSMIC Store, which maps onto an app store's listing.
/// Required: `id`, `name`, `version`, `component`, `summary`, `icon.file`,
/// `license`, `developer.name`. Screenshots are the catalogue's (P2), not
/// the package's: an installed app does not carry them.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppMetadata {
    /// The app id (P1a), the libcosmic `APP_ID` where there is one.
    pub id: String,
    pub name: String,
    /// One line, at most `MAX_SUMMARY` characters: the listing's subtitle.
    pub summary: String,
    /// N3: the name, summary and permission reasons in other languages, by
    /// language (`el`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub translations: std::collections::BTreeMap<String, Translation>,
    /// `MAJOR.MINOR.PATCH`. The store compares it (an image's copy against a
    /// pinned one), so it must move with every release.
    pub version: String,
    /// The component to launch, within this package: `meta/<name>.cm`.
    pub component: String,
    pub icon: Icon,
    /// The listing's text: paragraphs separated by a blank line; a line
    /// starting with `- ` is a bullet.
    #[serde(default)]
    pub description: String,
    /// What is new in this version.
    #[serde(default)]
    pub release_notes: String,
    pub developer: Developer,
    #[serde(default)]
    pub links: Links,
    /// freedesktop categories; the first is the primary one.
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    /// An SPDX expression.
    pub license: String,
    /// OARS (Open Age Ratings Service) content rating.
    #[serde(default)]
    pub content_rating: ContentRating,
    /// The languages it is translated into (BCP 47).
    #[serde(default)]
    pub languages: Vec<String>,
    /// S4: the file types it opens through Open With.
    #[serde(default)]
    pub mime_types: Vec<String>,
    /// Declared capabilities, each with the reason shown when P7 asks for
    /// consent; informational until P7.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default)]
    pub privacy: Privacy,
    #[serde(default)]
    pub requires: Requires,
    /// Kept out of the launcher.
    #[serde(default)]
    pub hidden: bool,
    /// W3a: the render backend the package was built with
    /// (`camellia_cosmic_stack`'s `render_backend`): `"cpu"` (also when
    /// absent), `"gpu"` or `"cpu+gpu"`. Not a permission: an app built for the
    /// GPU is routed the Vulkan loader without asking
    /// (`permissions::RENDER_GPU`), and only such an app is.
    #[serde(default)]
    pub render: String,
    /// F8: a panel applet, shown behind the `panel.applet` permission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applet: Option<AppletDecl>,
}

/// F8: an app's panel applet, as `app.ron` declares it.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AppletDecl {
    /// Within the app's package: `meta/<name>.cm`.
    pub component: String,
    /// Its slot's width, logical pixels ([`APPLET_WIDTHS`]).
    pub width: u32,
}

/// F8: the widths an applet may ask for.
pub const APPLET_WIDTHS: std::ops::RangeInclusive<u32> = 24..=240;

/// W3a: the values `render` may take.
pub const RENDER_BACKENDS: [&str; 3] = ["cpu", "gpu", "cpu+gpu"];

/// The app's icon: its own file, and a system icon name (K1) for where the
/// file cannot be shown.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Icon {
    /// In this package: `data/<name>.svg` (scalable; required).
    pub file: String,
    #[serde(default)]
    pub fallback: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Developer {
    pub name: String,
    #[serde(default)]
    pub website: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Links {
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub support: String,
    /// Where its source is (a GPL app must say).
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub privacy_policy: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentRating {
    /// The OARS version, `"1.1"`.
    pub oars: String,
    /// OARS attribute to level (`"violence-cartoon": "mild"`); empty means
    /// suitable for everyone.
    #[serde(default)]
    pub ratings: std::collections::BTreeMap<String, String>,
}

impl Default for ContentRating {
    fn default() -> Self {
        Self { oars: "1.1".into(), ratings: Default::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Permission {
    /// A P7 permission name (`files.music`; `permissions::ALL`).
    pub name: String,
    /// Why, in the user's words: shown when P7 asks.
    pub reason: String,
}

/// What an app does with the user's data, like an app store's privacy label.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Privacy {
    /// The kinds of data it collects and sends off the device; empty: none.
    #[serde(default)]
    pub collects: Vec<String>,
    /// Whether it uses the network at all.
    #[serde(default)]
    pub network: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Requires {
    /// The lowest system release it runs on (P0 §6.4); empty: any.
    #[serde(default)]
    pub system: String,
}

/// The listing's subtitle limit.
pub const MAX_SUMMARY: usize = 80;

impl AppMetadata {
    /// The library entry, launched at `url` (composed by whoever knows the
    /// package's repository; never taken from the file).
    ///
    /// `icon_file` is the name of the app's icon in the shell's
    /// `/app_icons` (the store's copy of `icon.file`), empty if there is none.
    pub fn entry(&self, url: String, icon_file: String) -> AppEntry {
        AppEntry {
            id: self.id.clone(),
            name: self.name.clone(),
            names: self
                .translations
                .iter()
                .filter(|(_, t)| !t.name.is_empty())
                .map(|(language, t)| (language.clone(), t.name.clone()))
                .collect(),
            icon: self.icon.fallback.clone(),
            icon_file,
            keywords: self.keywords.clone(),
            categories: self.categories.clone(),
            hidden: self.hidden,
            mime_types: self.mime_types.clone(),
            applet: self.applet.as_ref().map(|a| crate::AppletEntry {
                // The app's package, the applet's component.
                url: format!("{}#{}", url.split('#').next().unwrap_or(&url), a.component),
                width: a.width,
            }),
            url,
        }
    }

    /// N3: take the words of the first of `languages` it is translated into.
    pub fn localize(&mut self, languages: &[String]) {
        let translations = std::mem::take(&mut self.translations);
        let Some(t) = translate::pick(&translations, languages) else { return };
        if !t.name.is_empty() {
            self.name = t.name.clone();
        }
        if !t.summary.is_empty() {
            self.summary = t.summary.clone();
        }
        for p in &mut self.permissions {
            if let Some(reason) = t.reasons.get(&p.name) {
                p.reason = reason.clone();
            }
        }
    }

    /// W3a: whether the app draws with the GPU (and so needs the Vulkan
    /// loader).
    pub fn uses_gpu(&self) -> bool {
        matches!(self.render.as_str(), "gpu" | "cpu+gpu")
    }

    /// The version as numbers, for comparing.
    pub fn version(&self) -> Option<(u64, u64, u64)> {
        parse_version(&self.version)
    }
}

/// `MAJOR.MINOR.PATCH`, digits only.
pub fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|p| {
        if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) { p.parse().ok() } else { None }
    });
    let v = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() { None } else { Some(v) }
}

/// Parses and validates `data/app.ron`.
pub fn parse_metadata(text: &str) -> Result<AppMetadata, String> {
    let metadata: AppMetadata = ron::Options::default()
        .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
        .from_str(text)
        .map_err(|e| format!("app.ron does not parse: {e}"))?;
    validate(&metadata)?;
    Ok(metadata)
}

/// The rules `parse_metadata` applies, for metadata that arrived another
/// way (the catalogue, P2).
pub fn validate(metadata: &AppMetadata) -> Result<(), String> {
    if !is_app_id(&metadata.id) {
        return Err(format!("{:?} is not an app id", metadata.id));
    }
    if metadata.name.trim().is_empty() {
        return Err(format!("{}: empty name", metadata.id));
    }
    if parse_version(&metadata.version).is_none() {
        return Err(format!(
            "{}: version {:?} is not MAJOR.MINOR.PATCH",
            metadata.id, metadata.version
        ));
    }
    let is_component = |c: &str| {
        c.strip_prefix("meta/")
            .and_then(|c| c.strip_suffix(".cm"))
            .is_some_and(|c| !c.is_empty() && !c.contains('/'))
    };
    let component_ok = is_component(&metadata.component);
    if !component_ok {
        return Err(format!(
            "{}: component {:?} is not meta/<name>.cm",
            metadata.id, metadata.component
        ));
    }
    let one_line = |s: &str| s.chars().count() <= MAX_SUMMARY && !s.contains('\n');
    let summary = metadata.summary.trim();
    for (language, t) in &metadata.translations {
        if !translate::is_language_tag(language) {
            return Err(format!("{}: {language:?} is not a language", metadata.id));
        }
        if !one_line(&t.name) || !one_line(&t.summary) {
            return Err(format!(
                "{}: the {language} name and summary must each be one line of at most \
                 {MAX_SUMMARY} characters",
                metadata.id
            ));
        }
        if let Some(p) =
            t.reasons.keys().find(|p| metadata.permissions.iter().all(|q| q.name != **p))
        {
            return Err(format!("{}: a {language} reason for undeclared {p:?}", metadata.id));
        }
        if t.reasons.values().any(|r| r.trim().is_empty()) {
            return Err(format!("{}: an empty {language} reason", metadata.id));
        }
    }
    if summary.is_empty() || !one_line(summary) {
        return Err(format!(
            "{}: summary must be one line of 1..={MAX_SUMMARY} characters",
            metadata.id
        ));
    }
    let icon_ok = metadata
        .icon
        .file
        .strip_prefix("data/")
        .and_then(|f| f.strip_suffix(".svg"))
        .is_some_and(|f| !f.is_empty() && !f.contains('/') && !f.contains(".."));
    if !icon_ok {
        return Err(format!(
            "{}: icon.file {:?} is not data/<name>.svg",
            metadata.id, metadata.icon.file
        ));
    }
    if metadata.license.trim().is_empty() {
        return Err(format!("{}: license is required (SPDX)", metadata.id));
    }
    if metadata.developer.name.trim().is_empty() {
        return Err(format!("{}: developer.name is required", metadata.id));
    }
    if !metadata.requires.system.is_empty() && parse_version(&metadata.requires.system).is_none() {
        return Err(format!(
            "{}: requires.system {:?} is not MAJOR.MINOR.PATCH",
            metadata.id, metadata.requires.system
        ));
    }
    if metadata.permissions.iter().any(|p| p.name.trim().is_empty() || p.reason.trim().is_empty()) {
        return Err(format!("{}: every permission needs a name and a reason", metadata.id));
    }
    // W3a: a render backend Camellia builds.
    if !metadata.render.is_empty() && !RENDER_BACKENDS.contains(&metadata.render.as_str()) {
        return Err(format!(
            "{}: render {:?} is not one of {}",
            metadata.id,
            metadata.render,
            RENDER_BACKENDS.join(", ")
        ));
    }
    // P7: only the permissions Camellia knows (`permissions::ALL`).
    if let Some(p) =
        metadata.permissions.iter().find(|p| crate::permissions::get(&p.name).is_none())
    {
        return Err(format!("{}: unknown permission {:?}", metadata.id, p.name));
    }
    // F8: an applet is a component of the package, of a sane width, and
    // declared exactly when its permission is.
    if let Some(applet) = &metadata.applet {
        if !is_component(&applet.component) || applet.component == metadata.component {
            return Err(format!(
                "{}: applet.component {:?} is not meta/<name>.cm (other than the app's)",
                metadata.id, applet.component
            ));
        }
        if !APPLET_WIDTHS.contains(&applet.width) {
            return Err(format!(
                "{}: applet.width {} is not in {:?}",
                metadata.id, applet.width, APPLET_WIDTHS
            ));
        }
    }
    let declares_applet =
        metadata.permissions.iter().any(|p| p.name == crate::permissions::PANEL_APPLET);
    if metadata.applet.is_some() != declares_applet {
        return Err(format!(
            "{}: an applet and the {} permission go together ({} applet, {} the permission)",
            metadata.id,
            crate::permissions::PANEL_APPLET,
            if metadata.applet.is_some() { "an" } else { "no" },
            if declares_applet { "declares" } else { "does not declare" }
        ));
    }
    // P7b: the privacy label and the network permission say the same thing.
    let declares_network =
        metadata.permissions.iter().any(|p| p.name == crate::permissions::NETWORK);
    if metadata.privacy.network != declares_network {
        return Err(format!(
            "{}: privacy.network is {} but the app {} the network permission",
            metadata.id,
            metadata.privacy.network,
            if declares_network { "declares" } else { "does not declare" }
        ));
    }
    Ok(())
}

/// One application the store has pinned, as `camellia.apps.PackagedApps`
/// sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagedApp {
    /// The package name.
    pub package: String,
    /// The launch URL, composed by the store.
    pub url: String,
    /// The icon's name in `/app_icons` (the store's copy); empty if the
    /// store could not copy it.
    #[serde(default)]
    pub icon_file: String,
    pub metadata: AppMetadata,
}

/// The library: `system` (the `camellia:` verbs, the favourites, the default
/// associations, the order) with one entry per packaged app. A packaged app
/// whose id a system entry (or an earlier package) already has is dropped
/// and reported. Ordered by `system.order`, then by name.
pub fn compose(system: &Library, packaged: &[PackagedApp]) -> (Library, Vec<String>) {
    let mut warnings = Vec::new();
    let mut apps = system.apps.clone();
    for app in packaged {
        if apps.iter().any(|a| a.id == app.metadata.id) {
            warnings.push(format!(
                "{} ({}) duplicates an app id; dropped",
                app.metadata.id, app.package
            ));
            continue;
        }
        apps.push(app.metadata.entry(app.url.clone(), app.icon_file.clone()));
    }
    let rank = |a: &AppEntry| system.order.iter().position(|id| *id == a.id).unwrap_or(usize::MAX);
    // Stable: equal keys keep their relative order.
    apps.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    for id in &system.order {
        if !apps.iter().any(|a| &a.id == id) {
            warnings.push(format!("order names {id:?}, which is not in the library"));
        }
    }
    (Library { apps, ..system.clone() }, warnings)
}

/// The library as a RON document, for `camellia.settings.Library`.
pub fn to_ron(library: &Library) -> String {
    ron::ser::to_string_pretty(library, ron::ser::PrettyConfig::default())
        .expect("a Library always serialises")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::APP_ID_PREFIX;

    /// The smallest valid `app.ron`.
    const REQUIRED: &[&str] = &[
        r#"id: "org.camelliadesktop.Edit""#,
        r#"name: "Edit""#,
        r#"summary: "Edit text""#,
        r#"version: "0.1.0""#,
        r#"component: "meta/edit.cm""#,
        r#"icon: (file: "data/icon.svg", fallback: "accessories-text-editor")"#,
        r#"license: "BSD-3-Clause""#,
        r#"developer: (name: "Camellia Desktop contributors")"#,
    ];

    fn metadata(id: &str, name: &str) -> AppMetadata {
        AppMetadata {
            id: format!("{APP_ID_PREFIX}{id}"),
            name: name.into(),
            version: "1.2.3".into(),
            component: format!("meta/{id}.cm"),
            ..Default::default()
        }
    }

    fn packaged(id: &str, name: &str) -> PackagedApp {
        PackagedApp {
            package: id.to_lowercase(),
            url: format!("fuchsia-pkg://camelliadesktop.org/{}#meta/{id}.cm", id.to_lowercase()),
            icon_file: format!("{APP_ID_PREFIX}{id}.svg"),
            metadata: metadata(id, name),
        }
    }

    /// N3: a translation replaces what it has; the rest stays English, and
    /// what it cannot mean is refused.
    #[test]
    fn a_translation_replaces_what_it_has() {
        let text = |translations: &str| {
            format!(
                "({}, privacy: (network: true), permissions: [(name: \"network\", reason: \"Sync\")], translations: {{{translations}}})",
                REQUIRED.join(", ")
            )
        };
        let mut m = parse_metadata(&text(
            r#""el": (name: "Κείμενο", reasons: {"network": "Συγχρονισμός"})"#,
        ))
        .unwrap();
        let entry = m.entry("url".into(), String::new());
        assert_eq!(entry.names["el"], "Κείμενο");
        m.localize(&["el".into()]);
        assert_eq!((m.name.as_str(), m.summary.as_str()), ("Κείμενο", "Edit text"));
        assert_eq!(m.permissions[0].reason, "Συγχρονισμός");
        let long = "x".repeat(MAX_SUMMARY + 1);
        for bad in [
            r#""Greek": (name: "Κείμενο")"#.to_string(),
            format!(r#""el": (summary: "{long}")"#),
            r#""el": (reasons: {"camera": "x"})"#.to_string(),
            r#""el": (reasons: {"network": " "})"#.to_string(),
        ] {
            assert!(parse_metadata(&text(&bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn versions_are_three_numbers() {
        assert_eq!(parse_version("0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_version("10.20.30"), Some((10, 20, 30)));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1.-2.3", "v1.2.3", "1..3"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
        assert!(parse_version("1.10.0") > parse_version("1.9.9"));
    }

    #[test]
    fn metadata_parses_with_defaults() {
        let m = parse_metadata(&format!("({})", REQUIRED.join(", "))).unwrap();
        assert_eq!(m.name, "Edit");
        assert!(m.mime_types.is_empty() && !m.hidden && m.permissions.is_empty());
        assert_eq!(m.content_rating.oars, "1.1");
        assert!(m.content_rating.ratings.is_empty());
    }

    #[test]
    fn metadata_is_refused_when_it_cannot_be_launched_or_listed() {
        let base = |field: &str| {
            let mut fields = REQUIRED.to_vec();
            fields.retain(|f| !f.starts_with(field.split(':').next().unwrap()));
            fields.push(field);
            format!("({})", fields.join(", "))
        };
        for bad in [
            r#"id: "Edit""#,
            r#"name: " ""#,
            r#"version: "1.0""#,
            r#"component: "bin/edit""#,
            r#"component: "meta/sub/edit.cm""#,
            r#"summary: """#,
            r#"summary: "a summary that is far, far longer than the eighty characters that a listing's subtitle can ever show""#,
            r#"icon: (file: "icon.svg")"#,
            r#"icon: (file: "data/icon.png")"#,
            r#"icon: (file: "data/../meta/x.svg")"#,
            r#"license: "  ""#,
            r#"developer: (name: "")"#,
            r#"requires: (system: "latest")"#,
            r#"permissions: [(name: "files.music", reason: "")]"#,
            r#"permissions: [(name: "media.read", reason: "Unknown")]"#,
            r#"render: "vulkan""#,
            r#"permissions: [(name: "render.gpu", reason: "a declaration, not a permission")]"#,
        ] {
            assert!(parse_metadata(&base(bad)).is_err(), "{bad}");
        }
        // A required field missing altogether.
        let no_license: Vec<_> =
            REQUIRED.iter().filter(|f| !f.starts_with("license")).copied().collect();
        assert!(parse_metadata(&format!("({})", no_license.join(", "))).is_err());
        assert!(parse_metadata("(id: ").is_err());
    }

    #[test]
    fn render_is_cpu_unless_the_app_says_otherwise() {
        let parse = |extra: &str| {
            let mut fields = REQUIRED.to_vec();
            fields.push(extra);
            parse_metadata(&format!("({})", fields.join(", "))).unwrap()
        };
        assert!(!parse("hidden: false").uses_gpu(), "absent is cpu");
        assert!(!parse(r#"render: "cpu""#).uses_gpu());
        assert!(parse(r#"render: "gpu""#).uses_gpu());
        assert!(parse(r#"render: "cpu+gpu""#).uses_gpu());
    }

    #[test]
    fn an_applet_goes_with_its_permission_a_component_and_a_sane_width() {
        let parse = |extra: &[&str]| {
            let mut fields = REQUIRED.to_vec();
            fields.extend_from_slice(extra);
            parse_metadata(&format!("({})", fields.join(", ")))
        };
        const PERMISSION: &str =
            r#"permissions: [(name: "panel.applet", reason: "Show the weather")]"#;
        let m = parse(&[r#"applet: (component: "meta/edit_applet.cm", width: 96)"#, PERMISSION])
            .unwrap();
        assert_eq!(
            m.applet,
            Some(AppletDecl { component: "meta/edit_applet.cm".into(), width: 96 })
        );
        assert!(parse(&[]).unwrap().applet.is_none(), "optional");
        assert!(
            parse(&[r#"applet: (component: "meta/edit_applet.cm", width: 96)"#]).is_err(),
            "no permission"
        );
        assert!(parse(&[PERMISSION]).is_err(), "a permission without an applet");
        assert!(parse(&[r#"applet: (component: "edit_applet", width: 96)"#, PERMISSION]).is_err());
        assert!(
            parse(&[r#"applet: (component: "meta/edit.cm", width: 96)"#, PERMISSION]).is_err(),
            "the app's own"
        );
        assert!(parse(&[r#"applet: (component: "meta/a.cm", width: 8)"#, PERMISSION]).is_err());
        assert!(parse(&[r#"applet: (component: "meta/a.cm", width: 999)"#, PERMISSION]).is_err());
    }

    #[test]
    fn the_entry_carries_the_applet_in_the_apps_package() {
        let mut m = metadata("Weather", "Weather");
        m.applet = Some(AppletDecl { component: "meta/weather_applet.cm".into(), width: 96 });
        let e = m.entry(
            "fuchsia-pkg://camelliadesktop.org/weather?hash=ab#meta/weather.cm".into(),
            String::new(),
        );
        let applet = e.applet.unwrap();
        assert_eq!(
            applet.url,
            "fuchsia-pkg://camelliadesktop.org/weather?hash=ab#meta/weather_applet.cm"
        );
        assert_eq!(applet.width, 96);
        assert!(
            metadata("Edit", "Edit").entry("x#meta/x.cm".into(), String::new()).applet.is_none()
        );
    }

    #[test]
    fn entry_takes_the_url_it_is_given() {
        let mut m = metadata("Edit", "Edit");
        m.icon.fallback = "accessories-text-editor".into();
        let e = m.entry("fuchsia-pkg://camelliadesktop.org/x#meta/x.cm".into(), "x.svg".into());
        assert_eq!(e.url, "fuchsia-pkg://camelliadesktop.org/x#meta/x.cm");
        assert_eq!((e.icon.as_str(), e.icon_file.as_str()), ("accessories-text-editor", "x.svg"));
        assert_eq!(e.id, "org.camelliadesktop.Edit");
    }

    #[test]
    fn compose_orders_by_the_list_then_by_name() {
        let system = Library {
            order: vec![format!("{APP_ID_PREFIX}Zed"), format!("{APP_ID_PREFIX}Mid")],
            ..Default::default()
        };
        let (lib, warnings) = compose(
            &system,
            &[
                packaged("Beta", "beta"),
                packaged("Mid", "Mid"),
                packaged("Alpha", "Alpha"),
                packaged("Zed", "Zed"),
            ],
        );
        let names: Vec<_> = lib.apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Zed", "Mid", "Alpha", "beta"]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn compose_keeps_system_entries_and_drops_duplicate_ids() {
        let mut settings =
            metadata("Settings", "Settings").entry("camellia:settings".into(), String::new());
        settings.icon = "preferences-system".into();
        let system = Library { apps: vec![settings.clone()], ..Default::default() };
        let (lib, warnings) =
            compose(&system, &[packaged("Settings", "Impostor"), packaged("Edit", "Edit")]);
        assert_eq!(lib.apps.len(), 2);
        assert_eq!(lib.by_id(&format!("{APP_ID_PREFIX}Settings")), Some(&settings));
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn compose_reports_order_ids_nobody_has() {
        let system = Library { order: vec![format!("{APP_ID_PREFIX}Gone")], ..Default::default() };
        let (_, warnings) = compose(&system, &[]);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn a_composed_library_round_trips_through_ron() {
        let system =
            Library { favorites: vec![format!("{APP_ID_PREFIX}Edit")], ..Default::default() };
        let (lib, _) = compose(&system, &[packaged("Edit", "Edit")]);
        let (back, warnings) = crate::parse(&to_ron(&lib));
        assert_eq!(back, lib);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn packaged_apps_round_trip_through_ron() {
        let apps = vec![packaged("Edit", "Edit")];
        let text = ron::to_string(&apps).unwrap();
        let back: Vec<PackagedApp> = ron::from_str(&text).unwrap();
        assert_eq!(back, apps);
    }
}
