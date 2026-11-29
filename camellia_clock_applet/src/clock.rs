// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The clock's pure half: civil dates, the ten bar formats, the month grid
//! the calendar popup draws, and the preferences file.
//!
//! Written out rather than pulled from `chrono` because all of it is closed-
//! form arithmetic, it is the one genuinely testable part of an applet whose
//! layout is libcosmic's, and a date library is a third-party dependency with
//! an `fx update-rustc-third-party` run behind it. Time zones are *not* here:
//! the offset comes from `fuchsia.intl.TimeZones`, and everything below works
//! on local seconds (UTC plus that offset).
//!
//! Design: [documentation/a20a_clock_applet.md](../../documentation/a20a_clock_applet.md).

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Monday first, so a weekday is its ISO number minus one.
const WEEKDAYS: [&str; 7] =
    ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

pub fn month_name(month: u32) -> &'static str {
    MONTHS[(month.clamp(1, 12) - 1) as usize]
}

/// `0` = Monday .. `6` = Sunday.
pub fn weekday_name(weekday: u32) -> &'static str {
    WEEKDAYS[(weekday % 7) as usize]
}

fn short(name: &str) -> &str {
    &name[..3]
}

pub fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

#[cfg(test)]
pub fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm; exact
/// for every Gregorian date, negative before the epoch).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`]: `(year, month, day)`.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `0` = Monday .. `6` = Sunday. 1970-01-01 was a Thursday.
pub fn weekday_of_days(days: i64) -> u32 {
    (days + 3).rem_euclid(7) as u32
}

/// A civil date and time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    /// 1..=12
    pub month: u32,
    /// 1..=31
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    /// `0` = Monday .. `6` = Sunday.
    pub weekday: u32,
}

/// Break local seconds (UTC seconds plus the zone offset) into civil fields.
pub fn civil(local_secs: i64) -> Civil {
    let days = local_secs.div_euclid(86_400);
    let rem = local_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    Civil {
        year,
        month,
        day,
        hour: (rem / 3600) as u32,
        minute: ((rem % 3600) / 60) as u32,
        weekday: weekday_of_days(days),
    }
}

/// `1..=366`.
pub fn day_of_year(year: i64, month: u32, day: u32) -> u32 {
    (days_from_civil(year, month, day) - days_from_civil(year, 1, 1)) as u32 + 1
}

/// How much of the year has gone, `0..=100`: today's day of the year over
/// the year's length, rounded.
pub fn year_progress_percent(year: i64, month: u32, day: u32) -> u32 {
    let len = if is_leap(year) { 366 } else { 365 };
    ((day_of_year(year, month, day) * 100 + len / 2) / len).min(100)
}

/// The ISO 8601 week number of a date: the week containing its Thursday.
pub fn iso_week(year: i64, month: u32, day: u32) -> u32 {
    let days = days_from_civil(year, month, day);
    let thursday = days - weekday_of_days(days) as i64 + 3;
    let (ty, _, _) = civil_from_days(thursday);
    ((thursday - days_from_civil(ty, 1, 1)) / 7 + 1) as u32
}

/// `14:23`
fn time_24(c: &Civil) -> String {
    format!("{:02}:{:02}", c.hour, c.minute)
}

/// `2:23pm`, `12:05am`, `12:00pm`.
fn time_12(c: &Civil) -> String {
    let h = match c.hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{h}:{:02}{}", c.minute, if c.hour < 12 { "am" } else { "pm" })
}

/// The bar's formats, in the order a right click cycles them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// `Wednesday 30 September 14:23`
    Long24,
    /// `Wednesday 30 September 2:23pm`
    Long12,
    /// `Wed 30 Sep 14:23`
    Short24,
    /// `Wed 30 Sep 2:23pm`
    Short12,
    /// `30 September 2026`
    Date,
    /// `2026-09-30 14:23`
    Iso,
    /// `Wednesday 14:23`
    Weekday24,
    /// `Wednesday 2:23pm`
    Weekday12,
    /// `14:23`
    Time24,
    /// `2:23pm`
    Time12,
}

