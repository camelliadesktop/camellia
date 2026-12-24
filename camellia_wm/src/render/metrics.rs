// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B7 — WM-side performance metrics (the pure, Fuchsia-agnostic core).
//!
//! This module holds the compositor's performance accounting with **no** FIDL,
//! Inspect, or Flatland state, so it is fully unit-testable off-device
//! (`fx test camellia_wm_tests`), mirroring the A10 `PoolAccounting` pattern in
//! `winit_fuchsia_runtime`. `wm.rs` owns a [`WmMetrics`], bumps it at the
//! existing input/layout/raster/present sites, and a thin Inspect adapter
//! (`WmInspect` in `inspect.rs`) mirrors it into the published tree. Full design:
//! [documentation/b7_wm_instrumentation.md](../../../documentation/b7_wm_instrumentation.md).
//!
//! The three pieces:
//! - [`FrameTimeline`] — the dirty-input → present latency state machine. The
//!   first dirtying event since the last present opens a frame; the present that
//!   carries it to screen closes it, yielding the worst-case perceived latency.
//! - [`Histogram`] — a pure exponential bucketer (floor 1 µs, ×2 steps) so
//!   `frame_timing.*` gives p50/p95/p99 with fixed memory and no per-sample
//!   retention.
//! - [`WmMetrics`] — the aggregate counters (present pipeline, render/allocation,
//!   frame timing) the Inspect tree publishes.

/// Number of exponential buckets: floor 1 µs, ×2 per step, so bucket `i` covers
/// `[1µs·2^i, 1µs·2^(i+1))`. 24 buckets reach ~16 s, covering the sub-ms common
/// case and long-tail jank with one shape.
pub const HISTOGRAM_BUCKETS: usize = 24;
/// Lower bound (ns) of histogram bucket 0. Values below it land in bucket 0.
pub const HISTOGRAM_FLOOR_NS: i64 = 1_000;

/// Pure exponential histogram over nanosecond durations. Stores only bucket
/// counts (fixed memory); the reader derives percentiles.
#[derive(Debug, Clone)]
pub struct Histogram {
    buckets: [u64; HISTOGRAM_BUCKETS],
    count: u64,
}

impl Default for Histogram {
    fn default() -> Self {
        Self::new()
    }
}

impl Histogram {
    pub fn new() -> Self {
        Self { buckets: [0; HISTOGRAM_BUCKETS], count: 0 }
    }

    /// Record one duration sample. Values `<= 0` (a clock going backwards, or a
    /// zero-duration phase) fall into bucket 0 rather than being dropped, so the
    /// bucket total always equals the number of `record` calls.
    pub fn record(&mut self, ns: i64) {
        self.buckets[Self::bucket_index(ns)] += 1;
        self.count += 1;
    }

    /// Bucket for `ns`: `floor(log2(ns / floor))`, clamped to `[0, N-1]`.
    /// `ns <= floor` → bucket 0; huge values → the last (overflow) bucket.
    pub fn bucket_index(ns: i64) -> usize {
        if ns <= HISTOGRAM_FLOOR_NS {
            return 0;
        }
        let ratio = (ns / HISTOGRAM_FLOOR_NS) as u64;
        // ilog2 of a value >= 1 is the bucket; ratio >= 2 here since ns > floor.
        let idx = ratio.ilog2() as usize;
        idx.min(HISTOGRAM_BUCKETS - 1)
    }

    pub fn buckets(&self) -> &[u64; HISTOGRAM_BUCKETS] {
        &self.buckets
    }

    pub fn count(&self) -> u64 {
        self.count
    }
}

/// The dirty-input → present latency state machine (design §4.2). One instance
/// tracks the currently-open frame and a monotonically increasing sequence
/// number used as the trace flow id.
#[derive(Debug, Clone, Default)]
pub struct FrameTimeline {
    /// Monotonic-ns time of the first dirtying input since the last present, or
    /// `None` if no un-presented change is pending.
    frame_open_ns: Option<i64>,
    /// Incremented once per *closed* frame; the current value is the flow id of
    /// the frame currently being accumulated.
    seq: u64,
}

