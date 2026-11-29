# Design Document: A10 — Input-to-repaint Liveness & Buffer-leak Guard (+ B7 Inspect slice)

Status: **DONE & VERIFIED on FEMU (2026-07-05)** — the B7 Inspect slice, the
pool-accounting funnel, the single trace marker, the Tier-1 off-device
auto-driver tests (`fx test winit_fuchsia_runtime_tests` PASSED), **and** the
Tier-2 feature-gated hands-off soak driver are all landed and green. The soak
ran the full ~4.5 min idle/burst schedule on FEMU and printed
`A10 soak: PASS — 30 cycles, peak high_water 3/pool, no leak, idle to 0 fps`.
Author date: 2026-07-05. Tracks ROADMAP **A10** and a thin, front-loaded slice of
ROADMAP **B7** (performance instrumentation).

See **§11 (Operator guide)** for the verified `fx test` / `ffx inspect` /
`ffx trace` / soak commands.

This document is the close-out of the B10.2–B10.6 present-pipeline work. Those six
fixes were root-caused and verified **by hand on FEMU** with no automated guard
(see [b10_present_pipeline_deadlock.md](b10_present_pipeline_deadlock.md)). The
next regression will silently reintroduce a frozen or blank window. A10 turns the
three invariants we currently eyeball —

1. any input-driven state change yields a presented frame,
2. a truly idle app falls to **0 presents/s**, and
3. the sysmem buffer pool never grows (every acquired buffer is presented or
   released),

— into **standing, tested** invariants. Because criteria (2) and (3) are
statements about runtime behavior we cannot currently *see*, A10 depends on
observability, so we pull a minimal slice of **B7** (Inspect counters:
presents, buffer-pool occupancy, acquire/release balance) as its foundation. The
senior principle: **stop verifying blind — instrument, then lock it in.**

---

## 1. Goals & Non-Goals

### Goals
* **G1 — Instrument the present pipeline (B7 slice).** Expose, via Inspect, the
  counters needed to *see* liveness and the buffer-leak class: cumulative
  presents, current/high-water buffer-pool occupancy, acquire vs. release
  balance, present credits, and the last-present timestamp. Readable with
  `ffx inspect`.
* **G2 — Standing off-device guard for the buffer-leak class.** A deterministic,
  CI-runnable unit test of the pool bookkeeping and the present-loop state
  machine that fails if any acquire path can leak (the exact class that caused the
  B10 deadlock — acquire-without-present with no release).
* **G3 — On-device liveness/soak guard.** A repeatable, mostly-automated FEMU
  soak that alternates idle and input bursts over minutes and asserts, from
  Inspect: bursts present frames, idle settles to 0 presents/s, pool occupancy
  returns to baseline each idle, and the high-water mark never exceeds the pool
  size.
* **G4 — Zero idle cost.** Instrumentation must not defeat the very property it
  measures: an idle app must still reach **0 presents/s and 0 wakeups**. No
  periodic sampling timer in the runtime (see §4.4).
* **G5 — No public API / protocol change.** Everything lives in
  `winit_fuchsia_runtime`; no new FIDL, no change to the `softbuffer` / `winit`
  client surface, no `.cml` capability additions beyond what
  `inspect/client.shard.cml` already routes.

### Non-Goals
* **Full B7.** The Fuchsia **tracing** half of B7 (`ffx trace` spans across
  input → raster → present, per-frame timeline) is *not* in this slice; only a
  single cheap present trace-instant is added as a seam (§4.5). Full trace-flow
  instrumentation, `camellia_wm`-side counters, and per-frame timing histograms
  remain ROADMAP B7.
* **WM-side instrumentation.** `camellia_wm`'s own chrome-surface metrics are
  future B7/B1 work. This slice is confined to the client runtime, where the B10
  bug lived.
* **Fixing new bugs.** A10 is a *guard*; it changes no present-pipeline behavior
  (beyond funnelling `in_use` mutations through counted helpers, §4.2). If the
  guard finds a defect, that is a new task.
* **GPU / rate histograms / percentile latency.** Deferred to full B7 / H-epic.

---

## 2. Architecture & Topology

### 2.1 Where the logic lives

