# B10.1 — Padded-width zero-copy (all window widths)

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B10.1**.
Depends: B9/B10 (done). **The mechanism this shares with B11 now lives in
[b10_1_b11_render_size_seam.md](b10_1_b11_render_size_seam.md)** — read that
first; it supersedes §3.2 below.
Review verdict recorded in the roadmap: the "stride parameter on `PixmapMut`"
approach is impossible (tiny-skia 0.11 pixmaps are tightly packed — verified
`from_bytes(data, w, h)`, no stride arg); this design implements the viable
alternative: **render padded, crop at composite**.

## 1. Goals & Non-Goals

**Goals**

- Every window width takes the zero-copy path: no per-frame memcpy for e.g.
  the 388-wide window (`388·4 = 1552` pads to `1600` today → copy path,
  verified stride math at surface.rs:95-97).
- No visible content clipping, no window-size change, layout untouched — the
  app and iced keep believing the window is `w` wide.

**Non-Goals**

- No tiny-skia fork (rejected). No client resize protocol. B11 owns
  over-allocation; B10.1 only makes width padding invisible.

## 2. Architecture

```
logical width w  (layout, input, WM, iced — everywhere unchanged)
render width  rw = ceil(w·4 / divisor) · divisor / 4     (divisor 64 ⇒ next
                                                          multiple of 16; ≤15
                                                          extra columns)
┌──────────────────────────────────────────────────────────────┐
│ FuchsiaSurface::new: allocate rw × h; stride_bytes ==        │
│   rw·4 by construction ⇒ the EXISTING zero-copy branch       │
│   (stride == width·4, surface.rs:231) engages with           │
│   width := rw — no new copy code                             │
│ softbuffer fuchsia backend: surface sized rw × h; iced       │
│   renders a rw-wide frame (see §3.2)                         │
│ Flatland (runtime image setup):                              │
│   SetImageSampleRegion(image, {0, 0, w, h})   ← crop the pad │
│   SetImageDestinationSize(image, {w, h})      ← logical size │
│   (both verified in flatland.fidl:901/914)                   │
└──────────────────────────────────────────────────────────────┘
```

### 3.2 Who knows about `rw`? — **superseded 2026-08-31, see the seam doc**

> **This section's conclusion is wrong and its chosen option cannot be built.**
> Option (b) needs iced to lay out at `w` while rasterizing at `rw`; those are
> the same number (one `Viewport`, built from `window.surface_size()`, drives
> both `ui.relayout` and the `PixmapMut`). And option (a)'s failure is worse
> than "dead end": `PixmapMut::from_bytes` accepts a slice that is *too long*,
> so a mismatched width does not error — it **silently shears**.
>
> The mechanism is now designed in
> [b10_1_b11_render_size_seam.md](b10_1_b11_render_size_seam.md), which also
> corrects the *authority* for the pad: do not compute `rw` and hope sysmem
> agrees — derive it from the `stride_bytes` sysmem already returned. The
> section below is kept for the reasoning trail.



iced sizes its viewport from the winit surface size. Two options:

- **(a) Surface-level padding (chosen):** the softbuffer *surface* is
  `rw × h` but winit/iced keep logical `w` — the backend over-allocates and
  iced renders `w` wide into a `rw`-wide buffer… **rejected**: tiny-skia
  pixmap width must equal the buffer's packed width (`rw`), so a `w`-wide
  iced render into a `rw` pixmap shears. Dead end — same trap as the stride
  idea.
- **(b) Render-level padding (actual design):** the backend reports `rw × h`
  as the pixel-buffer size; iced renders `rw` wide (the extra ≤15 columns
  get background paint — real but invisible pixels, cropped by the sample
  region). Requires the *event* path to keep delivering logical `w`
  (`inject_resize(koid, (w, h))` unchanged) while only the
  presentation-buffer size pads — i.e. the padding lives entirely in the
  `register_view_with_provider` seam and the runtime's image setup.
  Verify during implementation that iced derives its layout from the winit
  surface size (logical, `w`) and only the raster target from the
  softbuffer buffer size (`rw`); if layout followed the buffer size,
  widgets would right-shift-by-pad — the E2E golden in §6 catches it.

**Interaction with B17:** ages/damage operate on `rw`-wide buffers
transparently; damage rects stay in logical coords and are clamped ≤ `rw`.

## 3. API & Protocol / Security

No FIDL. Fork seam: buffer-size vs event-size split in
`softbuffer_cosmic/fuchsia.rs` + runtime image-setup calls (verify the two
`SetImage*` methods exist in the *generated Rust bindings*, per the
never-guess rule, before coding). Security: none.

## 4. Performance Impact Assessment

- Eliminates one full-frame memcpy per rendered frame for every non-aligned
  window (with B17: the memcpy it eliminates was already damage-bounded —
  B10.1's win is largest for full-frame events and B14's flush path).
