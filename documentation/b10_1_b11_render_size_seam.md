# B10.1 + B11 — the render-size seam (shared design)

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B10.1**
(padded-width zero-copy) and **B11** (resize without reallocation).

This document owns the **mechanism the two share**. Neither task's own design
doc describes it correctly today, and B11 §3.1 already noticed why: it says B11
"generalizes B10.1's pad from *≤15 columns* to *envelope minus logical*". Two
tasks that differ only in how wide a pad is are one mechanism with two policies,
and building it twice is how the second one ends up reopening the first one's
seam — including its fork edits, which cost a re-bless and a patch regeneration
each (see `third_party_patches/README.md`, "Regenerating the fork patches").

So: **one seam, built once, in B11's shape; then B10.1 and B11 are two policies
over it.** The individual docs keep their own goals, acceptance and QA.

---

## 0. Three facts verified first (2026-08-31), one of which kills the current plan

### 0.1 A mismatched pixmap width does not fail — it silently shears

`tiny_skia::PixmapMut::from_bytes(data, width, height)` rejects a slice that is
**too short** and accepts one that is **too long**:

```rust
// vendor/tiny-skia-0.11.4/src/pixmap.rs:458-466
let data_len = data_len_for_size(size)?;
if data.len() < data_len { return None; }
```

There is no stride: the pixmap treats `data` as tightly packed at `width`. So
handing it a buffer whose real row width is larger produces no panic and no
error — every row after the first lands progressively further left, and the
image shears. **The failure mode of getting this seam wrong is silent and
visual**, which is what makes the golden crop in §6 the load-bearing test rather
than a nicety.

### 0.2 In iced, the raster target and the layout size are the same number

`Viewport` is constructed once from `window.surface_size()`
(`winit/src/window/state.rs:66-73`, and again on `SurfaceResized` at `:190`),
and then:

* `viewport.physical_size()` drives `configure_surface(surface, w, h)` —
  which calls `softbuffer::Surface::resize` **and** sizes the clip mask
  (`tiny_skia/src/window/compositor.rs:85-100`) — and drives the
  `PixmapMut::from_bytes(..., w, h)` in `present()`;
* `viewport.logical_size()` drives `ui.relayout(logical_size, …)`
  (`winit/src/lib.rs:1108-1120`).

One quantity, both jobs. And on our side `winit_fuchsia::inject_resize` sets the
winit surface size *and* emits `SurfaceResized`
(`winit_cosmic/winit-fuchsia/src/lib.rs:243-252`), so the runtime cannot move
one without the other either.

### 0.3 Therefore B10.1 §3.2's chosen option cannot be built as written

B10.1 §3.2(b) asks for the backend to report `rw × h` as the buffer size while
"the event path keeps delivering logical `w`", so that iced lays out at `w` and
rasterizes at `rw`. By §0.2 those are the same number; there is no seam between
them to widen. The doc half-anticipates this — *"verify during implementation
that iced derives its layout from the winit surface size and only the raster
target from the softbuffer buffer size"* — and the answer is that it does not.

The three ways out, and why only one survives:

| | what it does | verdict |
|---|---|---|
| **(a)** report `w` to iced, allocate `rw` | pixmap `w` over a buffer of row width `rw` | **shears silently** (§0.1). This is §3.2(a), already rejected, and §0.1 is why it is dangerous rather than merely wrong |
| **(b)** pad the winit surface size to `rw` | viewport, pixmap and buffer all agree at `rw` — consistent and zero-copy | **crops real content**: layout is now `rw` wide and the sample region discards the rightmost `rw − w` columns. libcosmic right-anchors its header controls, which C2 and D3a both depend on, so a 388-wide window loses 12 columns of the close button |
| **(c)** introduce the distinction inside iced's tiny-skia compositor | viewport (and therefore layout) stays `w`; the pixmap and clip mask are built at the buffer's real row width | **the design below** |

Option (c) needs a fork edit to
`libcosmic/iced/tiny_skia/src/window/compositor.rs`. That is a file **we already
own and already patched for B17**, in the same function (`present`), so the
marginal cost is close to zero — and it is the only place in the stack that can
legitimately hold the distinction, because it is the only place that sees both
the viewport and the buffer.

---

## 1. Goals & Non-Goals

**Goals**

* One mechanism, expressed once, under which:
  * **B10.1** = "the buffer is whatever sysmem gives for the logical width" →
    every window takes the zero-copy path, no width is special.
  * **B11** = "the buffer is a grow-only envelope" → a resize that fits
    reallocates nothing.
* The application, the layout, the input path, the window manager and every
  Camellia protocol continue to see **only** the logical size. Forever.
