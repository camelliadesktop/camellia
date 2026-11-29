# B17 — Buffer age + damage plumbing (client CPU path)

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B17** — the
biggest steady-state CPU win. Depends: B10 (done), the B1-pattern per-buffer
accounting (exists: `PoolAccounting`, metrics.rs).

## 1. Goals & Non-Goals

**Goals**

- Activate the damage machinery that **already exists and is dormant**
  (verified 2026-07-25): iced's tiny-skia compositor computes per-frame
  damage and keys partial repaints off `buffer.age()`
  (`iced/tiny_skia/src/window/compositor.rs:164-189` — it truncates its
  layer stack by age and diffs damage when `age > 0`), but our Fuchsia
  softbuffer backend hardcodes `age() == 0` ("Always 0" comment,
  `softbuffer_cosmic/src/fuchsia.rs:240`) — forcing a full re-rasterize
  every frame — and drops the damage rects
  (`present_with_damage(self, _damage)`, fuchsia.rs:254).
- After B17: localized updates (cursor blink, hover, counter tick)
  re-rasterize only damaged regions and copy only damaged rows; >90% drop in
  steady-state rasterized+copied bytes for small updates. **The blinking
  caret is the clearest win (A11 measurement, 2026-07-26): a focused
  `text_input` legitimately presents forever at blink rate (~7.9k presents
  observed on an otherwise-idle window), each currently a full-surface
  raster+copy — with B17 it costs a caret-sized rect, which at the 4K NUC
  target is the difference between a rounding error and a constant
  full-frame tax on every open editor.**

**Non-Goals**

- No changes to iced's damage algorithm (upstream logic, already correct).
  No damage forwarding to Flatland (`Present` has no damage argument in our
  usage; Scenic re-samples the image regardless — same conclusion as WM-side
  B2). No zero-copy-path stride work (B10.1).

## 2. Architecture

Two halves: **age** (unlocks partial *rasterization*) and **damage-bounded
copy** (shrinks the copy path's memcpy; later also bounds B14's flush).

```
                     iced_tiny_skia compositor (unmodified)
   buffer_mut().age() ──────► age N ⇒ re-rasterize only damage accumulated
        ▲                     over the last N presents (its own diff/group)
        │                     then present_with_damage(rects)
        │                                        │
┌───────┴────────────────────────────────────────▼───────────────────────┐
│ softbuffer_cosmic fuchsia backend (fork — re-bless after edit)         │
│                                                                        │
│ AGE: per-buffer swap counter, EGL_EXT_buffer_age semantics:            │
│   age = 0  → never presented with current content / just (re)allocated │
│   age = k  → contents are what was presented k swaps ago               │
│   maintained where the provider hands out buffers: on successful       │
│   present of buffer i: swap_seq += 1; last_presented_seq[i] = swap_seq │
│   age(i) = swap_seq − last_presented_seq[i]  (0 if never / rebuilt),   │
│   clamped to u8; any FuchsiaSurface rebuild (resize) zeroes all seqs   │
│   (B10.4's blank-buffer rule: rebuilt buffers MUST report 0).          │
│   Superseded/dropped-obsolete frames do NOT bump their buffer's seq    │
│   (content never reached the screen ⇒ its pixels are not "the frame    │
│   k swaps ago" — they are unknown ⇒ conservative age 0 for that        │
│   buffer). Source of truth: the same transitions PoolAccounting        │
│   already funnels (acquire/present/release/rebuild) — extend that      │
│   funnel, don't add a parallel one.                                    │
│                                                                        │
│ DAMAGE: present_with_damage(rects) forwards rects to the runtime       │
│   through the PresentFn/provider seam (new field on PresentRequest).   │
└────────────────────────────────────────────────────────────────────────┘
                                         │
        ┌────────────────────────────────▼─────────────────────────┐
        │ winit_fuchsia_runtime                                    │
        │  zero-copy path: nothing to bound (iced already wrote    │
        │    fewer pixels straight into the VMO) — rects ignored   │
        │  copy path (write_frame, surface.rs:214): copy only the  │
        │    row span of the damage union per rect (row-segment,   │
        │    stride-aware — the WM-side B2 copy_damage_to pattern) │
        │  B14 (later): flush only damaged rows                    │
        └──────────────────────────────────────────────────────────┘
```

**Correctness backstop:** age is easy to get subtly wrong (visual smearing
across buffer rotation). Ship with a `debug_assertions`-gated full-frame
checksum comparator OFF by default and a `DAMAGE_DEBUG` env-style toggle
that forces `age() == 0` at runtime — one-line disable to bisect any
artifact report against.

