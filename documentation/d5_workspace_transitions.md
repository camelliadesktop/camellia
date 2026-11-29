# D5 — Workspace transitions (the swipe)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D5** — the last build task in
the epic. Depends: D1 (the engine), A9 (the workspace model), D2 (the transition
bookkeeping and the park deferral), D2c (the multi-window ordering rules it
already paid for).

## 1. Goals & Non-Goals

**Goals**

- Switching workspaces reads as **one desktop sheet sliding sideways**: the
  windows you are leaving travel off one edge while the windows you are going to
  arrive from the other, at the same time and the same speed.
- The **direction follows the workspaces' virtual order**: going to a
  higher-numbered workspace moves the view right, so its windows enter from the
  right and the old ones leave to the left. Going to a lower one does the
  reverse.
- Every route into a workspace switch animates, not just `Mod+1..4`.

**Non-Goals**

- **No overview / exposé.** The §2 catalog's "workspace/overview transitions"
  named both; an overview is a different feature (a scaled grid of workspaces,
  its own input model) and belongs with the shell fleet, not here.
- No wrap-around animation. `switch_workspace` takes an absolute index and does
  not wrap, so there is no "past the last workspace" case to express.
- No per-window stagger (§4.4).
- No animation of the desktop background: it is one solid colour across the
  whole display, so sliding it would be invisible.

## 2. What happens today

`switch_workspace` mutates the model and lays out. `layout_tiles` then places
the new workspace's windows at their rects and **parks** everything else —
`Frame::park` sets the frame's *position* to an off-screen constant. The
switch is therefore a cut: one frame has the old set, the next has the new.

Two properties of that make the swipe cheap:

- A parked window is parked by **position**, and D2's animation **offset** is a
  separate term added to it (§8.1 of the D2 doc). So a window can be laid out at
  its real position and slid off-screen by an offset, which is exactly what an
  exiting window needs — and it lands back at its real position by the offset
  returning to zero, which is what an entering one needs.
- D2 already has the concept of a transition that **defers the park sweep**
  (`TransitionKind::defers_park`, built for minimize). An exiting window needs
  precisely that: it has left `placements`, and it must stay on screen anyway
  until its slide finishes.

## 3. Architecture

Two new kinds, because they end differently:

| Kind | Offset animates | On completion |
|---|---|---|
| `WorkspaceEnter` | `(±W, 0)` → `(0, 0)` | nothing — the window is already home |
| `WorkspaceLeave` | `(0, 0)` → `(∓W, 0)` | **park** the frame and clear the offset |

`W` is the **display** width, not the work area's, so a window clears the screen
completely even if a strut has narrowed the work area (E1). The signs are the
direction rule: a switch to a *higher* index moves the view right, so incoming
windows enter from `+W` and outgoing ones leave to `-W`.

Only `TranslateX` is animated. A vertical component would need a second tween
whose only job is to stay at zero, and D2 §9.3's rule — never run a tween that
another tween's value implies — applies just as well to one that nothing
implies. The **signal property** is therefore `TranslateX`, which
`ActiveTransition.signal` already carries per-transition since D2b.

## 4. Design decisions

1. **The whole desktop moves as one sheet.** Every window in both sets shares
   one style and one distance, so the group cannot shear. That is what makes it
   read as a swipe rather than as N windows that happen to be moving.
2. **Direction from the index, not from history.** `2 → 4` and `3 → 4` both come
   from the right; `4 → 1` goes left. The rule is a comparison, is what a user
   pointing at a numbered row of workspaces expects, and needs no state.
3. **Exiting windows defer the park**, reusing D2's mechanism rather than a
   second one. The alternative — park them and animate something else — would
   mean animating a window that is, by the model's account, not there.
4. **No stagger**, deliberately, and this is the second task to decide it (D2c
   §15.4 was the first). A stagger reads as *sequence*; a swipe is one gesture.
   `Style.delay_ms` exists if a future taste says otherwise.
5. **Ordering is settled law by now.** D2c and D2d cost three bugs between them
   and produced one rule: *anything a transition needs the layout to know must
   be registered before `layout_tiles` runs; anything it needs the screen not to
   show must be applied before the present.* Here that means: capture the
   outgoing set, switch the model, register both transitions **and** apply the
   entry offsets, **then** lay out (so the park sweep defers), then start the
   tweens, then present.
6. **Every route animates**, because the seam is `switch_workspace` itself —
   which `Mod+1..4` uses, and which `move_focused_to_workspace` calls since it
   started following the window (A9 amendment). A dock or an E0 client calling
   `SwitchWorkspace` gets it too.

