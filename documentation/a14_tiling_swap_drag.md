# A14 — Swapping tiled windows by dragging a header

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic A, **A14** — the mouse half of
[D2e](d2e_tiling_swap.md), deferred there on purpose.
Depends: D2e (the swap animation and the relative raise, both reused unchanged),
C6a (the header-drag grab, for floating windows), C5a (the per-window frame
transform this moves), G4 (the WM owns the pointer stream), A6 (the drag
threshold that separates a click from a drag).

## 1. Goals & Non-Goals

**Goals**

- Dragging a **tiled** window by its header picks it up: it follows the pointer.
- The cell the pointer is over is **previewed**, so the drop target is visible
  before committing.
- Releasing over another window's cell **swaps** them, animated exactly as
  `Mod+Shift+L` is.
- Releasing anywhere else returns the window to its own cell, also animated.
- A plain **click** on a tiled header still only focuses, and a **double-click**
  still toggles maximize. Neither may become a drag by accident.

**Non-Goals**

- **A drag never floats the window.** Tiling mode has no floating windows
  (D2e §10.1 establishes this from four code paths), and a gesture that could
  create one would be the only way to reach a state nothing else supports.
- **Not tiled resize.** Dragging a tiled window's *edge* is out of scope;
  `Mod+R` resize mode already adjusts splits, and a tiled edge drag means
  "change the split ratio", which is a different gesture with a different
  target.
- **Not a drop onto a split.** The target is always a **leaf** — the window
  whose cell contains the pointer. "Drop between two cells to create a new
  split" is a genuinely different feature (it changes the tree, not its
  payloads) and would need its own design.
- No new FIDL, no new config.

## 2. Architecture

### 2.1 A fourth grab kind, started on the threshold rather than the press

`Grab` gains `SwapDrag { id, start_x, start_y }`. It is deliberately **not**
started when the button goes down, for the reason A6 already discovered on the
`pending_restore_drag` path: a titlebar press is ambiguous until the pointer
moves. Starting a grab on press would make a plain click a zero-length drag and
would consume the first half of a double-click.

So the press records `pending_swap_drag: Option<(TileId, i32, i32)>`, and
`maybe_start_swap_drag` promotes it to a real grab on the first motion that
clears `clicks::is_drag` — the same predicate, the same config, and the same
`double_click.forget(&id)` call the restore-drag path makes. The two are
siblings and are written to look like siblings.

### 2.2 The window follows the pointer as a *transform*, not as a layout

A tiled window has no floating rect — `Grab::update` works through
`ws.floating_rect(id)`, which is `None` for one, which is why dragging a tiled
window does nothing today. **The fix is not to give it one.** Instead the drag
moves the window's C5a frame and leaves the model completely alone:

```
frame translation = layout position + animation offset + drag offset
                    ^ layout_tiles    ^ D1 transitions   ^ this grab
```

`drag_offset` is a **third channel** on `WindowFrame`, added for the same reason
D2 §8.1 added the second: two authorities writing one property is a rule someone
has to remember, and three summed components with one owner each is a rule the
compiler keeps. A layout landing mid-drag rewrites `pos` and cannot disturb the
drag; a transition writes `anim_offset` and cannot either.

The consequence worth stating: **a swap drag performs no layout, changes no
model state, and never resizes the client.** It is `SetTranslation` per frame
and nothing else, so it costs what a floating move costs minus the layout pass.

### 2.3 The drop target is a *cell*, not a picture

The target is the window whose **model rect** contains the pointer, excluding
the dragged one. Model rects, not what is on screen, and the distinction is
load-bearing in two ways:

- the dragged window's own rect is unchanged while it visually flies around, so
  the pointer returning over its origin cell reads as **no target** — which is
  the correct answer, and it falls out rather than needing a special case;
- every other window is still exactly where the layout put it, so the target is
  stable under the dragged window's own motion.

`render/swap_drag.rs` holds the pure part: `drop_target(cells, dragged, x, y)`.
Cells come from `Workspace::windows_for_hit`, filtered to tiled windows, so the
hit geometry has one source rather than two that could drift.

### 2.4 The preview reuses A6's overlay

`chrome_surface.snap_preview` is already a translucent rect the shared chrome
surface draws, already damage-tracked, already cleared on grab end. A14 points
it at the target cell.

