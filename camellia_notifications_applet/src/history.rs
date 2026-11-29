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

/// "just now", "4 min ago", "2 h ago", "3 d ago". Coarse on purpose: the
/// popup is not re-rendered on a timer, so a finer unit would be wrong more
/// often than it was right.
pub fn relative(now_ns: i64, then_ns: i64) -> String {
    let secs = (now_ns - then_ns).max(0) / 1_000_000_000;
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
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

    const S: i64 = 1_000_000_000;

    #[test]
    fn relative_times_are_coarse_and_never_negative() {
        assert_eq!(relative(100 * S, 100 * S), "just now");
        assert_eq!(relative(100 * S, 41 * S), "just now");
        assert_eq!(relative(100 * S, 40 * S), "1 min ago");
        assert_eq!(relative(3700 * S, 0), "1 h ago");
        assert_eq!(relative(3 * 86_400 * S + 5 * S, 0), "3 d ago");
        // A clock that reads earlier than the entry (never, but cheap).
        assert_eq!(relative(0, 100 * S), "just now");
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