impl Format {
    pub const ALL: [Format; 10] = [
        Format::Long24,
        Format::Long12,
        Format::Short24,
        Format::Short12,
        Format::Date,
        Format::Iso,
        Format::Weekday24,
        Format::Weekday12,
        Format::Time24,
        Format::Time12,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|f| *f == self).unwrap_or(0)
    }

    /// An out-of-range index (an old or hand-edited preferences file) is the
    /// default.
    pub fn from_index(i: usize) -> Format {
        Self::ALL.get(i).copied().unwrap_or(Format::Long24)
    }

    /// The next format, wrapping after the last.
    pub fn next(self) -> Format {
        Self::from_index((self.index() + 1) % Self::ALL.len())
    }

    pub fn render(self, c: &Civil) -> String {
        let wd = weekday_name(c.weekday);
        let mo = month_name(c.month);
        match self {
            Format::Long24 => format!("{wd} {} {mo} {}", c.day, time_24(c)),
            Format::Long12 => format!("{wd} {} {mo} {}", c.day, time_12(c)),
            Format::Short24 => format!("{} {} {} {}", short(wd), c.day, short(mo), time_24(c)),
            Format::Short12 => format!("{} {} {} {}", short(wd), c.day, short(mo), time_12(c)),
            Format::Date => format!("{} {mo} {}", c.day, c.year),
            Format::Iso => format!("{}-{:02}-{:02} {}", c.year, c.month, c.day, time_24(c)),
            Format::Weekday24 => format!("{wd} {}", time_24(c)),
            Format::Weekday12 => format!("{wd} {}", time_12(c)),
            Format::Time24 => time_24(c),
            Format::Time12 => time_12(c),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeekStart {
    Monday,
    Sunday,
}

impl WeekStart {
    /// The weekday (`0` = Monday) of each column, left to right.
    pub fn columns(self) -> [u32; 7] {
        match self {
            WeekStart::Monday => [0, 1, 2, 3, 4, 5, 6],
            WeekStart::Sunday => [6, 0, 1, 2, 3, 4, 5],
        }
    }
}

/// One cell of the month grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    /// `0` = Monday .. `6` = Sunday.
    pub weekday: u32,
    /// Belongs to the month shown, rather than a neighbour's.
    pub in_month: bool,
}

/// Six weeks, always: every month fits, and the popup never changes height.
pub const GRID_ROWS: usize = 6;

/// The calendar for one month: six rows of seven cells and each row's ISO
/// week number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthGrid {
    pub rows: [[Cell; 7]; GRID_ROWS],
    pub weeks: [u32; GRID_ROWS],
}

pub fn month_grid(year: i64, month: u32, start: WeekStart) -> MonthGrid {
    let first = days_from_civil(year, month, 1);
    let first_column = start.columns().iter().position(|w| *w == weekday_of_days(first)).unwrap();
    let origin = first - first_column as i64;
    let cell = |d: i64| {
        let (y, m, day) = civil_from_days(d);
        Cell {
            year: y,
            month: m,
            day,
            weekday: weekday_of_days(d),
            in_month: y == year && m == month,
        }
    };
    let mut rows = [[cell(origin); 7]; GRID_ROWS];
    let mut weeks = [0; GRID_ROWS];
    for (r, row) in rows.iter_mut().enumerate() {
        for (c, slot) in row.iter_mut().enumerate() {
            *slot = cell(origin + (r * 7 + c) as i64);
        }
        // The row's Monday decides its ISO week; for a Sunday-first row that
        // is the second cell, which is the reference's numbering.
        let monday = row.iter().find(|c| c.weekday == 0).unwrap();
        weeks[r] = iso_week(monday.year, monday.month, monday.day);
    }
    MonthGrid { rows, weeks }
}

/// The month before or after `(year, month)`.
pub fn step_month(year: i64, month: u32, forward: bool) -> (i64, u32) {
    match (forward, month) {
        (true, 12) => (year + 1, 1),
        (true, m) => (year, m + 1),
        (false, 1) => (year - 1, 12),
        (false, m) => (year, m - 1),
    }
}

