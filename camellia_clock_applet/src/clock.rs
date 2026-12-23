// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The clock's pure half: the bar's styles, the month grid the calendar popup
//! draws, and the preferences file. The words and their order are the
//! language's (`camellia_l10n::format`).
//!
//! Design: [documentation/a20a_clock_applet.md](../../documentation/a20a_clock_applet.md),
//! and g8_n0_intl_design.md §8.1 for the styles.

use camellia_l10n::format::Formats;
use jiff::civil::{Date, DateTime, Weekday};
use jiff::{Span, ToSpan};

/// The bar's styles, in the order a right click cycles them. 12 or 24 hours
/// is the desktop's setting, not a style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `Wednesday 30 September 14:23`
    Long,
    /// `Wed 30 Sept 14:23`
    Short,
    /// `30 September 2026`
    Date,
    /// `2026-09-30 14:23`, the same in every language
    Iso,
    /// `Wednesday 14:23`
    Weekday,
    /// `14:23`
    Time,
}

impl Style {
    pub const ALL: [Style; 6] =
        [Style::Long, Style::Short, Style::Date, Style::Iso, Style::Weekday, Style::Time];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    /// An out-of-range index (a hand-edited preferences file) is the default.
    pub fn from_index(i: usize) -> Style {
        Self::ALL.get(i).copied().unwrap_or(Style::Long)
    }

    /// A20a's ten formats, which had a 12- and a 24-hour one of most.
    fn from_a20a_index(i: usize) -> Style {
        match i {
            2 | 3 => Style::Short,
            4 => Style::Date,
            5 => Style::Iso,
            6 | 7 => Style::Weekday,
            8 | 9 => Style::Time,
            _ => Style::Long,
        }
    }

    /// The next style, wrapping after the last.
    pub fn next(self) -> Style {
        Self::from_index((self.index() + 1) % Self::ALL.len())
    }

    pub fn render(self, f: &Formats, now: DateTime) -> String {
        let (date, time) = (now.date(), f.time(now.time()));
        match self {
            Style::Long => format!("{} {time}", f.weekday_day_month(date, false)),
            Style::Short => format!("{} {time}", f.weekday_day_month(date, true)),
            Style::Date => f.date(date),
            Style::Iso => now.strftime("%Y-%m-%d %H:%M").to_string(),
            Style::Weekday => format!("{} {time}", f.weekday(date, false)),
            Style::Time => time,
        }
    }
}

/// How much of the year has gone, `0.0..=1.0`, today included.
pub fn year_progress(date: Date) -> f32 {
    f32::from(date.day_of_year()) / f32::from(date.days_in_year())
}

/// Six weeks, always: every month fits, and the popup never changes height.
pub const GRID_ROWS: usize = 6;

/// The calendar for the month `shown` is in: six rows of seven days, from the
/// last `start` on or before the 1st.
pub fn month_grid(shown: Date, start: Weekday) -> [[Date; 7]; GRID_ROWS] {
    let first = shown.first_of_month();
    let lead = i64::from(first.weekday().since(start));
    let day = |n: usize| first.saturating_add(Span::new().days(n as i64 - lead));
    std::array::from_fn(|row| std::array::from_fn(|column| day(row * 7 + column)))
}

/// A row's ISO 8601 week number: its Monday's, wherever the week starts.
pub fn week_number(row: &[Date; 7]) -> i8 {
    row.iter().find(|d| d.weekday() == Weekday::Monday).unwrap_or(&row[0]).iso_week_date().week()
}

/// The first of the month before or after `shown`'s.
pub fn step_month(shown: Date, forward: bool) -> Date {
    let first = shown.first_of_month();
    if forward { first.saturating_add(1.month()) } else { first.saturating_sub(1.month()) }
}

/// The style in the preferences file: `style=N`, or A20a's `format=N`.
/// Forgiving: anything else is the default, so an old file never breaks the
/// clock.
pub fn parse_prefs(text: &str) -> Style {
    let value = |key: &str| {
        text.lines()
            .filter_map(|l| l.split_once('='))
            .find(|(k, _)| k.trim() == key)
            .and_then(|(_, v)| v.trim().parse().ok())
    };
    match (value("style"), value("format")) {
        (Some(i), _) => Style::from_index(i),
        (None, Some(i)) => Style::from_a20a_index(i),
        (None, None) => Style::Long,
    }
}

