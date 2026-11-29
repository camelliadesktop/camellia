# Design Document: B10 — Client Present-Pipeline Robustness & Smoothness

This document records the root-cause investigation of a client-side rendering
deadlock in `winit_fuchsia_runtime` (a libcosmic/`winit` app updating its model
but never repainting until a resize) and the fix that makes the present pipeline
leak-free, tear-free, vsync-paced, and idle-to-0-fps.

Root-caused and fixed on FEMU, 2026-07-04. Tracked as ROADMAP **B10**; the
standing correctness guard is ROADMAP **A10**.

## 1. Goals & Non-Goals

### Goals
* **Correctness / liveness:** any input-driven state change — including
  keyboard-only and `event::listen()`-subscription-delivered updates while the
  app is otherwise idle — must reliably produce a presented frame.
* **No buffer leak:** the sysmem buffer pool must not grow or starve under
  sustained rendering; every acquired buffer is either presented or released.
* **Smoothness:** tear-free, vsync-locked presentation paced off Scenic's
  predicted presentation times.
* **Idle to 0 fps:** a truly idle app must stop presenting (power/thermal), not
  spin `request_redraw` at refresh rate.
* **No public API change:** keep the `softbuffer` / `winit` client surface intact
  (fixes live entirely in `winit_fuchsia_runtime`).

### Non-Goals
* **GPU rasterization.** Still software (`tiny-skia` + `softbuffer`); GPU-in-surface
  is ROADMAP H5.
* **WM-side chrome buffering.** `camellia_wm`'s own surface is ROADMAP B1.
* **Compositor-transform motion** (`SetTranslation`/`SetScale`/`SetOpacity`) —
  ROADMAP B5/D3/D4.

---

## 2. The Bug (observed behavior)

`cosmic_hello_app` is a libcosmic counter whose `+`/`-`/arrow keys arrive through
an `event::listen()` **subscription** (not a focused widget). Symptom: pressing a
key updated the model (`self.value`) but the on-screen counter **did not
repaint** — until the window was resized, at which point the latest value
appeared. `cosmic_gallery_app` never showed the bug.

## 3. Root Cause — a sysmem buffer-starvation deadlock

The defect is **not** a redraw-scheduling bug. `REDRAW_DEBUG` tracing showed iced
requesting redraws ~60×/s and reaching the runtime; the runtime simply could not
present:

```
REDRAW_DEBUG: RequestRedraw received (credits=5 pending_frame=true)
REDRAW_DEBUG: present (copy) success=false (credits now 5)   ← forever, credits plentiful
```

`present()` returning `false` with credits available means `acquire_next()`
returned `None` — **every sysmem buffer was `in_use`**. The chain:

1. **The leak.** softbuffer's `buffer_mut()` (fork
   `softbuffer_cosmic/src/fuchsia.rs`) *always* calls the B9 zero-copy provider
   (`acquire_next`, marking a buffer `in_use`) to probe the stride. When Sysmem
   **pads** the stride (`stride_bytes != width*4`, common for odd widths), softbuffer
   discards the probe and renders through the **CPU-copy path** — but the probed
   buffer is **never presented and never released**. One buffer leaks per padded
   copy frame.
2. **The double-acquire.** The copy-path `present()` then called `acquire_next()`
   *again* for a second buffer, so a single copy frame consumed two.
3. **Exhaustion → deadlock.** With `RENDER_BUFFER_COUNT = 2`, the pool empties in
   ~2 frames. `acquire_next()` returns `None`, `present()` returns `false`,
   `pending_frame` wedges. Because **no present ever succeeds, no release fence is
   ever armed**, so no buffer is ever recycled — a hard deadlock. The `~60/s`
   `request_redraw` spin is iced retrying a frame that can never complete.
4. **Why resize “fixes” it.** A resize calls `FuchsiaSurface::new`, which rebuilds
   the buffer collection with **all buffers free**, so the next present succeeds
   and the latest model state paints.
5. **Why gallery never hit it.** Gallery is driven by widget/mouse interaction and
   presents continuously, so successful presents keep arming release fences and
   recycling buffers. An app that goes **idle** after one frame (keyboard/
   subscription-driven) has no follow-up present to break the cycle.

The distinguishing factor between the two apps was therefore *idle vs.
continuous*, not the input path per se — but the actual defect is buffer
recycling.

---

## 4. The Fix

Four changes, all in `winit_fuchsia_runtime`:

### 4.1 Single-acquire copy path (the core fix)
The copy path now **reuses the buffer the provider already reserved for this
frame** instead of acquiring a second one:

* The provider callback records `FuchsiaSurface::last_acquired_index`.
* The **present callback** (softbuffer's synchronous present, which runs on the
  winit main thread *immediately after* the provider callback in the same
  `buffer_mut → present` sequence) reads `last_acquired_index` and stamps it onto
  the `PresentRequest` as `copy_buffer_index`. Because both callbacks run on the
  same thread in strict per-frame order, this read is **race-free**.
* `FuchsiaCompositor::present()` takes `buffer_index: Option<usize>` and copies
  into that already-reserved buffer (stride-aware, row-by-row for padded strides)
  rather than calling `acquire_next()`. It only falls back to a fresh
  `acquire_next()` if the provider had none free.

Net effect: **exactly one acquire per frame**, and every acquired buffer is
presented → no leak, no double-acquire.

`acquire_next()` now also clears `last_acquired_index = None` on failure, so the
present callback never mistakes a stale (possibly on-screen) buffer for this
frame's target.

**Single-writer for `last_acquired_index`.** First on-device test showed the
single-acquire path never engaging (`present (copy) idx=None` every frame, with
churny retries): the worker-thread copy fallback was calling `acquire_next()`,
which *also writes* `last_acquired_index`, racing the main-thread provider and
present callback. Once it wrote `None` (a momentary exhaustion), the present
callback read `None`, forcing the fallback again — a self-sustaining loop. Fixed
by giving the worker its own `acquire_for_present()` that finds/marks a free
buffer **without** touching `last_acquired_index`. That field is now written only
by the main-thread provider and read only by the main-thread present callback
(single writer, single reader, same thread) — so `copy_buffer_index` is reliably
populated and each copy frame reserves-and-presents exactly one buffer with no
retry churn.

### 4.2 Release superseded pending frames
When a `pending_frame` is replaced by a newer frame before it presents, its
provider-reserved buffer is released (`in_use = false`) instead of leaking. This
closes the same leak class for the "rendered faster than presented" burst case.

### 4.3 Triple buffering
`RENDER_BUFFER_COUNT` 2 → **3**. Invariant: at most two buffers are legitimately
held (on-screen + the one awaiting its release fence), so three guarantees ≥1
free — the pipeline can always make progress (compositor scanning out N, client
rendering N+1, one in flight).

### 4.4 Vsync-paced presentation
`FuchsiaCompositor` records Scenic's predicted next presentation time from
`OnNextFrameBegin.future_presentation_infos[].presentation_time` (verified in
`flatland.fidl` → `fuchsia.scenic.scheduling.PresentationInfo`). `present()` /
`present_direct()` now request `target_present_time()` — the predicted vsync if
still in the future, else "now" — instead of always "now". `requested_presentation_time`
is a lower bound, so a stale prediction is harmless. This is the CVDisplayLink /
frame-callback pacing pattern and removes judder/tearing.

### 4.5 Idle to 0 fps (emergent)
With the deadlock gone, iced's presents complete and it returns to
`ControlFlow::Wait`; the `~60/s` `request_redraw` spin stops on its own. The
runtime only ever presents on a real client frame, so a genuinely idle app
settles to **0 presents/s**.

---

## 5. Threading & correctness notes

* **Provider callback** and **present callback** both run on the **winit main
  thread**, synchronously, once per frame, in order (`buffer_mut` → `present`).
  This is what makes reading `last_acquired_index` in the present callback safe.
* **`run_runtime` present loop** runs on the **worker thread**; it uses the index
  carried *in the message* (`direct_buffer_index` / `copy_buffer_index`), never
  reads or writes `last_acquired_index`. Its copy fallback uses
  `acquire_for_present()` (no `last_acquired_index` write), keeping that field a
  strictly main-thread single-writer/single-reader — a later frame or the worker
  cannot corrupt it.
* **Release-fence recycling** (unchanged): each present passes the previous
  present's release event as a `release_fence`; a detached task waits on it and
  posts `Message::BufferReleased` to flip `in_use = false`.

---

## 6. Verification

* **Manual:** launch `cosmic_hello_app`, focus it, press `+`/`-`/arrows with no
  mouse or resize → the counter repaints on every keypress.
* **Trace:** `fx ffx log | grep REDRAW_DEBUG` shows `present (copy) idx=Some(N)
  success=true` and then the app going quiet (0 presents/s) at idle — versus the
  pre-fix `success=false` spin at `credits=5`.
* **Regression guard (A10):** an idle/burst input soak must show no buffer-pool
  growth; idle steady-state must be 0 presents/s.

The `REDRAW_DEBUG` `log::info!` instrumentation was added for this investigation
and is removed once B10/A10 acceptance is confirmed.

---

## 7. Follow-ups

* **A10** — standing correctness/soak guard for input-to-repaint liveness and the
  buffer-leak class.
* **B10.2 (done, see §8)** — single-copy CPU present path: the copy path used to do
  two full-frame memcpys per frame; it now does one, writing straight into the VMO.
