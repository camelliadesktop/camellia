# H6 — Performance-regression suite (perf goldens)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic H, **H6**. Depends: B7 + A10
(done — the instruments), B8 (shared driver,
[b8_golden_screenshots.md](b8_golden_screenshots.md)). B8 catches pixel
regressions; H6 catches frame-time/bytes/stall regressions with the same
scenario machinery.

## 1. Goals & Non-Goals

**Goals**

- Scripted scenarios with **recorded numeric baselines** per target
  (FEMU; NUC once H0a lands): p95 frame-time (`input_to_present_ns`),
  bytes written (`chrome_bytes_written_total` rate), present stalls,
  full-repaint counts, buffer high-water — failing the suite when a
  scenario regresses beyond tolerance.
- A deliberate-regression check proves the suite's teeth (disabling the B2
  damage bound must fail it).
- One driver, three consumers: H6 metrics, B8 pixels, B13/B16b A/Bs — the
  scenario definitions are shared infrastructure.

**Non-Goals**

- Not a profiler and not hardware certification (H0 owns the go/no-go
  reading; H1 owns the interactive frame-budget QA). No client-app
  instrumentation changes — the A10/B7 trees as shipped are the contract.

## 2. Architecture

```
testing/perf/perf_test.py  (host; shares scenario runner + settling logic
with B8's golden_test.py — one `scenario.py` module, two front-ends)

scenario file (testing/perf/scenarios.toml) — per scenario:
  setup:   apps (+ --name), pre-keys, settle (presents_total freeze — the
           A10-derived signal, as in B8 §2)
  drive:   scripted input phase — a T3 `steps` list (wm-ctl input via
           waits.run_input), repeated for a fixed wall duration (30 s
           default). (Originally: the A10 soak hook or `ffx input`; see §5.)
  collect: ffx inspect snapshots (WM tree + per-app A10 trees) BEFORE and
           AFTER drive; optional ffx trace capture for flow metrics

metrics.py: snapshot deltas → the metric set:
  p50/p95/p99 input_to_present (WM histogram buckets → interpolated
    percentiles — pure math over the B7 exponential buckets)
  chrome_bytes_written / s,  chrome_full_repaints,  present_stalls,
  present_frame_gated (new counter from the B4 §7.6 frame gate — a pacing
    signal, never a failure), layout_ns & raster_ns p95,
  chrome_buffer_high_water, in_use_high_water,
  liveness_violations (must be 0 — B23a/b as a standing gate)

baselines/<target>/<scenario>.json: recorded numbers + tolerances
  default tolerance: ratio bands — fail if p95 latency > 1.15× baseline,
  bytes/s > 1.20×, stalls/violations > baseline+0 (absolute), high-water
  > baseline (absolute); tunable per metric per scenario in the file
verdict: per-scenario PASS/FAIL table + a diff report artifact;
  --update-baseline <scenario> re-records (reviewed like a golden)
```

