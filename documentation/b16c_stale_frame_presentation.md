# B16c — Don't render what has nowhere to go; don't bin what is already painted

Amendment to [b16a_edge_preserving_redraw.md](b16a_edge_preserving_redraw.md),
found by the operator's first live-resize session (B11 §8).

## 1. The finding

Live resize on FEMU, ~51 s of dragging:

| counter | delta |
|---|---|
| `redraws_injected_total` | +474 |
| renders (`full_frames` + `partial_frames`) | +474 |
| `acquires_total` | +105 |
| `presents_total` | +93 |

**474 full-surface rasterizations; 93 reached the screen.** Two separate wastes,
and they are very different sizes:

* **~370 renders never got a buffer at all.** The pool was exhausted, so the
  render fell back to softbuffer's CPU vector, painted a full ~1.2 Mpx frame
  into it, and threw it away. This is B16a's re-injection loop meeting a
  workload that resizes every frame: `FrameDropped` → `abandoned()` →
  re-ask immediately → still no buffer → repeat, bounded only by how fast the
  CPU can paint. The risk was noted when B16a was built and judged bounded by
  message rate; under live resize the message rate is the frame rate.
* **~12 renders got a buffer and were binned for a stale size.** Small, but the
  wrong call: those pixels exist and are only slightly out of date.

## 2. Goals & Non-Goals

**Goals**

- Never start a rasterization that has nowhere to be put.
- Never discard a frame that is finished and still belongs to the current
  buffer collection; show it, stretched, rather than showing nothing.
- Preserve every B16a/B23b property: a redraw stays owed until it presents, and
  a wedge is still reported rather than papered over.

**Non-Goals**

- No attempt to *cancel* an in-flight rasterization. `Renderer::draw` is a
  synchronous tiny-skia call on the winit thread with no cancellation point:
  once it starts it runs to completion. The only lever is not starting.
- No change to how often the window manager resizes a client.

## 3. Design

### 3.1 The gate: don't ask when there is nowhere to put it

The loop's inject branch gains one condition — *the pool has a free buffer*. If
it does not, no `RedrawRequested` is injected, the winit thread never wakes, and
no pixels are touched. The next `BufferReleased` re-arms it.

This is safe **only** because of B16a: the redraw is still **owed**, so
declining to ask cannot lose it, and the buffer release re-arms the same debt.
Without B16a's ledger this would be the stall B16a exists to prevent — which is
why this lands as its amendment rather than as an independent change. B23b's
watchdog is the backstop: `dirty && credits && !awaiting_render` is exactly the
state a broken re-arm would leave behind, and it is already reported.

### 3.2 Stretch, don't bin

A render that finishes after the logical size moved on is still a complete,
correct picture of the window *one size ago*. Flatland can show it at the new
size for one frame:

```
SetImageSampleRegion(image, {0, 0, rendered_w, rendered_h})   // what is valid
SetImageDestinationSize(image, {current_w, current_h})        // where it goes
```

which is B10.1/B11's own machinery — the same two calls, with the sample region
describing the *content* rather than the window. The result is one frame of
slightly-stretched content instead of one frame of nothing, which is what A1's
proxy does for a whole gesture and what makes a resize read as continuous.

**Per-buffer, at present time.** These two calls move out of B11's fits path
(where they were issued eagerly for every buffer) and into the present itself,
for the one buffer being presented. That is strictly better in three ways: it is
correct when different buffers hold different rendered sizes, it is 2 calls
instead of 6, and **a fitting resize now issues no Flatland calls at all** —
Flatland calls are queued until `Present()` anyway, so the eager version was
never taking effect any earlier.

### 3.3 What still gets dropped, and the buffer it must release

