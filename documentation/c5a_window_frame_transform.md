# C5a — The shared per-window frame transform

Task: the follow-on recorded in
[c5_accent_border_ring.md](c5_accent_border_ring.md) §9.5 and
[ROADMAP_WM.md](../ROADMAP_WM.md). Depends: B3, C3, C5 (all done). Feeds D2,
D4, and every later task that adds a per-window surface.

## 1. Goals & Non-Goals

**Goals**

- One `frame_transform` per window, carrying the window's **position**, with
  the shadow, the body viewport, the title tile and the accent ring as its
  children in local coordinates. A move becomes **one `SetTranslation`**
  instead of four.
- One animation target per window for D1, so D2 (open/close/minimize) and D4
  (focus crossfade) are call-site tasks rather than plumbing tasks.
- **No visual change whatsoever.** This is the entire point: the acceptance is
  that the desktop looks and behaves exactly as it did before.

**Non-Goals**

- No change to what is drawn, to the layout engine, to hit classification, or
  to any theme value. No new surfaces. No FIDL, no manifest, no capability.

## 2. Why now, and why alone

C5 deferred this deliberately (its §8.0b): landing a topology refactor tangled
with sixteen new images per window would make a topology regression and a
visual regression indistinguishable. Both reasons to do it *now* still hold:

1. **It is the cheapest it will ever be.** Shadow, body, title and ring are all
   in place and none of them will move again. Every later per-window surface
   pays interest on not having done it.
2. **It is a pure refactor, so it is verifiable on its own** — same
   screenshots, same Inspect counters, strictly fewer Flatland calls. That
   property only holds if it lands by itself.

## 3. Architecture — before and after

```
before                                  after
viewports_transform                     viewports_transform
 ├─ shadow_root      abs (rect-margin)   └─ frame_transform     abs (rect.x, rect.y)
 ├─ viewport         abs (rect+inset)        ├─ shadow_root     local (-margin, -margin+dy)
 ├─ title tile       abs (rect.x, rect.y)    ├─ viewport        local (inset_x, title_h)
 ├─ ring_root        abs (rect.x, rect.y)    ├─ title tile      local (0, 0)
 └─ ... next window ...                      └─ ring_root       local (0, 0)
```

Per-window run in the z-order interleave goes from four children to one, so
`layout_tiles`'s detach/reattach loops shrink from four `remove_child` +
four `add_child` per window to one of each.

**Every child offset becomes a constant** that depends only on the window's
*mode* and the theme — not on its position and not on its size. So after the
first layout, a move issues exactly one Flatland call and a resize issues none
for position (only the slice/destination-size work C3 and C5 already do).

## 4. The behaviour-preservation property

The whole refactor is one identity, and it is what the new unit test asserts
over a spread of rects and both modes:

```
frame_translation(rect) + local_offset(mode) == old_absolute_position(rect, mode)
```

for each of the four children. Concretely:

| child | local offset | old absolute |
|---|---|---|
| shadow root | `(-margin, -margin + shadow_offset_y)` | `(rect.x - margin, rect.y - margin + dy)` |
| viewport | `(floating_border or 0, title_bar_height)` | `viewport_rect_for(rect, mode).origin` |
| title tile | `(0, 0)` | `(rect.x, rect.y)` |
| ring root | `(0, 0)` | `(rect.x, rect.y)` |

`ChromeConfig::viewport_local_offset(mode)` is the one new pure function; the
test pins it against `viewport_rect_for`, which is unchanged, so the two cannot
drift.

## 5. Parking

Parking (A6 minimize, A9 workspace switch) currently moves the viewport
off-screen to `(-9999, -9999)` and separately hides the title tile, the shadow
and the ring. It becomes **one** off-screen `SetTranslation` on the frame.

The per-surface hide loops in `reconcile_shadows` / `reconcile_rings` stay:
they are no-op-guarded, they cost nothing when already hidden, and they are
what restores the right opacity on unpark. Parking the frame is belt; those are
braces.

## 6. D1's animation target

`wm.rs::emit_animated_property` currently drives `chrome_tiles` — i.e. an
animated window would move its titlebar and leave its body behind. It is
retargeted to the frame, so `TranslateX/Y`, `ScaleX/Y` and `Opacity` move,
scale and fade the **whole window** (shadow, body, title, ring) together. That
is what D2 wants for open/close/minimize and what D4 wants for a focus fade.

This is safe to change now precisely because **D1 still has no call sites** —
it was built and unit-tested with none, by design. `WindowFrame` therefore
carries the same no-op-guarded `set_position` / `set_scale` / `set_opacity`
setters and `position()` / `scale()` accessors `ChromeTile` exposes, so the
emit path is a one-word change rather than a rewrite.

## 7. A platform fact to correct while we are here

C3's design doc (§8, fact 3) claims "a transform with image content gets a
default hit region unless `SetHitRegions` says otherwise", and C5 repeated it.
**That is wrong.** `flatland.fidl` is explicit — "By default, Content is not
interactive; hit regions must be placed for a user to interact with the Content
in a View" — and `flatland.cc:512-513` shows the only default is an *infinite*
region installed on the **root** transform, and only when the client has not
set one there itself.

Consequence: the empty `SetHitRegions` calls on the cursor, the shadow roots
and slices, and the ring roots and slices are **harmless no-ops**, not load
bearing. They stay (they are free, and they document intent), but nothing
should be built on the belief that they are required — and the frame transform,
which has no content at all, needs no such call.

