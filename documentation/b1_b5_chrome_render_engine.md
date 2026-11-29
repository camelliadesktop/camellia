<!-- Copyright 2026 The Camellia Contributors. All rights reserved. -->
<!-- Use of this source code is governed by a BSD-style license that can be -->
<!-- found in the LICENSE file. -->

# B1–B5 — Chrome rendering engine (buffering, damage, per-window transforms, present scheduling, GPU state compositing)

Design & architecture document for ROADMAP Epic B tasks **B1–B5**, which
together replace `camellia_wm`'s single-buffered, full-screen-repaint chrome
path with a per-window, multi-buffered, damage-tracked, scheduler-driven render
engine that expresses state changes as Flatland transform ops.

These five tasks are **one interrelated engine rework**, not five independent
patches, so they share this document:

| Task | One line | Depends |
|---|---|---|
| **B1** | Triple-buffer the chrome surface (kill tearing). | — |
| **B2** | Damage tracking (repaint only what changed). | B1 |
| **B3** | Per-window chrome transform + image (localized updates). | B1 |
| **B4** | Unified present scheduler + coalescing (≤1 present/frame, vsync-paced). | — |
| **B5** | GPU compositing for state changes (`SetOpacity`/`SetTranslation`/`SetScale`, no repaint). | B3 |

The parallel client-side work already landed in `winit_fuchsia_runtime`
(ROADMAP **B9/B10** — triple buffering, single-acquire, vsync pacing, zero/one
copy). B1–B5 bring the **compositor-side chrome** to the same standard, reusing
the same proven patterns (release-fence buffer rotation, vsync-latched present
time, credit-gated coalescing).

### Status (2026-07-07) — B1–B5 all landed & verified on FEMU

