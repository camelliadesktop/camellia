// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8a: the `intl` section -- interface languages, the hour cycle, the
//! device's time zone and the login screen's language -- and what it makes
//! of setui's `fuchsia.settings.Intl` (g8_n0_intl_design.md §4).
//!
//! Pure: the document in, the value setui should hold out. The one writer
//! that sends it is `setui.rs`.

use icu::locale::{LanguageIdentifier, Locale, LocaleExpander};
use serde::Deserialize;

/// setui's limit on `IntlSettings.locales`.
pub const MAX_LANGUAGES: usize = 10;
/// The longest tag accepted, after canonicalisation (§4.3).
const MAX_TAG: usize = 128;
/// What every value falls back to if the stored one cannot be used.
const FALLBACK_LANGUAGE: &str = "en-US";
const FALLBACK_ZONE: &str = "UTC";

/// CLDR's Fahrenheit regions (`measurementData`'s temperature): the
/// default unit for a language whose likely region is one of these.
const FAHRENHEIT_REGIONS: &[&str] = &["US", "BS", "BZ", "KY", "PW", "LR", "FM", "MH"];

/// The section as stored. Every scalar is a string (the Settings app edits
/// strings); a missing key is its default.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct Section {
    /// BCP-47, most preferred first; empty means the login language.
    pub languages: Vec<String>,
    /// `auto`, `h23` or `h12`.
    pub hour_cycle: String,
    /// An IANA zone (admin key).
    pub time_zone: String,
    /// The login screen's language, and every account's until it chooses
    /// its own (admin key).
    pub login_language: String,
}

impl Default for Section {
    fn default() -> Self {
        Self {
            languages: Vec::new(),
            hour_cycle: "auto".into(),
            time_zone: FALLBACK_ZONE.into(),
            login_language: FALLBACK_LANGUAGE.into(),
        }
    }
}

#[derive(Deserialize, Default)]
struct Doc {
    #[serde(default)]
    intl: Section,
}

/// The `intl` section of a configuration document (the effective one).
pub fn section(config: &str) -> Result<Section, String> {
    ron::from_str::<Doc>(config).map(|d| d.intl).map_err(|e| e.to_string())
}

/// setui's hour cycle, as Camellia writes it: always, `Unknown` for auto
/// (which makes `intl_services` leave `hc` to CLDR, §0.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HourCycle {
    Auto,
    H12,
    H23,
}

impl HourCycle {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "h12" => Some(Self::H12),
            "h23" => Some(Self::H23),
            _ => None,
        }
    }
}

/// What setui should hold: comparable, so the reconciler writes only on a
/// difference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desired {
    pub locales: Vec<String>,
    pub hour_cycle: HourCycle,
    pub time_zone: String,
    pub fahrenheit: bool,
}

/// One language tag, canonical, with no extensions (setui's own fields
/// carry the hour cycle; nothing else belongs in a stored tag). `None` for
/// anything that is not a well-formed BCP-47 tag within bounds.
pub fn canonical_language(tag: &str) -> Option<String> {
    if tag.is_empty() || tag.len() > MAX_TAG || !tag.is_ascii() {
        return None;
    }
    let locale = Locale::try_from_str(tag).ok()?;
    let canonical = locale.id.to_string();
    (canonical.len() <= MAX_TAG && canonical != "und").then_some(canonical)
}

/// Whether ICU4X's compiled IANA list knows `zone` (the same list Date &
/// Time's picker shows, §4.3), spelled in its own case: ICU4X matches
/// without case, setui's own check does not (`europe/athens` would pass here
/// and be refused there).
pub fn known_zone(zone: &str) -> bool {
    if zone.is_empty() || zone.len() > MAX_TAG || !zone.is_ascii() {
        return false;
    }
    let parsed = icu::time::zone::iana::IanaParserExtended::new().parse(zone);
    parsed.time_zone != icu::time::TimeZone::UNKNOWN && parsed.normalized == zone
}

/// G8a: refuse a section that cannot reach setui. Synchronous, before the
/// layer is committed (§4.3).
pub fn validate(section: &Section) -> Result<(), String> {
    if section.languages.len() > MAX_LANGUAGES {
        return Err(format!("{} languages; at most {MAX_LANGUAGES}", section.languages.len()));
    }
    for tag in section.languages.iter().chain([&section.login_language]) {
        if canonical_language(tag).is_none() {
            return Err(format!("{tag:?} is not a language tag"));
        }
    }
    if HourCycle::parse(&section.hour_cycle).is_none() {
        return Err(format!("hour_cycle {:?}: auto, h23 or h12", section.hour_cycle));
    }
    if !known_zone(&section.time_zone) {
        return Err(format!("{:?} is not a known time zone", section.time_zone));
    }
    Ok(())
}

