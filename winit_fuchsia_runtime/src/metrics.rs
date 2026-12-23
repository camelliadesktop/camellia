// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Present-pipeline instrumentation and the buffer-pool leak guard (ROADMAP A10,
//! plus the thin B7 Inspect slice).
//!
//! Two concerns live here:
//!
//! * [`PoolAccounting`] — a **pure** bookkeeping struct for the sysmem buffer
//!   pool. Every `in_use` transition in [`crate::surface::FuchsiaSurface`] is
//!   funnelled through it, so the balance/boundedness invariants that the B10
//!   deadlock violated (an acquire with no matching present or release) become
//!   checkable numbers. It has no FIDL/Inspect deps, so it is the deterministic
//!   unit under test in this module's tests (the "auto driver").
//! * [`PoolInspect`] / [`PresentMetrics`] — the Inspect property handles that
//!   mirror the pure counters into the component's diagnostics tree so they are
//!   readable with `ffx inspect`.

use crate::damage::DamageStats;
use fuchsia_inspect::{IntProperty, Node, Property, StringProperty, UintProperty};

/// Pure buffer-pool bookkeeping. See module docs.
///
/// Invariants (checked by [`PoolAccounting::balanced`] / [`PoolAccounting::bounded`]):
/// * `acquires - releases == in_use` (balance), and
/// * `in_use <= pool_size` and `high_water <= pool_size` (boundedness).
///
/// A surface rebuild (resize) discards the whole buffer collection wholesale, so
/// residual `in_use` buffers are physically freed without an individual release;
/// [`PoolAccounting::flush_on_rebuild`] accounts for that so balance still holds
/// across generations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolAccounting {
    pub pool_size: usize,
    /// M1: the bytes this generation's buffers hold (sysmem's VMO sizes,
    /// stride and envelope included; a GPU swapchain's imported memory).
    /// Per generation like `pool_size`, never carried, and 0 once the pool is
    /// released (B12b). The System Monitor sums it per app: memory
    /// attribution charges these pages to sysmem's pool, not to the app.
    pub buffer_bytes: u64,
    pub in_use: usize,
    pub high_water: usize,
    pub acquires: u64,
    pub releases: u64,
    /// B16c diagnostics: why the buffer provider turned a render away. A render
    /// that reaches the provider and is refused has *already* been paid for —
    /// softbuffer falls back to its CPU vector and rasterizes a full frame that
    /// nobody will ever see — so these two counters are the ones that explain
    /// the gap between `redraws_injected_total` and `presents_total`.
    pub acquire_failures: u64,
    pub size_rejects: u64,
    /// B28: renders that found no free buffer and waited for one, and the
    /// total time spent waiting. A wait that times out is also an
    /// `acquire_failures` entry.
    pub acquire_waits: u64,
    pub acquire_wait_ns: u64,
}

impl PoolAccounting {
    pub fn new(pool_size: usize) -> Self {
        Self {
            pool_size,
            buffer_bytes: 0,
            in_use: 0,
            high_water: 0,
            acquires: 0,
            releases: 0,
            acquire_failures: 0,
            size_rejects: 0,
            acquire_waits: 0,
            acquire_wait_ns: 0,
        }
    }

    /// A buffer was reserved (marked `in_use`) for a frame.
    pub fn mark_acquired(&mut self) {
        self.in_use += 1;
        self.acquires += 1;
        if self.in_use > self.high_water {
            self.high_water = self.in_use;
        }
    }

    /// A buffer was released back to the pool (fence recycle, superseded frame, or
    /// obsolete post-resize frame). No-op accounting guard if already at zero so a
    /// double-release cannot underflow the balance.
    pub fn mark_released(&mut self) {
        if self.in_use > 0 {
            self.in_use -= 1;
            self.releases += 1;
        }
    }

    /// Account for a surface rebuild: every still-reserved buffer of the old
    /// generation is physically freed, so count them as released and reset the
    /// live occupancy for the new generation. Cumulative totals and the
    /// high-water mark carry over.
    pub fn flush_on_rebuild(&mut self) {
        self.releases += self.in_use as u64;
        self.in_use = 0;
    }

    pub fn balanced(&self) -> bool {
        self.acquires.wrapping_sub(self.releases) == self.in_use as u64
    }

    /// The provider had no free buffer to hand out.
    pub fn mark_acquire_failed(&mut self) {
        self.acquire_failures += 1;
    }

    /// B28: the provider waited `ns` for a buffer.
    pub fn mark_acquire_waited(&mut self, ns: u64) {
        self.acquire_waits += 1;
        self.acquire_wait_ns = self.acquire_wait_ns.saturating_add(ns);
    }

    /// The provider refused because the frame does not fit the envelope.
    pub fn mark_size_rejected(&mut self) {
        self.size_rejects += 1;
    }

    /// Occupancy never exceeded the pool (the A10 leak sentinel).
    ///
    /// B12b: vacuous once the pool has been **released** -- `pool_size` is 0 and
    /// `high_water` is a cumulative historical maximum carried across every
    /// generation, so comparing the two says nothing about a collection that no
    /// longer exists. The live half (`in_use <= pool_size`) still holds and is
    /// still the one that catches a stranded reservation.
    pub fn bounded(&self) -> bool {
        self.in_use <= self.pool_size && (self.pool_size == 0 || self.high_water <= self.pool_size)
    }
}

/// Inspect handles for the `buffer_pool` node. Held by the surface (mutated from
/// both the winit main thread's acquire and the worker thread's release, always
/// under the surface mutex) and re-attached across a rebuild.
pub struct PoolInspect {
    pub in_use: UintProperty,
    pub in_use_high_water: UintProperty,
    pub acquires_total: UintProperty,
    pub releases_total: UintProperty,
    pub acquire_failures_total: UintProperty,
    pub size_rejects_total: UintProperty,
    pub acquire_waits_total: UintProperty,
    pub acquire_wait_ns_total: UintProperty,
    /// B14: the collection's negotiated sysmem coherency domain
    /// (`cpu` / `ram` / ...), set per allocation.
    pub coherency_domain: StringProperty,
    /// B12b: **published on every sync, not once at construction.** It was a
    /// constant for as long as a pool's size was one -- a rebuild allocated
    /// exactly `RENDER_BUFFER_COUNT` again -- and releasing the collection is
    /// the first thing that changes it. The first FEMU pass read
    /// `state = released` beside `pool_size = 3`, which is the counter lying
    /// rather than the release failing.
    pub pool_size: UintProperty,
    /// M1: [`PoolAccounting::buffer_bytes`], published on every sync for the
    /// same reason as `pool_size`.
    pub buffer_bytes: UintProperty,
    _node: Node,
}

