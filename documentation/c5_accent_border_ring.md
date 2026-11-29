# C5 — Accent border ring + focus styling (signature visual)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C5** — the always-on,
Hyprland-style accent ring on the focused window (decision 2026-07-25).
Depends: B3 (done), C2 (radius), C3 (shared frame transform), A4. Feeds D4
(crossfade), C7 (handles), A7/C6 (universal chrome band).

## 1. Goals & Non-Goals

**Goals**

- The focused window wears a persistent accent ring in floating **and**
  tiled modes; unfocused windows a thin muted ring. Move = transform-only;
  focus change = opacity crossfade only (never re-raster).
- The ring is **WM-owned pixels around every window including CSD apps** —
  it must carry hit regions, becoming the universal click-to-raise +
  drag-resize band (the input rationale recorded in ROADMAP_WM.md C5 and
  SHELL_ARCHITECTURE §3c).
- Fullscreen hides the ring; maximize/snap keep it (flush edges drop to
  radius 0 per C2 decision 4).

**Non-Goals**

- No gradient animation / "rainbow border" v1 (static accent; animated
  borders would force per-frame raster — contradiction with Epic B; a future
  W-path shader could revisit). No per-app ring colors (theme only).

## 2. Architecture — two shared textures, opacity crossfade

The key trick (same one C3 uses): focus change must not re-raster, and a
*color* change normally would. So each window carries **two** co-located ring
slice sets sampling **two shared textures** — `ring_focused` (accent) and
`ring_muted` — and focus flips are two `SetOpacity` calls (1↔0), which D4
later tweens into a crossfade.

```
Shared textures (2, generated at startup like C3's shadow, per
(radius, border_width, scale, theme colors); regenerated on theme reload):
  a rounded-rect ring stroke, AA'd, premultiplied (C0 d.5), corner arcs
  from the C2 mask generator.

Per window, hanging off the SHARED per-window "frame" transform
(introduced here, C3 attaches to it too):

  frame_transform (SetTranslation on move — ONE call moves ring+shadow)
   ├── shadow slices (C3, below body in z)
   ├── [window body viewport + title tile — existing B3 interleave]
   ├── ring_muted slices   (8, sample-region 9-slice, opacity 1 when unfocused)
   └── ring_focused slices (8, co-located, opacity 0 when unfocused)

Hit regions: viewport.rs already sets chrome hit regions on the chrome
surface transform (verified :352-363). C5 extends the per-window hit set
with the 4 ring bands (outer edge inflated by grab_margin px for easier
targeting); pointer-down in the band → focus_tile_by_id + raise (existing
chrome-click path) or resize grab per C7's edge mapping.
```

Resize: 8+8 destination-size updates + hit-region update — transform-only,
coalesced by B4. The existing lavender floating border/handles in `chrome.rs`
(the full-screen surface) are **retired** — C5 replaces them per-window; the
full-screen chrome surface keeps only what isn't per-window yet.

## 3. Design decisions

1. **Two-texture crossfade** buys raster-free focus styling; memory cost is
   one extra small shared texture — the right trade (C3 rationale).
2. **One frame transform per window** (new, owned by `chrome_tile.rs`) —
   halves per-move Flatland calls once ring+shadow exist and gives D1 a
   single animation target per window.
3. **Ring geometry:** border_width from TOML (`[theme] ring_width`, default
   2 px @1×, HiDPI-scaled); drawn *outside* the window rect (inflate) so it
   never covers client pixels — this also keeps the C4 non-overlap invariant.
4. **Tiled mode:** ring draws in the gap/inset space the tiled layout already
   reserves; if gaps are 0, the ring overdraws the neighbor boundary by
   border_width — accepted (Hyprland does the same).
5. **CSD apps keep the ring** (C6 suppresses the *title tile* only) — the
   signature and the input band survive CSD.

## 4. API & Protocol / 6. Security

No FIDL. TOML: `ring_width`, `ring_focused_color`, `ring_muted_color`,
`ring_opacity_{focused,muted}` (perceptual → C0 helper). Security: none —
config only; hit-region growth stays within WM-owned surfaces.

## 5. Performance Impact Assessment

- Startup: two small texture generations (µs–ms). Per window: +16 images,
  +1 transform (gauge in B7). Move: 1 call (down from 2–3 once shadow
  shares the frame transform). Focus: 2 opacity calls. Steady state: zero
  raster/copies. Ring textures regenerate only on theme/scale change.