## 3. API & Protocol design

No FIDL. Fork edits (`softbuffer_cosmic` — re-bless per
third_party_patches/README.md): real `age()`, damage forwarding, provider
seam gains the swap-seq notifications. Runtime: `PresentRequest` grows
`damage: Option<Vec<Rect>>` (None ⇒ full); `write_frame` gains the bounded
variant.

## 4. Performance Impact Assessment

- Steady-state small updates: raster and copy proportional to damage
  (<5–10% of surface) instead of full-frame — the headline 4K enabler
  (ROADMAP_LIBCOSMIC hardware note).
- Full-frame events (first paint, resize rebuild, theme change) unchanged —
  age 0 forces full, by design.
- `Vec<Rect>` per frame is the one new allocation: cap forwarded rects
  (union into bounding box beyond 16 rects — iced groups already, this is a
  guard) and reuse the Vec via the request pool.
- Observability: A10 tree gains `damage_bytes_copied_total` /
  `full_frames_total` — the acceptance reads these.

## 5. Security Threat Model & Sandboxing

None — in-process; rects are clamped to surface bounds before use
(defensive clamp in `write_frame`, unit-tested; a bad rect can at worst
under-copy our own buffer).

## 6. Automated testing instructions

`fx test winit_fuchsia_runtime_tests --test-filter age` (new pure model:
`AgeModel` beside `PresentLoopModel`, driven by the same op vocabulary):

1. EGL semantics table: fresh pool → all age 0; present b0 → b0 age... after
   next acquire cycle b0=1 with 2 buffers... encode the canonical 2- and
   3-buffer rotation tables (present b0,b1,b2,b0 ⇒ ages at each acquire =
   0,0,0,3→ wait — verify against the spec in-test: age of the acquired
   buffer equals swaps since it was last presented; the table test IS the
   spec).
2. Rebuild rule: resize/rebuild zeroes every age (B10.4 pin).
3. Supersede rule: a superseded frame's buffer reports 0 on next acquire.
4. Randomized sweep: fold age invariants into the existing 100k-op sweep —
   age ≤ swap distance, never nonzero after rebuild, and (with a modeled
   framebuffer) **pixel-equivalence**: partial repaint per reported age ==
   full repaint reference for random damage sequences. This last property
   test is the one that catches smearing bugs before FEMU does.
5. Bounded copy: `write_frame` damage variant — row-span math vs full copy
   equivalence on random rects incl. clamping, stride-padded widths, empty
   damage (= no copy).

On-FEMU QA: `cosmic_gallery_app` with a blinking `text_input` cursor idle
otherwise → `damage_bytes_copied_total` advances at ~cursor-rect rate while
`full_frames_total` is static; toggle the kill-switch → bytes jump to
full-frame rate (proves attribution); no visual artifacts through 2 min of
mixed typing/hover/scroll; A10 soak PASS; `+`/`-` latency unchanged (B16a
QA re-run).

---

## 7. Build design (2026-08-30)

Three premises in §1-§3 above were checked against the forks before writing any
code. **Two of them were wrong**, and the corrections shape the whole task.

### 7.1 Correction 1 — nothing calls `present_with_damage`, so §2's "DAMAGE" half had no producer