A **surface rebuild** (B11's grow, or a trim) replaces the whole collection. A
frame rendered into the previous generation cannot be presented — its buffer
belongs to a retired surface. So `FuchsiaSurface` gains a `generation`, carried
on `PresentRequest`, and a generation mismatch is the only remaining drop.

That path must also **release the buffer it reserved**. Before B11 this could
not arise — every size change rebuilt, so the acquired buffer always belonged to
a retired generation and was freed wholesale. B11's fits path made
"acquired from the current collection, then dropped" reachable for the first
time, and the reservation would have leaked.

## 4. Performance / API / Security

No FIDL, no new capability. The gate removes work rather than adding any; the
stretch replaces a discarded frame with two Flatland calls. New Inspect:
`present_pipeline/{renders_skipped_no_buffer_total, frames_stretched_total}`.

## 5. Automated testing instructions

`fx test winit_fuchsia_runtime_tests`, extending `PresentLoopModel`:

1. **The gate holds the invariant**: with the pool exhausted, no render is
   injected; the debt stays owed; a buffer release re-arms exactly one.
2. **The gate cannot wedge**: B23b's predicate stays silent while the pool is
   full (that is legitimately blocked, like credit starvation), and the
   randomized sweep keeps "owed implies something is arranged to draw it".
3. **A stale frame presents**: a frame whose rendered size differs from the
   current logical size, in the same generation, presents and settles its debt.
4. **A frame from a previous generation is dropped and its buffer released** —
   the leak B11 made reachable.

---

## 6. Build results (2026-08-31)

Landed in `winit_fuchsia_runtime`: `FuchsiaSurface::has_free_buffer` +
`generation`, `PresentRequest::generation`, the crop/destination pair moved into
`FuchsiaCompositor::present_direct`, and the inject-branch gate. No fork edits,
no FIDL, no window-manager change.

**A fitting resize now issues zero Flatland calls.** B11's fits path used to set
a sample region and destination size for all three buffers; those moved to
present time for the one buffer being shown. Strictly better on three counts:
correct when buffers hold frames of different sizes, two calls instead of six,
and no later — Flatland batches until `Present()`, so the eager version never
took effect sooner than the present would have.

**One latent leak closed on the way.** The drop path never released the buffer
its frame had reserved. Before B11 that was unreachable: every size change
rebuilt the collection, so the reservation belonged to a retired surface and was
freed wholesale. B11's fits path made "reserved from the live collection, then
dropped" reachable, and it would have leaked one buffer per stale frame — three
of those exhaust the pool permanently. Now released explicitly, and the only
remaining drop is a generation mismatch.

New Inspect: `present_pipeline/renders_skipped_no_buffer_total` and
`damage/stretched_frames_total`.

### 6.1 Verification

* **101 tests green** (4 new): an exhausted pool is never asked to paint and the
  debt survives; a buffer release re-arms **exactly one** render, not a storm;
  the gate is not a wedge (a saturated pool is legitimately blocked, like credit
  starvation, so B23b stays silent) and the debt always drains; and a 500-burst
  through the gate still settles to idle with nothing owed.
* B8 goldens 10/10.
* On FEMU, a plain launch: `stretched_frames_total = 1` — a frame that would
  previously have been binned reached the screen — with
  `redraws_injected_total = 9` against `presents_total = 8`, idle settling to
  zero, and `liveness_violations_total = 0`.

### 6.2 What to look for on device

The acceptance is a live-resize drag, and it is a ratio rather than a number:
**`redraws_injected_total` should now track `presents_total` closely** instead of
running 4-5x ahead of it. `renders_skipped_no_buffer_total` is the gate doing
its job; `stretched_frames_total` counts the frames that used to be thrown away.

---

## 7. The defect the first B16c pass produced (2026-08-31)

B16c worked — the operator reported it "feels smoother, and instead of blank
frames I momentarily see a stretched version" — and it also produced **hundreds**
of these:

```
WARN: commit_render failed: write_frame: pixel count 1553800 != expected 1578478
```

with a visible blank strip when resizing horizontally past a certain width. The
numbers were always close but never equal, and always in the direction of the
drag.

### 7.1 Two faults, one cause

Removing the size guard from the present callback (§3.2) exposed that
`write_frame` still assumed the frame in hand was the window's **current** size:
it took its source row width and pixel count from `self.width`. A frame rendered
before a resize is packed at the size it was *rendered* at. So every frame that
raced a resize failed the length check and was thrown away — the very frames
B16c exists to keep. `write_frame` now takes the rendered size; only the
destination stride belongs to the surface.

But the deeper question was why the **copy path** was running at all on a
zero-copy surface. The provider callback still refused a buffer whenever
`surf.width != width`:

```rust
if surf.width != width || surf.height != height { return Err(...) }
```

That check is correct for B10.0, where a size change always meant a new
collection. **Under B11 it is simply wrong**: the buffers are allocated at the
*envelope*, so they hold any logical size that fits. Refusing sent every frame
that raced a resize down softbuffer's CPU-vector fallback — a full-surface
raster into memory that is then discarded, which is precisely the waste this
task removes. It is now `envelope_fits(width, height)`.

### 7.2 The lesson

Both faults are the same shape, and it is worth naming because B10.1 and B11
will keep producing it:

> **A size check written when "the size changed" implied "the buffers were
> replaced" becomes wrong the moment an envelope decouples the two.** B11 made
> the logical size and the allocation independent; every remaining comparison
> between them has to be re-read as either *fits the allocation* or *matches
> the window*, and they are no longer the same question.

`write_frame` asked "matches the window?" when it meant "how is my source
packed?". The provider asked "matches the window?" when it meant "does it fit
the buffer?". Neither was a new bug; both were correct code that B11 changed
the meaning of.

### 7.3 Verification

102 tests green (1 new: a frame rendered at an older size copies at *its own*
row width, pinning the shear the length check was hiding). B8 goldens 10/10.
On FEMU, a fresh session: **zero** `write_frame` failures, and
`redraws_injected_total = 5` against `presents_total = 5` — the 1:1 ratio §6.2
names as the acceptance, where the pre-B16c session ran 474 renders to 93
presents.

---

## 8. Close-out — FEMU, 2026-08-31

Verified by the operator across horizontal, vertical and corner drags plus
maximize/restore and minimize: **431 renders produced 293 presents (1.47x)**,
where the pre-B16c session ran 474 renders to 93 presents (5.1x). Zero
`write_frame` failures, zero copies, three reallocations for the whole session,
`liveness_violations_total = 0`, `redraws_owed = 0`, pool balanced. Full table
and the log reading in [b11_resize_envelope.md](b11_resize_envelope.md) §9.

`stretched_frames_total` reached **97% of presents**, which is the mechanism
working rather than a fault: at this resize rate the window's size almost always
moves between a frame starting and presenting, so nearly every frame is shown
one step stale and stretched. That is the trade this task chose, and it is what
the operator described as "no blank frames, instead I momentarily see a
stretched version".

### 8.1 The residual, fixed (2026-08-31)

`has_free_buffer` was computed at the end of a loop iteration and read by the
next one's inject branch, so a buffer taken in between was invisible: ~138 of
the 431 renders still started with nowhere to go, down from ~370 but not zero.
The gate now reads the pool **at the moment it decides**, and the carried
variable is gone.

**The fresh read is exact, not merely better.** Buffers are acquired *only* by
the provider, on the winit thread, and only for the render this branch is about
to authorise; every other transition — a fence release, a superseded frame —
*frees* one. So the free count cannot fall between the check and the acquire it
permits. It can only rise, which is the safe direction.

The lesson generalises past this call site: **a cached answer is worth nothing
at a gate.** The entire value of the check is that it describes the moment the
decision is taken, and B16c's whole purpose is to not start work that has
nowhere to go — so answering it from a stale snapshot gives back exactly what
the task was for.

---

## 9. A false positive the gate created (2026-08-31)

The operator's session after §8.1 produced this, once:

```
present-liveness violation (episode 1): 10 frame periods with work owed, a
present credit in hand and nothing presented (frame_ready=false, owed=10,
surface_needs_present=true, credits=2)
```

**B23b was right about its own inputs and wrong about the world.** Dirty,
funded, not awaiting a render — armable by every rule it knew — while the loop
was doing exactly what §3.1 told it to: declining to ask for a render because
the pool had nowhere to put one. The gate manufactures precisely the state the
watchdog reads as a wedge.

§3.1 even says a saturated pool is "legitimately blocked, like credit
starvation". It says so **in a comment**. The watchdog's `WatchdogInput` carries
`credits`, so credit starvation is a fact it can act on; nothing carried the
pool, so that half was an assertion nobody could check. `pool_starved` is now an
input, and it blocks the **render** arm only — a frame already rendered and
funded must still go out however full the pool is, because presenting is what
*frees* a buffer, and excusing that would hide the one wedge that matters.

**The unit test that should have caught it could not.** `the_gate_is_not_a_wedge`
passed throughout, because `PresentLoopModel::observe` did not feed the
watchdog a pool state either — the model was silent for a different reason than
the runtime was noisy. It now derives `pool_starved` from the same accounting
the surface uses, so the two agree by construction.

> **A watchdog that cries wolf is worse than none** — the B11 design's own
> words. So every way the loop can be legitimately blocked has to be an *input*,
> not a comment claiming it is fine. Two down: credits, and the pool.

## 10. The residual gap, diagnosed (2026-08-31)

The gate reads fresh (§8.1) and renders still exceed presents: **gallery 427
injections to 299 acquires, hello 119 to 109**. The counters close exactly —
`injections = acquires + acquire_failures` in both — so the whole gap is renders
the buffer provider refused, *after* they had already been rasterized into
softbuffer's CPU vector.

Two candidates, and the numbers could not tell them apart, so both were counted.

**One was killed immediately: `size_rejects_total = 0`.** The theory that a trim
shrinks the envelope under a client still asking at the old size never happened
once, across two trims including a 2304x1024 → 1280x1024 shrink. Worth stating
plainly because it was *my* theory and it was confidently argued; measuring it
cost less than fixing it would have.

**The other needed a diagnostic, and answered in one run:**

```
B16c acquire failed (#1): now in_use=3 flagged=3 pool=3 buffers=3 gen=1;
                          gate saw in_use=2 flagged=2 gen=1 (pass #4)
```

The counter (`accounting.in_use`, what `has_free_buffer` reads) and the flags
(`buffers[i].in_use`, what `acquire_next` scans) **agree at both points**, and
the generation is unchanged. So nothing is miscounted and no rebuild intervened:
a buffer genuinely was taken between the gate authorising a render and that
render acquiring. Only `acquire_next` raises `in_use`, so **another render was
in flight — and it was not one we injected**.

### 10.1 The gate governs what we ask for, not what the toolkit draws

iced redraws of its own accord: a `SurfaceResized`, an animation, a
subscription. Those renders call `buffer_mut()` and reach the provider without
passing through the loop's gate. B16c can decline to *ask* for a frame; it
cannot decline one the application decided to paint.

The aggregate `renders == redraws_injected_total` that made this look impossible
is a coincidence of two errors cancelling: iced **dedups** an injected
`RedrawRequested` against a redraw it was already going to do, so some
injections produce no render, and autonomous redraws produce renders with no
injection. The totals track; the individual events do not correspond.
**An aggregate identity is not a per-event one**, and reading it as one is what
kept this hidden for two rounds of measurement.

### 10.2 There is no clean way to say "not now"

The obvious fix — refuse in `buffer_mut()` so the raster never starts — is not
available. iced maps *any* `buffer_mut()` error to `SurfaceError::Lost`
(`tiny_skia/src/window/compositor.rs`), and its winit runner handles that by
**recreating the entire surface** and immediately calling `request_redraw()`
(`winit/src/lib.rs:1288-1310`). `Outdated` is barely better: reconfigure, then
request a redraw. Every error path ends in "try again now", so refusing turns
one wasted raster into a surface teardown *and* a wasted raster.

The toolkit's model is that a buffer is always available. Nothing below it can
impose backpressure.

### 10.3 Options, and what is recommended

* **Deepen the pool to 4.** The collision needs the one free buffer to be taken
  between the gate and the acquire; with two free, it needs two autonomous
  renders in the same window. Directly attacks the mechanism, costs one
  envelope-sized buffer per window (~33% more client image memory), and revises
  a B10-era constant that is documented as a deliberate choice — so it wants
  its own decision, not a quiet bump.
* **Accept it.** 30% of renders wasted on a heavy drag, 8% on a light one, zero
  when not resizing. It costs CPU during a gesture and nothing at rest.
* **Not viable: backpressure through softbuffer** (§10.2).

Recommendation: **accept for now, revisit with Epic W.** The waste is a full CPU
rasterization, which is expensive *because* tiny-skia is doing it; on the GPU
path the same collision costs almost nothing, and deepening the pool to buy back
CPU time is a poor trade against 33% more image memory per window on a system
that already had a sysmem-OOM class (A1).