impl PoolInspect {
    pub fn new(root: &Node, pool_size: usize) -> Self {
        let node = root.create_child("buffer_pool");
        Self {
            in_use: node.create_uint("in_use", 0),
            in_use_high_water: node.create_uint("in_use_high_water", 0),
            acquires_total: node.create_uint("acquires_total", 0),
            releases_total: node.create_uint("releases_total", 0),
            acquire_failures_total: node.create_uint("acquire_failures_total", 0),
            size_rejects_total: node.create_uint("size_rejects_total", 0),
            acquire_waits_total: node.create_uint("acquire_waits_total", 0),
            acquire_wait_ns_total: node.create_uint("acquire_wait_ns_total", 0),
            coherency_domain: node.create_string("coherency_domain", ""),
            pool_size: node.create_uint("pool_size", pool_size as u64),
            buffer_bytes: node.create_uint("buffer_bytes", 0),
            _node: node,
        }
    }

    /// Mirror the pure counters into Inspect. Called after every accounting
    /// mutation (cheap: a handful of atomic stores).
    pub fn sync(&self, acc: &PoolAccounting) {
        self.pool_size.set(acc.pool_size as u64);
        self.buffer_bytes.set(acc.buffer_bytes);
        self.in_use.set(acc.in_use as u64);
        self.in_use_high_water.set(acc.high_water as u64);
        self.acquires_total.set(acc.acquires);
        self.releases_total.set(acc.releases);
        self.acquire_failures_total.set(acc.acquire_failures);
        self.size_rejects_total.set(acc.size_rejects);
        self.acquire_waits_total.set(acc.acquire_waits);
        self.acquire_wait_ns_total.set(acc.acquire_wait_ns);
    }
}

/// Inspect handles for the `damage` node (ROADMAP_LIBCOSMIC B17). Mirrors the
/// pure [`DamageStats`] counters, and like [`PoolInspect`] is held by the
/// surface and re-attached across a resize rebuild so the totals are cumulative
/// over the window's life rather than over one buffer generation.
pub struct DamageInspect {
    pub full_frames_total: UintProperty,
    pub partial_frames_total: UintProperty,
    pub damage_bytes_copied_total: UintProperty,
    pub damaged_pixels_total: UintProperty,
    pub last_age: UintProperty,
    pub stretched_frames_total: UintProperty,
    _node: Node,
}

impl DamageInspect {
    pub fn new(root: &Node) -> Self {
        let node = root.create_child("damage");
        Self {
            full_frames_total: node.create_uint("full_frames_total", 0),
            partial_frames_total: node.create_uint("partial_frames_total", 0),
            damage_bytes_copied_total: node.create_uint("damage_bytes_copied_total", 0),
            damaged_pixels_total: node.create_uint("damaged_pixels_total", 0),
            last_age: node.create_uint("last_age", 0),
            stretched_frames_total: node.create_uint("stretched_frames_total", 0),
            _node: node,
        }
    }

    pub fn sync(&self, stats: &DamageStats) {
        self.full_frames_total.set(stats.full_frames);
        self.partial_frames_total.set(stats.partial_frames);
        self.damage_bytes_copied_total.set(stats.bytes_copied);
        self.damaged_pixels_total.set(stats.damaged_pixels);
        self.last_age.set(stats.last_age as u64);
        self.stretched_frames_total.set(stats.stretched_frames);
    }
}

// ---------------------------------------------------------------------------
// B16a — the redraw ledger.
// ---------------------------------------------------------------------------

/// Edge-preserving bookkeeping for input-driven redraws (ROADMAP_LIBCOSMIC
/// **B16a**), replacing `run_runtime`'s collapsible `redraw_requested: bool`.
///
/// # The bug this exists to close
///
/// The boolean was cleared **at injection** — the moment we asked the
/// application to paint — and nothing re-set it if that render never reached
/// the screen. Every path where an injected `RedrawRequested` fails to produce
/// a present therefore *loses* the request silently, and because B10 idles the
/// pipeline to 0 presents/s, nothing later recovers it: the window sits showing
/// a stale frame until an unrelated event happens to wake the loop. That is the
/// user-visible "the last keypress isn't shown until you move the mouse" bug
/// root-caused on FEMU 2026-07-05.
///
/// The fix is to make the debt discharge on the **present**, not on the ask:
/// a request is owed until pixels for it actually reach Scenic.
///
/// # Why a count and not a second boolean
///
/// [`Self::injected`] snapshots how much of the debt the render being asked for
/// will settle. A request arriving *after* that snapshot is not covered by it,
/// survives the present, and re-arms the loop — exactly one more render, which
/// observes the final model state. Requests that predate the snapshot are
/// covered and cleared, so an idle app still settles to 0 presents/s. A boolean
/// cannot express "some of what is owed is already being drawn".
///
/// [`Self::awaiting`] is the anti-storm half: without it, any message that woke
/// the loop while a render was outstanding (an `OnNextFrameBegin`, a buffer
/// release) would re-inject and the app would rasterize the same frame two or
/// three times. It is cleared by the frame arriving **and** by the frame being
/// dropped, so it can never latch the loop into silence — which is also what
/// keeps B23b's watchdog able to see a wedge here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RedrawLedger {
    /// Ordinal of the most recent redraw request.
    requested_seq: u64,
    /// Highest request ordinal whose pixels have actually reached Scenic.
    settled_seq: u64,
    /// The ordinal the render we last asked for will cover, once it presents.
    in_flight_seq: u64,
    /// The ordinal the frame currently queued for presentation covers.
    pending_seq: u64,
    awaiting: bool,
}

impl RedrawLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// The application asked for a redraw (`Message::RequestRedraw`).
    pub fn request(&mut self) {
        self.requested_seq = self.requested_seq.saturating_add(1);
    }

    /// Requests not yet carried to the screen. Mirrored to Inspect as
    /// `present_pipeline/redraws_owed`.
    pub fn owed(&self) -> u64 {
        self.requested_seq.saturating_sub(self.settled_seq)
    }

    /// Whether a `RedrawRequested` injection is outstanding — B23b's
    /// `awaiting_render`.
    pub fn awaiting_render(&self) -> bool {
        self.awaiting
    }

    /// Should the loop inject a `RedrawRequested` now? `surface_dirty` is the
    /// B10.4 `surface_needs_present` guard, which is owed a paint for its own
    /// reasons.
    pub fn wants_render(&self, surface_dirty: bool) -> bool {
        !self.awaiting && (self.owed() > 0 || surface_dirty)
    }

    /// A `RedrawRequested` was injected: the render it produces will cover
    /// everything requested as of now.
    pub fn injected(&mut self) {
        self.in_flight_seq = self.requested_seq;
        self.awaiting = true;
    }

    /// A rendered frame came back from the application and is queued for
    /// presentation. It carries the ordinal its render covered — nothing is
    /// settled until it actually presents.
    pub fn frame_rendered(&mut self) {
        self.pending_seq = self.in_flight_seq;
        self.awaiting = false;
    }

    /// A frame reached Scenic: everything the frame it carried covered is paid.
    pub fn presented(&mut self) {
        self.settled_seq = self.settled_seq.max(self.pending_seq);
        self.awaiting = false;
    }

    /// The render we asked for produced nothing that will ever present (the
    /// pool was exhausted, or a resize obsoleted it). Nothing is paid, and we
    /// are free — and obliged — to ask again.
    pub fn abandoned(&mut self) {
        self.pending_seq = self.settled_seq;
        self.awaiting = false;
    }
}