- Cost: ≤15 columns of overdraw (≤ 0.4% at 4K) and `rw·4−w·4 ≤ 60` wasted
  bytes/row of VMO.
- Observability: the existing zero-copy/copy path counters (A10
  `buffer_pool` tree) — acceptance is "copy path never taken".

## 5. Automated testing instructions

`fx test winit_fuchsia_runtime_tests --test-filter padded`:

1. `rw` math: table over widths {1, 15, 16, 17, 388, 1920, 3839, 3840} with
   divisor 64 → expected rw; property: `rw·4 % 64 == 0`, `rw − w < 16`,
   `rw ≥ w`.
2. Path selection: any width now satisfies the zero-copy branch predicate
   (stride == rw·4) — assert over random widths.
3. Seam split: a pure model of (event size, buffer size) per resize —
   events always logical, buffers always padded, sample region always
   {0,0,w,h} (table over resize sequences incl. w == rw widths, where
   pad = 0 and behavior must be byte-identical to today).
4. B17 interplay: damage rects at the right edge (x+w touching w) clamp
   into `rw` correctly; the randomized pixel-equivalence sweep (B17 test 4)
   re-run with padded widths.

On-FEMU QA: launch a window at 388 wide (the recorded repro width, via
saved state or preferred-size registration) → A10 Inspect shows zero-copy
engaged (no copy-path counters advancing) while repainting; **no content
shift** (B8-style golden: a left-edge and right-edge crop — the §3.2
layout-shear detector); resize across aligned/unaligned widths repaints
correctly; idle still 0 presents/s.

---

## 7. Build + close-out (2026-08-31)

Built on the shared seam
([b10_1_b11_render_size_seam.md](b10_1_b11_render_size_seam.md)); this section
records only what is specific to B10.1.

### 7.1 What landed

* **`winit_fuchsia_runtime/src/render_size.rs`** (new, pure) — `stride_bytes_for`,
  `render_width_for`, `RenderSize` and its invariants. The stride arithmetic
  moved out of `FuchsiaSurface::new` so it is testable off-device and so B11 can
  reuse it for an envelope width.
* **`softbuffer_cosmic/src/fuchsia.rs`** — `row_width` derived from
  `FuchsiaBufferInfo::stride_bytes`; the zero-copy branch is now taken because
  the render width is *defined* from the stride, rather than when the stride
  happened to match. `pixels()` / `pixels_mut()` span `row_width * height`.
* **`libcosmic/iced/tiny_skia/src/window/compositor.rs`** — the pixmap and the
  clip mask are built at the buffer's row width instead of the viewport's.
* **`FuchsiaSurface`** — carries a `RenderSize`, maps `stride * height` bytes as
  before, and now also calls `set_image_sample_region({0,0,w,h})`.

### 7.2 The compositor learns the row width from the slice, not from a new API

The obvious plumbing was a `row_width()` accessor on softbuffer's `Buffer`. That
is a **cross-backend** type: the dispatch enum in `softbuffer_cosmic/src/lib.rs`
would need the method on X11, Wayland, Win32, CG, Web and Orbital too, all to
carry one Fuchsia fact.

`Buffer` already derefs to `[u32]`, so `buffer.len() / height` **is** the row
width — exactly, on every backend, and equal to the viewport width wherever
there is no padding. So the compositor edit is backend-agnostic and the
softbuffer edit stays confined to `fuchsia.rs`, which is the file we already
patch. One fewer fork file to re-bless, forever.

### 7.3 The clip mask had to move too, and it fails silently

`configure_surface` sizes `surface.clip_mask` from the viewport. tiny-skia does
**not** error when a mask and a pixmap disagree — `painter.rs:515` logs
*"Pixmap and Mask are expected to have the same size"* and simply declines to
clip. Paint would then escape its layer bounds, subtly, on padded widths only.
The mask is now corrected in `present()`, where the row width is known, and
reallocated only when the size actually changes.

This is the same shape as §0.1's shear: **every failure mode this seam can
produce is silent.** Nothing in the pipeline errors on a width mismatch; it just
draws the wrong thing.

### 7.4 The sample region is the identity today, deliberately

The image is declared `{w, h}` and any padding lives in the collection's row
stride, which Scenic already skips — proven by the *pre-B10.1 copy path*, which
wrote `w * 4` bytes at `row * stride` and displayed correctly for months. So
`SetImageSampleRegion({0,0,w,h})` changes nothing.

It is called anyway, so the seam has one authoring point. B11 allocates images at
an **envelope** size, where the crop stops being the identity; a call site that
appears only in the task that needs it is how the two tasks end up with two
different croppings.

### 7.5 Verification

* 77 tests green in `winit_fuchsia_runtime_tests` (8 new). The table test pins
  that deriving the width from sysmem's stride gives **the same answer** as the
  roadmap's "round up to a multiple of 16" for every width tried — so the change
  of *authority* is provably not a change of behaviour.
