// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G9: where the sun is, for the automatic mode. Pure; the equations are
//! NOAA's solar calculator's, good to a minute or two for sunrise and sunset.

/// Where a time zone's city is, in degrees, north and east positive.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
}

/// The sun has risen when its centre is this far below the horizon: its own
/// radius, and the air's refraction.
const HORIZON: f64 = -0.833;

/// Whether the sun is up at `place`, `at` seconds after the Unix epoch.
pub fn is_up(place: Place, at: i64) -> bool {
    elevation(place, at) > HORIZON
}

/// The sun's height above the horizon, in degrees.
fn elevation(place: Place, at: i64) -> f64 {
    // Julian centuries since 2000-01-01 12:00.
    let t = (at as f64 / 86_400.0 - 10_957.5) / 36_525.0;
    let mean_longitude = (280.46646 + t * (36_000.76983 + t * 0.0003032)).rem_euclid(360.0);
    let anomaly = (357.52911 + t * (35_999.05029 - 0.0001537 * t)).to_radians();
    let eccentricity = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let centre = anomaly.sin() * (1.914602 - t * (0.004817 + 0.000014 * t))
        + (2.0 * anomaly).sin() * (0.019993 - 0.000101 * t)
        + (3.0 * anomaly).sin() * 0.000289;
    let node = (125.04 - 1934.136 * t).to_radians();
    let longitude = (mean_longitude + centre - 0.00569 - 0.00478 * node.sin()).to_radians();
    let obliquity = (23.0
        + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0
        + 0.00256 * node.cos())
    .to_radians();
    let declination = (obliquity.sin() * longitude.sin()).asin();

    // The equation of time, in minutes: the sundial against the clock.
    let y = (obliquity / 2.0).tan().powi(2);
    let l2 = 2.0 * mean_longitude.to_radians();
    let equation = 4.0
        * (y * l2.sin() - 2.0 * eccentricity * anomaly.sin()
            + 4.0 * eccentricity * y * anomaly.sin() * l2.cos()
            - 0.5 * y * y * (2.0 * l2).sin()
            - 1.25 * eccentricity * eccentricity * (2.0 * anomaly).sin())
        .to_degrees();

    let minutes = at.rem_euclid(86_400) as f64 / 60.0;
    let solar = minutes + equation + 4.0 * place.longitude;
    let hour = (solar / 4.0 - 180.0).to_radians();
    let latitude = place.latitude.to_radians();
    (latitude.sin() * declination.sin() + latitude.cos() * declination.cos() * hour.cos())
        .clamp(-1.0, 1.0)
        .asin()
        .to_degrees()
}

/// The first moment after `from`, to the second, at which `dark` changes its
/// answer; `None` if it does not within two days (polar day and night).
pub fn next_change(from: i64, dark: impl Fn(i64) -> bool) -> Option<i64> {
    const MINUTE: i64 = 60;
    let now = dark(from);
    let mut after = (1..=2 * 24 * 60).map(|m| from + m * MINUTE).find(|t| dark(*t) != now)?;
    let mut before = after - MINUTE;
    while after - before > 1 {
        let middle = (before + after) / 2;
        if dark(middle) == now { before = middle } else { after = middle }
    }
    Some(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATHENS: Place = Place { latitude: 37.97, longitude: 23.72 };
    const LONDON: Place = Place { latitude: 51.51, longitude: -0.13 };
    const SYDNEY: Place = Place { latitude: -33.87, longitude: 151.22 };
    const QUITO: Place = Place { latitude: -0.22, longitude: -78.5 };
    const TROMSO: Place = Place { latitude: 69.65, longitude: 18.96 };

    /// 2026-06-21, 2026-12-21 and 2026-03-20, 00:00 UTC.
    const JUNE: i64 = 1_782_000_000;
    const DECEMBER: i64 = 1_797_811_200;
    const MARCH: i64 = 1_773_964_800;

    /// The sunrise and sunset in the day from `day`, in minutes of UTC.
    fn rise_and_set(place: Place, day: i64) -> (i64, i64) {
        let dark = |t| !is_up(place, t);
        let first = next_change(day, dark).unwrap();
        let second = next_change(first, dark).unwrap();
        let minute = |t: i64| (t - day).rem_euclid(86_400) / 60;
        if dark(day) { (minute(first), minute(second)) } else { (minute(second), minute(first)) }
    }

    #[test]
    fn the_test_days_are_midnights() {
        assert!([JUNE, DECEMBER, MARCH].iter().all(|d| d % 86_400 == 0));
    }

    #[test]
    fn sunrise_and_sunset_match_the_almanac() {
        let hm = |h: i64, m: i64| h * 60 + m;
        for (what, place, day, rise, set) in [
            ("Athens, June", ATHENS, JUNE, hm(3, 2), hm(17, 51)),
            ("Athens, December", ATHENS, DECEMBER, hm(5, 37), hm(15, 9)),
            ("London, June", LONDON, JUNE, hm(3, 43), hm(20, 21)),
            ("London, December", LONDON, DECEMBER, hm(8, 4), hm(15, 53)),
            ("Sydney, June", SYDNEY, JUNE, hm(21, 0), hm(6, 54)),
            ("Sydney, December", SYDNEY, DECEMBER, hm(18, 41), hm(9, 5)),
            ("Quito, March", QUITO, MARCH, hm(11, 17), hm(23, 24)),
        ] {
            let (r, s) = rise_and_set(place, day);
            assert!(
                (r - rise).abs() <= 3 && (s - set).abs() <= 3,
                "{what}: {r} {s}, not {rise} {set}"
            );
        }
    }

    #[test]
    fn polar_day_and_night_do_not_change() {
        assert!(is_up(TROMSO, JUNE) && is_up(TROMSO, JUNE + 43_200));
        assert!(!is_up(TROMSO, DECEMBER) && !is_up(TROMSO, DECEMBER + 43_200));
        assert_eq!(next_change(JUNE, |t| !is_up(TROMSO, t)), None);
        assert_eq!(next_change(DECEMBER, |t| !is_up(TROMSO, t)), None);
    }

    #[test]
    fn a_change_is_found_to_the_second() {
        assert_eq!(next_change(1_000, |t| t >= 1_234), Some(1_234));
        assert_eq!(next_change(1_000, |t| t >= 1_001), Some(1_001));
        assert_eq!(next_change(1_000, |_| true), None);
    }
}