/// Inspect handles for the `present_pipeline` node. Owned by the worker-thread
/// present loop (single writer), so plain non-atomic bookkeeping is unnecessary —
/// the Inspect properties are the source of truth here.
pub struct PresentMetrics {
    pub presents_total: UintProperty,
    pub frames_superseded_total: UintProperty,
    pub frames_dropped_obsolete_total: UintProperty,
    pub redraws_injected_total: UintProperty,
    pub surface_rebuilds_total: UintProperty,
    pub present_credits: UintProperty,
    pub last_present_monotonic_ns: IntProperty,
    pub surface_needs_present: UintProperty,
    /// B16c: renders not started because the pool had nowhere to put them.
    pub renders_skipped_no_buffer_total: UintProperty,
    /// B16a: input-driven redraws requested but not yet carried to the screen.
    pub redraws_owed: UintProperty,
    /// B23b: distinct liveness wedges reported, and whether one is open now.
    pub liveness_violations_total: UintProperty,
    pub liveness_in_violation: UintProperty,
    _node: Node,
}

impl PresentMetrics {
    pub fn new(root: &Node) -> Self {
        let node = root.create_child("present_pipeline");
        Self {
            presents_total: node.create_uint("presents_total", 0),
            frames_superseded_total: node.create_uint("frames_superseded_total", 0),
            frames_dropped_obsolete_total: node.create_uint("frames_dropped_obsolete_total", 0),
            redraws_injected_total: node.create_uint("redraws_injected_total", 0),
            surface_rebuilds_total: node.create_uint("surface_rebuilds_total", 0),
            present_credits: node.create_uint("present_credits", 0),
            last_present_monotonic_ns: node.create_int("last_present_monotonic_ns", 0),
            surface_needs_present: node.create_uint("surface_needs_present", 1),
            renders_skipped_no_buffer_total: node.create_uint("renders_skipped_no_buffer_total", 0),
            redraws_owed: node.create_uint("redraws_owed", 0),
            liveness_violations_total: node.create_uint("liveness_violations_total", 0),
            liveness_in_violation: node.create_uint("liveness_in_violation", 0),
            _node: node,
        }
    }
}

/// Inspect handles for the `visibility` node (ROADMAP_LIBCOSMIC **B12b**).
///
/// The acceptance is stated here. Park an animating window -- the honest case
/// is one with a focused text field, whose caret blink is a real animation
/// (A11) -- and `presents_total` in the `present_pipeline` node must **freeze**
/// while `state` reads `parked`; after the debounce `state` reads `released`
/// and `buffer_pool/pool_size` drops to 0. Ten rapid workspace flips must leave
/// `collections_released_total` unmoved, which is the debounce doing its job.
pub struct VisibilityInspect {
    /// 0 = visible, 1 = parked, 2 = released. A gauge rather than a string so
    /// it can be sampled and diffed like every other counter here.
    pub state: UintProperty,
    /// Buffer collections handed back. Should track park *episodes longer than
    /// the debounce*, never park episodes.
    pub collections_released_total: UintProperty,
    /// Park episodes entered, released or not.
    pub parks_total: UintProperty,
    /// Cumulative time spent not visible.
    pub parked_seconds_total: UintProperty,
    _node: Node,
}

impl VisibilityInspect {
    pub fn new(root: &Node) -> Self {
        let node = root.create_child("visibility");
        Self {
            state: node.create_uint("state", 0),
            collections_released_total: node.create_uint("collections_released_total", 0),
            parks_total: node.create_uint("parks_total", 0),
            parked_seconds_total: node.create_uint("parked_seconds_total", 0),
            _node: node,
        }
    }

    /// Mirror the pure state machine into Inspect.
    pub fn sync(&self, state: &crate::visibility::VisibilityState, now_ns: i64) {
        use crate::visibility::Visibility;
        self.state.set(match state.state() {
            // `Starting` reports as visible: it renders and presents like one,
            // and a window that has never been shown is not parked.
            Visibility::Starting | Visibility::Visible => 0,
            Visibility::Parked { .. } => 1,
            Visibility::Released => 2,
        });
        self.parked_seconds_total
            .set((state.parked_ns_total(now_ns) / 1_000_000_000).max(0) as u64);
    }
}

/// Inspect handles for the `envelope` node (ROADMAP_LIBCOSMIC **B11**).
///
/// The acceptance is stated here: `grows_total` must stop advancing once a
/// window has settled, while `fits_total` climbs freely during a live resize.
/// `surface_rebuilds_total` in the `present_pipeline` node is the same event
/// seen from the other side and must agree with `grows_total` plus trims.
pub struct EnvelopeInspect {
    pub fits_total: UintProperty,
    pub grows_total: UintProperty,
    pub trims_total: UintProperty,
    pub envelope_width: UintProperty,
    pub envelope_height: UintProperty,
    pub logical_width: UintProperty,
    pub logical_height: UintProperty,
    pub step_px: UintProperty,
    _node: Node,
}

impl EnvelopeInspect {
    pub fn new(root: &Node, policy: crate::envelope::EnvelopePolicy) -> Self {
        let node = root.create_child("envelope");
        Self {
            fits_total: node.create_uint("fits_total", 0),
            grows_total: node.create_uint("grows_total", 0),
            trims_total: node.create_uint("trims_total", 0),
            envelope_width: node.create_uint("envelope_width", 0),
            envelope_height: node.create_uint("envelope_height", 0),
            logical_width: node.create_uint("logical_width", 0),
            logical_height: node.create_uint("logical_height", 0),
            step_px: node.create_uint("step_px", policy.step as u64),
            _node: node,
        }
    }

    pub fn sync(&self, surf: &crate::surface::FuchsiaSurface) {
        self.envelope_width.set(surf.envelope_width as u64);
        self.envelope_height.set(surf.envelope_height as u64);
        self.logical_width.set(surf.width as u64);
        self.logical_height.set(surf.height as u64);
    }
}

/// Cumulative pool accounting + Inspect handles carried into a (re)built surface.
/// On first build the accounting starts at zero and `inspect` is freshly created;
/// on a resize rebuild the flushed accounting and the existing Inspect handles are
/// moved from the old surface so cumulative counters and the high-water mark
/// survive the generation reset.
pub struct PoolCarry {
    pub accounting: PoolAccounting,
    pub inspect: Option<PoolInspect>,
    /// B17's cumulative damage counters and their Inspect handles. Carried for
    /// the same reason the pool accounting is: a resize must not reset them.
    /// The `BufferHistory` itself is deliberately *not* carried -- a rebuilt
    /// collection is blank, so every age must restart at 0 (B10.4's rule).
    pub damage_stats: DamageStats,
    pub damage_inspect: Option<DamageInspect>,
}

impl PoolCarry {
    /// Initial carry for the first surface: zeroed accounting, fresh Inspect
    /// handles under `root`.
    pub fn initial(root: &Node, pool_size: usize) -> Self {
        Self {
            accounting: PoolAccounting::new(pool_size),
            inspect: Some(PoolInspect::new(root, pool_size)),
            damage_stats: DamageStats::default(),
            damage_inspect: Some(DamageInspect::new(root)),
        }
    }

