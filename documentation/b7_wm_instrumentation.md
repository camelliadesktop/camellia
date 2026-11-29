# Design Document: B7 — WM-side performance instrumentation (Inspect + tracing)

Status: **DONE & VERIFIED on FEMU (2026-07-22)** — the pure `WmMetrics` /
`FrameTimeline` / `Histogram` core landed in `camellia_wm/src/render/metrics.rs`
with 10 off-device unit tests (`fx test camellia_wm_tests`, PASSED); the
`WmInspect` adapter, the counter/trace wiring across
`wm.rs` / `viewport.rs` / `chrome.rs`, and the manifest routing all landed.
Verified on FEMU: the `root/{present_pipeline,render,windows,frame_timing}`
Inspect tree publishes under `ffx inspect` with live values (one window →
`tiles=1, floating=1, workspaces=4`, an 8 294 400-byte full first repaint,
`presents_total` advancing then **frozen at idle** with a stale
`last_present_monotonic_ns` = 0 presents/s), and an `ffx trace --categories
camellia` capture shows the `handle_message` → `layout_tiles` → `present` slices
with the `frame` flow spanning input → present. Tracks ROADMAP **B7** — the
remaining, `camellia_wm`-side half. The client-runtime slice (`winit_fuchsia_runtime`
Inspect tree + present trace-instant) already landed with **A10** on 2026-07-05
([a10_liveness_and_b7_inspect_slice.md](a10_liveness_and_b7_inspect_slice.md));
this document designs the compositor-side counterpart so the whole
input → layout → raster → present pipeline is observable from **one** side that
sees every window.

> **The B7 acceptance (ROADMAP):** "`ffx inspect` exposes per-frame timing and
> allocation counters; `ffx trace` shows WM trace events spanning
> input → raster → present so jank is attributable to a phase." The A10 slice
> satisfies neither for the WM — it instruments each *app's* own pool, not the
> compositor. This task closes both for `camellia_wm`.

The senior principle carried over from A10: **stop verifying blind — instrument,
then lock it in.** Epics B1–B5 already *compute* the wins (damage-bounded bytes,
buffer high-water, present stalls, coalescing ratio) but they are invisible on
the WM side; a regression in any of them is silent today. B7 makes them numbers
you can read (`ffx inspect`) and a timeline you can profile (`ffx trace`), and
puts the pure timing/counter core under off-device unit test so the observability
contract itself cannot silently rot.

---

## 1. Goals & Non-Goals

### Goals

* **G1 — WM Inspect tree.** Publish, from `camellia_wm`, an Inspect hierarchy
  exposing (a) **present-pipeline** counters (presents, requests, credit stalls,
  current credits, coalescing, last-present timestamp), (b) **render/allocation**
  counters (chrome redraws, layout passes, damage-bounded bytes written, full
  repaints, chrome-buffer high-water, live chrome-tile count), and (c) a
  **window model** snapshot (tiles, workspaces, floating/tiled/minimized counts).
  Readable with `ffx inspect`.
* **G2 — Per-frame timing histograms.** Expose, via Inspect exponential
  histograms, the per-phase frame timings the acceptance calls for:
  `layout_ns`, `raster_ns`, and the end-to-end `input_to_present_ns` latency
  (the dirtying input → the present that carried it to screen). Percentiles are
  derived by the reader from the histogram buckets.
* **G3 — `ffx trace` flow spanning input → raster → present.** Emit
  `camellia`-category trace events so a captured trace shows, per frame, a
  **duration** for each phase (`handle_input`, `layout_tiles`, `redraw_chrome`,
  `present`) and a **flow** that ties the originating input event to the present
  that displayed it — so jank is attributable to a phase (the acceptance).
* **G4 — Zero idle cost.** Instrumentation must not defeat the idle-to-0-fps /
  0-wakeups property the whole present pipeline is built on: **no sampling
  timer**; counters mutate only when the WM already does work; trace macros are
  no-ops when tracing is not running. An idle WM stays at 0 presents/s and adds
  no wakeups.
* **G5 — Pure, unit-tested core.** The counting + histogram-bucketing + frame
  timeline logic lives in a **pure** module (`src/render/metrics.rs`, no FIDL, no
  Inspect, no Flatland), fully unit-tested off-device
  (`fx test camellia_wm_tests`), mirroring the A10 `PoolAccounting` pattern. The
  Inspect/trace layer is a thin adapter over it.