**Scenario set v1** (mirrors B4 §6.2 + the C/D quality bar):
`idle` (60 s, **no focused text field** — everything must freeze: presents,
bytes, violations; the qualifier is the A11 caret-blink finding — a focused
`text_input` legitimately presents forever, so the idle scenario blurs
focus in setup; a dedicated `caret_blink` scenario joins post-B17 with
bytes/s as its gating metric, since the blink is B17's clearest win),
`focus_flick` (Mod+J/L alternating), `drag_move` (a T3 `drag` step), `drag_resize`, `workspace_flip` (Mod+1/2),
`launch_storm` (add/close ×10 — A5 composed), and post-D2:
`open_close_anim` (animation cost scenario, gated on D-epic landing).

## 3. Design decisions

1. **Percentiles from the B7 histogram buckets**, not raw traces —
   Inspect-only collection keeps runs cheap and non-invasive; traces are
   an optional deep-dive artifact, not the gating path.
2. **Ratio tolerances, per-target baselines:** FEMU numbers gate FEMU;
   NUC numbers gate NUC — never cross-compare (SwiftShader ≠ Iris Xe).
   A target without a recorded baseline SKIPs (with a nag), so the suite
   can land before H0a completes.
3. **Determinism budget:** each scenario runs its drive phase 3× in one
   invocation; the *median* of each metric gates. Recorded run-to-run
   spread in the baseline file; a metric whose spread exceeds its
   tolerance band is flagged unusable at record time (forces fixing the
   scenario, not loosening the gate).
4. **Zero-tolerance channels are regime-scoped (amended per B4 §7.3,
   2026-07-26).** Liveness violations and high-water growth are absolute
   zero everywhere. **Stalls are zero-tolerance only in unsaturated/idle
   scenarios** — under saturation (drag scenarios) a stall is backpressure
   working, so saturating scenarios gate stalls as a *bounded ratio*
   (recorded baseline, ratio tolerance like any perf metric) instead.
   `present_frame_gated` is never gated as a failure in any scenario.

## 4. API & Protocol / 5. Security

None — host tooling + existing Inspect. The only product-side dependency
is the A10 soak injection hook where `ffx`-level input synthesis falls
short (already a shipped, GN-gated mechanism). Security: none.

**Input is no longer a prerequisite (T7, 2026-10-23).** This section used
to record that the in-tree `input` tool was broken (`swipe`/`tap` panicked,
`keyevent` could not hold a modifier) and that no input could be synthesised
on FEMU at all, which blocked every drive phase below. Epic T removed the
blocker without touching `//src/ui/tools/input`:

- **T0/T1** put `fuchsia.ui.test.input.Registry` in the product and gave
  `wm-ctl input` a script language (`chord`, `drag`, `down`/`up`, `type`,
  ...) whose virtual keyboard holds modifiers -- so `focus_flick`,
  `drag_move`, `drag_resize` and `workspace_flip` are all scriptable.
- **T2** made the waits exact: the WM publishes what it has *handled*
  (`input/mouse_*`, `keys_processed_total`, `render/transitions_active`,
  `windows/by_id/*`), and `testing/golden/waits.py` waits on it with no
  sleeps -- which is also the right settle signal around a drive phase.
- **T3** is the scenario runner this design wanted to share: a drive phase
  is a `steps` list in the same TOML (`testing/golden/scenarios.toml`), and
  `drag = [x0, y0, x1, y1, moves, ms]` paces a drag the way a hand does.

So the drive phase is a T3 step list with a repeat count, and `perf_test.py`
can reuse `golden_test.run_step` and `waits` directly. What remains is H6
itself: the metrics, the baselines and the teeth checks.

## 6. Automated testing instructions

Self-tests (host, `python3 -m pytest testing/perf/`):

1. Percentile math: synthetic exponential-bucket histograms with known
   distributions → p50/p95/p99 within interpolation error; bucket-edge
   cases.
2. Verdict engine: crafted before/after snapshot pairs exercising each
   tolerance type (ratio pass/fail, absolute channels, missing-baseline
   SKIP, spread-flagging at record time).
3. Snapshot-delta parsing against checked-in `ffx inspect` JSON fixtures
   (schema drift in B7 breaks loudly here, not silently in a nightly).

Commissioning procedure (recorded here when run):

```bash
python3 src/camellia/testing/perf/perf_test.py --record --target femu
# review + commit baselines/femu/*.json
python3 src/camellia/testing/perf/perf_test.py            # green run
# teeth check: rebuild with the B2 damage bound disabled (one-line local
# revert) → focus_flick and drag_move MUST fail on bytes/s; restore.
# liveness-channel teeth check (free since B23a): rebuild with
# --args=camellia_wm_stall_injector=true and interact once → any scenario
# MUST fail on liveness_violations != 0; restore.
```

**Acceptance (ROADMAP_WM.md H6):** pytest suite green; FEMU baselines
recorded with usable spreads; the teeth check fails as expected and the
clean run passes reproducibly (3 consecutive invocations); `idle`'s
zero-channels hold. NUC baselines recorded when H0a lands, closing the
loop for H0's measurement leg.
