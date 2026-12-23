// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! N4: dates, times and numbers as the desktop's first language writes them
//! (documentation/g8_n0_intl_design.md §8). The only formatter in Camellia's
//! code: nothing else spells a month, a decimal point or "2:23 PM".
//!
//! [`current`] starts from the environment `camellia_posix_locale` set before
//! `main`. That is a snapshot, so whatever writes a time while it runs also
//! polls [`follow`], and the zone and the 24-hour setting apply at once; what
//! shows the time *now* polls [`follow_time`] instead.

use std::cell::RefCell;
use std::future::pending;
use std::pin::pin;
use std::sync::{Arc, RwLock};

use fidl_fuchsia_intl as fintl;
use fuchsia_async as fasync;
use fuchsia_runtime::UtcClock;
use futures::future::select;
use icu::calendar::Iso;
use icu::calendar::week::WeekInformation;
use icu::datetime::fieldsets::{E, MD, MDE, T, YM, YMD};
use icu::datetime::{DateTimeFormatter, NoCalendarFormatter};
use icu::decimal::DecimalFormatter;
use icu::decimal::input::Decimal;
use icu::decimal::options::{DecimalFormatterOptions, GroupingStrategy};
use icu::locale::Locale;
use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff_icu::ConvertFrom;

use crate::{fl, plain};

/// A language's formats and the desktop's time zone.
#[derive(Clone, Debug)]
pub struct Formats {
    locale: Locale,
    zone: TimeZone,
}

static CURRENT: RwLock<Option<Arc<Formats>>> = RwLock::new(None);

/// The formats now.
pub fn current() -> Arc<Formats> {
    if let Some(formats) = &*CURRENT.read().unwrap() {
        return formats.clone();
    }
    let var = |name| std::env::var(name).unwrap_or_default();
    let formats = Arc::new(Formats::new(&var("LC_TIME"), &var("TZ")));
    CURRENT.write().unwrap().get_or_insert(formats).clone()
}

/// Follow the desktop's formats and time zone for as long as this is polled,
/// calling `on_change` after each change (and once at the start).
pub async fn follow(mut on_change: impl FnMut()) {
    camellia_intl::watch_profile(|profile| {
        set(&profile);
        on_change();
        true
    })
    .await
}

/// [`follow`], for what shows the time now: `on_change` is also called at
/// every whole minute and when the clock is corrected (the network's time,
/// soon after boot). One timer a minute.
pub async fn follow_time(on_change: impl FnMut()) {
    let on_change = RefCell::new(on_change);
    let notify = || (on_change.borrow_mut())();
    let clock = fuchsia_runtime::duplicate_utc_clock_handle(zx::Rights::WAIT)
        .inspect_err(|e| log::warn!("format: clock corrections show late ({e})"))
        .ok();
    let minutes = async {
        loop {
            minute_or_correction(clock.as_ref()).await;
            notify();
        }
    };
    futures::join!(follow(notify), minutes);
}

/// The next whole minute, or a correction of `clock` before it. The signal is
/// a pulse: only a wait already under way sees it, so it cannot spin.
async fn minute_or_correction(clock: Option<&UtcClock>) {
    let wait = until_next_minute(Timestamp::now().as_nanosecond());
    let minute = fasync::Timer::new(fasync::MonotonicDuration::from_nanos(wait));
    let correction = async {
        let Some(clock) = clock else { return pending().await };
        if fasync::OnSignals::new(clock, zx::Signals::CLOCK_UPDATED).await.is_err() {
            pending().await
        }
    };
    select(pin!(minute), pin!(correction)).await;
}

/// How long to sleep from `now_ns` to just past the next whole minute: never
/// before it, or the minute that is ending would show for one more.
fn until_next_minute(now_ns: i128) -> i64 {
    const SLACK_NS: i64 = 5_000_000;
    NANOS_PER_MINUTE - now_ns.rem_euclid(NANOS_PER_MINUTE.into()) as i64 + SLACK_NS
}

const NANOS_PER_MINUTE: i64 = 60_000_000_000;

