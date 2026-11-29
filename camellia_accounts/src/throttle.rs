// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Waits between failed attempts (u1_accounts_design.md §6.5).

use std::time::Duration;

/// Failures allowed with no wait.
pub const FREE_FAILURES: u32 = 5;
/// The wait after the first failure past the free ones; doubled after each
/// further failure.
pub const FIRST_WAIT: Duration = Duration::from_secs(30);
pub const MAX_WAIT: Duration = Duration::from_secs(60 * 60);

/// The wait before the next attempt after `failures` consecutive failures.
pub fn wait_after(failures: u32) -> Duration {
    if failures <= FREE_FAILURES {
        return Duration::ZERO;
    }
    let doublings = (failures - FREE_FAILURES - 1).min(31);
    FIRST_WAIT.saturating_mul(1u32 << doublings).min(MAX_WAIT)
}

/// One account's attempts. Only the count is persisted; the time of the
/// last failure is this boot's monotonic clock. A count loaded at start is
/// treated as failing *now*, so a reboot starts the full wait again and
/// never shortens it, and no wall clock is trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attempts {
    pub failures: u32,
    /// When the last failure happened (monotonic), if any this boot.
    last_failure: Option<zx::MonotonicInstant>,
}

impl Attempts {
    pub fn new() -> Self {
        Attempts { failures: 0, last_failure: None }
    }

    /// A count read from the store at `now`.
    pub fn loaded(failures: u32, now: zx::MonotonicInstant) -> Self {
        Attempts { failures, last_failure: (failures > 0).then_some(now) }
    }

    /// How long until the next attempt is allowed.
    pub fn retry_after(&self, now: zx::MonotonicInstant) -> Duration {
        let Some(last) = self.last_failure else { return Duration::ZERO };
        let wait = wait_after(self.failures);
        let elapsed = Duration::from_nanos((now - last).into_nanos().max(0) as u64);
        wait.saturating_sub(elapsed)
    }

    /// Counted before the attempt runs (so cutting the power during it
    /// cannot buy a free guess); the clock starts when it has failed.
    pub fn begin(&mut self) {
        self.failures = self.failures.saturating_add(1);
    }

    pub fn failed(&mut self, now: zx::MonotonicInstant) {
        self.last_failure = Some(now);
    }

    pub fn succeeded(&mut self) {
        *self = Attempts::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> zx::MonotonicInstant {
        zx::MonotonicInstant::from_nanos(secs * 1_000_000_000)
    }

    #[test]
    fn the_wait_table() {
        for f in 0..=5 {
            assert_eq!(wait_after(f), Duration::ZERO, "{f}");
        }
        assert_eq!(wait_after(6), Duration::from_secs(30));
        assert_eq!(wait_after(7), Duration::from_secs(60));
        assert_eq!(wait_after(8), Duration::from_secs(120));
        assert_eq!(wait_after(12), Duration::from_secs(1920));
        assert_eq!(wait_after(13), MAX_WAIT);
        assert_eq!(wait_after(u32::MAX), MAX_WAIT);
    }

    #[test]
    fn an_attempt_counts_before_it_runs() {
        let mut a = Attempts::new();
        for _ in 0..6 {
            a.begin();
            a.failed(at(100));
        }
        assert_eq!(a.failures, 6);
        assert_eq!(a.retry_after(at(100)), Duration::from_secs(30));
        assert_eq!(a.retry_after(at(110)), Duration::from_secs(20));
        assert_eq!(a.retry_after(at(130)), Duration::ZERO);

        // Begun and never finished (the power was cut): still counted.
        a.begin();
        assert_eq!(a.failures, 7);
        a.succeeded();
        assert_eq!(a, Attempts::new());
        assert_eq!(a.retry_after(at(130)), Duration::ZERO);
    }

    #[test]
    fn a_reboot_never_shortens_the_wait() {
        // Seven failures were persisted; the clock restarts at boot.
        let a = Attempts::loaded(7, at(5));
        assert_eq!(a.retry_after(at(5)), Duration::from_secs(60));
        assert_eq!(a.retry_after(at(64)), Duration::from_secs(1));
        assert_eq!(Attempts::loaded(0, at(5)).retry_after(at(5)), Duration::ZERO);
        assert_eq!(Attempts::loaded(3, at(5)).retry_after(at(5)), Duration::ZERO);
    }
}