* **G6 — No new FIDL, minimal manifest change.** Stay within the four-protocol
  budget. Inspect needs no manifest change (`inspect/client.shard.cml` +
  `inspect/offer.shard.cml` are already included). Tracing needs only routing
  `fuchsia.tracing.provider.Registry` to the WM (one `use` + one session offer,
  both inside `//src/camellia`).

### Non-Goals

* **GPU / Scenic-internal timings.** Scenic's own render/compose time and vsync
  jitter are Scenic's diagnostics, not ours. We measure up to `Present()` and
  record the *predicted* vsync (from `future_presentation_infos`); actual
  scan-out latency is Scenic's trace, correlatable via the shared timeline but
  not published by us.
* **Rewiring the pipeline.** B7 is a *guard/observer*; it changes no
  layout/raster/present behavior. The only new mutation is funnelling existing
  counters through a metrics struct (§4). If instrumentation surfaces a defect,
  that is a new task.
* **Client-side pool metrics.** Already shipped in A10 for
  `winit_fuchsia_runtime`; not repeated here. The WM tree and the per-app trees
  are complementary (compositor view vs. per-app view).
* **A metrics/telemetry uploader, Cobalt, or historical retention.** Inspect is
  pulled on demand; long-term aggregation is out of scope.
* **Golden-screenshot / visual regression.** That is ROADMAP **B8**.

---

## 2. Architecture & Topology

### 2.1 Where the logic lives

