// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_posix_locale` linked as an app links it, in a realm with no
//! `PropertyProvider`. The case with one is the e2e suite's
//! (`camellia_e2e_tests/src/locale.rs`).

#![cfg(test)]

use camellia_posix_locale::{DEADLINE, env_from_profile, has_zone, outcome};
use icu::locale::Locale;

fn env(locales: &[&str], zone: Option<&str>) -> impl Fn(&str) -> Option<String> + use<> {
    let locales: Vec<String> = locales.iter().map(|l| l.to_string()).collect();
    let vars = env_from_profile(&locales, zone);
    move |key| vars.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())
}

#[fuchsia::test]
fn the_constructor_ran_and_did_not_wait() {
    let outcome = outcome().expect("the .init_array constructor did not run");
    assert!(outcome.error.is_some(), "there is no PropertyProvider here");
    assert!(outcome.elapsed < DEADLINE, "waited {:?}", outcome.elapsed);
    assert!(std::env::var_os("LANGUAGE").is_none());
    // The template's call, in an app with no profile: English, by fallback.
    assert!(i18n_embed::DesktopLanguageRequester::requested_languages().is_empty());
}

#[fuchsia::test]
fn the_manifests_variables_are_kept() {
    assert_eq!(std::env::var("TZDIR").as_deref(), Ok("/pkg/tzdata/zoneinfo/tzif2"));
    assert!(has_zone("Europe/Athens"));
    assert!(!has_zone("Mars/Olympus"));
    // A file, but not one of the database's.
    assert!(!has_zone("/pkg/tzdata/zoneinfo/revision.txt"));
    assert!(!has_zone("../revision.txt"));
}

#[fuchsia::test]
fn jiff_reads_the_platforms_zones() {
    let zone = jiff::tz::TimeZone::try_system().expect("a system zone");
    assert_eq!(zone.iana_name(), Some("Europe/Athens"));
    for (month, hours) in [(1, 2), (7, 3)] {
        let noon = jiff::civil::date(2026, month, 15).at(12, 0, 0, 0);
        let offset = noon.to_zoned(zone.clone()).unwrap().offset();
        assert_eq!(offset.seconds(), hours * 3600, "month {month}");
    }
}

#[fuchsia::test]
fn a_profile_becomes_the_environment() {
    let get = env(
        &["el-GR-u-ca-gregory-fw-mon-hc-h23-ms-metric-nu-latn-tz-grath", "en-US-x-fxdef"],
        Some("Europe/Athens"),
    );
    assert_eq!(get("LANGUAGE").as_deref(), Some("el-GR:en-US"));
    assert_eq!(get("LANG").as_deref(), Some("el-GR"));
    assert_eq!(get("LC_MESSAGES").as_deref(), Some("el-GR"));
    let formats = get("LC_TIME").unwrap();
    assert_eq!(formats, "el-GR-u-ca-gregory-fw-mon-hc-h23-ms-metric-nu-latn-tz-grath");
    assert!(Locale::try_from_str(&formats).is_ok());
    assert_eq!(get("LC_MEASUREMENT"), Some(formats));
    assert_eq!(get("TZ").as_deref(), Some("Europe/Athens"));
}

#[fuchsia::test]
fn private_use_never_reaches_a_variable() {
    let get = env(&["en-US-u-hc-h12-x-fxdef"], None);
    assert_eq!(get("LANGUAGE").as_deref(), Some("en-US"));
    assert_eq!(get("LC_TIME").as_deref(), Some("en-US-u-hc-h12"));
    assert_eq!(get("TZ"), None);
}

#[fuchsia::test]
fn junk_is_dropped_and_repeats_are_merged() {
    let long = "a".repeat(129);
    let get =
        env(&["el-u-hc-h12", "el-u-hc-h23", "a:b", "el/GR", &long, ""], Some("../etc passwd"));
    assert_eq!(get("LANGUAGE").as_deref(), Some("el"));
    assert_eq!(get("TZ"), None);
    for zone in ["/Europe/Athens", "Europe//Athens", "Europe/", ""] {
        assert_eq!(env(&[], Some(zone))("TZ"), None, "{zone:?}");
    }
    assert_eq!(env(&[], Some("Etc/GMT+3"))("TZ").as_deref(), Some("Etc/GMT+3"));
    assert!(env_from_profile(&[], None).is_empty());
}
