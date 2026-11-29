# D3a — The sliced title bar: resize without re-raster, and without stretch

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D3a** — the third option in
D3's open decision. Depends: C1 (title text), C2 (rounded corners + window
controls), C5a (the per-window frame transform), B6 (the shaped-title cache).
Sibling in spirit: **B11** ([b11_resize_envelope.md](b11_resize_envelope.md)),
whose principle this borrows.

## 1. Goals & Non-Goals

**Goals**

- A window-manager-decorated window can be resized with **zero titlebar
  raster** in the common case, and with **no stretching of any glyph, letter
  or corner**.
- The rasters that remain (focus, retitle, theme, maximize) become **scoped to
  the part that changed** instead of repainting the whole strip.
- The shaped-title cache stops missing once per frame of a horizontal drag.
- On-screen pixels at rest are **unchanged**: this is a re-plumbing of how the
  same picture reaches the screen, not a restyle.

**Non-Goals**

- Not a change to `layout_tiles`, the ring, the shadow or the frame. The
  tile's root transform keeps its current identity and API, so C5a, D1, D2 and
  C6 are untouched.
- Not a shared cross-window texture. C3's shadow and C5's ring share one
  texture for the whole desktop; a header cannot, because its contents depend
  on per-window focus, state and title. Each window keeps its own buffer.
- No new FIDL, no new capabilities, no manifest change.
- Not the client's own content. A CSD window has no WM titlebar at all (C6)
  and is unaffected.

## 2. The problem, measured

`reconcile_chrome_tiles` treats `WindowDelta::Resized` as a re-raster trigger,
so during a resize drag `ChromeTile::redraw` runs once per present (D7 made it
once per *frame* rather than once per event, which is as far as D7 went). Each
of those runs:

1. clears the **entire** pixmap — which is `display_width x title_bar_height`,
   not the window's width (`chrome_tile.rs`'s `redraw`);
2. re-fills the background, re-applies the corner mask, and rebuilds **seven
   tiny-skia paths** for the three control glyphs from constant geometry;