The two consumers cannot collide: A6's edge-snap preview only runs for a
**floating** window's move grab, and a swap drag only exists for a **tiled**
one. One overlay, two mutually exclusive users — noted here because a third
consumer would need an actual arbitration rule.

### 2.5 The dragged window is raised, through D2e's relative raise

A window being carried must draw above the ones it passes over. D2e already
built exactly the right primitive: `stacking::raise_over(order, raised, over)`,
which moves one element after another and disturbs no other pair, specifically
so an App window cannot be lifted over a `Top`/`Overlay` shell surface.

For a drag the window must clear *every* App-band window, not one, so the
target is **the last window in the App band**:

```rust
let over = placements.iter().rev().find(|p| p.layer == Layer::App)?.id
raise_over(&mut order, dragged, over)
```

One call, the existing primitive, and the band ceiling preserved by
construction. `swap_raise` — D2e's out-of-band field the layout takes — carries
it, so this needs no new signalling either. It is re-armed on every drag frame
that lays out, and set once more at release for the swap itself.

### 2.6 Release: one path, two outcomes, and a continuous handoff

```
before = cell(dragged) + drag_offset      // where it visually *is*
target = drop_target(...)
if let Some(t) = target { model.swap(dragged, t) }
drag_offset := 0                          // hand over...
prepared = prepare_layout_change(&before) // ...to the animation, same frame
layout_tiles(); start_prepared_steps(...)
```

**With a target** the two windows exchange cells and D2e's animation carries
both — the dragged one from *where the user let go*, which is strictly better
than the keyboard version, and free.

**Without one** `after` is the window's own cell, so `geometry_entry` yields a
pure move and the window animates back. No separate "return" code path exists:
the no-target case is the swap case with an empty swap.

**The handoff is pixel-continuous by arithmetic, not by luck.**
`geometry_entry(before, after).offset` is `before.origin - after.origin`, which
in the no-target case is exactly the drag offset that was just cleared — and
`prepare_geometry_transition` applies it via `set_anim_offset` before anything
presents. The window does not move on the frame the drag ends; it just changes
which channel is holding it there. A test pins that equality.

## 3. API & Protocol design

**No FIDL**, no manifest change, no config keys. Internal only:

- `grabs.rs` — `Grab::SwapDrag`, and `target()` learns it. `Grab::update` is
  **not** extended: a swap drag deliberately does not touch the model, and
  routing it through the function whose whole job is `set_floating_rect` would
  be the fastest way to accidentally float a tiled window.
- `render/swap_drag.rs` — new, pure: `drop_target`, `visual_rect`, and the
  raise target selection.
- `frame.rs` — `drag_offset` + `set_drag_offset`.
- `wm.rs` / `pointer.rs` — `pending_swap_drag`, `maybe_start_swap_drag`, the
  `SwapDrag` arms of the motion and release paths.
- `render/hover.rs` — `SwapDrag` reports `CursorShape::Move` and pins the hover
  target to the dragged window's title, as `Grab::Move` already does.

## 4. Performance Impact Assessment