* Exactly one edit to each of the two forks, made once, in a form B11 needs no
  change to.

**Non-Goals**

* No tiny-skia fork (rejected in the roadmap review; §0.1 is the reason it would
  be needed and the reason we route around it instead).
* No change to the WM's resize policy (A1 already defers to grab-release).
* No new FIDL, no new capability.
* This document does not decide B11's `STEP`/`TRIM_MS` policy, or B10.1's
  acceptance — those stay in their own docs.

---

## 2. The seam: three sizes, and only one of them is a choice

```
logical_size   what the app, layout, input, the WM and every protocol believe.
               Set by the window manager. Never padded, never rounded.

buffer_size    the sysmem VMO extent. The ONLY policy knob:
                 B10.1 -> sysmem's answer for logical_w
                 B11   -> the grow-only envelope

render_size    what iced rasterizes into:
                 render_w == buffer_row_bytes / 4      <-- forced, not chosen
                 render_h == logical_h                 <-- free
```

### 2.1 The width is forced; only the buffer is a policy

This is the whole geometry of both tasks, and it is worth stating as a rule
because it collapses what looked like two design decisions into one:

> **The render width is not a choice. tiny-skia pixmaps are tightly packed, so
> the pixmap width *is* the buffer's row width. The only thing anyone gets to
> decide is how the buffer is sized.**

Height is different and easier: rows are independent, and
`PixmapMut::from_bytes` accepts a longer slice (§0.1), so a pixmap of
`render_w × logical_h` over a buffer of `render_w × buffer_h` is correct for any
`buffer_h ≥ logical_h`. The extra rows are simply never written and never
sampled. **So height needs no padding at any point in either task** — B11's
envelope can grow vertically for free.

### 2.2 Corollary: don't compute the pad, ask the allocator

The roadmap frames B10.1 as "round the render width up to the next multiple of
16". That is the right *arithmetic* for FEMU's `bytes_per_row_divisor = 64`, and
it is the wrong *authority*. sysmem already tells us exactly what it allocated:

```rust
// winit_fuchsia_runtime/src/surface.rs (existing)
let raw_stride  = (width * 4).max(min_bytes_per_row);
let stride_bytes = (((raw_stride + divisor - 1) / divisor) * divisor) as usize;
```

`stride_bytes` **is** the answer. Deriving `render_w = stride_bytes / 4` means
our rounding can never disagree with the allocator's — a whole class of
off-by-one-divisor bugs simply cannot occur, and if sysmem's constraints change
(a different divisor, a non-zero `min_bytes_per_row`, a different board) the
code follows without being told.

It also makes the copy path's disappearance structural rather than
probabilistic. Today the zero-copy branch is taken *when the stride happens to
be aligned*. After the seam it is taken *because the render width is defined
from the stride*. The one honest guard is `stride_bytes % 4 == 0`; if that ever
fails, fall back to the copy path, which is why **B17's copy machinery stays in
the tree as a fallback rather than being deleted**.

### 2.3 Invariants

1. `render_w * 4 == buffer_row_bytes` — the shear guard (§0.1).
2. `render_w >= logical_w` and `buffer_h >= logical_h`.
3. `render_h == logical_h`.
4. The sample region is **always** `{0, 0, logical_w, logical_h}` and the
   destination size **always** `{logical_w, logical_h}` — for every buffer, in
   both tasks, whether or not there is any pad.
5. Nothing outside `winit_fuchsia_runtime` and the two forks ever learns
   `render_size` or `buffer_size`.

Invariant 4 is worth keeping even when `pad == 0`: a sample region that is
sometimes set and sometimes not is a second code path that only runs on some
window widths, which is the shape of bug that took months to surface in C2 §2a.

---

## 3. The three edits

### 3.1 Fork — `libcosmic/iced/tiny_skia/src/window/compositor.rs`

The only place that can hold the distinction (§0.3). Two functions, both of
which we already touch:

* **`configure_surface`** — size the clip mask to the surface's row width rather
  than the viewport width, and let `softbuffer::Surface::resize` keep receiving
  the logical size (the backend does the padding, §3.2).
* **`present`** — build the `PixmapMut` at `(surface_row_width, physical_height)`
  instead of `(physical_width, physical_height)`. **`viewport` is passed to
  `renderer.draw` unchanged**, so layout, damage and scaling are all untouched;
  the renderer simply draws a `logical_w`-wide UI into a wider canvas.

Everything B17 added here — the damage rects, `to_physical_damage`,
`present_with_damage` — is unaffected: damage is in logical coordinates and is
clamped to the logical size, which is inside the render size by invariant 2.

