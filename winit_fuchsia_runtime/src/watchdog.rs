// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B23b — present-liveness watchdog for the client runtime.
//!
//! **This is a port of the window manager's `camellia_wm/src/render/watchdog.rs`
//! (B23a), not a re-derivation** — same state machine, same episode accounting,
//! same "detection only, never auto-recover" stance, same no-timer rule. It
//! keeps that file's name and structure on purpose, so the two stay diffable
//! and a fix to one is obviously portable to the other. Only
//! [`WatchdogInput`] and its armable predicate differ, because the two
//! pipelines are shaped differently (§ below).
//!
//! The invariant:
//!
//! > **something owed + a present credit in hand + nothing legitimately being
//! > waited on + no present for N frame periods** is always a bug.
//!
//! Detection only: the watchdog reports (WARN + Inspect counter) and never
//! forces a present, because auto-recovery masks the scheduling bug exactly the
//! way a manual resize masked B10.
//!
//! **No timers.** [`LivenessWatchdog::observe`] is called from `run_runtime`'s
//! message loop, so the machine advances only on events the loop was already
//! handling — the A10 "idle stays wake-free / 0 presents/s" property is
//! preserved. A wedge therefore reports on the first event *after* it, not
//! within the threshold; the threshold decides whether the episode counts, not
//! when it is noticed.
//!
//! # How the client's armable predicate differs from the WM's
//!
//! The WM has one dirty bit and one frame gate. The client's loop has two
//! distinct things that can be owed, and they want opposite treatment:
//!
//! * **A rendered frame waiting for a present** ([`WatchdogInput::frame_ready`],
//!   `pending_frame.is_some()`). With a credit in hand the loop should present
//!   it *this iteration*. Sustained, this is the B10 deadlock shape, and it is
//!   armable unconditionally — it is also what the `stall_injector` build
//!   reproduces.
//! * **Content owed a render** ([`WatchdogInput::dirty`] — B16a's
//!   `redraws_owed > 0`, or `surface_needs_present`). This is armable only when
//!   we have *not* already asked the application to paint
//!   ([`WatchdogInput::awaiting_render`]). Asking and waiting is not a stall
//!   however long the rasterizer takes; the watchdog measures scheduling, not
//!   raster speed. `awaiting_render` is the client's analogue of the WM's frame
//!   gate, and like the gate it is an exclusion, not a licence: it is cleared by
//!   the frame arriving **and** by the frame being dropped, so it cannot latch.
//! * **A pool with no free buffer** ([`WatchdogInput::pool_starved`]). Since
//!   B16c the loop declines to ask for a render it has nowhere to put, which is
//!   a legitimate block in exactly the way credit starvation is. Added after it
//!   produced a real false positive on FEMU — `owed=10, credits=2,
//!   frame_ready=false`: dirty, funded, and nothing the loop could legally do.
//!   **A watchdog that cries wolf is worse than none**, so every way the loop
//!   can be legitimately blocked has to be an *input* here, not a comment
//!   somewhere claiming it is fine.

/// One 60 Hz frame period, in nanoseconds.
pub const FRAME_NS: i64 = 16_666_667;

/// How many frame periods of "owed, funded, unblocked, undrawn" constitute a
/// violation (~166 ms). Far above any legitimate credit-starved wait under load
/// (credits return every frame) and far below human-visible wedging.
pub const VIOLATION_FRAMES: i64 = 10;