impl FrameTimeline {
    /// Register a dirtying input. The **first** such input since the last present
    /// opens the frame; later inputs within the same frame do **not** move the
    /// open time (so the recorded latency is the worst-case perceived latency of
    /// the oldest un-presented change). Returns the current frame's flow id.
    pub fn mark_dirty(&mut self, now_ns: i64) -> u64 {
        if self.frame_open_ns.is_none() {
            self.frame_open_ns = Some(now_ns);
        }
        self.seq
    }

    /// A present closes the open frame. Returns its latency (`present − first
    /// dirty`, floored at 0), or `None` if the present carried no pending input
    /// (a redundant present — nothing to attribute).
    pub fn close(&mut self, now_ns: i64) -> Option<i64> {
        let open = self.frame_open_ns.take()?;
        self.seq += 1;
        Some((now_ns - open).max(0))
    }

    /// Flow id of the frame currently being accumulated (for the trace `frame`
    /// flow). Stable until the next `close`.
    pub fn current_seq(&self) -> u64 {
        self.seq
    }

    /// Whether a frame is open (a dirtying input is awaiting a present).
    pub fn is_open(&self) -> bool {
        self.frame_open_ns.is_some()
    }
}

/// Aggregate WM performance counters (design §4.1). Pure and `Clone`, so it is
/// snapshot-testable and is the single source of truth the Inspect adapter
/// mirrors — the WM never reads back from Inspect.
#[derive(Debug, Clone, Default)]
pub struct WmMetrics {
    // present_pipeline
    pub presents_total: u64,
    pub present_requests_total: u64,
    pub present_stalls_total: u64,
    /// Requests held by the frame gate (a present was already issued for this
    /// vsync). The work B4's close-out frame gate saves; not stalls.
    pub present_frame_gated_total: u64,
    pub present_credits: u32,
    pub needs_present: bool,
    pub last_present_monotonic_ns: i64,
    /// B23a — present-liveness violation **episodes** (dirty + funded + ungated
    /// with no present for N frame periods). Always a bug; see
    /// [`crate::render::watchdog`].
    pub liveness_violations_total: u64,
    /// Whether the pipeline is inside a violation episode right now.
    pub liveness_in_violation: bool,
    // render / allocation
    pub layout_passes_total: u64,
    /// Chrome-layer passes (`redraw_chrome` and the layout's). D7's
    /// redraws-per-present ratio is measured with this.
    pub chrome_redraws_total: u64,
    pub chrome_tiles: u64,
    /// D3a: **piece** rasters across all window headers — not tile rasters.
    /// A resize must not move this at all; a focus change moves it by 2 per
    /// window involved (the control cap and the title), where before D3a it
    /// repainted the whole display-width strip.
    pub header_rasters_total: u64,
    /// D3a: bytes copied into a header tile's buffer VMO. The per-window tiles
    /// were never counted before this task -- the only raster counter was the
    /// *shared* chrome surface's (retired by B33) -- which is precisely why the
    /// per-frame resize raster never showed up in Inspect.
    pub header_bytes_written_total: u64,
    /// D3a: title-piece rasters alone. Split out because the first FEMU pass
    /// had to *derive* it from bytes-per-raster arithmetic to learn that the
    /// title re-fit was the entire remaining cost of a resize drag — the caps
    /// and the mid were correctly costing nothing. A resize should now move
    /// neither this nor the total.
    pub header_title_rasters_total: u64,
    /// D3a: rasters of the two caps and the mid — the background pieces. These
    /// move on focus (the control glyphs recolour), on an A6 state change (the
    /// corners and the maximize glyph) and on a theme reload, and on nothing
    /// else. Never on a resize.
    pub header_cap_rasters_total: u64,
    /// C3: floating windows currently showing a drop shadow. Each costs nine
    /// Flatland transforms and eight images over the one shared texture, so
    /// this is the object-count sentinel the C3 design asks for -- it must
    /// track the floating window count and never drift above it.
    pub shadows_active: u64,
    /// C5: windows currently showing an accent ring. Each carries nineteen
    /// Flatland transforms and sixteen images over the one shared texture.
    pub rings_active: u64,
    /// C8: window-control hover chips currently lit (one pointer, so 0 or 1).
    pub chips_lit: u64,
    /// C8: chip light-ups, cumulative. Acceptance pairs it with the header
    /// raster counters, which must not move while this one does.
    pub control_highlights_total: u64,
    /// S3.3: presses on a window with a dialog open, which went to the
    /// dialog's focus instead of the window.
    pub modal_presses_total: u64,
    /// G4c: windows asked whether they are there.
    pub pings_total: u64,
    /// S6d: drags that ended in a drop, and that ended without one.
    pub drags_dropped_total: u64,
    pub drags_cancelled_total: u64,
    /// B12a: window frames currently **cut** from the scene graph, so their
    /// clients observe `DISCONNECTED_FROM_DISPLAY` and can park themselves.
    /// Equals `tiles` minus the windows on screen.
    pub windows_detached: u64,
    /// A17: view-registry records held, and those for koids not yet resolved.
    /// `views_tracked` should equal the live windows + popups + shell
    /// surfaces; `views_unresolved` should return to ~0 at rest.
    pub views_tracked: u64,
    pub views_unresolved: u64,
    /// A18: observer passes that built and offered the snapshots, and those
    /// skipped because the inputs were unchanged. A window drag should move
    /// only the second.
    pub observer_publishes_total: u64,
    pub observer_publishes_skipped_total: u64,
    // B6 text caches (mirrored from `ChromeFonts::cache_stats`)
    /// Titles drawn without re-shaping (level 2 hit).
    pub title_shape_hits_total: u64,
    /// Titles that had to be fitted and shaped (level 2 miss).
    pub title_shape_misses_total: u64,
    pub title_cache_evictions_total: u64,
    pub title_cache_entries: u64,
    /// Glyph masks swash actually rasterized (level 1 miss).
    pub glyph_raster_misses_total: u64,
    /// Glyph masks currently resident.
    pub glyph_cache_entries: u64,
    // window model snapshot
    pub tiles: u64,
    pub floating: u64,
    pub tiled: u64,
    pub minimized: u64,
    pub workspaces: u64,
    pub active_workspace: u64,
    // frame timing
    pub timeline: FrameTimeline,
    pub input_to_present_ns: Histogram,
    pub layout_ns: Histogram,
}

