// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B4 — unified present scheduler & coalescing.
//!
//! Every redraw/layout/pointer path funnels a present request through one
//! [`PresentScheduler`], which:
//!
//! - **never presents without a credit** (presenting without one makes Scenic
//!   close the session), replacing the inline credit logic in `wm.rs`;
//! - **coalesces** a burst of requests (e.g. a pointer-drag's per-move relayout
//!   storm) to **≤1 present per frame** — extra requests collapse into the one
//!   pending present, whether they are blocked by having no credit or by the
//!   *frame gate* (a present already issued against the current target vsync;
//!   see [`PresentScheduler::presented_this_frame`]);
//! - **vsync-paces** the present: `requested_presentation_time` is latched to
//!   the predicted next vsync from
//!   `OnNextFrameBegin.values.future_presentation_infos[].presentation_time`
//!   (the CVDisplayLink pattern the client path adopted in ROADMAP B10),
//!   instead of the old hard-coded `0` ("now");
//! - **instruments** present-credit **stalls** (a request that found no credit
//!   *and* nothing already pending, so its latency was genuinely extended by
//!   credit starvation) and total presents, for the ROADMAP B4 acceptance
//!   ("stalls ≈ 0 under normal use") and the B7 Inspect slice.
//!
//! This is pure state: `wm.rs` owns the Flatland proxy and calls
//! [`PresentScheduler::request`] / [`on_credits`](PresentScheduler::on_credits)
//! / [`on_presented`](PresentScheduler::on_presented), performing the actual
//! `Flatland.Present()` when the scheduler says [`Decision::PresentNow`].

/// What the caller should do after a scheduler event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Call `Flatland.Present()` now with this `requested_presentation_time`
    /// (nanoseconds, monotonic). The caller must then call
    /// [`PresentScheduler::on_presented`].
    PresentNow { requested_presentation_time: i64 },
    /// Nothing to do now — either no present is owed, or one is owed but no
    /// credit is available yet (it will fire on the next `on_credits`).
    Defer,
}

#[derive(Debug, Clone)]
pub struct PresentScheduler {
    credits: u32,
    needs_present: bool,
    /// Present time chosen for the currently-pending present, latched from the
    /// most recent vsync prediction. `0` means "now" (the pre-vsync fallback).
    pending_present_time: i64,
    /// Whether a present has already been issued against the currently-latched
    /// [`Self::pending_present_time`]. Cleared by every `on_credits` (a new
    /// `OnNextFrameBegin` = a new target vsync), set by every present.
    ///
    /// This is the **frame gate** (B4 close-out §7.6). Credits alone are not
    /// sufficient pacing: Scenic hands them out in batches (measured: 5 at a
    /// time), and without this flag a burst of dirty events spends the whole
    /// batch back-to-back within a few ms — every one of those presents
    /// carrying the *same* `pending_present_time`, so Scenic composites only
    /// the last and the rest are rasterized, copied, and thrown away.
    presented_this_frame: bool,
    stalls: u64,
    presents: u64,
    requests: u64,
    /// Requests that coalesced because a present had already been issued for
    /// this frame — the work the frame gate saves. Not stalls (see §3.1).
    frame_gated: u64,
    /// B23a test hook: when set, the next decision that *would* have been a
    /// `PresentNow` silently returns `Defer` instead, leaving the scheduler
    /// dirty, funded, and ungated — i.e. it simulates the message loop dropping
    /// a present, which is exactly the B10/B16 bug class the liveness watchdog
    /// exists to catch. Settable only via
    /// [`inject_dropped_present`](Self::inject_dropped_present), which is
    /// compiled in for unit tests and for the `stall_injector` GN feature; in a
    /// normal build the flag is permanently `false`.
    swallow_next_present: bool,
}

impl Default for PresentScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl PresentScheduler {
    /// Starts with **zero** credits: Scenic's implicit first credit is spent by
    /// the inaugural `Present()` in `create_wm`, and this scheduler drives every
    /// present after that off `OnNextFrameBegin`. Mirrors the `wm.rs` comment.
    pub fn new() -> Self {
        Self {
            credits: 0,
            needs_present: false,
            pending_present_time: 0,
            presented_this_frame: false,
            stalls: 0,
            presents: 0,
            requests: 0,
            frame_gated: 0,
            swallow_next_present: false,
        }
    }

