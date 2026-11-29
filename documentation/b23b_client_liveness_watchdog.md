# B23b — Present-liveness watchdog (client runtime)

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B23b**. Tiny;
lands with B16a (shares its invariant and tests). WM half:
[b23a_wm_liveness_watchdog.md](b23a_wm_liveness_watchdog.md) — same design,
different loop; §2 lists only the deltas.

## 1. Goals & Non-Goals

Identical to B23a §1: make "*pipeline idle with dirty state undrawn*"
self-reporting — WARN once per episode + Inspect counter. Detection only, no
auto-recovery, no timers (the A10 wake-free-idle property is the client's
headline invariant — the watchdog must not cost a wakeup).

## 2. Architecture — deltas from B23a

```
render/… n/a — lives in winit_fuchsia_runtime/src/metrics.rs beside
PoolAccounting (the existing pure-metrics home).

LivenessWatchdog::observe(WatchdogInput {
    dirty: bool,        // redraws_owed > 0 (B16a) || surface_needs_present
    frame_in_flight: bool,   // pending_frame.is_some()
    credits: u32,            // compositor.present_credits
    presents_total: u64,
    now_ns: i64,
}) -> Option<Violation>
```

- **Armed** when `dirty && !frame_in_flight && credits > 0` — the loop
  *should* be injecting a render (lib.rs:421 branch) and presenting; if
  `presents_total` doesn't advance within N = 10 frame periods, violate.
- `frame_in_flight` is a client-only input (the WM has no equivalent
  single-frame pipeline): a frame legitimately in flight is *not* a stall,
  however long SwiftShader takes — the watchdog measures scheduling, not
  raster speed.
- Call sites — **amended per the B23a close-out (§8.2), which proved
  single-point observation blind:** observe on **both sides** of each loop
  iteration's message processing (lib.rs:358-421 reads all five inputs).
  The *pre* observation reports (a present the iteration is about to issue
  cannot retroactively excuse an existing stall); the *post* observation
  arms against the state the iteration left, so `armed_at_ns` dates from
  the wedge, not the next event. Reuse B23a's `LivenessWatchdog` core if
  practical (it is pure and crate-portable) rather than re-deriving it.
- Injection hook — **amended per B23a §8.3:** it must live *inside* the
  pipeline state (swallow a would-be present **without clearing**
  `pending_frame`/dirty flags), not at the outer present call — skipping
  the outer call leaves the pipeline looking clean and the watchdog is
  right not to arm. Gate it `cfg(test)` + a GN feature, the
  `camellia_wm_stall_injector` pattern.
- Reporting semantics inherited: violations are reported by the *first
  event after* the wedge (B23a measured 85 frame periods on FEMU, not ~10
  — by design, no timers), so tests assert on episode counts, not
  latencies.
- Outputs: WARN once per episode; `present_pipeline/liveness_violations_total`
  + `liveness_in_violation` in the existing A10 Inspect tree (metrics.rs);
  one `fuchsia_trace` instant.

## 3. API / Performance / Security

None / O(1) branch-only per loop iteration, zero allocations, zero added
wakeups (observation piggybacks on iterations the loop already makes; a
fully-quiescent wedge reports on the next input/credit message, same
argument as B23a §2) / none.

## 4. Automated testing instructions

`fx test winit_fuchsia_runtime_tests --test-filter liveness`:

1. **Replay the recorded B16 lost-keypress sequence** against
   `PresentLoopModel` + watchdog: with the *boolean* redraw flag (pre-B16a
   behavior emulated) the predicate trips; with B16a's counter it never
   does. This pair is the acceptance test and pins both tasks against each
   other.
2. In-flight is innocent: dirty + credits + `frame_in_flight = true` for
   any duration → never violates; violation only after the frame completes
   and nothing follows.
3. Credit starvation is innocent: dirty + `credits == 0` → never violates
   (mirrors B23a case 4).
4. Episode accounting + healthy-idle-never-trips + randomized sweep: fold
   into the existing 100k-op `PresentLoopModel` sweep (shared with B16a
   test 5 — one sweep, both invariants).

On-FEMU QA: normal use (gallery clicking, hello `+`/`-`, resize) for 2 min →
`liveness_violations_total == 0` via `ffx inspect`; the B10-era deadlock, if
ever reintroduced, now logs `liveness violation` within ~170 ms instead of
freezing silently (verified once by temporarily reverting the B16a counter
in a local build — optional drill, not CI).

---

## 5. Build + close-out (2026-08-30)

Landed with B16a, as §1 anticipated: they share the invariant, the model and
the sweep.

### 5.1 What landed, and the one place it departs from §2

`winit_fuchsia_runtime/src/watchdog.rs` — **a port of the window manager's
`camellia_wm/src/render/watchdog.rs`, keeping its filename, structure, state
machine, episode accounting and test names**, so the two stay diffable and a fix
to either is obviously portable. §2 said metrics.rs; a separate file with the
same name as its twin is worth more than proximity to `PoolAccounting`, given
the instruction was "port, don't re-derive".