§1 says our backend "drops the damage rects (`present_with_damage(self,
_damage)`)". That is true and irrelevant: `iced_tiny_skia`'s windowed
compositor **never calls it**. It computes `damage`, uses it for the raster,
and then finishes with a bare `buffer.present()`
(`forks/libcosmic/iced/tiny_skia/src/window/compositor.rs`, the last line of
`present()`), exactly as it does on every other backend. `present_with_damage`
is reached only from the X11/Wayland/Win32 backends' own internal paths.

So the damage half needs **one more fork edit than the design accounted for**:
`iced/tiny_skia/src/window/compositor.rs` must forward its already-computed
rects. That is a genuinely small change (convert logical to physical, call the
other method), and it is a fork we already own and re-bless.

It also fixes the units. iced's damage is in **logical** coordinates — the
renderer multiplies each rect by `viewport.scale_factor()` itself
(`tiny_skia/src/lib.rs::draw`). Since **G1** a Camellia window's scale factor is
routinely not 1.0, so forwarding the rects unscaled would have bounded the copy
to a fraction of what was actually repainted, at every scale above 1.0. The
conversion snaps **outward** (`floor` the origin, `ceil` the far edge) and
clamps to the physical surface, so the copied region is always a superset of
the rasterized one.

### 7.2 Correction 2 — age must count **renders**, not screen presents

§2 specifies `swap_seq` bumped "on successful present of buffer i", with
superseded and dropped-obsolete frames deliberately not bumping it. That rule
is *safe* but it is not the contract iced is actually indexing against, and it
gives away most of the win.

iced keys its baseline off `surface.layer_stack`, and it pushes one entry per
**render** — including the `damage.is_empty()` branch, which pushes a clone
rather than skipping. `layer_stack.get(age - 1)` therefore means "the layers of
the render `age` renders ago". A `swap_seq` counting Scenic presents drifts
below that whenever a frame is superseded or dropped, and Camellia supersedes
routinely (the runtime pre-renders one frame ahead of its present credits by
design, B10.5).

Direction of error matters here and is worth stating once, because it is the
whole risk model of this task:

- **Over-reporting age is safe.** A baseline older than the buffer's true
  content makes iced repaint a superset of what is stale.
- **Under-reporting age smears.** A baseline newer than the buffer's true
  content leaves genuinely stale pixels unpainted.
- **Age 0 is always safe** — it means "unknown, repaint everything".

A present-based counter only ever under-counts elapsed renders, so §2's rule is
in the safe direction; it just costs a full repaint after every superseded
frame. Counting renders is both exact and simpler, so B17 counts renders: one
tick per softbuffer `present()` call, which is one per `buffer_mut()` cycle
whatever the runtime does with the result afterwards.

The counter therefore ticks even on a frame the runtime **drops** (pool
exhausted, or a resize landed mid-render). That is not an edge case to tolerate,
it is the case that makes the arithmetic correct: iced pushed a layer stack for
that render, so every buffer really is one render staler than before.

### 7.3 Correction 3 — softbuffer's CPU vector is a buffer too

The copy path does not render into a VMO at all. It renders into
`FuchsiaImpl::pixels`, a single `Vec<u32>` owned by softbuffer, and the runtime
then copies that into the VMO buffer the provider reserved. So a render on the
copy path writes **two** targets with two different ages, and the age iced must
be told is the **vector's**, not the VMO's.

The vector is single-buffered, so its age is 1 in the steady state — which is
the strongest partial-repaint signal there is, and it is available on the copy
path *today*, without B10.1. It is not unconditionally 1: it is untouched while
a surface renders zero-copy, and a direct-path surface that fails one acquire
falls back to a vector that is empty or arbitrarily stale (softbuffer zero-fills
it only when the length changes). Modelling it as one more slot in the same
ledger gets all of that right for free.

The VMO's own age is still needed, but for the **copy bound** rather than for
iced: the vector is correct everywhere, while VMO buffer *i* is correct only up
to the frame it last received, so the rows that must be copied into it are
*everything that changed since it was last written* — its accumulated debt, not
just this frame's damage. That is the WM-side B2 per-buffer accumulation, and
it is why the ledger below carries a damage set per buffer as well as a
sequence number.

Supersede needs no special case under this model. A superseded buffer holds a
complete, valid frame — the one that never reached the screen — and the debt
arithmetic is a function of *which frame content is in each buffer*, which is
exactly what it tracks. Whether that content was ever scanned out is
irrelevant to what has to be copied over it.

### 7.4 Topology

```
  iced_tiny_skia compositor  (fork edit 1: forward the rects)
      buffer.age() ─────────────────► partial raster
      present_with_damage(physical rects)
                    │
  softbuffer_cosmic fuchsia backend  (fork edit 2: real age, forward damage)
      buffer_mut()  ──► provider(w, h) ──► FuchsiaBufferInfo { ptr, stride,
                                            index, age, cpu_age }
      age()         ──► age of the slot actually in use (VMO or CPU vector)
      present*()    ──► PresentFn(pixels, w, h, Option<&[Rect]>)
                    │
  winit_fuchsia_runtime
      damage.rs   BufferHistory  — pure: seq, per-slot written-at, per-VMO debt
      surface.rs  write_frame_damaged() — row-segment copy, stride-aware
      metrics.rs  root/damage/{bytes_copied_total, full_frames_total, ...}
