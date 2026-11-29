<!-- Copyright 2026 The Camellia Contributors. All rights reserved. -->
<!-- Use of this source code is governed by a BSD-style license that can be -->
<!-- found in the LICENSE file. -->

# B3 + B5 — Wiring per-window chrome tiles & GPU state compositing

Design & architecture document for **wiring** ROADMAP **B3** (per-window chrome
transforms/images) and **B5** (GPU compositing for state changes) into the live
compositor. They land together because B5 is realized through the per-window
transforms B3 introduces.

This follows the shared [b1_b5_chrome_render_engine.md](b1_b5_chrome_render_engine.md)
(§3c/§3e) now that B1/B2/B4 are landed and verified on FEMU, and follows the
Camellia [DEVELOPMENT_RECIPE](../DEVELOPMENT_RECIPE.md) template.

> **Status: DONE — landed & verified on FEMU 2026-07-07.** Per-window title-bar
> tiles are flat-interleaved with their viewports (`body, title` per window in
> z-order), so a lower window's chrome never draws over a higher window (the
> overlap bug that motivated the final design — §3a). Move = `SetTranslation`,
> focus = `SetOpacity`; neither re-rasters. The floating **border ring + resize
> handles were removed and deferred to Epic C** (per-window drop-shadow /
> 9-slice frame — a shared full-screen image can't interleave per-window);
> resize remains functional via the invisible edge hit regions.

---

## 0. What already exists (plumbing) vs. what this wires

The B3/B5 **decision plumbing is already built and unit-tested** — this change is
the **wiring** that connects it to Flatland. The gap is deliberately narrow.

**Already in-tree, tested (`fx test camellia_wm_tests`), and unused in production:**

- **`render::chrome_diff`** — the B3/B5 decision core:
  - `WindowDelta` = `Appeared | Disappeared | Moved{dx,dy} | Resized{from,to} |
    OpacityOnly{opacity} | Restyled` — one classified change per window.
  - `diff(old, new) -> Vec<WindowDelta>` — the per-window arrangement diff.
  - `WindowDelta::is_transform_only()` / `is_all_transform_only(&deltas)` — the
    **B5 acceptance predicate** (focus/move/hide produce only transform-only
    deltas).
  - `focus_opacity(focused)`, `UNFOCUSED_OPACITY`, `FOCUSED_OPACITY` — the
    opacity-based focus cue values.
- **`render::buffer_ring::BufferRing`** — N-buffer rotation + release-fence state
  (already wired for the B1 single surface; reused per tile here).

**What this change wires (the only new code):**

1. **`chrome_tile.rs` — the Flatland adapter** that turns a `WindowDelta` into
   real Scenic ops. It owns the per-window transform + image + buffers (the one
   piece that must touch Flatland/sysmem, so it cannot be a pure `render::`
   module). Think of it as the "driver" the pure `chrome_diff` "policy" drives.
2. **`layout_tiles` reconciliation** — call `chrome_diff::diff(prev, new)`, then
   apply each window's `ChromeTile` position/opacity/scale/raster. This is the
   line that was always intended by `chrome_diff`'s doc comments ("`Moved` →
   `SetTranslation`", "`OpacityOnly` → `SetOpacity`", …) but never written.
3. **Scene-graph + lifecycle glue** — a `chrome_tiles_root` transform, a
   `chrome_tiles` map, tile create/destroy alongside the viewport, and demoting
   the existing `chrome_surface` to the snap-preview/hit host.

So: `render::chrome_diff` is the tested policy; `chrome_tile.rs` +
`layout_tiles` are the thin wiring that executes it against Flatland. No pure
logic is re-derived here.

---

## 1. Goals & Non-Goals

### Goals

- **G1 (B3).** Each window's **title bar** is its **own** Flatland transform +
  image (the dominant, animatable chrome; the thin border follows in the shared
  surface until C3 — §2).
- **G2 (B3).** Moving a window makes its title bar a **`SetTranslation`** — no
  other window's title tile changes and no title re-rasterization. (The floating
  border repaints via cheap B2 damage until C3 promotes it to a transform.)
- **G3 (B5).** Focus dim, show/hide, and move are expressed as Flatland
  transform ops (`SetOpacity` / `SetTranslation` / `SetScale`) — **zero** chrome
  re-rasterization for those state changes.
