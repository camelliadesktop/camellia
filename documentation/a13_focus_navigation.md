# A13 — Focus navigation: MRU window cycling (`Mod+Tab`)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic A remainder, **A13** (found by
the A11 spike; scope extended 2026-07-26 with the MRU-cycle requirement;
**scope reduced 2026-08-29** — see §0). Depends: A2, A7 (done). Pure
layout/input logic — fully unit-testable off-device.

## 0. Scope change, 2026-08-29 — directional focus is withdrawn

The task shipped in this document originally had two halves. The first —
**geometric directional focus over floating windows**, unifying
`Mod+H/J/K/L` across the floating and tiled sets — is **withdrawn as a
requirement by the operator**. It is not deferred and not a bug: Camellia
is floating-first, and a directional walk over freely-placed overlapping
windows answers a question the user is not asking. Where windows overlap,
"the window to the left" is not a thing a person can point at, and the
i3/sway rule that makes it precise is a rule for a *grid*, which floating
mode does not have.

What replaces it is exactly one thing: **`Mod+Tab` cycles focus through
the windows on the active workspace, most-recently-used first.**

Consequences recorded here so the rest of the tree stays honest:

- `Mod+H/J/K/L` and `Mod+Shift+H/J/K/L` **keep their current behaviour**:
  they walk and swap over the BSP grid, and do nothing when every window
  is floating. That is now **documented as intended**, not a defect —
  `camellia_wm/README.md` says so at the keybinding table, and
  `Workspace::move_focus`'s "focus walking is defined over the tiling
  grid" comment stands as written.
- ROADMAP.md's D4 close-out note ("`Mod+H/J/K/L` exercises it in tiling
  mode only — that is A13's gap") is answered by `Mod+Tab` instead: the
  focus crossfade is exercised in floating mode by cycling. **D4 needs no
  change**, for the same reason it needed none before — the crossfade
  watches the model, not the callers.
- The unification decision in the old §2.1 (one geometric rule replacing
  the tree walk) is dropped with it, so `layout/tiling.rs`'s existing
  `move_focus` tests stay as they are. Nothing migrates.

Everything below is the surviving design.

## 1. Goals & Non-Goals

**Goals**

- **MRU window cycling.** `Mod+Tab` / `Mod+Shift+Tab` walks the windows of
  the active workspace in most-recently-used order, forwards and
  backwards. Identical behaviour in floating and tiled modes.
- **Quick-switch is the common case.** With two windows, `Mod+Tab`
  toggles between them: press, press, press alternates A/B/A. This is the
  Alt-Tab muscle memory that has to work before anything else does.
- **Repeat walks deeper.** Two `Mod+Tab`s in a row reach the third window,
  three reach the fourth, without the intermediate stops re-ordering the
  ring under the user's fingers.
- **Esc cancels** back to the window the cycle started from.
- Focus + raise compose for free (`Workspace::focus`, A7); D4's crossfade
  and E0's `WatchFocused` are the feedback, per step.

**Non-Goals**

- **No directional focus for floating windows** (§0).
- **No switcher overlay** — no thumbnail strip, no window list. Live
  focus+raise per step is the feedback in v1. The session state
  (`ring`, `ix`) is the exact input such an overlay would need, and is
  kept in one place for that reason (§2.3).
- **No cross-workspace cycling.** The ring is the active workspace;
  `Mod+1..4` moves between workspaces.
- **Minimized windows are skipped** (`Mod+Shift+M` restores them). They
  keep their MRU slot, so un-minimizing restores their position in the
  ring rather than sending them to the back.
- **The legacy `fuchsia.session.window.Manager.Cycle` is left alone.** The
  original design rerouted `cycle_tiles()` onto the MRU machinery for
  "one focus-order truth"; that is out of scope now. It is an
  insertion-order enumerator reachable only from `ffx session`, and it
  costs nothing to leave — note that because the MRU hook watches the
  *model* (§2.2), a focus change it causes is recorded in MRU order
  anyway.
- No pointer warping.

## 2. Architecture

One pure module and one small session state machine at the existing
keyboard seam. No FIDL, no new capability, nothing touches Flatland.

### 2.1 MRU order — `layout/mru.rs` (pure)

```
MruOrder { order: Vec<TileId> }      // front = most recently focused
  bump(id)      // move to front, inserting if absent
  remove(id)
  ring(is_candidate, origin) -> Vec<TileId>
                // MRU order, filtered by the caller's predicate, then
                // rotated so `origin` sits at index 0
step(len, ix, forward) -> usize      // wrapping, panic-free on len 0
```