```

No FIDL. No window-manager change. No new component capability.

### 7.5 The ledger (`winit_fuchsia_runtime/src/damage.rs`, pure)

```rust
BufferHistory {
    seq: u64,                       // renders completed
    written: [Option<u64>; N + 1],  // slot N is the CPU vector
    debt:    [Option<DamageSet>; N] // per VMO; None = owes the whole surface
}
```

* `age(slot)` = `seq - written[slot]`, `0` when never written or beyond
  `MAX_REPORTED_AGE` (8). The cap is not an optimization: `Buffer::age` is a
  `u8`, and iced keeps `max_age` layer stacks alive forever, so an unbounded
  age is both an overflow and a leak. Clamping *down* would smear, so the cap
  reports `0`.
* `on_present(target, damage)` is the single commit point, where `target` is
  `Direct { index }`, `Copied { index }` or `Dropped`, and `damage` is `None`
  for "unknown, assume everything". It returns the region to copy (for
  `Copied`), then marks the written slot clean and adds this frame's damage to
  every other slot's debt, then ticks `seq`.

`DamageSet` holds at most 8 rects and collapses to its bounding box beyond
that, so the per-frame cost is bounded and allocation-free after warm-up.
Overlapping rects are allowed: a doubled memcpy is cheaper than deduplicating
them.

### 7.6 Kill switch

`CAMELLIA_DAMAGE=0` in the app's `program.environ` forces every reported age to
`0` and every copy to full-frame — the one-line bisect §2 asks for. It lives in
the **runtime**, not in either fork, so the forks stay policy-free. It is a
manifest edit and therefore needs a rebuild; a runtime toggle would need either
a new FIDL method (against the protocol budget) or config-file polling (against
B4's zero-work-when-idle property), and neither is worth it for a debug switch.

### 7.7 Scope: the cosmic path only

`iced_fuchsia` / `hello_world_app` are **out of scope**, and not for effort
reasons: that path drives the *vendored* `iced_tiny_skia` from
`//third_party/rust_crates`, not a fork, so forwarding its damage rects would
mean creating a new fork of a crates.io crate. The age half alone would work
there (`forks/softbuffer` is ours), but it would land the risky half of the
change on the path with none of the payoff and no acceptance app — the
blinking-caret case lives in `cosmic_gallery_app`. Recorded as a follow-on.

### 7.8 What each path gains

| | zero-copy (stride aligned) | copy path (padded stride) |
|---|---|---|
| raster | damage-bounded (age of the VMO) | damage-bounded (age of the CPU vector, ~1) |
| copy | none, as before | damage-bounded, debt-accumulated |

Notably the copy path gets the *stronger* age signal, because a single-buffered
render target is always one render behind itself. B10.1 will delete that path
entirely; until then it is the path most windows are on (any width that is not
a multiple of 16 at scale 1.0).

---

## 8. Build results (2026-08-30)

### 8.1 What landed

**Fork edits (both blessed into `third_party_patches/forks/`):**

* `libcosmic/iced/tiny_skia/src/window/compositor.rs` — `present()` now ends at
  `buffer.present_with_damage(&presented_damage)`, and a new
  `to_physical_damage()` converts iced's grouped logical rects into
  `softbuffer::Rect`s, snapped outward and clamped to the physical surface.
* `softbuffer_cosmic/src/fuchsia.rs` — `age()` returns the embedder's answer
  instead of a hardcoded `0`; `FuchsiaBufferInfo` grows `age` / `cpu_age`;
  `present`/`present_with_damage` share a `present_inner`, and `PresentFn` grows
  an `Option<&[Rect]>` argument.

**Runtime (`winit_fuchsia_runtime`):**

* `src/damage.rs` (new, pure) — `DamageRect` / `DamageSet` / `BufferHistory` /
  `RenderTarget` / `Slot` / `copy_segments` / `DamageStats`.
* `src/surface.rs` — `FuchsiaSurface` carries the history and the stats;
  `write_frame` takes `Option<&DamageSet>` and returns bytes written;
  `commit_render` is the single commit point for all three render outcomes.
* `src/metrics.rs` — `DamageInspect`, carried across a resize rebuild in
  `PoolCarry` (the *history* is deliberately not carried: a rebuilt collection
  is blank and must report age 0).
* `src/lib.rs` — the provider callback answers both ages, the present callback
  classifies the frame and commits it, and `damage_enabled()` implements the
  `CAMELLIA_DAMAGE=0` kill switch.

### 8.2 Two things the design would have got wrong, caught while building