`camellia_wm` is a **single-threaded** component: one `LocalExecutor`, one
`#[fuchsia::main]`, and a single ordered message loop
(`main.rs` — `while let Some(message) = internal_receiver.next().await { wm.handle_message(message) }`).
**Every** state change — input (`KeyEvent`, `PointerMove`, `PointerButton`,
`FocusChanged`), window lifecycle (`GraphicalPresenterPresentView`,
`ClientDied`), and credit replenishment (`FlatlandOnNextFrameBegin`) — funnels
through `handle_message`, and every present funnels through
`apply_present_decision`. This is the ideal instrumentation topology: **one
thread, one ordered sequence**, so a frame's input → layout → raster → present is
a linear causal chain with no cross-thread ordering to reconstruct (contrast the
client runtime's two-thread hop, A10 §2.2). A flow id opened at an input message
and closed at the present is unambiguous.

The Inspect tree is published **once, by the WM component** (unlike A10's
per-app trees), because the WM is the single compositor that sees all windows.

| File | Today | B7 addition |
|---|---|---|
| `src/render/metrics.rs` *(new)* | — | pure `WmMetrics` (counters), `FrameTimeline` (dirty→present latency state machine), `Histogram` (exponential bucketer). The unit-under-test. |
| `src/render/mod.rs` | `pub mod present; …` | `pub mod metrics;` |
| `src/wm.rs` | `handle_message`, `queue_present`, `apply_present_decision`, `layout_tiles`, `redraw_chrome` | hold `WmInspect` (Inspect adapter) + `WmMetrics`; bump counters at existing sites; `trace` duration/flow events; publish snapshot on change |
| `src/main.rs` | `#[fuchsia::main]` | publish the inspector + register the trace provider before the loop |
| `meta/camellia_wm.cml` | inspect shards present | add `use` of `fuchsia.tracing.provider.Registry` |
| `session/meta/camellia_session.cml` | routes WM deps | offer `fuchsia.tracing.provider.Registry` → `#camellia_wm` |
| `BUILD.gn` | deps | add inspect + trace crate deps |

### 2.2 Dataflow (instrumentation overlaid on the existing single-thread loop)

```
                       camellia_wm — single LocalExecutor, one message loop
   ┌──────────────────────────────────────────────────────────────────────────────┐
   │ handle_message(msg)         duration!("camellia","handle_message", kind=…)      │
   │                                                                                 │
   │  KeyEvent / PointerMove / PointerButton / FocusChanged / PresentView            │
   │      metrics.on_input(now)  ── FrameTimeline: if frame not open, open at `now`   │
   │      flow_begin(frame_seq)  ── ties this input to the eventual present           │
   │        │                                                                         │
   │        ▼  (a state change dirties the scene)                                     │
   │  layout_tiles()             duration!("camellia","layout_tiles")                 │
   │      metrics.on_layout(dt)  ── layout_ns histogram, layout_passes_total++        │
   │        │                                                                         │
   │  redraw_chrome() ─▶ chrome_surface.redraw + reconcile_chrome_tiles              │
   │                             duration!("camellia","redraw_chrome")                │
   │      metrics.on_raster(dt, bytes, full?)                                         │
   │        ── raster_ns histogram, chrome_bytes_written_total += bytes (B2),         │
   │           chrome_full_repaints_total += full?, chrome_buffer_high_water = max    │
   │        │                                                                         │
   │  queue_present() ─▶ present_sched.request()                                     │
   │      metrics.on_present_request(stall?)  present_requests_total++,               │
   │                                          present_stalls_total += stall?          │
   │        │                                                                         │
   │  OnNextFrameBegin(credits, predicted vsync) ─▶ present_sched.on_credits         │
   │      metrics.on_credits(credits)  present_credits gauge                          │
   │        │                                                                         │
   │  apply_present_decision(PresentNow{t}) ─▶ flatland.present()                    │
   │      metrics.on_present(now)  presents_total++, last_present_ns=now,             │
   │        FrameTimeline.close(now) ─▶ input_to_present_ns histogram (now − open)    │
   │      instant!("camellia","present", credits, bytes)  +  flow_end(frame_seq)      │
   └──────────────────────────────────────────────────────────────────────────────┘
                    Inspect VMO  ◀── WmInspect.sync(&metrics)  (pull by `ffx inspect`)
                    Trace buffer ◀── duration/instant/flow (no-op when tracing off)
```

The **only** state added is the `WmMetrics` struct and the Inspect handles, both
owned by the single-threaded `CamelliaWm`. No lock, no new task, no new thread.

### 2.3 The frame model (what "a frame" means for the histogram)

A **frame** is the interval from the **first dirtying event since the last
present** to the **present that carries it to screen**. Because the present
scheduler coalesces (B4) — many inputs within one vsync collapse into one present
— the timeline opens on the *first* dirty input and stays open (subsequent inputs
in the same window do **not** reset the open time), so `input_to_present_ns`
measures the **worst-case** latency the user perceives (the oldest un-presented
change), which is the number that matters for jank. On present, the timeline
closes, records the latency, and re-arms for the next frame. A present with no
pending dirty input (rare — e.g. a redundant credit) records nothing. This is the
pure `FrameTimeline` state machine (§4.2), directly unit-testable.

---

## 3. API & Protocol (FIDL) Design

**No new FIDL.** B7 adds no protocol; the four-protocol budget is untouched
(SHELL_ARCHITECTURE.md §3f). The "API" is the **Inspect hierarchy** the WM
publishes and the **trace event vocabulary** it emits.

### 3.1 Inspect hierarchy (the observability contract)

```
root:
  present_pipeline:
    presents_total:               uint  # apply_present_decision → Flatland.Present() succeeded
    present_requests_total:       uint  # queue_present() calls (redraw/layout/pointer paths)
    present_stalls_total:         uint  # request found no credit → coalesced (B4 "stalls ≈ 0")
    present_credits:              uint  # current Scenic credits (gauge)
    needs_present:                uint  # 0/1 — a present is owed, awaiting a credit
    last_present_monotonic_ns:    int   # zx::MonotonicInstant of last present, 0 if none
  render:
    layout_passes_total:          uint  # layout_tiles() calls
    chrome_redraws_total:         uint  # redraw_chrome() calls
    chrome_bytes_written_total:   uint  # damage-bounded VMO bytes copied (B2 metric)
    chrome_full_repaints_total:   uint  # redraws that did a full-surface copy (palette/rebuild)
    chrome_buffer_high_water:     uint  # max chrome BufferRing in-use (B1 leak sentinel, ≤3)
    chrome_tiles:                 uint  # live per-window chrome tiles (gauge, B3)
  windows:
    tiles:                        uint  # live child views (gauge)
    floating:                     uint  # windows in Floating mode (active workspace)
    tiled:                        uint  # windows in Tiled mode (active workspace)
    minimized:                    uint  # A6 minimized windows
    workspaces:                   uint  # A9 workspace count
    active_workspace:             uint  # A9 active index
  frame_timing:
    input_to_present_ns:          exp-histogram  # first-dirty-input → present latency
    layout_ns:                    exp-histogram  # per layout_tiles() duration
    raster_ns:                    exp-histogram  # per redraw_chrome() duration
```

The three histograms are `UintExponentialHistogram`s (floor 1 µs, step ×2, ~24
buckets → 1 µs … ~16 s), covering the sub-ms common case and long-tail jank with
one shape. The reader derives p50/p95/p99; the runtime stores only bucket counts
(no per-sample retention, no allocation storm).

### 3.2 Invariants the schema makes checkable

* **Coalescing (B4):** `present_requests_total ≥ presents_total` always; the
  ratio `presents_total / present_requests_total` is the coalescing efficiency
  (a drag burst drives it well below 1). `present_stalls_total` ≈ 0 under normal
  (one-request-per-frame) use is the B4 acceptance.
* **Damage (B2):** `chrome_bytes_written_total` grows by the *damage-bounded*
  amount per redraw; a focus flick advances it by ~two title-bar strips, not a
  full-screen ~8 MB (the B2 >10× win, now a running number instead of a one-off
  test).
* **Buffer boundedness (B1):** `chrome_buffer_high_water ≤ CHROME_BUFFER_COUNT
  (3)` always — the same leak sentinel A10 proved on the client pool, here for
  the WM chrome ring.
* **Idle:** with no input, `presents_total`, `*_passes_total`, and every
  histogram stop advancing; `last_present_monotonic_ns` goes stale (→ 0
  presents/s derived by the reader). This is the observable form of the B10/A10
  idle-to-0-fps property, now for the WM.
* **Latency:** `input_to_present_ns` p95 is the headline "does it feel smooth"
  number; a regression that adds a render round-trip shows as the p95 bucket
  climbing past one vsync (~16 ms).

Rates are **not** stored — derived by the reader from two samples (as in A10
§4.4), keeping the WM wake-free at idle (G4).

### 3.3 Trace event vocabulary (`camellia` category)

| Event | Kind | Args | Emitted at |
|---|---|---|---|
| `handle_message` | duration | `kind` (message variant) | around `handle_message` body |
| `layout_tiles` | duration | `windows` (count) | around `layout_tiles()` |
| `redraw_chrome` | duration | `bytes`, `full` | around `redraw_chrome()` |
| `present` | instant | `credits`, `bytes`, `requested_time_ns` | successful `Flatland.Present()` |
| `frame` | flow (begin→end) | `frame_seq` | begin at first-dirty input, end at present |

The **flow** is what satisfies "spanning input → raster → present": Perfetto/
`ffx trace` draws an arrow from the input `handle_message` slice to the `present`
instant, through the `layout_tiles`/`redraw_chrome` slices, so a janky frame's
cost is visibly attributed to a phase. Trace macros compile to a cheap enabled-
check + no-op when no trace session is active (G4).

---

## 4. Detailed Design

### 4.1 `WmMetrics` — the pure counter core

```rust
// src/render/metrics.rs  (no FIDL / Inspect / Flatland — the unit under test)
#[derive(Debug, Default, Clone)]
pub struct WmMetrics {
    // present_pipeline
    pub presents_total: u64,
    pub present_requests_total: u64,
    pub present_stalls_total: u64,
    pub present_credits: u32,
    pub needs_present: bool,
    pub last_present_monotonic_ns: i64,
    // render
    pub layout_passes_total: u64,
    pub chrome_redraws_total: u64,
    pub chrome_bytes_written_total: u64,
    pub chrome_full_repaints_total: u64,
    pub chrome_buffer_high_water: u64,
    pub chrome_tiles: u64,
    // frame timeline + histograms
    pub timeline: FrameTimeline,
    pub input_to_present_ns: Histogram,
    pub layout_ns: Histogram,
    pub raster_ns: Histogram,
}
```

Mutators mirror the existing WM sites (each is a couple of integer stores):

```rust
impl WmMetrics {
    pub fn on_input(&mut self, now_ns: i64)               // timeline.mark_dirty(now)
    pub fn on_layout(&mut self, dur_ns: i64, windows: u64)// layout_passes++, layout_ns.record
    pub fn on_raster(&mut self, dur_ns: i64, bytes: u64, full: bool, high_water: u64)
    pub fn on_present_request(&mut self, stalled: bool)   // requests++, stalls += stalled
    pub fn on_credits(&mut self, credits: u32)            // present_credits = credits
    pub fn on_present(&mut self, now_ns: i64) -> Option<i64> // presents++, last=now, timeline.close→latency
}
```

`on_present` returns the closed frame's latency (or `None` if no dirty input was
pending) so the caller records it into `input_to_present_ns` — keeping the
histogram write in the pure struct and the return value assertable in tests.