/// Take `profile`'s formats and zone.
pub(crate) fn set(profile: &fintl::Profile) {
    let locale = camellia_intl::locales(profile).into_iter().next().unwrap_or_default();
    let zone = profile.time_zones.iter().flatten().next().map_or("", |z| z.id.as_str());
    *CURRENT.write().unwrap() = Some(Arc::new(Formats::new(&locale, zone)));
}

/// `date` with the field set `fields`; ISO if the data has no such format,
/// which compiled data always does.
macro_rules! format_date {
    ($formats:expr, $fields:expr, $date:expr) => {
        match DateTimeFormatter::try_new((&$formats.locale).into(), $fields) {
            Ok(f) => f.format(&icu::calendar::Date::<Iso>::convert_from($date)).to_string(),
            Err(_) => $date.to_string(),
        }
    };
}

impl Formats {
    /// For a locale (`el-GR-u-hc-h23`; private use is ignored) and an IANA
    /// zone; US English and UTC for what is not one.
    pub fn new(locale: &str, zone: &str) -> Formats {
        let locale = locale.split("-x-").next().unwrap_or_default();
        let zone = match zone {
            "" | "UTC" => TimeZone::UTC,
            id => TimeZone::get(id).unwrap_or_else(|e| {
                log::warn!("format: no time zone {id} ({e}); showing UTC");
                TimeZone::UTC
            }),
        };
        Formats { locale: locale.parse().unwrap_or(icu::locale::locale!("en-US")), zone }
    }

    /// `at` on the desktop's clock.
    pub fn local(&self, at: Timestamp) -> DateTime {
        at.to_zoned(self.zone.clone()).datetime()
    }

    /// The desktop's date and time now.
    pub fn now(&self) -> DateTime {
        self.local(Timestamp::now())
    }

    /// "14:23", or "2:23 PM" on a 12-hour clock.
    pub fn time(&self, time: Time) -> String {
        match NoCalendarFormatter::try_new((&self.locale).into(), T::hm()) {
            // CLDR's narrow space before "PM" all but vanishes at text size.
            Ok(f) => {
                let text = f.format(&icu::time::Time::convert_from(time)).to_string();
                text.replace('\u{202f}', "\u{a0}")
            }
            Err(_) => time.strftime("%H:%M").to_string(),
        }
    }

    /// "Wednesday", or "Wed".
    pub fn weekday(&self, date: Date, short: bool) -> String {
        format_date!(self, if short { E::short() } else { E::long() }, date)
    }

    /// "30 September".
    pub fn day_month(&self, date: Date) -> String {
        format_date!(self, MD::long(), date)
    }

    /// "30 Sept".
    pub fn day_month_short(&self, date: Date) -> String {
        format_date!(self, MD::medium(), date)
    }

    /// "Wednesday 30 September", or "Wed 30 Sept".
    pub fn weekday_day_month(&self, date: Date, short: bool) -> String {
        format_date!(self, if short { MDE::medium() } else { MDE::long() }, date)
    }

    /// "30 September 2026".
    pub fn date(&self, date: Date) -> String {
        format_date!(self, YMD::long(), date)
    }

    /// "September 2026".
    pub fn month_year(&self, date: Date) -> String {
        format_date!(self, YM::long(), date)
    }

    /// When something happened, for a list that is not redrawn as time
    /// passes: "14:23", "Yesterday 14:23", "Mon 14:23", then "30 Sept".
    pub fn moment(&self, at: Timestamp) -> String {
        self.moment_from(self.local(at), self.now().date())
    }

    fn moment_from(&self, at: DateTime, today: Date) -> String {
        let time = self.time(at.time());
        match at.date().until(today).map_or(i32::MAX, |span| span.get_days()) {
            ..=0 => time,
            1 => plain(&fl!("yesterday-at", time = time)),
            2..=6 => format!("{} {time}", self.weekday(at.date(), true)),
            _ => self.day_month_short(at.date()),
        }
    }

    /// The day a week starts on.
    pub fn first_weekday(&self) -> Weekday {
        self.week().map_or(Weekday::Monday, |w| Weekday::convert_from(w.first_weekday))
    }