3. re-shapes the title. The B6 cache keys on `avail_px`
   (`render/title_cache.rs`'s `Variant`), and `avail` is a linear function of
   the window's width, so **every distinct width during a horizontal drag is a
   cache miss** — a fresh `cosmic_text::Buffer` and shaping pass, twice for a
   fitting title and about eight times for one that ellipsizes. The insert then
   evicts, by a linear scan, and the drag's own entries win LRU, so a long drag
   also flushes every *other* window's shaped title;
4. `copy_pixmap_to` writes **all** `display_width` columns into the buffer VMO.

Cost is therefore **independent of the window's actual size**: ~361 KB memset
plus ~361 KB VMO write per frame at 1920 x 47, ~722 KB each at 4K, whether the
window is 400 px wide or full width. None of it is currently counted — the
`on_raster` metric is only wired to the *shared* chrome surface, not to the
per-window tiles, which is why `chrome_bytes_written_total` has never shown
this.

**And the obvious fix is the wrong one.** D3's option (b) — pin the tile at its
start width and `SetScale` it with the body, A1's proxy applied to chrome — is
cheap and removes all of the above, but it stretches the letters, the glyphs
and the rounded corner for the length of the drag. That is the thing this task
exists not to do.

## 3. The principle, borrowed from B11

B11 has two halves:

1. **Allocate an envelope once, larger than you need**, so a size change is
   never an allocation.
2. **Then express the size change as `SetImageSampleRegion` +
   `SetImageDestinationSize`** — re-*crop* the picture rather than re-*draw*
   it.

The title tile already does the first half: it is allocated once at insert, at
display width, and never reallocated (that is exactly why it is display-width
in the first place). It has never done the second half.

The reason it cannot do the second half *as it stands* is that the header is
not width-invariant. Crop the right edge and you cut the close button in half.
The three controls are anchored to the **right**, the rounded corner and
padding to the **left**, and the title floats in the **middle**.

**So slice it.** This is the same move C3 and C5 already made — cut the surface
into pieces that are each individually invariant under the size change, and let
only the piece that carries *no* recognisable shape be stretched.

## 4. Architecture

### 4.1 Four pieces instead of one image

| Piece | Width on screen | What a resize does to it |
|---|---|---|
| **Left cap** — rounded top-left corner | `corner_radius` | nothing |
| **Mid** — flat header background, sampled **one pixel wide** | whatever is left | one `SetImageDestinationSize` |
| **Right cap** — the control row + rounded top-right corner | `controls_reserved_width` | one `SetTranslation`, and a narrowed sample when a control drops |
| **Title** — the shaped text on its own background | the text's width | one `SetTranslation` |

The first three tile `[0, cell_w)` exactly, with no gap and no overlap. The
title is a fourth, **opaque** piece laid over the mid span (§4.4).

The only stretched piece is a single column of flat colour, so "not stretched"
and "no raster" stop being in tension: **every pixel a human can identify as a
shape lives in a piece that is neither scaled nor redrawn.**

### 4.2 Topology

The tile's root transform is unchanged — same id, same parent, same
`set_position` / `set_opacity` API — so C5a's frame, D1's animation target, C6's
detach-before-release and `attach_window_surfaces`'s z-order all keep working
untouched. What changes is that the root gains four children:

```text
chrome_tile.transform_id            SetTranslation (constant since C5a), SetOpacity
  |- left cap    SetTranslation(0, 0)                    sample: fixed
  |- mid         SetImageDestinationSize(mid_w, h)       sample: 1 px column
  |- right cap   SetTranslation(cell_w - reserved, 0)    sample: rightmost `reserved` px
  \- title       SetTranslation(title_x, 0)              sample: leftmost `text_w` px
```

This mirrors `ring_tile.rs`'s `WindowRing` exactly: a root that carries
position and gating, children that carry sample regions and destinations, and
a per-child cache so every setter is a no-op when unchanged.

### 4.3 One buffer, laid out as an atlas

All four pieces are baked side by side into the **same** buffer the tile
already allocates, so nothing about the sysmem path changes. `CreateImage`
places no uniqueness constraint on `vmo_index` (verified in C3,
`flatland.cc:1452-1530`), which is what lets four images be four *views* of one
buffer — the same trick that makes C3's eight shadow slices one texture.

```text
0            cap_l        cap_l+1                cap_l+1+cap_r          atlas_w
|- left cap -|- mid 1px -|------ right cap ------|------- title -------|
```

with

- `cap_l = MAX_CORNER_RADIUS` (32) — baked at the maximum so a *live* radius
  reload is absorbed without reallocating;
- `cap_r = controls_reserved_width(display_w) + MAX_CORNER_RADIUS` — wide
  enough for the full control row and for the top-right arc;
- `title_w = display_w - cap_l - cap_r`, which is comfortably more than the
  widest `avail` any window can ask for, and is enforced rather than assumed
  (§4.5);
- so `atlas_w = cap_l + 1 + cap_r + title_w = display_w + 1`.

**The atlas is one pixel wider than today's strip.** Memory is unchanged in
every practical sense: the same three buffers, +47 x 4 x 3 = 564 bytes per
window.

### 4.4 Why the right cap is width-invariant, and why the title is opaque

Two things fall out of existing code rather than being designed here.

**The control row is right-anchored and drops from the left.**
`control_icons::control_layout` walks outward from the strip's right edge and
`break`s when the next button would cross the left inset, so the surviving
controls are always the **rightmost** ones and each survivor's distance from
the right edge is a constant. Baking the cap with all three controls and
sampling its rightmost `controls_reserved_width(cell_w)` pixels therefore
reproduces *any* narrower window's control row exactly, with **no raster** —
including the moment a control drops. That is a stronger property than the
design needed and it is worth not breaking: it holds only because positions are
measured from the right edge.

**The title piece is baked with the header background behind it, opaque.**
The alternative — a transparent piece composited over the mid — would move the
text's antialiasing from tiny-skia's sRGB blend to Scenic's linear-light blend,
which is a real and visible difference in glyph weight (the C0 decision-8 family
of trap). Baking the background behind the glyphs keeps the exact tiny-skia
`blend_straight_over` path C1 established, so the pixels are identical to
today's. The piece then simply *replaces* the flat mid where it sits, which is
correct because the mid is flat.

Consequence: the title must never intrude into a cap, or it would square off a
rounded corner with its own opaque background. `centred_title_x`'s left clamp
therefore becomes `max(title_padding + ring_width, cap_l)`. With the shipped
theme that is `max(11, 12) = 12` — a **one pixel** difference, and only in the
already-degenerate case of a title long enough to be clamped hard left.

### 4.5 The geometry, and the invariants that keep it legal

`SetImageSampleRegion` **errors** if the rect leaves the image
(`flatland.fidl:888-905`) — an off-by-one is a channel teardown, not a smear —
so the arithmetic is pure and property-tested, exactly as `nine_slice.rs` is.

For a strip of width `cell_w`, with `reserved = controls_reserved_width(cell_w)`
and `radius` the live corner radius:

```
r_w  = max(reserved, radius) clamped to cell_w      # right cap on screen
l_w  = min(radius, cell_w - r_w)                    # left cap on screen
mid_w = cell_w - l_w - r_w
```

Clamping keeps the **outer** edge of each cap, so a window too narrow for both
loses the inner half of a cap rather than its silhouette — the same rule
`nine_slice::slices` states for small windows, for the same reason.

Samples: the left cap takes its leftmost `l_w` columns, the right cap its
**rightmost** `r_w`, the mid its single column, the title its leftmost
`text_w`. Two invariants make every one of those legal by construction and are
asserted by tests:

1. `l_w <= cap_l` and `r_w <= cap_r`, because `radius <= MAX_CORNER_RADIUS` and
   `reserved(cell_w) <= reserved(display_w)`;
2. `text_w <= title_w`, because the title is fitted to
   `min(avail, mid_w, title_w)` rather than to `avail` alone.

### 4.6 Re-shaping is quantised, which is what fixes the B6 miss storm

The title's shaped width is needed **every** layout pass (to place it) but must
be recomputed almost never. So the tile caches it, and the fit width is
quantised:

```
fit_avail(avail) = avail - (avail % 32),  or avail when avail < 32
```

A re-shape is scheduled only when `fit_avail` *changes*. A 400 px drag
therefore costs at most ~12 shaping passes instead of ~400, and the B6 cache
key — which is this same quantised number — stops churning, so those 12 are
mostly hits on the way back. The visible cost is that a title may be fitted to
up to 31 px less room than it strictly has; for any title short enough to fit
whole (all of B8's) it changes nothing at all.

### 4.7 Which pieces a change dirties

`reconcile_chrome_tiles` stops answering "does this tile need a raster?" with a
bool and starts answering "which pieces?" with a 4-bit mask.

| Change | Pieces re-rastered | Bytes (1920 x 47) |
|---|---|---|
| Resize / move | **none** | **0** |
| A control drops or returns | **none** (the sample narrows) | **0** |
| Focus | right cap + title | ~52 KB |
| Retitle | title | ~28 KB |
| Maximize / snap / restore (glyph + rounding) | both caps | ~30 KB |
| Theme reload, or a window appearing | all four | ~361 KB, once |

Compare the status quo, where every one of those rows is ~361 KB and the first
row happens sixty times a second.

Per-buffer correctness under partial writes is the B2 rule applied at piece
granularity: each of the three buffers carries a 4-bit dirty mask, a raster sets
that piece's bit in **every** buffer, and a rotation copies only the pieces
whose bit is set for the buffer being acquired. Stale pixels outside a piece's
current sample region are never sampled, so narrowing a piece needs no
clearing.

## 5. API & Protocol design

**No FIDL.** The Camellia protocol budget is untouched — this is entirely
internal to `camellia_wm`.

New pure module `camellia_wm/src/render/header.rs`, in the shape `ring.rs` has
(geometry + painters, no Flatland):

- `HeaderPiece` (4 variants) and `PieceMask` — the dirty set;
- `HeaderAtlas` — the bake layout and `width()`;
- `slices(atlas, cell_w, reserved, radius, title) -> [Option<HeaderSlice>; 4]`,
  returning by array so the per-frame path allocates **nothing**;
- `fit_avail`, `title_avail`, and the clamped `centred_title_x` rule;
- `paint_left_cap` / `paint_mid` / `paint_right_cap` / `paint_title_bg`, pure
  over a `PixmapMut`.

`chrome_tile.rs` keeps `ChromeTile`'s external surface (`transform_id`,
`set_position`, `set_opacity`, `take_release_fence`, `release_buffer`,
`release_resources`) and replaces `redraw` with two calls:

- `set_geometry(flatland, cell_w, metrics, radius)` — every layout pass,
  no-op-guarded, never rasters;
- `raster(flatland, &TileDraw, fonts, PieceMask) -> bytes` — only the pieces
  that changed.

## 6. Performance Impact Assessment

**The input/render hot path allocates nothing.** `slices` returns a fixed-size
array; the dirty mask is a `u8`; the control layout is computed once per
*raster* rather than twice per frame; the shaped title comes from a cached
`Arc`. This is the "no allocation storms" standard in the recipe, and it is the
half of the current design that most clearly violates it.

**Bandwidth.** A resize drag goes from ~722 KB touched per frame (any window
size, any window count with more than one resizing — though only one can be) to
zero. A focus change goes from ~361 KB to ~52 KB.

**IPC.** More Flatland calls at steady state, fewer under load. Per window:
4 extra transforms and 9 extra images (12 total over the same 3 buffers)
created once at insert; `ring_tile.rs` already creates 19 transforms and 16
images per window, so this is in family. A resize frame issues 2-3 no-op-guarded
Flatland calls per window instead of one `set_content` plus a 361 KB memcpy. All
of it coalesces under B4's single present, unchanged.

**Memory.** +564 bytes per SSD window (the atlas's one extra column x 3
buffers). No new allocations at any other point in the lifecycle.

**Observability.** Two new counters under `root/render/`, closing the gap noted
in §2: `header_rasters_total` (piece rasters, not tile rasters) and
`header_bytes_written_total`. The acceptance is stated directly on them — see
§8.

**Known limitation, inherited not introduced.** The atlas is sized at insert
from the config in force then, so a live reload that *grows* `title_bar_height`
still clips the strip until the window reopens. That is C2's existing caveat;
`cap_l` and `cap_r` are baked at their maxima specifically so radius and control
metrics do **not** join it.

## 7. Security Threat Model & Sandboxing

None. No new capability, no manifest change, no new component. The title text
handled here is already sanitised by `wm::sanitize_client_title` (C1b) before it
reaches the renderer, and this task does not widen where it comes from. The WM
keeps sole ownership of chrome pixels; nothing here is reachable by a client
except through the existing `WindowSelf.SetTitle`.

## 8. Automated testing instructions

`fx test camellia_wm_tests --test-filter header` — pure, no device:

1. **Tiling.** For random `cell_w`, `reserved` and `radius`, the three
   background pieces' destinations tile `[0, cell_w)` exactly: no gap, no
   overlap, none extending past `cell_w`.
2. **Every sample is inside the atlas.** The property that turns an off-by-one
   from a channel teardown into a red test, stated over the same random sweep.
3. **The right cap is width-invariant.** For a wide window and a narrow one
   that drops a control, each surviving control's on-screen rect (dest origin
   plus its offset within the cap) equals `control_layout`'s answer for that
   window — i.e. the sliced picture and the hit-test agree, which is the C7
   "single hit truth" property re-stated across the new seam.
