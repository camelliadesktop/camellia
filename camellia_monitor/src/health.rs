// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! When to try a failed source again (M1 §10.7), for the System Monitor's
//! sampler and the panel's monitor applet: a source that fails before it
//! ever answered is not routed in this build, and is given up; one that
//! fails after answering is tried again after 2 s, doubling, at most a
//! minute, and a success starts over.

/// A source's record: whether it ever answered, and when to try again
/// after a failure. Pure, so the policy is tested.
#[derive(Debug, Default)]
pub struct Health {
    worked: bool,
    gone: bool,
    failures: u32,
    retry_at_ns: i64,
}

/// What a failure means.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// It never answered: the build does not route it. Say so, for good.
    Gone,
    /// It answered before: try again in this many seconds.
    Retry(u64),
}

impl Health {
    pub fn ready(&self, now_ns: i64) -> bool {
        !self.gone && now_ns >= self.retry_at_ns
    }

    pub fn ok(&mut self) {
        self.worked = true;
        self.failures = 0;
        self.retry_at_ns = 0;
    }

    /// A failure. `route_check` is false for one that says nothing about
    /// the route (a timeout): never taken as the source missing.
    pub fn failed(&mut self, now_ns: i64, route_check: bool) -> Failure {
        if !self.worked && route_check {
            self.gone = true;
            return Failure::Gone;
        }
        let after_s = (2u64 << self.failures.min(5)).min(60);
        self.failures = self.failures.saturating_add(1);
        self.retry_at_ns = now_ns.saturating_add(after_s as i64 * 1_000_000_000);
        Failure::Retry(after_s)
    }
}

impl Health {
    /// Whether it has answered since it was made.
    pub fn worked(&self) -> bool {
        self.worked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_that_never_answered_is_gone_one_that_did_is_retried() {
        let mut h = Health::default();
        assert!(h.ready(0));
        assert_eq!(h.failed(0, false), Failure::Retry(2), "a timeout is never the route");
        assert!(!h.ready(1_000_000_000) && h.ready(2_000_000_000));
        assert_eq!(h.failed(0, true), Failure::Gone);
        assert!(!h.ready(i64::MAX), "gone for good");

        let mut h = Health::default();
        h.ok();
        let delays: Vec<_> = (0..8).map(|_| h.failed(0, true)).collect();
        let s = |n| Failure::Retry(n);
        assert_eq!(delays, [s(2), s(4), s(8), s(16), s(32), s(60), s(60), s(60)]);
        h.ok();
        assert!(h.ready(0));
        assert_eq!(h.failed(0, true), Failure::Retry(2), "a success starts over");
    }
}
