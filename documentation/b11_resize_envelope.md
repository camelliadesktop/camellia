# B11 — Resize without reallocation (grow-only envelope + sample region)

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B11**.
Depends: B10.1 (same `SetImageSampleRegion`/`SetImageDestinationSize`
plumbing — land B10.1 first). **The shared mechanism is designed in
[b10_1_b11_render_size_seam.md](b10_1_b11_render_size_seam.md)**, which B11
consumes as a *buffer-sizing policy*: read it first. Two consequences for §3.1
below — the render width is **forced** to the buffer's row width rather than
chosen, and **height needs no padding at all**, because tiny-skia accepts a
buffer taller than the pixmap. Review corrections already recorded in the
roadmap: correct API names; **no** blanket 4K pre-allocation (~100 MB/window
×3 buffers would re-risk the A1 sysmem-OOM class on FEMU's goldfish heap).

## 1. Goals & Non-Goals

**Goals**

- Committed resizes (maximize/snap/restore, workspace restore, WM-deferred
  grab-release commits, any future ≤1-per-frame live mode) perform **zero
  sysmem allocations** while the new size fits the current envelope; memory
  returns to the resting footprint via a debounced trim.
- Every B10.x liveness invariant survives: configure delivery (B10.6),
  liveness guard arming (B10.4), single-reserved-buffer (B10), idle→0 fps.

**Non-Goals**

- The WM-side resize policy (A1 — already defers to release) is untouched.
  No shrinking below the resting size mid-interaction. GPU leg is W4.

## 2. Architecture

Today every `Message::Resize` calls `FuchsiaSurface::new` — full teardown:
3 VMOs, Flatland collection re-registration, image re-creation (the hottest
committed path). After B11:

```
Message::Resize(w, h):
  (rw, rh) = padded render size (B10.1) for (w, h)
  if rw ≤ env_w && rh ≤ env_h:                    // FITS — the fast path
     surface.set_logical(rw, rh)                  // no allocation:
       per-buffer: SetImageSampleRegion {0,0,w,h} //  same VMOs, same images
                   SetImageDestinationSize {w,h}  //  (images were created at
       row math now uses env stride (see §3.1)    //   envelope size once)
     inject_resize(koid, (w, h))                  // configure, unchanged
     arm surface_needs_present                    // B10.4, unchanged
  else:                                           // GROW
     env = round_up_each_dim(rw, rh, STEP=256 px)
     FuchsiaSurface::new(env) — the one real realloc; then fast path
  trim timer: (re)armed on every resize; fires after TRIM_MS=300 of quiet
     → if env exceeds resting (rw, rh) by ≥ STEP on either axis:
        FuchsiaSurface::new(padded resting size)  // snap-to-fit
     implemented as a deadline checked on existing loop wakeups + one
     fasync timer armed ONLY while oversized-and-quiet (a pending trim is
     not "idle"; after the trim fires the loop returns to zero timers —
     the A10 wake-free-idle property holds at rest)
```

### 3.1 The stride consequence (the correctness crux) — see the seam doc §2

Buffers are `env_w × env_h`; the frame is `rw × rh`. Rendering `rw`-wide
rows into an `env_w`-stride buffer is exactly the sheared-rows trap B10.1
§3.2(a) rejected — **unless the pixmap width equals the buffer row width**.
Resolution: while `rw < env_w`, the *render target* is `env_w` wide (iced
paints `env_w × rh`, sample region crops to `w × h`) — i.e. B11 generalizes
B10.1's pad from "≤15 columns" to "envelope minus logical". Overdraw cost
is bounded by STEP (≤256 columns) between trims; the trim exists precisely
to return overdraw to ≤15. Height needs no padding (rows are independent;
extra rows are simply never rendered or sampled — pass `rh` as the pixmap
height and cap damage/copy at `rh` rows).

## 3. API & Protocol design

No FIDL. Internal: `FuchsiaSurface` gains `set_logical(rw, rh)` +
`envelope()` accessors; `PresentRequest` already carries `{width, height}`
(logical, verified) — sample-region updates ride `present_direct`'s existing
per-present image ops. Fork: none beyond B10.1's seam (buffer size vs event
size split already exists after B10.1).

## 4. Performance Impact Assessment

- Fits-path resize: 2 Flatland calls/buffer + configure — no sysmem IPC, no
  VMO map/unmap, no image re-registration. Grow: one realloc at STEP
  granularity (a 100 px-wide drag range = 1 realloc, not ~100).
- Memory: transient overshoot ≤ STEP per axis per window for ≤ TRIM_MS;
  resting = B10.1 status quo. A9-restore of N windows: 0 reallocations
  (sizes unchanged ⇒ fit).