4. **Small windows keep their silhouette.** Below `l_w + r_w` the caps clamp
   from the inside and the mid disappears, rather than any piece going negative
   or a sample leaving the atlas.
5. **The title never intrudes into a cap** and never exceeds the baked piece,
   for random titles and widths — the §4.4 and §4.5(2) invariants.
6. **`fit_avail` is monotone and quantised**: it never exceeds `avail`, never
   changes for a width change under the quantum, and equals `avail` below it.
7. **Piece painters.** The left cap's top-left pixel is transparent when
   rounding is on and opaque when it is off; the mid column is exactly the
   header colour at every row; the right cap paints ink in each control's box.
8. **Dirty-mask bookkeeping** (in `chrome_tile.rs`, over the pure parts): a
   raster marks the piece dirty in every buffer; acquiring a buffer clears only
   what it copied; a rotation with nothing dirty copies zero bytes.

## 9. On-FEMU QA

Detailed operator steps are in §10. The acceptance, in one line each:

- **`header_bytes_written_total` does not move during a resize drag.** This is
  the whole task, and it is a counter rather than a judgement. *(Amended by
  §12: as first shipped this was false — the caps and the mid cost nothing, as
  designed, but the title re-fit cost one raster per 32 px. §12.2 is the fix,
  after which a title that fits costs nothing for the whole drag and an
  ellipsized one keeps the bounded per-quantum cost.)*
