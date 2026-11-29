// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! D7 — pointer-to-presentation-time resampling.
//!
//! Design: [documentation/d7_pointer_resampling.md](../../../documentation/d7_pointer_resampling.md).
//!
//! Pointer events arrive on the *device's* cadence, which is uncorrelated
//! with vsync. Applying each event's position the moment it arrives means the
//! positions that actually reach the screen were sampled at irregular
//! intervals, and the eye reads that irregularity as micro-jitter even though
//! every individual position was correct.
//!
//! The fix is the Android/Flutter input-resampler pattern: keep a short
//! history of `(t, x, y)` and, once per frame, ask what the pointer's position
//! *was* (or will be) at the moment this frame is displayed. Motion then
//! samples one uniform time base — the same B4 presentation time D1's tween
//! engine clocks off.
//!
//! Two rules keep it honest:
//!
//! - **Interpolate by preference, extrapolate only briefly.** Aggressive
//!   prediction overshoots visibly whenever the user changes direction, so
//!   extrapolation is clamped to a fraction of a frame.
//! - **A stationary pointer must not drift.** Once the history goes stale the
//!   newest sample is returned verbatim, forever.
//!
//! Pure: a fixed-size ring of `Copy` samples, no allocation on the input path
//! and no clock read of its own.

/// One raw pointer position with the timestamp it was sampled at.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PointerSample {
    /// Monotonic nanoseconds — the platform event timestamp where one is
    /// available, else arrival time (design decision 3).
    pub t_ns: i64,
    pub x: f32,
    pub y: f32,
}

impl PointerSample {
    pub const fn new(t_ns: i64, x: f32, y: f32) -> Self {
        Self { t_ns, x, y }
    }

    pub const fn pos(self) -> (f32, f32) {
        (self.x, self.y)
    }
}

/// How many samples of history to keep. Eight covers a 1000 Hz mouse across
/// more than a 60 Hz frame, which is all the resampler can use.
pub const RING_LEN: usize = 8;

/// Fixed-capacity, allocation-free history of the most recent samples,
/// oldest-first on read.
#[derive(Clone, Debug)]
pub struct SampleRing {
    buf: [PointerSample; RING_LEN],
    /// How many slots hold real samples (saturates at `RING_LEN`).
    len: usize,
    /// Index of the next slot to write.
    next: usize,
}

impl Default for SampleRing {
    fn default() -> Self {
        Self::new()
    }
}

impl SampleRing {
    pub const fn new() -> Self {
        Self { buf: [PointerSample { t_ns: 0, x: 0.0, y: 0.0 }; RING_LEN], len: 0, next: 0 }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.next = 0;
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The most recent sample, if any.
    pub fn newest(&self) -> Option<PointerSample> {
        if self.len == 0 {
            return None;
        }
        Some(self.buf[(self.next + RING_LEN - 1) % RING_LEN])
    }

    /// Samples oldest-first.
    pub fn iter(&self) -> impl Iterator<Item = PointerSample> + '_ {
        let start = (self.next + RING_LEN - self.len) % RING_LEN;
        (0..self.len).map(move |i| self.buf[(start + i) % RING_LEN])
    }

    /// Record a sample.
    ///
    /// Timestamps that go backwards are **dropped** and a duplicate timestamp
    /// **replaces** the sample it duplicates: the ring is a time series, and
    /// letting it go non-monotonic would make interpolation produce positions
    /// that never existed. Neither case can panic — an unreliable device
    /// clock must degrade, not crash the compositor.
    pub fn push(&mut self, sample: PointerSample) {
        if let Some(newest) = self.newest() {
            if sample.t_ns < newest.t_ns {
                return;
            }
            if sample.t_ns == newest.t_ns {
                self.buf[(self.next + RING_LEN - 1) % RING_LEN] = sample;
                return;
            }
        }
        self.buf[self.next] = sample;
        self.next = (self.next + 1) % RING_LEN;
        self.len = (self.len + 1).min(RING_LEN);
    }
}