## 5. Performance

One `TranslateX` tween per visible window in **both** sets — so on a busy
desktop, roughly twice the window count, for 250 ms. All are transform-only on
C5a's frame; no raster, no client resize, no layout beyond the single pass the
switch already did. The exiting set holds its Flatland resources for the
duration, which it would have held anyway — parking never released anything.

## 6. Test plan

Pure (`render/transitions.rs`):

1. **Direction:** a switch to a higher index enters from `+W` and leaves to
   `-W`; a lower index reverses both. Stated as a table over (from, to).
2. **The two sets are opposite and equal:** the entering offset and the leaving
   offset have the same magnitude and opposite signs, so the sheet cannot shear.
3. `WorkspaceLeave` **defers the park** and `WorkspaceEnter` does not.
4. Both signal on `TranslateX`, and it is a property they animate — the
   invariant D2b's `signal_property` test already states for the other kinds.
5. Reduced motion (D6): both land on their endpoints in a single tick with
   `done`, so a leaving window still parks.

The rest is the FEMU pass, per D2 §10.5: a transition is about the frames
between two states, and every mechanical check here is about the states.

---

# 7. Build (2026-08-28) — built and unit-tested; hand pass outstanding

`fx test camellia_wm_tests`: **420 passed**. Five new tests.

**What shipped:** `TransitionKind::{WorkspaceEnter, WorkspaceLeave}`,
`SwipeDirection::between`, `swipe_offsets`, `swipe_step` and a `WORKSPACE_MS`
of 250 (pure); `wm.rs::prepare_workspace_swipe`, called from
`switch_workspace`; completion arms that reset the entering window's offset and
**park** the leaving one.

**Three things fell out of existing work rather than needing anything new:**

- **The park sweep already asks `defers_park()`**, so adding `WorkspaceLeave`
  to that predicate was the whole of keeping outgoing windows on screen. D2
  built it for minimize and it generalised untouched.
- **`ActiveTransition.signal` is already per-transition** (D2b), so a kind that
  animates only `TranslateX` needed no further plumbing to complete.
- **The ordering was settled law.** D2c and D2d cost three bugs between them to
  establish that a transition must be registered before `layout_tiles` and its
  entry values applied before the present; `switch_workspace` was written that
  way from the start, and neither bug recurred.

**One deliberate exclusion:** with `duration_scale = 0` the swipe is skipped
entirely rather than run as a one-tick animation. A workspace switch with motion
off should be a single instant layout, not an instant layout with a park
deferral threaded through it.

## 8. Manual QA on FEMU

The emulator, `fx serve` and the session are up with two windows on workspace 1
(`cosmic_gallery_app`, CSD, and `hello_world_app`, SSD).
`duration_scale` is 5.0, so a 250 ms swipe takes about 1.2 s — long enough to
watch each half.

**Set up two populated workspaces first**, because a swipe with an empty side
only shows half the effect:

1. `Mod+2`, then launch an app there (any app from the launcher).
2. `Mod+1` to go back.

**The feature:**

3. **`Mod+2`** — workspace 2 is to the *right*, so its windows should arrive
   **from the right edge** while workspace 1's leave **to the left**, together,
   at the same speed. Then **`Mod+1`** and the whole thing reverses.
4. **`Mod+1` from workspace 4** (`Mod+4` first) — a two-step jump must swipe the
   same way as a one-step one: direction is the *order*, not the distance.
5. **Watch the two halves specifically.** They must move as one sheet — same
   speed, same distance, no shear. If the entering set is faster or arrives
   first, that is the bug this design's "one sheet" rule exists to prevent.

**Must not have changed:**

6. `Mod+Shift+2` (move the focused window to workspace 2) — since the A9
   amendment this *follows* the window, so it should swipe too, with the moved
   window arriving as part of the incoming set.
7. Everything from D2/D2b/D2c: open, close, `Mod+M`, `Mod+Up`, `Mod+Space`.
8. **With `duration_scale = 0.0`** the switch is instant, and — importantly —
   the old workspace's windows are actually **gone**, not left on screen. That
   is the check that the park still happens when the animation does not.

**Robustness:**

9. **Switch rapidly** — `Mod+2`, `Mod+1`, `Mod+2` in quick succession. The
   desktop must end showing exactly the destination workspace's windows, with
   nothing stranded off-screen and nothing left visible that belongs to another
   workspace. This is the one to try hardest, because a swipe interrupted
   mid-flight is the case where a deferred park could be missed.