- **`title_shape_misses_total` rises by at most one per 32 px of width
  travelled**, not by one per frame — and not at all while the title fits.
- **B8's goldens still pass**, which is the statement that the picture is
  unchanged — the same role they played for D2's transitions.
- **The header does not stretch**, judged by eye during a slow drag, which is
  the requirement no counter can express.

---

# 10. Build (2026-08-29) — built, unit-tested, and partly QA'd on FEMU

`fx test camellia_wm_tests`: **442 passed, 0 failed** (14 new, in
`render/header.rs`). Built clean with `fx build //src/camellia
//build/images/updates` and running on FEMU.

## 10.1 What shipped

* `render/header.rs` — the pure half as designed: `HeaderPiece`, `PieceMask`,
  `HeaderAtlas`, `slices`, `cap_widths`, `title_avail`, `fit_avail`,
  `piece_copy_bytes`, `title_x`, and the four painters.
* `chrome_tile.rs` — rebuilt as the Flatland half in `ring_tile.rs`'s shape:
  one root transform (unchanged id and API) over four piece transforms and
  twelve images across three buffers, plus the per-buffer dirty mask,
  `set_geometry` and `raster(.., PieceMask)`.
* `viewport.rs::reconcile_chrome_tiles` — answers "which pieces?" instead of
  "raster or not?", and calls `set_geometry` for every window every pass.
* `wm.rs` — `rendered_caps` (§10.2), the atlas-aware tile construction, and two
  new Inspect counters under `root/render/`.
* `render/control_icons.rs` — `control_layout` returns an inline `ControlRow`
  instead of a `Vec` (§10.3).

## 10.2 One thing the design missed: the caps needed their own companion check

`rounding_for` and the maximize glyph both come from the A6 window state. Before
D3a they never needed watching, because every state transition also changes the
window's rect and a rect change re-rastered the whole strip. **D3a removes that
raster, so it removes the signal with it** — a maximize would have kept its
square corners and its old glyph until something else dirtied the caps.

`rendered_caps` is the fix, and it is the *third* instance of the pattern C1
established for retitling (`rendered_titles`) and C2 §11 needed for focus
(`rendered_focus`). Worth stating once, because there will be a fourth:
**whenever a raster stops being a side effect of a geometry change, whatever
used to ride that geometry change needs a companion check of its own.**

## 10.3 `control_layout` had to stop allocating

D3a makes `controls_reserved_width` a **per-frame, per-window** call — the
geometry path needs it on every layout pass — and it was building a `Vec` each
time, three times per window per frame across `title_avail`, `cap_widths` and
`set_geometry`. That is precisely the allocation storm this task exists to
remove, reintroduced by its own fix.

`ControlRow` is a fixed-capacity inline row (three slots, `Deref<Target =
[ControlSlot]>`), so every existing call site reads unchanged and the per-frame
path allocates nothing.

## 10.4 What the device run showed

Measured with two `hello_world_app` windows (SSD) and one `cosmic_gallery_app`
(CSD, no tile), on the packaged theme (`title_bar_height = 47`,
`corner_radius = 12`):

* **A window opening costs 4 piece rasters**; **the window losing focus costs
  2** (the control cap and the title), exactly the §4.7 table. Observed as
  `header_rasters_total` moving +4 then +6.