    /// Its name: "Monday".
    pub fn first_weekday_name(&self) -> String {
        const MONDAY: Date = jiff::civil::date(2024, 1, 1);
        let days = i64::from(self.first_weekday().since(Weekday::Monday));
        self.weekday(MONDAY.saturating_add(jiff::Span::new().days(days)), false)
    }

    /// Whether `day` belongs to the weekend.
    pub fn is_weekend(&self, day: Weekday) -> bool {
        self.week().is_some_and(|w| w.weekend().any(|d| Weekday::convert_from(d) == day))
    }

    fn week(&self) -> Option<WeekInformation> {
        WeekInformation::try_new((&self.locale).into()).ok()
    }

    /// `text` in capitals by the language's rules (Greek capitals drop their
    /// accents).
    pub fn uppercase(&self, text: &str) -> String {
        icu::casemap::CaseMapper::new().uppercase_to_string(text, &self.locale.id).into_owned()
    }

    /// `value` with `digits` decimals: "1,234.50", "1.234,50".
    pub fn number(&self, value: f64, digits: usize) -> String {
        self.decimal(value, digits, GroupingStrategy::Auto)
    }

    fn decimal(&self, value: f64, digits: usize, grouping: GroupingStrategy) -> String {
        let written = format!("{value:.digits$}");
        let mut options = DecimalFormatterOptions::default();
        options.grouping_strategy = Some(grouping);
        match (
            written.parse::<Decimal>(),
            DecimalFormatter::try_new((&self.locale).into(), options),
        ) {
            (Ok(decimal), Ok(f)) => f.format(&decimal).to_string(),
            _ => written,
        }
    }
}

/// `value` with `digits` decimals and no thousands separator, for a figure
/// with a unit beside it.
pub fn figure(value: f64, digits: usize) -> String {
    current().decimal(value, digits, GroupingStrategy::Never)
}

/// A share, 0..=1, as a whole percent; a share that rounds to nothing but is
/// not nothing reads "<1%".
pub fn percent(share: f32) -> String {
    if share.is_nan() {
        return "\u{2013}".to_string();
    }
    let p = (share.clamp(0.0, 1.0) as f64 * 100.0).round();
    let value = if p == 0.0 && share > 0.0 { "<1".to_string() } else { figure(p, 0) };
    plain(&fl!("percent", value = value))
}

/// `factor` as a percentage that may pass 100, for a zoom: "135%".
pub fn percent_of(factor: f64) -> String {
    plain(&fl!("percent", value = figure(factor * 100.0, 0)))
}

/// `bytes` in the largest binary unit that keeps it at 1 or more: three
/// significant figures from KiB up ("1.50 GiB", "12.3 MiB", "456 KiB").
pub fn bytes(bytes: u64) -> String {
    const LAST: usize = 4;
    let mut value = bytes as f64;
    let mut unit = 0;
    // By what the figure rounds to, so a value just under a boundary never
    // prints four figures ("1024 MiB", "10.00 MiB"). Bytes are whole.
    while unit < LAST && value >= if unit == 0 { 1024.0 } else { 1023.5 } {
        value /= 1024.0;
        unit += 1;
    }
    let digits = match value {
        _ if unit == 0 => 0,
        v if v >= 99.95 => 0,
        v if v >= 9.995 => 1,
        _ => 2,
    };
    let value = figure(value, digits);
    plain(&match unit {
        0 => fl!("bytes", value = value),
        1 => fl!("kibibytes", value = value),
        2 => fl!("mebibytes", value = value),
        3 => fl!("gibibytes", value = value),
        _ => fl!("tebibytes", value = value),
    })
}

/// A byte rate: [`bytes`] per second.
pub fn byte_rate(per_s: f64) -> String {
    format!("{}/s", bytes(per_s.max(0.0).round() as u64))
}