- **G4.** Preserve everything B1/B2 bought: no tearing, and chrome re-rasters
  only when a window's chrome *content* actually changes (create / mode-toggle /
  resize-commit).
- **G5.** No regression to the WM's async control flow: `layout_tiles` and the
  focus/keyboard/pointer paths stay **synchronous** (see the constraint below).

### Non-Goals

- **Memory-optimal tile sizing.** This design uses **display-sized** tile
  images (simple, realloc-free, no async in the hot path). Shrinking them to
  cell-sized or 9-slice images is a follow-up (**B3.1**, §8) — it is a memory
  optimization, not a correctness requirement.
- **cosmic-text titles, rounded corners, drop shadows** — Epics C (C1–C3), which
  build *on* these per-window tiles.
- **Animation/tweening** — Epic D. B5 exposes the transform ops D1's tweener will
  drive; the tweener itself is not in scope.
- **In-surface GPU shaders / blur** — Epic H5. "GPU compositing" here means
  Scenic's GPU-accelerated Flatland transforms, not an in-surface shader path.

---

## 2. Constraint that shapes the whole design: no async in `layout_tiles`

Allocating a Flatland image requires **sysmem** (`BufferCollectionAllocator::
allocate_buffers().await`) — it is **async**. But `layout_tiles`, `redraw_chrome`,
`focus_tile_by_id`, `remove_tile`, `finish_state_change`, `switch_workspace`,
`cycle_tiles`, and ~15 inline `handle_message` sites are **synchronous** and call
`layout_tiles()` non-`await`. Making `layout_tiles` async cascades `async` across
that entire call graph — a large, risky mechanical change.

**Resolution:** a chrome tile's sysmem image is allocated **exactly once**, in an
already-async context (window insert), and **never reallocated**. Every
per-frame operation — position, opacity, scale, and re-rasterizing into the
already-mapped VMO — is **synchronous**, so it fits `layout_tiles` unchanged.

To make "allocate once, never realloc" hold across window resizes **without**
wasting memory, each per-window tile is a **title-bar strip** sized
`display_width × title_bar_height` (e.g. 1920×28) — the display *width* (the
widest a window can be) by the fixed title height, **not** the display area. The
title bar + close button are painted in the window's **local** coordinates into
the left `[0, cell_width)` of the strip; the rest stays transparent. Moving a
window is a `SetTranslation`; resizing re-paints `[0, cell_width')` into the
*same* strip (no realloc, no clip needed — the transparent tail composites to
nothing). At ~`2 · display_w · title_h · 4` ≈ **430 KB/window** this is the
memory-cheap, realloc-free, professional path (strips, not display-area tiles).

**The thin floating border ring + resize-handle squares + drag snap-preview stay
in the existing B1/B2 damage-tracked shared `chrome_surface`** — they are thin,
full-window-outline, and already cheap there. Promoting the border/shadow to its
own per-window 9-slice transform is deferred to **C3** (drop shadows), whose
pre-blurred 9-slice is the natural surface to carry the border anyway. So B3/B5
here makes the **title bar** — the dominant, user-facing, animatable chrome — a
true per-window transform+image; the border follows via cheap damage repaint
until C3.

---

## 3. Architecture & Topology

All logic stays in `camellia_wm`. New file `camellia_wm/src/chrome_tile.rs`
(a per-window buffered chrome image, not pure — owns Flatland/sysmem handles),
driven by `wm.rs` / `viewport.rs`. The pure `render::chrome_diff` classifier
(already landed + tested) decides what each window needs.

### 3a. Scene-graph layout — flat per-window interleaving

Each window's title tile is attached to `viewports_transform` **right after its
own viewport**, so the child list is `[bodyA, titleA, bodyB, titleB, …]` in
bottom-to-top placement order:

```
root_transform
├── viewports_transform            (child 1) — windows, interleaved with chrome
│   ├── viewport A                 (body A)
│   ├── ChromeTile A               (title A — above body A, below window B)
│   ├── viewport B                 (body B)
│   └── ChromeTile B               (title B — topmost window's title)
└── chrome_surface.transform       (child 2, topmost) — snap-preview + hit regions
```