* **Idle is idle.** 25 s with three windows open moved neither counter, and
  `layout_passes_total` stayed at 6 — B4's zero-work-when-idle property is
  intact.
* **A full raster of a fresh window's header cost 54,520 bytes**, against the
  ~361 KB the pre-D3a strip wrote for the same event. That is not the headline
  number — the headline is that a *resize* now writes zero — but it is a 6.6x
  improvement on the one raster that was already unavoidable, because the title
  piece copies only its ink width rather than the full display width.
* **The screenshot verifies the picture, structurally.** The focused SSD
  header spans x=115..1256 with **no discontinuity** anywhere in the flat span
  (so the cap/mid/cap joins are seamless); the three control glyphs sit at
  x≈1151, 1191, 1231 — pitch 40, matching C2's measurement; the title ink runs
  x=635..736, whose centre 685.5 is exactly the strip's centre; and the top-left
  corner shows a clean antialiased arc with the ring nesting into it.

**One number that looks wrong and is not.** A raster immediately after a buffer
rotation copies more than the pieces it dirtied, because a cold buffer owes
*everything*. That is the per-buffer dirty mask doing its job, it can happen at
most `TILE_BUFFER_COUNT - 1` times in a window's life, and it never happens on a
resize — a resize triggers no raster, so it triggers no rotation.

## 10.5 B8: nine crops bit-exact, one intended change

The goldens were re-run and **9 of 10 crops reproduced at `worst=0`**, which is
the statement that D3a left the resting picture alone.

The tenth — `floating_ssd/controls` — failed at 19 of 8064 pixels (0.236%),
**all in the soft tier, zero hard failures**, with deltas of 1 to 11 confined to
the antialiased edges of the glyph strokes and going in **both** directions. No
glyph moved: the ink positions are identical.

The cause is that the control glyphs are now rasterized at the atlas's origin
rather than ~1150 px along the strip, and **tiny-skia's path rasterization is
not bit-exactly translation-invariant** — its analytic coverage comes out a
level or two different for the same shape at a different x. That is the same
fact B6 §8.1 pinned for *text*, and B6's answer was the same one D3a arrives at
independently: bake at the origin and add the offset afterwards.

The `title` crop moved for the same reason and by the same amount — 73 of 11,872
pixels, max delta 11 — but **stayed inside its budget and passed**, which is
worth noting because it means the failure and the pass were the same phenomenon
at two different crop sizes. Both goldens were regenerated and are committed
with the change.

Worth keeping: **this is the strongest argument for the tolerance model B8
built.** A three-tier comparator was easy to dismiss when 9 of 10 crops came
back at `worst=0`; here it is the difference between a re-plumbing that shifted
no pixel and one that did, and only the hard tier staying at 0 says which.

## 10.6 What cannot be verified here

**The headline acceptance — that a resize drag writes zero bytes — needs a
pointer drag, and no input can be synthesised on this FEMU at all**
(`InputDeviceRegistry` unreachable; `input-tools` will not resolve). This is the
same standing blocker that gates B8's snap scenarios, D2's minimize/restore
animation QA and H6, and it is why §11 is a hand pass rather than a script.

What *is* mechanically verified without input: the piece-mask accounting, idle
quiescence, the structural picture, and 9 of 10 goldens. What is not: the resize
drag itself, the ellipsis re-fit as a window narrows past its title, and the
grab from the **left** edge, which moves the origin as well as the size and is
the case D3's own entry flags as never having been checked.

---

# 11. Manual QA on FEMU — the operator's steps

Everything below needs a **real mouse on the emulator window**, because §10.6's
blocker means none of it is scriptable. The session is up on the D3a build with
`fx serve` running.

Two SSD windows and one CSD window is the right scene:

```bash
ffx session add fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm
ffx session add fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm
ffx session add fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm
```

The counter to watch throughout:

```bash
ffx inspect show core/session-manager/session:session/camellia_wm \
  | grep -E 'header_rasters_total|header_bytes_written_total|title_shape_'
```

## 11.1 The headline: a resize writes nothing

1. **Note both header counters.**
2. **Drag the right edge of an SSD window slowly** back and forth through a few
   hundred pixels. Take your time — several seconds of continuous dragging.
3. **Read the counters again.** `header_cap_rasters_total` must be
   **unchanged** — that is the slicing, and it is unconditional.
   `header_title_rasters_total` must also be unchanged **while the title
   fits**; once the window is narrow enough to ellipsize it, expect at most one
   per 32 px of further travel (§12.2).

That is the whole task, and it is a number rather than a judgement. Before D3a
this drag wrote roughly 361 KB *per frame*. If `header_bytes_written_total`
climbs during the drag, D3a is not working and the rest of this list is moot.

`title_shape_misses_total` may rise by **one per ~32 px of width travelled**
(the §4.6 quantum). It must not rise once per frame.

## 11.2 The other half: nothing stretches

Do the same drag again and **watch the header instead of the counters**:

4. **The three control glyphs must stay crisp and stay the same size**, riding
   the right edge. Any smearing or growth means the cap is being scaled rather
   than repositioned.
5. **The title must stay crisp and stay centred**, sliding as the window
   resizes.
