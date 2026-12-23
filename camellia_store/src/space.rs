// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! M1 (documentation/m1_system_monitor.md §5.7): how full the disk is, and
//! what the store tells the user about it. Pure.
//!
//! Low below the smaller of 10% of the disk and 2 GiB free, critical below
//! 500 MiB. A level is left only once free space is 10% above its
//! threshold (hysteresis), so a reading that hovers at one neither flaps
//! nor notifies twice; a notification goes out only when the level gets
//! worse than what the user was last told, so one that failed to go out is
//! sent at the next check.

use camellia_l10n::fl;
use camellia_l10n::format::bytes;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Low is never set above this, however large the disk.
pub const LOW_AT_MOST: u64 = 2 * GIB;
/// Below this, installs and updates are refused.
pub const CRITICAL: u64 = 500 * MIB;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Ok,
    Low,
    Critical,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Low => "low",
            Level::Critical => "critical",
        }
    }
}

/// (low, critical) for a disk of `total` bytes. On a small disk low is
/// never below critical.
pub fn thresholds(total: u64) -> (u64, u64) {
    ((total / 10).min(LOW_AT_MOST).max(CRITICAL), CRITICAL)
}

/// Whether `free` is far enough above `threshold` to leave its level.
fn clear_of(free: u64, threshold: u64) -> bool {
    free >= threshold.saturating_add(threshold / 10)
}

/// The level after a reading of `free` of `total` bytes, from `previous`.
pub fn next(previous: Level, free: u64, total: u64) -> Level {
    let (low, critical) = thresholds(total);
    if free < critical || (previous == Level::Critical && !clear_of(free, critical)) {
        Level::Critical
    } else if free < low || (previous >= Level::Low && !clear_of(free, low)) {
        Level::Low
    } else {
        Level::Ok
    }
}

/// Whether an install or update is refused: below critical now (the
/// reading itself, not the level, so the hysteresis never refuses one).
pub fn refuses(free: u64, total: u64) -> bool {
    free < thresholds(total).1
}

/// The notification (summary, body) for a reading at `next` when the user
/// was last told `told`, with `free` bytes left; `None` unless the level is
/// worse than that.
pub fn notification(told: Level, next: Level, free: u64) -> Option<(String, String)> {
    if next <= told {
        return None;
    }
    match next {
        Level::Ok => None,
        Level::Low => Some((fl!("disk-low"), fl!("disk-low-body", left = bytes(free)))),
        Level::Critical => Some((fl!("disk-full"), fl!("disk-full-body", left = bytes(free)))),
    }
}

/// What the user has been told after a check at `level`, from `told`:
/// `level` once its notification was `sent`, or when it is no worse (a
/// better level needs no notification, and a worse one later is news
/// again); otherwise still `told`, so the next check tries again.
pub fn told_after(told: Level, level: Level, sent: bool) -> Level {
    if sent || level <= told { level } else { told }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: u64 = 64 * GIB;

    #[test]
    fn low_is_the_smaller_of_a_tenth_and_two_gib() {
        assert_eq!(thresholds(64 * GIB), (2 * GIB, CRITICAL));
        assert_eq!(thresholds(10 * GIB), (GIB, CRITICAL));
        // A 2 GiB disk: a tenth is below critical, so low is critical.
        assert_eq!(thresholds(2 * GIB), (CRITICAL, CRITICAL));
        assert_eq!(thresholds(0), (CRITICAL, CRITICAL));
    }

    #[test]
    fn each_level_by_its_threshold() {
        assert_eq!(next(Level::Ok, 10 * GIB, DISK), Level::Ok);
        assert_eq!(next(Level::Ok, 2 * GIB - 1, DISK), Level::Low);
        assert_eq!(next(Level::Ok, CRITICAL - 1, DISK), Level::Critical);
        assert_eq!(next(Level::Low, CRITICAL - 1, DISK), Level::Critical);
        assert_eq!(next(Level::Ok, 0, 0), Level::Critical);
    }

    #[test]
    fn a_level_is_left_only_ten_percent_above_its_threshold() {
        let low = 2 * GIB;
        let clear = low + low / 10;
        assert_eq!(next(Level::Low, low, DISK), Level::Low, "at the threshold");
        assert_eq!(next(Level::Low, clear - 1, DISK), Level::Low);
        assert_eq!(next(Level::Low, clear, DISK), Level::Ok);
        let critical_clear = CRITICAL + CRITICAL / 10;
        assert_eq!(next(Level::Critical, critical_clear - 1, DISK), Level::Critical);
        // Out of critical but still under low: low, not ok.
        assert_eq!(next(Level::Critical, critical_clear, DISK), Level::Low);
        assert_eq!(next(Level::Critical, 10 * GIB, DISK), Level::Ok);
    }

    #[test]
    fn hovering_at_a_threshold_notifies_once() {
        let (mut level, mut told) = (Level::Ok, Level::Ok);
        let mut sent = 0;
        for free in [3 * GIB, 2 * GIB - 1, 2 * GIB + 1, 2 * GIB - 1, 2 * GIB + 100 * MIB] {
            level = next(level, free, DISK);
            let send = notification(told, level, free).is_some();
            sent += send as u32;
            told = told_after(told, level, send);
        }
        assert_eq!(level, Level::Low);
        assert_eq!(sent, 1);
    }

    #[test]
    fn a_worse_level_notifies_and_a_better_one_does_not() {
        let low = notification(Level::Ok, Level::Low, 800 * MIB).unwrap();
        assert_eq!(low.0, "Disk almost full");
        assert_eq!(
            camellia_l10n::plain(&low.1),
            "800 MiB left. Remove apps or files you do not need in Settings > Apps or Files."
        );
        let full = notification(Level::Low, Level::Critical, 300 * MIB).unwrap();
        assert_eq!(full.0, "Disk full");
        assert!(
            camellia_l10n::plain(&full.1)
                .starts_with("Only 300 MiB left: apps cannot be installed or updated.")
        );
        assert!(notification(Level::Ok, Level::Critical, 1).is_some());
        assert_eq!(notification(Level::Critical, Level::Low, 600 * MIB), None);
        assert_eq!(notification(Level::Low, Level::Ok, 3 * GIB), None);
        assert_eq!(notification(Level::Low, Level::Low, 1), None);
    }

    #[test]
    fn refusing_follows_the_reading_not_the_level() {
        assert!(refuses(CRITICAL - 1, DISK));
        assert!(!refuses(CRITICAL, DISK));
    }

    #[test]
    fn a_notification_that_failed_is_sent_at_the_next_check() {
        // Low, but the notification did not go out: still owed.
        let told = told_after(Level::Ok, Level::Low, false);
        assert_eq!(told, Level::Ok);
        assert!(notification(told, Level::Low, GIB).is_some());
        // Sent this time: not again.
        let told = told_after(told, Level::Low, true);
        assert_eq!(told, Level::Low);
        assert_eq!(notification(told, Level::Low, GIB), None);
    }

    #[test]
    fn a_better_level_is_what_the_user_was_told() {
        // Critical, then out of it but still low: nothing new to say...
        let told = told_after(Level::Critical, Level::Low, false);
        assert_eq!(told, Level::Low);
        // ...so critical again is news.
        assert!(notification(told, Level::Critical, CRITICAL - 1).is_some());
        assert_eq!(told_after(Level::Low, Level::Ok, false), Level::Ok);
    }
}