Because `WmMetrics` is pure and `Clone`, it is trivially snapshot-testable and is
the exact analog of A10's `PoolAccounting`.

### 4.2 `FrameTimeline` — the dirty→present latency state machine

```rust
#[derive(Debug, Default, Clone)]
pub struct FrameTimeline { frame_open_ns: Option<i64>, seq: u64 }

impl FrameTimeline {
    /// First dirtying input since the last present opens the frame; later
    /// inputs in the same frame do NOT move the open time (worst-case latency).
    pub fn mark_dirty(&mut self, now_ns: i64) -> u64 {
        if self.frame_open_ns.is_none() { self.frame_open_ns = Some(now_ns); }
        self.seq                         // flow id for this frame
    }
    /// A present closes the open frame; returns its latency, or None if the
    /// present carried no pending input (redundant present).
    pub fn close(&mut self, now_ns: i64) -> Option<i64> {
        let open = self.frame_open_ns.take()?;
        self.seq += 1;
        Some((now_ns - open).max(0))
    }
    pub fn current_seq(&self) -> u64 { self.seq }
}
```

This is the pure heart of the "per-frame timing" ask and the single most
valuable test target: feed it interleaved `mark_dirty`/`close` sequences and
assert the recorded latency equals `present − first_dirty`, that redundant
presents record nothing, and that `seq` advances once per closed frame (matching
the trace flow ids).

