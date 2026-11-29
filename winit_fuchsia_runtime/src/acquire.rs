// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B28 -- the buffer provider waits, briefly, for a buffer to come free.
//!
//! When every buffer is busy, softbuffer's Fuchsia backend used to fall back to
//! its own CPU vector at once: a full-frame zero-fill and a full raster that
//! the runtime then threw away (B16c §10). A swapchain acquire blocks instead,
//! and so does this, bounded by [`AcquirePolicy::wait`]. Std-only and generic,
//! so the waiting rule is tested without a Flatland session.
//!
//! Design: [documentation/b28_blocking_buffer_acquire.md](../../documentation/b28_blocking_buffer_acquire.md).

use std::sync::{Condvar, MutexGuard};
use std::time::{Duration, Instant};

/// Two frames at 60 Hz: long enough for the release fence of the frame on
/// screen to fire, short enough that a window that really is stuck delays its
/// application's other windows (one winit thread) by little.
pub const DEFAULT_WAIT_MS: u64 = 33;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcquirePolicy {
    /// The longest a render waits for a buffer. Zero restores B16c's
    /// behaviour exactly: refuse at once.
    pub wait: Duration,
}

impl Default for AcquirePolicy {
    fn default() -> Self {
        Self { wait: Duration::from_millis(DEFAULT_WAIT_MS) }
    }
}

impl AcquirePolicy {
    /// `CAMELLIA_ACQUIRE_WAIT_MS` from an app manifest's `program.environ`,
    /// or the default when unset or unparsable.
    pub fn from_env_value(value: Option<&str>) -> Self {
        match value.and_then(|v| v.trim().parse::<u64>().ok()) {
            Some(ms) => Self { wait: Duration::from_millis(ms) },
            None => Self::default(),
        }
    }
}

/// The process's policy, read once.
pub fn policy_from_env() -> AcquirePolicy {
    static POLICY: std::sync::OnceLock<AcquirePolicy> = std::sync::OnceLock::new();
    *POLICY.get_or_init(|| {
        let policy = AcquirePolicy::from_env_value(
            std::env::var("CAMELLIA_ACQUIRE_WAIT_MS").ok().as_deref(),
        );
        log::info!("B28: buffer acquire waits up to {} ms", policy.wait.as_millis());
        policy
    })
}

/// How a [`wait_until`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// `ready` held on entry; nothing was waited for.
    NotNeeded,
    /// `ready` became true within the bound.
    Ready(Duration),
    /// The bound passed with `ready` still false.
    TimedOut(Duration),
}

impl Waited {
    /// Time spent waiting, zero if none.
    pub fn elapsed(self) -> Duration {
        match self {
            Waited::NotNeeded => Duration::ZERO,
            Waited::Ready(d) | Waited::TimedOut(d) => d,
        }
    }
}

/// Wait on `cv` (paired with the mutex `guard` came from) until `ready` holds
/// or `timeout` passes, and hand the guard back. `ready` is re-evaluated under
/// the lock on every wake, so a spurious wake-up or a notification for some
/// other change is harmless.
pub fn wait_until<'a, T>(
    guard: MutexGuard<'a, T>,
    cv: &Condvar,
    timeout: Duration,
    ready: impl Fn(&T) -> bool,
) -> (MutexGuard<'a, T>, Waited) {
    if ready(&guard) {
        return (guard, Waited::NotNeeded);
    }
    if timeout.is_zero() {
        return (guard, Waited::TimedOut(Duration::ZERO));
    }
    let started = Instant::now();
    // A poisoned mutex means the other thread panicked, and on Fuchsia a panic
    // aborts the process (`-Cpanic=abort`), so this only matters in tests.
    let (guard, result) = match cv.wait_timeout_while(guard, timeout, |t| !ready(t)) {
        Ok(r) => r,
        Err(poisoned) => poisoned.into_inner(),
    };
    let elapsed = started.elapsed();
    if result.timed_out() && !ready(&guard) {
        (guard, Waited::TimedOut(elapsed))
    } else {
        (guard, Waited::Ready(elapsed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn ready_on_entry_does_not_wait() {
        let m = Mutex::new(1u32);
        let cv = Condvar::new();
        let (_guard, w) = wait_until(m.lock().unwrap(), &cv, Duration::from_secs(5), |v| *v == 1);
        assert_eq!(w, Waited::NotNeeded);
    }

    #[test]
    fn zero_timeout_refuses_at_once() {
        let m = Mutex::new(0u32);
        let cv = Condvar::new();
        let (_guard, w) = wait_until(m.lock().unwrap(), &cv, Duration::ZERO, |v| *v == 1);
        assert_eq!(w, Waited::TimedOut(Duration::ZERO));
    }

    #[test]
    fn times_out_when_nothing_happens() {
        let m = Mutex::new(0u32);
        let cv = Condvar::new();
        let (_guard, w) =
            wait_until(m.lock().unwrap(), &cv, Duration::from_millis(20), |v| *v == 1);
        assert!(matches!(w, Waited::TimedOut(d) if d >= Duration::from_millis(20)), "{w:?}");
    }

    /// The case the feature exists for: another thread frees a buffer and
    /// notifies, and the waiter proceeds well before its bound.
    #[test]
    fn wakes_when_another_thread_makes_it_ready() {
        let shared = Arc::new((Mutex::new(0u32), Condvar::new()));
        let other = shared.clone();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            *other.0.lock().unwrap() = 1;
            other.1.notify_all();
        });
        let (m, cv) = &*shared;
        let (guard, w) = wait_until(m.lock().unwrap(), cv, Duration::from_secs(10), |v| *v == 1);
        assert_eq!(*guard, 1);
        assert!(matches!(w, Waited::Ready(d) if d < Duration::from_secs(10)), "{w:?}");
        drop(guard);
        releaser.join().unwrap();
    }

    /// A notification for a change that does not make it ready keeps waiting.
    #[test]
    fn an_unrelated_notification_keeps_waiting() {
        let shared = Arc::new((Mutex::new(0u32), Condvar::new()));
        let other = shared.clone();
        let noisy = std::thread::spawn(move || {
            *other.0.lock().unwrap() = 2;
            other.1.notify_all();
        });
        let (m, cv) = &*shared;
        let (guard, w) = wait_until(m.lock().unwrap(), cv, Duration::from_millis(30), |v| *v == 1);
        drop(guard);
        assert!(matches!(w, Waited::TimedOut(_)), "{w:?}");
        noisy.join().unwrap();
    }

    #[test]
    fn policy_parses_the_env_value() {
        assert_eq!(AcquirePolicy::from_env_value(None), AcquirePolicy::default());
        assert_eq!(AcquirePolicy::from_env_value(Some("0")).wait, Duration::ZERO);
        assert_eq!(AcquirePolicy::from_env_value(Some(" 50 ")).wait, Duration::from_millis(50));
        assert_eq!(AcquirePolicy::from_env_value(Some("fast")), AcquirePolicy::default());
    }
}
