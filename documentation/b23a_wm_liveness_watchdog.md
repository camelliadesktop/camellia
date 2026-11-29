# B23a — Present-liveness watchdog (WM side)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic B remainder, **B23a**. Client
half: ROADMAP_LIBCOSMIC.md **B23b** (same invariant, `winit_fuchsia_runtime`).

## 1. Goals & Non-Goals

**Goals**

- Make the B10/B16 bug class — *"the pipeline went idle with dirty state
  undrawn"* — mechanically self-reporting in the WM, instead of discovered by
  eyeballing FEMU. The invariant: **dirty state pending + present credits
  available + no present for N frame periods** is always a bug.
- Detection only: WARN log (once per episode) + Inspect counter/flag, cheap
  enough to ship enabled in every build.

**Non-Goals**

- **No auto-recovery.** Forcing a present on violation would mask the
  scheduling bug exactly the way manual resizes masked B10. The watchdog
  reports; humans (and H6 CI) fix.
- Not a frame-time/jank monitor (that is B7's histograms + H6). The watchdog
  fires only on the *liveness* invariant, never on slowness.
- No timer wakeups — the A10 "idle stays wake-free / 0 presents/s" property
  must be preserved (see §3 decision 2).

## 2. Architecture & Topology

A pure, unit-testable state machine in the render core, fed from the two
places the message loop already touches on every relevant transition. No new
threads, no timers, no async.

```
                    camellia_wm message loop (wm.rs)
                                │
      queue_present()/apply_present_decision()      OnNextFrameBegin
      (dirty-state + decision sites)                (credit arrival site)
                │                                         │
                ▼                                         ▼
        ┌──────────────────────────────────────────────────────┐
        │   render::watchdog::LivenessWatchdog   (pure Rust)   │
        │                                                      │
        │   observe(WatchdogInput {                            │
        │     needs_present: bool,   // scheduler.needs_present()
        │     credits: u32,          // scheduler.credits()     │
        │     presents_total: u64,   // scheduler.presents()    │
        │     now_ns: i64,           // zx monotonic            │
        │   }) -> Option<Violation>                             │
        └──────────────┬───────────────────────────────────────┘
                       │ Violation { armed_at_ns, frames_late }
                       ▼
        WARN log (once/episode) + WmMetrics.liveness_violations_total
                       ▼
        WmInspect: root/present_pipeline/{liveness_violations_total,
                                          liveness_in_violation}
```

**State machine.** Three states: `Idle` (no dirty state), `Armed { since_ns,
presents_at_arm }` (dirty + credits + gate open), `Violated`. Transitions on
each `observe()`:

- `Idle → Armed` when `needs_present && credits > 0 &&
  !presented_this_frame` (records `now_ns`). **The frame-gate exclusion is
  load-bearing (B4 close-out, 2026-07-26):** after the §7.6 frame-gate fix,
  "dirty + credits banked + `presented_this_frame` set" is the scheduler
  *correctly pacing* — it holds until the next `OnNextFrameBegin`
  (`present_frame_gated_total` counts these), and on FEMU that signal
  arrives at ~90 ms median for full-screen scenes (B4 §7.7), which would
  eat half the violation window and false-trip under any saturated drag.
  Gated state is innocent; the watchdog arms only once the gate opens
  (`on_credits` cleared it) and a present *should* follow immediately.
- `Armed → Idle` when `presents_total` advanced (the present landed),
  `needs_present` cleared, or the frame gate closed again (a present
  landed and re-set it — covered by the first clause in practice).
- `Armed → Violated` when `now_ns - since_ns > N * FRAME_NS` with
  `presents_total` unmoved (`N = 10`, `FRAME_NS = 16_666_667`). Emits the
  `Violation` exactly once (log + counter); `liveness_in_violation` flag set.
- `Violated → Idle` on the next present (flag cleared; episode over).

**Why event-driven observation suffices (no timer):** a violation can only
*become observable to a user* when some later event (input, credit, layout)
enters the loop — and every such event calls `observe()`. A wedged-and-
untouched session reports on the first subsequent interaction, which is when
anyone would notice anyway. This keeps idle wake-free (A10 invariant).

## 3. Design decisions

1. **N = 10 frame periods (~166 ms).** Far above any legitimate
   credit-starved wait under load (credits return every frame), far below
   human-visible wedging. Constant in `watchdog.rs`, overridable in tests.
2. **No `fasync::Task` timers** — see above; preserves 0-wakeups idle.
3. **One violation per episode.** The counter measures *episodes*, not
   polls; re-arming requires a present or a clean dirty-state clear.
4. **Placement:** `camellia_wm/src/render/watchdog.rs`, sibling of
   `present.rs`/`metrics.rs`, following the B1–B7 pattern (pure decision core
   + thin `wm.rs` wiring), Fuchsia-free so it unit-tests off-device.

## 4. API & Protocol design

No FIDL. Additions to existing internal surfaces only:

- `WmMetrics`: `pub liveness_violations_total: u64`.
- `WmInspect` (`root/present_pipeline/`): `liveness_violations_total` (uint),
  `liveness_in_violation` (uint 0/1).
- One `fuchsia_trace::instant!("camellia", "liveness_violation", ...)` at the
  violation site so traces mark the episode.

## 5. Performance Impact Assessment

- `observe()` is O(1), branch-only, **zero heap allocations**; called on
  paths that already do more work (queue_present, OnNextFrameBegin).
- Zero IPC; zero added wakeups; Inspect properties are set only on state
  change, not per call.

## 6. Security Threat Model & Sandboxing

No new capabilities; `camellia_wm.cml` unchanged. The WARN log carries only
counters and timestamps (no window titles / user content). Inspect exposure
rides the existing diagnostics routing.

## 7. Automated testing instructions

Unit tests inline in `render/watchdog.rs` (pure, off-device), run via:

```bash
fx test camellia_wm_tests --test-filter watchdog
```

Required cases:

1. **Trip:** arm with dirty+credits, advance a fake clock past `N*FRAME_NS`
   with `presents_total` frozen → exactly one `Violation`; further `observe()`
   calls in the same episode emit none.
2. **Clear on present:** armed, then `presents_total` advances within the
   window → no violation, state back to `Idle`.
3. **Healthy idle never trips:** `needs_present = false` for any duration →
   no arm, no violation (the A10 0-fps steady state).
4. **Credit-starved wait is not a violation:** dirty with `credits == 0` for
   any duration → stays un-armed (that is B4's stall counter's job, not the
   watchdog's).
4b. **Frame-gated wait is not a violation:** dirty + credits > 0 +
   `presented_this_frame` set for any duration → stays un-armed (that is
   B4's `present_frame_gated_total` pacing, added by the §7.6 frame-gate
   fix); the FEMU-cadence case (90 ms+ signal gaps during a saturated drag)
   is the regression scenario to encode.
5. **Episode accounting:** two full trip→present cycles → counter == 2.
6. **Randomized sweep** (B1/A10 style): ≥100k random `observe()` inputs
   asserting: violations only ever fire from `Armed`, counter is monotonic,
   and `in_violation` ⇒ (`needs_present && credits > 0` at arm time).

**Deliberate-stall integration hook:** a `#[cfg(test)]`-gated (or
`camellia_wm` GN-arg-gated, A10-soak style) test path that swallows one
`apply_present_decision` — used once on FEMU to confirm the WARN + Inspect
flag appear end-to-end:

```bash
ffx inspect show core/session-manager/session:session/camellia_wm \
  --data root/present_pipeline | grep liveness
ffx log --filter camellia_wm dump | grep "liveness violation"
```

**Acceptance (ROADMAP_WM.md B23a):** the injected stall trips the counter on
FEMU; the full unit suite passes; 30 s of normal idle + normal drag load
shows `liveness_violations_total == 0`.

## 8. Close-out (landed 2026-07-26)

### 8.1 What landed

- `camellia_wm/src/render/watchdog.rs` — `LivenessWatchdog` /
  `WatchdogInput` / `Violation`, the three-state machine of §2, pure and
  Fuchsia-free. `VIOLATION_FRAMES = 10`, `FRAME_NS = 16_666_667`;
  `with_threshold_ns` for tests.
- `render/present.rs` — `PresentScheduler::presented_this_frame()` (the frame
  gate, needed for the §2 exclusion) and the injection hook
  `inject_dropped_present()`, compiled in only under `cfg(test)` or the
  `stall_injector` feature.
- `render/metrics.rs` — `WmMetrics::{liveness_violations_total,
  liveness_in_violation}` + `on_liveness_violation` /
  `set_liveness_in_violation`.
- `wm.rs` — `CamelliaWm::liveness` and `check_liveness()`, called on **both
  sides** of `handle_message_inner` inside the existing `handle_message`
  funnel; `WmInspect` publishes `root/present_pipeline/{liveness_violations_
  total, liveness_in_violation}`; a `liveness_violation` trace instant.
- `BUILD.gn` — `declare_args() { camellia_wm_stall_injector = false }`
  → feature `stall_injector` (A10-soak pattern), plus the new source.

### 8.2 One design amendment: observe on **both** sides of the handler

§2 said "every event calls `observe()`" without fixing *where* in the handler.
Observing only after the handler is provably blind: the swallowed present
leaves the pipeline dirty-funded-ungated, no `OnNextFrameBegin` follows (Scenic
only signals after a present), so the next observation comes from the next
input — and by then the handler has already issued the recovering present, so
`presents_total` has advanced and the episode is silently forgiven.

The fix is two O(1) observations per message:

- **pre-handler** — sees the pipeline as this event *found* it, so a present
  the handler is about to issue cannot retroactively excuse a stall that has
  already been pending for N frame periods. This is the call that reports.
- **post-handler** — arms (or clears) against the state the handler left, so
  `armed_at_ns` dates from the moment the pipeline became
  dirty-funded-ungated rather than from the next event.

Both are branch-only and allocation-free, so §5 is unaffected.

### 8.3 The injection hook is inside the scheduler, not `wm.rs`

The first-cut idea — have `apply_present_decision` skip the Flatland call —
does **not** reproduce the bug class: by then `begin_present` has already
cleared `needs_present` and closed the frame gate, so the pipeline looks
*clean* and the watchdog is right not to arm. The faithful injection is
`begin_present` returning `Defer` **without touching any state**, which is
exactly "the loop lost a present while dirty state was pending and fundable".
It costs one always-false branch in the non-injector build (`swallow_next_
present` is only settable behind the cfg).

### 8.4 Results

Unit suite: `fx test camellia_wm_tests` PASSED — 9 watchdog tests (all §7
cases including 4b's FEMU 90 ms-cadence regression and the 200k-observation
randomized sweep) plus `injected_dropped_present_leaves_the_scheduler_wedged`
in `present.rs`.

FEMU, normal build (`liveness_violations_total == 0` throughout):

| Scenario | requests | frame_gated | stalls | presents | violations |
|---|---|---|---|---|---|
| idle after launch + 1 window | 1 | 0 | 0 | 1 | 0 |
| burst: 4 concurrent window adds | 12 | 9 | 0 | 6 | 0 |
| 3 windows + 30 s idle | 3 | 0 | 0 | 3 | 0 |

The burst row is the one that matters for the §2 exclusion: 9 legitimately
frame-gated waits produced **zero** false positives.

FEMU, `--args=camellia_wm_stall_injector=true` — the swallowed present is
reported on the next interaction and the episode closes on the present after
it (`liveness_in_violation` back to 0, `liveness_violations_total = 1`,
`present_requests_total = 17` vs `presents_total = 16`):

```
WARN: stall_injector: swallowing the next present (B23a acceptance hook)
WARN: present-liveness violation (episode 1): dirty state pending with 5
      credit(s) and the frame gate open, but no present for 85 frame periods
      (1417 ms). presents_total=15
```

(85 frame periods rather than ~10 because the observation is event-driven:
the wedge is reported by the *first event after* it, which is when a user
would notice it — §2's "why no timer" property, visible in practice.)