/// Tunables, all live-reloadable from `[input]` in `camellia.toml`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResampleConfig {
    pub enabled: bool,
    /// Subtracted from the presentation time before querying: presentation
    /// minus a guess at device-to-WM latency. Larger values favour freshness
    /// (less interpolation lag), smaller ones favour smoothness.
    pub offset_ns: i64,
    /// The furthest ahead of the newest sample the resampler will predict.
    /// Half a 60 Hz frame by default; beyond this, motion is held rather than
    /// guessed, because overshoot on a direction change is far more visible
    /// than a fraction of a frame of lag.
    pub max_extrapolation_ns: i64,
    /// A query more than this far past the newest sample is treated as "the
    /// pointer stopped": return the newest position verbatim.
    pub staleness_ns: i64,
}

pub const DEFAULT_OFFSET_NS: i64 = 5_000_000; // 5 ms
pub const DEFAULT_MAX_EXTRAPOLATION_NS: i64 = 8_333_000; // half a 60 Hz frame
pub const DEFAULT_STALENESS_NS: i64 = 50_000_000; // 50 ms

impl Default for ResampleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            offset_ns: DEFAULT_OFFSET_NS,
            max_extrapolation_ns: DEFAULT_MAX_EXTRAPOLATION_NS,
            staleness_ns: DEFAULT_STALENESS_NS,
        }
    }
}

impl ResampleConfig {
    /// The history time to query for a frame that will be displayed at
    /// `present_time_ns`.
    pub fn query_time(&self, present_time_ns: i64) -> i64 {
        present_time_ns - self.offset_ns
    }
}

/// The outcome of one resample query.
///
/// `extrapolated` distinguishes a position that was **predicted** past the
/// newest sample from one that was interpolated or returned verbatim. A
/// predicted position is a guess about a future that may never happen: if
/// motion stops on exactly that frame, nothing else would ever correct it. G4a
/// uses the flag to keep the cursor pending for one more frame until a query
/// resolves without prediction (g4_wm_cursor.md §9.2 rule 3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resampled {
    pub x: f32,
    pub y: f32,
    pub extrapolated: bool,
}

impl Resampled {
    const fn held(x: f32, y: f32) -> Self {
        Self { x, y, extrapolated: false }
    }

    pub const fn pos(self) -> (f32, f32) {
        (self.x, self.y)
    }
}

/// Where the pointer was (or will be) at `t_ns`, without the provenance flag.
///
/// Returns `None` only when there is no history at all. With a single sample
/// the answer is that sample: one position is not motion.
pub fn resample(ring: &SampleRing, cfg: &ResampleConfig, t_ns: i64) -> Option<(f32, f32)> {
    resample_detailed(ring, cfg, t_ns).map(Resampled::pos)
}