### 3.2 Fork — `softbuffer_cosmic/src/fuchsia.rs`

The backend already receives `stride_bytes` from the provider in
`FuchsiaBufferInfo`, and today it uses it only as a *test*
(`stride_bytes == width * 4` → zero copy, else fall back). After the seam it
uses it as the *definition*: the surface's row width is `stride_bytes / 4`, the
zero-copy branch is taken unconditionally, and a new accessor exposes that width
so the compositor in §3.1 can ask for it.

The copy path stays, reachable only when `stride_bytes % 4 != 0`.

### 3.3 Runtime — `winit_fuchsia_runtime`

* `FuchsiaSurface` grows an explicit `logical_size` beside what become the
  buffer dimensions. **Name all three** (`logical_`, `render_`, `buffer_`) even
  where two are equal under B10.1 — B11 needs the distinction and a field named
  `width` that silently means three different things by task is how the seam
  gets reopened.
* Image setup adds `set_image_sample_region({0,0,logical_w,logical_h})` beside
  the existing `set_image_destination_size`. Verified present in the generated
  bindings and already used three times in `camellia_wm`
  (`chrome_tile.rs:399`, `cursor.rs:262`, `ring_tile.rs:339`).
* `inject_resize(koid, logical_w, logical_h)` is **unchanged** — this is
  invariant 5, and it is what keeps §0.3(b)'s content-cropping failure out of
  reach by construction.
* B17's `copy_segments` already takes `stride_bytes` separately from `width`, so
  the fallback path needs no arithmetic change; it needs `width = render_w` and
  damage clamped at `logical_w`.

---

## 4. Two hazards this seam creates, both with precedents in the tree

### 4.1 The pad columns are never painted, and filtering does not stop at the sample region

`renderer.draw` fills only the damage rects. Columns beyond `logical_w` are in
no damage rect, so they are never written: they hold whatever the VMO had —
zeros in a fresh buffer, an older frame's pixels in a recycled one.

That is fine while sampling is 1:1, because `SetImageSampleRegion` and
`SetImageDestinationSize` are both `{logical_w, logical_h}`. It is **not**
obviously fine when the image is scaled, which happens on real paths:
**A1** pins a resizing window's viewport and scales it for the duration of a
grab, and **D2d** does the same while a shrink transition runs. Under a scale,
bilinear filtering at the right edge can reach past `logical_w` into
uninitialised pad.

This is exactly **D3a §15**'s finding — *"a one-texel sample that will be
stretched needs flat guard texels either side, because filtering does not stop
at the sample region's edge"* — which cost a visible one-column artifact
(`31` against `27`) on device.

**Proposed rule:** extend any damage rect that touches the right edge out to
`min(logical_w + GUARD, render_w)`, so the columns immediately outside the crop
carry current background rather than stale pixels. `GUARD = 1` is what bilinear
needs; D3a chose 3 for a stretched one-texel sample and this is a much weaker
case. **Decide with a device test, not by argument** (§6.4) — and note the cost
is bounded: only frames whose damage touches the right edge pay, and they pay
`GUARD` columns, not the whole pad.

**Status after B10.1 (2026-08-31): not needed yet, and B11 is where it becomes
a question again.** Two findings from B10.1's device pass:

* The pad really is never painted — `Renderer::draw` fills only damage rects and
  damage is clamped to the logical size — so this document's §5 estimate of
  "≤15 columns of overdraw" was wrong in the *cheap* direction: the pad costs
  memory (~32 KB for a 936-wide window across three buffers) and **zero**
  raster.
* No guard was implemented, and an operator drag-resize through 14 surface
  rebuilds — with A1's scale proxy stretching the image the whole time — showed
  no right-edge artifact. Under **B10.1** the image is declared at the logical
  width, so the pad is the collection's *row stride*, which Scenic does not
  address; the sampler cannot reach it.
* **B11 removes that protection.** Its images are allocated at the envelope
  size, so the pad stops being stride padding and becomes addressable image
  content that only the sample region excludes — precisely the D3a geometry.
  Decide the guard then, with the same device test, and expect the answer to
  change.

### 4.2 A fits-path resize keeps its buffer ages (B11 only)

B10.1 reallocates on every resize, so B17's rule holds unchanged: a rebuilt
collection reports age 0. B11's fast path does **not** reallocate, so the buffers
keep their ages across a *logical size change* — and iced will then diff against
a baseline taken at the old size. That is a smearing bug in machinery finished
yesterday.