- Observability (A10 tree): `surface_rebuilds_total` (exists — must stop
  advancing on fits-path resizes), plus new `envelope_grows_total` /
  `envelope_trims_total`.

## 5. Security Threat Model & Sandboxing

None — no capabilities; sizes already validated by the layout path; STEP
rounding cannot exceed the display-size clamp the WM applies (A2).

## 6. Automated testing instructions

`fx test winit_fuchsia_runtime_tests --test-filter envelope` — pure
`EnvelopeModel` beside `PresentLoopModel`:

1. Fit/grow/trim state table: resize sequences (grow within STEP, cross
   STEP, shrink, quiet-period) → expected {realloc | fast-path | trim}
   decisions; the maximize→restore→snap cycle from the acceptance performs
   0 reallocs after first growth.
2. Stride/pixmap invariant: at every state, render width == envelope width
   and sample region == logical (the §3.1 shear guard — property test over
   random resize sequences).
3. Trim hysteresis: oscillating sizes inside STEP never trim-thrash
   (≤1 trim per quiet period; a resize during the window cancels it).
4. Liveness composition: splice envelope ops into the `PresentLoopModel`
   sweep — B10.4/10.6 configure+guard arming fires on both fast-path and
   realloc resizes; the B23b predicate stays silent throughout; rebuilt
   buffers report age 0 (B17 rule) but fits-path buffers **keep** their
   ages (partial repaint stays valid across a fits-resize only if damage
   accounts for the logical-size change — simplest correct rule, encode it:
   a logical resize forces full damage once, ages intact).
5. Timer discipline: the model asserts a timer exists iff
   (oversized ∧ quiet-pending) — the wake-free-idle pin.

On-FEMU QA: maximize/restore/snap a window 10× →
`surface_rebuilds_total` frozen, `envelope_grows_total` ≤ 1,
window paints instantly each time (B10.6 regression); drag-resize a floating
window through a 400 px range, release → one trim after the debounce
(`envelope_trims_total` +1), memory back to resting (`ffx profile memory`
spot-check); A1's 60 s continuous-drag scenario still shows no sysmem OOM
and no stretch-artifacts beyond the A1 status quo; idle 0 presents/s.

---

## 7. Build design + results (2026-08-31)

Built as the second policy over B10.1's seam
([b10_1_b11_render_size_seam.md](b10_1_b11_render_size_seam.md)), which held:
**no fork edits were needed at all.** B10.1 paid for the mechanism; B11 changes
how the buffer is sized and nothing else.

### 7.1 What landed

* **`winit_fuchsia_runtime/src/envelope.rs`** (new, pure) — `EnvelopePolicy`,
  `decide` (Fit / Grow), `should_trim`, `trim_target`, `policy_from_env`.
* **`FuchsiaSurface`** — allocates the collection *and creates its images* at
  the envelope, and gains `resize_within_envelope`, the fits path: per buffer
  one `SetImageSampleRegion` and one `SetImageDestinationSize`, so a
  three-buffer pool costs **six Flatland calls and no allocation**. (**B16c
  later cut that to zero** — the crop and destination size moved to present
  time, per buffer; see §9.)
* **`run_runtime`** — routes `Message::Resize` through the policy, and holds a
  debounced trim deadline.
* **Window manager: `[layout] live_resize`** (default `false`,
  live-reloadable) — the flag that actually turns live resize on, by leaving
  A1's `resized_tile_id` unset so every consumer treats the window as "not
  being resized" and uses its current rect at scale 1. That is the whole switch;
  the machinery it needs is B11's.

### 7.2 Configuration, and why it lives where it does

| knob | where | default |
|---|---|---|
| `live_resize` | `camellia.toml` `[layout]`, live-reloadable | `false` |
| `CAMELLIA_ENVELOPE_STEP` | app manifest `program.environ` | 256 px |
| `CAMELLIA_ENVELOPE_TRIM_MS` | app manifest `program.environ` | 5000 ms (§8.2) |

The feel knob is on the **window manager** side, where `camellia.toml` already
gives a live A/B on a running desktop. The two tuning knobs are client-side and
use environment variables for the same reason B17's `CAMELLIA_DAMAGE` does: a
client *library* has no configuration of its own, and neither a new protocol
method (against the shell protocol budget) nor polling a file (against B4's
zero-work-when-idle property) is worth it for a tuning parameter.

`CAMELLIA_ENVELOPE_STEP=0` disables the envelope entirely and restores B10.1's
allocate-per-resize behaviour — the A/B baseline for measuring what B11 buys,
and the first thing to try if a resize ever looks wrong.