impl WmMetrics {
    pub fn new() -> Self {
        Self::default()
    }

    /// A dirtying input arrived (key / pointer / focus / window lifecycle).
    /// Returns the frame flow id for the trace `frame` flow.
    pub fn on_input(&mut self, now_ns: i64) -> u64 {
        self.timeline.mark_dirty(now_ns)
    }

    /// A `layout_tiles()` pass completed in `dur_ns`, arranging `windows` tiles.
    pub fn on_layout(&mut self, dur_ns: i64, windows: u64) {
        self.layout_passes_total += 1;
        self.layout_ns.record(dur_ns);
        self.tiles = windows;
    }

    /// A chrome-layer pass. B33 made it raster-free (the snap preview is a
    /// filled rect), so there is no cost left to record beyond the count.
    pub fn on_chrome_redraw(&mut self) {
        self.chrome_redraws_total += 1;
    }

    /// D3a: `pieces` pieces of one window's header were repainted, copying
    /// `bytes` into its buffer VMO.
    pub fn on_header_raster(&mut self, titles: u64, caps: u64, bytes: u64) {
        self.header_rasters_total += titles + caps;
        self.header_title_rasters_total += titles;
        self.header_cap_rasters_total += caps;
        self.header_bytes_written_total += bytes;
    }

    /// A present was requested via `queue_present`. `stalled` = no credit was
    /// available and nothing was pending, so this request's latency was
    /// extended by credit starvation (B4 close-out §3.1). `frame_gated` = a
    /// present had already been issued for this vsync, so the request
    /// coalesced into it (§7.6) — pacing working, not starvation.
    pub fn on_present_request(&mut self, stalled: bool, frame_gated: bool) {
        self.present_requests_total += 1;
        if stalled {
            self.present_stalls_total += 1;
        }
        if frame_gated {
            self.present_frame_gated_total += 1;
        }
    }

