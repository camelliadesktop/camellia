// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G9: the automatic mode, light by day and dark by night
//! (documentation/g9_auto_light_dark.md).
//!
//! [`Local::dark`] says which one a moment is; `State::apply_auto` puts that
//! into the themes in force, and [`follow`] calls it again at the next
//! change, and when the clock is corrected.

use crate::sun::{self, Place};
use crate::theme::{Schedule, Themes};
use crate::{State, intl, persist};
use fuchsia_async as fasync;
use futures::channel::mpsc;
use futures::future::{Either, pending, select};
use futures::{FutureExt, StreamExt};
use icu::time::zone::iana::IanaParserExtended;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::cell::RefCell;
use std::pin::pin;
use std::rc::Rc;

/// The platform's zone files, as `camellia_settings.cml` mounts them.
const ZONE_FILES: &str = "/config/tzdata/zoneinfo/tzif2";

/// Each zone's city, by tools/gen_zone_places.py.
const PLACES: &str = include_str!("../data/zone_places.tsv");

/// The sun's schedule where a zone has no city: 07:00 to 19:00.
const NO_PLACE: Schedule = Schedule { own_times: true, light: 7 * 60, dark: 19 * 60 };

const DAY: i64 = 86_400;

/// Where the desktop is, as far as its time zone says.
struct Local {
    zone: TimeZone,
    place: Option<Place>,
}

impl Local {
    /// `zone` is one `intl::known_zone` accepts.
    fn new(zone: &str) -> Self {
        let place = place(zone);
        let zone = match zone {
            "UTC" => TimeZone::UTC,
            id => std::fs::read(format!("{ZONE_FILES}/{id}"))
                .map_err(|e| e.to_string())
                .and_then(|file| TimeZone::tzif(id, &file).map_err(|e| e.to_string()))
                .unwrap_or_else(|e| {
                    log::warn!("G9: no zone file for {id} ({e}); own times are in UTC");
                    TimeZone::UTC
                }),
        };
        Self { zone, place }
    }

    /// Whether it is dark by `schedule`, `at` seconds after the Unix epoch.
    fn dark(&self, schedule: &Schedule, at: i64) -> bool {
        let times = match self.place {
            _ if schedule.own_times => schedule,
            Some(place) => return !sun::is_up(place, at),
            None => &NO_PLACE,
        };
        let Ok(at) = Timestamp::from_second(at) else { return true };
        let at = at.to_zoned(self.zone.clone());
        let minute = i32::from(at.hour()) * 60 + i32::from(at.minute());
        let since_light = (minute - i32::from(times.light)).rem_euclid(24 * 60);
        let light_for = (i32::from(times.dark) - i32::from(times.light)).rem_euclid(24 * 60);
        since_light >= light_for
    }
}

/// Where `zone`'s city is. By ICU's identity, so an older name
/// (`Asia/Calcutta`) finds its city too.
fn place(zone: &str) -> Option<Place> {
    let parser = IanaParserExtended::new();
    let wanted = parser.parse(zone).time_zone;
    places().find(|(z, _)| *z == zone || parser.parse(z).time_zone == wanted).map(|(_, p)| p)
}

fn places() -> impl Iterator<Item = (&'static str, Place)> {
    PLACES.lines().filter(|l| !l.starts_with('#')).filter_map(|line| {
        let mut parts = line.split('\t');
        let zone = parts.next()?;
        let latitude = parts.next()?.parse().ok()?;
        let longitude = parts.next()?.parse().ok()?;
        Some((zone, Place { latitude, longitude }))
    })
}

/// The time, in seconds after the Unix epoch; `None` until the machine knows
/// it, so that a wrong one at boot changes nothing.
fn now() -> Option<i64> {
    let clock = fuchsia_runtime::duplicate_utc_clock_handle(zx::Rights::WAIT).ok()?;
    clock
        .wait_one(zx::Signals::CLOCK_STARTED, zx::MonotonicInstant::INFINITE_PAST)
        .to_result()
        .ok()?;
    Some(fuchsia_runtime::utc_time().into_nanos().div_euclid(1_000_000_000))
}