/// A snapshot of the client present pipeline, taken at a message-loop event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchdogInput {
    /// `pending_frame.is_some()` — a rendered frame is queued for presentation.
    pub frame_ready: bool,
    /// B16a's `redraws_owed > 0`, or `surface_needs_present` — content is owed
    /// a render.
    pub dirty: bool,
    /// A `RedrawRequested` has been injected and neither a frame nor a drop
    /// notice has come back. The client's frame gate.
    pub awaiting_render: bool,
    /// B16c: every buffer in the pool is reserved, so the loop is *refusing* to
    /// ask for a render — there would be nowhere to put it. Like credit
    /// starvation this is a legitimate block, not a dropped ball, and it needs
    /// saying out loud: the gate creates precisely the state this watchdog
    /// would otherwise read as a wedge.
    pub pool_starved: bool,
    /// B12b: the window manager has detached this window from the scene graph,
    /// so the loop is deliberately neither rendering nor presenting. Unlike
    /// `pool_starved` this blocks **both** arms: a parked window must not
    /// present at all -- zero presents per second is the task's acceptance --
    /// so there is no wedge for the watchdog to find here.
    ///
    /// Written as an input rather than as a comment for B16c SS9's reason: every
    /// way the loop can be legitimately blocked has to be something the
    /// watchdog can see, or it cries wolf.
    pub parked: bool,
    /// `FuchsiaCompositor::present_credits` — Scenic present credits in hand.
    pub credits: u32,
    /// Monotonic count of presents issued (`presents_total`).
    pub presents_total: u64,
    /// Monotonic clock, nanoseconds.
    pub now_ns: i64,
}

impl WatchdogInput {
    /// The armable condition: something owed that the loop is *able* to act on
    /// right now. If this holds and no present follows, the loop dropped it.
    fn is_armable(&self) -> bool {
        // Note where `pool_starved` sits: it blocks the *render* arm only. A
        // frame already rendered and funded must still go out however full the
        // pool is — presenting is what frees a buffer, so treating starvation
        // as innocent there would hide the one wedge that matters.
        !self.parked
            && self.credits > 0
            && (self.frame_ready || (self.dirty && !self.awaiting_render && !self.pool_starved))
    }

    /// Whether anything is still owed at all — used to end an episode that
    /// resolved without a present (defensive; see the `Violated` arm).
    fn owes_anything(&self) -> bool {
        self.frame_ready || self.dirty
    }
}

/// A reported liveness violation. Emitted **once per episode**, so the count of
/// these equals the number of distinct wedges, not the number of observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Violation {
    /// When the pipeline entered the armed state.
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
    /// Nothing owed, or something legitimately blocking (no credit, or a render
    /// we are waiting on). Not a violation candidate.
    Idle,
    /// Armable since `since_ns`, with `presents_at_arm` presents on the clock.
    Armed { since_ns: i64, presents_at_arm: u64 },
    /// The armed state outlived the threshold and was reported. Stays here
    /// (silent) until a present ends the episode.
    Violated { presents_at_arm: u64 },
}