### 4.3 `Histogram` — pure exponential bucketer

```rust
#[derive(Debug, Clone)]
pub struct Histogram { floor_ns: i64, buckets: Vec<u64> } // step ×2

impl Histogram {
    pub fn new() -> Self { Self { floor_ns: 1_000, buckets: vec![0; 24] } }
    pub fn record(&mut self, ns: i64) { self.buckets[self.bucket_index(ns)] += 1; }
    fn bucket_index(&self, ns: i64) -> usize { /* log2((ns/floor).max(1)) clamped */ }
    pub fn buckets(&self) -> &[u64] { &self.buckets }
}
```

Kept pure so `bucket_index` (the only non-trivial arithmetic) is unit-tested
against known boundaries (floor, floor×2, huge, negative→bucket 0). The Inspect
adapter mirrors `buckets()` into a matching `UintExponentialHistogram` **or**,
simpler and dependency-free, into an array of `UintProperty` children — decided
at wiring time based on which Inspect histogram API is cleanest in-tree
(verified against `//src/lib/diagnostics/inspect/rust` before use, per CLAUDE.md;
fall back to child-property buckets if the histogram builder's signature is not a
clean fit).

### 4.4 `WmInspect` — the thin Inspect adapter

Holds the `fuchsia_inspect` node/property handles for the tree in §3.1 and a
single `sync(&WmMetrics)` that mirrors the pure struct into them. Called after
any handler that mutated metrics (cheap: a handful of atomic stores; no
allocation — handles are preallocated). No behavior depends on Inspect; if
`InspectSink` is unrouted, `publish` degrades gracefully and the WM runs
unchanged (same contract as A10).

`sync` is a **mirror**, not a source of truth, so the WM never reads back from
Inspect — the pure `WmMetrics` is authoritative and testable in isolation.

### 4.5 Publishing + trace provider (`main.rs`)

Before the message loop (single executor, so this is straightforward — no
second-executor gotcha):

```rust
let inspector = fuchsia_inspect::component::inspector();
let _inspect_publish =
    inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
fuchsia_trace_provider::trace_provider_create_with_fdio();
// WmInspect::new(inspector.root()) handed into CamelliaWm::new.
```

The `_inspect_publish` guard is kept alive for the process lifetime (dropping it
stops serving `InspectSink`). Deps added to `BUILD.gn` (all verified in-tree,
same set A10 added to the runtime): `//src/lib/diagnostics/inspect/rust`,
`//src/lib/diagnostics/inspect/runtime/rust`, `//src/lib/trace/rust:trace`,
`//src/lib/trace/rust:trace-provider`.

### 4.6 Idle cost is zero (G4), by construction

* **No sampler.** Rates are reader-derived (§3.2); the WM never wakes to sample.
* **Counters mutate only inside handlers** the WM already runs; an idle WM runs
  no handlers → no counter writes, no Inspect writes.