Per drag frame: one `SetTranslation` on the dragged frame, plus the preview's
damage when the target *changes* (not per frame — the preview is compared and
only written on a transition, which is A6's existing behaviour). **No layout
pass, no raster, no client resize.** That is strictly cheaper than a floating
move drag, which does lay out.

D7 already resamples the drag to presentation time, so this is one model-free
update per frame however many pointer events arrive. The release costs one
layout and two windows' tweens, i.e. exactly D2e.

Allocation: `drop_target` is a linear scan over a slice the caller owns and
returns an `Option<TileId>`; the per-frame path allocates nothing.

## 5. Security Threat Model & Sandboxing

None. No capability, no manifest change, no client-reachable surface. The
gesture is entirely WM-internal and rides G4's existing pointer ownership; a
client cannot initiate it (unlike C6a's `StartMove`, which is validated against
the router's press latch — a swap drag has no client-facing entry point at all).

## 6. Automated testing instructions

`fx test camellia_wm_tests --test-filter swap_drag`. Pure, no device:

1. **`drop_target` picks the containing cell** and **excludes the dragged
   window**, so a pointer over its own origin cell yields `None` — the property
   that makes "dragged back where it started" a no-op without a special case.
2. **A pointer outside every cell yields `None`** (the gaps between cells, and
   off the work area).
3. **Only tiled windows are targets**: a floating window's rect never wins, so
   the gesture cannot swap a tiled window with a floating one even if the two
   were somehow co-resident.
4. **`visual_rect`** = cell origin + drag offset, and **the handoff identity**:
   `geometry_entry(visual_rect(cell, offset), cell).offset == offset`. This is
   §2.6's continuity claim as arithmetic, so a change to either side breaks the
   test rather than the picture.
5. **The raise target is the last App-band window**, and never a `Top`/`Overlay`
   one — the A7 guarantee restated for the drag, since the keyboard version only
   ever raised over a single partner.
6. **`is_drag` gating**: the existing `clicks` tests already pin the threshold;
   a new one asserts a sub-threshold move leaves `pending_swap_drag` intact so
   the press can still become a double-click.

## 7. On-FEMU QA — the operator's steps

Needs a **real mouse** on the emulator window; pointer input cannot be
synthesised here. The packaged `duration_scale = 5.0` makes the release
animation watchable.

**Setup** — three windows, then `Mod+Space`:

```bash
ffx session add fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm
ffx session add fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm
ffx session add fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm
```

**The feature:**

1. **Press and drag a tiled window's title bar.** The window must **lift and
   follow the pointer**, drawn above the others.
2. **Move over another window's cell.** That cell must show the translucent
   preview. Moving back over the dragged window's *own* cell must clear it.
3. **Release over another cell.** The two swap, and both animate — the dragged
   one starting **from where you let go**, not from its old cell.
4. **Release over its own cell**, or over a gap: no swap, and the window
   animates back rather than snapping.

**The click/drag boundary — this is where A6 already had a bug:**

5. **A plain click** on a tiled title bar still only focuses. No lift, no
   preview, no animation.
6. **A double-click** still toggles maximize. If a drag has started, a
   double-click must not: press, move a long way, release, then click once —
   that should not maximize.

**Must not have regressed:**

7. **A floating window's header drag** still moves it, with A6's **edge-snap**
   preview near the screen edges. This shares the preview overlay, so it is the
   one to check.
8. **`Mod+Shift+H/J/K/L`** still swaps and animates (D2e).
9. **Dragging a tiled window's *edge*** does nothing (out of scope), and in
   particular does not float it.
10. **The window must never come out of tiling.** After any number of drags,
    `Mod+Space` twice must still return every window to its floating rect.

**Counters:**

```
header_cap_rasters_total     unmoved by a drag and by an equal-cell swap
layout_passes_total          must NOT climb during the drag itself
presents_total               stops once the release animation settles
```

`layout_passes_total` is the interesting one: §2.2 claims a swap drag performs
**no layout**, and this is the check. A floating move drag lays out per frame;
this one must not.

---

# 8. First FEMU pass (2026-08-29): the CSD headerbar was dead

Operator report: press-and-drag works on an **SSD** header and on a CSD
window's **10 px WM band**, but not on the **CSD headerbar itself**. Swapping,
releasing over another cell, releasing over a gap and the floating-window
regression checks all pass.

The counters confirmed §2.2 and §4 outright: across a full drag-and-release
`layout_passes_total` moved by **1-2** (never per frame) and
`header_cap_rasters_total` did not move **at all**.

## 8.1 Two headerbars, two entry points

A CSD window has two draggable strips and they reach the WM by completely
different routes:

- the **10 px band** at its very top is WM-owned chrome (C6's `csd_drag_band`,
  which exists precisely because a client cannot move itself). A press there
  classifies as `HoverTarget::Title` and lands in `ChromeHit::TitleBar` — the
  path A14 wired.
- the **headerbar below it** is the *client's own pixels*. G4 re-injects the
  press into the client, libcosmic handles the drag, and it asks the WM to take
  over through **`WindowSelf.StartMove`** (C6a's refinement). That never touches
  WM chrome at all, so `ChromeHit::TitleBar` is never consulted.

A14 taught the first path about tiled windows and not the second.

## 8.2 The refusal was correct when it was written, and said so

`self_requests.rs::decide_start_grab` ends with:

```rust
if !floating {
    return StartGrabDecision::Refuse(RefuseReason::NotFloating);
}
```

and C6a's own test for it reads: *"A tiled window is refused: A6's model makes
moving one a **swap**, which is a layout feature rather than an input one."*
That was right — before A14 there was nothing a tiled window's headerbar drag
could do, and starting a floating-only grab that the next layout would stomp
would have been worse than refusing.

A14 built the swap. So the request becomes one:
`StartGrabDecision::BeginSwapDrag`.

**A tiled *resize* is still refused.** Dragging a tiled edge would mean "change
the split ratio", which is `Mod+R` resize mode's gesture with a different
target — not something to infer from a headerbar verb. So the decision now
takes `moving`, and only a move converts.

## 8.3 One function, two callers — C6c's rule applied on purpose

`wm.rs::begin_swap_drag_on` is the shared body: the `raise_ceiling` lift, the
single layout that applies the reorder, and the grab itself. The threshold path
(`maybe_start_swap_drag`) and the FIDL path (`handle_start_grab`) both call it.

This is C6c's lesson stated as construction rather than rediscovered as a bug:
**when a request path and a UI path drive the same verb, the request path must
call the UI path's function, not repeat its body.** C6c found it the other way
round — a client's minimize worked but did not animate, because
`handle_request_state` had duplicated `model.minimize` instead of calling
`minimize_tile`.

The FIDL path keeps two things the threshold path does not need: it cancels the
client's own in-flight drag (`router.take_over()` + `EventPhase::CANCEL`, C6a
§5.3), and it anchors on `grab_anchor()` — D7's resampled position — rather than
on a raw event, because the request arrives on a FIDL channel with no
coordinates of its own.

## 8.4 What this says about the design

§2.1 described the gesture as "dragging a tiled window's header", and there are
**two** things that phrase names on a client-decorated window. The design walked
past that because it was written from the WM's hit-classification, where only
one of them exists.

Worth carrying: **any gesture on a window's title area now has two entry points,
and a feature that only teaches one of them is half-built.** C6a's `StartMove`
is not an edge case — it is the *only* way a libcosmic window's own headerbar
reaches the WM, and libcosmic is the toolkit every Camellia app uses.

---

# 9. Close-out (2026-08-29) — QA'd on FEMU

Operator hand pass with three windows tiled: one SSD (`hello_world_app`) and two
client-decorated (`cosmic_gallery_app`, `cosmic_hello_app`).

| check | result |
|---|---|
| Press-and-drag an SSD header lifts the window and it follows the pointer | pass |
| A CSD window's **10 px WM band** drags it | pass |
| A CSD window's **own headerbar** drags it | pass, **after §8** |
| The target cell previews; the dragged window's own cell does not | pass |
| Release over another cell swaps, animated from where the pointer let go | pass |
| Release over a gap returns the window to its cell, animated | pass |
| A CSD window's own controls still work (C6c) | pass |
| Dragging a tiled window's edge does nothing, and does not float it | pass |
| A floating window's header drag, with A6's edge-snap preview | pass, unregressed |
| `Mod+Shift+H/J/K/L` (D2e) | pass, unregressed |

**The performance claims are confirmed by counter, not by eye.** Across a full
drag-and-release:

- `layout_passes_total` moved by **1–2** — the raise at drag start and the
  layout at release — and **not once per frame**. §2.2's "a swap drag performs
  no layout" is the load-bearing claim of this design, and this is the check
  that proves it. A floating move drag, by contrast, lays out every frame.
- `header_cap_rasters_total` **did not move at all** (84 before, 84 after, 84
  after again). D3a's slicing means a window that only moves repaints no chrome,
  and a swap between equal cells does not even change a width.
- `presents_total` climbs during the release animation and then stops.

## 9.1 What A14 did not need

- **No new machinery.** D2e's `prepare_layout_change` and `raise_over`, C6a's
  latch validation and `take_over`, A6's drag threshold and preview overlay, and
  D7's resampling all applied unchanged. The only new primitive is a third
  offset channel on the frame, and that is one field and one adder.
- **No new FIDL, no config, no manifest change.** `WindowSelf.StartMove` already
  existed; A14 only changed what the WM decides to do with it.
- **No model change during the drag.** The window's rect is untouched from press
  to release, which is why the drag costs no layout and why the dragged window
  is never its own drop target.
