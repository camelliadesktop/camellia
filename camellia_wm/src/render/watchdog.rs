// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B23a — present-liveness watchdog (the pure, Fuchsia-agnostic core).
//!
//! Makes the B10/B16 bug class — *"the pipeline went idle with dirty state
//! undrawn"* — mechanically self-reporting instead of eyeballed on FEMU. The
//! invariant this module watches is:
//!
//! > **dirty state pending + a present credit in hand + the B4 frame gate open
//! > + no present for N frame periods** is always a bug.
//!
//! Detection only: the watchdog reports (WARN + Inspect counter) and never
//! forces a present — auto-recovery would mask the scheduling bug exactly the
//! way manual resizes masked B10. Full design:
//! [documentation/b23a_wm_liveness_watchdog.md](../../../documentation/b23a_wm_liveness_watchdog.md).
//!
//! **No timers.** [`LivenessWatchdog::observe`] is called from `wm.rs`'s
//! message-loop funnel, so the machine advances only on events the loop was
//! already handling — the A10 "idle stays wake-free / 0 presents/s" property is
//! preserved. A violation can only *become observable to a user* when some
//! later event (input, credit, layout) enters the loop, and every such event
//! observes, so a wedged session reports on the first subsequent interaction.

/// One 60 Hz frame period, in nanoseconds. The watchdog measures its patience
/// in these rather than in wall-clock milliseconds so the constant reads the
/// same way B4's pacing does.
pub const FRAME_NS: i64 = 16_666_667;

/// How many frame periods of "dirty, funded, ungated, undrawn" constitute a
/// violation (~166 ms). Far above any legitimate credit-starved wait under load
/// (credits return every frame) and far below human-visible wedging.
pub const VIOLATION_FRAMES: i64 = 10;

/// A snapshot of the present pipeline, taken at a message-loop event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchdogInput {
    /// `PresentScheduler::needs_present()` — a present is owed.
    pub needs_present: bool,
    /// `PresentScheduler::credits()` — Scenic present credits in hand.
    pub credits: u32,
    /// `PresentScheduler::presented_this_frame()` — the B4 frame gate is
    /// **closed** (a present is already in flight against the current target
    /// vsync). See [`LivenessWatchdog`] for why this is load-bearing.
    pub presented_this_frame: bool,
    /// `PresentScheduler::presents()` — monotonic count of presents issued.
    pub presents_total: u64,
    /// Monotonic clock, nanoseconds.
    pub now_ns: i64,
}

impl WatchdogInput {
    /// The armable condition: dirty state that the scheduler is *able* to send
    /// right now. If this holds and no present follows, something in the loop
    /// dropped the ball.
    fn is_armable(&self) -> bool {
        self.needs_present && self.credits > 0 && !self.presented_this_frame
    }
}

/// A reported liveness violation. Emitted **once per episode**, so the count of
/// these equals the number of distinct wedges, not the number of observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Violation {
    /// When the pipeline entered the armed (dirty + funded + ungated) state.
    pub armed_at_ns: i64,
    /// How long it has been stuck there.
    pub stalled_ns: i64,
    /// `stalled_ns` expressed in whole frame periods (what the WARN log shows).
    pub frames_late: u64,
    /// 1-based episode number — matches `liveness_violations_total` after this
    /// violation is accounted.
    pub episode: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Nothing owed, or something legitimately blocking (no credit / gate
    /// closed). Not a violation candidate.
    Idle,
    /// Dirty + funded + ungated since `since_ns`, with `presents_at_arm`
    /// presents on the clock. A present should follow immediately.
    Armed { since_ns: i64, presents_at_arm: u64 },
    /// The armed state outlived the threshold and was reported. Stays here
    /// (silent) until a present ends the episode.
    Violated { presents_at_arm: u64 },
}

/// The B23a state machine. O(1), allocation-free, and cheap enough to ship
/// enabled in every build.
#[derive(Clone, Debug)]
pub struct LivenessWatchdog {
    state: State,
    /// Patience, in nanoseconds. Constant in production; overridden by tests.
    threshold_ns: i64,
    violations: u64,
}

impl Default for LivenessWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl LivenessWatchdog {
    pub fn new() -> Self {
        Self::with_threshold_ns(VIOLATION_FRAMES * FRAME_NS)
    }

    /// Construct with a custom patience (tests; keeps the frame math honest by
    /// still reporting `frames_late` in [`FRAME_NS`] units).
    pub fn with_threshold_ns(threshold_ns: i64) -> Self {
        Self { state: State::Idle, threshold_ns, violations: 0 }
    }

    /// Number of violation **episodes** reported so far.
    pub fn violations(&self) -> u64 {
        self.violations
    }