    /// A carry with no history and no Inspect handles, for a surface that is
    /// built first and handed the real carry at the swap
    /// ([`crate::surface::FuchsiaSurface::adopt_carry`]).
    pub fn placeholder(pool_size: usize) -> Self {
        Self {
            accounting: PoolAccounting::new(pool_size),
            inspect: None,
            damage_stats: DamageStats::default(),
            damage_inspect: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Off-device "auto driver": a pure model of the worker present loop, exercised
// by the tests below so the buffer-leak class (ROADMAP A10 / B10) is guarded in
// CI without FEMU.
// ---------------------------------------------------------------------------

/// A minimal, pure model of `run_runtime`'s present-loop buffer lifecycle. It
/// mirrors the real transitions — reserve (acquire), coalesce (supersede),
/// present, recycle via fence, drop-obsolete, and rebuild — and lets tests assert
/// the pool invariants after every step. Not compiled into the shipping library
/// beyond the type; only the tests drive it.
#[cfg(test)]
pub struct PresentLoopModel {
    acc: PoolAccounting,
    /// Reserved-but-not-yet-presented frame (the runtime's `pending_frame`).
    pending: bool,
    /// Presented frames awaiting their release fence (bounded by the pipeline to
    /// at most 2: on-screen + awaiting-fence).
    awaiting_fence: usize,
    credits: usize,
    /// B16a's ledger, driven by the same ops so the redraw invariants are
    /// exercised by the existing sweep rather than by a parallel one.
    redraw: RedrawLedger,
    /// The B10.4 liveness guard, modelled so `wants_render` sees both inputs.
    surface_needs_present: bool,
    /// B23b's watchdog and the clock/counter it observes.
    watchdog: crate::watchdog::LivenessWatchdog,
    presents_total: u64,
    now_ns: i64,
    /// B12b: the visibility state machine, driven by the same ops so parking's
    /// interaction with the redraw ledger, the pool and the watchdog is
    /// exercised by this sweep rather than by a parallel one.
    visibility: crate::visibility::VisibilityState,
}

#[cfg(test)]
impl PresentLoopModel {
    pub fn new(pool_size: usize) -> Self {
        Self {
            acc: PoolAccounting::new(pool_size),
            pending: false,
            awaiting_fence: 0,
            credits: 1,
            redraw: RedrawLedger::new(),
            surface_needs_present: false,
            watchdog: crate::watchdog::LivenessWatchdog::new(),
            presents_total: 0,
            now_ns: 0,
            visibility: crate::visibility::VisibilityState::new(
                crate::visibility::VisibilityPolicy::default(),
            ),
        }
    }

    fn assert_ok(&self) {
        assert!(self.acc.balanced(), "balance violated: {:?}", self.acc);
        assert!(self.acc.bounded(), "boundedness violated: {:?}", self.acc);
    }

    // -- B16a / B23b --------------------------------------------------------

    /// Advance the modelled clock and take a watchdog observation, exactly as
    /// `run_runtime` does on both sides of its message handler.
    pub fn tick(&mut self, dt_ns: i64) -> Option<crate::watchdog::Violation> {
        self.now_ns += dt_ns;
        self.observe()
    }

    pub fn observe(&mut self) -> Option<crate::watchdog::Violation> {
        let input = crate::watchdog::WatchdogInput {
            frame_ready: self.pending,
            dirty: self.redraw.owed() > 0 || self.surface_needs_present,
            awaiting_render: self.redraw.awaiting_render(),
            pool_starved: !self.has_free_buffer(),
            parked: !self.visibility.is_visible(),
            credits: self.credits as u32,
            presents_total: self.presents_total,
            now_ns: self.now_ns,
        };
        self.watchdog.observe(input)
    }

    /// Input arrived: the application asked for a redraw.
    pub fn request_redraw(&mut self) {
        self.redraw.request();
    }

    /// The loop's inject branch: ask the application to paint, if it should.
    /// Returns whether an injection happened.
    ///
    /// B16c: gated on the pool having somewhere to put the result. A
    /// rasterization with no free buffer is a full-surface paint that gets
    /// thrown away, and it is the loop's job not to ask for one.
    pub fn inject_if_wanted(&mut self) -> bool {
        if !self.visibility.is_visible()
            || self.pending
            || !self.redraw.wants_render(self.surface_needs_present)
            || !self.has_free_buffer()
        {
            return false;
        }
        self.redraw.injected();
        true
    }

    /// B16c's gate, modelled on the same accounting the surface uses.
    pub fn has_free_buffer(&self) -> bool {
        self.acc.in_use < self.acc.pool_size
    }

    /// The application answered with a frame that reserved a buffer.
    pub fn frame_rendered(&mut self) {
        self.redraw.frame_rendered();
        self.render();
    }

    /// The application answered, but the frame never reached a VMO (pool
    /// exhausted, or obsoleted by a resize). This is the notification that
    /// keeps `awaiting_render` from latching.
    pub fn frame_dropped(&mut self) {
        self.redraw.abandoned();
        self.drop_obsolete();
    }

    pub fn redraws_owed(&self) -> u64 {
        self.redraw.owed()
    }

    pub fn liveness_violations(&self) -> u64 {
        self.watchdog.violations()
    }

    pub fn set_surface_needs_present(&mut self, v: bool) {
        self.surface_needs_present = v;
    }

    /// The app rendered a frame: reserve one buffer (only if none is pending and
    /// the pool has a free buffer — the real `pending_frame.is_none()` guard plus
    /// `acquire_next` returning `None` when exhausted).
    pub fn render(&mut self) {
        if !self.pending && self.acc.in_use < self.acc.pool_size {
            self.acc.mark_acquired();
            self.pending = true;
        }
        self.assert_ok();
    }

    /// A newer frame superseded the pending one before it presented: the old
    /// reserved buffer is released (coalescing).
    pub fn supersede(&mut self) {
        if self.pending {
            self.acc.mark_released();
            self.acc.mark_acquired(); // the replacing frame reserves its own buffer
        }
        self.assert_ok();
    }

    /// Present the pending frame if a credit is available; the previous
    /// presented frame's fence is what recycles buffers, so a present moves the
    /// pending buffer into `awaiting_fence`.
    pub fn present(&mut self) {
        if self.visibility.is_visible() && self.pending && self.credits > 0 {
            self.credits -= 1;
            self.pending = false;
            self.awaiting_fence += 1;
            self.presents_total += 1;
            self.surface_needs_present = false;
            self.redraw.presented();
        }
        self.assert_ok();
    }

    // -- B12b ---------------------------------------------------------------

    /// The window manager attached or detached this window's frame (B12a).
    pub fn set_connected(&mut self, connected: bool) {
        if let crate::visibility::VisibilityEffect::Wake { rebuild } =
            self.visibility.on_status(connected, self.now_ns)
        {
            if rebuild {
                self.rebuild();
            }
            self.surface_needs_present = true;
            self.redraw.abandoned();
        }
    }

    /// The release debounce elapsed: hand the collection back. Only fires while
    /// parked, which is the state machine's business, not this model's.
    pub fn release_if_due(&mut self) -> bool {
        let due =
            self.visibility.release_deadline_ns().is_some_and(|deadline| self.now_ns >= deadline);
        if !due {
            return false;
        }
        if self.visibility.on_deadline(self.now_ns) == crate::visibility::VisibilityEffect::Release
        {
            // The real loop drops the queued frame and releases the buffers;
            // both are `flush_on_rebuild` in accounting terms.
            self.rebuild();
            self.acc.pool_size = 0;
            return true;
        }
        false
    }

    /// Restore the pool after a rebuild, as `FuchsiaSurface::new` does.
    pub fn realloc(&mut self, pool_size: usize) {
        self.acc.pool_size = pool_size;
        self.acc.in_use = 0;
    }

    pub fn is_parked(&self) -> bool {
        !self.visibility.is_visible()
    }

    pub fn is_released(&self) -> bool {
        self.visibility.is_released()
    }

    pub fn pool_size(&self) -> usize {
        self.acc.pool_size
    }

    /// `OnNextFrameBegin` replenished a present credit.
    pub fn grant_credit(&mut self) {
        self.credits += 1;
    }

    /// A release fence signalled: one presented buffer returns to the pool.
    pub fn fence_release(&mut self) {
        if self.awaiting_fence > 0 {
            self.awaiting_fence -= 1;
            self.acc.mark_released();
        }
        self.assert_ok();
    }

    /// Drop the pending frame as obsolete (size no longer matches the surface),
    /// releasing its buffer — the B10.4 post-resize path.
    pub fn drop_obsolete(&mut self) {
        if self.pending {
            self.acc.mark_released();
            self.pending = false;
        }
        self.assert_ok();
    }

    /// Rebuild the surface (resize): the whole collection is discarded.
    pub fn rebuild(&mut self) {
        self.acc.flush_on_rebuild();
        self.pending = false;
        self.awaiting_fence = 0;
        // A rebuilt collection is blank, so it is owed a paint whatever the
        // application thinks (B10.4), and any render in flight is obsolete.
        self.surface_needs_present = true;
        self.redraw.abandoned();
        self.assert_ok();
    }

    pub fn accounting(&self) -> &PoolAccounting {
        &self.acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchdog::FRAME_NS;

    const POOL: usize = 3; // matches crate::surface::RENDER_BUFFER_COUNT

    /// M1: `buffer_pool/buffer_bytes` is what the generation holds, published
    /// on every sync, and 0 once the pool is released (B12b): a parked
    /// window holds no buffers. (The System Monitor reads sysmem's account
    /// since step 5; this is the window's own figure.)
    #[fuchsia::test]
    async fn buffer_bytes_is_published_and_cleared_on_release() {
        use diagnostics_assertions::{AnyProperty, assert_data_tree};
        let inspector = fuchsia_inspect::Inspector::default();
        let inspect = PoolInspect::new(inspector.root(), POOL);
        let mut acc = PoolAccounting::new(POOL);
        assert_eq!(acc.buffer_bytes, 0);
        acc.buffer_bytes = 3 * 3_145_728;
        inspect.sync(&acc);
        assert_data_tree!(inspector, root: {
            buffer_pool: contains {
                pool_size: 3u64,
                buffer_bytes: 9_437_184u64,
                coherency_domain: AnyProperty,
            }
        });
        // `release_buffers`' order: flush, then the generation's facts go.
        acc.flush_on_rebuild();
        acc.pool_size = 0;
        acc.buffer_bytes = 0;
        inspect.sync(&acc);
        assert_data_tree!(inspector, root: {
            buffer_pool: contains { pool_size: 0u64, buffer_bytes: 0u64 }
        });
    }

    /// B28: a wait is counted once with its duration, and does not touch the
    /// pool balance -- waiting reserves nothing.
    #[test]
    fn an_acquire_wait_is_counted_without_moving_the_balance() {
        let mut acc = PoolAccounting::new(POOL);
        acc.mark_acquire_waited(1_500_000);
        acc.mark_acquire_waited(500_000);
        assert_eq!(acc.acquire_waits, 2);
        assert_eq!(acc.acquire_wait_ns, 2_000_000);
        assert_eq!(acc.in_use, 0);
        assert!(acc.balanced());
        acc.acquire_wait_ns = u64::MAX - 1;
        acc.mark_acquire_waited(10);
        assert_eq!(acc.acquire_wait_ns, u64::MAX, "saturates rather than wrapping");
    }

    #[test]
    fn steady_cycle_returns_to_zero_and_stays_bounded() {
        let mut m = PresentLoopModel::new(POOL);
        // A healthy render -> present -> fence-release loop, many times.
        for _ in 0..1000 {
            m.render();
            m.present();
            m.grant_credit();
            m.fence_release();
        }
        // Idle: no reserved buffers, and occupancy never exceeded the pool.
        assert_eq!(m.accounting().in_use, 0);
        assert!(m.accounting().high_water <= POOL);
    }

    #[test]
    fn coalesced_bursts_do_not_leak() {
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..500 {
            m.render();
            m.supersede(); // rendered faster than presented
            m.supersede();
            m.present();
            m.grant_credit();
            m.fence_release();
        }
        assert_eq!(m.accounting().in_use, 0);
        assert!(m.accounting().bounded());
        assert!(m.accounting().balanced());
    }

    #[test]
    fn rebuild_flush_keeps_balance() {
        let mut m = PresentLoopModel::new(POOL);
        m.render(); // one buffer reserved
        m.render(); // no-op (pending already), still 1 reserved
        m.rebuild(); // resize discards it
        assert_eq!(m.accounting().in_use, 0);
        assert!(m.accounting().balanced());
        // Pipeline keeps working after a rebuild.
        m.render();
        m.present();
        m.grant_credit();
        m.fence_release();
        assert_eq!(m.accounting().in_use, 0);
        assert!(m.accounting().balanced());
    }

    #[test]
    fn drop_obsolete_releases_buffer() {
        let mut m = PresentLoopModel::new(POOL);
        m.render();
        m.drop_obsolete();
        assert_eq!(m.accounting().in_use, 0);
        assert!(m.accounting().balanced());
    }

    /// The B10 regression: the pre-fix code acquired a buffer on every softbuffer
    /// `buffer_mut()` probe but, on the padded-stride copy path, never presented or
    /// released it. Modelled as repeated acquire-without-release, the pool
    /// saturates and never recovers — this test asserts the guard *notices* that
    /// (occupancy pins at pool_size while nothing is released), so a reintroduction
    /// of the leak fails CI.
    #[test]
    fn b10_leak_signature_is_detectable() {
        let mut acc = PoolAccounting::new(POOL);
        // Simulate the leak directly on the accounting (bypassing the model's
        // guards) exactly as the buggy path did: acquire, drop the buffer on the
        // floor, repeat.
        for _ in 0..POOL {
            acc.mark_acquired();
        }
        // Pool is now saturated with nothing presented/released: the deadlock.
        assert_eq!(acc.in_use, POOL);
        assert_eq!(acc.releases, 0);
        assert_eq!(acc.high_water, POOL);
        // The leak is observable as a saturated pool with zero releases — the
        // exact `ffx inspect` signature (`in_use == pool_size`, `releases_total`
        // frozen) the on-device soak asserts against.
        assert!(acc.in_use == acc.pool_size && acc.releases == 0);
    }

    #[test]
    fn double_release_cannot_underflow() {
        let mut acc = PoolAccounting::new(POOL);
        acc.mark_acquired();
        acc.mark_released();
        acc.mark_released(); // spurious second release
        assert_eq!(acc.in_use, 0);
        assert!(acc.balanced());
    }

    // -- B16a: the redraw ledger --------------------------------------------

    /// A boolean redraw flag, cleared at injection: the pre-B16a behaviour, so
    /// the bug and the fix can be asserted against each other rather than the
    /// fix merely being asserted to work.
    #[derive(Default)]
    struct BooleanRedrawFlag {
        requested: bool,
    }
    impl BooleanRedrawFlag {
        fn request(&mut self) {
            self.requested = true;
        }
        fn wants_render(&self, surface_dirty: bool) -> bool {
            self.requested || surface_dirty
        }
        fn injected(&mut self) {
            self.requested = false;
        }
    }

    #[test]
    fn the_b16_signature_the_boolean_loses_a_request_and_the_ledger_does_not() {
        // The recorded repro: a request is injected, and the render it asked
        // for never reaches the screen (here: the buffer pool was exhausted).
        // The boolean has already forgotten; the ledger has not.
        let mut boolean = BooleanRedrawFlag::default();
        boolean.request();
        assert!(boolean.wants_render(false));
        boolean.injected();
        // ... the render produced nothing ...
        assert!(
            !boolean.wants_render(false),
            "the pre-B16a boolean forgets the request at injection -- this is the bug"
        );

        let mut ledger = RedrawLedger::new();
        ledger.request();
        assert!(ledger.wants_render(false));
        ledger.injected();
        assert!(!ledger.wants_render(false), "while we are waiting, do not ask twice");
        ledger.abandoned();
        assert!(ledger.wants_render(false), "the debt survives a render that never presented");
        assert_eq!(ledger.owed(), 1);
    }

    #[test]
    fn a_request_landing_after_the_snapshot_survives_the_present() {
        // Update #2 arrives while the frame for update #1 is in flight. The
        // present settles only what the in-flight render covered.
        let mut l = RedrawLedger::new();
        l.request();
        l.injected();
        l.request(); // lands mid-flight; the render already snapshotted
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 1, "the late request is still owed");
        assert!(l.wants_render(false), "and re-arms exactly one more render");
        l.injected();
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 0);
        assert!(!l.wants_render(false), "then settles -- idle stays 0 presents/s");
    }

    #[test]
    fn idle_after_a_covered_request_asks_for_nothing() {
        // The B10 regression pin: request -> render -> present, no interleaving.
        let mut l = RedrawLedger::new();
        l.request();
        l.injected();
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 0);
        for _ in 0..1000 {
            assert!(!l.wants_render(false));
        }
    }

    #[test]
    fn a_burst_during_one_frame_coalesces_into_a_single_follow_up() {
        // N requests while one render is in flight must not become N renders:
        // the follow-up render observes the latest model, which covers them all.
        let mut l = RedrawLedger::new();
        l.request();
        l.injected();
        for _ in 0..50 {
            l.request();
        }
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 50);
        l.injected();
        assert_eq!(l.owed(), 50, "injection does not pay the debt, presenting does");
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 0, "one follow-up render settles the whole burst");
    }

    #[test]
    fn awaiting_render_prevents_a_reinjection_storm() {
        // Without this, every message that woke the loop mid-render (a credit
        // grant, a buffer release) would re-inject and the app would rasterize
        // the same frame two or three times.
        let mut l = RedrawLedger::new();
        l.request();
        assert!(l.wants_render(false));
        l.injected();
        for _ in 0..100 {
            assert!(!l.wants_render(false));
        }
    }

    #[test]
    fn an_abandoned_render_does_not_strand_the_debt() {
        // The defect this ledger was rewritten to fix, found on FEMU: with a
        // *count* of covered requests, `abandoned()` had to zero the count, and
        // any present that followed then paid off nothing -- leaving a
        // permanent residue that made `wants_render` true forever and the app
        // repaint at ~14 fps on an idle desktop. Sequence numbers cannot strand
        // debt, because what a present settles travels with the frame.
        let mut l = RedrawLedger::new();
        for _ in 0..17 {
            l.request();
        }
        l.injected();
        l.abandoned(); // a resize obsoleted the render mid-flight
        assert_eq!(l.owed(), 17);
        // The loop asks again, the frame lands, and the whole backlog clears.
        l.injected();
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 0);
        assert!(!l.wants_render(false), "and the app settles back to 0 presents/s");
    }

    #[test]
    fn a_present_settles_only_what_its_own_frame_covered() {
        // A frame rendered before a burst must not be credited with drawing it.
        let mut l = RedrawLedger::new();
        l.request();
        l.injected();
        l.frame_rendered(); // this frame covers request #1 only
        for _ in 0..5 {
            l.request(); // ... and these land while it waits for a credit
        }
        l.presented();
        assert_eq!(l.owed(), 5);
    }

    #[test]
    fn the_request_ordinal_saturates_rather_than_wrapping() {
        let mut l = RedrawLedger::new();
        l.requested_seq = u64::MAX;
        l.request();
        assert_eq!(l.requested_seq, u64::MAX);
    }

    #[test]
    fn a_spurious_present_settles_nothing_and_never_regresses() {
        let mut l = RedrawLedger::new();
        l.request();
        l.injected();
        // A present with no frame behind it cannot settle anything: what a
        // present pays off travels with the frame, and there is no frame.
        l.presented();
        assert_eq!(l.owed(), 1);
        l.frame_rendered();
        l.presented();
        assert_eq!(l.owed(), 0);
        l.presented(); // spurious repeat
        assert_eq!(l.owed(), 0, "settled never goes backwards");
    }

    // -- B23b: the watchdog, wired to the loop model ------------------------

    #[test]
    fn the_lost_request_wedge_is_reported_by_the_watchdog() {
        // B23b's acceptance: the shape B16a fixes is exactly the shape the
        // watchdog reports if it is ever reintroduced. Here the ledger is
        // driven the way a *broken* loop would drive it -- the render is
        // abandoned, re-arming the debt, and then the loop fails to inject.
        let mut m = PresentLoopModel::new(POOL);
        m.request_redraw();
        assert!(m.inject_if_wanted());
        m.frame_dropped(); // the render produced nothing; the debt survives
        // A correct loop injects again here. This one does not.
        assert_eq!(m.tick(FRAME_NS), None, "arming is not itself a violation");
        let v = m.tick(11 * FRAME_NS).expect("the wedge is reported");
        assert_eq!(v.episode, 1);
        assert_eq!(m.liveness_violations(), 1);
        assert!(m.redraws_owed() > 0, "and the debt is still visible in Inspect");
    }

    #[test]
    fn the_fixed_loop_never_trips_the_watchdog() {
        // The same sequence, driven by a loop that honours `wants_render`.
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..200 {
            m.request_redraw();
            while m.inject_if_wanted() {
                m.frame_rendered();
                assert_eq!(m.tick(FRAME_NS), None);
                m.present();
                m.grant_credit();
                m.fence_release();
                assert_eq!(m.tick(FRAME_NS), None);
            }
            assert_eq!(m.tick(FRAME_NS), None);
        }
        assert_eq!(m.redraws_owed(), 0);
        assert_eq!(m.liveness_violations(), 0);
    }

    #[test]
    fn a_slow_rasterizer_is_not_a_wedge() {
        // We asked and the application has not answered. On FEMU's SwiftShader
        // that can take a while; it is not a scheduling bug.
        let mut m = PresentLoopModel::new(POOL);
        m.request_redraw();
        assert!(m.inject_if_wanted());
        for _ in 0..100 {
            assert_eq!(m.tick(90 * 1_000_000), None);
        }
        assert_eq!(m.liveness_violations(), 0);
        // It finally answers, and everything settles.
        m.frame_rendered();
        m.present();
        assert_eq!(m.redraws_owed(), 0);
        assert_eq!(m.liveness_violations(), 0);
    }

    // -- B16c: the gate, and stale-frame presentation -----------------------

    #[test]
    fn an_exhausted_pool_is_not_asked_to_paint() {
        // The recorded live-resize defect: ~370 of 474 renders had nowhere to
        // go, each one a full-surface raster into a scratch buffer that was
        // then binned. The loop must decline to ask.
        let mut m = PresentLoopModel::new(POOL);
        // Fill the pool: render/present until every buffer is reserved.
        for _ in 0..POOL {
            m.request_redraw();
            assert!(m.inject_if_wanted());
            m.frame_rendered();
            m.present();
            m.grant_credit();
        }
        assert!(!m.has_free_buffer(), "the pool should be saturated");
        m.request_redraw();
        for _ in 0..100 {
            assert!(!m.inject_if_wanted(), "asked for a frame with nowhere to put it");
        }
        // ...and the debt is still owed, so nothing was lost.
        assert!(m.redraws_owed() > 0);
    }

    #[test]
    fn a_buffer_release_re_arms_exactly_one_render() {
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..POOL {
            m.request_redraw();
            m.inject_if_wanted();
            m.frame_rendered();
            m.present();
            m.grant_credit();
        }
        m.request_redraw();
        assert!(!m.inject_if_wanted());
        m.fence_release();
        assert!(m.inject_if_wanted(), "a freed buffer must re-arm the owed redraw");
        assert!(!m.inject_if_wanted(), "and exactly one, not a storm");
    }

    #[test]
    fn the_gate_is_not_a_wedge() {
        // A saturated pool is *legitimately* blocked, like credit starvation:
        // the watchdog must stay silent, because nothing is being dropped.
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..POOL {
            m.request_redraw();
            m.inject_if_wanted();
            m.frame_rendered();
            m.present();
            m.grant_credit();
        }
        m.request_redraw();
        for _ in 0..200 {
            assert!(!m.inject_if_wanted());
            // The model now feeds the watchdog the same `pool_starved` the
            // runtime does. Before it did, this loop was silent for the wrong
            // reason and the test could not have caught the false positive the
            // gate produced on FEMU.
            assert_eq!(m.tick(FRAME_NS), None, "a starved pool is not a wedge");
        }
        assert_eq!(m.liveness_violations(), 0);
        // The pipeline drains and everything owed is drawn.
        for _ in 0..POOL {
            m.fence_release();
            if m.inject_if_wanted() {
                m.frame_rendered();
                m.present();
                m.grant_credit();
            }
            m.tick(FRAME_NS);
        }
        assert_eq!(m.redraws_owed(), 0, "the gate must not lose the debt");
    }

    #[test]
    fn the_gated_loop_still_settles_to_idle() {
        // The B10 property, through the gate: a burst of input drains and stops.
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..500 {
            m.request_redraw();
            while m.inject_if_wanted() {
                m.frame_rendered();
                m.present();
                m.grant_credit();
                m.fence_release();
            }
            assert_eq!(m.tick(FRAME_NS), None);
        }
        assert_eq!(m.redraws_owed(), 0);
        assert_eq!(m.liveness_violations(), 0);
        assert!(!m.inject_if_wanted(), "idle asks for nothing");
    }

    #[test]
    fn the_gate_reads_the_pool_at_the_moment_it_decides() {
        // The residual the first B16c measurement found: the gate was answered
        // from a value cached at the end of the *previous* loop iteration, so a
        // buffer taken in between was invisible and ~138 of 431 renders still
        // started with nowhere to go.
        //
        // Modelled by taking the last free buffer between the two points. A
        // cached answer says "free" and asks for a render; a fresh one does not.
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..POOL - 1 {
            m.request_redraw();
            m.inject_if_wanted();
            m.frame_rendered();
            m.present();
            m.grant_credit();
        }
        let cached = m.has_free_buffer();
        assert!(cached, "one buffer left at the start of the iteration");
        // ...and it is consumed before the decision is reached.
        m.request_redraw();
        assert!(m.inject_if_wanted());
        m.frame_rendered();
        m.present();
        m.grant_credit();
        assert!(!m.has_free_buffer(), "the pool is now full");
        // A gate reading the fresh value declines; one reading `cached` would
        // have asked for a frame with nowhere to put it.
        m.request_redraw();
        assert!(!m.inject_if_wanted(), "a stale answer is worth nothing at a gate");
        assert!(m.redraws_owed() > 0, "and the debt survives regardless");
    }

    #[test]
    fn a_healthy_idle_app_never_trips_the_watchdog() {
        let mut m = PresentLoopModel::new(POOL);
        m.request_redraw();
        m.inject_if_wanted();
        m.frame_rendered();
        m.present();
        for _ in 0..600 {
            assert_eq!(m.tick(1_000_000_000), None);
        }
        assert_eq!(m.liveness_violations(), 0);
    }

    #[test]
    fn randomized_operations_preserve_invariants() {
        // Deterministic LCG so the test is reproducible without a rand dep.
        let mut state: u64 = 0x9e3779b97f4a7c15;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % 6
        };
        let mut m = PresentLoopModel::new(POOL);
        for _ in 0..100_000 {
            match next() {
                0 => m.render(),
                1 => m.supersede(),
                2 => m.present(),
                3 => {
                    m.grant_credit();
                    m.fence_release();
                }
                4 => m.drop_obsolete(),
                _ => m.rebuild(),
            }
            // assert_ok runs inside each op; also check global balance holds.
            assert!(m.accounting().balanced());
            assert!(m.accounting().bounded());
        }
    }

    /// The same sweep, driven through B16a's ledger and B23b's watchdog rather
    /// than the raw buffer ops — one sweep, both tasks' invariants (B16a §4.5
    /// and B23b §4.4 are the same test by design).
    #[test]
    fn randomized_loop_preserves_redraw_and_liveness_invariants() {
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % 8
        };
        let mut m = PresentLoopModel::new(POOL);
        let mut injections_while_waiting = 0u64;

        for _ in 0..100_000 {
            match next() {
                0 | 1 => m.request_redraw(),
                2 => {
                    // The loop's inject branch, honoured exactly as lib.rs does.
                    let was_waiting = m.redraw.awaiting_render();
                    if m.inject_if_wanted() && was_waiting {
                        injections_while_waiting += 1;
                    }
                }
                3 => m.frame_rendered(),
                4 => m.frame_dropped(),
                5 => m.present(),
                6 => {
                    m.grant_credit();
                    m.fence_release();
                }
                _ => m.rebuild(),
            }
            m.tick(FRAME_NS);

            assert!(m.accounting().balanced());
            assert!(m.accounting().bounded());
            // B16a: a debt is only ever discharged by a present, so it can
            // never be owed *and* forgotten -- if anything is owed, the loop is
            // either waiting on a render or willing to ask for one.
            if m.redraws_owed() > 0 {
                assert!(
                    m.redraw.awaiting_render() || m.pending || m.redraw.wants_render(false),
                    "a request was owed with nothing arranged to draw it"
                );
            }
        }
        assert_eq!(injections_while_waiting, 0, "re-injected while a render was outstanding");
    }

    // -- B12b ---------------------------------------------------------------

    /// A model whose window has actually been shown. B12b's `Starting` state is
    /// inert by design -- a window that has never been attached cannot be
    /// parked -- so every park test has to get past it first.
    fn shown_model() -> PresentLoopModel {
        let mut m = PresentLoopModel::new(POOL);
        m.set_connected(true);
        m
    }

    #[test]
    fn a_starting_window_keeps_painting_when_told_it_is_disconnected() {
        // The launch path (B12b SS7.10): the first status reply says
        // DISCONNECTED because the window manager has not presented its
        // `add_child` yet. Gating the first paint on that is what made a window
        // show its outline a second before its content.
        let mut m = PresentLoopModel::new(POOL);
        m.set_connected(false);
        assert!(!m.is_parked(), "a window that has never been shown is not parked");
        m.request_redraw();
        assert!(m.inject_if_wanted(), "and it must still paint its first frame");
    }

    #[test]
    fn a_parked_window_neither_renders_nor_presents() {
        let mut m = shown_model();
        // A frame is already queued and funded when the park lands.
        m.request_redraw();
        assert!(m.inject_if_wanted());
        m.frame_rendered();
        m.set_connected(false);
        assert!(m.is_parked());

        let presents_before = m.presents_total;
        for _ in 0..1000 {
            m.request_redraw();
            assert!(!m.inject_if_wanted(), "a parked window was asked to paint");
            m.grant_credit();
            m.present();
            assert_eq!(m.tick(FRAME_NS), None, "a parked window is never a wedge");
        }
        assert_eq!(m.presents_total, presents_before, "a parked window presented");
        assert_eq!(m.liveness_violations(), 0);
        // The intent was retained, not lost.
        assert!(m.redraws_owed() > 0);
    }

    #[test]
    fn a_reconnect_renders_exactly_once_for_the_whole_parked_backlog() {
        let mut m = shown_model();
        m.set_connected(false);
        for _ in 0..50 {
            m.request_redraw();
            assert!(!m.inject_if_wanted());
        }
        m.set_connected(true);
        assert!(m.inject_if_wanted(), "the retained intent must produce a render");
        assert!(!m.inject_if_wanted(), "and exactly one -- B16a's awaiting flag");
        m.frame_rendered();
        m.present();
        assert_eq!(m.redraws_owed(), 0, "one frame settled the whole backlog");
    }

    #[test]
    fn a_rapid_flip_inside_the_debounce_never_releases() {
        let mut m = shown_model();
        for _ in 0..10 {
            m.set_connected(false);
            m.tick(100_000_000); // 100 ms, well inside the 1 s debounce
            assert!(!m.release_if_due());
            m.set_connected(true);
            m.tick(100_000_000);
            assert!(!m.is_released());
            assert_eq!(m.pool_size(), POOL, "the collection survived the flip");
        }
    }

    #[test]
    fn a_release_empties_the_pool_and_a_wake_rebuilds_it() {
        let mut m = shown_model();
        // Something in flight, so the release has a queued frame to drop.
        m.request_redraw();
        m.inject_if_wanted();
        m.frame_rendered();

        m.set_connected(false);
        m.tick(2_000_000_000);
        assert!(m.release_if_due());
        assert!(m.is_released());
        assert_eq!(m.pool_size(), 0, "the acceptance signal: pool_size drops to 0");
        assert_eq!(m.accounting().in_use, 0);
        assert!(m.accounting().balanced());

        // Nothing can be asked for while there is nowhere to put it, and the
        // watchdog stays silent throughout.
        for _ in 0..500 {
            m.request_redraw();
            assert!(!m.inject_if_wanted());
            m.grant_credit();
            assert_eq!(m.tick(FRAME_NS), None);
        }

        m.set_connected(true);
        m.realloc(POOL);
        assert!(m.inject_if_wanted(), "a woken window repaints");
        m.frame_rendered();
        m.present();
        assert!(m.accounting().balanced());
        assert!(m.accounting().bounded());
        assert_eq!(m.liveness_violations(), 0);
    }

    #[test]
    fn the_pool_stays_balanced_through_random_park_and_unpark_ops() {
        // B12b SS6.4: fold park/unpark into the invariant sweep rather than
        // testing them beside it -- the interesting failures are a release that
        // strands a reserved buffer and a wake that double-counts one.
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % 10
        };
        let mut m = shown_model();
        for _ in 0..100_000 {
            match next() {
                0 | 1 => m.request_redraw(),
                2 => {
                    m.inject_if_wanted();
                }
                3 => m.frame_rendered(),
                4 => m.present(),
                5 => {
                    m.grant_credit();
                    m.fence_release();
                }
                6 => m.set_connected(false),
                7 => {
                    let was_released = m.is_released();
                    m.set_connected(true);
                    if was_released {
                        m.realloc(POOL);
                    }
                }
                8 => {
                    m.release_if_due();
                }
                _ => m.frame_dropped(),
            }
            let violation = m.tick(FRAME_NS * 10);

            assert!(m.accounting().balanced());
            assert!(m.accounting().bounded());
            if m.is_released() {
                assert_eq!(m.accounting().in_use, 0, "a released collection holds a buffer");
            }
            if m.is_parked() {
                assert!(!m.inject_if_wanted(), "asked a parked window to paint");
                // The predicate under test. This walk *does* wedge a visible
                // window -- it only presents one time in ten -- and those
                // violations are correct; what must never happen is a report
                // while the window manager is not showing this window.
                assert!(violation.is_none(), "parking was reported as a wedge");
            }
        }
    }
}