Observation is on **both sides** of the message handler, per B23a §8.2.
`observe_liveness()` in `lib.rs` is the single funnel; it WARNs once per episode
and mirrors `liveness_violations_total` / `liveness_in_violation` into the
existing A10 `present_pipeline` tree, plus one trace instant.

### 5.2 The armable predicate had to change, and the reason is structural

§2 proposed `dirty && !frame_in_flight && credits > 0` with
`frame_in_flight = pending_frame.is_some()`. That is wrong for this loop in both
directions, and the correction is the design work in this task.

`pending_frame.is_some()` does **not** mean "a frame is being rasterized". It
means *a frame has already been rasterized and is queued for presentation*. With
a credit in hand the loop should present it in the same iteration — so far from
being an exclusion, that is the **B10 deadlock shape**, the single most
important thing to watch, and it is what the stall injector reproduces. Making
it an exclusion would have blinded the watchdog to the exact bug it exists for.

Meanwhile the state that genuinely deserves patience — *we asked the application
to paint and it has not answered* — has no representation in §2's inputs at all.
B16a's ledger now supplies it as `awaiting_render`, which is the client's
analogue of the WM's frame gate.

```
armable = credits > 0 && ( frame_ready || (dirty && !awaiting_render) )
```

So `awaiting_render` excuses **rendering**, never **presenting**
(`a_queued_frame_arms_even_while_a_later_render_is_awaited` pins that), and like
the WM's gate it is an exclusion rather than a licence: it is cleared both by
the frame arriving and by the frame being *dropped*
(`Message::FrameDropped` — B16a's new notification), so it cannot latch the
watchdog into permanent blindness. That coupling is why the two tasks belong in
one change: **without B16a's drop notice, B23b would have a hole exactly where
B16a's bug lived.**

### 5.3 Injection hook

`FuchsiaCompositor::inject_dropped_present()` swallows one present **inside**
`present_direct`, before any credit is spent or state cleared — B23a §8.3's
lesson, that skipping the *outer* present call leaves the pipeline looking clean
and the watchdog right not to arm. Gated `cfg(any(test, feature =
"stall_injector"))` behind the GN arg `camellia_client_stall_injector`,
mirroring `camellia_wm_stall_injector`. The frame stays queued and fundable,
which is precisely the armable state; with no present there is no
`OnNextFrameBegin`, so the loop genuinely wedges and the next input reports it.

### 5.4 Verification

* 67 tests green (27 new). The watchdog's own suite is B23a's, adapted:
  episode accounting, healthy idle, credit starvation, the gate exclusion, the
  gate reopening, and a 200k-iteration randomized sweep that asserts a report
  implies `credits > 0` and something actionable owed.
* `the_lost_request_wedge_is_reported_by_the_watchdog` and
  `the_fixed_loop_never_trips_the_watchdog` are §4.1's acceptance pair, driven
  through `PresentLoopModel`: the shape B16a fixes is the shape this reports if
  it is ever reintroduced.
* `randomized_loop_preserves_redraw_and_liveness_invariants` folds both tasks
  into one 100k-op sweep (§4.4 and B16a §4.5 are the same test by design), and
  additionally asserts the anti-storm property: **zero** injections while a
  render was outstanding.
* **FEMU:** `liveness_violations_total = 0` on `cosmic_gallery_app` and
  `cosmic_hello_app` through launch, layout and idle.

**Not yet drilled on device.** The `camellia_client_stall_injector` build has
not been run on FEMU; §4's on-device drill is optional and explicitly not CI.

### 5.5 Operator hand pass — FEMU, 2026-08-30

Verified alongside B16a's repro: through the rapid-keypress burst on
`cosmic_hello_app` and a two-minute mixed pass (gallery clicking, hover, scroll,
resize, focus and workspace changes), `liveness_violations_total` stayed at
**0** and no `present-liveness violation` WARN appeared. That is the §4
on-FEMU acceptance: the watchdog is quiet on a healthy pipeline, including
during the resize and focus paths that legitimately leave dirty state
outstanding for several frames.

**The `camellia_client_stall_injector` drill was not run**, by choice — §4
records it as optional and explicitly not CI. So what is verified on device is
the **negative** half: the watchdog does not false-trip under normal use. The
**positive** half — that a real wedge is reported end to end through the actual
pipeline rather than only through `PresentLoopModel` — rests on the unit tests
until someone builds with the injector.

That asymmetry is worth naming rather than glossing: a detector verified only
against healthy input is indistinguishable from a detector that is wired to
nothing, which is exactly the shape of B16a's §5.3 defect 2 (a state machine
whose transitions all passed while nothing called one of them). The injector
exists precisely to close it, and it stays on the record as undone.