- **Why interleave, not a separate chrome layer.** A single chrome layer above
  *all* viewports meant a **lower** window's chrome drew over an **upper**
  window's body (title tiles and a shared-image border both did this — the
  observed bug). Interleaving `body, title` per window in placement order makes a
  window's title composite above its own body but **below** any window stacked
  higher, so a lower window can never draw over an upper one. The existing
  `layout_tiles` z-order reorder now reattaches each window's **viewport then its
  title tile** together.
- **The floating border ring + resize-handle squares are removed from the shared
  surface** (a single full-screen image cannot be interleaved per-window, so it
  reproduced the same over-draw). They are **deferred to Epic C**, where the
  window frame becomes a **per-window drop-shadow / 9-slice** (rounded, soft) that
  interleaves like the title tile. Until then a floating window is body + title
  bar; **resize stays fully functional via the invisible edge hit regions**
  (unchanged).
- **`chrome_surface` is demoted** to the drag snap-preview + WM hit-region host
  (topmost). Its B1/B2 triple-buffering, damage tracking, and release-fence
  rotation are unchanged; it just no longer paints per-window chrome.

### 3b. `ChromeTile` (new)

```
pub(crate) struct ChromeTile {
    transform_id: TransformId,     // child of chrome_tiles_root
    buffers: Vec<TileBuffer>,      // TILE_BUFFER_COUNT = 2 (double-buffered)
    pixmap: Pixmap,                // display_w x title_h CPU scratch
    ring: BufferRing,              // reuse render::buffer_ring (B1)
    stride_bytes, width, height,   // image = display_w x title_h (the strip)
    presented_index, pending_index,// swap + coalesce state (as in chrome.rs B1)
    pos: (i32,i32), scale: (f32,f32), opacity: f32,  // cached applied state
}
```

- **`new(flatland, allocator, id_gen, display_w, title_h).await`** — allocates
  `TILE_BUFFER_COUNT` title-strip sysmem buffers + images (SrcOver, so the
  transparent area reveals the viewport), creates the transform, commits buffer 0.
  The **only** async method.
- **`redraw(flatland, palette, cell_w, title_h, close_size, close_inset)`** —
  *sync.* Clears the strip pixmap, paints the title bar fill over `[0, cell_w)`
  and the close button near `cell_w` in **local** coordinates (the same fills as
  `chrome.rs`, offset to origin), picks a ring buffer (coalescing into
  `pending_index` like B1), copies into its VMO, `SetContent`. The title bar is
  always painted in the **focused** accent color; focus is conveyed by opacity
  (§3d), so a focus change never calls `redraw`.
