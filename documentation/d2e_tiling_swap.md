# D2e — Animating the tiling swap

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D2e** — a new call site for
D1's tween engine, in the shape D2b/D2c established.
Depends: D1 (the engine), D2b (`Rescaling`, `geometry_entry`), D2c
(`layout_changes`, `prepare_layout_change`), D2d (the pre-layout ordering rule),
A7 (the stacking bands this must not violate).

## 0. What already exists — read this first

The requested behaviour is *"`Mod+Shift+H/J/K/L` swaps the focused window with
its neighbour in that direction, and focus follows the window"*. **That verb is
already built and already bound**, and has been since Epic A:

- `layout/tiling.rs::Bsp::swap` exchanges two leaves' `TileId` payloads and
  leaves the tree shape alone, so the cells stay put and their occupants trade
  places — which is the correct primitive for this gesture.
- `layout/workspace.rs::Workspace::swap` is the model-level wrapper.
- `keyboard.rs::walk_swap` names the target by walking focus one step, puts
  focus back, swaps, re-lays out, and re-focuses the original window.
- `Action::{SwapLeft, SwapRight, SwapUp, SwapDown}` are parsed from
  `swap_left` / `swap_right` / `swap_up` / `swap_down`, and the packaged
  `camellia.toml` binds `Mod+Shift+H/J/K/L` to them.

So D2e is **not** the swap. What is genuinely missing is the half of the request
that says *"the swap should be animated, with the focused window sliding on top
of the other"* — today `walk_swap` calls `layout_tiles` directly and both windows
teleport. That is the same gap `Mod+Space` had before D2c, and for the same
reason: a verb that lays out directly never passes `finish_state_change`, which
is where D2b hooks every managed geometry change.

Stating this rather than quietly building on top of it matters, because the
acceptance for "does the swap work?" and "does the swap animate?" are different
tests, and only the second one is new.

## 1. Goals & Non-Goals

**Goals**

- A keyboard swap **travels**: both windows move along their own paths into each
  other's cells, over the same ~200 ms a maximize takes.
- **The window the user is moving draws on top** of the one it displaces for the
  duration, so the gesture reads as *"I am carrying this window"* rather than as
  two anonymous rectangles trading places.
- Focus stays on the moved window, as it already does.
- Reuse D2b/D2c wholesale. This is a third trigger for one mechanism.

**Non-Goals**

- **Not the mouse gesture.** Dragging a tiled window's header to swap it with
  another is explicitly the *next* step, and it needs a drop-target model, a
  live preview and a decision about what a drag onto a *split* means — none of
  which the keyboard verb needs. It gets its own task.
- **Not floating windows.** `move_focus` walks the tiling tree only, so
  `Mod+Shift+H` does nothing when everything floats. That is the documented
  **A13** gap, shared with focus walking, and fixing it there fixes it here for
  free (§4.3).