## 7. Automated testing instructions

Unit (`--test-filter ring`):

1. Slice math shared with C3 — property test that the 8 rects tile the ring
   for random rects/widths (reuse C3's helper; single implementation).
2. Texture: stroke alpha 0 inside the window rect region (never covers
   client), AA-monotonic across edges; the two textures differ only in color
   (alpha planes byte-identical — pins co-location correctness for the
   crossfade).
3. Focus flip emits exactly {focused: 0→1, muted: 1→0} opacity ops for the
   two affected windows and nothing else (`chrome_diff` extension).
4. State gating: fullscreen → ring absent; maximized/snapped → present with
   per-corner radius flags from C2's table; minimized/parked → detached
   (with B12a).
5. Hit-region math: band rects inflate correctly, don't overlap the title
   tile's regions, and map edges→`ResizeEdge` (grabs.rs enum, verified)
   correctly at corners (corner priority over edge).

On-FEMU QA / B8: goldens focused vs unfocused ring (floating and tiled);
drag-move a CSD-style window by… its ring — raises and moves; drag ring
edge resizes; `chrome_redraws_total` frozen across 20 focus flicks; TOML
accent change restyles live.

---

# 8. Build design (2026-08-25)

## 8.0 Two changes to the plan in §2, with reasons

**(a) The ring is drawn *inward* from the window rect, not outward.** §3
decision 3 called for inflating the rect so the ring never covers client
pixels. It turns out there is already a band reserved for exactly this: a
floating window's viewport is inset by `floating_border` (6 px) on left, right
and bottom, and since B3 moved chrome into per-window tiles **nothing has
painted there** — a floating window has carried a 6 px transparent gutter ever
since. Drawing the ring outward would leave that gutter *and* add pixels
outside it; drawing it inward fills it exactly. So `ring_width` defaults to 6
to match `floating_border`, and the ring lands precisely in the band that was
already reserved for it: no gap, no client overdraw, and the "existing lavender
floating border" §2 wanted retired turns out to have been retired by B3
already.

This has a second, larger benefit: the ring is inside the window rect, so
**C7's hit classification already covers it**. Clicking or dragging the ring
raises and resizes today, with no change to `hover.rs` — the acceptance clause
is met by geometry rather than by new code. It also keeps C7's grab model
intact and still true: `grab_band = floating_border + grab_margin` (6 + 4) is
the *logical* target and `ring_width` (6) is the visual one, which is exactly
the relationship C7 §8 describes.

For **tiled** windows the viewport is not inset, so the ring overdraws the
client's outermost `ring_width` pixels. §3 decision 4 already accepts this
("Hyprland does the same"); tiling is opt-in and gaps make it moot.

**(b) The shared per-window frame transform is deferred, deliberately.** §3
decision 2 (and C3's close-out, and ROADMAP_WM) call for one `frame_transform`
per window with shadow, body, title and ring as children, so a move is one
`SetTranslation`. It is still the right end state and it would *simplify*
`layout_tiles`. But it is a pure refactor of the most load-bearing function in
the WM — it converts viewport and title translations from absolute to local,
rewrites parking and the z-order interleave, and moves D1's animation target —
and none of C5's acceptance clauses need it: four no-op-guarded
`SetTranslation`s on the one window that moved is not a 60 fps risk. Landing it
tangled with 16 new images per window would make a visual regression and a
topology regression indistinguishable. It is recorded as a follow-on in §9.5:
a behaviour-preserving refactor, verifiable on its own, that D2/D4 want anyway.

## 8.1 One slice implementation, shared with C3

§7.1 asks for a single nine-patch implementation. C3's arithmetic is extracted
verbatim into `render/nine_slice.rs` and generalized by one field:

```rust
NineSlice { outset: u32, radius: u32 }   // corner extent C = outset + radius
```

- **C3's shadow** is `outset = margin` — the ring of pixels *outside* the
  window, reaching `radius` inward so there is shadow behind a rounded corner.
- **C5's ring** is `outset = 0` — the band *inside* the window rect, corner
  extent `C = radius`.

Everything else (the eight sample/destination rects, the small-window corner
clamp, the reference window `2C + 1`, the centre texel) is unchanged and keeps
C3's property test, which now covers both consumers.

At the defaults (`radius` 12, `ring_width` 6) the ring texture's reference box
is 25 x 25: corner slices are 12 x 12, the stretched strips are the single row
and column at index 12, and the centre texel is transparent because it is
inside the inner rounded rect.

## 8.2 The texture — one buffer, four bands

`render/ring.rs::draw_bands` writes a `25 x 100` buffer (10 KB, once, for the
whole desktop) holding four stacked bands of the same nine-patch layout:

| band | y offset | content |
|---|---|---|
| 0 | 0   | focused, rounded corners |
| 1 | 25  | muted, rounded corners |
| 2 | 50  | focused, square corners |
| 3 | 75  | muted, square corners |

Each band is `outer_rounded_rect(radius) - inner_rounded_rect(radius -
ring_width)`, both built by **reusing `corners::apply_rounding`** with C2's own
mask, so the ring's curve and the titlebar's curve cannot drift apart. The
square bands use the *same layout* with a radius of 0 for the shape only, so a
square corner slice is the same size as a rounded one and destinations do not
change.

That last point is what makes C2's per-corner rule work for free: **each of the
eight slices is an independent image, so a corner slice picks its band from
`corners::rounding_for`**. A left-snapped window gets rounded right corners and
square left ones, matching its titlebar, with no extra geometry. The four
stretched edge strips are identical in both variants and always sample the
rounded band.

Alpha inside the window rect is 0 by construction (§7.2), and the focused and
muted bands are generated from **one** alpha plane coloured twice, so their
alpha is byte-identical — the co-location the crossfade depends on, and a test.

## 8.3 Topology and the per-frame cost

```
ring_root (per window)                SetTranslation (move), attached above the title tile
  ├─ focused_root   SetOpacity        8 slices, sampling bands 0/2
  └─ muted_root     SetOpacity        8 slices, sampling bands 1/3
```

Per window: 3 + 16 transforms and 16 images over the one shared buffer (the
same `vmo_index` trick C3 verified). Move is one `SetTranslation` on
`ring_root`; **focus is two `SetOpacity` calls** (focused 0<->1, muted 1<->0),
which is the raster-free focus styling this task exists for and the seam D4
tweens into a crossfade. A resize re-applies the slices: at most 32
no-op-guarded calls, coalesced under B4's single present. Nothing rasterizes.

The ring is attached **after** the title tile in the flat interleave, so the
per-window run is `shadow -> viewport -> title tile -> ring`: the ring draws
over its own titlebar's outer edge (wrapping it, as intended) but under any
window stacked above.

## 8.4 Gating

`ring::shows_ring(state, mode)` — pure, table-driven: every window shows a ring
except `Fullscreen` (no chrome at all) and `Minimized`. Floating **and** tiled,
maximized and snapped included, which is the ROADMAP acceptance. Realized as
`SetOpacity(0)` on `ring_root`, so a state change is one call and no resource
churn; a parked window (minimized, or on another workspace) is hidden the same
way.

## 8.5 Files

New: `src/render/nine_slice.rs` (extracted from C3), `src/render/ring.rs`,
`src/ring_tile.rs`.
Changed: `render/shadow.rs` (delegates its slice math), `render/mod.rs`,
`viewport.rs`, `wm.rs`, `main.rs`, `camellia.toml`, `BUILD.gn`.
No FIDL, no manifest, no capability, no out-of-tree change.

## 8.6 Config

```toml
[theme]
ring_width = 6                  # visual ring; matches floating_border so it fills
                                # the band already reserved for it. 0 disables.
ring_focused_color = "#cba6f7"
ring_muted_color = "#45475a"
ring_opacity_focused = 1.0      # perceptual (C0 decision 4)
ring_opacity_muted = 0.7
```

Live-reloadable through A4: a colour or width change re-draws the four bands in
place and re-applies the slices, exactly as C3's texture does.

---

# 9. Close-out (2026-08-25) — built, unit-tested, QA'd on FEMU

Landed as designed, with the two plan changes in §8.0. `fx test
camellia_wm_tests`: **342 passed, 0 failed** (8 new: 7 `ring_*` plus the
shared nine-patch property test, which now covers two consumers).

## 9.1 What shipped

- `render/nine_slice.rs` — C3's slice arithmetic **extracted, not copied**
  (§7.1), generalized by one field: `NineSlice { outset, radius }`. C3's shadow
  is `outset = margin`, C5's ring is `outset = 0`.
- `render/ring.rs` — `RingStyle`, the four-band texture, `band_for` (C2's
  per-corner rule, per slice), `shows_ring`, `ring_opacity`.
- `ring_tile.rs` — `RingTexture` (one 65x260 buffer for the whole desktop) and
  `WindowRing` (root + two co-located sets of eight slices).
- `viewport.rs::reconcile_rings`, the `shadow -> viewport -> title -> ring`
  z-order, per-window create/release, five `[theme]` values, and a
  `root/render/rings_active` gauge.

## 9.2 FEMU verification (2026-08-25)

1. **The signature visual is there.** `C5: ring texture drawn in 0.12 ms
   (65x260 buffer, width 6)` at bring-up — 65 KB once, for the whole desktop.
   Two windows on screen show the *two states simultaneously*: accent mauve on
   the focused one, muted grey on the one behind. That is a stronger check than
   a flip would be — it proves both co-located sets render and that exactly the
   right one is lit per window.
2. **Floating and tiled both, which is the ROADMAP acceptance.** After
   `toggle_float`, `tiled = 2`, `floating = 0`, `rings_active = 2`, and the
   focused tile still wears the accent ring.
3. **C2's per-corner rule reaches the ring.** Maximized: the corner texel at
   (0, 0) is solid accent — **square**. Snapped left: the two left corners are
   solid accent (flush edges -> square) and the two right corners are cut away
   (free edges -> rounded). The mixed case is the one that could only work if
   band selection is genuinely per slice, and it does.
4. **Nothing rasterizes.** `chrome_bytes_written_total` stayed at exactly
   `full_repaints x 1920 x 1080 x 4` across every run — 3 full fills plus one
   per config reload, and **zero** damage-bounded bytes. C2's zero-byte
   property survives both C3 and C5.
5. **A live theme reload re-draws in place.** `ring_focused_color` `#cba6f7 ->
   #f9e2af` and `ring_width` `6 -> 12` applied without a restart: pixels 0..11
   became the new colour and pixel 13 was client again, so both the colour
   (true RGB through C0 decision 7) and the width landed exactly.

## 9.3 Things worth remembering

1. **The gutter was already there.** §3 decision 3 wanted the ring drawn
   *outside* the window rect. But a floating window's viewport has been inset
   by `floating_border` (6 px) since forever, and **nothing has painted there
   since B3** moved chrome into per-window tiles — every floating window has
   carried a 6 px transparent gutter for months. Drawing the ring inward fills
   it exactly, and as a bonus the ring is inside the window rect, so **C7's hit
   classification already covers it**: click-to-raise and drag-to-resize on the
   ring work with no change to `hover.rs` at all. An acceptance clause met by
   geometry instead of code.
2. **A test asserted the wrong thing and the code was right.** The first
   version of `ring_texture_is_hollow_inside_the_window_rect` checked "alpha is
   0 more than `width` in from the edge" and failed at (6, 6). That premise is
   false: the band follows the corner *arc*, so near a rounded corner it
   reaches further in from the straight edges than the width. The empty region
   is the inner **rounded** rect. The test now states the property that
   actually matters — ring coverage plus client coverage never sum past full
   anywhere — which is both true and the thing worth defending.
3. **Per-corner rounding is free because each slice is its own image.** Baking
   the square variants at the *same* nine-patch layout (only the shape's radius
   differs, not the slice rects) means a corner slice can pick a rounded or a
   square band with no change to destinations. That is what makes a snapped
   window's mixed corners work without a second geometry.
4. **Nested Flatland opacities multiply**, which is why gating lives on the
   ring root and focus on the two set roots: neither has to know about the
   other, and a fullscreen window's `SetOpacity(0)` composes with whatever the
   focus state happened to be.
5. **One alpha plane, coloured twice.** The focused and muted bands must have
   byte-identical alpha or the D4 crossfade will shimmer at the edges. That is
   guaranteed by construction (one `annulus_alpha` call feeding two `blit_band`
   calls) and pinned by a test.

## 9.4 Not verified on device

- ~~**The focus flip itself**~~ — **verified 2026-08-25, and it was broken.**
  See §10.
- **Dragging the ring** to move or resize. It resolves through C7's existing,
  already-QA'd classification (§9.3.1), so there is no new code on that path —
  but the click needs a mouse, the same B8 prerequisite C2, C3, C7 and G4 all
  recorded.

## 9.5 Left for the tasks that own them

- ~~**The shared per-window frame transform** (§8.0b)~~ — **done the same day
  as C5a**, exactly as scoped here: a move is now one `SetTranslation` and D1
  has one animation target per window. Landing it separately paid off
  immediately — a pixel diff against a pre-refactor screenshot caught the
  frame's children being attached in creation order, which put the drop shadow
  above the titlebar. See
  [c5a_window_frame_transform.md](c5a_window_frame_transform.md).
- **The focus crossfade is D4's**: tween between the two return values of
  `ring::ring_opacity` through `wm.rs::animate_property`. The seam is the
  single `set_focus_opacity` call in `reconcile_rings`.
- ~~**C7's hover glow**~~ — **partly withdrawn, 2026-08-27.** The
  `HighlightOp::SetEdgeGlow` half is **dropped as a requirement**: the cursor
  shape G4 renders already answers "will this resize, and from which edge?" at
  the moment of aiming, so the ring never gains a glow variant and
  `render/ring.rs` keeps its four bands and its two-dimensional `band_for`
  (C7 §10). `SetControlGlow` survives as **C8**, and it lands on a new solid-fill
  surface parented to C5a's frame transform — so it does not re-open this task's
  texture, property tests or goldens at all.
- **G1** scales `ring_width` and the radius by the device pixel ratio; the
  texture is already allocated for the largest permitted shape, so that is a
  re-draw, not a reallocation.

---

# 10. Focus flip — verified, after fixing a defect it exposed (2026-08-25)

§9.4 left one thing unverified: the focus *flip*. Both ring states were shown
simultaneously by two windows, and the opacity table was unit-tested, but
nothing had watched the ring actually move from one window to another.

It did not. **Operator report:** in tiling mode `Mod+H/J/K/L` cycles focus and
the ring stays put.

## 10.1 The defect

`Workspace::move_focus` **commits** the change to `self.focused`
(`layout/workspace.rs`). `walk_focus` then called `focus_tile_by_id`, whose
first check is:

```rust
if self.model.focused() == Some(id) { return; }
```

— which is *always* true by that point. So it returned before
`request_scenic_focus` **and** before `redraw_chrome`. The model's focus moved
and nothing on screen was told.

**It predates C5 by a long way.** B5's focus dim — `SetOpacity(0.82)` on the
chrome tile — has been equally dead on this path since B5 landed; a dimmed
titlebar is subtle enough that nobody noticed for months. C5's bright accent
ring is what made it impossible to miss. That is the third time in this epic
that a *stronger* visual has exposed an older, quieter defect (B6's QA found
two the same way; the full list is in ROADMAP.md, alongside the tasks that
found them), and it is worth expecting a fourth.

`walk_focus` was the only caller with this shape: every other site that mutates
model focus either goes through `focus_tile_by_id` without having committed
first, or redraws itself (`wm.rs`'s focus-chain listener guards on
`model.focused() != Some(&tile_id)` and redraws inside the guard).

## 10.2 The fix, and why it is not just a `redraw_chrome()` call

Bolting a redraw onto `walk_focus` would fix the symptom and leave the trap
armed for the next caller. Instead:

- **`move_focus` now returns the new focus, and only when it actually changed.**
  The return value is not a convenience. It exists because the method commits,
  so a caller that afterwards asks the model "is this window focused?" is always
  told yes and can silently skip the work a focus change owes the screen. Making
  the transition a *return value* means a caller has to handle it or visibly
  discard it.
- **`focus_tile_by_id` is split.** `apply_focus_change` does what a focus change
  owes — Scenic focus, then a redraw — and is callable directly by a caller that
  has already committed. The early-out stays where it is correct: on the click
  path, which has not.
- `walk_swap` also walks focus, but only to *name* a swap target and puts focus
  straight back, so it owes the screen nothing; it now takes the return value
  and says so in a comment.

`move_focus_reports_the_transition_it_commits` (in the pure layer) pins the
contract: what it reports is what it committed, and a move with nowhere to go
reports `None` *and* changes nothing — so the caller does no work rather than
redrawing on every arrow key.

## 10.3 Verified

Operator-confirmed on FEMU: in tiling mode, `Mod`-directional focus walking
moves the accent ring with the focus. 350 unit tests green.

With that, **C5's only remaining unverified item is dragging the ring**, which
needs a mouse — the standing B8 prerequisite.