pub fn serialize_prefs(style: Style) -> String {
    format!("style={}\n", style.index())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    /// Wednesday 30 September 2026, 14:23 -- the operator's example.
    fn render_all(locale: &str) -> [String; 6] {
        let f = Formats::new(locale, "UTC");
        Style::ALL.map(|s| s.render(&f, date(2026, 9, 30).at(14, 23, 7, 0)).replace('\u{a0}', " "))
    }

    #[test]
    fn every_style_matches_the_design() {
        assert_eq!(
            render_all("en-GB-u-hc-h23"),
            [
                "Wednesday 30 September 14:23",
                "Wed 30 Sept 14:23",
                "30 September 2026",
                "2026-09-30 14:23",
                "Wednesday 14:23",
                "14:23",
            ]
        );
        assert_eq!(
            render_all("el-GR-u-hc-h23"),
            [
                "Τετάρτη 30 Σεπτεμβρίου 14:23",
                "Τετ 30 Σεπ 14:23",
                "30 Σεπτεμβρίου 2026",
                "2026-09-30 14:23",
                "Τετάρτη 14:23",
                "14:23",
            ]
        );
        assert_eq!(render_all("en-US-u-hc-h12")[0], "Wednesday, September 30 2:23 PM");
    }

    #[test]
    fn right_click_cycles_every_style_and_wraps() {
        let mut s = Style::Long;
        for expected in Style::ALL.iter().skip(1).chain([&Style::Long]) {
            s = s.next();
            assert_eq!(s, *expected);
        }
    }

    /// The reference screenshot: September 2026, Sunday first.
    #[test]
    fn september_2026_starting_on_sunday_matches_the_reference() {
        let g = month_grid(date(2026, 9, 27), Weekday::Sunday);
        assert_eq!(g[0][0], date(2026, 8, 30));
        assert_eq!(g[0][2], date(2026, 9, 1));
        assert_eq!(g[5][6], date(2026, 10, 10));
        assert_eq!(g.map(|row| week_number(&row)), [36, 37, 38, 39, 40, 41]);
    }

    #[test]
    fn a_month_starting_on_the_first_column() {
        let day = date(2027, 2, 14);
        assert_eq!(month_grid(day, Weekday::Monday)[0][0], date(2027, 2, 1));
        assert_eq!(month_grid(day, Weekday::Sunday)[0][0], date(2027, 1, 31));
        assert_eq!(month_grid(day, Weekday::Saturday)[0][0], date(2027, 1, 30));
    }

    #[test]
    fn weeks_at_a_year_boundary() {
        let weeks = month_grid(date(2027, 1, 1), Weekday::Monday).map(|row| week_number(&row));
        assert_eq!(weeks, [53, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn year_progress_counts_today() {
        assert_eq!((year_progress(date(2026, 9, 27)) * 100.0).round(), 74.0, "the reference");
        assert_eq!(year_progress(date(2024, 12, 31)), 1.0);
    }

    #[test]
    fn stepping_months_wraps_the_year() {
        assert_eq!(step_month(date(2026, 12, 31), true), date(2027, 1, 1));
        assert_eq!(step_month(date(2026, 1, 31), false), date(2025, 12, 1));
        assert_eq!(step_month(date(2026, 1, 31), true), date(2026, 2, 1));
    }

    #[test]
    fn prefs_round_trip_and_keep_an_a20a_choice() {
        for style in Style::ALL {
            assert_eq!(parse_prefs(&serialize_prefs(style)), style);
        }
        let old = |i: usize| parse_prefs(&format!("format={i}\nweek_start=sunday\n"));
        use Style::*;
        assert_eq!(
            std::array::from_fn::<_, 10, _>(old),
            [Long, Long, Short, Short, Date, Iso, Weekday, Weekday, Time, Time]
        );
        for odd in ["", "style=99", "format=99", "colour=blue\nnonsense", "style=x"] {
            assert_eq!(parse_prefs(odd), Long, "{odd:?}");
        }
    }
}