* **Trace macros** are a branch-and-return when no session is active.
* **Histograms** are fixed-size `Vec<u64>` allocated once at startup; `record`
  is an index + increment. No per-frame allocation (DEVELOPMENT_RECIPE.md "no
  allocation storms").

---

## 5. Testing Strategy

Mirrors A10's two tiers: Tier 1 (pure off-device unit tests — the real,
CI-runnable guard) and Tier 2 (on-device `ffx inspect` / `ffx trace`
verification).

### 5.1 Tier 1 — off-device unit tests (`src/render/metrics.rs`, must-have)

`camellia_wm/BUILD.gn` already has `with_unit_tests = true` and a
`camellia_wm_tests` package, so these run under `fx test camellia_wm_tests`
alongside the layout/render suites:

1. **`FrameTimeline` latency correctness.** `mark_dirty(100); close(400)` →
   `Some(300)`; a second `mark_dirty` before the close does **not** move the open
   time (worst-case); `close` with no open frame → `None`; `seq` advances exactly
   once per closed frame.
2. **Coalesced burst.** `mark_dirty` × N within one frame then one `close`
   records exactly one latency = `present − first_dirty`, modelling the B4
   drag-coalescing case.
3. **`Histogram::bucket_index` boundaries.** floor, floor×2⁻ⁿ, exact powers,
   above-max clamp, and `ns ≤ 0 → bucket 0`; total count == number of `record`s.
4. **`WmMetrics` counter bookkeeping.** A scripted frame
   (`on_input → on_layout → on_raster → on_present_request → on_credits →
   on_present`) leaves `presents_total == 1`, `layout_passes_total == 1`,
   `chrome_bytes_written_total == bytes`, `present_stalls_total` reflecting the
   stall flag, and one sample in each histogram; `on_present` returns the
   expected latency.