/// What the applet remembers across restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub format: Format,
    pub week_start: WeekStart,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { format: Format::Long24, week_start: WeekStart::Monday }
    }
}

impl Prefs {
    /// `key=value` lines. Forgiving: an unknown key, a bad value or a missing
    /// line keeps that field's default, so an old file never breaks the clock.
    pub fn parse(text: &str) -> Prefs {
        let mut p = Prefs::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match (k.trim(), v.trim()) {
                ("format", v) => {
                    if let Ok(i) = v.parse() {
                        p.format = Format::from_index(i);
                    }
                }
                ("week_start", "monday") => p.week_start = WeekStart::Monday,
                ("week_start", "sunday") => p.week_start = WeekStart::Sunday,
                _ => {}
            }
        }
        p
    }

    pub fn serialize(&self) -> String {
        let ws = match self.week_start {
            WeekStart::Monday => "monday",
            WeekStart::Sunday => "sunday",
        };
        format!("format={}\nweek_start={ws}\n", self.format.index())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wednesday 30 September 2026, 14:23 -- the operator's example.
    fn example() -> Civil {
        civil(days_from_civil(2026, 9, 30) * 86_400 + 14 * 3600 + 23 * 60 + 7)
    }

    #[test]
    fn every_format_matches_the_operators_example() {
        let c = example();
        let got: Vec<String> = Format::ALL.iter().map(|f| f.render(&c)).collect();
        assert_eq!(
            got,
            vec![
                "Wednesday 30 September 14:23",
                "Wednesday 30 September 2:23pm",
                "Wed 30 Sep 14:23",
                "Wed 30 Sep 2:23pm",
                "30 September 2026",
                "2026-09-30 14:23",
                "Wednesday 14:23",
                "Wednesday 2:23pm",
                "14:23",
                "2:23pm",
            ]
        );
    }

    #[test]
    fn right_click_cycles_every_format_and_wraps() {
        let mut f = Format::Long24;
        for expected in Format::ALL.iter().skip(1).chain(std::iter::once(&Format::Long24)) {
            f = f.next();
            assert_eq!(f, *expected);
        }
    }

    #[test]
    fn twelve_hour_edges() {
        let at = |h: u32, m: u32| {
            civil(days_from_civil(2026, 1, 5) * 86_400 + (h * 3600 + m * 60) as i64)
        };
        assert_eq!(Format::Time12.render(&at(0, 5)), "12:05am");
        assert_eq!(Format::Time12.render(&at(12, 0)), "12:00pm");
        assert_eq!(Format::Time12.render(&at(13, 0)), "1:00pm");
        assert_eq!(Format::Time12.render(&at(23, 59)), "11:59pm");
        assert_eq!(Format::Time12.render(&at(9, 5)), "9:05am");
        assert_eq!(Format::Time24.render(&at(9, 5)), "09:05");
        assert_eq!(Format::Short24.render(&at(9, 5)), "Mon 5 Jan 09:05", "the day is not padded");
    }

    #[test]
    fn the_epoch_is_a_thursday_and_seconds_do_not_show() {
        assert_eq!(Format::Long24.render(&civil(0)), "Thursday 1 January 00:00");
        assert_eq!(Format::Long24.render(&civil(59)), "Thursday 1 January 00:00");
        assert_eq!(Format::Long24.render(&civil(60)), "Thursday 1 January 00:01");
    }

    #[test]
    fn a_negative_offset_across_midnight_is_the_previous_day() {
        // 2026-01-01T02:00Z at UTC-5 is 21:00 on 31 December 2025.
        let utc = days_from_civil(2026, 1, 1) * 86_400 + 2 * 3600;
        let c = civil(utc - 5 * 3600);
        assert_eq!((c.year, c.month, c.day, c.hour), (2025, 12, 31, 21));
    }

    #[test]
    fn civil_round_trips_across_leap_years() {
        for days in (-800..40_000).step_by(3) {
            let (y, m, d) = civil_from_days(days);
            assert!((1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m));
            assert_eq!(days_from_civil(y, m, d), days, "{y}-{m}-{d}");
        }
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert!(is_leap(2000) && !is_leap(1900) && !is_leap(2026));
    }

    /// The reference screenshot: September 2026, Sunday first.
    #[test]
    fn september_2026_starting_on_sunday_matches_the_reference() {
        let g = month_grid(2026, 9, WeekStart::Sunday);
        assert_eq!((g.rows[0][0].month, g.rows[0][0].day), (8, 30));
        assert!(!g.rows[0][0].in_month);
        assert_eq!(g.rows[0][2].day, 1);
        assert!(g.rows[0][2].in_month);
        assert_eq!((g.rows[4][0].day, g.rows[4][0].weekday), (27, 6), "27th is a Sunday");
        assert_eq!((g.rows[5][6].month, g.rows[5][6].day), (10, 10));
        assert_eq!(g.weeks, [36, 37, 38, 39, 40, 41]);
    }

    #[test]
    fn september_2026_starting_on_monday() {
        let g = month_grid(2026, 9, WeekStart::Monday);
        assert_eq!((g.rows[0][0].month, g.rows[0][0].day), (8, 31));
        assert_eq!(g.rows[0][1].day, 1);
        assert!(g.rows.iter().all(|r| r[0].weekday == 0 && r[6].weekday == 6));
        assert_eq!(g.weeks, [36, 37, 38, 39, 40, 41]);
    }

    /// February 2027 starts on a Monday: a Monday-first grid starts on the
    /// 1st and a Sunday-first one on 31 January.
    #[test]
    fn a_month_starting_on_the_first_column() {
        assert_eq!(weekday_of_days(days_from_civil(2027, 2, 1)), 0);
        let m = month_grid(2027, 2, WeekStart::Monday);
        assert_eq!((m.rows[0][0].month, m.rows[0][0].day), (2, 1));
        let s = month_grid(2027, 2, WeekStart::Sunday);
        assert_eq!((s.rows[0][0].month, s.rows[0][0].day), (1, 31));
        for g in [m, s] {
            let in_month = g.rows.iter().flatten().filter(|c| c.in_month).count();
            assert_eq!(in_month, 28);
        }
    }

    #[test]
    fn iso_weeks_at_year_boundaries() {
        assert_eq!(iso_week(2026, 1, 1), 1); // a Thursday
        assert_eq!(iso_week(2027, 1, 1), 53); // a Friday: 2026 has 53 weeks
        assert_eq!(iso_week(2026, 12, 31), 53);
        assert_eq!(iso_week(2025, 12, 29), 1); // Monday of 2026's week 1
        assert_eq!(iso_week(2026, 9, 27), 39);
    }

    #[test]
    fn year_progress() {
        assert_eq!(year_progress_percent(2026, 9, 27), 74, "the reference");
        assert_eq!(year_progress_percent(2026, 1, 1), 0);
        assert_eq!(year_progress_percent(2026, 12, 31), 100);
        assert_eq!(day_of_year(2024, 12, 31), 366);
    }

    #[test]
    fn stepping_months_wraps_the_year() {
        assert_eq!(step_month(2026, 12, true), (2027, 1));
        assert_eq!(step_month(2026, 1, false), (2025, 12));
        assert_eq!(step_month(2026, 9, true), (2026, 10));
    }

    #[test]
    fn prefs_round_trip_and_parse_forgivingly() {
        let p = Prefs { format: Format::Iso, week_start: WeekStart::Sunday };
        assert_eq!(Prefs::parse(&p.serialize()), p);
        assert_eq!(Prefs::parse(""), Prefs::default());
        assert_eq!(Prefs::default().week_start, WeekStart::Monday);
        let odd = Prefs::parse("format=99\nweek_start=friday\ncolour=blue\nnonsense");
        assert_eq!(odd, Prefs::default(), "bad values keep the defaults");
        assert_eq!(Prefs::parse("week_start=sunday").format, Format::Long24);
    }
}