/// [`resample`], plus whether the answer was predicted forward.
pub fn resample_detailed(ring: &SampleRing, cfg: &ResampleConfig, t_ns: i64) -> Option<Resampled> {
    let newest = ring.newest()?;
    if ring.len() == 1 {
        return Some(Resampled::held(newest.x, newest.y));
    }

    // Past the end: a short, clamped extrapolation, and nothing at all once
    // the history is stale (a pointer at rest must stay exactly at rest).
    if t_ns >= newest.t_ns {
        let ahead = t_ns - newest.t_ns;
        if ahead > cfg.staleness_ns {
            return Some(Resampled::held(newest.x, newest.y));
        }
        let ahead = ahead.min(cfg.max_extrapolation_ns);
        let prev = ring.iter().nth(ring.len() - 2).expect("len >= 2");
        let span = newest.t_ns - prev.t_ns;
        if span <= 0 || span > cfg.staleness_ns {
            // The last "segment" is a jump across a pause, not a velocity.
            return Some(Resampled::held(newest.x, newest.y));
        }
        let f = ahead as f32 / span as f32;
        return Some(Resampled {
            x: newest.x + (newest.x - prev.x) * f,
            y: newest.y + (newest.y - prev.y) * f,
            // `ahead == 0` is the exact newest sample, not a prediction.
            extrapolated: ahead > 0,
        });
    }

    // Before the start: the oldest sample. Only reachable with a very large
    // offset or a stalled frame loop.
    let oldest = ring.iter().next().expect("len >= 2");
    if t_ns <= oldest.t_ns {
        return Some(Resampled::held(oldest.x, oldest.y));
    }

    // Bracketed: linear interpolation between the two straddling samples.
    let mut prev = oldest;
    for s in ring.iter().skip(1) {
        if t_ns <= s.t_ns {
            let span = s.t_ns - prev.t_ns;
            if span <= 0 {
                return Some(Resampled::held(s.x, s.y));
            }
            let f = (t_ns - prev.t_ns) as f32 / span as f32;
            return Some(Resampled::held(prev.x + (s.x - prev.x) * f, prev.y + (s.y - prev.y) * f));
        }
        prev = s;
    }
    Some(Resampled::held(newest.x, newest.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    fn ring_of(samples: &[(i64, f32, f32)]) -> SampleRing {
        let mut r = SampleRing::new();
        for &(t, x, y) in samples {
            r.push(PointerSample::new(t, x, y));
        }
        r
    }

    /// §7.1 — interpolation is exact, on both axes.
    #[test]
    fn interpolates_exactly_between_bracketing_samples() {
        let r = ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, -20.0)]);
        let cfg = ResampleConfig::default();
        let (x, y) = resample(&r, &cfg, 4 * MS).expect("bracketed");
        assert!((x - 4.0).abs() < 1e-4, "x = {x}");
        assert!((y - (-8.0)).abs() < 1e-4, "y = {y}");
        // Endpoints land exactly.
        assert_eq!(resample(&r, &cfg, 0), Some((0.0, 0.0)));
        assert_eq!(resample(&r, &cfg, 10 * MS), Some((10.0, -20.0)));
    }

    #[test]
    fn interpolates_within_a_longer_history() {
        let r = ring_of(&[
            (0, 0.0, 0.0),
            (10 * MS, 10.0, 0.0),
            (20 * MS, 20.0, 0.0),
            (30 * MS, 30.0, 0.0),
        ]);
        let cfg = ResampleConfig::default();
        let (x, _) = resample(&r, &cfg, 25 * MS).expect("bracketed");
        assert!((x - 25.0).abs() < 1e-4, "x = {x}");
    }

    /// §7.2 — extrapolation is clamped, and a direction change never
    /// overshoots past the clamp.
    #[test]
    fn extrapolation_is_clamped() {
        // 10 px per 10 ms = 1 px/ms.
        let r = ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, 0.0)]);
        let cfg = ResampleConfig { max_extrapolation_ns: 4 * MS, ..Default::default() };

        // 2 ms ahead: within the clamp, predicted honestly.
        let (x, _) = resample(&r, &cfg, 12 * MS).expect("ahead");
        assert!((x - 12.0).abs() < 1e-4, "x = {x}");

        // 20 ms ahead: clamped to 4 ms of prediction, i.e. x = 14, never 30.
        let (x, _) = resample(&r, &cfg, 30 * MS).expect("far ahead");
        assert!((x - 14.0).abs() < 1e-4, "clamp not applied: x = {x}");
    }

    #[test]
    fn direction_change_never_overshoots_the_clamp() {
        let cfg = ResampleConfig { max_extrapolation_ns: 8 * MS, ..Default::default() };
        // Rightwards, then sharply back left.
        let mut r = SampleRing::new();
        let series = [(0i64, 0.0f32), (10, 10.0), (20, 20.0), (30, 12.0), (40, 4.0)];
        for (i, &(t, x)) in series.iter().enumerate() {
            r.push(PointerSample::new(t * MS, x, 0.0));
            if i < 1 {
                continue;
            }
            let newest = r.newest().expect("pushed");
            let prev = r.iter().nth(r.len() - 2).expect("two samples");
            let per_ms = (newest.x - prev.x) / ((newest.t_ns - prev.t_ns) / MS) as f32;
            let bound = newest.x + per_ms * (cfg.max_extrapolation_ns / MS) as f32;
            let (x_pred, _) = resample(&r, &cfg, newest.t_ns + 100 * MS).expect("ahead");
            // Far past the clamp the answer is either the clamp bound or, once
            // stale, the newest sample. Never further along the last segment.
            assert!(
                (x_pred - bound).abs() < 1e-3 || (x_pred - newest.x).abs() < 1e-3,
                "overshoot at t={t}: predicted {x_pred}, bound {bound}"
            );
        }
    }

    /// §7.3 — a pointer at rest must not creep.
    #[test]
    fn stale_history_returns_the_newest_sample_verbatim() {
        let r = ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, 5.0)]);
        let cfg = ResampleConfig { staleness_ns: 50 * MS, ..Default::default() };
        // One second after the last movement.
        assert_eq!(resample(&r, &cfg, 1_010 * MS), Some((10.0, 5.0)));
        // And it stays there, however long we wait.
        assert_eq!(resample(&r, &cfg, 60_000 * MS), Some((10.0, 5.0)));
    }

    #[test]
    fn a_gap_in_the_history_is_not_treated_as_velocity() {
        // Two samples a full second apart: the "segment" is a pause, not
        // motion, so nothing may be predicted from it.
        let r = ring_of(&[(0, 0.0, 0.0), (1_000 * MS, 10.0, 0.0)]);
        let cfg = ResampleConfig::default();
        assert_eq!(resample(&r, &cfg, 1_005 * MS), Some((10.0, 0.0)));
    }

    /// §7.4 — out-of-order and duplicate timestamps: no panic, no time travel.
    #[test]
    fn backwards_timestamps_are_dropped() {
        let mut r = SampleRing::new();
        r.push(PointerSample::new(10 * MS, 10.0, 0.0));
        r.push(PointerSample::new(5 * MS, 999.0, 999.0));
        assert_eq!(r.len(), 1);
        assert_eq!(r.newest().map(|s| s.pos()), Some((10.0, 0.0)));
    }

    #[test]
    fn duplicate_timestamps_replace_rather_than_stack() {
        let mut r = SampleRing::new();
        r.push(PointerSample::new(0, 0.0, 0.0));
        r.push(PointerSample::new(10 * MS, 10.0, 0.0));
        r.push(PointerSample::new(10 * MS, 11.0, 1.0));
        assert_eq!(r.len(), 2);
        assert_eq!(r.newest().map(|s| s.pos()), Some((11.0, 1.0)));
        // The zero-span segment must not divide by zero.
        let cfg = ResampleConfig::default();
        assert!(resample(&r, &cfg, 5 * MS).is_some());
    }

    /// A shuffled, adversarial series must leave the ring monotonic and
    /// every query answerable.
    #[test]
    fn shuffled_input_leaves_the_ring_monotonic() {
        let mut r = SampleRing::new();
        let mut seed = 0x5eed_u64;
        for i in 0..200i64 {
            // Deterministic pseudo-random jitter around a rising clock,
            // including plenty of backwards steps.
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let jitter = ((seed >> 33) % 21) as i64 - 10;
            r.push(PointerSample::new((i + jitter) * MS, i as f32, 0.0));
            let times: Vec<i64> = r.iter().map(|s| s.t_ns).collect();
            assert!(times.windows(2).all(|w| w[0] < w[1]), "ring went non-monotonic: {times:?}");
            let cfg = ResampleConfig::default();
            assert!(resample(&r, &cfg, i * MS).is_some());
        }
        assert_eq!(r.len(), RING_LEN);
    }

    #[test]
    fn empty_history_has_no_answer_and_one_sample_is_its_own_answer() {
        let cfg = ResampleConfig::default();
        assert_eq!(resample(&SampleRing::new(), &cfg, 0), None);
        let r = ring_of(&[(5 * MS, 3.0, 4.0)]);
        assert_eq!(resample(&r, &cfg, 900 * MS), Some((3.0, 4.0)));
    }

    #[test]
    fn ring_holds_only_the_most_recent_samples() {
        let mut r = SampleRing::new();
        for i in 0..(RING_LEN as i64 * 3) {
            r.push(PointerSample::new(i * MS, i as f32, 0.0));
        }
        assert_eq!(r.len(), RING_LEN);
        let xs: Vec<f32> = r.iter().map(|s| s.x).collect();
        assert_eq!(xs, (16..24).map(|i| i as f32).collect::<Vec<_>>());
    }

    /// §7.5 — **the acceptance in miniature.**
    ///
    /// A constant-velocity pointer sampled at 83 Hz with +/-3 ms of cadence
    /// jitter, displayed at exact 60 Hz frame times. Naive application (use
    /// the newest event as of frame time) inherits the device's jitter as
    /// position noise; resampling to the frame time removes it. The bar the
    /// design doc sets is a 4x reduction in the variance of frame-to-frame
    /// deltas.
    #[test]
    fn resampling_cuts_frame_to_frame_jitter() {
        const VELOCITY: f32 = 0.5; // px per ms
        const DEVICE_PERIOD_NS: i64 = 12_048_000; // ~83 Hz
        const FRAME_NS: i64 = 16_667_000; // 60 Hz

        let cfg = ResampleConfig { offset_ns: 0, ..Default::default() };
        let mut ring = SampleRing::new();
        let mut seed = 0xc0ffee_u64;

        let mut naive: Vec<f32> = Vec::new();
        let mut resampled: Vec<f32> = Vec::new();
        let mut next_device_ns: i64 = 0;

        for frame in 0..120i64 {
            let frame_ns = frame * FRAME_NS;
            // Feed every device sample due before this frame.
            while next_device_ns <= frame_ns {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let jitter = ((seed >> 33) % 6_000_001) as i64 - 3_000_000; // +/-3 ms
                let t = (next_device_ns + jitter).max(0);
                // Position is an exact function of the sample instant: the
                // jitter is in *when* the device sampled, which is precisely
                // the noise source resampling is meant to remove.
                ring.push(PointerSample::new(t, VELOCITY * (t / 1_000_000) as f32, 0.0));
                next_device_ns += DEVICE_PERIOD_NS;
            }
            if ring.len() < 2 || frame < 3 {
                continue;
            }
            naive.push(ring.newest().expect("history").x);
            resampled.push(resample(&ring, &cfg, cfg.query_time(frame_ns)).expect("history").0);
        }

        fn delta_variance(xs: &[f32]) -> f32 {
            let d: Vec<f32> = xs.windows(2).map(|w| w[1] - w[0]).collect();
            let mean = d.iter().sum::<f32>() / d.len() as f32;
            d.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / d.len() as f32
        }

        let naive_var = delta_variance(&naive);
        let resampled_var = delta_variance(&resampled);
        assert!(naive_var > 0.0, "the test's own noise model produced no jitter");
        assert!(
            resampled_var < naive_var * 0.25,
            "resampling did not cut jitter: naive {naive_var}, resampled {resampled_var}"
        );
    }

    /// §7.6, the pure half — many events between two frames collapse to one
    /// position query, so the grab model is updated once per frame rather
    /// than once per event.
    #[test]
    fn a_burst_of_events_yields_one_position_per_frame() {
        let cfg = ResampleConfig::default();
        let mut ring = SampleRing::new();
        // A 1000 Hz mouse: 16 events inside one 60 Hz frame.
        for i in 0..16i64 {
            ring.push(PointerSample::new(i * MS, i as f32, 0.0));
        }
        let frame_ns = 16 * MS + cfg.offset_ns;
        let a = resample(&ring, &cfg, cfg.query_time(frame_ns));
        let b = resample(&ring, &cfg, cfg.query_time(frame_ns));
        assert_eq!(a, b, "the frame query must be a pure function of the history");
        assert!(a.is_some());
    }

    /// §7.6, the composition half — the full press / N-moves / frame /
    /// release sequence against the real grab machine.
    ///
    /// Two things are pinned here, both of which the WM's frame-build path
    /// depends on and neither of which is visible from the resampler alone:
    /// the grab model is updated exactly **once per frame** regardless of how
    /// many events arrived, and the press and release positions are applied
    /// **raw** — a window must land where the button actually came up, not
    /// where the resampler predicted it would be.
    #[test]
    fn a_drag_updates_the_grab_once_per_frame_and_anchors_on_raw_events() {
        use crate::grabs::Grab;
        use crate::layout::{Rect, TileId, Workspace};

        let id = TileId("a".to_string());
        let start = Rect { x: 100, y: 100, w: 200, h: 150 };
        let mut ws = Workspace::new();
        ws.insert(id.clone(), Rect { x: 0, y: 0, w: 1000, h: 800 });
        ws.set_floating_rect(&id, start);

        // Press at (120, 110) -- raw, offset (20, 10) into the window.
        let grab = Grab::begin_move(id.clone(), start, 120, 110);
        let cfg = ResampleConfig { offset_ns: 0, ..Default::default() };
        let mut ring = SampleRing::new();
        ring.push(PointerSample::new(0, 120.0, 110.0));

        // A free fn, not a closure: a closure capturing the counter mutably
        // would conflict with reading it in the assertions below.
        fn apply(
            grab: &Grab,
            ring: &SampleRing,
            cfg: &ResampleConfig,
            ws: &mut Workspace,
            at: i64,
            updates: &mut u32,
        ) {
            let (x, y) = resample(ring, cfg, cfg.query_time(at)).expect("history");
            grab.update(x as i32, y as i32, ws);
            *updates += 1;
        }
        let mut updates = 0u32;

        // Frame 1: six events arrive inside one 60 Hz frame, moving right at
        // 1 px/ms. One application, at the frame's own time.
        for i in 1..=6i64 {
            ring.push(PointerSample::new(i * MS, 120.0 + i as f32, 110.0));
        }
        apply(&grab, &ring, &cfg, &mut ws, 6 * MS, &mut updates);
        assert_eq!(updates, 1, "six events must produce one model update");
        assert_eq!(
            ws.floating_rect(&id),
            Some(Rect { x: 106, y: 100, w: 200, h: 150 }),
            "the frame shows the position at frame time, not at the first event"
        );

        // Frame 2: ten more events.
        for i in 7..=16i64 {
            ring.push(PointerSample::new(i * MS, 120.0 + i as f32, 110.0));
        }
        apply(&grab, &ring, &cfg, &mut ws, 16 * MS, &mut updates);
        assert_eq!(updates, 2, "sixteen events across two frames = two updates");

        // Release at an exact raw position that no resample would produce
        // (the user flicked back before letting go). It must be applied
        // verbatim.
        grab.update(200, 300, &mut ws);
        assert_eq!(
            ws.floating_rect(&id),
            Some(Rect { x: 180, y: 290, w: 200, h: 150 }),
            "the release position must be pixel-exact, never resampled"
        );
    }

    #[test]
    fn query_time_applies_the_offset() {
        let cfg = ResampleConfig { offset_ns: 5 * MS, ..Default::default() };
        assert_eq!(cfg.query_time(100 * MS), 95 * MS);
    }

    // ---- G4a: provenance flag (g4_wm_cursor.md §9.5) -------------------

    /// §9.5 case 1 — an interpolated position is not a prediction.
    #[test]
    fn interpolated_is_not_extrapolated() {
        let r = ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, -20.0)]);
        let cfg = ResampleConfig::default();
        let got = resample_detailed(&r, &cfg, 4 * MS).expect("bracketed");
        assert!(!got.extrapolated, "{got:?}");
        assert!((got.x - 4.0).abs() < 1e-4 && (got.y + 8.0).abs() < 1e-4, "{got:?}");
        // The exact newest sample is an answer, not a guess.
        let at_newest = resample_detailed(&r, &cfg, 10 * MS).expect("newest");
        assert!(!at_newest.extrapolated, "{at_newest:?}");
    }

    /// §9.5 case 1 — a genuine forward prediction is flagged, on both axes.
    #[test]
    fn predicted_position_is_flagged_extrapolated() {
        let r = ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, 5.0)]);
        let cfg = ResampleConfig::default();
        let got = resample_detailed(&r, &cfg, 14 * MS).expect("ahead");
        assert!(got.extrapolated, "{got:?}");
        assert!((got.x - 14.0).abs() < 1e-4 && (got.y - 7.0).abs() < 1e-4, "{got:?}");
    }

    /// §9.5 case 2 — the settle rule's terminator: once the history is stale
    /// the newest position comes back verbatim and *unflagged*, so the cursor
    /// stops re-arming the present pipeline and rests where the mouse did.
    #[test]
    fn stale_query_is_held_not_extrapolated() {
        let r = ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, 0.0)]);
        let cfg = ResampleConfig::default();
        let got = resample_detailed(&r, &cfg, 10 * MS + cfg.staleness_ns + 1).expect("stale");
        assert_eq!(got, Resampled { x: 10.0, y: 0.0, extrapolated: false });
    }

    /// §9.5 case 3 — a last segment that spans a pause is held, and holding is
    /// not predicting.
    #[test]
    fn paused_segment_is_held_not_extrapolated() {
        let cfg = ResampleConfig::default();
        // The gap between the two samples exceeds staleness: that is a pause,
        // not a velocity.
        let r = ring_of(&[(0, 0.0, 0.0), (cfg.staleness_ns + 10 * MS, 10.0, 0.0)]);
        let got = resample_detailed(&r, &cfg, cfg.staleness_ns + 11 * MS).expect("held");
        assert_eq!(got, Resampled { x: 10.0, y: 0.0, extrapolated: false });
    }

    /// §9.5 case 4 — one position is not motion.
    #[test]
    fn single_sample_is_never_extrapolated() {
        let r = ring_of(&[(0, 3.0, 4.0)]);
        let cfg = ResampleConfig::default();
        let got = resample_detailed(&r, &cfg, 5 * MS).expect("single");
        assert_eq!(got, Resampled { x: 3.0, y: 4.0, extrapolated: false });
        assert_eq!(resample_detailed(&SampleRing::new(), &cfg, 0), None);
    }

    /// §9.5 case 5 — the wrapper cannot drift from the detailed query.
    #[test]
    fn wrapper_agrees_with_detailed_everywhere() {
        let cfg = ResampleConfig::default();
        let rings = [
            ring_of(&[(0, 3.0, 4.0)]),
            ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, -20.0)]),
            ring_of(&[(0, 0.0, 0.0), (10 * MS, 10.0, 0.0), (20 * MS, 5.0, 7.0)]),
        ];
        let probes = [-MS, 0, 4 * MS, 10 * MS, 15 * MS, 25 * MS, 25 * MS + cfg.staleness_ns];
        for r in &rings {
            for t in probes {
                assert_eq!(
                    resample(r, &cfg, t),
                    resample_detailed(r, &cfg, t).map(Resampled::pos),
                    "disagreement at t = {t}"
                );
            }
        }
    }
}
