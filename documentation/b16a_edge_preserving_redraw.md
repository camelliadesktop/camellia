# B16a — Edge-preserving redraw flag (client)

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B16a**. Tiny,
correctness — do first. Closes the user-visible "last keypress not shown"
bug root-caused 2026-07-05 (full mechanism in the roadmap entry; the
architectural half is **B16b**).

## 1. Goals & Non-Goals

**Goals**

- No input-driven model update is ever left undrawn: a redraw requested
  while a frame is in flight is *still owed* after that frame presents.
- Preserve every landed liveness property: idle → 0 presents/s (B10),
  render-one-ahead (B10.5), resize configure (B10.4/10.6).

**Non-Goals**

- No architectural change (B16b). No new counters beyond one Inspect uint.

## 2. Architecture — the two-scheduler hazard and the fix

Verified current flow (`winit_fuchsia_runtime/src/lib.rs`):
`redraw_requested: bool` (:239) is set by `Message::RequestRedraw` (:301)
and consumed by the render-ahead branch (:421, gated on
`pending_frame.is_none()`). The hazard: update #2 arrives while the frame
for update #1 is in flight → iced dedups its own dirty bit, and after the
present both schedulers believe they are current — the final state is never
drawn.

**Fix — count the edges instead of collapsing them:**

```
redraw_requested: bool  →  redraws_owed: u32   (saturating)

Message::RequestRedraw            → redraws_owed = redraws_owed.saturating_add(1)
render injected (RedrawRequested) → note frame_started_owing = redraws_owed
frame presented (present success  → redraws_owed =
  path, :398-411)                     redraws_owed.saturating_sub(frame_started_owing)
```

A request that lands *after* the in-flight render snapshotted the model
survives the present (`redraws_owed > 0`) and re-arms the :421 branch —
exactly one extra render, which observes the final model state. Requests
that arrived *before* the render are covered by it and are cleared. This is
the `surface_needs_present` "keep asking until drawn state matches" contract
(B10.4) extended to input.

**Why not just re-render on every present:** that would break B10's
idle-to-0-fps. The counter clears precisely when no request post-dates the
last snapshot — idle behavior is untouched.

## 3. API / Performance / Security

None / one integer per window loop iteration, zero allocations / none.
Inspect: `present_pipeline/redraws_owed` gauge (A10 tree) for field
debugging.

## 4. Automated testing instructions

Extend `PresentLoopModel` (the A10 pure model — this is its home turf):
`fx test winit_fuchsia_runtime_tests --test-filter redraws_owed`.

1. **The B16 signature, fixed:** request → render starts → request (in
   flight) → present ⇒ model demands exactly one more render; after it
   presents, loop is idle. (This sequence is the recorded bug repro; it
   must fail against the boolean and pass against the counter — implement
   the test first.)
2. Idle regression pin: request → render → present with no interleaved
   request ⇒ no further render; 0 presents/s steady state.
3. Burst: N requests during one in-flight frame ⇒ exactly one follow-up
   render (coalescing preserved — owed count collapses into one render
   because that render observes the latest model).
4. Saturation: u32::MAX requests don't wrap.
5. Randomized sweep: fold the counter into the existing 100k-op
   `PresentLoopModel` sweep invariants (never idle with owed > 0 and
   credits > 0 — which is also B23b's predicate; the two tasks share this
   test).

On-FEMU QA (the original repro): `cosmic_hello_app`, rapid `=`/`+` presses
(sub-frame spacing, ~20×) → counter always shows the final value with no
mouse-nudge; idle after: `presents_total` frozen (`ffx inspect`,
`present_pipeline`). A10 soak still passes
(`ffx log … | grep "A10 soak"` → PASS).

---

## 5. Build + close-out (2026-08-30)

### 5.1 The mechanism, restated from the code

§2 attributes the loss to iced deduping a second model update. That is the
*occasion*; the **structural** fault is narrower and is what the fix targets:

> `redraw_requested` was cleared at **injection** — the moment we asked the
> application to paint — and nothing re-set it if that render never reached the
> screen.

Every path where an injected `RedrawRequested` fails to produce a present
therefore drops the request on the floor, and because B10 idles the pipeline to
0 presents/s, nothing later recovers it. There are three such paths in
`run_runtime`'s present callback, and one of them is in the source with a
comment that assumes a retry which could not happen: *"no reserved buffer this
frame; the redraw pump retries"* — the pump had nothing left to retry from.

So the fix is not "count edges better", it is **move the discharge from the ask
to the present**: a request is owed until pixels for it reach Scenic.

### 5.2 What landed

`RedrawLedger` in `winit_fuchsia_runtime/src/metrics.rs` (pure, beside
`PoolAccounting`), replacing `redraw_requested: bool`:

| call | when |
|---|---|
| `request()` | `Message::RequestRedraw` |
| `wants_render(surface_needs_present)` | the loop's inject branch |
| `injected()` | a `RedrawRequested` was injected |
| `frame_rendered()` | `Message::PresentFrame` — a frame is queued |
| `presented()` | **the only discharge**, on present success |
| `abandoned()` | `Message::FrameDropped`, a resize, or an obsolete frame |