* **B8 goldens: 10/10, 9 at `worst = 0`.**
* **On FEMU, at a genuinely unaligned resting width.** The goldens turned out
  *not* to prove B10.1 by themselves: the startup log shows
  `cosmic_hello_app` passing through **392x349** and `cosmic_gallery_app` through
  **1190x803** — both unaligned — but both settle at aligned sizes (400x400,
  1200x864), so every golden rests on a width that needed no padding. Checking
  that was the difference between a real result and a green tick.
  Forcing an unaligned resting width with G1 (`[scale] factor = 1.1`) put
  `cosmic_hello_app` at **440x440** — `440*4 = 1760`, stride 1792, so
  **8 columns of pad** — and there:
  * `damage_bytes_copied_total = 0`, i.e. **the copy path was not taken at an
    unaligned width**, which is the whole of B10.1 stated as a number. Before
    this change that window copied a frame per repaint.
  * A screenshot shows the window rendering correctly: straight edges, centred
    content, controls right-anchored, no skew. A shear here would displace row
    *r* by `8r` pixels — by the bottom of a 440-row window, eight full rows of
    wrap — so it is not a subtle thing to miss once you are looking at the right
    window.
* Idle still settles to 0 presents/s; `liveness_violations_total = 0`.

### 7.6 What is left for the operator

A hand pass at an unaligned width under **interaction** — a drag-resize sweeps
through every width, aligned and not, and A1's scale proxy stretches the image
while it does, which is the one path where the seam doc §4.1's unpainted pad
columns could become visible. The FEMU checks above are all at rest.

### 7.7 Operator hand pass — FEMU, 2026-08-31

The measurements in §7.5 were mine, at a resting width I had to *manufacture*
with G1 scaling. The operator's own session then produced a better proof
without being asked to: at `[scale] factor = 1.2` both `cosmic_gallery_app` and
`cosmic_hello_app` came to rest at **936 px wide**. 936 / 16 = 58.5, so
`936 * 4 = 3744` pads to a 3776-byte stride, `render_width = 944`, **8 columns
of pad** — an unaligned window, at rest, for the whole session, across **14
surface rebuilds** from a drag-resize sweep.

**Four independent confirmations that no window took the copy path**, no two of
them sharing a mechanism:

1. The resting width is unaligned, and it is a resting width rather than a
   transient (contrast §7.5, where 392 and 1190 were only passed *through*).
2. `damage_bytes_copied_total = 0` across 493 presents. Pre-B10.1 that window
   copied 3.77 MB per repaint.
3. **`last_age = 3`.** An accident of B17's instrumentation that turns out to be
   a decisive signal: the copy path reports the *CPU vector's* age, which is
   always ~1 because that vector is single-buffered. Only the zero-copy path
   rotates three VMOs, so only it can report 3. The counter names which path
   ran, without being designed to.
4. The `stride ... is not a whole number of pixels` warning never fired.

**Drag-resize (the §7.6 item, and seam doc §4.1's one live hazard):** no
artifacts, no right-edge column, no skew, through 14 rebuilds with A1's scale
proxy stretching the image throughout. `liveness_violations_total = 0`,
`frames_dropped_obsolete_total = 0`, `frames_superseded_total = 0`, pool
balanced at `in_use = 1`.

**Caret blink, same session:** +23 presents carried **+2,875 damaged pixels =
125 px/frame**, with `full_frames_total` static at 50 and
`damage_bytes_copied_total` still 0. On a 936x1006 window that is 0.013% of the
surface; before B17 and B10.1 each of those frames was a 941,616-pixel raster
**and** a 3.77 MB memcpy. Clicking away froze `presents_total` and
`last_present_monotonic_ns` completely, with `redraws_owed = 0` — B10's
idle-to-0-presents/s and B16a's ledger both intact.

`factor = 1.0` was deliberately not re-tested, and does not need to be: a
drag-resize sweeps every width there is, and this session did fourteen of them.

### 7.8 Correction: the pad columns are never painted

§4 of this document and §5 of the seam doc both predicted "≤15 columns of
overdraw — real but invisible pixels". **That does not happen.**
`Renderer::draw` fills only the damage rects, and B17 clamps damage to the
*logical* size, so nothing ever writes past `logical_w`. The pad's cost is
memory alone — about 32 KB across three buffers for a 936-wide window — and
**zero** additional raster. The design over-estimated its own cost.

The corollary is that seam doc §4.1's hazard is real rather than hypothetical:
those columns hold stale bytes from whatever the buffer held before. The
operator's drag-resize is the first evidence that Scenic cannot reach them under
a live scale — the image is declared 936 wide, so the pad sits inside the
collection's row stride, exactly where the pre-B10.1 copy path used to leave it.
**That reasoning is now supported by a device pass rather than by argument
alone**, which matters because B11 removes the protection: its images are
allocated at an *envelope* size, so the pad stops being stride padding and
becomes addressable image content that a sample region has to exclude.