## 8. Performance Impact Assessment

- **Fewer** Flatland objects per *call*, not more: one extra transform per
  window (no content, no buffer, no memory), in exchange for three fewer
  `SetTranslation`s per move and six fewer child re-attachments per reorder.
- Zero raster impact: nothing here touches a pixel.
- Steady state unchanged: still zero presents/s idle.

## 9. Security Threat Model & Sandboxing

None. No capabilities, no client-facing surface, no new FIDL.

## 10. Automated testing instructions

Unit (`--test-filter frame`):

1. **The identity in §4**, over a spread of rects and both modes: frame
   translation plus each child's local offset equals the absolute position that
   layout used before. This is the behaviour-preservation proof.
2. `viewport_local_offset` agrees with `viewport_rect_for` for every mode and
   every rect, including degenerate ones (a window narrower than its own
   border).
3. The frame's setters are no-op-guarded: setting the same position twice
   issues one op (asserted through the cached-state accessors, as
   `ChromeTile`'s equivalents are).

On-FEMU QA: the acceptance is that **nothing changes**. Same desktop, same ring
and shadow, same corners; `rings_active` / `shadows_active` / `chrome_tiles`
unchanged; `chrome_bytes_written_total` still exactly `full_repaints x w x h x
4`; move, resize, snap, maximize, minimize, workspace switch and dismiss all
still correct — with dismiss and workspace switch called out because they are
the two paths where a mis-parented transform leaks or strands a surface.

---

# 11. Close-out (2026-08-25) — built, unit-tested, QA'd on FEMU

Landed. `fx test camellia_wm_tests`: **344 passed, 0 failed** (2 new
`viewport::tests::frame_*`). The acceptance was "nothing changes", and the
result is literally that: **0 differing pixels out of 2,073,600** against a
screenshot taken before the refactor, of the same scene.

## 11.1 What shipped

- `src/frame.rs` — `WindowFrame`: the transform, the no-op-guarded
  `set_position` / `set_scale` / `set_opacity`, `park()`, and the `position()` /
  `scale()` accessors D1 reads.
- `ChromeConfig::viewport_local_offset(mode)` — the one new pure function, and
  the two tests that pin it against the unchanged `viewport_rect_for`.
- `shadow::local_translation` / `ring::local_translation` beside their absolute
  counterparts, which are kept as the definitions the identity test compares
  against.
- `wm.rs::attach_window_surfaces` — the canonical child order, in one place.
- `layout_tiles` reorder shrank from four `remove_child` + four `add_child` per
  window to one of each; parking went from four calls to one.

## 11.2 The defect the pixel diff caught

The first version attached the frame's children **at creation**, which gave the
order `viewport, title, shadow, ring` — so the drop shadow drew *above* the
titlebar and darkened its top ten rows with a soft gradient. It was invisible
in every Inspect counter (`rings_active`, `shadows_active`, `chrome_tiles` and
the byte counters were all identical) and easy to miss by eye on a dark theme.

It existed because **the frame's child order is now the within-window z-order**.
Before C5a, `layout_tiles`'s interleave re-attached every surface in the right
order on every pass, so creation order genuinely did not matter; the refactor
silently promoted it to load bearing. The fix is `attach_window_surfaces`,
which states the order (`shadow -> viewport -> title -> ring`) once, explicitly,
with a comment saying why.

Two process notes worth keeping:

- **The pixel diff is what found it**, not the counters and not a careful look
  at the screen. For a refactor whose entire acceptance is "no visual change",
  comparing screenshots byte-for-byte against a pre-change capture is the
  cheapest possible test and should be the first thing done, not the last.
- **Isolating it took one config change, not a rebuild.** Setting
  `shadow_margin = 0` live and watching the titlebar go back to exactly
  `(47,47,51)` identified the culprit surface in about thirty seconds. A4's
  live reload keeps paying for itself as a debugging tool.

## 11.3 FEMU verification (2026-08-25)

1. **Pixel-identical.** 0 of 2,073,600 pixels differ from the pre-C5a baseline
   of the same scene.
2. **Every state transition is correct**, checked through Inspect:
   maximize (`shadows_active` 2 -> 1, `rings_active` stays 2 — a maximized
   window keeps its ring and drops its shadow), restore (2/2), snap-left (2/2),
   minimize (`minimized = 1`, rings/shadows 1), restore-last (2/2), workspace
   switch (everything parked: rings/shadows/floating all 0), and switch back
   (2/2).
3. **No drift.** After that whole tour the screen is **again** pixel-identical
   to the baseline — nothing stranded, nothing re-ordered, nothing left behind.
4. **Dismiss is clean.** Closing one window leaves no orphan shadow, ring or
   titlebar; counters drop to 1 across the board and the survivor takes focus
   and the accent ring. The only log warnings are the pre-existing
   screenshot-path `vk_renderer` noise (C3 §9.3.6) and the normal session
   teardown message.

## 11.4 Not verified on device

Mouse-driven move and resize — the paths that most directly exercise "a move is
one `SetTranslation`". The call *count* is structural (every child offset is a
constant, asserted by the unit test) and the resulting geometry is proven by
the pixel diff across maximize / snap / restore, which move and resize windows
by other means. But the drag itself needs a mouse: the same B8 prerequisite
C2, C3, C5, C7 and G4 all recorded.