6. **The rounded top-left corner must not change shape.**
7. **Look for a vertical seam** where the flat background meets either cap —
   a line, a colour step, a one-pixel gap. There must be none. This is the
   failure mode a sliced surface has that a single image does not, and it is
   most visible mid-drag.

## 11.3 The narrowing cases

8. **Drag the right edge in until the window is narrow.** The title should
   ellipsize; the controls should drop **one at a time, minimize first, then
   maximize**, each disappearing cleanly with the survivors staying exactly
   where they were. A control that jumps sideways as another drops means the
   §4.4 right-anchoring assumption is broken.
9. Keep going until the window is **narrower than the control row**. It should
   degrade to a rounded stub rather than showing a clipped glyph, a gap, or the
   desktop through the middle of the header.
10. **Widen it back out.** Everything must come back, and the title must
    re-expand. It may lag the exact available width by up to 31 px (§4.6) —
    that is the quantum, not a bug — but it must not stay ellipsized.

## 11.4 Resizing from the left and the top

11. **Drag the left edge.** This moves the window's origin *and* its size, and
    D3's own roadmap entry flags it as never having been checked on device. The
    controls must stay glued to the right edge and the title must stay centred
    while the whole window travels left.
12. **Drag the top edge**, and then a **corner**. The header should keep its
    height and simply move.

## 11.5 What must not have regressed

13. **Click between the two SSD windows.** The title text and the control glyphs
    recolour (accent when focused, grey when not) while the ring crossfades —
    D4's behaviour, unchanged. `header_rasters_total` should move by **2 per
    window involved**, not 4.
14. **Maximize** (`Mod+Up`, a double-click on the title bar, or the WM's own
    maximize control). The corners must go **square** and the maximize glyph
    must swap to the restore glyph. **This is the case §10.2 nearly lost** —
    before `rendered_caps` it would have kept round corners and the old glyph.
    Restore, and both must come back.
15. **`Mod+Left` / `Mod+Right` snap.** A left half-snap must show **square left
    corners and round right ones** (C2's per-corner rule, inherited through the
    caps).
16. **Retitle.** The gallery and `camellia_play` set their own titles; watch one
    appear and confirm only the title moves, not the controls.
17. **`Mod+Space`** into tiling and back, and **minimize / restore**: D2's
    transitions must animate as before. The header scales with the frame during
    a transition — that is the animation, and it is expected.
18. **Live theme reload.** Edit `/data/.../camellia.toml` (see D4 §12.3 for the
    path) and press a key to trigger A4's keyboard-gated reload. Every header
    must repaint fully — all four pieces — not just some of them.

## 11.6 Counters to check at the end

```
header_rasters_total        moved only for the events in 11.5, never for 11.1-11.4
header_bytes_written_total  same
chrome_bytes_written_total  unchanged by all of the above (the *shared* surface)
title_shape_misses_total    a handful, not hundreds
presents_total              stops advancing when you stop touching anything
```

The last one is B4's idle property, and it is worth re-checking because D3a adds
Flatland calls to a path that runs every layout: if the desktop does not settle
to 0 presents/s when idle, something in `set_geometry` is not no-op-guarded.

---

# 12. First FEMU measurement (2026-08-29) — the mechanism was right, the re-fit rule was wrong

The operator ran §11 with two SSD windows. The slicing worked exactly as
designed on the first pass — the visual checks all passed, controls dropped one
at a time with the survivors not moving, and maximize squared the corners and
swapped the glyph. But **the counters moved during a resize**, which §9 and
§11.1 both said they must not.

## 12.1 The numbers, and what they decompose to

| Action | `header_rasters_total` | `header_bytes_written_total` | `title_shape_misses_total` |
|---|---|---|---|
| Two SSD windows open | 15 | 278,052 | 3 |
| A right-edge resize | +25 | +479,588 | +18 |
| A left-edge resize, narrowed right down | +82 | +972,336 | +65 |
| Tiling toggle, in and out | +71 | +1,337,620 | +26 |
| **One small resize** | **+3** | **+49,068** | **+3** |
| Shrink until the title ellipsizes | +28 | +333,888 | +21 |

**The small resize is the decisive row**, and it is the one worth reading
first: 49,068 / 3 = **16,356 bytes per raster, which is exactly `87 x 47 x 4`**
— one title piece at that window's ink width. Three rasters, three shaping
misses, one-to-one.

So during a resize the caps and the mid raster **zero times**, and the copy is
scoped to the title's ink rather than to the display width. Everything §4 claims
about the slicing is true and measured. **The entire remaining cost of a drag
was the title re-fit**, at one per 32 px of travel.

## 12.2 The rule was re-deriving an answer it already had

§4.6 quantised the *fitting width* and then re-fitted whenever that quantised
number changed. That fixes the B6 cache thrash it was designed to fix, and it is
what makes the ratio 1 per 32 px rather than 1 per frame — a genuine ~30x
reduction on the pre-D3a per-frame shaping.

But it is answering the wrong question. `fit_middle_ellipsis` returns the
**identical text at the identical width** for every `avail` at or above the
title's own ink, so for a title that fits, every one of those re-fits produced a
byte-for-byte copy of the result already in hand — and then re-rastered and
re-copied the piece on the strength of it.