### 7.3 Two decisions the design did not settle

**The trim leaves a block of headroom, not the exact size.** §2 says the trim
reallocates to "the padded resting size". Doing that literally leaves a resting
window with *zero* headroom, so the first pixel of the next drag reallocates —
exactly the cost this task exists to remove, reintroduced at the start of every
gesture. `trim_target` therefore trims to `round_up(logical, step)`. It costs at
most `step - 1` pixels per axis of resting memory, and it is a fixed point:
`should_trim` is false immediately after, so the debounce cannot oscillate.

**A fits-resize resets the B17 ledger.** §6 test 4 anticipated this and the
seam doc §4.2 names it: the buffers survive a fit, but they were painted for a
*different logical size*, so a partial repaint would diff against a baseline
taken at the old size and smear. `self.history = BufferHistory::new(..)` reports
age 0 once, which forces one full repaint and re-establishes the baseline. One
line, because B17 already owned the concept.

### 7.4 Wake-free idle is preserved by arming, not by polling

The trim is a `fasync::Timer` armed **only while the envelope is actually
oversized**, re-evaluated once per loop iteration on iterations the loop was
already making. A window at its resting size holds no timer at all, so A10's
"idle costs nothing" property is untouched; a pending trim is deliberately not
"idle". (`fasync::Timer` is not `Unpin`, so `select!` needs it boxed — one
allocation per arming, and arming happens only on a resize that overshoots.)

### 7.5 Verification

* **89 tests green** in `winit_fuchsia_runtime_tests` (12 new), including: a
  360-pixel drag costing **one** allocation rather than 360; an oscillating
  drag across a block boundary costing **one** allocation across 250 crossings;
  growth never shrinking the other axis; the trim/grow fixed point over the
  awkward sizes; `step = 0` behaving exactly as B10.1; and a memory bound
  pinning the roadmap review's A1-OOM guard (a 400x400 window is under 4 MB
  across three buffers, not the ~100 MB a 4K pre-allocation would cost).
* `camellia_wm_tests` green; **B8 goldens 10/10** with the envelope active.
* **On FEMU**, launching three apps so that tiling relayout resizes them:
  `envelope/{fits_total = 1, grows_total = 1, envelope 1024x1024, logical
  995x864, step_px 256}` on the gallery — a resize served with no allocation —
  and the log shows the debounce firing on the other two:
  `B11: trimming envelope 768x512 -> 512x512 (window 480x480)`.

### 7.6 Still to be measured by hand

Everything above is *committed* resizes. The live-resize path needs a mouse:
`[layout] live_resize = true`, then drag a window edge and watch that
`grows_total` advances a handful of times rather than once per frame while
`fits_total` climbs freely — and that the window repaints crisply instead of
stretching. §8 has the steps.

---

## 8. First live-resize pass, and the retune it forced (2026-08-31)

Live resize worked on the first try — and thrashed. `[layout] live_resize =
true` on FEMU gave `fits_total = 252` against `grows_total = 28` and
`trims_total = 23`, i.e. **51 full sysmem reallocations** where the whole point
was to have almost none, and the operator reported exactly what that predicts:
*"I stop moving the mouse and the window does not update for a while."*

### 8.1 What the log showed

A single 22-second resize grab (163.19 → 185.40 s) contained **nine trims and
their regrowth**:

```
165.52 trim 1280x1024 ->  1024x1024      176.17 trim -> 1280x1024
166.70 trim 1024x1024 ->   768x1024      176.88 trim -> 1024x1024
169.94 grow ->  1024x1024                178.27 trim ->  768x1024
170.05 grow ->  1280x1024                179.17 grow -> 1280x1024
171.27 grow ->  1536x1024
173.12 grow ->  1792x1024
```

and the worst burst put three reallocations into 650 ms immediately after a
trim. `grows + trims` equals `surface_rebuilds_total` exactly, so every rebuild
in the session was one or the other.

### 8.2 Three faults, and the one that is a design lesson

**(1) The 300 ms debounce measured the wrong thing.** It is not "the user
stopped resizing", it is "the user paused" — and a human dragging a window edge
pauses constantly. Raised to **5 s**.

**(2) One block of overshoot is the *normal* state after a grow**, so trimming
there guaranteed a trim/regrow cycle at every block boundary. The threshold is
now [`TRIM_SLACK_BLOCKS`] = 2 blocks, which makes the steady state of a gesture
untrimmable by construction.

