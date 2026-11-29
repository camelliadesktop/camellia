# B16b — Single-executor runtime spike

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B16b**.
Timeboxed **spike** — the deliverable is a measured verdict, not a landed
rework. Depends: B16a (closes the correctness bug first, so this is purely
about latency/structure), B7/A10 (the measuring instruments). Do last in
the CPU sequence.

## 1. Goals & Non-Goals

**Goals**

- Answer with numbers: does collapsing the two-thread architecture
  (winit main thread ↔ FIDL worker, bridged by mpsc hops) into one
  thread/executor reduce input-to-present latency enough to justify the
  rework? The structural claim ("saves up to a frame") is plausible and
  unproven — measure, don't assert.
- Produce the adopt/reject decision plus, if adopt, the incremental
  migration plan.

**Non-Goals**

- No production landing inside the spike. No changes to the B16a/B23b
  machinery (they must remain correct under both architectures — they are
  inputs to the comparison, not variables).

## 2. Architecture context (why this is a spike, not a task)

Verified constraints: `#[fuchsia::main]` owns a `LocalExecutor` on the main
thread; a second executor on that thread panics (a CLAUDE.md platform gotcha —
which is why the worker thread exists); winit's `run_app` is a blocking
loop that owns its thread. **But** the winit fork ships `pump_events`
(verified present in `winit_cosmic/winit/src/event_loop.rs`) — the escape
hatch: instead of surrendering the thread to `run_app`, the app's main
becomes an executor-driven loop that alternates:

```
single-thread design under test:
  LocalExecutor (main thread, the #[fuchsia::main] one) runs:
    loop {
      // 1. drain FIDL: Flatland events, input pumps, watchers — as
      //    ordinary tasks on THIS executor (no worker, no mpsc bridge)
      executor-poll until quiescent-or-budget;
      // 2. pump winit synchronously with a zero/short timeout:
      event_loop.pump_events(Some(ZERO), &mut app);   // dispatches
      //    injected events + RedrawRequested renders inline
      // 3. present_direct inline (same thread) when a frame was produced
    }
```

Open questions the spike must answer (each becomes a measurement or a
finding): Q1 — does cosmic/iced tolerate `pump_events` on Fuchsia (it is a
winit-supported mode, but libcosmic's runner calls `run_app`; the spike
drives iced through the lower-level API the way `iced_fuchsia`'s
`event_loop.rs` already does, or patches the cosmic runner behind a
feature)? Q2 — executor starvation: does a long raster inside step 2 delay
FIDL reads enough to matter (input latency regression risk — measure)?
Q3 — does the ordering simplification actually delete state (count the
B10.4/5/6/16a guard variables that become structurally unnecessary)?

## 3. Spike protocol

1. Branch: minimal single-thread variant of `run_runtime` behind a GN arg
   (`camellia_single_executor`), `cosmic_hello_app` + `cosmic_gallery_app`
   as the probes. No fork changes unless Q1 forces a cosmic-runner feature
   flag (bless if so).
2. Measure on FEMU (and NUC if H0a has landed — SwiftShader raster times
   distort Q2; note which device produced each number):
   - `input_to_present` p50/p95/p99 via the B7 flow + A10 counters, for
     (a) keypress→paint on hello, (b) drag/typing on gallery — baseline
     two-thread vs spike, ≥3 runs each;
   - B23b violations and A10 soak on the spike build (correctness
     regression tripwires);
   - CPU per frame (worker-thread elimination should show in
     `ffx profile` — record).
3. Verdict template: adopt iff p95 improves ≥ 4 ms (a quarter frame) with
   soak/liveness clean and Q2 shows no input-latency regression under
   continuous raster; else reject and record why (the two-thread design
   then stands as *the* architecture, and the B10.x guard set is its
   documented cost of doing business).

## 4. API / Protocol / Security

None during the spike (GN-arg-gated build variant). Adoption would be a
follow-on design doc with its own recipe cycle.

## 5. Automated testing instructions

The spike reuses the standing suites as its harness — that is the point of
having built them:

1. `fx test winit_fuchsia_runtime_tests` must pass on the spike build
   unchanged (`PresentLoopModel` and friends are architecture-agnostic pure
   models — if the spike needs to *change* a model invariant, that is a
   finding, not a test fix).
2. A10 soak (GN arg + `ffx log … | grep "A10 soak"` → PASS) on both builds.
3. B16a's rapid-keypress QA and B23b's zero-violations check on the spike
   build.
4. The §3.2 latency measurements, scripted via the H6 driver where it
   exists; raw numbers + trace files archived and summarized in §6.

## 6. Verdict

*Pending — measurements, Q1–Q3 findings, adopt/reject + rationale.*