- **Not a new stacking concept.** The raise must not be able to lift an App
  window above a `Top`/`Overlay` shell surface (A7's load-bearing property).
- No new config, no new FIDL.

## 2. Architecture

Two changes, in two places, neither of them new machinery.

### 2.1 The animation is `prepare_layout_change`, a third time

D2c factored the multi-window path into exactly the shape this needs:

```
before = laid_out_rects.clone()          // where the windows are now
model.swap(a, b)                          // the model change
prepared = prepare_layout_change(&before) // predicts after-rects, applies entry
                                          //   values, registers the transitions
layout_tiles()                            // the one real layout
start_prepared_steps(...)                 // now, and only now, start the tweens
```

`prepare_layout_change` already calls `predicted_rects()` **before** the layout
(D2d's fix), applies each window's entry values before any present, and returns
the steps so nothing starts until every window is prepared (D2c §15.8's fix). So
D2e inherits all three ordering bugs' fixes without re-deriving them — which is
the point of that function existing.

Per-window, `prepare_geometry_transition` picks its own shape from the geometry
(D2b §14.12): two equal cells is a **pure move** and animates translation, two
unequal cells is a resize and animates scale with the offset derived. A swap
across a 50/50 split is the pure-move case, which is precisely the one D2b had
to fix, so this rides on already-corrected code rather than exercising it for
the first time.

### 2.2 The raise is *relative*, not absolute

"Slides on top of the other" is a z-order requirement, and z-order in tiling
mode is currently not managed at all: `layout_tiles` only re-sorts children when
something floats or a non-App band is present, so in pure tiling the order is
whatever the windows were inserted in. During a swap the two travelling windows
**do** overlap, and which one wins is therefore an accident of launch order.

The obvious fix — move the focused window to the end of the child list — is
**wrong**, and wrong in a way that would not show up in tiling-only testing:
with a floating window or a shell surface present, `layout_tiles` builds its
order from `placements`, which is sorted by `Layer::rank` first. Appending a
tiled App window to the end would put it above a floating window, and above a
`Top`/`Overlay` shell surface once Epic E lands — breaking A7's one
load-bearing guarantee.

So the raise is expressed as the **minimum relation that satisfies the
requirement**: *`raised` must come after `over`*, and nothing else moves.

```rust
// layout/stacking.rs
pub fn raise_over(order: &mut Vec<TileId>, raised: &TileId, over: &TileId)
```

Both windows are tiled, in the same band, and adjacent in the order, so this
moves one element by one position and cannot reorder any other pair. It is pure
and unit-tested, including the cases that must be no-ops (either id absent,
already correctly ordered, both the same).

### 2.3 Signalling it to the layout

`layout_tiles` owns the reorder, and the swap happens in `keyboard.rs`, so the
request is passed out of band in the pattern `chrome_restyle_pending` and
`shadow_refresh_pending` already use — a field the layout **takes**, so it
applies exactly once and cannot leak into a later pass:

```rust
swap_raise: Option<(TileId, TileId)>   // (raised, over)
```

`layout_tiles` takes it, forces `needs_reorder` while it is set, and applies
`raise_over` **after** the D2-park splice so a park-deferred window's slot is
already accounted for.

**The raise is not cleared afterwards, and does not need to be.** Flatland's
child order is sticky, so the pair keeps its relative order until something
re-sorts; at rest tiled cells do not overlap, so it is invisible, and the next
reorder re-derives everything from `placements` anyway. Adding a second layout
pass purely to undo it would cost a real repaint to fix nothing.

## 3. API & Protocol design

**No FIDL** — the protocol budget is untouched. No new config keys: the
bindings exist, and `[animations] duration_scale` already governs the motion
(D6's switch, so `0.0` gives exactly today's instant swap).

Internal surface:

- `layout/stacking.rs::raise_over` — new, pure.
- `wm.rs` — `swap_raise` field; `layout_tiles` consumes it.
- `keyboard.rs::walk_swap` — rewritten around `prepare_layout_change`.

## 4. Behaviour details worth pinning

### 4.1 Focus does not change, and that is why nothing is owed to the screen

`walk_swap` uses `move_focus` only to *name* the target and immediately restores
focus. So no focus transition occurs, D4's crossfade does not run, and the
accent ring never moves — the window keeps its ring while travelling, which is
what "I am carrying this window" should look like.

This is worth stating because C5 §10's defect was exactly a *swallowed* focus
change. Here there is genuinely nothing to swallow: the model's focus is the
same before and after, so the existing `focus_tile_by_id` early-out is correct
rather than lucky.

### 4.2 A swap that does not move anything animates nothing

`layout_changes` returns entries only for windows whose rect actually changed,
and `geometry_entry` declines a sub-threshold change. Two windows in
same-sized cells still swap *positions*, so both are pure moves and both
animate; two windows whose cells are identical rects cannot exist. A swap
against a wall (`move_focus` finds no neighbour) never reaches the model at all.

### 4.3 Floating mode does nothing, and that is A13's

With every window floating, `move_focus` returns `None` and `walk_swap` returns
early — the same behaviour `Mod+H/J/K/L` has, for the same reason (`move_focus`
delegates to the tiling tree). D4 §13.2 already records this as **A13**, and
when A13 lands, directional *swap* over floating windows will want its own
answer about what "swap" even means for overlapping free-form rects. Out of
scope here, and noted so the gap is not rediscovered as a D2e bug.

## 5. Performance Impact Assessment

Per swap: one layout pass (as today), two windows' worth of D1 tweens, and one
child re-sort of N transforms. **No extra raster** — D3a made a resize
raster-free, and a swap between equal cells does not even change either
window's width, so `header_cap_rasters_total` and `header_title_rasters_total`
must both stay put. The clients are resized at most once, exactly as today.
Nothing allocates per frame: the tween tick reuses `anim_ticks`, and
`raise_over` mutates a `Vec` the layout already built.

Idle behaviour is unchanged — the tweens retire and B4's pipeline settles to
zero presents/s.

## 6. Security Threat Model & Sandboxing

None. No capability, no manifest change, no new component, no client-reachable
surface. The gesture is WM-internal and keyboard-driven through the existing
`fuchsia.ui.input3` interposer.

## 7. Automated testing instructions

`fx test camellia_wm_tests --test-filter raise_over` plus the existing
tiling-swap tests. Pure, no device:

1. **`raise_over` puts `raised` after `over`** for every starting arrangement of
   a small order, and moves **nothing else** — asserted by checking that the
   relative order of every *other* pair is unchanged, which is the property that
   protects A7's bands.
2. **`raise_over` is a no-op** when either id is absent, when they are equal, or
   when `raised` already follows `over`. The absent case matters: a swap
   partner can be dismissed between the keypress and the layout.
3. **A7 is not violated**: over an order containing a `Top`-band surface, no
   `raise_over` of two App windows can move an App window past it.
4. **The swap still swaps** — `Bsp::swap` exchanges payloads and leaves the tree
   shape (and therefore the cells) alone; the existing tests cover this and must
   keep passing unchanged.
5. **The selection rule**: `layout_changes` over a before/after pair produced by
   a swap returns exactly the two windows, with each one's entry being the
   other's rect.

What cannot be tested here is the same thing D2 §10.5 records: a transition is
about the frames *between* two states, and every mechanical check in this repo
is about the states. The frames are §8's hand pass.

## 8. On-FEMU QA — the operator's steps

`Mod+Shift+H/J/K/L` is a **modifier chord**, and no input can be synthesised on
this FEMU at all (`InputDeviceRegistry` unreachable; `ffx input` cannot hold a
modifier). So this is entirely a hand pass, and the packaged
`duration_scale = 5.0` is what makes it watchable at ~11 Hz.

**Setup** — three windows, tiled:

```bash
ffx session add fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm
ffx session add fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm
ffx session add fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm
```

then `Mod+Space` to enter tiling mode.

**The feature:**

1. **`Mod+Shift+L`** on the focused window. It must **travel** into its right
   neighbour's cell while that neighbour travels the other way — both moving,
   over about a second, arriving together.
2. **The focused window must be drawn on top** while they cross. Watch the
   overlap: the window with the accent ring is the one that should be in front.
   This is the half of the request that is new, and it is only visible *during*
   the crossing.
3. **Focus must not move.** The accent ring stays on the window you moved, and
   it stays on it the whole way across — not handed over and not flickering.
4. **`Mod+Shift+H`** puts it back. Then `Mod+Shift+J` / `Mod+Shift+K` for the
   vertical axis, which exercises a different `Dir` and, in a dwindle layout,
   usually a different *cell size* — so the transition takes D2b's resize shape
   rather than its pure-move shape.

**Boundaries:**

5. **Swap against a wall**: `Mod+Shift+H` on the leftmost window. Nothing should
   happen at all — no animation, no flicker, no counter movement.
6. **Two windows only**: `Mod+Shift+L` then `Mod+Shift+L` again. They should
   simply trade back and forth, every time. *(This is the case D2b §14.12's bug
   would have broken — equal cells are a pure move, and a `1.0 -> 1.0` scale
   tween is a no-op inside lilt, so nothing would ever report `done` and the
   second swap would be swallowed. It is fixed, and this is the check that
   proves it stayed fixed.)*
7. **Hammer it**: `Mod+Shift+L` a dozen times quickly. Windows must end at exact
   cell geometry with no residual scale or offset, and none left mid-flight.

**Must not have regressed:**

8. **`Mod+H/J/K/L`** still walks focus without moving anything.
9. **`Mod+Space`** out of tiling and back: D2c's animation unchanged.
10. **In floating mode `Mod+Shift+L` does nothing** — expected (§4.3, A13).
11. **With a floating window present in tiling mode**, swap two tiled windows:
    the floating window must **stay above both** throughout. This is the check
    for §2.2 — an absolute raise would pass every other item on this list and
    fail this one.

**Counters** (`ffx inspect show core/session-manager/session:session/camellia_wm`):

```
header_cap_rasters_total     unmoved by a swap
header_title_rasters_total   unmoved by an equal-cell swap
presents_total               stops advancing once the animation settles
```

A swap between equal cells changes neither window's width, so D3a's header
pieces have nothing to repaint; if either counter climbs, something is
re-rastering chrome that only moved.

---

# 9. First FEMU pass (2026-08-29): the teleport, and lilt's guard for a third time

Operator report: the swap works in every direction, but *"when I have one window
on the left half and multiple on the right, and I swap the left one right, the
focused window arrives instantaneously while the unfocused one is animated."*

## 9.1 The device log named it exactly

`prepare_geometry_transition` already logs its chosen signal, and every one of
the reported swaps says the same thing:

```
D2b: id=... rescaling from Rect { x: 15, y: 15, w: 940, h: 1050 }
                       to Rect { x: 965, y: 15, w: 940, h: 520 } (signal ScaleX)
```

**`w: 940 -> w: 940`.** A full-height left half and a half-height right cell
have the *same width* — the BSP splits the right subtree horizontally, so only
the height changes. So `entry.scale.0` is exactly `1.0`, and `geometry_steps`'
scale branch still emits `ScaleX` as `steps[0]`, from `1.0` to `1.0`.

## 9.2 Why that teleports

Three facts compose:

1. lilt's `transition` guards on `value != new_value`, so a `1.0 -> 1.0` tween
   is **never put in flight**.
2. `Tweener::tick` computes `done = !track.anim.in_progress(at)`, so a tween that
   was never in flight reports **`done` on the very first tick**.
3. D2b keyed a geometry transition's completion on `steps[0].kind`.

So the transition completed on frame one. `apply_anchored_offset` derives the
horizontal travel from the live scale *while the transition exists*; with it
gone, the offset stops being applied and the window snaps to its destination
X — while `ScaleY`, which is genuinely in flight, carries on animating the
height underneath. The window that *grows* still visibly changes, which is why
only one of the pair read as broken.

## 9.3 The fix

`transitions::signal_step(&steps)` — **the first step that actually moves**:

```rust
steps.iter().find(|s| (s.to - s.from).abs() > f32::EPSILON).unwrap_or(&steps[0]).kind
```

D2b §14.12 had already moved the signal off `TransitionKind::signal_property()`
and onto the transition, because the answer depends on the *geometry* rather
than the kind. That was right and one step short: it covered the case where
**neither** axis scales (a pure move, which switches to translation steps) and
not the case where **exactly one** does.

**This is the third bug lilt's no-op-on-equal-target guard has caused** — D6's
`finish_all`, D2b's pure-move snap, and now this — and the general form is worth
stating once: *never derive a completion signal from a tween you have not
checked actually moves.* An API that does nothing when you are already heading
somewhere cannot be relied on to signal anything.

Hardened alongside it: `GeometryEntry::progress` now reads from the axis with
the **larger** span rather than trying X first. Both are correct when the spans
are comparable, but a change that is large in one axis and one pixel in the
other would otherwise derive the entire travel from that pixel and jitter.

## 9.4 Tests

Three new, all pure:

- the reported case as a literal (`940x1050 -> 940x520` must signal `ScaleY`),
  plus its mirror and both pure-move axes;
- **a sweep** asserting that for *any* rect pair `geometry_entry` accepts, the
  signal step has a real span — because the failure mode is silent (the window
  merely arrives early) and any geometry can hit it;
- `progress` reads from the larger-span axis.

`fx test camellia_wm_tests`: **454 passed**.

## 9.5 What this says about D2e's own testing

D2e's §7.5 test asserted that an *equal-cell* swap produces two pure moves, and
it passed. The bug lives in the **unequal-cell** swap, which §7.5 did not
construct — and the shape that breaks is not "unequal cells" in general but
"unequal in exactly one axis", which only arises when the two cells come from
different levels of the BSP tree. That is the ordinary case the moment a
workspace has three windows, and it is the one a two-window test can never
produce.

The operator's configuration — one window left, several right — is precisely
the minimal case that generates it. Worth remembering when writing the *next*
transition test: **a two-window fixture cannot express an asymmetric split.**

---

# 10. Close-out (2026-08-29) — QA'd on FEMU

Operator hand pass at `duration_scale = 5.0`. **Swapping works in every
direction**, and after §9's fix the asymmetric case animates correctly too.

| check | result |
|---|---|
| `Mod+Shift+H/J/K/L` swaps in all four directions | pass |
| Both windows travel; they arrive together | pass |
| The asymmetric case (one window left, several right) — the window changing height slides *and* scales rather than jumping | pass, **after §9** |
| The focused window draws on top while the two cross | pass |
| Focus stays on the moved window | pass |
| Swap against a wall does nothing | pass |
| Repeated swaps leave no residual scale or offset | pass |

## 10.1 One item was withdrawn from §8, and it was wrong to be there

§8 item 11 asked to verify that a **floating window stays above two swapping
tiled windows**. That case **cannot be reached today**, and the QA list should
not have claimed it could:

- `Mod+Space` is bound to `toggle_float`, but that action calls
  `toggle_tiling_mode()` — the *global* switch. `Workspace::toggle_float`, the
  per-window one, has **no key binding**; only the mode toggle and the insert
  paths call it.
- Every insert path checks the flag (`if self.tiling_mode { … toggle_float }`),
  so a window opening while tiled is tiled at once.
- Dragging a tiled window does not float it: `Grab::update` operates on
  `ws.floating_rect(id)`, which is `None` for a tiled window, so a move grab is
  a no-op on one.

**So in tiling mode every window is tiled.** Checked against the code rather
than assumed, at the operator's prompting.

## 10.2 The relative raise is kept anyway, and not as defensive coding

§2.2 chose `raise_over` (relative) over "move to the end" (absolute) to protect
A7's bands. With floating-in-tiling unreachable, the *floating* half of that
argument is currently moot — but the other half is not, and it is about to
become live:

`needs_reorder`'s second clause is `p.layer != Layer::App`, and **shell surfaces
are exactly what Epic E adds next**. The moment `camellia_panel` (E2) exists, a
`Top`-band surface sits in the same order as the tiled windows, and an absolute
raise would lift a swapping window over the panel. That is a real case a few
tasks away, not a hypothetical.

It also costs nothing over the naive version — the same one-line call site — so
this is correct-by-construction for a case that will exist shortly, rather than
defence against one that cannot.

The panel-over-window ordering check moves to **E2's** acceptance, where there
will be a panel to put in the way.
