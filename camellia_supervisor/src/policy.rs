// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! H7 §3.2: when to restart the window manager, and whether to relaunch the
//! apps that were open.

use std::time::Duration;

/// How long the window manager must stay up before a crash is treated as
/// isolated again (resetting backoff and safe mode).
pub const WINDOW: Duration = Duration::from_secs(60);
/// This many consecutive short-lived crashes start the backoff.
pub const QUICK_CRASHES: usize = 3;
pub const FIRST_DELAY: Duration = Duration::from_secs(1);
pub const MAX_DELAY: Duration = Duration::from_secs(30);

/// What to do about one crash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decision {
    /// Wait this long before starting the window manager again.
    pub delay: Duration,
    /// Relaunch the apps that were open. `false` is safe mode: an app may be
    /// what crashed it.
    pub relaunch: bool,
}

#[derive(Default)]
pub struct Policy {
    /// When the current WM run started, used to measure WM uptime rather than
    /// wall time (so backoff sleeps do not count toward the quiet window).
    started_at: Option<zx::MonotonicInstant>,
    /// Consecutive crashes without a `WINDOW`-long healthy run in between.
    consecutive_crashes: usize,
}

impl Policy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that a WM run started at `now`.
    pub fn on_start(&mut self, now: zx::MonotonicInstant) {
        self.started_at = Some(now);
    }

    pub fn on_crash(&mut self, now: zx::MonotonicInstant) -> Decision {
        let window = zx::MonotonicDuration::from_nanos(WINDOW.as_nanos() as i64);
        let healthy = self.started_at.take().is_some_and(|start| now - start > window);
        if healthy {
            self.consecutive_crashes = 1;
        } else {
            self.consecutive_crashes = self.consecutive_crashes.saturating_add(1);
        }
        let n = self.consecutive_crashes;
        let delay = if n < QUICK_CRASHES {
            Duration::ZERO
        } else {
            let doublings = (n - QUICK_CRASHES).min(16) as u32;
            FIRST_DELAY.saturating_mul(1 << doublings).min(MAX_DELAY)
        };
        let relaunch = n == 1;
        Decision { delay, relaunch }
    }
}

/// The app ids to launch for a `WatchWindows` snapshot (bottom-to-top, topmost
/// last), in launch order: each id once, bottom-most first, so the app that
/// was on top is launched last and ends up focused. Empty ids are skipped.
pub fn launch_order<'a>(snapshot_app_ids: impl DoubleEndedIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    // Walk from topmost down so an app with several windows is placed by its
    // topmost one, then reverse back to bottom-most first.
    let distinct: Vec<&str> =
        snapshot_app_ids.rev().filter(|id| !id.is_empty() && seen.insert(*id)).collect();
    distinct.into_iter().rev().map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> zx::MonotonicInstant {
        zx::MonotonicInstant::from_nanos(secs * 1_000_000_000)
    }

    #[test]
    fn a_lone_crash_restarts_at_once_and_relaunches() {
        let mut p = Policy::new();
        p.on_start(at(0));
        assert_eq!(p.on_crash(at(100)), Decision { delay: Duration::ZERO, relaunch: true });
        // A minute and more of uptime later: as good as the first.
        p.on_start(at(100));
        assert_eq!(p.on_crash(at(200)), Decision { delay: Duration::ZERO, relaunch: true });
    }

    #[test]
    fn a_quick_second_crash_is_safe_mode() {
        let mut p = Policy::new();
        p.on_start(at(0));
        assert!(p.on_crash(at(100)).relaunch);
        p.on_start(at(100));
        assert_eq!(p.on_crash(at(130)), Decision { delay: Duration::ZERO, relaunch: false });
        // Safe mode lasts until a quiet minute of WM uptime.
        p.on_start(at(130));
        assert!(!p.on_crash(at(150)).relaunch);
        p.on_start(at(150));
        assert!(p.on_crash(at(300)).relaunch);
    }

    #[test]
    fn a_crash_loop_backs_off_and_does_not_self_cancel_during_sleeps() {
        let mut p = Policy::new();
        let mut now = 1000i64;
        let mut delays = Vec::new();
        for _ in 0..12 {
            p.on_start(at(now));
            // Crash after 3s of uptime each time.
            now += 3;
            let d = p.on_crash(at(now));
            delays.push(d.delay.as_secs());
            now += d.delay.as_secs() as i64;
        }
        assert_eq!(delays, [0, 0, 1, 2, 4, 8, 16, 30, 30, 30, 30, 30]);
        // Sleep time does not count as uptime: 31s of uptime after a 30s sleep
        // stays in safe mode and at MAX_DELAY.
        p.on_start(at(now));
        now += 31;
        assert_eq!(p.on_crash(at(now)), Decision { delay: MAX_DELAY, relaunch: false });
        now += MAX_DELAY.as_secs() as i64;
        // Past a full quiet minute of uptime, the count and safe mode reset.
        p.on_start(at(now));
        now += 61;
        assert_eq!(p.on_crash(at(now)), Decision { delay: Duration::ZERO, relaunch: true });
    }

    #[test]
    fn launch_order_is_distinct_bottom_first() {
        // WatchWindows is bottom-to-top (topmost last).
        let snapshot = ["org.x.Bottom", "org.x.Top", "", "org.x.Mid", "org.x.Top"];
        assert_eq!(launch_order(snapshot.into_iter()), ["org.x.Bottom", "org.x.Mid", "org.x.Top"]);
        assert!(launch_order(std::iter::empty()).is_empty());
    }
}
