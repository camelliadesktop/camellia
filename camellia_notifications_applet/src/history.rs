// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The history popup's pure half (E5 §4.4): the row model, relative times,
//! the bell's badge. No toolkit; unit-tested on the host.

use crate::stack::Notice;

/// One closed notification as the daemon keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub notice: Notice,
    /// Monotonic nanoseconds, the daemon's clock.
    pub closed_at: i64,
    pub unread: bool,
}

/// The popup's size, in the applet's logical pixels. libcosmic's own applet
/// menus are 360 wide (`applet::popup_container`).
pub const POPUP_WIDTH: u32 = 360;
pub const POPUP_HEIGHT: u32 = 480;

/// One line of body for a row, ellipsized. A history row is a summary, not
/// the notification; the whole body was on the card.
pub fn one_line(body: &str, max_chars: usize) -> String {
    let first = body.lines().next().unwrap_or("").trim();
    if first.chars().count() <= max_chars {
        return first.to_string();
    }
    let cut: String = first.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// The wall-clock time of `then_ns`, `now_ns` being now on the same uptime
/// clock (the store's, which no clock change moves).
pub fn wall_time(now_ns: i64, then_ns: i64) -> jiff::Timestamp {
    let ago = std::time::Duration::from_nanos(now_ns.saturating_sub(then_ns).max(0) as u64);
    jiff::Timestamp::now().saturating_sub(ago).unwrap_or(jiff::Timestamp::MIN)
}

/// The bell's badge text, or none.
pub fn badge(unread: u32) -> Option<String> {
    match unread {
        0 => None,
        1..=9 => Some(unread.to_string()),
        _ => Some("9+".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_time_is_as_long_ago_as_the_uptime_says() {
        const S: i64 = 1_000_000_000;
        let ago = |now, then| {
            let t = jiff::Timestamp::now().duration_since(wall_time(now, then));
            t.as_secs_f64().round()
        };
        assert_eq!(ago(3700 * S, 100 * S), 3600.0);
        assert_eq!(ago(0, 100 * S).abs(), 0.0, "never in the future");
    }

    #[test]
    fn one_line_takes_the_first_line_and_ellipsizes() {
        assert_eq!(one_line("short\nsecond", 20), "short");
        assert_eq!(one_line("  padded  ", 20), "padded");
        assert_eq!(one_line("abcdefghij", 10), "abcdefghij");
        assert_eq!(one_line("abcdefghijk", 10), "abcdefghi\u{2026}");
        assert_eq!(one_line("", 10), "");
    }

    #[test]
    fn the_badge_caps_at_nine_plus() {
        assert_eq!(badge(0), None);
        assert_eq!(badge(1), Some("1".into()));
        assert_eq!(badge(9), Some("9".into()));
        assert_eq!(badge(10), Some("9+".into()));
    }
}