    pub fn credits(&self) -> u32 {
        self.credits
    }
    pub fn needs_present(&self) -> bool {
        self.needs_present
    }
    pub fn stalls(&self) -> u64 {
        self.stalls
    }
    pub fn presents(&self) -> u64 {
        self.presents
    }
    pub fn requests(&self) -> u64 {
        self.requests
    }
    pub fn frame_gated(&self) -> u64 {
        self.frame_gated
    }
    /// Whether the **frame gate** is closed — a present has already been issued
    /// against the currently-latched target vsync, so dirty state waiting here
    /// is being paced, not dropped (B23a's key exclusion).
    pub fn presented_this_frame(&self) -> bool {
        self.presented_this_frame
    }

    /// B23a test hook: make the next would-be present silently disappear,
    /// simulating a message loop that lost a present while dirty state was
    /// pending and fundable. Used by the watchdog's on-device acceptance
    /// (`--args=camellia_wm_stall_injector=true`) and by unit tests. Never
    /// reachable in a normal build.
    #[cfg(any(test, feature = "stall_injector"))]
    pub fn inject_dropped_present(&mut self) {
        self.swallow_next_present = true;
    }

    /// Request a present (a redraw/layout/pointer path produced new content).
    /// Returns [`Decision::PresentNow`] iff a credit is available now;
    /// otherwise marks the present pending (coalescing).
    ///
    /// **Stall semantics (B4 close-out §3.1).** A *stall* is counted only when
    /// this request finds zero credits **and** no present is already pending —
    /// i.e. content became dirty with nothing in flight to carry it, so the
    /// frame's latency was genuinely extended by credit starvation. A request
    /// that merely folds into an already-pending present is **not** a stall:
    /// that is coalescing working as designed, and counting it made the metric
    /// scale with input rate rather than with pipeline health.
    pub fn request(&mut self) -> Decision {
        self.requests += 1;
        let already_pending = self.needs_present;
        self.needs_present = true;
        if self.presented_this_frame {
            // Frame gate: content for this vsync is already in flight. Fold
            // into it; the next `OnNextFrameBegin` carries the newer state.
            self.frame_gated += 1;
            Decision::Defer
        } else if self.credits > 0 {
            self.begin_present()
        } else {
            if !already_pending {
                self.stalls += 1;
            }
            Decision::Defer
        }
    }

    /// Apply credits from an `OnNextFrameBegin`, latching the vsync-paced
    /// present time from the event's predicted presentation times. Fires the
    /// pending present if one is owed.
    ///
    /// `future_presentation_times` are the monotonic-ns
    /// `presentation_time`s from `values.future_presentation_infos`; `now_ns`
    /// is the current monotonic time (used to skip already-passed predictions
    /// and as the empty-list fallback).
    pub fn on_credits(
        &mut self,
        additional: u32,
        future_presentation_times: &[i64],
        now_ns: i64,
    ) -> Decision {
        self.credits = self.credits.saturating_add(additional);
        self.pending_present_time = pick_present_time(future_presentation_times, now_ns);
        // A new frame signal = a new target vsync: reopen the frame gate.
        self.presented_this_frame = false;
        if self.needs_present && self.credits > 0 { self.begin_present() } else { Decision::Defer }
    }

    /// The caller performed the `Present()` the scheduler asked for.
    pub fn on_presented(&mut self) {
        self.presents += 1;
    }

    fn begin_present(&mut self) -> Decision {
        debug_assert!(self.credits > 0);
        debug_assert!(!self.presented_this_frame);
        if self.swallow_next_present {
            // B23a injection: drop the present without touching any state, so
            // the scheduler stays dirty + funded + ungated — the wedge the
            // liveness watchdog must report.
            self.swallow_next_present = false;
            return Decision::Defer;
        }
        self.credits -= 1;
        self.needs_present = false;
        self.presented_this_frame = true;
        Decision::PresentNow { requested_presentation_time: self.pending_present_time }
    }
}

