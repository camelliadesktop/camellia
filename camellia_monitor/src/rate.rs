// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Rates of monotonic counters: frames presented, bytes sent, disk
//! operations, nanoseconds of CPU.
//!
//! A counter that goes backwards has restarted (its component did, or a
//! child job ended and its time left a sum, §4.2): that interval has no
//! rate, never a negative one. A counter seen for the first time has no
//! baseline and no rate either.

use std::collections::HashMap;
use std::hash::Hash;

/// The rate per second from `prev` to `cur` over `dt_ns`, or `None` if the
/// counter went backwards or no time passed.
pub fn per_second(prev: u64, cur: u64, dt_ns: i64) -> Option<f64> {
    if dt_ns <= 0 || cur < prev {
        return None;
    }
    Some((cur - prev) as f64 * 1e9 / dt_ns as f64)
}

/// Many counters read together, by key. The maps are kept and cleared, not
/// rebuilt, so a warm tracker allocates only for keys it has not seen.
#[derive(Debug)]
pub struct Rates<K> {
    last: HashMap<K, u64>,
    next: HashMap<K, u64>,
    rates: HashMap<K, f64>,
    at_ns: Option<i64>,
}

impl<K> Default for Rates<K> {
    fn default() -> Self {
        Self { last: HashMap::new(), next: HashMap::new(), rates: HashMap::new(), at_ns: None }
    }
}

impl<K: Eq + Hash + Clone> Rates<K> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every counter's value at `at_ns`. A key not read this time is
    /// forgotten (its component went), so it starts afresh if it returns.
    pub fn update(&mut self, at_ns: i64, readings: impl IntoIterator<Item = (K, u64)>) {
        let dt_ns = self.at_ns.map(|prev| at_ns - prev);
        self.next.clear();
        self.rates.clear();
        for (key, value) in readings {
            if let (Some(dt_ns), Some(&prev)) = (dt_ns, self.last.get(&key))
                && let Some(rate) = per_second(prev, value, dt_ns)
            {
                self.rates.insert(key.clone(), rate);
            }
            self.next.insert(key, value);
        }
        std::mem::swap(&mut self.last, &mut self.next);
        self.at_ns = Some(at_ns);
    }

    /// The last interval's rate for `key`; 0 when it had none.
    pub fn rate(&self, key: &K) -> f64 {
        self.rates.get(key).copied().unwrap_or(0.0)
    }

    /// Whether `key` had a rate in the last interval.
    pub fn has_rate(&self, key: &K) -> bool {
        self.rates.contains_key(key)
    }

    /// The sum of the last interval's rates.
    pub fn total(&self) -> f64 {
        self.rates.values().sum()
    }

    /// Forget everything, as after a pause in sampling: the first interval
    /// after it would otherwise span the pause.
    pub fn reset(&mut self) {
        self.last.clear();
        self.next.clear();
        self.rates.clear();
        self.at_ns = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1_000_000_000;

    #[test]
    fn a_rate_is_per_second_and_never_negative() {
        assert_eq!(per_second(10, 30, 2 * S), Some(10.0));
        assert_eq!(per_second(10, 10, S), Some(0.0));
        assert_eq!(per_second(30, 10, S), None);
        assert_eq!(per_second(10, 30, 0), None);
        assert_eq!(per_second(10, 30, -S), None);
        assert_eq!(per_second(0, 500, S / 2), Some(1000.0));
    }

    #[test]
    fn keyed_counters_need_a_baseline_and_forget_the_departed() {
        let mut rates = Rates::new();
        rates.update(0, [("a", 100), ("b", 0)]);
        assert!(!rates.has_rate(&"a"));
        assert_eq!(rates.rate(&"a"), 0.0);

        rates.update(2 * S, [("a", 120), ("b", 6), ("c", 50)]);
        assert_eq!(rates.rate(&"a"), 10.0);
        assert_eq!(rates.rate(&"b"), 3.0);
        assert!(!rates.has_rate(&"c"), "first seen: no baseline");
        assert_eq!(rates.total(), 13.0);

        // "a" restarted; "b" went away; "c" has its baseline now.
        rates.update(3 * S, [("a", 5), ("c", 60)]);
        assert!(!rates.has_rate(&"a"));
        assert_eq!(rates.rate(&"c"), 10.0);
        assert!(!rates.has_rate(&"b"));

        // "b" returns: it starts afresh, not from 6.
        rates.update(4 * S, [("a", 7), ("b", 100), ("c", 60)]);
        assert_eq!(rates.rate(&"a"), 2.0);
        assert!(!rates.has_rate(&"b"));
        assert_eq!(rates.rate(&"c"), 0.0);
        assert!(rates.has_rate(&"c"));

        rates.reset();
        rates.update(10 * S, [("a", 1000)]);
        assert!(!rates.has_rate(&"a"), "a reset forgets the baseline");
    }
}