* **B10.1** — widen zero-copy coverage. The copy path this document fixes still runs
  for any window whose `width*4` is not a multiple of Sysmem's `bytes_per_row_divisor`
  (e.g. a 388-wide window: stride `1552` pads to `1600`); the B9 zero-copy path only
  engages when `stride_bytes == width*4`. The copy is correct and costs nothing at
  idle (0 fps), so this is a pure efficiency follow-up, not a bug — softbuffer/
  `tiny-skia` render into a flat `width*height` buffer with no seam for a padded
  stride, so making more windows land on zero-copy means either stride-aligning the
  geometry (round the render width to a divisor-friendly multiple + crop via a
  Flatland sample region) or making the softbuffer Fuchsia backend stride-aware
  end-to-end. Tracked as ROADMAP **B10.1**.
* **B4** — fold this into the unified present scheduler.
* **B1** — apply the same triple-buffer + fence discipline to the WM chrome surface.
* Edge cases intentionally left simple: the obsolete/mismatched-frame drop paths
  do not free a provider buffer because those occur only across a surface rebuild
  (resize), where the old collection is discarded wholesale.

---

## 8. Follow-up fix: single-copy CPU present path (B10.2, 2026-07-04)

The B10 copy path was correct but wasteful: it did **two** full-frame
(`~width*height*4`) memcpys per frame for any padded-stride window (e.g. the
388-wide window whose stride `1552` pads to `1600`):

1. softbuffer's present callback copied its render target into a `BufferPool`
   `Vec` — purely to hand the pixels across the thread boundary, since the worker
   presents asynchronously while softbuffer reuses its render buffer next frame; and
2. the worker thread copied that `Vec` into the sysmem VMO.

### The change
The present callback now copies softbuffer's frame **straight into the VMO buffer
the provider already reserved for this frame** and sends the worker only a buffer
index — structurally identical to the zero-copy path, just with one CPU memcpy into
the VMO instead of a direct render.

* New `FuchsiaSurface::write_frame(&self, idx, pixels)` performs the stride-aware
  copy into `buffers[idx].mapping`. `SharedBuffer::write_at` borrows `&self`, so the
  provider's `in_use` mark is all the reservation needed.
* The present callback (winit main thread) reads `last_acquired_index` (set by the
  provider callback that ran first on the same thread — race-free), `write_frame`s
  into it, then sends `PresentRequest { buffer_index, width, height }`.
* Both paths now collapse to a single worker entry point, `present_direct`.
* Removed: `BufferPool`, the copy-variant `FuchsiaCompositor::present`,
  `FuchsiaSurface::acquire_for_present`, and the `pixels` / `copy_buffer_index`
  fields of `PresentRequest`.

### Why it is correct
The copy makes the VMO contents **independent of softbuffer's reused render
buffer**, so the worker's asynchronous present is race-free (the reason the pool
copy existed in the first place). All B10 invariants hold: exactly one reserved
buffer per frame; superseded (`pending_frame.replace`) and obsolete (post-resize)
frames release their buffer via `in_use = false`; idle still settles to 0 fps. Size
mismatches are guarded twice — the present callback drops the frame if the surface
resized under it, and the worker drops any frame whose `width`/`height` no longer
match the (possibly rebuilt) surface.

### Payoff
Halves the copy path's per-frame CPU (one memcpy, not two), removes the pool's
allocations and mutex traffic, and cuts ~1 frame of latency (no
render→pool→channel→worker hop — the frame is in the VMO before handoff). **No fork
edit or re-bless was needed**: the redundant copy was entirely embedder-side
(`winit_fuchsia_runtime`), not in the softbuffer fork, which only ever passed its
render buffer by reference. Tracked as ROADMAP **B10.2**.

---

## 9. Follow-up fix: resize→repaint liveness (B10.4, 2026-07-04)

**Symptom:** stacking several windows (`ffx session add` cosmic_gallery + hello app)
left new windows **blank** — specifically when a **saved size** existed for them —
and a manual resize painted them.