    /// Whether the pipeline is currently inside a reported violation episode
    /// (mirrored to Inspect as `liveness_in_violation`).
    pub fn in_violation(&self) -> bool {
        matches!(self.state, State::Violated { .. })
    }

    /// Whether a violation candidate is currently being timed.
    pub fn is_armed(&self) -> bool {
        matches!(self.state, State::Armed { .. })
    }

    /// Advance the machine with a pipeline snapshot. Returns `Some` exactly
    /// once per episode, on the observation that crosses the threshold.
    ///
    /// **The frame-gate exclusion is load-bearing** (B4 close-out §7.6): after
    /// the frame-gate fix, "dirty + credits banked + `presented_this_frame`" is
    /// the scheduler *correctly pacing* — it holds until the next
    /// `OnNextFrameBegin`, and on FEMU that signal arrives at ~90 ms median for
    /// full-screen scenes (B4 §7.7), which would eat half the violation window
    /// and false-trip under any saturated drag. Gated state is innocent; the
    /// watchdog arms only once the gate reopens and a present *should* follow.
    pub fn observe(&mut self, input: WatchdogInput) -> Option<Violation> {
        match self.state {
            State::Idle => {
                self.arm_if_armable(&input);
                None
            }
            State::Armed { since_ns, presents_at_arm } => {
                if input.presents_total != presents_at_arm || !input.is_armable() {
                    // The present landed, or the dirty state cleared / became
                    // legitimately blocked. Episode never happened.
                    self.state = State::Idle;
                    self.arm_if_armable(&input);
                    return None;
                }
                let stalled_ns = input.now_ns.saturating_sub(since_ns);
                if stalled_ns <= self.threshold_ns {
                    return None;
                }
                self.violations += 1;
                self.state = State::Violated { presents_at_arm };
                Some(Violation {
                    armed_at_ns: since_ns,
                    stalled_ns,
                    frames_late: (stalled_ns / FRAME_NS).max(0) as u64,
                    episode: self.violations,
                })
            }
            State::Violated { presents_at_arm } => {
                // One report per episode: stay silent until a present (or a
                // clean dirty-state clear) ends it.
                if input.presents_total != presents_at_arm || !input.needs_present {
                    self.state = State::Idle;
                    self.arm_if_armable(&input);
                }
                None
            }
        }
    }