/// A count per second (frames, operations), whole when it rounds to 10 or
/// more (so never "10.0/s").
pub fn per_second(per_s: f64) -> String {
    let v = per_s.max(0.0);
    format!("{}/s", figure(v, if v >= 9.95 { 0 } else { 1 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::{date, time};

    /// Wednesday 30 September 2026, 14:23.
    const DAY: Date = date(2026, 9, 30);
    const TIME: Time = time(14, 23, 7, 0);

    fn formats(locale: &str) -> Formats {
        Formats::new(locale, "UTC")
    }

    /// The process's formats and strings, in `locale`.
    fn select(locale: &str) {
        *CURRENT.write().unwrap() = Some(Arc::new(formats(locale)));
        crate::l10n::CATALOGUE.select(&[locale.to_string()]);
    }

    #[test]
    fn the_timer_lands_just_after_the_next_whole_minute() {
        let minute = NANOS_PER_MINUTE;
        for now in [0, 1, minute - 1, minute, 5 * minute + 17_000_000_000] {
            let wait = until_next_minute(now.into());
            assert_eq!((now + wait) % minute, 5_000_000, "now={now}");
            assert!(wait > 0 && wait <= minute + 5_000_000);
        }
    }

    #[fuchsia::test]
    async fn a_corrected_clock_is_seen_at_once_and_only_once() {
        // What `follow_time` asks of this process's own clock.
        fuchsia_runtime::duplicate_utc_clock_handle(zx::Rights::WAIT).expect("may wait on it");

        let clock = UtcClock::create(zx::ClockOpts::empty(), None).unwrap();
        let set = |ns| {
            let value = fuchsia_runtime::UtcInstant::from_nanos(ns);
            clock.update(zx::ClockUpdate::builder().approximate_value(value)).unwrap();
        };
        set(1);
        let mut wait = pin!(fasync::OnSignals::new(&clock, zx::Signals::CLOCK_UPDATED));
        assert!(futures::poll!(&mut wait).is_pending(), "an earlier correction is over");
        set(2);
        wait.await.unwrap();

        // The same through the wait the clock uses, unless a minute ends just
        // then, which also returns.
        let mut wait = pin!(minute_or_correction(Some(&clock)));
        let _ = futures::poll!(&mut wait);
        set(3);
        let start = fasync::MonotonicInstant::now();
        wait.await;
        assert!((fasync::MonotonicInstant::now() - start).into_seconds() < 10);
    }

    #[test]
    fn dates_and_times_are_the_languages_own() {
        let all = |locale: &str| {
            let f = formats(locale);
            [
                f.weekday_day_month(DAY, false),
                f.weekday_day_month(DAY, true),
                f.date(DAY),
                f.month_year(DAY),
                f.weekday(DAY, true),
                f.time(TIME).replace('\u{a0}', " "),
            ]
        };
        assert_eq!(
            all("en-GB-u-hc-h23"),
            [
                "Wednesday 30 September",
                "Wed 30 Sept",
                "30 September 2026",
                "September 2026",
                "Wed",
                "14:23"
            ]
        );
        assert_eq!(
            all("en-US-u-hc-h12-x-fxdef"),
            [
                "Wednesday, September 30",
                "Wed, Sep 30",
                "September 30, 2026",
                "September 2026",
                "Wed",
                "2:23 PM"
            ]
        );
        assert_eq!(
            all("el-GR-u-ca-gregory-fw-mon-hc-h23-ms-metric-nu-latn-tz-grath"),
            [
                "Τετάρτη 30 Σεπτεμβρίου",
                "Τετ 30 Σεπ",
                "30 Σεπτεμβρίου 2026",
                "Σεπτέμβριος 2026",
                "Τετ",
                "14:23"
            ]
        );
        assert_eq!(formats("el-GR-u-hc-h12").time(TIME), "2:23\u{a0}μ.μ.");
    }

    #[test]
    fn weeks_start_where_the_region_says() {
        assert_eq!(formats("en-US").first_weekday(), Weekday::Sunday);
        assert_eq!(formats("en-GB").first_weekday(), Weekday::Monday);
        assert_eq!(formats("en-US-u-fw-mon").first_weekday(), Weekday::Monday, "the profile's");
        assert_eq!(formats("en-US").first_weekday_name(), "Sunday");
        assert_eq!(formats("el-GR").first_weekday_name(), "Δευτέρα");
        assert!(formats("el-GR").is_weekend(Weekday::Sunday));
        assert!(!formats("el-GR").is_weekend(Weekday::Friday));
        assert!(formats("ar-EG").is_weekend(Weekday::Friday));
    }

    #[test]
    fn a_moment_is_said_as_far_as_it_needs() {
        select("el-GR-u-hc-h23");
        let f = current();
        let at = |d: Date| f.moment_from(d.to_datetime(TIME), DAY);
        assert_eq!(at(DAY), "14:23");
        assert_eq!(at(date(2026, 10, 1)), "14:23", "a clock set back");
        assert_eq!(at(date(2026, 9, 29)), "Χθες 14:23");
        assert_eq!(at(date(2026, 9, 28)), "Δευ 14:23");
        assert_eq!(at(date(2026, 9, 24)), "Πέμ 14:23");
        assert_eq!(at(date(2026, 9, 23)), "23 Σεπ");
        assert_eq!(at(date(2026, 8, 30)), "30 Αυγ", "a month is not no days");
    }

    #[test]
    fn numbers_and_units_in_other_languages() {
        assert_eq!(formats("el-GR").number(1234567.891, 2), "1.234.567,89");
        assert_eq!(formats("en-GB").number(-1234.5, 1), "-1,234.5");
        select("de-DE");
        assert_eq!(bytes(3 << 29), "1,50 GiB");
        assert_eq!(percent(0.456), "46\u{a0}%");
        select("fr-FR");
        assert_eq!(bytes(3 << 29), "1,50\u{a0}Gio");
        select("el-GR");
        assert_eq!(per_second(7.24), "7,2/s");
        assert_eq!(percent_of(1.35), "135%");
        assert_eq!(formats("el-GR").uppercase("Σεπτέμβριος"), "ΣΕΠΤΕΜΒΡΙΟΣ");
    }

    #[test]
    fn what_is_not_a_locale_or_zone_is_us_english_and_utc() {
        let f = Formats::new("not a locale", "Not/AZone");
        assert_eq!(f.month_year(DAY), "September 2026");
        assert_eq!(f.local(Timestamp::UNIX_EPOCH), date(1970, 1, 1).at(0, 0, 0, 0));
    }

    #[test]
    fn bytes_take_the_largest_unit_with_three_figures() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(1024), "1.00 KiB");
        assert_eq!(bytes(456 * 1024), "456 KiB");
        assert_eq!(bytes(12 * 1024 * 1024 + 300 * 1024), "12.3 MiB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024 / 2), "1.50 GiB");
        assert_eq!(bytes(9_437_184), "9.00 MiB", "Hello's three buffers");
        assert_eq!(bytes(u64::MAX), "16777216 TiB", "TiB is the last unit");
        // Just under a boundary: the figure it rounds to decides.
        const MIB: u64 = 1024 * 1024;
        assert_eq!(bytes(1024 * MIB - MIB / 4), "1.00 GiB", "not 1024 MiB");
        assert_eq!(bytes(10 * MIB - MIB / 400), "10.0 MiB", "not 10.00 MiB");
        assert_eq!(bytes(100 * MIB - MIB / 40), "100 MiB", "not 100.0 MiB");
        assert_eq!(bytes(1023 * MIB), "1023 MiB");
    }

    #[test]
    fn rates_and_shares() {
        assert_eq!(byte_rate(1536.0), "1.50 KiB/s");
        assert_eq!(byte_rate(-1.0), "0 B/s");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.001), "<1%");
        assert_eq!(percent(0.456), "46%");
        assert_eq!(percent(1.7), "100%");
        assert_eq!(per_second(0.0), "0.0/s");
        assert_eq!(per_second(7.24), "7.2/s");
        assert_eq!(per_second(59.6), "60/s");
        assert_eq!(per_second(9.96), "10/s", "not 10.0/s");
        assert_eq!(per_second(9.94), "9.9/s");
        assert_eq!(per_second(f64::NAN), "0.0/s");
        assert_eq!(percent(f32::NAN), "\u{2013}");
    }
}