Invariant: no duplicates. Membership is *not* an invariant of the type —
`ring`'s predicate is what makes an entry eligible, so a stale id (a
window on another workspace, a minimized one, one being torn down) is
skipped rather than being an error. That is deliberate: it means the
order survives a window moving between workspaces and back, and it means
a missed `remove` degrades to a skipped entry rather than a panic.

### 2.2 One hook site, watching the model — `wm.rs::sync_focus_mru`

`MruOrder::bump` is called from **one place**: the top of
`sync_focus_levels`, which is D4's "notice a focus change" seam and is
reached from both `layout_tiles` and `redraw_chrome`.

This is D4 §11.2's argument reused verbatim, and it is the whole reason
the feature is small. Focus changes from at least eight places — a
keyboard walk, click-to-raise, a close handing focus on, a workspace
switch, `WindowManager.Activate`, `WindowSelf.ActivateSelf`, un-minimize,
the legacy `Manager.Cycle` — and C6c's QA is on record for what happens
to a verb that gains a step at only some of its callers. Watching
`model.focused()` at a seam every focus change already passes through
catches all of them, including ones written after this task.

The hook is a no-op when the focused window is already at the front,
which is the overwhelmingly common pass.

**Freezing.** While a cycle session is live the hook does **not** bump.
The preview focus of a cycle must not reorder the ring the user is
walking; the order is committed once, when the session ends.

### 2.3 Cycle session — `wm.rs` + the keyboard seam

```
CycleSession { origin: TileId, ring: Vec<TileId>, ix: usize }
cycle: Option<CycleSession>          // Some(..) == MRU frozen

Mod+Tab (or Mod+Shift+Tab) with no session:
  ring = mru.ring(candidate, origin = focused)
       candidate(id) = live tile && on the active workspace
                    && !minimized && not closing (D2)
  fewer than 2 entries -> no-op, no session
  ix = step(len, 0, forward); preview focus ring[ix]
Mod+Tab with a session:  ix = step(len, ix, forward); preview
Escape:                  cancel — focus `origin` back, drop the session
                         (no bump: the origin is already at the front)
any other key press:     commit
a pointer button press:  commit
workspace switch:        commit
the focused window dies: commit (the ring is rebuilt on the next press)
commit = drop the session and bump the now-focused window to the front
```