**(3) Growth had no headroom**, so a single sweep walked
1024 → 1280 → 1536 → 1792, reallocating at every boundary. A grow now takes
`round_up(logical) + step`: one spare block in the direction the gesture is
already travelling, which the trim reclaims afterwards.

The first version of (3) added that block to **both** axes, which the operator
caught while the behaviour was being explained back to them: dragging the right
edge says nothing about how tall the window is about to become, and the spare
height — about a third more memory on a purely horizontal drag — was room the
gesture was never going to use. Growth is now per-axis; a corner drag still
grows both, because both actually overflowed.

**The lesson is (1), and the first attempt at fixing it got it wrong.** The
first fix tried to solve the thrash with the *threshold* alone, and a test
replaying the recorded widths failed at once: dragging an edge 500 px inward is
indistinguishable, **by size**, from having finished 500 px smaller. No
overshoot rule can separate them.

> **Only elapsed silence distinguishes "mid-gesture" from "finished".** The
> debounce is the entire defence; the block threshold only prevents trim/regrow
> at a boundary.

Which is also why 5 s and not 3: if the debounce is the whole defence, it is
worth buying a wide margin with memory nobody can perceive.

### 8.3 What is *not* the fix

**The client cannot see the grab.** The honest signal — "this gesture has
ended" — belongs to the window manager, which knows the pointer was released.
Plumbing it would mean a new method on `WindowSelf`, and a timing-based
approximation that is wrong only when a user holds a button motionless for five
seconds is not worth spending protocol budget on. Recorded here so the next
person does not rediscover the question.

**And live resize is inherently a full repaint per frame.** A fit resets B17's
ledger (§7.3), so every frame of a drag is a full-surface tiny-skia raster —
~1.2 Mpx for the gallery. That is not a defect: the layout genuinely changed.
It does mean live resize is bounded by CPU fill rate, that SwiftShader on FEMU
is the worst case it will ever see, and that **Epic W is what would make it
cheap**. `full_frames_total = 509` against `partial_frames_total = 1232` in the
recorded session is that cost, visible.

### 8.4 Verification of the retune

95 tests green (6 new), including the recorded gesture replayed against a
modelled debounce — asserting **zero** trims before the gesture's final event,
and exactly one after it, so "never trims mid-drag" and "still reclaims on
release" are pinned against each other. B8 goldens 10/10.

---

## 9. Close-out — FEMU, 2026-08-31

Live resize is done, and the numbers are the operator's own, from a session of
horizontal, vertical and corner drags plus maximize/restore and minimize.

| | pre-B16c | now |
|---|---|---|
| renders : presents | 474 : 93 = **5.1x** | 431 : 293 = **1.47x** |
| `damage_bytes_copied_total` | 0 | 0 |
| `write_frame` failures | hundreds | **0** |
| reallocations per gesture set | 51 (28 grows + 23 trims) | **3** (2 grows + 1 trim) |

Everything cross-checks: renders equals `redraws_injected_total` exactly,
`surface_rebuilds_total` equals grows plus trims exactly, acquires equals
presents exactly, the pool is balanced at `in_use = 1`, `redraws_owed = 0` and
`liveness_violations_total = 0`.

**The log is clean.** No `write_frame` failures, no `commit_render failed`, three
`Resizing surface` lines and one `B11: trimming` across the whole session — and
the trim fired **between** gestures (4.4 s after a release, 5 s after the last
resize), which is the §8 debounce doing exactly what it was retuned to do. The
remaining warnings in that log are all pre-existing and unrelated: archivist's
duplicate-name noise, libcosmic's "Unknown windowing system", and E0a's
`WatchFocused for unknown view_ref_koid` race.

**`stretched_frames_total` is 97% of presents**, which reads alarming and is
not. At this resize rate the window's size almost always moves between a frame
starting and presenting, so almost every frame is shown one step stale and
stretched — which is precisely B16c's trade, and is what the operator described
as "no blank frames, instead I momentarily see a stretched version".

### 9.1 The residual, and why it is not zero

431 renders still produced 293 presents: **~138 renders (32%) were rasterized and
then dropped**, down from ~370 but not gone.

The cause was that B16c's gate was evaluated **one loop iteration late**:
`has_free_buffer` was computed at the end of an iteration and read by the next
one's inject branch, so a buffer taken in between was invisible. **Fixed
2026-08-31** — the gate now reads the pool at the moment it decides, which is
exact rather than merely closer, because the free count can only *rise* between
the check and the acquire it authorises. See
[b16c_stale_frame_presentation.md](b16c_stale_frame_presentation.md) §8.1.

Beyond that the floor is structural: a resize is a full CPU repaint, and on
SwiftShader that is the dominant cost. Epic W is what removes it.