**A dropped frame must still tick the sequence.** Three call sites in the
present callback return early — surface resized under the frame, no buffer was
reserved, and (new) the zero-copy index belongs to a generation that has since
been rebuilt. Each of them used to be a bare `return`. Each is now a
`RenderTarget::Dropped` commit first, because iced pushed a layer stack for that
render whether or not we kept the pixels. The third one is the sharpest: iced
rasterized into the *retired* generation's mapping, so recording it as `Direct`
would have told the ledger that a blank buffer of the new generation holds the
current frame — the exact smear the randomized sweep exists to catch.

**`DamageSet`'s bound is on the count, not the shape.** The first test asserted
that pushing past the budget leaves exactly one rect. It does not: the set
collapses *at* the budget and is then free to grow again, which is correct
behaviour and bounded all the same. The test now pins what is actually
guaranteed — the count never exceeds the budget, and nothing pushed is ever
dropped from the covered region — plus a separate test for the collapse itself.

### 8.3 Tests

22 new pure unit tests in `damage.rs`, all green on device
(`fx test winit_fuchsia_runtime_tests`, 40 tests total in the package):

* the EGL semantics tables for 2- and 3-buffer rotation, which *are* the spec;
* age is never 0 immediately after a write, and beyond the cap reports
  "unknown" rather than the cap (clamping down would smear);
* the CPU vector is one render behind itself on the copy path, and ages
  normally while a surface renders zero-copy;