`Message::FrameDropped` is new: the present callback now says so when a render
produced nothing (pool exhausted, or a resize landed mid-render). It reuses
**B17's** `RenderTarget::Dropped` classification, which already existed at
exactly those three sites.

`awaiting` is the anti-storm half. Without it, any message that woke the loop
while a render was outstanding — an `OnNextFrameBegin`, a buffer release — would
re-inject and the application would rasterize the same frame two or three times
over. It is cleared by the frame arriving **and** by the frame being dropped, so
it can never latch the loop into silence, which is also what leaves B23b's
watchdog able to see a wedge here.

New Inspect gauge `present_pipeline/redraws_owed`.

### 5.3 Two defects found while building, both worth keeping

**(1) A count of covered requests strands debt; a sequence number cannot.**
The first implementation was §2's design literally — `owed: u32` and a
`covered` snapshot subtracted at present. `abandoned()` has to zero `covered`
(the render it described is gone), and any present that follows then pays off
*nothing*, leaving a permanent residue. Since `wants_render` is `owed > 0`, the
app repaints forever. Startup reaches this every time: two resizes and an
obsolete frame all call `abandoned()` while requests are accumulating.

The ledger is now four monotonic sequence numbers — requested, in-flight,
pending, settled — and **what a present settles travels with the frame**
(`pending_seq`, latched when `Message::PresentFrame` arrives) rather than living
in the ledger where an abandonment can erase it. Pinned by
`an_abandoned_render_does_not_strand_the_debt` and
`a_present_settles_only_what_its_own_frame_covered`.

**(2) The discharge call site was missing entirely.** `presented()` was written,
documented and unit-tested, and never called from `lib.rs`. Every unit test
passed, the build was clean, and the app repainted forever at ~12 fps on an idle
desktop.

The lesson is about what the pure tests can and cannot cover: they exercise the
ledger's *transitions*, and they will happily do so with a wiring that never
performs one of them. The check that caught it was a **counter comparison
against a recorded baseline** — `cosmic_gallery_app` had frozen at
`presents_total = 8` during B17's QA that morning, and on this build it climbed
at ~12/s. Nothing else in the session would have told the difference; B8's
goldens pass either way, because a spinning app that redraws the same pixels
settles to the same picture.

**Standing rule: a state machine whose transitions are all unit-tested is not
wired until something measures the machine's effect on the device.** The
cheapest such measurement here is an idle counter, and the reason it worked is
that a *previous session's numbers were written down*.

### 5.4 Verification

* 67 tests green in `winit_fuchsia_runtime_tests` (27 new across B16a and B23b),
  including `the_b16_signature_the_boolean_loses_a_request_and_the_ledger_does_not`,
  which models the pre-B16a boolean beside the ledger and asserts the *bug* on
  one and its absence on the other rather than only asserting the fix works.
* **FEMU, `cosmic_gallery_app`:** `presents_total = 7` frozen across a 12 s
  sample, `redraws_owed = 0`, `in_use = 1`, `liveness_violations_total = 0` —
  B10's idle-to-0-presents/s property intact, matching the pre-change baseline.
* **FEMU, `cosmic_hello_app`:** `presents_total = 9` frozen, `redraws_owed = 0`.
* **B8 goldens:** 10/10 crops, 9 at `worst = 0`.

The keypress repro itself (rapid `=`/`+` on `cosmic_hello_app`, ~20x at
sub-frame spacing) is a hand pass: no input can be synthesised on this FEMU
(`InputDeviceRegistry` unreachable from the device shell, the same blocker that
gates B8's snap scenarios and H6).

### 5.5 Operator hand pass — FEMU, 2026-08-30

The keypress repro cannot be scripted here (`InputDeviceRegistry` is unreachable
from the device shell), so the acceptance was carried out by hand at the
keyboard, which is the only way this particular bug has ever been observed.

**The B16 repro passes.** Rapid `=`/`+` on `cosmic_hello_app` at sub-frame
spacing lands on the **final** value every time, with **no mouse nudge**. The
old failure mode — the counter sitting one behind until an unrelated event
happened to wake the loop — did not reproduce. Idle after the burst settles as
it should, and a two-minute mixed pass (gallery clicking, hover, scroll,
resize, focus and workspace changes) produced no liveness violations.

Worth stating plainly, because it is the whole reason this task was scheduled
after B17 rather than before it: **the automated cover here proves the ledger's
transitions and the loop's wiring, and neither proves the bug is gone.** The bug
is a race between a human's finger and a frame in flight. Every mechanical check
in this task passed on the build that spun at ~12 fps (§5.3 defect 2), and would
also have passed on the pre-B16a build that lost the keypress. The hand pass is
not a formality on a D-epic-style visual task; it is the acceptance.

The `camellia_client_stall_injector` drill (B23b §5.3) was **not** run — see
that document.