/// G8a: what setui should hold for the effective section (§4.3). Logged in,
/// the account's languages, or the login language while it has none;
/// logged out, the login language. A value that does not validate (a file
/// written before the check) falls back rather than reaching setui.
pub fn desired(section: &Section, logged_in: bool) -> Desired {
    let login = canonical_language(&section.login_language)
        .unwrap_or_else(|| FALLBACK_LANGUAGE.to_string());
    let mut locales: Vec<String> = Vec::new();
    if logged_in {
        for tag in section.languages.iter().filter_map(|t| canonical_language(t)) {
            if !locales.contains(&tag) && locales.len() < MAX_LANGUAGES {
                locales.push(tag);
            }
        }
    }
    if locales.is_empty() {
        locales.push(login);
    }
    let fahrenheit = fahrenheit_for(&locales[0]);
    Desired {
        locales,
        hour_cycle: HourCycle::parse(&section.hour_cycle).unwrap_or(HourCycle::Auto),
        time_zone: if known_zone(&section.time_zone) {
            section.time_zone.clone()
        } else {
            FALLBACK_ZONE.to_string()
        },
        fahrenheit,
    }
}

/// The temperature unit for a language: its region, or its likely region
/// (`en` is the United States, `el` Greece).
fn fahrenheit_for(tag: &str) -> bool {
    let Ok(mut id) = LanguageIdentifier::try_from_str(tag) else { return false };
    if id.region.is_none() {
        LocaleExpander::new_common().maximize(&mut id);
    }
    id.region.is_some_and(|r| FAHRENHEIT_REGIONS.contains(&r.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(languages: &[&str], hour_cycle: &str) -> Section {
        Section {
            languages: languages.iter().map(|l| l.to_string()).collect(),
            hour_cycle: hour_cycle.into(),
            ..Section::default()
        }
    }

    #[test]
    fn the_shipped_defaults_are_valid() {
        let section = section(crate::DEFAULTS).unwrap();
        assert_eq!(section, Section::default());
        validate(&section).unwrap();
    }

    #[test]
    fn a_document_without_the_section_has_the_defaults() {
        assert_eq!(section("(scale: (factor: 1.0))").unwrap(), Section::default());
        assert_eq!(
            section("(intl: (time_zone: \"Europe/Athens\"))").unwrap().time_zone,
            "Europe/Athens"
        );
    }

    #[test]
    fn tags_are_canonical_without_extensions() {
        assert_eq!(canonical_language("EL-gr").as_deref(), Some("el-GR"));
        assert_eq!(canonical_language("en-GB-u-hc-h12").as_deref(), Some("en-GB"));
        assert_eq!(canonical_language("en-150").as_deref(), Some("en-150"));
        assert_eq!(canonical_language("sr-latn").as_deref(), Some("sr-Latn"));
        assert_eq!(canonical_language("en-US-x-fxdef").as_deref(), Some("en-US"));
        for bad in ["", "und", "not a tag", "en_US!", "ελ", &"a".repeat(129)] {
            assert_eq!(canonical_language(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn validation() {
        validate(&s(&["el", "en-US"], "h23")).unwrap();
        assert!(validate(&s(&["el", "bad tag"], "auto")).is_err());
        assert!(validate(&s(&[], "h24")).is_err());
        assert!(validate(&s(&["en"; 11], "auto")).is_err());
        let zone = |z: &str| Section { time_zone: z.into(), ..Section::default() };
        for ok in ["UTC", "Europe/Athens", "America/New_York", "Asia/Tokyo", "Europe/Kiev"] {
            validate(&zone(ok)).unwrap();
        }
        for bad in ["", "Not/AZone", "Etc/Unknown", "Europe/Atlantis", "europe/athens", "utc"] {
            assert!(validate(&zone(bad)).is_err(), "{bad:?}");
        }
        let login = Section { login_language: "??".into(), ..Section::default() };
        assert!(validate(&login).is_err());
    }

    #[test]
    fn the_account_languages_or_the_login_language() {
        let mut section = s(&["el", "EN-us", "el"], "h23");
        section.login_language = "de".into();
        let d = desired(&section, true);
        assert_eq!(d.locales, ["el", "en-US"]);
        assert_eq!(d.hour_cycle, HourCycle::H23);
        // Logged out: the login language, whatever the layer holds.
        assert_eq!(desired(&section, false).locales, ["de"]);
        // An account with no languages of its own starts in it.
        section.languages.clear();
        assert_eq!(desired(&section, true).locales, ["de"]);
    }

    #[test]
    fn auto_is_written_as_auto() {
        assert_eq!(desired(&Section::default(), false).hour_cycle, HourCycle::Auto);
    }

    #[test]
    fn temperature_follows_the_first_language() {
        let unit = |l: &str| desired(&s(&[l], "auto"), true).fahrenheit;
        assert!(unit("en-US"));
        assert!(unit("en"));
        assert!(unit("es-US"));
        assert!(!unit("en-GB"));
        assert!(!unit("el"));
        assert!(!unit("en-150"));
        assert!(!unit("es-419"));
    }

    #[test]
    fn stored_junk_never_reaches_setui() {
        let junk = Section {
            languages: vec!["bad tag".into()],
            hour_cycle: "h99".into(),
            time_zone: "Mars/Olympus".into(),
            login_language: "??".into(),
        };
        let d = desired(&junk, true);
        assert_eq!(d.locales, ["en-US"]);
        assert_eq!(d.hour_cycle, HourCycle::Auto);
        assert_eq!(d.time_zone, "UTC");
    }
}
