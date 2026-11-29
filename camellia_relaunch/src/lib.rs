// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! When to relaunch something that died: capped exponential backoff with a
//! healthy-uptime reset (E1 §7.5), and, for a caller that wants one, a
//! limit after which it gives up (F0: an applet that cannot stay up).
//!
//! Pure: the caller supplies the uptime and applies the delay, so a whole
//! crash storm is testable without a clock.

/// One relaunchable thing's policy. Cheap to clone; one per thing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelaunchPolicy {
    base_ms: u64,
    cap_ms: u64,
    healthy_ms: u64,
    /// Consecutive failures without a healthy run in between.
    failures: u32,
    /// Give up once `failures` reaches this; `None` never gives up.
    limit: Option<u32>,
}

impl Default for RelaunchPolicy {
    /// 1 s doubling to 30 s; 60 s up counts as healthy; never gives up.
    fn default() -> Self {
        Self::new(1_000, 30_000, 60_000)
    }
}

impl RelaunchPolicy {
    pub fn new(base_ms: u64, cap_ms: u64, healthy_ms: u64) -> Self {
        Self { base_ms, cap_ms, healthy_ms, failures: 0, limit: None }
    }

    /// Give up after `failures` consecutive quick failures.
    pub fn giving_up_after(mut self, failures: u32) -> Self {
        self.limit = Some(failures);
        self
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// Whether the limit has been reached: nothing more will be relaunched
    /// until [`reset`](Self::reset).
    pub fn gave_up(&self) -> bool {
        self.limit.is_some_and(|limit| self.failures >= limit)
    }

    /// Record that the thing exited after `uptime_ms`, and return how long
    /// to wait before relaunching it -- or `None` to give up. A run of
    /// `healthy_ms` or more starts again from the base delay, so an
    /// occasional crash days apart is never punished with a long gap.
    pub fn on_exit(&mut self, uptime_ms: u64) -> Option<u64> {
        if uptime_ms >= self.healthy_ms {
            self.failures = 0;
        }
        let delay = self.base_ms.saturating_mul(1u64 << self.failures.min(16)).min(self.cap_ms);
        self.failures = self.failures.saturating_add(1);
        if self.gave_up() { None } else { Some(delay) }
    }

    /// Start again from nothing: someone asked for it afresh.
    pub fn reset(&mut self) {
        self.failures = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storm(p: &mut RelaunchPolicy, n: usize) -> Vec<Option<u64>> {
        (0..n).map(|_| p.on_exit(0)).collect()
    }

    #[test]
    fn a_crash_storm_backs_off_and_caps() {
        let mut p = RelaunchPolicy::new(1_000, 30_000, 60_000);
        let delays: Vec<u64> = storm(&mut p, 8).into_iter().map(Option::unwrap).collect();
        assert_eq!(delays, vec![1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000, 30_000]);
    }

    #[test]
    fn healthy_uptime_resets_the_backoff() {
        let mut p = RelaunchPolicy::new(1_000, 30_000, 60_000);
        storm(&mut p, 5);
        assert_eq!(p.on_exit(60_000), Some(1_000), "a healthy run starts over");
        assert_eq!(p.failures(), 1);
    }

    #[test]
    fn backoff_never_overflows() {
        let mut p = RelaunchPolicy::new(1_000, 30_000, 60_000);
        for _ in 0..200 {
            assert!(p.on_exit(0).unwrap() <= 30_000);
        }
    }

    #[test]
    fn without_a_limit_it_never_gives_up() {
        let mut p = RelaunchPolicy::default();
        assert!(storm(&mut p, 1_000).iter().all(Option::is_some));
        assert!(!p.gave_up());
    }

    #[test]
    fn a_limit_gives_up_after_that_many_quick_failures() {
        let mut p = RelaunchPolicy::default().giving_up_after(5);
        assert_eq!(
            storm(&mut p, 6),
            vec![Some(1_000), Some(2_000), Some(4_000), Some(8_000), None, None]
        );
        assert!(p.gave_up());
    }

    #[test]
    fn a_healthy_run_or_a_reset_starts_the_limit_over() {
        let mut p = RelaunchPolicy::default().giving_up_after(5);
        storm(&mut p, 4);
        assert_eq!(p.on_exit(60_000), Some(1_000), "healthy: the fifth exit is the first");
        storm(&mut p, 4);
        assert!(p.gave_up());
        p.reset();
        assert!(!p.gave_up());
        assert_eq!(p.on_exit(0), Some(1_000));
    }
}