**Root cause (a cousin of §3's deadlock, on the resize path).** Each
`Message::Resize` rebuilds the surface via `FuchsiaSurface::new`, which allocates a
fresh, **zero-filled (blank)** sysmem collection. The handler only called
`inject_resize` (which emits winit `SurfaceResized`) and relied on the app to
*voluntarily* redraw. Two things defeat that:

1. **iced dedupes a same-size `SurfaceResized`** — no relayout, no redraw request.
2. Any frame in flight across the resize is dropped by the size-mismatch guards (the
   present callback writes nothing if the surface changed under it; the worker drops
   a `pending_frame` whose size ≠ the surface).

So the single post-resize repaint could be missed — and because §4.5 made the app
**idle to 0 fps**, nothing followed to recover it; the blank buffer stayed on screen.
A manual drag paints because it streams genuinely-different sizes, each forcing a
relayout+redraw. **Saved sizes trigger it** because the WM applies the restored
geometry at open, overriding the app's registered preferred geometry
(`camellia_wm/src/wm.rs`: "ignoring size … because saved state exists"), which injects
an extra blank rebuild right in the fragile first-paint window; BSP re-tiling of
siblings on each new window adds still more resizes.

**Fix.** A `surface_needs_present` flag in `run_runtime`, set on every surface
(re)build (and initially `true`). While set, the present loop keeps injecting
`RedrawRequested` — which forces a paint even when the app deduped the resize — until
a frame actually presents into the current surface, at which point it clears and the
app is free to idle to 0 fps again. It re-arms only when no frame is pending, so it
does not busy-spin, and each injection reliably produces a `PresentFrame` (so the loop
is message-driven, not a poll). This extends the input-to-repaint liveness contract of
§4 / A10 to the resize path. Tracked as ROADMAP **B10.4**.

---

## 10. Follow-up fix: render one frame ahead (B10.5, 2026-07-04)

**Symptoms (after B10.4 shipped):** a restored window still opened blank, and pressing
`+` quickly on `cosmic_hello_app` showed the counter increment **once** and only caught
up to the latest value after a delay or a resize.

**Root cause.** The present loop injected `RedrawRequested` only when
`present_credits > 0`, i.e. **rendering was gated on presenting**. The pipeline has one
initial credit; each `Present()` drains it to 0 and it is replenished by
`OnNextFrameBegin` at the next vsync. So after every frame the *next* frame was not even
rendered until a credit came back — a full render round-trip
(worker `RedrawRequested` -> main-thread render -> present callback -> worker) sat on the
critical path after each present. Consequences:

* the app always lagged one present behind its model (rapid `+` looked stuck on the
  first increment until a later frame caught up);
* a surface that rendered blank (e.g. a restored window whose first frame wasn't ready)
  stayed blank until the app happened to redraw again;
* it also silently defeated **B10.4** — its "guaranteed" `RedrawRequested` was under the
  same `credits > 0` gate, so when credits were exhausted it never fired.

A manual resize masked all of this because dragging streams fresh sizes, each forcing a
render+present.

**Fix.** Decouple **render** from **present**. When no frame is queued and a redraw is
wanted (or the surface still needs its first present), inject `RedrawRequested`
**regardless of credits**, so the latest frame is pre-rendered into `pending_frame` and
presents the instant `OnNextFrameBegin` returns a credit. The `pending_frame.is_none()`
guard renders at most one frame ahead, and coalescing (`pending_frame.replace`, §4.2)
keeps only the latest, so the triple-buffer pool cannot exhaust. Presenting stays gated
on credits; only rendering is freed. Tracked as ROADMAP **B10.5**.

---

## 11. Follow-up fix: deliver the app's initial "configure" (B10.6, 2026-07-04)

**Symptom:** a window whose geometry is **stored** (restored on open) opened blank and
only painted after a manual resize. FEMU logs showed it never logged `Resizing surface
to …` and never reached `watcher.get_status: ContentHasPresented` until that manual
resize — i.e. its *first-ever* present was the resize.

**Root cause.** The winit-fuchsia `create_window` sets the winit window size by writing
the cached value directly (`*state.size.lock() = physical`) and **never emits a
`SurfaceResized` event**. cosmic/iced, like a Wayland client, does not draw its first
frame until it receives that initial "configure" (`SurfaceResized`). The runtime emits
`SurfaceResized` only via `inject_resize`, which historically ran **only** in the
`Message::Resize` handler. So:

* a window whose viewport size changes after connect (default → tiled/whatever) gets a
  `Message::Resize`, hence `inject_resize`, hence the configure, hence a first frame;
* a **stored-geometry window is already at its final size at connect**, so no
  `Message::Resize` ever fires, the configure is never delivered, and the app never
  draws — blank until a manual resize (which finally routes through `Message::Resize →
  inject_resize`).

This is also why §9 (B10.4) and §10 (B10.5) could not fix it: they guarantee a
*redraw*, but an unconfigured app ignores redraws — it needs the `SurfaceResized`
first.

**Fix.** Emit the initial `inject_resize(koid, surface_size)` from the
`Message::WindowCreated` handler (which fires exactly when cosmic created its window),
and arm the B10.4/B10.5 present guards. Every window now receives its first configure at
the surface size whether or not a later layout change follows, so it lays out to match
the sysmem buffer and paints its first frame. Non-stored windows simply receive one
extra (harmless) same-size configure. Tracked as ROADMAP **B10.6**.