    /// B23a — the liveness watchdog reported a new violation episode.
    pub fn on_liveness_violation(&mut self) {
        self.liveness_violations_total += 1;
    }

    /// B23a — mirror the watchdog's current episode state (set on every
    /// observation; cheap and idempotent).
    pub fn set_liveness_in_violation(&mut self, in_violation: bool) {
        self.liveness_in_violation = in_violation;
    }

    /// `OnNextFrameBegin` replenished credits; `credits` is the new balance.
    pub fn on_credits(&mut self, credits: u32) {
        self.present_credits = credits;
    }

    /// A `Flatland.Present()` succeeded at `now_ns`. Closes the open frame and
    /// returns its input→present latency (recorded into `input_to_present_ns`),
    /// or `None` for a redundant present. Callers pass the scheduler's current
    /// credit/needs-present state so the gauges stay in sync.
    pub fn on_present(&mut self, now_ns: i64, credits: u32, needs_present: bool) -> Option<i64> {
        self.presents_total += 1;
        self.last_present_monotonic_ns = now_ns;
        self.present_credits = credits;
        self.needs_present = needs_present;
        let latency = self.timeline.close(now_ns);
        if let Some(l) = latency {
            self.input_to_present_ns.record(l);
        }
        latency
    }

    /// B6 — mirror the text caches' counters. `ChromeFonts` owns the running
    /// totals (it is the only thing that can see a cache hit), so this is a
    /// copy rather than an increment; calling it repeatedly is harmless.
    pub fn set_text_cache_stats(&mut self, s: crate::chrome_fonts::TextCacheStats) {
        self.title_shape_hits_total = s.title_hits;
        self.title_shape_misses_total = s.title_misses;
        self.title_cache_evictions_total = s.title_evictions;
        self.title_cache_entries = s.title_entries;
        self.glyph_raster_misses_total = s.glyph_raster_misses;
        self.glyph_cache_entries = s.glyph_entries;
    }