**Why not hold-Mod / commit-on-release**, as the original design and the
roadmap acceptance both said: because **FEMU never reports a held
modifier**. C6a §11 measured LeftAlt arriving as a press/release pair
**0.345 ms** apart, bracketing only the chord it completes. Commit-on-
release would therefore fire immediately after every single `Mod+Tab`,
which collapses the feature to "toggle the two most recent" and makes the
third window unreachable — on the only machine we can test on. Committing
on *the next thing the user does instead* needs no held modifier, no
timer (so B4's zero-work-when-idle property is untouched), and behaves
identically on hardware. The user-visible difference from Windows is
that the session outlives the modifier release: with **three or more**
windows, `Mod+Tab` ... release ... `Mod+Tab` walks A -> B -> **C**, where
Windows commits on the release and would give A -> B -> A. With exactly
two windows the two are indistinguishable, because stepping deeper just
wraps. To get the "back where I was" toggle with three or more, commit
first -- click something, or press any other key. Nothing else is
observable during the open session, because the preview focus is already
real focus.

If the NUC turns out to want true Windows semantics, the cheap way in is
to commit on a Mod *release* only when it lands more than ~50 ms after
the press that completed the chord: FEMU's synthetic 0.345 ms pair falls
below any such threshold and would keep behaving exactly as it does now,
while a genuinely held modifier would commit. Not built -- it is a
heuristic with a magic number, and it buys nothing on the only machine we
can test on.

Preview focus is **real** focus, via `focus_tile_by_id` — so it raises
(A7), crossfades (D4), and tells the app (E0 `WatchFocused`). With no
overlay, that is the only feedback there is, and it is the right one.

### 2.4 The FEMU reachability question, answered before anything else

`Mod` on its own does not reach the guest usefully (C6a), and `Alt+Tab`
is a chord the *host* desktop may claim before AEMU ever sees it. So the
first thing built is the probe, not the feature: `process_key_event` logs
every `Tab` event it receives with its type and modifier bits. It is one
line, one log per Tab press, and it separates the three outcomes a failed
hand test would otherwise leave tangled:

- no line at all → the host or AEMU swallowed the chord; rebind (the
  binding is config, the mechanism is not) and retest on the NUC (H0a).
- a line with no ALT/META bit → Tab arrived bare; the chord did not form.
- a line with the bit, and no focus change → the defect is ours.

It is kept, not removed after the check, exactly as C6a kept its
`mod_pressed` line, and for the same reason.

**Result (2026-08-29): `Mod+Tab` does not reach FEMU** — outcome one. The
*host* desktop (Hyprland/Omarchy) claims `Alt+Tab` for its own window cycling
and consumes it before AEMU sees the key, so AEMU's "send keyboard shortcuts
to virtual device" setting cannot recover it; the guest logs nothing at all.
Note this is a level above the interception the README already documents: that
one is AEMU's, and this one is the host compositor's, so the documented remedy
does not apply.

The remedy is the one §2.4 anticipated — **rebind, because the binding is what
FEMU cannot exercise and the mechanism is not**. The packaged config therefore
carries **both** chords on the same two actions: `Mod+Tab` / `Mod+Shift+Tab`
for hardware, and `Mod+A` / `Mod+Shift+A` as the emulator-testable twin. The
`Tab` entry in `parse_key` and the probe line both stay: `Mod+Tab` is still
the chord that matters on the NUC (H0a), and the probe is what will confirm it
there in one press.

## 3. API & Protocol design

No FIDL. Two new A4 keybinding actions, `focus_next` / `focus_prev`,
bound by default to `Mod+Tab` / `Mod+Shift+Tab` in `camellia.toml`.
`parse_key` gains `TAB` (it did not have it — verified). E0 interplay:
preview focus flows through `Workspace::focus`, so `WatchFocused` fires
per step, by design.

**Config-file trap (fourth occurrence).** `camellia.toml` is copied to
`/data` once and never re-synced, so a device that has run Camellia
before will not have the new bindings. `/data/camellia.toml` must be
deleted (or the two lines added by hand) — the same footgun C2's palette,
B8's harness and C6a's `mod_drag` each hit.

## 4. Performance Impact Assessment

Zero per-frame cost: nothing here runs in `build_frame` or a reconciler.
`sync_focus_mru` is one `Vec` front comparison per layout pass, and a
`Vec::remove` + `insert(0)` only when focus actually changed (bounded by
the window count). A cycle session allocates one `Vec<TileId>` per
session — not per step. No new wakeups, no timers, no IPC.

## 5. Security Threat Model & Sandboxing

None. WM-internal focus policy over keys the WM already consumes; no
manifest, capability or routing change.

## 6. Automated testing instructions

`fx test camellia_wm_tests` (all pure, no device):

1. **MRU order** (`layout::mru` tests): `bump` moves to front and inserts
   once (no duplicates) whatever the churn; `remove` is idempotent;
   `ring` filters by predicate and rotates the origin to index 0; a ring
   with the origin absent still returns the filtered order; `step` wraps
   both ways and never panics on an empty or single-entry ring.
2. **Quick-switch**: a two-entry ring alternates A/B/A across repeated
   forward steps — pinned as its own test, because it is the case a user
   notices first.
3. **Walk deeper**: a four-entry ring reached by three consecutive
   forward steps visits entries 1, 2, 3 in order and wraps to 0;
   `Mod+Shift+Tab` from a fresh session lands on the *least* recent.
4. **Freezing**: stepping does not reorder the ring (the ring is a
   snapshot by construction, so the test pins that a bump *would* have
   changed it).
5. **Skipping**: minimized and other-workspace ids are absent from the
   ring but keep their MRU slot, so an un-minimize restores their
   position.
6. **Key classification** (`keyboard::cycle_key_effect`): `Tab` steps,
   `Escape` cancels, modifier keys are ignored (they must not end a
   session — the Mod release arrives 0.345 ms after the press), anything
   else commits.
7. **Config**: `parse_key("Tab")` resolves; `Action::parse("focus_next")`
   / `("focus_prev")` resolve; the packaged `camellia.toml` binds
   `Mod+Tab` and `Mod+Shift+Tab` to them.

## 7. On-FEMU QA

Written out in full in the close-out (§8) when it runs. In outline:
the §2.4 probe first (done — see above), then quick-switch with two
windows, walk-deeper with four, Esc-cancel, a minimized window skipped, and
the same again after `Mod+Space` in tiling mode — all driven with `Mod+A` /
`Mod+Shift+A` on FEMU, and re-checked on `Mod+Tab` when the NUC arrives.

## 8. FEMU pass 1 (2026-08-29) — two defects, both fixed

Driven with `Mod+A` / `Mod+Shift+A`, since `Mod+Tab` never reaches the guest
(§2.4). Hand-driven: no input can be synthesised on this FEMU at all
(`InputDeviceRegistry` unreachable), which is the same standing blocker that
gates B8's snap scenarios and H6.

**Passed:** `Mod+Shift+A` walked backwards through every window on the
workspace; a mouse press committed the walk; the same behaviour held after
`Mod+Space` in tiling mode; the ring was workspace-local; a minimized window
was skipped (observed on the backward walk).

**Failed, and fixed:**

### 8.1 Forward cycling reached only the second window

`Mod+A` alternated between two windows forever; `Mod+Shift+A` was correct.

**Cause: `cycle_key_effect` asked `key == Tab`.** The step key is a *config*
question — that is the whole point of an A4 binding — but the classifier had
the answer baked in. So the moment the chord moved to `Mod+A`, every step key
classified as `Commit`, the session ended on its own step, and each press
started a *fresh one-step walk* from the newly-committed origin.

The asymmetry is what makes this worth writing down, because it is exactly
what made the bug read as a platform quirk on the device rather than as our
defect. A one-step-from-scratch walk is **degenerate forwards and correct
backwards**: forwards it always lands on ring[1], which is the window you just
came from, so it ping-pongs; backwards it always lands on ring[len-1], the
*least* recent, and since each commit rotates the order that genuinely visits
every window in turn. A gesture that works perfectly in one direction is not
evidence that the mechanism is sound.

The fix classifies on the **resolved action** (`FocusNext`/`FocusPrev`), not
the key, which means the decision has to move *after* the keybinding match
rather than before it. `Escape` and the modifier keys stay keyed on the key
itself — they are the two cases that are deliberately not bindings.

**Standing lesson: a rebindable gesture must not test for its own key
anywhere.** Ask what the key was bound to. And a feature whose acceptance was
only ever exercised on its default binding has not been tested — this defect
was invisible until the chord moved, and the unit tests passed throughout
because they asserted the same hard-coded key the code did.

### 8.2 Focus moved to a window that stayed buried

Both directions. The ring and the focus were right; the window was not
visible, so cycling walked through windows the user could not see.

**Cause: focusing and raising are two operations, and only one of them was
being applied.** `focus_tile_by_id` -> `Workspace::focus` -> `floating.raise`
commits the raise to the **model**, but what it applies to the *screen* is
`apply_focus_change` -> `redraw_chrome`, which reconciles chrome tiles,
shadows and rings and **does not restack**. The Flatland child order is
rewritten in exactly one place, `layout_tiles`.

Click-to-raise (G4) has never shown this because it writes the pair out
inline: `focus_tile_by_id(id)` immediately followed by `layout_tiles()`. That
pairing was the only reason raising worked anywhere, and it was a local
convention rather than a function, so A13 could not inherit it. It is now
`wm::focus_and_raise`, and the click path calls it — one function, both entry
points, which is C6c's rule and A14's `begin_swap_drag_on` again.

**Deliberately not folded into `apply_focus_change`**, which would have given
every focus verb a raise for free and is the tempting one-line version: that
seam has 18 call sites, several inside transition sequences where D2, D2c and
D2d *each* paid a bug for the exact position of a layout pass relative to a
present. A raise is also only meaningful for a floating window, and the tiled
directional walk that uses that seam has no z to change.

This is the **fifth** instance of the family the C5 close-out named — a
mutation committed to the model whose application to the screen goes missing —
after C5's focus flip, C6's frozen tile, C6c's un-animated minimize and D3b's
handed-back chrome geometry. The shape here is the newest variant: not a
swallowed side effect, but *two* side effects owed to one commit, of which the
cheaper one was being paid.

### 8.3 FEMU pass 2 (2026-08-29) — acceptance met

Everything 8.1 and 8.2 had blocked, re-run by hand after the fixes:

- **Forward walk-deeper.** `Mod+A` reaches the third and fourth windows, and
  the order does not shift underneath the walk.
- **Raise on every step, in both directions** — the window a step lands on is
  on top and visible, which is what 8.2 was.
- **Escape cancels** back to the origin, and the origin comes back *visible*
  (it had been buried by the steps walked past it).
- **A minimized window is skipped on a forward walk**, as it already was on the
  backward one.

With pass 1's `Mod+Shift+A` reverse walk, mouse-press commit, tiling-mode
equivalence and workspace-locality, the §7 acceptance is **met**. All of it
hand-driven: no input can be synthesised on this FEMU at all
(`InputDeviceRegistry` unreachable), the standing blocker that also gates B8's
snap scenarios and H6. The pure half — MRU invariants, ring/step arithmetic,
session-key classification — is covered by 11 unit tests.

**One confirmed-expected behaviour, asked about during the pass:** a walk
**continues** across a `Mod` release rather than restarting (A -> B, release,
press again -> C). That is §2.3's decision showing itself, not a FEMU
limitation; the reasoning and the ~50 ms escape hatch are recorded there.

**Still open, and not FEMU's to answer:** `Mod+Tab` itself, on the NUC (H0a).
The §2.4 probe line will settle it in one press.