`winit_fuchsia_runtime` is a **`rustc_library`** linked into each app binary
(`cosmic_hello_app`, `cosmic_gallery_app`, …); the *app* is the Fuchsia
component. Consequently the Inspect tree is **published per app component**, not
by a shared daemon — each running app exposes its own present-pipeline health
under its own component's `out/diagnostics`. This is the correct granularity:
the B10 bug was per-app (idle app starves its own pool), and comparing a
"stuck" app against a "healthy" one is exactly the diagnosis we did by hand.

All instrumentation is added inside three existing files; no new module is
strictly required, though a small `metrics.rs` is proposed to keep `lib.rs`
readable:

| File | Today | A10 addition |
|---|---|---|
| `src/surface.rs` | `FuchsiaSurface` pool, `acquire_next`, `in_use` flags | funnel every `in_use` transition through counted `mark_acquired` / `mark_released`; expose pool occupancy accounting (pure, unit-testable) |
| `src/lib.rs` | `run_runtime` present loop | publish the inspector in `bootstrap`; bump present / redraw / rebuild / supersede / obsolete counters at their existing sites |
| `src/metrics.rs` *(new)* | — | `Metrics` (Inspect node handles) + `PoolAccounting` (pure bookkeeping, the off-device guard's unit under test) |

### 2.2 Dataflow (instrumentation overlaid on the existing pipeline)

```
              winit main thread                         worker thread (LocalExecutor)
    ┌──────────────────────────────────┐      ┌───────────────────────────────────────────┐
    │ softbuffer provider cb           │      │ run_runtime present loop                    │
    │   surf.acquire_next()  ──────────┼──────┼─▶ [ACQUIRE]  mark_acquired(idx)             │
    │     in_use=true                  │      │      acquires++, in_use++, high_water=max   │
    │                                  │      │                                             │
    │ softbuffer present cb            │      │ Message::PresentFrame(req)                  │
    │   write_frame(idx, pixels)       │      │   pending_frame.replace ──▶ [RELEASE:super] │
    │   send PresentFrame(idx) ────────┼──────┼─▶   mark_released(old)  releases++, in_use--│
    └──────────────────────────────────┘      │                                             │
                                               │ present_direct() success ──▶ [PRESENT]      │
              Scenic                           │   presents_total++, last_present_ns=now,    │
    OnNextFrameBegin(credits, ─────────────────┼─▶ present_credits gauge                     │
       predicted vsync)                        │   trace_instant!("present")                 │
                                               │                                             │
    release-fence signalled ───────────────────┼─▶ Message::BufferReleased ──▶ [RELEASE:fence]│
                                               │   mark_released(idx) releases++, in_use--   │
                                               │                                             │
    ParentViewportWatcher.get_layout ──────────┼─▶ Message::Resize ──▶ FuchsiaSurface::new   │
                                               │   [REBUILD] surface_rebuilds++,             │
                                               │   flush residual in_use (see §4.3)          │
                                               └───────────────────────────────────────────┘
```

The **only** shared mutable pool state is behind the existing
`Arc<Mutex<FuchsiaSurface>>`; counters are updated under that same lock (or are
Inspect atomics), so no new synchronization is introduced. Both threads already
touch `in_use` under the mutex — §4.2 just routes those touches through methods
that also bump a counter.

---

## 3. API & Protocol (FIDL) Design

**No new FIDL.** A10 adds no protocol; it stays within the four-protocol budget
(SHELL_ARCHITECTURE.md §3f). The "API" is the **Inspect hierarchy** each app
publishes. `cosmic_hello_app.cml` already includes `inspect/client.shard.cml`
(verified), so `fuchsia.inspect.InspectSink` is routed and nothing in the
manifest changes.

### 3.1 Inspect hierarchy (the observability contract)

```
root:
  present_pipeline:
    presents_total:            uint   # successful present_direct() calls
    frames_superseded_total:   uint   # pending_frame replaced before present (coalesced)
    frames_dropped_obsolete_total: uint  # frame dropped: size != current surface (post-resize)
    redraws_injected_total:    uint   # RedrawRequested injected by the liveness loop
    surface_rebuilds_total:    uint   # FuchsiaSurface::new on Message::Resize
    present_credits:           uint   # current Scenic present credits (gauge)
    last_present_monotonic_ns: int    # zx::MonotonicInstant of the last successful present, 0 if none
    surface_needs_present:     uint   # 0/1 — liveness guard currently armed
  buffer_pool:
    pool_size:                 uint   # RENDER_BUFFER_COUNT (3) for the live surface
    in_use:                    uint   # currently reserved buffers (gauge)
    in_use_high_water:         uint   # max in_use ever observed (the leak sentinel)
    acquires_total:            uint   # cumulative mark_acquired
    releases_total:            uint   # cumulative mark_released (all reasons)
```

### 3.2 The invariants the schema makes checkable

* **Balance (leak guard):** `acquires_total - releases_total == in_use` at every
  observation (accounting for a rebuild flush, §4.3).
* **Boundedness:** `in_use <= pool_size` and `in_use_high_water <= pool_size`
  **always**. A high-water equal to `pool_size` that *persists* while
  `presents_total` is not advancing is the exact deadlock signature of B10.
* **Idle:** with no input, `presents_total` and `redraws_injected_total` stop
  advancing (→ 0 presents/s derived by the reader), and `in_use` settles to `1`
  (the on-screen frame — see the note below), not `0`.
* **Liveness:** each input burst advances `presents_total` and drives `in_use`
  through a bounded cycle back to its idle resting value.

> **Why idle `in_use` is `1`, not `0` (verified on FEMU 2026-07-05).**
> `present_direct` arms a buffer's release fence on the **next** present — it
> passes the *previous* buffer's fence as `release_fences`, then stashes a fresh
> fence for next time. So the buffer currently **on screen** is only released when
> a subsequent present happens; at idle none does, so exactly one buffer (the
> displayed frame) stays `in_use`. Releasing it would let the compositor's
> scanned-out frame be overwritten. So the healthy idle resting state is
> `in_use == 1`, `acquires - releases == 1`; a leak is `in_use` climbing and
> **staying `> 1`** with nothing in flight (the B10 signature is it pinned at
> `pool_size` while `presents_total` is frozen). The soak (§5.2/§11.6) asserts
> `in_use <= 1` at idle for this reason.

Rates (presents/sec) are **not** stored; the reader derives them by sampling a
cumulative counter twice (§4.4) — this keeps the runtime wake-free at idle (G4).

---

## 4. Detailed Design

### 4.1 Publishing the inspector

In `bootstrap()` (or early in `run_runtime`), before the winit loop:

```rust
let inspector = fuchsia_inspect::component::inspector();
inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
let metrics = Metrics::new(inspector.root());   // creates the two child nodes + properties
```

`Metrics` holds the `UintProperty` / `IntProperty` handles. It is cloned (cheap —
they are `Arc`-backed) into the surface accounting and the present loop. Deps to
add in `winit_fuchsia_runtime/BUILD.gn`:

* `//src/lib/diagnostics/inspect/rust` (`fuchsia_inspect`) — verified target/crate.
* `//src/lib/diagnostics/inspect/runtime/rust` (`inspect_runtime`) — verified
  target/crate; `publish` signature confirmed against in-tree callers
  (`bt-gap/src/main.rs:216`).

### 4.2 Funnel `in_use` through counted helpers (`PoolAccounting`)

Today `in_use` is mutated at four sites (verified line refs against
`src/lib.rs` / `src/surface.rs`):

| Transition | Site | Reason |
|---|---|---|
| `in_use = true`  | `surface.rs` `acquire_next` (~L126) | ACQUIRE |
| `in_use = false` | `lib.rs` `Message::BufferReleased` (~L258) | RELEASE (fence recycled) |
| `in_use = false` | `lib.rs` `Message::PresentFrame` supersede (~L275) | RELEASE (coalesced) |
| `in_use = false` | `lib.rs` obsolete-frame drop (~L335) | RELEASE (post-resize) |

Proposal: introduce a pure `PoolAccounting` struct owned by `FuchsiaSurface` (or
alongside it) that is the **single choke point** for these transitions:

```rust
pub struct PoolAccounting {
    pool_size: usize,
    in_use: usize,
    high_water: usize,
    acquires: u64,
    releases: u64,
}
impl PoolAccounting {
    fn mark_acquired(&mut self);        // in_use += 1; high_water = max; acquires += 1
    fn mark_released(&mut self);        // debug_assert!(in_use > 0); in_use -= 1; releases += 1
    fn flush_on_rebuild(&mut self);     // releases += in_use; in_use = 0  (see §4.3)
    fn invariant_holds(&self) -> bool;  // in_use == acquires - releases && in_use <= pool_size
}
```

Each mutator mirrors its value into the corresponding Inspect property. Because
this struct is **pure** (no FIDL, no Inspect), it is the unit under test in §5.1;
the Inspect mirroring is a thin adapter tested only on-device.

### 4.3 Surface rebuild is an intentional pool reset (the subtle case)

`Message::Resize` does `*surf = FuchsiaSurface::new(...)`, discarding the old
buffer collection **wholesale** — any buffers that were `in_use` in the old
generation are simply unmapped, never individually released. A naive
`acquires/releases` counter would therefore look permanently leaky across every
resize. The accounting handles this explicitly: on rebuild, `flush_on_rebuild()`
counts the residual `in_use` as released (they are, physically — the VMOs are
freed) and resets `in_use` to 0 for the new generation, while
`surface_rebuilds_total` records that a reset happened. The boundedness invariant
(`in_use <= pool_size`) is therefore *per generation*; the balance invariant
holds globally once rebuild flushes are included. This nuance is exactly where
B10.4's obsolete-frame path lives, so the guard must model it — see the §5.1
rebuild test.

### 4.4 Rates are derived by the reader, not sampled by the runtime (G4)

Inspect has no rate primitive. A background 1 Hz sampler computing
`presents_per_sec` would wake the worker executor every second — directly
defeating the idle-to-0-**wakeups** goal that B10 fought for. Instead we expose
**cumulative** `presents_total` + `last_present_monotonic_ns` and let the
consumer compute the rate:

* the §5.2 soak harness samples `presents_total` twice, 1 s apart, and asserts
  `delta == 0` at idle / `delta > 0` during a burst;
* an operator can eyeball `last_present_monotonic_ns` going stale (no advance =
  idle) directly in `ffx inspect`.

This keeps the runtime allocation-free and wake-free at idle. Documented as a
deliberate tradeoff so a future contributor does not "helpfully" add a sampler.

### 4.5 One tracing seam (cheap down-payment on full B7)

Add a single `trace_instant!` (category `camellia`) at the successful-present
site so a future `ffx trace` already sees present cadence without the full
input→raster→present flow instrumentation. This is optional to the slice and
gated behind the tracing crate already available via
`fuchsia.tracing.provider.Registry` (already in `cosmic_hello_app.cml`'s `use`).
If it risks scope creep, defer wholesale to B7 — the Inspect counters alone
satisfy A10's acceptance.

---

## 5. Testing Strategy — turning eyeballed fixes into a tested invariant

Two tiers. Tier 1 is the real regression guard (fast, deterministic, CI). Tier 2
proves the end-to-end behavior on device using the Tier-0 instrumentation.

### 5.1 Tier 1 — off-device unit tests (the standing guard, must-have)

`winit_fuchsia_runtime/BUILD.gn` currently sets `with_unit_tests = false`; flip
it on (or add a dedicated `rustc_test`) so `PoolAccounting` and a small
present-loop **state-machine model** are tested with `fx test`.

Tests (pure Rust, no Fuchsia deps):

1. **Balance invariant under all interleavings.** Drive `PoolAccounting` through
   randomized/exhaustive sequences of {acquire, present, supersede, obsolete-drop,
   fence-release, rebuild}; assert `invariant_holds()` after every step and that
   `in_use` never exceeds `pool_size`.
2. **The B10 deadlock repro is caught.** Model the *old* buggy path (acquire on
   every `buffer_mut` probe **without** a matching present/release) and assert the
   model reaches `in_use == pool_size` with `presents_total` stalled — i.e. the
   test would have gone red on the pre-B10 code. This is the concrete "lock it
   in" test.
3. **Idle returns to zero.** A cycle of `redraw → acquire → present → fence-release`
   leaves `in_use == 0` and, after the last cycle, no further acquires — modelling
   idle-to-0-fps.
4. **Rebuild flush.** After `flush_on_rebuild()` with residual `in_use > 0`,
   balance still holds and `in_use == 0` for the new generation.

**Model vs. device — the fence timing simplification.** The pure
`PresentLoopModel`'s `fence_release` releases a presented buffer immediately, so a
completed model cycle leaves `in_use == 0`. The **device** retains the on-screen
buffer until the *next* present (its fence is armed one present late — see the
§3.2 note), so the device's idle resting value is `in_use == 1`. The model
therefore guards the **balance and boundedness** invariants (never leaks, never
exceeds `pool_size`) — the actual B10 defect class — not the exact resting count;
the on-device `in_use <= 1` idle bound is checked by the soak (§5.2/§11.6).

These do not need FEMU and run in milliseconds; they are the durable guard the
B10 write-up called for.

### 5.2 Tier 2 — on-device liveness/soak (acceptance 1–3, mostly automated)

A soak harness that exercises the *real* pipeline and asserts via `ffx inspect`.
The hard part is driving input without a human; two options, recommend **(a)**:

* **(a) Feature-gated synthetic input driver (recommended).** A `cfg`/GN-feature
  `liveness_soak` build of the runtime spawns a task that injects **real winit
  key events** through the existing `winit_fuchsia::inject_window_event` API on a
  scripted schedule (e.g. `burst(200ms of keys) → idle(5s)`, repeated for
  minutes). This is faithful to the B10 failure mode — it pushes updates through
  the same subscription→model→redraw→present path the counter keys use — and
  needs **no host key synthesis**, sidestepping every documented FEMU input quirk
  (camellia_wm/README.md). The harness then just reads Inspect.
* **(b) Real input synthesis via `fuchsia.ui.test.input`.** More authentic
  (drives Scenic input), but its availability/behavior on `workbench_eng` is
  unverified and the emulator input pipeline is known-fragile. Keep as a
  follow-up once (a) proves the assertions; do not block A10 on it.

Harness assertions (per idle/burst cycle, over a multi-minute run):

| A10 acceptance | Inspect check |
|---|---|
| (1) input → present | during each burst, `presents_total` advances and `in_use` cycles > 0 then back to 0 |
| (2) idle → 0 presents/s | sample `presents_total` twice 1 s apart during idle → `delta == 0`; `last_present_monotonic_ns` stops advancing |
| (3) no pool growth / no stall | across the whole soak `in_use_high_water <= pool_size (3)`; `in_use <= 1` at the end of every idle window (the retained on-screen frame — see §3.2 note); `acquires_total - releases_total` stays bounded (never trends up) |

Delivered as a scripted checklist + an `ffx inspect --component <moniker> ...`
assertion script under `camellia_wm`/runtime test tooling, runnable after
`ffx session add cosmic_hello_app`. It complements, not replaces, Tier 1.

---

## 6. Performance Impact Assessment

* **Idle:** zero. No sampler task (§4.4); counters mutate only when the pipeline
  already does work. An idle app stays at 0 presents/s and 0 wakeups.
* **Active:** each present/acquire/release adds a handful of integer stores plus
  one Inspect atomic write per event — negligible against a `width*height*4`
  frame copy. No heap allocation on the hot path (counters are preallocated
  property handles). Honors DEVELOPMENT_RECIPE.md "no allocation storms."
* **Memory:** one small Inspect VMO per app component (default publish size),
  shared through blobfs-independent per-process mapping — a few KiB.
* **No extra IPC on the frame path.** Inspect is pulled by the reader
  (`ffx inspect`) on demand; the runtime does not push.
* **Locking:** counters ride the existing `Arc<Mutex<FuchsiaSurface>>`; no new
  lock, no added contention (mutations already occur under it).

## 7. Security Threat Model & Sandboxing

* **No new capabilities.** `inspect/client.shard.cml` (already in
  `cosmic_hello_app.cml`) provides `fuchsia.inspect.InspectSink`; A10 adds no
  `use`/`expose`/`offer`. Least-privilege preserved.
* **Information exposure.** Inspect publishes only aggregate pipeline health
  (counts, timestamps, buffer occupancy). No window content, no keystroke
  contents, no PII. A synthetic-input soak driver is **build-feature-gated** and
  never present in shipping app builds.
* **Input isolation unchanged.** The runtime remains the sole consumer of its own
  view's input; the soak driver injects into the app's *own* winit backend
  in-process, not into Scenic — it cannot reach another component's input.

---

## 8. Implementation Plan (sequenced, each step builds green)

1. **✓ DONE — B7 slice — publish + counters.** Added inspect + trace deps to
   `winit_fuchsia_runtime/BUILD.gn`
   (`//src/lib/diagnostics/inspect/rust`, `//src/lib/diagnostics/inspect/runtime/rust`,
   `//src/lib/trace/rust:trace`, `:trace-provider`); publish the inspector +
   register a trace provider at the top of `run_runtime`; `PresentMetrics` wires
   `presents_total`, `present_credits`, `last_present_monotonic_ns`,
   `surface_rebuilds_total`, `redraws_injected_total`, `frames_superseded_total`,
   `frames_dropped_obsolete_total`, `surface_needs_present` at their existing
   sites (`src/lib.rs`).
2. **✓ DONE — Pool accounting.** `PoolAccounting` (pure) lives in `src/metrics.rs`;
   `FuchsiaSurface` (`src/surface.rs`) holds it plus a `PoolInspect` handle.
   `acquire_next` and the release paths (`release_by_content_id` /
   `release_by_index`) funnel through it; `carry_over` + `flush_on_rebuild` carry
   cumulative counters across a resize rebuild. No present-pipeline behavior change.
3. **✓ DONE — Tier 1 tests.** `with_unit_tests = true`; `src/metrics.rs` holds the
   pure `PresentLoopModel` auto-driver + tests (steady cycle, coalesced bursts,
   rebuild flush, drop-obsolete, the **B10 leak-signature** repro, double-release,
   and a 100k-op randomized invariant sweep). Runs via
   `fx test winit_fuchsia_runtime_tests` (**PASSED on FEMU 2026-07-05**); wired
   into `//src/camellia:tests` and `developer_test_labels`.
4. **✓ DONE (impl) — Tier 2 soak.** Feature-gated hands-off driver landed in
   `src/soak.rs`, gated on the GN build arg `camellia_liveness_soak` (default
   off → absent from normal builds). When built with the arg, a launched app
   spawns a background task that injects real winit `Key::Character("=")`/`("-")`
   events (the exact B10 subscription path — no host key synthesis) on a scripted
   idle/burst schedule (~30 cycles, ~4.5 min), snapshots `PoolAccounting` after
   each phase, and logs a per-cycle line plus a final **PASS/FAIL**. All three
   A10 criteria are asserted from the accounting alone (burst → `acquires`
   advances = liveness; idle → `acquires` flat = 0 fps; `in_use <= 1` at idle with
   `high_water <= pool_size` = no leak). Run procedure in §11.6. **Verified on FEMU
   2026-07-05: `A10 soak: PASS — 30 cycles, peak high_water 3/pool, no leak, idle
   to 0 fps`.**
5. **✓ DONE — Docs.** A10 marked DONE in ROADMAP.md; this doc updated with the
   operator guide (§11). Remaining full-B7 work (tracing flow, WM counters, latency
   histograms) stays open under ROADMAP B7.

## 9. Acceptance (from ROADMAP A10) → how this design satisfies it

| A10 criterion | Satisfied by |
|---|---|
| (1) keyboard-only app repaints on every keypress, no mouse/resize | §5.2 burst check (`presents_total` advances per burst); §5.1 liveness model |
| (2) idle steady-state is 0 presents/s (observable via B7 tracing) | B7 slice `presents_total`/`last_present_monotonic_ns` (§3.1) + §5.2 idle check; the "observable" clause is the reason for the slice |
| (3) idle/burst soak over minutes → no sysmem pool growth, no present stall | `buffer_pool.in_use_high_water <= pool_size` + balance invariant (§3.2), asserted continuously in §5.2 and structurally in §5.1 |

## 10. Alternatives considered

* **1 Hz `presents_per_sec` sampler in the runtime.** Rejected — a periodic wake
  defeats idle-to-0-wakeups (§4.4). Derive rates in the reader instead.
* **On-device-only guard (no unit tests).** Rejected — the B10 defect was pure
  bookkeeping and is deterministically reproducible off-device; a FEMU-only guard
  is slow and flaky and would not run in CI. Tier 1 is the durable guard.
* **Host key synthesis for the soak.** Deferred — the documented FEMU input
  quirks (camellia_wm/README.md) make it fragile; the in-process
  synthetic winit-event driver is more faithful to the B10 path and quirk-free.
* **A separate metrics daemon.** Rejected — the runtime is a per-app library; the
  natural, correctly-scoped publisher is each app component.

---

## 11. Operator guide (verified commands, FEMU 2026-07-05)

### 11.1 Build

```bash
cd $FUCHSIA_DIR
fx build
```

### 11.2 Run the automated auto-driver unit tests (the standing leak guard)

```bash
fx test winit_fuchsia_runtime_tests
```

Runs the pure `PoolAccounting` / `PresentLoopModel` suite in `src/metrics.rs` —
including `b10_leak_signature_is_detectable` (the B10 regression) and
`randomized_operations_preserve_invariants` (100k random ops). Expect
`PASSED: 1`. Deterministic, no host input needed; safe for CI.

### 11.3 Read the live Inspect counters on FEMU

`fx serve` must be running. **Always pass `--name`** on `ffx session add` so the
element has a stable moniker segment you can target (without it the moniker is an
opaque auto-id and re-adds collide):

```bash
# Launch the counter app with an explicit element name.
ffx session add \
  fuchsia-pkg://fuchsia.com/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm \
  --name cosmic_hello

# Find the published Inspect moniker.
ffx inspect list | grep cosmic_hello

# Dump the whole tree (use the moniker printed above; glob also works).
ffx inspect show 'core/*/cosmic_hello'
```

Expected hierarchy (see §3.1): a `present_pipeline` node and a `buffer_pool` node.

### 11.4 Check the three A10 invariants by hand

* **Idle → 0 presents/s (acceptance 2):** with the app untouched, dump twice ~1 s
  apart — `presents_total` unchanged and `last_present_monotonic_ns` stale.
  ```bash
  watch -n1 "ffx inspect show 'core/*/cosmic_hello' | grep -E 'presents_total|in_use|last_present'"
  ```
* **Input → present (acceptance 1):** press `+`/`-` in FEMU, dump again →
  `presents_total` advanced.
* **No pool growth (acceptance 3):** `buffer_pool.in_use_high_water` stays **≤ 3**
  always; at idle `in_use` settles to **`1`** (the on-screen frame — see §3.2 note,
  *not* `0`) and `acquires_total − releases_total == in_use`. A pinned
  `in_use == 3` with `presents_total` frozen is the B10 deadlock signature; a
  slowly-climbing `in_use` that stays `> 1` at idle is a leak.

### 11.5 (Optional) Confirm the trace marker

```bash
ffx trace start --categories camellia --duration 5
# interact with the app during those 5 s
```

Look for `present` instant events (args `buffer_index`, `credits`) in the
resulting trace — the seam for the full B7 input→raster→present timeline.

### 11.6 Hands-off liveness/leak soak (Tier 2, `src/soak.rs`)

The soak is **off by default**. Enable it with the GN build arg, rebuild, then
launch a subscription-driven app (`cosmic_hello_app`) — it self-soaks and logs a
PASS/FAIL. No host key synthesis, so it is immune to the FEMU input quirks.

```bash
# Enable + build the soak driver.
cd $FUCHSIA_DIR
fx set workbench_eng.x64 --balanced \
  --with //src/lib/ui/carnelian:examples --with //examples \
  --with //src/ui/examples --with //src/camellia \
  --args=rust_cap_lints='"warn"' --args=camellia_liveness_soak=true --cargo-toml-gen
fx build

# (fx serve running.) Restart FEMU for a clean pool, then launch.
ffx session add \
  fuchsia-pkg://fuchsia.com/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm \
  --name cosmic_hello

# Watch the soak (starts ~3 s after launch; ~4.5 min total).
ffx log --filter cosmic_hello | grep "A10 soak"
```

Expected: `A10 soak: starting …`, one `cycle N/30: OK …` line per cycle, and
finally `A10 soak: PASS — 30 cycles, peak high_water N/pool, no leak, idle to 0
fps`. Any invariant violation logs an `ERROR` naming the failing criterion
(`LIVENESS FAIL` / `IDLE FAIL` / `BOUND FAIL` / `BALANCE FAIL` / `IDLE LEAK`) and
the run ends `FAIL`. Counters are also live in `ffx inspect` (§11.3) during the
run. **Turn it back off** by rebuilding without the arg (drop
`--args=camellia_liveness_soak=true`, or run `fx build` after removing the line
from `out/*/args.gn`).
</content>
</invoke>