    /// Refresh the window-model snapshot gauges (called after a layout change).
    #[allow(clippy::too_many_arguments)]
    pub fn set_window_snapshot(
        &mut self,
        tiles: u64,
        floating: u64,
        tiled: u64,
        minimized: u64,
        chrome_tiles: u64,
        workspaces: u64,
        active_workspace: u64,
    ) {
        self.tiles = tiles;
        self.floating = floating;
        self.tiled = tiled;
        self.minimized = minimized;
        self.chrome_tiles = chrome_tiles;
        self.workspaces = workspaces;
        self.active_workspace = active_workspace;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_latency_is_present_minus_first_dirty() {
        let mut t = FrameTimeline::default();
        let seq0 = t.mark_dirty(100);
        assert_eq!(seq0, 0);
        assert!(t.is_open());
        assert_eq!(t.close(400), Some(300));
        assert!(!t.is_open());
        assert_eq!(t.current_seq(), 1, "seq advances once per closed frame");
    }

    #[test]
    fn timeline_coalesced_inputs_keep_first_open_time() {
        let mut t = FrameTimeline::default();
        t.mark_dirty(100);
        // Later inputs in the same frame must not reset the open time: the
        // recorded latency is the worst-case (oldest) un-presented change.
        t.mark_dirty(150);
        t.mark_dirty(199);
        assert_eq!(t.close(200), Some(100));
    }

    #[test]
    fn timeline_redundant_present_records_nothing() {
        let mut t = FrameTimeline::default();
        // A present with no open frame attributes no latency and does not bump
        // the sequence.
        assert_eq!(t.close(500), None);
        assert_eq!(t.current_seq(), 0);
    }

    #[test]
    fn timeline_backwards_clock_floors_at_zero() {
        let mut t = FrameTimeline::default();
        t.mark_dirty(500);
        assert_eq!(t.close(400), Some(0));
    }

    #[test]
    fn histogram_bucket_boundaries() {
        // At or below the floor → bucket 0.
        assert_eq!(Histogram::bucket_index(0), 0);
        assert_eq!(Histogram::bucket_index(-5), 0);
        assert_eq!(Histogram::bucket_index(HISTOGRAM_FLOOR_NS), 0);
        // floor*2 → bucket 1; floor*4 → bucket 2; floor*8 → bucket 3.
        assert_eq!(Histogram::bucket_index(HISTOGRAM_FLOOR_NS * 2), 1);
        assert_eq!(Histogram::bucket_index(HISTOGRAM_FLOOR_NS * 4), 2);
        assert_eq!(Histogram::bucket_index(HISTOGRAM_FLOOR_NS * 8), 3);
        // Just under a boundary stays in the lower bucket.
        assert_eq!(Histogram::bucket_index(HISTOGRAM_FLOOR_NS * 4 - 1), 1);
        // Enormous values clamp to the last (overflow) bucket.
        assert_eq!(Histogram::bucket_index(i64::MAX), HISTOGRAM_BUCKETS - 1);
    }

    #[test]
    fn histogram_count_equals_records() {
        let mut h = Histogram::new();
        for v in [0, 500, 1_000, 2_000, 1_000_000, i64::MAX, -1] {
            h.record(v);
        }
        assert_eq!(h.count(), 7);
        let total: u64 = h.buckets().iter().sum();
        assert_eq!(total, 7, "every record lands in exactly one bucket");
    }

    #[test]
    fn scripted_frame_bookkeeping() {
        let mut m = WmMetrics::new();
        // One frame: input at t=1000, layout, chrome pass, request (credit
        // available → no stall), credits, present at t=5000.
        let seq = m.on_input(1_000);
        assert_eq!(seq, 0);
        m.on_layout(2_000, 3);
        m.on_chrome_redraw();
        m.on_present_request(false, false);
        m.on_credits(1);
        let latency = m.on_present(5_000, 0, false);

        assert_eq!(m.presents_total, 1);
        assert_eq!(m.present_requests_total, 1);
        assert_eq!(m.present_stalls_total, 0);
        assert_eq!(m.layout_passes_total, 1);
        assert_eq!(m.chrome_redraws_total, 1);
        assert_eq!(m.tiles, 3);
        assert_eq!(latency, Some(4_000));
        assert_eq!(m.input_to_present_ns.count(), 1);
        assert_eq!(m.layout_ns.count(), 1);
        assert_eq!(m.last_present_monotonic_ns, 5_000);
    }

    #[test]
    fn stall_counts_when_no_credit() {
        let mut m = WmMetrics::new();
        m.on_present_request(true, false);
        m.on_present_request(true, false);
        m.on_present_request(false, false);
        assert_eq!(m.present_requests_total, 3);
        assert_eq!(m.present_stalls_total, 2);
    }

    #[test]
    fn coalescing_and_boundedness_invariants_hold() {
        // A drag burst: many requests, but presents only fire on credits.
        // Model it and assert the §3.2 invariants across a scripted sequence.
        let mut m = WmMetrics::new();
        let mut credit = false;
        let mut rng: u64 = 0x1234_5678_9abc_def0;
        let mut next = || {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (rng >> 33) as u32
        };
        for i in 0..10_000i64 {
            match next() % 5 {
                0 => {
                    m.on_input(i);
                }
                1 => {
                    m.on_layout(500, (next() % 8) as u64);
                }
                2 => m.on_chrome_redraw(),
                3 => {
                    m.on_present_request(!credit, false);
                    credit = false;
                }
                _ => {
                    credit = true;
                    m.on_credits(1);
                    m.on_present(i, 0, false);
                }
            }
        }
        // Stalls are a subset of requests (design §3.2).
        assert!(m.present_stalls_total <= m.present_requests_total);
    }
}