B11's own test 4 already names the fix: **a logical resize forces full damage
once, ages intact**. Recording it here too, because it is a property of the seam
(the buffer outliving the logical size) rather than of B11's envelope policy.

---

## 5. Performance and security

* **B10.1:** removes one memcpy per frame for every non-aligned window. Costs
  ≤60 wasted bytes per VMO row and — measured 2026-08-31 — **no overdraw at
  all**, because damage never covers the pad (§4.1). Since B17 that memcpy was
  already damage-bounded, so the win is largest on full-frame events and on
  B14's future cache flush.
* **The two optimizations cover opposite ends of the workload, which is why
  both are worth having.** On a *small* update B17's damage is everything
  (941,616 px → 125 px on a measured caret blink) and the copy was already
  bounded; on a *full* repaint damage buys exactly nothing — it is the whole
  surface by definition — and zero-copy buys the maximum, removing 3.77 MB of
  memcpy for a 936x1006 window, 8.3 MB at 1080p, 33 MB at 4K. And a copy costs
  worse than its size: it is a read *and* a write, and it evicts the cache the
  rasterizer is about to use.
* **B11:** removes the sysmem round trip, VMO map/unmap and image
  re-registration from a fitting resize. Costs ≤`STEP` columns of overdraw
  between trims — which is precisely why the trim exists.
* **Security:** none. No new capabilities; sizes are already clamped by the
  WM's layout path (A2), and the sample region is derived from the logical size
  rather than from anything a client supplies. Note that `SetImageSampleRegion`
  **errors** if the rect leaves the image (C3 §8), which turns an arithmetic
  slip into a channel teardown rather than a smear — good, and a reason to keep
  invariant 2 asserted in code rather than assumed.

---

## 6. Testing the seam (shared; each task keeps its own acceptance)

A pure `RenderSize` model in `winit_fuchsia_runtime`, exercised by both tasks:

1. **Invariant table** (§2.3) over logical sizes {1, 15, 16, 17, 388, 1920,
   3839, 3840} × divisors {1, 4, 64, 256} × `min_bytes_per_row` {0, large}:
   `render_w * 4 == buffer_row_bytes`, `render_w >= logical_w`,
   `render_w - logical_w < divisor / 4`, sample region always logical.
2. **Both policies against one model**: B10.1's "sysmem's answer" and B11's
   envelope produce different `buffer_size`s and *identical* invariants — the
   property test is written once and instantiated twice, which is the mechanical
   statement of this document's thesis.
3. **B17 interplay**: re-run B17's randomized pixel-equivalence sweep with
   `render_w > logical_w`, and add right-edge damage rects (`x + w == logical_w`)
   to confirm clamping.
4. **The shear detector is a golden, not a unit test.** §0.1 means a wrong
   render width produces a correct-looking unit test and a sheared window. Add a
   B8 scenario with a deliberately unaligned window (388 wide is the recorded
   repro) cropping **both** the left edge and the right edge; a shear moves the
   left edge's content by a growing offset down the frame, which is exactly what
   a per-row diff catches and what a centre crop misses.
5. **The §4.1 guard**: a device check with a scaled client (drag-resize, which
   engages A1's scale proxy) at an unaligned width, looking for a bright or
   stale column at the right edge. If it appears with `GUARD = 0`, that settles
   the open decision.

---

## 7. Sequencing

**Land B10.1 first, alone.** The seam is built in B11's shape, but B10.1 ships
with the trivial policy (`buffer = sysmem's answer for the current logical
size`, reallocating on every resize exactly as today). B11 is then a change of
*policy plus lifecycle* — grow, trim, the debounce timer — touching neither fork
again.

The reason to split despite the shared mechanism is that the two fail in
different organs and want different QA:

* B10.1 fails **visually** (shear, content shift, a bad right edge) and is
  caught by golden crops.
* B11 fails in **lifecycle and memory** (reallocation storms, the A1 sysmem-OOM
  class, trim thrash, and a debounce timer that must not break A10's
  wake-free-idle property).

Landing them together produces one QA pass in which a symptom cannot be
attributed to a cause. This is C5a's lesson — that refactor was deliberately
kept out of C5 "so a topology regression and a visual one stay
distinguishable" — and D1's, which built the whole tween engine with zero call
sites and let D2/D2b/D2c/D4 be call-site tasks afterwards.

**Fork discipline:** both fork edits land with B10.1 and must be blessed *and*
have their patches regenerated in the same commit — `softbuffer-cosmic-fuchsia.patch`
and `libcosmic-fuchsia.patch`. The 2026-08-30 audit found those patches stale by
four tasks; the recipe is in `third_party_patches/README.md`.