The trigger that actually changes the answer is
[`header::needs_refit`]:

1. **`ink > avail`** — it no longer fits. Checked **exactly**, not quantised,
   because an overflowing title would run under the window controls. This is a
   correctness condition and it is the reason the quantum cannot simply be
   raised.
2. **ellipsized, and the quantised room changed** — only a shortened title can
   show *more* text when the window grows, and only at quantum granularity, so a
   long title still costs at most one re-fit per 32 px.

**A title that fits and keeps fitting now costs nothing at all for the whole of
a drag**: it is repositioned by one `SetTranslation` and never re-shaped. §9's
acceptance is therefore true as stated for the common case, and honestly
qualified for a title long enough to be ellipsized — which is the case the last
row of the table above measures, and the one that keeps a bounded cost by
design rather than by accident.

## 12.3 A counter split out, because the arithmetic should not have been necessary

Learning that the title was the whole cost required dividing bytes by rasters
and recognising `87 x 47 x 4`. That is a fine piece of detective work and a bad
way to run an acceptance, so the counter is now split:

- `header_title_rasters_total` — title-piece rasters;
- `header_cap_rasters_total` — the two caps and the mid.

A resize should move neither. A focus change moves `cap` by 1 and `title` by 1
per window involved. A state change moves `cap` by 2. If a future change makes a
drag expensive again, one glance says which half.

## 12.4 The lesson

**Quantising a cache key and quantising a recompute are different decisions, and
D3a conflated them.** The quantum belongs on the *key*, where it stops the B6
cache thrashing; the *recompute* wants a predicate over what would actually
change. Getting the first one right made the second one's cost small enough
(1 per 32 px, ~16 KB) that it survived the design review, the unit tests and the
structural device checks — and only a counter read during the exact gesture the
task exists to make free could show it.

Which is the same shape as D2 §10.5's rule, one level down: **every mechanical
check here is about the resting states, and this task is about what happens
between them.** The unit tests covered the slice arithmetic, which was correct;
B8 pinned the settled picture, which was unchanged; the defect lived in the
frames in between, and a hand pass with a counter open is what found it.

## 12.5 One edge case the corrected rule opened, and closed

Writing §12.2's predicate introduced a way to lose a title permanently, caught
by reasoning about the rule rather than by a test failing.

When the window is too narrow to show *anything*, `draw_title` records
`ink = 0`. Under clause 1 (`ink > avail`) that is never true again, so with
`ellipsized: false` the title would never be re-fitted — **dragging a window
narrow and back would lose its title for good**. The state is recorded as
`ellipsized: true` instead, which is literally what it is: there is text, and it
is not being shown. Clause 2 then brings it back at the next quantum.

A genuinely **empty** title keeps `ellipsized: false`, because it has nothing to
come back to and re-fitting it forever would be pure waste. Both are pinned by
tests. The distinction is the whole content of the case: *withheld* and *absent*
look identical in the ink width and must not behave identically.

---

# 13. Close-out (2026-08-29) — QA'd on FEMU, acceptance met

Operator hand pass on the corrected build (§12.2, §12.5). **All of §11 passes.**

| check | before | after | result |
|---|---|---|---|
| Expand right, title fitting | 384272 / 14 / 7 / 4 | **384272 / 14 / 7 / 4** | zero bytes, zero rasters, zero shapes |
| Shrink a few hundred px, title fitting | unchanged | unchanged | zero |
| Shrink to ellipsis, controls dropping | 14 caps | **14 caps**, +25 title | caps never moved |
| Expand back out | — | unchanged | zero |
| Left-edge drag, both directions | — | unchanged | zero |

*(counters in the order `header_bytes_written_total / header_cap_rasters_total /
header_title_rasters_total / title_shape_misses_total`.)*

Three things this establishes that no test in the repo could:

1. **A resize is free.** Not "cheap" — the counters are *bit-identical* across a
   multi-second drag in both directions. §9's acceptance is met as stated.
2. **`header_cap_rasters_total` never moved once**, across the whole session,
   including the range where controls were dropping one at a time. §4.4's
   claim — that the right cap is width-invariant because `control_layout`
   anchors right and drops from the left, so a narrower window samples fewer of
   one baked row — is confirmed on device rather than only in a unit test.
3. **The ellipsis path costs what it should**: +25 title rasters at ~7 KB each
   across the full travel, the ink being short precisely because the title is
   ellipsized. Against ~361 KB *per frame* before D3a.

The header was judged correct by eye throughout — no seam where the caps meet
the stretched middle, no smearing, controls and title crisp at every width.

---

# 14. Status

**Done.** Built, unit-tested (447 in `camellia_wm_tests`, 18 of them new here),
and QA'd on FEMU across two operator passes — the first of which found §12's
re-fit rule and is the reason this document has a §12 at all.

Two follow-on changes landed on top of it the same day, both by request and both
recorded in their own designs rather than here, because they are about *what the
chrome is* rather than *how it reaches the screen*:

- **Round corners survive maximize and snap** —
  [c2_rounded_corners.md](c2_rounded_corners.md) §13. It reached the header caps
  for free through D3a's `rendered_caps`, which is the companion check §10.2
  had to add precisely because a resize no longer rasters.
- **Fullscreen suppresses all WM chrome** —
  [c6_csd_detection.md](c6_csd_detection.md) §11. Its grey-gutter bug is a good
  companion to D3a's own lesson: *gating a surface off is not the same as
  removing what it was covering*, next to *quantising a cache key is not the
  same as quantising a recompute*.

What is left for H0 on the NUC is the 4K reading of the rasters D3a did **not**
remove — focus, retitle, a state change — which are now a small fraction of a
full strip. The honest expectation is that they do not matter.

---

# 15. The header did not fade correctly (2026-08-29)

Operator report, during D3b's QA: *"after a few animations the minimize
animation SSD header text title looks like solid background — it does not fade
with the rest of the window and stays relatively black around the text only,
while the rest of the grey header fades normally."*

## 15.1 Flatland has no group opacity

From `flatland.fidl:670-674`:

> A transform's opacity value is multiplied with that of its parent. This effect
> works differently from group opacity. Using group opacity, child nodes are
> rendered together first, and then have the parent's opacity applied as a
> post-effect. **Here, opacity is applied to each child individually.**

D3a bakes the title **opaque** — §4.4, so the glyph antialiasing keeps going
through tiny-skia's sRGB blend rather than Scenic's linear light — and lays it
**over** the mid. Those two surfaces therefore overlap, and under a fading
parent the overlap composites to

```
1 - (1 - a)^2
```

which at `a = 0.5` is **0.75**. The title's patch of header is half again as
opaque as the rest of it, and only there, because that is the only place two
opaque surfaces are stacked. Exactly the reported symptom.

**This is C4 §8's hazard, and D3a walked into it.** C4 recorded that Flatland's
per-child opacity "double-darkens every overlapping pair", and that C4's own
mitigation — *opacity-carrying surfaces must not overlap* — was already false by
C5, whose ring draws over the titlebar's edge. D3a then added a **second**
overlapping pair, inside the header, where there had previously been one flat
image with nothing to overlap.

It stayed invisible because the only thing that fades a whole window is D2's
minimize and close, and nothing in the automated suite can see a fade: B8's
goldens wait for identical frames by construction (D2 §10.5).

## 15.2 The fix: disjoint slots

The flat background is now placed **twice** — once either side of the title — so
the header's slots tile `[0, cell_w)` with no overlap anywhere:

```
| left cap | mid-left | title | mid-right | right cap |
```

Two concepts D3a had conflated are now separate, which is what makes this a
small change:

- **`HeaderPiece`** (4) is a region of the *atlas*, and therefore a raster
  target. `PieceMask`, the dirty-mask bookkeeping and every raster trigger in
  §4.7 are untouched.
- **`HeaderSlot`** (5) is an on-screen *placement*. `MidLeft` and `MidRight`
  share one baked column but need separate images, because a sample region is a
  property of the image.

Cost: one transform and three images per window. No extra raster, no extra
atlas width for the split itself.

The property test asserts that for 20,000 random widths and titles, the slots
**sorted by destination abut exactly** — which catches an overlap and a gap in
one assertion, and states the thing that actually makes a fade correct rather
than "the title is in the right place".

## 15.3 Splitting the mid needed a guard, which the goldens found

The mid slots sample **one texel** and stretch it across their span, and Scenic
filters that stretch. While the mid ran *under* the title its only edges were
against the caps; splitting it gave it two **interior** edges, and the sample
started bleeding whatever was baked next door. Measured on device as a single
column reading `31` against `27` either side of it, decaying over six rows.

The mid's baked region is now **`MID_GUARD = 3`** columns of flat colour and the
slots sample the **middle** one, so filtering can only ever reach the same
colour. That is C3 §8's converged-centre argument — the same reason its blur
texture's reference window is `2 * corner + 1` — and it costs two columns of
atlas, so the atlas is `display_w + 3` rather than `display_w + 1`.

**Standing rule, now stated twice in this file:** a one-texel sample that is
going to be stretched needs flat guard texels either side of it, because
filtering does not stop at the sample region's edge.

## 15.4 Golden churn, and the fact behind it for the third time

Widening the guard moved the right cap's and the title's bake origins by two
columns, and the `floating_ssd` goldens moved with them: 73 pixels at deltas 1-7
on the **antialiased edges of the control glyphs**, `hard=0`, no glyph moved on
screen.

**tiny-skia's path rasterization is not bit-exactly translation-invariant.** B6
§8.1 pinned it for text, D3a §10.5 hit it for these same control glyphs when
they moved to the atlas origin, and this is the third time. The goldens were
regenerated and committed with the change, as before.

Worth keeping: *any change to the atlas layout moves every glyph baked into it,
and will churn the goldens by a few antialiased pixels.* That is not a signal of
a defect — the hard tier staying at 0 is what says so — but it does mean an
atlas change and a visual change should never land in the same commit, or the
two are indistinguishable in the diff.