5. **Coalescing invariant.** Over a randomized op sequence,
   `present_requests_total ≥ presents_total` and
   `chrome_buffer_high_water ≤ CHROME_BUFFER_COUNT` always hold (the analog of
   A10's randomized invariant sweep).

Pure Rust, no Fuchsia deps, milliseconds — the durable guard.

### 5.2 Tier 2 — on-device verification (`ffx inspect` / `ffx trace`)

Operator checklist (verified commands in §9), run after
`ffx session launch …camellia_session…` + `ffx session add … cosmic_hello`:

| B7 acceptance | Check |
|---|---|
| Inspect exposes per-frame timing + allocation counters | `ffx inspect show 'core/*/camellia_wm'` shows the §3.1 tree; `frame_timing.*` histograms populate under interaction; `render.chrome_bytes_written_total` advances by damage-bounded amounts on a focus flick, not full-screen |
| idle → 0 presents/s | sample `presents_total` twice ~1 s apart untouched → `delta == 0`; `last_present_monotonic_ns` stale |
| input → present | walk focus / drag a window → `presents_total`, `layout_passes_total`, `input_to_present_ns` count advance |
| `ffx trace` spans input → raster → present | `ffx trace start --categories camellia --duration 5` while interacting → the trace shows `handle_message`/`layout_tiles`/`redraw_chrome`/`present` slices and the `frame` flow arrow from input to present |
| coalescing (B4) | during a drag, `present_requests_total` climbs much faster than `presents_total`; `present_stalls_total` stays low |

Tier 2 complements, not replaces, Tier 1.

---

## 6. Performance Impact Assessment

* **Idle:** zero (§4.6) — no sampler, no wakeups; idle stays at 0 presents/s.
* **Active:** per frame, a handful of integer stores + one Inspect `sync` (a
  bounded set of atomic writes) + histogram index-increments. Negligible against
  the damage-bounded VMO copy that dominates a redraw. **No heap allocation on
  the frame path** (handles + histogram buffers are preallocated).
* **Memory:** one small Inspect VMO for the WM component (a few KiB); three
  fixed 24-bucket histograms.
* **IPC:** none added on the frame path — Inspect is pulled by `ffx inspect` on
  demand; the trace provider only serializes when a session is active.
* **Locking:** none — single-threaded WM; metrics live in `CamelliaWm`.

## 7. Security Threat Model & Sandboxing

* **Capabilities.** Inspect: no change (`inspect/client.shard.cml` +
  `inspect/offer.shard.cml` already included). Tracing: add **one** `use` of
  `fuchsia.tracing.provider.Registry` to `camellia_wm.cml` and **one** matching
  `offer` from `parent` → `#camellia_wm` in the session (the session already
  offers it to other children, so the capability is in-scope). Least-privilege
  preserved; both edits are inside `//src/camellia` (no third-party re-bless).
* **Information exposure.** Inspect/trace publish only aggregate pipeline health
  (counts, timings, buffer occupancy, window counts). **No window content, no
  key contents, no titles, no PII.** The trace `kind` arg is the message-variant
  name (`KeyEvent`, `PointerMove`, …), never the payload.
* **Input isolation unchanged.** B7 observes; it adds no input path and no way
  for a client to reach another's events. Trace-provider registration is
  standard and read-only from the WM's side.

---

## 8. Implementation Plan (sequenced, each step builds green)

1. **Pure core.** Add `src/render/metrics.rs` (`WmMetrics`, `FrameTimeline`,
   `Histogram`) + `pub mod metrics;` in `render/mod.rs`; write the Tier-1 tests
   (§5.1). `fx test camellia_wm_tests` green before any wiring.
2. **BUILD + manifest.** Add the four inspect/trace deps to `BUILD.gn`; add the
   tracing `use` to `camellia_wm.cml` and the session `offer`.
3. **Publish + provider.** `main.rs`: publish the inspector, register the trace
   provider, construct `WmInspect`, hand it + `WmMetrics` into `CamelliaWm`.
4. **Wire counters + `sync`.** Bump `WmMetrics` at the existing sites in
   `handle_message` / `layout_tiles` / `redraw_chrome` / `queue_present` /
   `apply_present_decision` / the `OnNextFrameBegin` handler; call
   `WmInspect::sync` after mutating handlers. Read `chrome_bytes_written` /
   `high_water` from the existing B1/B2 render engine (`chrome_surface`).
5. **Trace events.** Add the §3.3 `duration!`/`instant!`/`flow` macros at the
   same seams (reuse the pointer path's `trace_flow_id` where present).
6. **Verify on FEMU + doc.** Run the §9 checklist; capture a trace; update this
   doc's status and mark ROADMAP B7 done (dropping the "partial").

## 9. Operator guide (to verify on FEMU)

```bash
# Build.
cd $FUCHSIA_DIR && fx build

# Off-device guard (the standing Tier-1 test).
fx test camellia_wm_tests

# Launch the WM session, add an app.
ffx session launch fuchsia-pkg://fuchsia.com/camellia_session#meta/camellia_session.cm
ffx session add fuchsia-pkg://fuchsia.com/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm --name cosmic_hello

# Read the WM Inspect tree.
ffx inspect list | grep camellia_wm
ffx inspect show 'core/*/camellia_wm'

# Idle → 0 presents/s: dump twice ~1 s apart, presents_total unchanged.
watch -n1 "ffx inspect show 'core/*/camellia_wm' | grep -E 'presents_total|last_present|input_to_present'"

# Trace the input → raster → present flow (interact during the 5 s).
ffx trace start --categories camellia --duration 5
```

Expected: the §3.1 hierarchy under `ffx inspect`; `presents_total` /
`layout_passes_total` / `input_to_present_ns` advancing only under interaction
and frozen at idle; and, in the trace, `handle_message` → `layout_tiles` →
`redraw_chrome` → `present` slices with a `frame` flow arrow from the originating
input to the present.

## 10. Alternatives considered

* **1 Hz `presents_per_sec` sampler.** Rejected — a periodic wake defeats
  idle-to-0-wakeups (§4.6). Derive rates in the reader (A10 §4.4 precedent).
* **Per-app-only metrics (rely on A10).** Rejected — the client trees see each
  app's *own* pool, not the compositor's layout/raster/present or the whole
  window set; jank in the WM (a full-screen repaint regression, a credit stall)
  is invisible from an app. The WM is the one place that sees every window.
* **Store raw per-frame latency samples.** Rejected — unbounded memory + an
  allocation storm. Exponential histograms give p50/p95/p99 with fixed memory.
* **A separate metrics/diagnostics component.** Rejected — the WM is a single
  component and the natural, correctly-scoped publisher; a sidecar would need a
  new FIDL to ship it the numbers (budget violation) and add IPC on the frame
  path.
* **Reuse Scenic's frame trace only.** Rejected as insufficient — Scenic's trace
  shows compose/scan-out but not *our* input→layout→raster attribution; we need
  the WM-side phases to blame jank on a phase (the acceptance). The two
  timelines correlate on the shared clock.