- **`set_position` / `set_scale` / `set_opacity`** — *sync*, each a **no-op if the
  cached value is unchanged**. So calling them for every visible window each
  `layout_tiles` only actually issues a Flatland op for the windows that moved /
  scaled / changed focus — satisfying G2 ("moving one window touches only its
  transform").
- **`take_release_fence(sender)` / `release_buffer(idx)`** — same
  swap-present-scoped release-fence rotation as `chrome.rs` B1 (a tile's fence
  rides the shared WM present; see §3e).

### 3c. Lifecycle (async only at the edges)

- **Create:** when a `ChildView` (app viewport) is created — already an **async**
  point in `handle_message` — `ChromeTile::new(...).await` runs, the tile's
  transform is added under `chrome_tiles_root`, and it is inserted into
  `wm.chrome_tiles: HashMap<TileId, ChromeTile>`. Tile lifecycle == viewport
  lifecycle.
- **Destroy:** in `release_tile_resources` / dismiss, the tile's image, transform,
  and map entry are released alongside the viewport.
- **Hide (minimize / workspace park):** the window is absent from the
  arrangement; its tile is parked off-screen via `set_position(-9999,-9999)` (or
  `set_opacity(0)`) — resources kept, matching how viewports are parked today.

### 3d. Per-frame reconciliation in `layout_tiles` (sync)

`layout_tiles` gains a chrome-tile pass after it positions viewports:

1. `let new = self.model.arrange(root)` (already computed).
2. `let deltas = render::chrome_diff::diff(&self.prev_placements, &new)` — the
   tested classifier. Collect `raster_ids = { Appeared | Restyled | Resized }` —
   the windows whose chrome **content** changed.
3. For each visible placement `p` in `new`:
   - `tile.set_position(cell.x, cell.y)` — the move (no-op if unchanged → G2).
   - `tile.set_opacity(focus_opacity(p.focused))` — the focus cue (B5, G3).
   - Resize proxy: if `p.id` is the actively **grabbed-resize** tile, apply
     `tile.set_scale(scale_x, scale_y)` (the same proxy the viewport already
     uses) and **skip raster**; else `tile.set_scale(1,1)`.
   - If `raster_ids.contains(p.id)` (and not mid-grab): `tile.redraw(...)`.
4. Park every tile whose window is not in `new` off-screen.
5. `self.prev_placements = new`.

Because `set_*` are no-ops when unchanged, a pure move of window A issues exactly
one `SetTranslation` (A's) and nothing else (G2); a focus flick issues two
`SetOpacity`s and no raster (G3); a resize streams `SetScale` and re-rasters once
on release (G4 + D3-style proxy).

> **Single-delta caveat handled.** `chrome_diff::diff` emits one delta per window
> (priority mode > size > move > focus), so a window that both moved *and* changed
> focus reports only `Moved`. We avoid missing the focus update by **always**
> re-applying `set_position` **and** `set_opacity` from the current placement for
> every visible window (cheap no-op-guarded ops); the diff is used **only** to
> decide the raster set, never to gate transform state.

### 3e. B5 mapping (all Scenic-GPU, verified in `flatland.fidl`)

| State change | Realized as | Re-raster? |
|---|---|---|
| Move (drag / relayout) | `SetTranslation` on the tile transform | **no** |
| Focus dim / undim | `SetOpacity` (unfocused → `UNFOCUSED_OPACITY`) | **no** |
| Show / hide (minimize, workspace park) | off-screen `SetTranslation` (or `SetOpacity(0)`) | **no** |
| Resize (during drag) | `SetScale` proxy of the tile | no during drag |
| Resize commit / mode toggle / create | `redraw` into a ring buffer | yes (once) |

The B5 acceptance ("focus/move/hide cause no chrome re-rasterization") is the
direct consequence: those changes never enter `raster_ids`. This is already
asserted off-device by `render::chrome_diff`'s `is_all_transform_only` tests.

> **Focus cue changes from recolor to dim.** Today focus is a titlebar *recolor*
> (mauve vs. gray) — inherently a repaint. Under B5 every tile is painted in the
> focused accent color and the unfocused window is **dimmed via `SetOpacity`**, so
> the common focus flick is transform-only. This is a deliberate, minor visual
> change (unfocused reads as dimmed-accent, not gray); the recolor cue remains
> available as a `Restyled` per-tile repaint if we later prefer it (a C5 choice).

---

## 4. API & Protocol (FIDL) Design

**None.** No new FIDL, no `.cml` change. Uses only Flatland ops already in the
codebase (`CreateImage`, `SetImageDestinationSize`, `SetImageBlendingFunction`,
`CreateTransform`, `SetContent`, `AddChild`, `SetTranslation`, `SetScale`,
`SetOpacity`, `Present` with `release_fences`) plus `zx::Event` release fences.
Respects the four-protocol budget trivially.

One new internal message: `MessageInternal::ChromeTileBufferReleased { id, index }`
(the per-tile analogue of the existing `ChromeBufferReleased`) posted by a tile's
fence watcher to recycle its buffer.

---

## 5. Performance Impact Assessment

- **Per-frame ops.** A move = 1 `SetTranslation`; a focus flick = 2 `SetOpacity`;
  a workspace switch = N off-screen `SetTranslation`s. All are cheap GPU transform
  ops, **no CPU raster, no sysmem** — the core B5 win. No-op guards keep an
  unchanged window from issuing any Flatland op.
- **Raster.** Only on create / mode-toggle / resize-commit, into a pre-allocated,
  already-mapped VMO (no allocation on the raster path). A tile raster clears +
  paints a display-sized pixmap (CPU RAM) and copies it to the VMO; per-tile and
  infrequent, versus B1/B2's single full-screen surface.
- **Allocation discipline.** Sysmem is touched **once per window** (at insert),
  never per frame, per input event, or per resize step — satisfying the
  DEVELOPMENT_RECIPE "no allocation storms" / "coalesce resize" rules. The resize
  hot path is `SetScale` only.
- **Memory.** Title-strip image × `TILE_BUFFER_COUNT`(3) per window
  = `3 · display_w · title_h · 4` bytes ≈ **645 KB** at 1920×28 — small, bounded
  by window count, and realloc-free. (This is the "few hundred KB/window" the
  shared design targets — no full-window buffers.) Triple-buffered because a
  resize re-rasters the strip every frame; two buffers could exhaust and tear.
- **IPC.** Present coalescing (B4) still caps `Present()` at ≤1/frame; each tile
  contributes at most one release-fence watcher per in-flight swap.
- **Idle.** No arrangement change → no `set_*`, no raster, no present → 0 fps
  (unchanged from B1/B2).

---

## 6. Security Threat Model & Sandboxing

No capability, manifest, or routing change. The WM already owns the Flatland
session, the sysmem allocator, and Scenic focus; B3/B5 add only in-process
per-window transform/image bookkeeping and more `zx::Event` release fences (WM
-created, handed only to Scenic). Chrome tiles are WM-owned surfaces composited
above client viewports; clients cannot read or write them, and input isolation
(clients see only their own viewport's pointer/keyboard events) is unchanged.
Off-screen parking (not resource release) for hidden windows keeps a
minimized/parked app's chrome out of the scene without leaking it to other views.

---

## 7. Testing plan

- **Off-device (`fx test camellia_wm_tests`).** The decision core is already
  unit-tested in `render::chrome_diff` (move → `Moved` only; focus → `OpacityOnly`
  only; hide → `Disappeared`; `is_all_transform_only` = the B5 predicate;
  create/mode → raster). Add a small pure test for the local-coordinate
  `chrome_rects`/paint geometry helper if it is factored out of `chrome_tile.rs`.
  `ChromeTile` itself owns Flatland handles, so its behavior is validated on
  device, not unit-tested.
- **On-device (FEMU) checklist.**
  1. Launch two windows; both title bars render per-window (crisp, correct).
  2. **Move (G2):** drag one floating window — its title bar/border track the
     body smoothly; the *other* window's chrome does not flicker or move.
  3. **Focus (G3):** walk focus between windows — the focused window's chrome is
     full opacity, the unfocused is dimmed; no repaint flash.
  4. **Hide/show:** minimize (`Mod+Down`) then restore (`Mod+Shift+M`); workspace
     switch (`Mod+2`/`Mod+1`) — chrome parks/returns cleanly, no ghosts.
  5. **Resize:** edge-drag a floating window — chrome scales with the body during
     drag (proxy), snaps to a crisp re-raster on release; no sysmem crash.
  6. **Stacking:** overlap two floating windows; the raised one's chrome is above
     the other's; snap-preview (drag to edge) still shows above all chrome.
  7. Logs quiet: no `present failed`, no `release fence` errors, session stable.

---

## 8. Follow-ups (out of scope for this change)

- **C3 — per-window border/shadow 9-slice.** Promote the floating border ring
  (currently drawn in the shared `chrome_surface`) to its own per-window transform
  by folding it into C3's pre-blurred drop-shadow 9-slice — so a floating window's
  *border* also moves transform-only, and gains the soft shadow. Until then the
  border follows a moving window via cheap B2 damage repaint in the shared surface
  (a thin, ~1-frame-lag repaint — acceptable for v1).
- **D3 — resize scale-proxy polish.** This design already applies `SetScale`
  during a resize grab; D3 formalizes the eased commit-on-release.
- **C5 — optional accent-recolor focus cue** layered on the opacity cue.

## 9. Alternatives considered

- **Make `layout_tiles` async.** Rejected: cascades `async` across ~20 sync call
  sites and the focus/pointer/keyboard paths — large and risky (§2).
- **Cell-sized tiles with per-resize realloc.** Rejected for the first cut: the
  realloc is async and would either re-introduce the async cascade or a
  per-pointer-move sysmem churn (the A1 crash class). Deferred to B3.1 with a
  coalesced async envelope-grow.
- **Keep the single full-screen chrome surface, add per-window transforms via
  image sample regions.** Rejected: a moved window's chrome pixels live at the new
  location in the shared image, so positioning could not be transform-only — it
  defeats G2.
- **Single- / double-buffered tiles.** Rejected: a resize re-rasters the strip
  every frame, so fewer than three buffers can exhaust the ring and fall back to
  overwriting the on-screen buffer (tearing). `TILE_BUFFER_COUNT = 3` matches the
  B1 shared surface and stays tiny (~645 KB/window) because the strip is only
  `title_h` tall.