/// Put the mode `themes` should have at `now` into it, if it is automatic:
/// whether that changed it, and when it next will.
fn apply(themes: &mut Themes, local: &Local, now: i64) -> Option<(bool, i64)> {
    if !themes.state().auto {
        return None;
    }
    let schedule = themes.state().schedule;
    let changed = themes.set_auto_dark(local.dark(&schedule, now));
    // None in a polar day: look again tomorrow.
    let next = sun::next_change(now, |t| local.dark(&schedule, t)).unwrap_or(now + DAY);
    Some((changed, next))
}

impl State {
    /// Where the desktop is, by the time zone in force.
    fn local(&self) -> Local {
        let zone = intl::section(&self.store.effective()).unwrap_or_default();
        Local::new(&intl::desired(&zone, false).time_zone)
    }

    /// Bring the theme an edit changes to the mode of this moment, and tell
    /// nobody: the caller publishes it once, with whatever else it changed.
    pub(crate) fn settle_auto(&mut self) {
        if !self.themes().state().auto {
            return;
        }
        let Some(now) = now() else { return };
        let local = self.local();
        apply(self.edit_themes(), &local, now);
    }

    /// Bring every automatic theme to the mode of this moment, publishing
    /// what changed. When the next change is due.
    pub(crate) fn apply_auto(&mut self) -> Option<i64> {
        if !self.machine_themes.state().auto && !self.themes().state().auto {
            return None;
        }
        let now = now()?;
        let local = self.local();
        let machine = apply(&mut self.machine_themes, &local, now);
        let user = self.user_themes.as_mut().and_then(|t| apply(t, &local, now));
        let changed = |applied: Option<(bool, i64)>| applied.is_some_and(|(changed, _)| changed);
        if changed(machine) {
            self.machine_theme_generation += 1;
            let doc = persist::Doc::new(persist::Kind::Theme, persist::Scope::Machine);
            let _ = self.persist_tx.unbounded_send(doc);
            self.publish_machine_theme();
        }
        if changed(user) {
            let doc = persist::Doc::new(persist::Kind::Theme, self.user_scope());
            let _ = self.persist_tx.unbounded_send(doc);
        }
        if changed(user) || (changed(machine) && self.user_themes.is_none()) {
            self.theme_generation += 1;
            log::info!("G9: the mode is now {}", if self.dark() { "dark" } else { "light" });
            self.publish_theme();
        }
        [machine, user].into_iter().flatten().map(|(_, next)| next).min()
    }

    fn dark(&self) -> bool {
        self.themes().state().prefer_dark
    }
}