/// The B23a/B23b state machine. O(1), allocation-free, and cheap enough to ship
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
    pub fn observe(&mut self, input: WatchdogInput) -> Option<Violation> {
        match self.state {
            State::Idle => {
                self.arm_if_armable(&input);
                None
            }
            State::Armed { since_ns, presents_at_arm } => {
                if input.presents_total != presents_at_arm || !input.is_armable() {
                    // The present landed, or what was owed cleared / became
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
                // clean resolution) ends it.
                if input.presents_total != presents_at_arm || !input.owes_anything() {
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

    /// Baseline healthy snapshot: nothing owed, credits in hand.
    fn idle(now_ns: i64, presents: u64) -> WatchdogInput {
        WatchdogInput {
            frame_ready: false,
            dirty: false,
            awaiting_render: false,
            pool_starved: false,
            parked: false,
            credits: 1,
            presents_total: presents,
            now_ns,
        }
    }

    /// A rendered frame queued with a credit available — the B10 deadlock shape.
    fn frame_waiting(now_ns: i64, presents: u64) -> WatchdogInput {
        WatchdogInput { frame_ready: true, ..idle(now_ns, presents) }
    }

    /// Content owed a render that we have not asked for — the B16 shape.
    fn unasked_dirty(now_ns: i64, presents: u64) -> WatchdogInput {
        WatchdogInput { dirty: true, ..idle(now_ns, presents) }
    }

    const WINDOW_NS: i64 = VIOLATION_FRAMES * FRAME_NS;

    #[test]
    fn trips_once_per_episode() {
        let mut w = LivenessWatchdog::new();
        assert_eq!(w.observe(frame_waiting(0, 7)), None, "arming is not itself a violation");
        assert!(w.is_armed());
        assert_eq!(
            w.observe(frame_waiting(WINDOW_NS, 7)),
            None,
            "exactly at the threshold is not late"
        );
        let v = w.observe(frame_waiting(WINDOW_NS + 1, 7)).expect("threshold crossed");
        assert_eq!(v.armed_at_ns, 0);
        assert_eq!(v.frames_late, VIOLATION_FRAMES as u64);
        assert_eq!(v.episode, 1);
        assert!(w.in_violation());
        for f in 1..100 {
            assert_eq!(w.observe(frame_waiting(WINDOW_NS + f * FRAME_NS, 7)), None);
        }
        assert_eq!(w.violations(), 1);
    }

    #[test]
    fn present_within_the_window_clears_without_violation() {
        let mut w = LivenessWatchdog::new();
        w.observe(frame_waiting(0, 7));
        assert_eq!(w.observe(idle(WINDOW_NS / 2, 8)), None);
        assert!(!w.is_armed());
        assert!(!w.in_violation());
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
        // The loop cannot legally present with no credit.
        let mut w = LivenessWatchdog::new();
        for f in 0..1000i64 {
            let input = WatchdogInput { credits: 0, ..frame_waiting(f * FRAME_NS, 3) };
            assert_eq!(w.observe(input), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn a_render_we_are_waiting_on_is_not_a_violation() {
        // The client's frame-gate exclusion: we asked the app to paint and it
        // has not answered. SwiftShader on FEMU is slow; that is not a
        // scheduling bug, and arming here would cry wolf on every big repaint.
        let mut w = LivenessWatchdog::new();
        for f in 0..1000i64 {
            let input = WatchdogInput { awaiting_render: true, ..unasked_dirty(f * 90_000_000, 3) };
            assert_eq!(w.observe(input), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn a_starved_pool_is_not_a_violation() {
        // B16c's gate: the loop is *refusing* to render because there is
        // nowhere to put the result. Legitimate, like credit starvation -- and
        // this fired for real on FEMU before the input existed.
        let mut w = LivenessWatchdog::new();
        for f in 0..1000i64 {
            let input = WatchdogInput { pool_starved: true, ..unasked_dirty(f * FRAME_NS, 3) };
            assert_eq!(w.observe(input), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn a_parked_window_is_never_a_violation_however_long_it_sits() {
        // B12b: the window manager has cut this window out of the scene graph,
        // so the loop is deliberately neither rendering nor presenting. Unlike
        // a starved pool this must silence the *queued frame* arm too -- a
        // parked window holding a rendered frame with a credit in hand is the
        // normal state, and presenting it is exactly what the task forbids.
        let mut w = LivenessWatchdog::new();
        for f in 0..1000i64 {
            let dirty = WatchdogInput { parked: true, ..unasked_dirty(f * FRAME_NS, 3) };
            assert_eq!(w.observe(dirty), None);
            let queued = WatchdogInput { parked: true, ..frame_waiting(f * FRAME_NS, 3) };
            assert_eq!(w.observe(queued), None);
            assert!(!w.is_armed());
        }
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn the_same_state_while_visible_does_trip() {
        // The pair that pins the predicate change: identical input, `parked`
        // false, and the wedge is reported.
        let mut w = LivenessWatchdog::new();
        let mut violation = None;
        for f in 0..1000i64 {
            if let Some(v) = w.observe(frame_waiting(f * FRAME_NS, 3)) {
                violation = Some(v);
                break;
            }
        }
        assert!(violation.is_some(), "a queued funded frame on a visible window is a wedge");
    }

    #[test]
    fn a_starved_pool_does_not_excuse_a_frame_that_is_ready_to_present() {
        // Presenting is what *frees* a buffer, so a full pool must never make a
        // queued, funded frame look innocent -- that is the B10 deadlock shape.
        let mut w = LivenessWatchdog::new();
        let stuck = |now_ns: i64| WatchdogInput {
            pool_starved: true,
            dirty: true,
            ..frame_waiting(now_ns, 3)
        };
        assert_eq!(w.observe(stuck(0)), None);
        assert!(w.is_armed());
        assert!(w.observe(stuck(WINDOW_NS + 1)).is_some());
    }

    #[test]
    fn a_queued_frame_arms_even_while_a_later_render_is_awaited() {
        // `awaiting_render` excuses *rendering*, never *presenting*: a frame
        // already rendered and funded must go out regardless.
        let mut w = LivenessWatchdog::new();
        let stuck = |now_ns: i64| WatchdogInput {
            awaiting_render: true,
            dirty: true,
            ..frame_waiting(now_ns, 3)
        };
        assert_eq!(w.observe(stuck(0)), None);
        assert!(w.is_armed());
        assert!(w.observe(stuck(WINDOW_NS + 1)).is_some());
    }

    #[test]
    fn the_gate_clearing_after_a_long_wait_starts_the_clock_fresh() {
        // Arming must date from the moment the loop became able to act, not
        // from when the state first became dirty.
        let mut w = LivenessWatchdog::new();
        for f in 0..10i64 {
            w.observe(WatchdogInput { awaiting_render: true, ..unasked_dirty(f * 90_000_000, 3) });
        }
        // The render is dropped at t = 900 ms, so we are free to ask again.
        assert_eq!(w.observe(unasked_dirty(900_000_000, 3)), None);
        assert!(w.is_armed());
        assert_eq!(w.observe(unasked_dirty(900_000_000 + WINDOW_NS / 2, 3)), None);
        assert_eq!(w.violations(), 0);
    }

    #[test]
    fn episode_accounting_counts_wedges_not_polls() {
        let mut w = LivenessWatchdog::new();
        let mut t = 0i64;
        for episode in 1..=2u64 {
            w.observe(frame_waiting(t, episode - 1));
            let v =
                w.observe(frame_waiting(t + WINDOW_NS + 1, episode - 1)).expect("wedge reported");
            assert_eq!(v.episode, episode);
            t += WINDOW_NS + 2;
            assert_eq!(w.observe(idle(t, episode)), None);
            assert!(!w.in_violation());
            t += 1;
        }
        assert_eq!(w.violations(), 2);
    }

    #[test]
    fn violation_episode_ends_when_the_owed_work_clears_without_a_present() {
        let mut w = LivenessWatchdog::new();
        w.observe(frame_waiting(0, 1));
        assert!(w.observe(frame_waiting(WINDOW_NS + 1, 1)).is_some());
        assert_eq!(w.observe(idle(WINDOW_NS + 2, 1)), None);
        assert!(!w.in_violation());
    }

    /// Deterministic xorshift64* — same shape as the B1/B4/A10/B23a sweeps,
    /// rather than pulling a `rand` dependency into a unit test.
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
        let mut rng = Rng(0xB23B_5EED_1234_5678);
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
                frame_ready: rng.below(3) == 0,
                dirty: rng.below(3) != 0,
                awaiting_render: rng.below(3) == 0,
                pool_starved: rng.below(3) == 0,
                parked: rng.below(5) == 0,
                credits: rng.below(3) as u32,
                presents_total: presents,
                now_ns,
            };
            let was_armed = w.is_armed();
            let before = w.violations();
            let out = w.observe(input);

            if let Some(v) = out {
                assert!(was_armed, "a violation fired from a non-Armed state");
                assert!(input.credits > 0, "a violation implies the loop could have presented");
                assert!(
                    input.frame_ready
                        || (input.dirty && !input.awaiting_render && !input.pool_starved),
                    "a violation implies something actionable was owed"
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