10. **Switch while another animation runs** — maximize a window and press
    `Mod+2` while it is still growing. That window keeps its maximize
    transition (one transition per window) and simply does not swipe; the rest
    do.

**Counters:** `chrome_bytes_written_total` should not move at all for a
workspace switch — a swipe is transform-only, and the chrome was already
rastered for both sets. If it climbs, something is re-rastering per frame.

**The log** prints `D5: swiping Right from workspace 0 to 1 (N window(s))`, with
N counting **both** halves — so a switch between two populated workspaces should
report the sum, and a switch to an empty one should report only the leavers.

---

# 9. Close-out (2026-08-28) — QA'd on FEMU

Operator hand pass at `duration_scale = 5.0`, with windows on three workspaces.
**Verified:** the desktop swipes as one sheet, direction follows the workspace
order (`4 → 1` behaves like `2 → 1`), the two halves move together without
shear, `Mod+Shift+N` carries its window, and the rapid-switching sequence that
crashed no longer does.

## 9.1 The crash: a window in two states at once

**Symptom:** `Mod+1`, `Mod+3`, `Mod+2` in quick succession, with windows on all
three workspaces, killed the window manager:

```
Flatland client(CamelliaWM): RemoveChild failed, connection between
    parent 4 and child 248 not found
Flatland::CloseConnection() error: kBadOperation
Flatland DESTROYED session_id=9
```

...followed by every child channel closing, because the session was gone.

**The clue was two switches earlier**, in D5's own log line:
`D5: swiping Left from workspace 2 to 1 (0 window(s))`. Zero windows meant both
halves had been skipped, which happens only when the windows already have live
transitions — the previous swipe had not finished.

**The cause is the z-order reorder.** `layout_tiles` rebuilds child order by
removing every window and re-adding it in sequence, and it builds that list from
*two* sources: the windows the layout is placing, plus windows whose transition
**defers the park** (D2 §10.1 added the second source, for minimize).

Switch away and straight back, and a window is in both: it still has a live
`WorkspaceLeave`, and it is back in `placements` because its workspace is active
again. Its id lands in the order list **twice**, so the second `remove_child`
names a child that is already detached — and Flatland answers a bad operation by
closing the session.

**Two fixes, because there were two problems:**

1. *The crash.* A park-deferring window is spliced in only when the layout is
   **not** already listing it. The list must contain each window at most once,
   and that is now an invariant with a test that fails if a third park-deferring
   kind is added without checking it against this rule.
2. *The behaviour underneath.* Switching back mid-swipe used to **skip** the
   window, leaving it sliding off-screen while belonging to the visible
   workspace. A live swipe is now **reversed**: D1 retargets a running track
   from its current value, so the window turns around from wherever it had slid
   to rather than snapping back to the edge first. That is D2 §3.4's
   "never queue, never snap", which D5 had not been honouring.

**What is worth carrying forward:** D2's park deferral was written for exactly
one caller and had one implicit precondition — *a park-deferring window is not
in `placements`* — which was true for minimize and silently false for a
workspace switch. **A second consumer of a mechanism is where its unstated
assumptions surface**, and the cost here was a crash rather than a glitch,
because the assumption was load-bearing for a Flatland protocol invariant rather
than for a visual one.

## 9.2 The spec change: a carried window stays put

`Mod+Shift+N` moves the focused window to another workspace and follows it (the
A9 amendment). D5 initially treated the moved window as part of the *incoming*
set, so it flew in from the far edge alongside windows that had been sitting
there all along.

That is the one reading of the animation that is untrue: the window came **with**
the user. It is now **carried** — exempt from the swipe, holding its exact screen
position while the rest of the desktop slides past it. Everything else is
unchanged: the old workspace's windows still leave, the destination's existing
windows still enter.

It reads right for a second reason as well. The model preserves a window's
geometry across workspaces, so its rect on the destination is the rect it
already had; it genuinely does not move, rather than being animated to look as
though it does not.

`switch_workspace_carrying(index, carried)` is the general form and plain
`switch_workspace` passes `None`, so `Mod+1..4` and any E0 client are untouched.

## 9.3 What D5 did not need

- **No new park machinery**: `defers_park` generalised from minimize untouched.
- **No new completion plumbing**: `ActiveTransition.signal` has been
  per-transition since D2b, so a kind animating only `TranslateX` just worked.
- **No ordering bugs**: D2c and D2d cost three between them to establish that a
  transition is registered before `layout_tiles` and its entry values applied
  before the present. `switch_workspace` was written that way from the start and
  neither recurred — which is the first time in this epic that a new transition
  landed without one.