/// Apply the automatic mode for as long as this is polled: at each change
/// it is due, when the clock starts or is corrected, and at each wake (an
/// account, the schedule or the time zone changed).
pub(crate) async fn follow(state: Rc<RefCell<State>>, mut wakes: mpsc::Receiver<()>) {
    let clock = match fuchsia_runtime::duplicate_utc_clock_handle(zx::Rights::WAIT) {
        Ok(clock) => clock,
        Err(e) => {
            log::warn!("G9: no clock ({e}); the automatic mode does not change by itself");
            return;
        }
    };
    let _ = fasync::OnSignals::new(&clock, zx::Signals::CLOCK_STARTED).await;
    loop {
        // The signal is a pulse: be waiting for it before the clock is read.
        let mut corrected = pin!(fasync::OnSignals::new(&clock, zx::Signals::CLOCK_UPDATED).fuse());
        let _ = futures::poll!(corrected.as_mut());
        let next = state.borrow_mut().apply_auto();
        let due = pin!(async {
            match next {
                Some(next) => {
                    let now = fuchsia_runtime::utc_time().into_nanos();
                    let wait = next.saturating_mul(1_000_000_000).saturating_sub(now);
                    fasync::Timer::new(fasync::BootInstant::after(zx::BootDuration::from_nanos(
                        wait,
                    )))
                    .await
                }
                None => pending().await,
            }
        });
        let clock_or_due = select(corrected, due);
        if let Either::Left((None, _)) = select(wakes.next(), pin!(clock_or_due)).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUN: Schedule = Schedule { own_times: false, light: 0, dark: 0 };

    fn own(light: u16, dark: u16) -> Schedule {
        Schedule { own_times: true, light, dark }
    }

    fn local(zone: TimeZone, city: &str) -> Local {
        Local { zone, place: place(city) }
    }

    /// Seconds after the epoch, from a UTC time.
    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_second()
    }

    fn athens() -> Local {
        local(TimeZone::posix("EET-2EEST,M3.5.0/3,M10.5.0/4").unwrap(), "Europe/Athens")
    }

    #[test]
    fn every_place_is_a_known_zone() {
        assert!(places().count() > 400);
        for line in PLACES.lines().filter(|l| !l.starts_with('#')) {
            assert_eq!(line.split('\t').count(), 3, "{line}");
        }
        for (zone, p) in places() {
            assert!(intl::known_zone(zone), "{zone}");
            assert!(p.latitude.abs() <= 90.0 && p.longitude.abs() <= 180.0, "{zone}");
        }
    }

    #[test]
    fn a_zone_finds_its_city_by_an_older_name_too() {
        assert_eq!(place("Asia/Calcutta"), place("Asia/Kolkata"));
        assert!(place("Asia/Kolkata").is_some());
        assert_eq!(place("UTC"), None);
        assert_eq!(place("Etc/GMT+3"), None);
    }

    #[test]
    fn the_sun_decides_where_there_is_a_city() {
        let l = athens();
        assert!(!l.dark(&SUN, at("2026-12-24T10:00:00Z")));
        assert!(l.dark(&SUN, at("2026-12-24T16:00:00Z")));
        // Summer: still light at the same time.
        assert!(!l.dark(&SUN, at("2026-06-24T16:00:00Z")));
    }

    #[test]
    fn seven_to_seven_without_a_city() {
        let l = local(TimeZone::UTC, "UTC");
        assert!(l.dark(&SUN, at("2026-06-24T06:59:59Z")));
        assert!(!l.dark(&SUN, at("2026-06-24T07:00:00Z")));
        assert!(!l.dark(&SUN, at("2026-06-24T18:59:59Z")));
        assert!(l.dark(&SUN, at("2026-06-24T19:00:00Z")));
    }

    #[test]
    fn own_times_are_local_and_follow_daylight_saving() {
        let l = athens();
        let s = own(8 * 60, 20 * 60);
        let next = |from: &str| sun::next_change(at(from), |t| l.dark(&s, t)).unwrap();
        assert_eq!(next("2026-01-10T00:00:00Z"), at("2026-01-10T06:00:00Z"));
        assert_eq!(next("2026-07-10T00:00:00Z"), at("2026-07-10T05:00:00Z"));
        // Across the night the clocks go forward: 08:00 is an hour sooner.
        assert_eq!(next("2026-03-28T19:00:00Z"), at("2026-03-29T05:00:00Z"));
    }

    #[test]
    fn own_times_may_cross_midnight() {
        let l = local(TimeZone::UTC, "UTC");
        let night_shift = own(20 * 60, 4 * 60);
        assert!(!l.dark(&night_shift, at("2026-06-24T23:00:00Z")));
        assert!(!l.dark(&night_shift, at("2026-06-24T03:59:00Z")));
        assert!(l.dark(&night_shift, at("2026-06-24T04:00:00Z")));
        assert!(l.dark(&night_shift, at("2026-06-24T12:00:00Z")));
        // The same time twice leaves no light at all.
        assert!(l.dark(&own(60, 60), at("2026-06-24T01:00:00Z")));
    }

    #[test]
    fn a_fixed_mode_is_left_alone_and_an_automatic_one_follows() {
        let l = local(TimeZone::UTC, "UTC");
        let noon = at("2026-06-24T12:00:00Z");
        let mut t = Themes::new(crate::theme::State::default());
        t.set_mode(true);
        assert_eq!(apply(&mut t, &l, noon), None);
        assert!(t.state().prefer_dark);

        t.set_auto(Some(own(8 * 60, 20 * 60)));
        assert_eq!(apply(&mut t, &l, noon), Some((true, at("2026-06-24T20:00:00Z"))));
        assert!(!t.state().prefer_dark);
        assert_eq!(apply(&mut t, &l, noon).unwrap().0, false, "once");

        // Choosing a mode leaves Auto; its times are kept for next time.
        t.set_mode(false);
        assert_eq!(apply(&mut t, &l, at("2026-06-24T23:00:00Z")), None);
        t.set_auto(None);
        assert_eq!(t.state().schedule, own(8 * 60, 20 * 60));
    }
}