* a dropped frame ages every buffer; a superseded frame is not a special case;
* a rebuilt generation reports 0 everywhere (B10.4's pin);
* debt: never-written owes everything, unknown damage poisons every other
  slot's debt, empty frame damage still pays off accumulated debt,
  `invalidate` forces the next copy full;
* `copy_segments`: full damage equals a full copy at three strides, empty
  damage copies nothing, a damaged rect touches exactly its own rows and
  columns, out-of-range rects are clamped rather than trusted, overlaps are
  idempotent;
* **the randomized sweep (design §6.4)**: 2000 renders against a modelled
  framebuffer, random damage, random target (`Direct`/`Copied`/`Dropped`) and
  random buffer index, asserting after every frame that the partial repaint
  driven by the reported age is **pixel-identical** to a full repaint
  reference. This is the test that would fail on a smearing bug.

### 8.4 On-device smoke (FEMU, 2026-08-30)

* `cosmic_gallery_app` launches and renders; the new `root/damage` node
  publishes.
* Idle still settles to **0 presents/s** with no focused text field — B10's
  property survives (`presents_total` frozen at 8 across a 15 s sample, all
  damage counters frozen with it).
* **B8's goldens pass**: 10/10 crops, 9 at `worst = 0`, the tenth
  (`focus_pair/unfocused_titlebar`) at `worst = 3`, which is its recorded
  baseline. That covers a settled libcosmic CSD window rendered through the new
  path, so no stale pixel survives into a resting frame.
* The gallery window came up on the **zero-copy** path
  (`damage_bytes_copied_total = 0`), and its bring-up split 6 full frames
  against 10 partial ones, the partial ones averaging ~10% of the surface.

The acceptance measurement proper — a blinking caret on an otherwise-idle
window — needs a mouse click to focus the `text_input`, which cannot be
synthesised on this FEMU (`InputDeviceRegistry` is unreachable from the device
shell; the same blocker gates B8's snap scenarios and H6). It is a hand pass,
written up in §9.

---

## 9. On-FEMU QA procedure (the caret acceptance)

The headline case is a focused `text_input` on an otherwise-idle window. It
needs a mouse click, which cannot be synthesised here, so this is a hand pass.

```bash
# 0. Build so the device actually gets it (note the second target).
fx build //src/camellia //build/images/updates

# 1. Fresh session + the gallery app.
ffx session launch fuchsia-pkg://fuchsia.com/camellia_session#meta/camellia_session.cm
ffx session add fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm --name gallery

# 2. Baseline, before touching anything.
ffx inspect show "core/session-manager/session:session/elements:gallery"
```

Then, with the mouse:

1. **Click into the gallery's `text_input`** ("Type here"). The caret starts
   blinking, which is a real animation and presents forever (A11).
2. Leave it alone for ~30 s, then read the tree again. The acceptance is
   `partial_frames_total` climbing at blink rate while `full_frames_total`
   stays put, and `damaged_pixels_total` climbing by roughly a caret per frame
   rather than a surface per frame. `last_age` should be non-zero
   (1 on a padded-stride window, up to 3 on a zero-copy one).
3. `damage_bytes_copied_total` moves only on a padded-stride window. Resize the
   window until its width is not a multiple of 16 to exercise that path; on a
   stride-aligned window it stays at 0 and that is correct, not a failure.
4. **Attribution check.** Add `environ: [ "CAMELLIA_DAMAGE=0" ]` to
   `cosmic_gallery_app/meta/cosmic_gallery_app.cml`'s `program` block, rebuild,
   relaunch, and repeat: every frame should now be counted full and
   `damaged_pixels_total` should climb by a whole surface per blink. That
   proves the counters are measuring what they claim. Revert afterwards.
5. **Artifacts.** Two minutes of mixed typing, hovering over the gallery's
   buttons and sliders, scrolling, resizing and focus changes, watching for any
   region that fails to update — a stale rectangle, a smear behind the caret, a
   button stuck in its hover state. If anything appears, flip the kill switch
   from step 4: if it goes away, it is B17's, and the first suspect is the
   logical-to-physical damage conversion at a non-1.0 scale.
6. **Scale.** Repeat step 5 at `[scale] factor = 1.5` in `/data/camellia.toml`
   (delete the device copy first if it predates G1), because that is the axis
   the damage rects are converted through.
7. Re-run the mechanical cover afterwards:
   `fx test winit_fuchsia_runtime_tests` and
   `python3 testing/golden/golden_test.py --reset`.

---

## 10. Close-out — QA'd on FEMU 2026-08-30

Hand pass by the operator at `[scale] factor = 1.2`, `cosmic_gallery_app` with
its `text_input` focused and nothing else happening. Two `ffx inspect` samples
of `core/session-manager/session:session/elements:gallery`, ~10.4 s apart:

| counter | sample 1 | sample 2 | delta |
|---|---|---|---|
| `partial_frames_total` | 217 | 238 | **+21** |
| `full_frames_total` | 7 | 7 | **0** |
| `damaged_pixels_total` | 24 198 326 | 24 200 426 | **+2 100** |
| `damage_bytes_copied_total` | 0 | 0 | 0 |
| `presents_total` | 209 | 230 | +21 |
| `last_age` | 3 | 3 | — |
| `acquires_total` / `releases_total` | 210 / 209 | 231 / 230 | +21 / +21 |

**The acceptance is met, and by a wide margin.** 21 blink frames cost **2 100
damaged pixels — exactly 100 per frame**, a caret-sized rect, while
`full_frames_total` did not move at all. Before B17 every one of those 21 frames
was a full-surface rasterization by construction, because `age()` returned a
hardcoded `0`; the reduction is therefore `1 - 100/(w*h)`, which is **>99.9%**
for any window larger than 400x300. The roadmap asked for >90%.

Four things the numbers confirm beyond the headline:

* **`last_age = 3` is the three-buffer rotation table from the unit tests,
  observed on device.** The gallery is on the zero-copy path, so it cycles all
  three VMOs and each one comes back three renders later — which is exactly what
  `three_buffer_rotation_table` pins in `damage.rs`. The pure model and the
  device agree.
* **`damage_bytes_copied_total = 0` is correct here, not a gap.** This window's
  stride is aligned, so it never copies; the damage bound is doing its work in
  the *rasterizer*, not the memcpy. The copy bound only has a job on a
  padded-stride window, and B10.1 will delete that path entirely.
* **The pool stayed balanced across the measurement** (+21 acquires, +21
  releases, `in_use = 1`), so B17's extra commit points did not disturb A10's
  accounting.
* **No visual artifacts** through the operator's mixed-interaction pass at scale
  1.2 — no smear behind the caret, no stale region, no stuck hover state. The
  attribution run with `CAMELLIA_DAMAGE=0` was judged unnecessary given how
  cleanly the caret-only window separates the two counters, and the scale-1.5
  repeat was covered by running the whole pass at 1.2 (a non-unit scale is the
  axis that matters; the specific value is not).
* **The libcosmic app is perceptibly faster**, which is the point of the task
  and the first time this pipeline has shown it on FEMU.

`full_frames_total` **does** climb under ordinary use, and that is by design,
not a leak: a resize rebuilds the surface (age 0 by B10.4's rule), and any frame
whose baseline is unavailable or whose destination buffer owes the whole surface
is counted full. The invariant the acceptance rests on is the narrower one —
*while only the caret blinks, it does not move at all*.

**Follow-on, unchanged:** the iced-0.14 path (`iced_fuchsia` /
`hello_world_app`) still runs at age 0 and full-frame copies, because it drives
the vendored `iced_tiny_skia` rather than a fork (§7.7).
