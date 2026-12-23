// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8b: the time zones Settings offers: ICU4X's compiled list (the one the
//! settings service validates against), each with its city in the interface
//! language, and today's offset from the zone files (g8_n0_intl_design.md §9).

use icu::datetime::NoCalendarFormatter;
use icu::datetime::fieldsets::zone::ExemplarCity;
use icu::locale::Locale;
use icu::time::zone::iana::IanaParserExtended;

pub struct Zone {
    /// The IANA name stored, e.g. `Europe/Athens`.
    pub id: String,
    pub city: String,
}

/// Every zone that is a place, and UTC, sorted by city in `locale`'s order.
pub fn all(locale: &Locale) -> Vec<Zone> {
    let cities = NoCalendarFormatter::try_new(locale.into(), ExemplarCity).ok();
    let mut zones: Vec<Zone> = IanaParserExtended::new()
        .iter()
        .filter(|z| z.canonical.contains('/') && !z.canonical.starts_with("Etc/"))
        .map(|z| Zone {
            id: z.canonical.to_string(),
            city: match &cities {
                Some(f) => f.format(&z.time_zone.without_offset()).to_string(),
                None => last_part(z.canonical),
            },
        })
        .collect();
    match icu::collator::Collator::try_new(locale.into(), Default::default()) {
        Ok(order) => zones.sort_by(|a, b| order.compare(&a.city, &b.city)),
        Err(_) => zones.sort_by(|a, b| a.city.cmp(&b.city)),
    }
    zones.insert(0, Zone { id: "UTC".into(), city: "UTC".into() });
    zones
}

/// The city of a stored zone, which may be an older name (`Europe/Kiev`).
pub fn city(id: &str, locale: &Locale) -> String {
    if !id.contains('/') || id.starts_with("Etc/") {
        return id.to_string();
    }
    let zone = IanaParserExtended::new().parse(id).time_zone;
    match NoCalendarFormatter::try_new(locale.into(), ExemplarCity) {
        Ok(f) => f.format(&zone.without_offset()).to_string(),
        Err(_) => last_part(id),
    }
}

fn last_part(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).replace('_', " ")
}

/// "UTC+02:00" now, or `None` without the zone's file.
pub fn offset(id: &str) -> Option<String> {
    let seconds = if id == "UTC" {
        0
    } else {
        jiff::tz::TimeZone::get(id).ok()?.to_offset(jiff::Timestamp::now()).seconds()
    };
    Some(offset_text(seconds))
}

fn offset_text(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let minutes = seconds.abs() / 60;
    format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_zone_once_with_its_city_in_the_language() {
        let greek = all(&"el".parse().unwrap());
        assert!(greek.len() > 400, "{}", greek.len());
        assert_eq!(greek[0].id, "UTC");
        let athens = greek.iter().find(|z| z.id == "Europe/Athens").unwrap();
        assert_eq!(athens.city, "Αθήνα");
        let ids: std::collections::BTreeSet<_> = greek.iter().map(|z| &z.id).collect();
        assert_eq!(ids.len(), greek.len());
        let english = all(&"en-US".parse().unwrap());
        assert!(english.iter().any(|z| z.id == "America/New_York" && z.city == "New York"));
    }

    #[test]
    fn the_stored_zones_city() {
        let en: Locale = "en".parse().unwrap();
        assert_eq!(city("UTC", &en), "UTC");
        assert_eq!(city("America/New_York", &en), "New York");
        assert_eq!(city("Europe/Kiev", &en), city("Europe/Kyiv", &en));
    }

    #[test]
    fn offsets_read_as_utc_plus_or_minus() {
        assert_eq!(offset_text(7200), "UTC+02:00");
        assert_eq!(offset_text(-12600), "UTC-03:30");
        assert_eq!(offset_text(0), "UTC+00:00");
    }
}