    fn arm_if_armable(&mut self, input: &WatchdogInput) {
        if input.is_armable() {
            self.state =
                State::Armed { since_ns: input.now_ns, presents_at_arm: input.presents_total };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Baseline healthy snapshot: nothing owed, credits in hand, gate open.
    fn idle(now_ns: i64, presents: u64) -> WatchdogInput {
        WatchdogInput {
            needs_present: false,
            credits: 1,
            presented_this_frame: false,
            presents_total: presents,
            now_ns,
        }
    }

    /// The armable snapshot: dirty, funded, ungated.
    fn armable(now_ns: i64, presents: u64) -> WatchdogInput {
        WatchdogInput { needs_present: true, ..idle(now_ns, presents) }
    }

    const WINDOW_NS: i64 = VIOLATION_FRAMES * FRAME_NS;

    #[test]
    fn trips_once_per_episode() {
        let mut w = LivenessWatchdog::new();
        assert_eq!(w.observe(armable(0, 7)), None, "arming is not itself a violation");
        assert!(w.is_armed());
        assert_eq!(w.observe(armable(WINDOW_NS, 7)), None, "exactly at the threshold is not late");
        let v = w.observe(armable(WINDOW_NS + 1, 7)).expect("threshold crossed");
        assert_eq!(v.armed_at_ns, 0);
        assert_eq!(v.frames_late, VIOLATION_FRAMES as u64);
        assert_eq!(v.episode, 1);
        assert!(w.in_violation());
        // Further observations inside the same episode are silent.
        for f in 1..100 {
            assert_eq!(w.observe(armable(WINDOW_NS + f * FRAME_NS, 7)), None);
        }
        assert_eq!(w.violations(), 1);
    }

    #[test]
    fn present_within_the_window_clears_without_violation() {
        let mut w = LivenessWatchdog::new();
        w.observe(armable(0, 7));
        // The present landed: presents_total advanced and the scheduler is clean.
        assert_eq!(w.observe(idle(WINDOW_NS / 2, 8)), None);
        assert!(!w.is_armed());
        assert!(!w.in_violation());
        // Even long after, nothing fires.
        assert_eq!(w.observe(idle(10 * WINDOW_NS, 8)), None);
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn healthy_idle_never_trips() {
        // The A10 steady state: 0 presents/s, nothing owed, forever.
        let mut w = LivenessWatchdog::new();
        for s in 0..600i64 {
            assert_eq!(w.observe(idle(s * 1_000_000_000, 42)), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn credit_starved_wait_is_not_a_violation() {
        // Dirty with no credit is B4's *stall* counter's job, not the
        // watchdog's: the scheduler cannot legally present.
        let mut w = LivenessWatchdog::new();
        for f in 0..1000i64 {
            let input = WatchdogInput { credits: 0, ..armable(f * FRAME_NS, 3) };
            assert_eq!(w.observe(input), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn frame_gated_wait_is_not_a_violation() {
        // B4 close-out §7.6 pacing, at the FEMU cadence that motivated the
        // exclusion: ~90 ms between frame signals during a saturated drag —
        // more than five frame periods of legitimately gated dirty state.
        let mut w = LivenessWatchdog::new();
        for f in 0..1000i64 {
            let input = WatchdogInput { presented_this_frame: true, ..armable(f * 90_000_000, 3) };
            assert_eq!(w.observe(input), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn gate_reopening_after_a_long_gated_wait_starts_the_clock_fresh() {
        // The regression this guards: arming must date from the gate opening,
        // not from when the state first became dirty.
        let mut w = LivenessWatchdog::new();
        for f in 0..10i64 {
            w.observe(WatchdogInput { presented_this_frame: true, ..armable(f * 90_000_000, 3) });
        }
        // OnNextFrameBegin reopens the gate at t = 900 ms.
        assert_eq!(w.observe(armable(900_000_000, 3)), None);
        assert!(w.is_armed());
        // Half a window later there is still no violation.
        assert_eq!(w.observe(armable(900_000_000 + WINDOW_NS / 2, 3)), None);
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn episode_accounting_counts_wedges_not_polls() {
        let mut w = LivenessWatchdog::new();
        let mut t = 0i64;
        for episode in 1..=2u64 {
            w.observe(armable(t, episode - 1));
            let v = w.observe(armable(t + WINDOW_NS + 1, episode - 1)).expect("wedge reported");
            assert_eq!(v.episode, episode);
            // The wedge finally resolves with a present.
            t += WINDOW_NS + 2;
            assert_eq!(w.observe(idle(t, episode)), None);
            assert!(!w.in_violation());
            t += 1;
        }
        assert_eq!(w.violations(), 2);
    }

    #[test]
    fn violation_episode_ends_when_dirty_state_clears_without_a_present() {
        // Defensive: the scheduler clears `needs_present` only via a present,
        // but the watchdog must not latch forever if it ever sees otherwise.
        let mut w = LivenessWatchdog::new();
        w.observe(armable(0, 1));
        assert!(w.observe(armable(WINDOW_NS + 1, 1)).is_some());
        assert_eq!(w.observe(idle(WINDOW_NS + 2, 1)), None);
        assert!(!w.in_violation());
    }

    /// Deterministic xorshift64* — same shape as the B1/B4/A10 sweeps, rather
    /// than pulling a `rand` dependency into a unit test.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    #[test]
    fn randomized_sweep_holds_watchdog_invariants() {
        let mut rng = Rng(0xB23A_5EED_1234_5678);
        let mut w = LivenessWatchdog::new();
        let mut now_ns = 0i64;
        let mut presents: u64 = 0;
        let mut violations = 0u64;

        for _ in 0..200_000 {
            now_ns += rng.below(40_000_000) as i64;
            if rng.below(4) == 0 {
                presents += 1;
            }
            let input = WatchdogInput {
                needs_present: rng.below(3) != 0,
                credits: rng.below(3) as u32,
                presented_this_frame: rng.below(4) == 0,
                presents_total: presents,
                now_ns,
            };
            let was_armed = w.is_armed();
            let before = w.violations();
            let out = w.observe(input);

            if let Some(v) = out {
                assert!(was_armed, "a violation fired from a non-Armed state");
                // `Armed` is abandoned the moment the predicate stops holding,
                // so a report implies it held continuously from `armed_at_ns`.
                assert!(
                    input.needs_present && input.credits > 0 && !input.presented_this_frame,
                    "in_violation must imply dirty + funded + ungated"
                );
                assert!(v.armed_at_ns <= now_ns);
                assert!(v.stalled_ns > VIOLATION_FRAMES * FRAME_NS);
                assert_eq!(v.frames_late, (v.stalled_ns / FRAME_NS) as u64);
                violations += 1;
                assert_eq!(v.episode, violations);
            }
            assert_eq!(w.violations(), before + out.is_some() as u64, "counter is monotonic");
            assert_eq!(w.violations(), violations);
            assert!(!w.in_violation() || violations > 0, "in_violation without a reported episode");
            assert!(!(w.is_armed() && w.in_violation()), "armed and violated are exclusive");
        }
        assert!(violations > 0, "sweep never tripped the watchdog; the trip path went untested");
    }
}