/// Pick the vsync-latched `requested_presentation_time`: the earliest predicted
/// presentation time that is not already in the past, or `now_ns` if the list
/// is empty or every prediction has passed. Presenting at the next real vsync
/// (rather than "now") is what makes the pacing tear-free and low-jitter.
pub fn pick_present_time(future_presentation_times: &[i64], now_ns: i64) -> i64 {
    future_presentation_times.iter().copied().filter(|&t| t >= now_ns).min().unwrap_or(now_ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_present_without_credit() {
        let mut s = PresentScheduler::new();
        assert_eq!(s.request(), Decision::Defer);
        assert!(s.needs_present());
        assert_eq!(s.presents(), 0);
        assert_eq!(s.stalls(), 1);
    }

    #[test]
    fn credit_releases_pending_present() {
        let mut s = PresentScheduler::new();
        s.request(); // deferred, no credit
        let d = s.on_credits(1, &[1_000], 500);
        assert_eq!(d, Decision::PresentNow { requested_presentation_time: 1_000 });
        s.on_presented();
        assert!(!s.needs_present());
        assert_eq!(s.credits(), 0);
    }

    #[test]
    fn burst_coalesces_to_one_present_per_credit() {
        let mut s = PresentScheduler::new();
        s.on_credits(1, &[], 0); // one credit, nothing pending yet
        // 100 requests arrive within one frame (a drag). Only the first, which
        // spends the single credit, presents; the rest coalesce.
        let mut present_now = 0;
        for _ in 0..100 {
            if let Decision::PresentNow { .. } = s.request() {
                present_now += 1;
                s.on_presented();
            }
        }
        assert_eq!(present_now, 1);
        assert!(s.needs_present(), "the coalesced burst still owes one present");
        assert_eq!(s.presents(), 1);
        // The next credit fires exactly one present for the whole burst.
        let d = s.on_credits(1, &[], 0);
        assert!(matches!(d, Decision::PresentNow { .. }));
    }

    #[test]
    fn immediate_present_when_credit_available() {
        let mut s = PresentScheduler::new();
        s.on_credits(2, &[7_000], 6_000);
        let d = s.request();
        assert_eq!(d, Decision::PresentNow { requested_presentation_time: 7_000 });
        s.on_presented();
        assert_eq!(s.credits(), 1);
        assert_eq!(s.stalls(), 0);
    }

    #[test]
    fn pick_time_earliest_future() {
        // out-of-order predictions; pick earliest not-in-past.
        assert_eq!(pick_present_time(&[9_000, 3_000, 6_000], 1_000), 3_000);
    }

    #[test]
    fn pick_time_skips_passed_predictions() {
        assert_eq!(pick_present_time(&[1_000, 2_000, 8_000], 5_000), 8_000);
    }

    #[test]
    fn pick_time_empty_and_all_passed_fall_back_to_now() {
        assert_eq!(pick_present_time(&[], 5_000), 5_000);
        assert_eq!(pick_present_time(&[1_000, 2_000], 5_000), 5_000);
    }

    #[test]
    fn coalesced_burst_counts_exactly_one_stall() {
        // B4 close-out §3.1: a starved burst is *one* stall (the first request
        // found nothing in flight); the 99 that fold into the pending present
        // are coalescing, not starvation.
        let mut s = PresentScheduler::new();
        for _ in 0..100 {
            assert_eq!(s.request(), Decision::Defer);
        }
        assert_eq!(s.stalls(), 1);
        assert_eq!(s.requests(), 100);
        // The credit drains the whole burst with one present.
        assert!(matches!(s.on_credits(1, &[], 0), Decision::PresentNow { .. }));
        s.on_presented();
        // A request arriving after that present is held by the *frame gate*,
        // not by starvation: content for this vsync is already in flight, so
        // it is not a stall.
        assert_eq!(s.request(), Decision::Defer);
        assert_eq!(s.stalls(), 1);
        assert_eq!(s.frame_gated(), 1);
    }

    #[test]
    fn frame_gate_caps_banked_credits_at_one_present_per_frame() {
        // The defect the B4 close-out trace found (§7.6): Scenic grants credits
        // in batches (measured: 5), and before the frame gate a dirty burst
        // spent the whole batch back-to-back — every present carrying the same
        // latched `pending_present_time`, so Scenic displayed only the last and
        // the rest were rasterized and discarded.
        let mut s = PresentScheduler::new();
        s.on_credits(5, &[16_600], 0);
        let mut presents = 0;
        for _ in 0..50 {
            if let Decision::PresentNow { requested_presentation_time } = s.request() {
                assert_eq!(requested_presentation_time, 16_600);
                presents += 1;
                s.on_presented();
            }
        }
        assert_eq!(presents, 1, "banked credits must not buy extra presents in one frame");
        assert_eq!(s.credits(), 4, "the other four credits stay banked");
        assert!(s.needs_present(), "the newest state is still owed");
        // The next frame signal spends exactly one more.
        assert!(matches!(s.on_credits(1, &[33_200], 16_600), Decision::PresentNow { .. }));
        s.on_presented();
        assert_eq!(s.presents(), 2);
    }

    #[test]
    fn steady_state_no_stalls() {
        // One request per frame, one credit per frame -> zero stalls (the B4
        // "stalls ~= 0 under normal use" acceptance).
        let mut s = PresentScheduler::new();
        for f in 0..1000i64 {
            let d = s.on_credits(1, &[(f + 1) * 16_000], f * 16_000);
            // credit arrives; nothing pending yet this frame.
            let _ = d;
            if let Decision::PresentNow { .. } = s.request() {
                s.on_presented();
            }
        }
        assert_eq!(s.stalls(), 0);
        assert_eq!(s.presents(), 1000);
    }

    #[test]
    fn injected_dropped_present_leaves_the_scheduler_wedged() {
        // B23a's on-device hook: the swallowed present must leave exactly the
        // state the watchdog arms on — dirty, funded, frame gate open — and
        // must not be miscounted as a present or a stall.
        let mut s = PresentScheduler::new();
        s.on_credits(2, &[16_600], 0);
        s.inject_dropped_present();
        assert_eq!(s.request(), Decision::Defer, "the injected present is swallowed");
        assert!(s.needs_present(), "dirty state is still owed");
        assert_eq!(s.credits(), 2, "no credit was spent");
        assert!(!s.presented_this_frame(), "the frame gate stays open");
        assert_eq!(s.presents(), 0);
        assert_eq!(s.stalls(), 0);
        // Only one present is swallowed; the pipeline recovers on its own.
        assert!(matches!(s.request(), Decision::PresentNow { .. }));
        s.on_presented();
        assert!(s.presented_this_frame());
    }

    /// Deterministic xorshift64* — the B1/A10 sweeps use the same shape rather
    /// than pulling in a `rand` dependency for a unit test.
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
    fn randomized_sweep_holds_scheduler_invariants() {
        // B4 close-out §6.1: the standing regression guard (and the H6 anchor).
        // Random interleavings of request / on_credits / on_presented must never
        // violate the scheduler's contract.
        let mut rng = Rng(0x0B4_5CED_5CE_D0B4);
        let mut s = PresentScheduler::new();
        // Shadow model of "a present is owed". Starts true: the seeded
        // starvation request below is the first owed edge.
        let mut owed = true;
        let mut now_ns: i64 = 0;
        let mut presents_performed = 0u64;
        // Shadow of the vsync time latched by the most recent `on_credits`
        // (§3.3: every present carries that value, never an ad-hoc "now").
        let mut latched: i64 = 0;
        // Frame gate (§7.6): at most one present per `on_credits`.
        let mut presents_this_frame = 0u32;

        // Seed the starvation path deterministically: a dirty edge before any
        // credit exists is the one true stall. Once the sweep is running the
        // frame gate keeps credits from draining, so starvation is otherwise
        // rare by construction — which is the point of the gate.
        assert_eq!(s.request(), Decision::Defer);
        assert_eq!(s.stalls(), 1);

        for _ in 0..200_000 {
            now_ns += rng.below(4_000) as i64;
            // Credits the scheduler has to spend on *this* event: the ones it
            // was holding, plus any this event itself grants.
            let mut available = s.credits();
            let decision = match rng.below(10) {
                0..=5 => {
                    owed = true;
                    s.request()
                }
                6..=8 => {
                    let additional = 1 + rng.below(3) as u32;
                    // A plausible prediction list: a few future vsyncs, plus
                    // sometimes a stale one to exercise the filter.
                    let times = [now_ns - 1_000, now_ns + 16_600, now_ns + 33_200, now_ns + 49_800];
                    let n = 1 + rng.below(times.len() as u64) as usize;
                    latched = pick_present_time(&times[..n], now_ns);
                    presents_this_frame = 0;
                    available += additional;
                    s.on_credits(additional, &times[..n], now_ns)
                }
                _ => {
                    // A spurious on_credits(0) — Scenic may grant zero
                    // additional credits while still delivering the event.
                    latched = pick_present_time(&[], now_ns);
                    presents_this_frame = 0;
                    s.on_credits(0, &[], now_ns)
                }
            };

            if let Decision::PresentNow { requested_presentation_time } = decision {
                assert!(available > 0, "present emitted with no credit");
                assert_eq!(s.credits(), available - 1, "present did not spend exactly one credit");
                assert!(owed, "present emitted with nothing owed");
                assert_eq!(
                    requested_presentation_time, latched,
                    "present time was not the latched vsync prediction"
                );
                s.on_presented();
                presents_performed += 1;
                presents_this_frame += 1;
                assert_eq!(
                    presents_this_frame, 1,
                    "more than one present against one frame signal"
                );
                owed = false;
            }

            assert_eq!(s.needs_present(), owed, "needs_present() diverged from the model");
            assert!(s.presents() <= s.requests(), "presented more often than requested");
            assert!(s.stalls() <= s.requests(), "more stalls than requests");
        }

        // The sweep must actually have exercised the interesting branches.
        assert!(presents_performed > 1_000, "sweep never presented: {presents_performed}");
        assert!(s.frame_gated() > 0, "sweep never hit the frame gate; §7.6 went untested");
        assert_eq!(s.stalls(), 1, "only the seeded pre-loop starvation should stall");
    }
}