| Task | State |
|---|---|
| **B1** | **DONE, verified tear-free.** `chrome.rs` triple-buffered, release-fence rotation on the shared WM present. |
| **B2** | **DONE, verified.** VMO memcpy damage-scoped; focus/drag/palette all correct. |
| **B3** | **DONE, verified.** Per-window title-bar tiles, flat-interleaved with viewports (a window's chrome never draws over a higher window). See [b3_b5_per_window_chrome_tiles.md](b3_b5_per_window_chrome_tiles.md). |
| **B4** | **DONE.** `PresentScheduler` drives every WM present (credit-gated, coalescing, vsync-paced). |
| **B5** | **DONE, verified.** Move = `SetTranslation`, focus = `SetOpacity` (opacity-based focus cue); no chrome re-raster for either. |

**Deferred from this work:** the floating **border ring + resize-handle
visuals** (a shared full-screen image can't interleave per-window) → folded into
**Epic C**'s per-window drop-shadow / 9-slice frame; resize stays functional via
hit regions. Tile **resize scale-proxy** (`set_scale`) → **D3** (tiles re-raster
per resize frame today). **Measurement** of the B1–B5 wins (bytes-written,
present stalls, buffer high-water, fps) is computed but **not yet exposed on the
WM side** → **B7**.

The pure decision core (`render/`) for all of B1–B5 is in-tree and unit-tested
(`fx test camellia_wm_tests`).

---

## 1. Goals & Non-Goals

### Goals

- **G1 (B1).** No visible tearing in chrome during animation/drag. Chrome
  writes never land in a buffer Scenic may be scanning out.
- **G2 (B2).** A focus change re-rasterizes only the two affected titlebars, not
  the whole screen; measured bytes-written drops **>10×** vs. the full repaint.
- **G3 (B3).** Each window's chrome is its own Flatland transform + image;
  moving one window touches only its transform (no other window's pixels or
  transform change).
- **G4 (B4).** No `Present()` without a credit; bursts (drag) coalesce to ≤1
  present/frame; instrumented present-credit stalls ≈ 0 under normal use; the
  present time latches to the predicted vsync.
- **G5 (B5).** Focus dim, show/hide, and move cause **zero** chrome
  re-rasterization — they are expressed purely as `SetOpacity` /
  `SetTranslation` / `SetScale` transform ops.
- **G6 (cross-cutting).** The decision logic (which buffer, what damage,
  transform-vs-repaint, present-now-vs-defer, vsync target) is **pure and
  unit-tested off-device** (`fx test camellia_wm_tests`), mirroring the
  `layout/` and `winit_fuchsia_runtime/src/metrics.rs` conventions.

### Non-Goals

- **Rounded corners, drop shadows, AA text** — those are Epic C; this engine is
  the substrate they land on (C1–C3 all depend on B3).
- **Motion/animation tweening** — Epic D. B5 provides the transform ops D drives;
  D1's tween engine is separate.
- **In-surface GPU shading / blur** — Epic H5 (`wgpu`-on-Magma). "GPU
  compositing" in B5 means *Scenic's* GPU-accelerated Flatland transforms
  (`SetOpacity`/`SetScale`/`SetTranslation`), **not** an in-surface shader path.
  Verified in `flatland.fidl`; see SHELL_ARCHITECTURE.md §3h.
- **Client (app) presentation** — already handled by `winit_fuchsia_runtime`
  (B9/B10). This document is compositor chrome only.

---

## 2. Where we are today (the thing being replaced)

`camellia_wm/src/chrome.rs` (`Chrome`) today:

- Allocates **one** full-screen BGRA8888 sysmem buffer (`buffer_count = 1`),
  maps it, registers **one** Flatland image on **one** transform attached above
  the viewport sub-tree.
- On every layout/focus/pointer change, `Chrome::redraw`:
  1. clears the **entire** `Pixmap` to transparent,
  2. repaints **all** windows' chrome,
  3. `memcpy`s the **whole** pixmap (~`w*h*4` ≈ 8 MB at 1080p) into the VMO.
- The file's own header admits it "may briefly tear since we only have one
  buffer."
- Present is already funneled through a credit-gated `queue_present` /
  `flush_present` / `OnNextFrameBegin` loop in `wm.rs` (a decent B4 seed), but
  the present time is hard-coded `requested_presentation_time: Some(0)` ("now",
  not vsync) and the coalescing/stall logic is inline and untested.

Every state change — a focus flick that recolors two titlebars, a drag that
moves one window — pays the full clear + 8 MB copy + full repaint. That is the
`SHELL_ARCHITECTURE.md` §2 diagnosis. B1–B5 fix it.

---

## 3. Architecture & topology

All new logic lives in `camellia_wm` (the compositor). No shell-client, runtime,
or FIDL changes. New pure modules under `camellia_wm/src/render/` (mirroring
`layout/`), driven by the Flatland-owning code in `wm.rs` / `chrome.rs`.

```
                       wm.rs (owns Flatland proxy, credits, message loop)
                         │  drives (no I/O in render/)
        ┌────────────────┼───────────────────────────────┐
        ▼                ▼                                 ▼
  render::present    render::damage                 render::chrome_diff
  PresentScheduler   DamageTracker                  diff(old,new) -> Vec<WindowDelta>
  (B4: credit gate,  (B2: per-buffer damage           (B3+B5: per window classify
   coalesce, vsync)   accumulation, placement diff)     TransformOnly / Repaint / Add / Remove)
        │                │                                 │
        ▼                ▼                                 ▼
                   render::buffer_ring
                   BufferRing (B1: N buffers, in_use/release-fence state)
        │
        ▼
  chrome.rs  ── per-window ChromeTile { transform_id, content_id, BufferRing }  (B3)
              ── realizes deltas as Flatland ops: SetTranslation / SetScale /
                 SetOpacity (B5) or acquire+rasterize+present (B1/B2)
```

### 3a. B1 — triple-buffered chrome surface (`render::buffer_ring`)

Reuse the `winit_fuchsia_runtime` / `iced_fuchsia` / Carnelian buffer-rotation
pattern, generalized to a pure state machine:

- One sysmem `BufferCollectionAllocator` per chrome surface with
  `RENDER_BUFFER_COUNT = 3` (triple: one on-screen, one awaiting its release
  fence, one free to draw). This is the exact headroom argument from B10.
- `BufferRing` (pure): `acquire_next() -> Option<usize>` returns the next free
  buffer index and marks it in-use; `release(index)` clears in-use (called when
  Scenic signals that buffer's release fence). Returns `None` when all buffers
  are busy — the caller then coalesces (defers) rather than tearing.
- **Release-fence rotation (the Flatland side, in `chrome.rs`).** Each
  `Present()` that submits buffer *i* arms a fresh `zx::Event`; that event is
  handed to Scenic as the present's `release_fences` (Scenic signals it when the
  previously-submitted buffers are no longer being scanned out), and a small
  `fasync` task waits on it and posts a `ChromeBufferReleased { index }` message
  → `BufferRing::release(i)`. Identical to `iced_fuchsia/src/compositor.rs`'s
  `previous_release_event` rotation, so it is a proven pattern, not a new one.

**Result:** the CPU only ever writes a buffer Scenic has released → no
tearing (G1).

### 3b. B2 — damage tracking (`render::damage`)

Two pure pieces:

1. **Placement→damage diff.** `diff_damage(old: &[Placement], new: &[Placement])
   -> Vec<Rect>` returns the chrome rects that actually changed:
   - a window present in both but **moved/resized** → damage `old.chrome_rect ∪
     new.chrome_rect`;
   - **focus changed** (recolor) or **mode/close-button** changed → damage its
     chrome rect(s);
   - **added** → its chrome rect; **removed** → its old chrome rect;
   - snap-preview appear/disappear/move → damage old ∪ new preview rect.
   Only **chrome** rects (titlebar strip + border bands + close button + resize
   handles), never the window body (the child viewport composites there).

2. **N-buffer damage accumulation (the subtle part).** With triple buffering,
   each buffer is a *different age*: buffer *i* still holds the pixels from
   whenever it was last drawn. So when we acquire buffer *i* to draw this frame,
   we must repaint the **union of all damage marked since buffer *i* was last
   presented**, not just this frame's damage. `DamageTracker` keeps a per-buffer
   dirty accumulator: `mark(rects)` adds to **every** buffer's accumulator;
   `take(index)` returns and clears buffer *index*'s accumulated damage (called
   at acquire time). This is the standard triple-buffer partial-update
   invariant; getting it wrong shows as stale chrome fragments, so it is
   unit-tested directly.

`bytes_for_damage(rects, bytes_per_px=4)` computes written bytes for the G2
metric (a focus change → two titlebars ≈ `2 * w_title * h_title * 4`, vs.
`w*h*4` full-screen — comfortably >10× at any realistic window count).

The rasterizer (`chrome.rs`) clears + repaints **only** the damaged
sub-rectangles of the acquired buffer and copies **only** those rows/rects into
the VMO (a `write_at` per damage rect rather than one whole-pixmap `write_at`).

### 3c. B3 — per-window chrome transform + image (`render::chrome_diff` + `chrome.rs`)

The endgame architecture and the prerequisite for B5 and Epic D. Instead of one
full-screen image, **each window owns a `ChromeTile`**:

- its own Flatland `TransformId` (child of a `chrome_root` transform that is the
  last child of the WM root, so all chrome composites above all viewports),
- its own small `content_id` image sized to the window's chrome bounding box
  (titlebar strip height + border ring; a few hundred KB, not 8 MB),
- its own small `BufferRing` (B1) and `DamageTracker` slot (B2).

`chrome_diff::diff(old, new) -> Vec<WindowDelta>` classifies each window:

```
enum WindowDelta {
    Added(TileId),                      // create tile: alloc buffers, image, transform, rasterize
    Removed(TileId),                    // release tile's Flatland + sysmem resources
    Moved  { id, dx, dy },              // SetTranslation only  (B5)
    Resized{ id, scale_x, scale_y },    // SetScale proxy during drag; real re-raster on commit (B5/D3)
    Restyled(TileId),                   // focus/close/mode change: re-rasterize this tile only (B2)
    OpacityOnly { id, opacity },        // focus-dim / hide: SetOpacity only (B5)
}
```

Moving a window emits **one** `Moved` → **one** `SetTranslation` on that
window's chrome transform. No other window's transform, image, or pixels are
touched (G3). This replaces the current "recompute every viewport translation +
re-rasterize the whole screen" `layout_tiles` chrome path.

> **Interaction with `layout_tiles`.** Today `layout_tiles` re-rasterizes the
> single full-screen chrome on every call. Under B3 it instead: computes the new
> `Vec<Placement>`, diffs against the previous placements, and applies the
> resulting `WindowDelta`s (transform ops for moves/opacity, targeted
> re-raster for restyles, create/release for add/remove). The per-window chrome
> transform is translated together with (parented near) the window's viewport so
> chrome and body move as a unit.

### 3d. B4 — unified present scheduler + coalescing (`render::present`)

Extract the credit gating that is currently inline in `wm.rs::flush_present`
into a pure `PresentScheduler`, and upgrade it with vsync pacing and
instrumentation:

```
struct PresentScheduler {
    credits: u32,
    needs_present: bool,
    stalls: u64,            // B7/G4 metric: request() found no credit
    presents: u64,
}
enum Decision { PresentNow { requested_presentation_time: i64 }, Defer }
```

- `request()` sets `needs_present`; returns `PresentNow{..}` iff a credit is
  available, else records a stall and returns `Defer`. **All** redraw/layout/
  pointer paths funnel through this (as they already funnel through
  `queue_present`), so a drag's burst of N requests with 1 credit collapses to
  1 present/frame (coalescing — G4).
- `on_credits(additional, future_presentation_infos)` adds credits and, if a
  present is pending, returns `PresentNow` with a **vsync-latched**
  `requested_presentation_time` picked from
  `OnNextFrameBegin.values.future_presentation_infos[].presentation_time` (the
  predicted next vsync — the same CVDisplayLink-style pacing as B10), instead of
  the current hard-coded `0` ("now").
- `on_presented()` decrements a credit and clears `needs_present`.

`pick_present_time(infos, now)` (pure) chooses the earliest predicted
presentation time ≥ now (falling back to `now` if the list is empty), and is
unit-tested independently.

The `OnNextFrameBegin` pump (`listeners.rs`) is extended to forward
`future_presentation_infos` (currently it drops everything but
`additional_present_credits`).

### 3e. B5 — GPU compositing for state changes

B5 is the *policy* that state changes become transform ops, realized through the
`WindowDelta` variants above:

| State change | Op (all Scenic-GPU, verified in `flatland.fidl`) | Re-raster? |
|---|---|---|
| Move (drag / relayout) | `SetTranslation` on the chrome transform | **no** |
| Resize (during drag) | `SetScale` proxy of last frame; real size on release | no during drag |
| Focus dim / undim | `SetOpacity` on the chrome (and/or viewport) transform | **no** |
| Show / hide (minimize, workspace park) | `SetOpacity(0)` or off-screen `SetTranslation` | **no** |

The acceptance test (G5) is exactly that focus/move/hide produce a
`WindowDelta` stream containing **no** `Restyled`/`Added` variant — i.e. the
diff proves no re-rasterization occurs. That makes B5 verifiable as pure logic
(the classifier's output) rather than only by eyeballing FEMU.

> **Focus styling nuance.** Today focus is shown by *recoloring* the titlebar
> (mauve vs. gray) — inherently a repaint. B5 introduces an **opacity-based**
> focus cue (dim the unfocused window's chrome via `SetOpacity`) so the common
> focus-flick is transform-only. The accent *recolor* remains available but is
> the C5 "focus styling" concern; where a color change is still wanted, it is a
> `Restyled` on just the two affected tiles (B2/B3 already make that a
> two-small-buffer update, not 8 MB). Both are supported; the default focus cue
> moves to opacity to hit G5.

---

## 4. API & Protocol (FIDL) design

**None.** B1–B5 add no FIDL and touch no `.cml`. They stay entirely within
`camellia_wm`, using only Flatland primitives already in use
(`CreateImage`, `SetImageDestinationSize`, `SetImageBlendingFunction`,
`CreateTransform`, `SetContent`, `SetTranslation`, `SetScale`, `SetOpacity`,
`Present` with `release_fences`) plus `zx::Event` release fences. This respects
the four-protocol budget (`SHELL_ARCHITECTURE.md` §3f) trivially.

---

## 5. Performance impact assessment

- **Memory.** Per-window chrome images (B3) replace one full-screen 8 MB image
  with N small images (chrome bounding box per window, ~a few hundred KB each);
  net **lower** for a typical handful of windows, and it stops scaling chrome
  cost with *screen* size. Triple buffering (B1) triples each chrome image's
  VMO footprint, but chrome images are small, so the absolute increase is minor
  and bounded by window count.
- **Bytes written per state change.** Damage tracking (B2) turns a focus flick
  from `w*h*4` (~8 MB) into `~2 * titlebar_area * 4` (tens of KB) — the >10×
  G2 target with wide margin. A move (B5) writes **zero** chrome pixels
  (transform-only).
- **Allocation discipline.** `BufferRing`/`DamageTracker`/`PresentScheduler`
  hold fixed-capacity state; the hot paths (acquire, mark, request) do **no**
  per-event heap allocation. `diff`/`diff_damage` allocate a small `Vec` of
  deltas/rects per relayout (not per pointer event; pointer drags coalesce to
  ≤1 relayout/frame via B4). Matches DEVELOPMENT_RECIPE "no allocation storms."
- **IPC.** Present coalescing (B4) caps `Flatland.Present()` at ≤1/frame even
  under a drag's pointer-move storm; buffer-release waits are one `fasync` task
  per in-flight present (≤ N), not per pixel.
- **Idle.** With no state change, `request()` is never called → 0 presents/s
  (the same idle-to-0-fps property B10 established client-side).

---

## 6. Security threat model & sandboxing

No capability, manifest, or routing change. The WM already holds the Flatland
session, sysmem allocator, and Scenic focus; B1–B5 add only in-process buffer
and transform bookkeeping. Release-fence `zx::Event`s are created and owned by
the WM and handed only to Scenic. No new attack surface; the compositor input
isolation (clients cannot see each other's pointer/keyboard events) is
unchanged.

---

## 7. Testing plan (off-device, `fx test camellia_wm_tests`)

Pure unit tests, inline in each `render/` module (the `layout/` convention):

- **`buffer_ring`** — acquire cycles through indices; returns `None` when all N
  in-use; `release` frees exactly one; acquire prefers the
  least-recently-used free buffer; a randomized acquire/release sweep never
  double-acquires and never exceeds N in-use (the B10 leak-signature guard,
  ported).
- **`damage`** — `diff_damage`: move damages old∪new; focus-only damages just
  the titlebar; add/remove; no-op change yields empty. N-buffer accumulation:
  `mark` reaches all buffers; `take(i)` clears only i; a buffer not drawn for K
  frames catches the union of K frames' damage. `bytes_for_damage` matches the
  G2 metric and proves >10× reduction on a focus flick.
- **`chrome_diff`** — move→`Moved{dx,dy}` only (no `Restyled`); focus-dim→
  `OpacityOnly` only (**the G5 assertion: no `Restyled`/`Added`**); resize→
  `Resized`; add/remove; a restyle (color/mode/close change) → `Restyled` for
  *only* the affected tile, others untouched.
- **`present`** — coalescing (100 `request()`s, 1 credit → 1 present, 99 no-ops
  and the frame still owed); no present without a credit; `on_credits` releases
  a deferred present; `pick_present_time` picks the earliest future vsync ≥ now,
  falls back to now on empty; stall counter increments exactly on
  credit-starved requests.

On-device (FEMU) QA checklist is added to `camellia_wm/README.md`: drag a
floating window and confirm no tearing (B1) and no chrome flicker on other
windows (B3/B5); flick focus between two windows and confirm only the two
titlebars change; watch `ffx inspect` chrome counters (B7 follow-up) show
bytes-written collapse and present-stalls ≈ 0.

---

## 8. Sequencing & rollout

Because these interlock, land them bottom-up so each step builds and tests green
on its own:

1. **✓ `render::buffer_ring` + `render::present` (pure) + tests, and wire
   `PresentScheduler` into `wm.rs`** replacing the inline `flush_present` (B4),
   forwarding `future_presentation_infos` for vsync pacing. *Done.*
2. **✓ `render::damage` + `render::chrome_diff` (pure) + tests** — the decision
   engines B2/B3/B5 consume. *Done.*
3. **✓ `chrome.rs` → triple-buffered surface (B1)** using `buffer_ring` +
   release-fence rotation on the shared WM present. *Done; verified tear-free on
   FEMU 2026-07-06.* Key implementation notes:
   - Stride comes from sysmem constraints (`min_bytes_per_row` /
     `bytes_per_row_divisor`), not `width*4` — the old single-buffer code
     assumed the latter and would shear on padded widths.
   - Coalesced redraws reuse the **not-yet-presented** buffer (`pending_index`)
     rather than acquiring a fresh one each time — otherwise a burst leaks
     buffers (the B10 starvation class).
   - The release fence rides the WM present that actually **swaps** the chrome
     buffer (removing the old one from the scene graph), per the `flatland.fidl`
     `release_fences` contract; viewport-only presents add no chrome fence, so
     the on-screen chrome buffer stays reserved.
4. **✓ `chrome.rs` → damage-scoped VMO copy (B2)** using `damage`. *Done;
   verified on FEMU 2026-07-06.* The CPU pixmap stays fully repainted (cheap;
   Flatland re-samples the whole image regardless — no per-image damage API);
   the banked win is the sysmem memcpy, bounded to each buffer's accumulated
   damage rects (`copy_damage_to`). `diff_damage` emits the individual thin
   chrome rects (not a bounding box). A palette reload forces `mark_full_damage`.
5. **`chrome.rs` → per-window `ChromeTile` (B3)** using `chrome_diff`; rewire
   `layout_tiles` to apply `WindowDelta`s. *Next.*
6. **State ops (B5)** — route move/focus/hide through transform ops; switch the
   default focus cue to opacity; assert the G5 no-repaint property.

Steps 1–4 are landed and verified. Steps 5–6 are the remaining on-device
Flatland wiring, validated incrementally on FEMU (build is slow; each step is
independently shippable).

---

## 9. Alternatives considered

- **Keep the single full-screen buffer, only double-buffer + damage it (B1+B2,
  skip B3).** Simpler, kills tearing and the 8 MB copy, but every window's
  chrome still shares one image, so a move still can't be a pure
  `SetTranslation` (B5) and per-window animation (Epic D) stays blocked. B3 is
  the load-bearing step for everything after it, so we pay it now.
- **One release event for the whole surface vs. per-in-flight-present.** Per
  present (rotated, index-tracked) is the Carnelian/iced pattern and correctly
  supports N>2; a single shared event conflates buffers and can free a buffer
  Scenic still holds. We use the proven rotation.
- **Present time = "now" (`Some(0)`, status quo).** Simpler but not
  vsync-locked; B10 already showed vsync-latched `requested_presentation_time`
  from `future_presentation_infos` is what yields tear-free, low-jitter pacing.
  We match the client path.
