# D2 + D4 — Open/close/minimize animations & focus transitions

Tasks: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D2** (open/close/minimize)
and **D4** (focus transitions) — designed together: both are thin consumers
of D1 ([d1_animation_framework.md](d1_animation_framework.md)) and share the
interruption rules. Depends: D1, A6 (states — done), C5 (ring crossfade
surfaces), C3 (shadow opacity).

## 1. Goals & Non-Goals

**Goals**

- **D2:** windows scale+fade on open and close; minimize/restore animates
  toward/from a target anchor; all at 60 fps, interruptible, and correct
  about *lifecycle* (a closing window's viewport is dismissed only when its
  animation completes — never before, never leaked).
- **D4:** focus change crossfades the C5 ring (focused↔muted opacity pair),
  C3 shadow strength, and C4 inactive dim — one coordinated, short fade
  instead of an instant flip.

**Non-Goals**

- No workspace transitions (D5), no drag smoothing (D3). No client-content
  animation (the client's last frame is what scales — Flatland samples the
  retained image; that is exactly the desired macOS-like behavior). No new
  animation machinery — if a transition needs a primitive D1 lacks, that is
  a D1 change first.

## 2. Transition catalog (the spec)

All styles TOML-tunable (`[animations.<name>] duration_ms, easing`);
defaults below. Every opacity is perceptual (C0 via D1's adapter).

| Transition | Trigger (existing seam) | Animated properties (targets) | Default |
|---|---|---|---|
| **Open** | tile first laid out (`GraphicalPresenter.PresentView` → first arrange) | Scale 0.92→1.0 + Opacity 0→1 on the window's frame transform, anchored at rect center (§3.1) | 180 ms, ease-out |
| **Close** | dismiss path (Mod+Q / close button / client exit) | Scale 1.0→0.94 + Opacity 1→0; **viewport release deferred to done** (§3.2) | 140 ms, ease-in |
| **Minimize** | A6 `Minimized` entry | Scale →0.85 + Opacity →0 + Translation toward the restore anchor (§3.3) | 200 ms, ease-in |
| **Restore** | A6 minimize exit (`Mod+Shift+M`) | reverse of minimize | 200 ms, ease-out |
| **Focus in/out (D4)** | focus change (`focus_tile_by_id` / walk) | ring focused-opacity 0↔1 + muted 1↔0 (C5 pair), shadow opacity between C3's two levels, window dim between C4's two levels — all on the *two* affected windows | 120 ms, linear-ish ease |

### 3.1 Anchored scale

Flatland `SetScale` scales about the transform origin; center-anchored
scale = animate Scale and Translation together
(`t = center − scale·center`). D1 runs the two tweens with the same style;
a pure helper `anchored_scale_ops(rect, s) -> (scale, translation)` computes
per-frame pairs — unit-tested, shared by open/close/minimize.

### 3.2 Close lifecycle (the one correctness risk)

Today dismiss releases the viewport promptly. With D2: dismiss →
`Closing` flag on the tile (input detached immediately: hit regions
removed, focus handed to the A5 successor **at once** — focus never waits
for animation) → close tween → on done: the existing release path.
Client-died-mid-animation (A5 race): the retained image persists through
the animation (Flatland keeps content while the viewport lives) — the tween
completes on schedule, then releases. A second dismiss for a `Closing` tile
is a no-op (idempotent). Timeout guard: if `done` is somehow lost, a
watchdog-style assert in debug + a hard cap (2× duration) forces release —
never leak a viewport to an animation bug.

### 3.3 Minimize anchor

No dock yet: anchor = bottom-center of the work area (where the dock will
live, E3). The anchor is a single function (`minimize_anchor(work_area)`)
E3 later redirects to the dock icon rect — the animation code doesn't
change.

### 3.4 Interruption matrix (shared D2/D4 rule)

Per D1 decision 3, same-key restart = retarget. Specifics: open interrupted
by close → close retargets from current scale/opacity (small, correct);
minimize interrupted by restore → reverse from current value; focus
ping-pong (rapid Mod+H/L) → ring/shadow/dim retarget midway — never queue,
never snap. A grab (D3, pointer) on an animating window cancels its
Translation/Scale tweens, keeps opacity.

## 4. API & Protocol / 6. Security

No FIDL, no manifests. TOML additions as in §2 (+ `[animations] enabled`
master switch = D6's MotionScale 0). Security: none.

## 5. Performance Impact Assessment

≤ 3 windows animating in normal use (open/close + two focus targets):
< 10 tweens — noise vs D1's budget. Close defers viewport release by
~140 ms: bounded resource retention (one window's worth), accepted.
Everything else is D1 cost.

## 7. Automated testing instructions

`fx test camellia_wm_tests --test-filter transitions` (pure, over D1's
tweener + a mock op sink):

1. Catalog conformance: each transition emits the §2 property set with the
   configured style; TOML overrides apply; `enabled=false` ⇒ instant
   endpoints (single-tick, D1 MotionScale 0 path).
2. Anchored-scale helper: for random rects, the (scale, translation) pairs
   keep the rect center fixed within ε at every interpolation point; s=1 ⇒
   identity.
3. Close lifecycle: dismiss → release only after done; double-dismiss
   idempotent; client-death mid-tween still releases exactly once at done;
   the 2× cap fires on a swallowed done (fault-injected). Focus moves to
   the successor at dismiss time, not done time (A5 composition).
4. Interruption matrix: each §3.4 row as a sequence test — value continuity
   (no per-tick jump > tween delta) and correct terminal state.
5. D4 pair coherence: one focus change emits ring/shadow/dim tweens for
   exactly the two windows; rapid ping-pong (10 flips in 200 ms simulated)
   ends with exactly one focused window's surfaces at focused values and
   all others at muted (the "no stuck half-faded ring" guarantee).

On-FEMU QA (correctness only — **smoothness is a NUC check**, per B4 §7.7
FEMU's Scenic frame signal is ~11 Hz for full-screen scenes, so FEMU shows
correct-but-steppy motion; the 60 fps acceptance runs on the NUC/H0a):
open/close/minimize/restore animate correctly end-to-end
(`ffx trace` frame spacing; B7 histograms); `Mod+Q` during an open
animation → clean close, no flash, no orphaned viewport
(`ffx inspect` window counts + A5's no-error-logs check); rapid focus
walks leave no half-dimmed window; `[animations] enabled=false` restores
today's instant behavior exactly (golden B8 comparison stays byte-stable
on the static scenes).

---

# 8. D2 build design (2026-08-26)

The catalog above was written before D1 was built and before C5a, C6 and C4
landed. D1 turned out to deliver exactly the seam it promised — `Tweener`,
`animate_property`, `emit_animated_property` and a `build_frame` tick clocked
off `requested_presentation_time` — so D2 really is a call-site task. What the
original design did **not** anticipate is that `layout_tiles` is a second
authority over the same Flatland properties, and that is where the whole of this
section goes.

## 8.1 Layout and animation both own the frame's translation (the integration risk)

Since C5a a window's position is one `frame.set_position(...)`, and
`viewport.rs::layout_tiles` calls it **for every visible window on every layout
pass**. A `TranslateX/Y` tween writes the same property. Any layout that lands
mid-transition — a config reload, another window opening, a workspace switch —
would silently stomp the animation back to the layout position.

Guarding the write ("skip if animating") would work and is what the original
design implies, but it makes every future writer of `layout_tiles` responsible
for remembering the rule. Instead the two authorities are **separated**:

* `Frame` keeps its **layout position**, which only `layout_tiles` sets.
* `Frame` gains an **animation offset**, which only the tween emission sets.
* The Flatland translation is `layout + offset`, applied by whichever of the two
  wrote last.

Neither can clobber the other, no ordering rule has to be remembered, and the
composition is exactly what anchored scale wants anyway (§8.2). The cost is one
extra `(f32, f32)` per window and one addition per write.

**This changes a D1 seam:** `emit_animated_property`'s `TranslateX/TranslateY`
arm moves from setting the absolute position to setting the offset. D1 was built
with no call sites precisely so its first consumer could do this; D2 owns it.

## 8.2 Anchored scale is a pure function of size

Flatland's `SetScale` scales a transform's children about its **origin**, which
is the window's top-left. Scaling by `s` maps `[0,w]x[0,h]` to `[0,sw]x[0,sh]`,
so the centre moves. Keeping it fixed needs

```
offset = (w * (1 - s) / 2,  h * (1 - s) / 2)
```

which is a *delta on top of the layout position* — the same offset §8.1 just
introduced, not a coincidence. `render/transitions.rs::anchored_scale_offset`
is the one implementation, pure and unit-tested, shared by open, close and
minimize.

Because the offset depends on `s`, the translation tween cannot simply run
alongside the scale tween with its own endpoints: it must track whatever the
scale currently is. So **scale drives, translation follows** — the emission
point recomputes the offset from the live scale rather than tweening X and Y
independently. That is simpler than the original design's "run the two tweens
with the same style" and cannot drift if the two tweens are ever retargeted
differently.

## 8.3 A transition is a state the WM can see

Two of the four transitions need `layout_tiles` to *not* do what it normally
would:

* **Minimize** — a minimized window is absent from `placements`, so the park
  sweep translates it off-screen immediately. The animation would never be seen.
* **Close** — `remove_tile` tears the window down; the animation needs it alive.

So the WM carries `transitions: HashMap<TileId, Transition>` where `Transition`
records the kind (`Opening`, `Closing`, `Minimizing`, `Restoring`) and, for the
capped close, the deadline. The park sweep skips a tile that is `Minimizing`;
teardown is deferred while `Closing`.

`Tick.done` already fires exactly once per tween (D1 retires the track on the
frame it lands), so completion routes through one `on_transition_done`.

## 8.4 Close defers teardown, but never input or focus

Per §3.2, and worth restating because it is the one place a bug would be
user-visible rather than cosmetic: at **dismiss** time the window immediately
stops being interactive — hit regions forgotten, focus handed to the A5
successor, `Closing` recorded, a second dismiss a no-op. Only the *release* is
deferred to `done`. A closing window must never be focusable or clickable while
it fades.

The hard cap is kept: if `done` is somehow lost, the transition is force-completed
after `2x duration`, so an animation bug can never leak a viewport. The cap is
checked in `build_frame`, which is the one function guaranteed to run every
frame.

## 8.5 What C4 removed

The §2 catalog lists a "window dim between C4's two levels" for D4. **C4 was
reversed** (`c4_translucency.md` §8) — Camellia does not dim inactive windows,
and `ring_opacity()` is pure set selection. D4, when it lands, animates the ring
pair and the C3 shadow only. No effect on D2; recorded so the catalog is not
read as a spec for something that no longer exists.

## 8.6 Scope

D2 only: **Open, Close, Minimize, Restore**. D4 (focus) stays unbuilt — it is a
separate call site against the same machinery, and keeping them apart means a
regression in one is not confused with the other. FEMU shows correct-but-steppy
motion (~11 Hz frame signals, B4 §7.7), so this task's acceptance is
**correctness**; smoothness is an H0 check on the NUC.

## 8.7 Test plan

Pure tests over `render/transitions.rs` and the tweener, no device:

1. `anchored_scale_offset` keeps the rect centre fixed for random sizes and
   scales, and is the identity at `s = 1`.
2. The catalog: each transition yields the documented property set and style;
   TOML `duration_scale = 0` collapses every one to its endpoint in a single
   tick (D6 path).
3. Transition bookkeeping: `Closing` is idempotent; a `Minimizing` tile is
   excluded from the park sweep and included after `done`; the `2x` cap
   force-completes a swallowed `done`.
4. Interruption (§3.4): open interrupted by close retargets from the live value
   rather than snapping; minimize interrupted by restore reverses.

---

# 9. D2 close-out (2026-08-26)

Built, unit-tested and QA'd on FEMU. What landed, what changed from §8, and the
one acceptance item that cannot be run here.

## 9.1 What landed

* `render/transitions.rs` — the catalog as pure data: `TransitionKind`,
  `steps_for`, `entry_values`, `anchored_scale_offset`, `minimize_anchor`,
  `minimize_travel`, `minimize_progress`, `COMPLETION_CAP`. 11 unit tests.
* `frame.rs` — the §8.1 split: `set_position` (layout's) and `set_anim_offset`
  (animation's), summed into one `SetTranslation`; `perceptual_opacity()` so an
  interrupted fade can continue from its live value.
* `wm.rs` — `ActiveTransition`, `transitions`/`laid_out_rects` maps,
  `start_transition`, `complete_transition`, `enforce_transition_caps`,
  `apply_anchored_offset`; `emit_animated_property`'s translate arm rewired to
  the offset; `tick_animations` routes `done` to completion.
* `viewport.rs` — the park sweep defers to a minimizing window; every placement
  records its rect.
* Call sites: `insert_tile_to_model` (open), `dismiss_tile_by_id` (close),
  `minimize_tile` + `action_restore_or_minimize` (minimize),
  `action_restore_last` (restore).

## 9.2 Completion is signalled by opacity, not by "all tweens done"

Every transition animates three tweens (ScaleX, ScaleY, Opacity) that share a
style, so they land on the same frame. Rather than count them down, the WM
treats the **Opacity** tick's `done` as the transition's completion. One
property is the signal, so a terminal side effect — releasing a viewport,
parking a window — runs exactly once instead of three times. The alternative
(refcounting three `done`s) has a failure mode this does not: if a future
transition animates a different number of properties, the count is wrong and
the side effect either never fires or fires early.

## 9.3 Scale drives translation, rather than translation being its own tween

§3.1 proposed running scale and translation as two tweens with the same style.
That is fragile in a way that only shows up under interruption: D1 retargets
per `(window, property)`, so a transition that retargets scale but not
translation — or that is interrupted between the two `start` calls — leaves a
window scaled about the wrong point until both settle.

Instead the translation is **derived**, in `apply_anchored_offset`, from
whatever the scale currently is. There is no translation tween for open, close
or minimize at all. Minimize travel rides the same derivation via
`minimize_progress(scale)`, so a window's shrink and its drift toward the dock
cannot disagree even when a restore retargets the scale mid-flight.

## 9.4 What the device run showed

* **Open completes and leaves no residue.** A newly launched window settles at
  exactly its layout rect (ring bbox `50..1200 x 50..696`, the value B8's
  goldens were captured at), which is the whole point of the §8.1 split: the
  animation offset returns to zero and layout's position is untouched.
* **B8's goldens still pass**, with animations *on* — the strongest available
  statement that transitions leave the resting scene byte-identical.
* **Close leaves no orphan**: `tiles` returns to 0 and no error is logged.

## 9.5 The acceptance item that cannot be run here

§7's on-FEMU list assumes scripted input. There is none: `input keyevent` fails
with `fuchsia.input.injection.InputDeviceRegistry not available` and the
`input-tools` package does not resolve (B8 doc §9.14). So **minimize, restore
and the close *animation* are covered by unit tests only** — the WM-initiated
close path (`Mod+Q`, the close button) and the minimize keys are all chord- or
click-driven.

What that leaves genuinely unverified on a device is the *visual* behaviour of
three of the four transitions, not their logic. Both are unblocked by the same
in-tree `input`-tool fix that gates B8's snap scenarios and H6; whoever lands it
should re-run this task's §7 list. E3's dock also unblocks it from the other
side, since `WindowManager.Minimize` and `Close` are E0 verbs a shell client can
call without any input at all.

Smoothness remains an H0/NUC check regardless (~11 Hz frame signals here).

## 9.6 Client-initiated teardown stays immediate

`dismiss_tile_by_id` — the WM's own close, from `Mod+Q` or the titlebar button —
animates. `DismissClient` (the client asking through its `ViewController`) and
`ClientDied` still tear down at once.

That is deliberate for `ClientDied`: the client is gone, so there is nothing
left to fade, and deferring would hold a dead viewport alive purely to animate
a corpse. `DismissClient` is more arguable — the content is still live and it
would look better — and is a reasonable follow-on, but it needs care that the
epitaph the client already received does not race the deferred release.

---

# 10. Manual QA and three fixes (2026-08-26)

§9.5 recorded that minimize, restore and the close animation could not be
verified here, because no input can be synthesised on this FEMU. They were then
verified **by hand**, with `[animations] duration_scale = 5.0` to slow every
transition enough to watch on an ~11 Hz frame signal. That found three bugs in
the first sitting, none of which any automated check in this repo could have
caught. All three are fixed and re-verified by the operator.

## 10.1 Minimize dived to the back of the stack before shrinking

**Symptom:** pressing `Mod+Down` dropped the window behind every other window
*instantly*, and only then played the shrink.

**Cause:** `layout_tiles` reorders z by removing every window **in
`placements`** from the viewports transform and re-adding them in order. A
minimizing window has left `placements` — that is what minimizing means — so it
was the only child *not* removed and re-added, and everyone else was re-added
after it. Flatland draws children in attachment order, so it became the
bottom-most child the moment minimize was pressed.

This is the exact mirror of §8.3's other case. That section spotted that a
minimizing window must survive the **park sweep** and missed that it must also
survive the **reorder**, because the two live about forty lines apart and only
the first one looks like it is about visibility.

**Fix:** `laid_out_z` remembers each window's slot in the bottom-to-top order
alongside its rect, and the reorder splices park-deferred windows back in at
the slot they last held. The rule generalises: **anything that keeps a window on
screen after the layout has stopped listing it has to answer for its z, not just
its position.**

## 10.2 A one-frame flash of the finished state before restore animated

**Symptom:** `Mod+Shift+M` showed the window at full size in its final position
for a single frame, then started the animation that builds up to exactly that.

**Cause:** ordering. `finish_state_change` lays out **and presents**, and the
restore call site started the transition *after* it. So one frame reached the
screen with the window un-parked, full size, fully opaque — before the entry
values (scale 0.85, opacity 0) had been applied.

**Fix:** start the transition **before** `finish_state_change`. The frame is
still parked at that point, which is harmless: setting scale and opacity on a
parked frame costs two Flatland calls and nothing is visible.

**The generalisable form:** a transition's entry values must be applied before
the first present that reveals the window, and any call that both lays out and
presents is that present. Grep for `finish_state_change` before adding the next
call site.

## 10.3 `Mod+Down` was wired to a restore animation it can never perform

Found while fixing the other two, not reported. `Workspace::restore_or_minimize`
does **nothing** to an already-minimized window (`WindowState::Minimized =>
{}`), so `Mod+Down` never un-minimizes; only `Mod+Shift+M` does. The
`Restoring` transition D2 attached to that verb could therefore only ever fire
on maximized/snapped -> `Normal`, where the window is already on screen at full
size — and it would fade it in from the minimize entry values, from nowhere.

Removed. `workspace.rs::restore_or_minimize_never_unminimizes` now pins the
asymmetry, because it is deliberate (a minimized window has no on-screen
affordance to aim `Mod+Down` at) and worth stating rather than rediscovering.

## 10.4 Restore now travels, mirroring minimize

Also changed while in there: restore rides the same travel term as minimize, so
it grows *from* the anchor rather than in place — the "reverse of minimize" §2
specifies. It needed no new arithmetic and no direction flag, because
`minimize_progress` reads the position off the **live scale**: 1.0 at the
minimized size, 0.0 at full. A test pins that the two transitions are exact
opposites.

## 10.5 What this says about the test strategy

None of §10.1–10.3 was reachable by anything automated in this repo, and the
reasons are worth keeping:

* **B8's goldens pin *settled* scenes.** `screenshot_stable` deliberately waits
  for three identical frames, so it can never see a one-frame flash — it is
  built to discard exactly the artifact §10.2 was.
* **The unit tests cover `render/transitions.rs`**, which is pure and was
  correct. Both real bugs were in the *wiring* — a Flatland child-order side
  effect and a call-ordering mistake — in code that needs a live compositor.
* **A transition is about the frames in between two states**, and every
  mechanical check this project has is about the states.

So: **slow the animation down and watch it.** `duration_scale = 5.0` is the
tool, it costs one config line, and it found three bugs in one sitting. Any
future D-epic task (D3, D4, D5) should budget a hand-driven pass at a raised
`duration_scale` as part of its acceptance, not as an optional extra — and D4's
own catalog entry says "no ring stuck half-faded", which is precisely a
between-frames property.

---

# 11. D4 build design (2026-08-28)

D2 proved the machinery; D4 is the second consumer. The catalog row (§2) and
§8.5's correction still stand — **ring pair + shadow, no dim** — and everything
below is about the one structural question D2 also had to answer: *who owns a
property that two subsystems both write?*

## 11.1 A focus level, not a focus boolean

`reconcile_rings` and `reconcile_shadows` derive their visuals from
`Placement::focused`, a **bool**, on *every* layout pass:

```rust
let (focused_alpha, muted_alpha) = ring::ring_opacity(p.focused);   // (1,0) or (0,1)
shadow::elevation_opacity(p.focused, focused_op, unfocused_op)      // one of two values
```

A crossfade needs the in-between values, and any layout landing mid-fade would
stomp them back to an endpoint — exactly D2 §8.1's hazard, in a different
property. The fix is the same shape: **give the derived value one owner.**

The WM carries `focus_levels: HashMap<TileId, f32>`, a level in `[0, 1]` per
window (0 = muted, 1 = focused). Both reconcilers read the level; the tween
writes it. A layout pass in the middle of a fade now re-applies *the level*,
which is the same thing the animation would have applied, so the two cannot
disagree by construction rather than by an ordering rule.

## 11.2 No call sites — the change is noticed where the truth already flows

D2 added one `start_transition` call per verb. Focus is different: it changes
from at least eight places (`focus_tile_by_id`, `apply_focus_change`,
`walk_focus`, `activate_tile`, minimize and close handing focus to a survivor,
a workspace switch, `WindowManager.Activate`, `ActivateSelf`), and C6c's QA
already showed what happens when a verb reachable several ways gains a step at
only some of its callers — the app's minimize animated everywhere except the one
path that re-implemented it.

So D4 adds **no call sites**. `sync_focus_levels(&placements)` runs inside
`layout_tiles`, just before the reconcilers, and compares each window's live
target (`p.focused`) with the target it last animated toward. A difference
starts a tween. Every focus change already ends in a layout — that is how the
ring moves at all — so this catches all of them, including ones added later, and
it is idempotent for the far more common case where nothing changed.

## 11.3 What the level means for each surface

`render/focus.rs` is the pure half: `visuals(level, cfg) -> FocusVisuals`.

- **Ring:** `(focused_alpha, muted_alpha) = (level, 1 - level)`. C5 §9.3.5 made
  the two bands' alpha planes **byte-identical** precisely so this crossfade
  would be well defined.
  *An honest limitation:* two co-located translucent sets do not composite to a
  true cross-dissolve — at `level = 0.5` the pair covers
  `1 - (1-0.5a)^2` rather than `a`, so mid-fade the ring is slightly *more*
  covered than at either end. A true dissolve needs one texture with a lerped
  colour, which is a re-raster per frame and exactly what C5 exists to avoid.
  The two colours differ only in hue at similar alpha, so the artifact is a
  brief hue blend rather than a visible flash, and it is the trade C5 already
  chose. Recorded rather than hidden.
- **Shadow:** interpolate the two **perceptual** opacities from `[theme]`, then
  convert once (C0 decision 4 — sources are perceptual, the conversion happens
  at the emission point). Interpolating the *linear* values instead would make
  the fade's midpoint visibly darker than half.
- **Titlebar text and glyphs stay a step change.** C2 §11 made focus a pixel
  change for the title strip — the title and the control glyphs are re-rastered
  in a different colour — and crossfading that means re-rastering every frame of
  the fade, which is what B5/C2/C5 all exist to prevent. So the ring and shadow
  fade while the titlebar snaps. On a 120 ms fade this reads as deliberate;
  the alternative (a second, co-located title tile, ~645 KB standing per window)
  was already rejected in C2 §11 for the instant case, and a fade does not make
  it cheaper.

## 11.4 The tween

One new `PropertyKind::Focus` in D1, one track per window. `Style::new(120.0,
Easing::Linear)` per the §2 catalog — linear because a crossfade has no
"arrival" to ease into, and an eased dissolve reads as a stall in the middle.

Interruption is free: D1 retargets from the live value per `(window, property)`,
so a ping-pong between two windows dissolves from wherever each one currently
is. The §7.5 guarantee — *no ring stuck half-faded* — comes from §11.2's
idempotent sync rather than from the tween: the target is re-derived from the
model on every layout, so a level that stopped short is corrected the next time
anything lays out.

**Parked windows do not animate.** A window absent from `placements` (minimized,
another workspace) has its level snapped to its target: fading a ring nobody can
see is work with no viewer, and it would also mean a window arriving on a
workspace switch fades *in* its focus state, which is not what a workspace
switch should look like (that is D5's business).

## 11.5 Files

New: `src/render/focus.rs` (pure: the level→visuals mapping and the style).
Changed: `render/animate.rs` (+`PropertyKind::Focus`), `wm.rs`
(`focus_levels`, `sync_focus_levels`, the `Focus` arm of
`emit_animated_property`), `viewport.rs` (both reconcilers read the level),
`render/mod.rs`, `BUILD.gn`. No FIDL, no config keys — `[animations]
duration_scale` already governs it, which is D6's switch.

## 11.6 Test plan

Pure, over `render/focus.rs` and the tweener:

1. **Endpoints:** `level = 1` gives exactly C5's focused pair and C3's focused
   shadow; `level = 0` gives the muted pair and the unfocused shadow — so D4
   with motion off is byte-identical to today's instant flip (the D6/B8 claim).
2. **Monotonicity:** ring focused alpha rises and muted falls monotonically
   across the level, and they sum to 1 at every point.
3. **Shadow interpolation is perceptual:** the midpoint of the fade equals the
   conversion of the *perceptual* midpoint, not the mean of the two linear
   values — the C0 decision-4 trap, stated as a test.
4. **Sync idempotence:** running the target sync twice with an unchanged model
   starts no second tween (this is what makes a per-layout call safe).
5. **Ping-pong terminal state:** ten alternating focus changes leave exactly one
   window targeting 1.0 and every other targeting 0.0.

---

# 12. D4 build status (2026-08-28) — built and unit-tested; hand pass outstanding

Landed as designed in §11. `fx test camellia_wm_tests`: **395 passed, 0 failed**
(7 new in `render/focus.rs`).

## 12.1 What shipped

- `render/focus.rs` — the pure level→visuals mapping, `target_level`, and the
  style (120 ms, `Easing::Linear`).
- `render/animate.rs` — `PropertyKind::Focus`, one track per window.
- `wm.rs` — `focus_levels` / `focus_targets`, `sync_focus_levels`,
  `apply_focus_level`, `shadow_shows`, and the `Focus` arm handled **before**
  the frame borrow (focus drives the ring and shadow, which hang off the frame
  rather than being it).
- `viewport.rs` — both reconcilers read the level; `sync_focus_levels` runs
  ahead of them in both layout paths, so a focus change and its first animated
  frame land in the same present.

## 12.2 One thing the design did not say

**A window seen for the first time snaps, it does not fade.** `sync_focus_levels`
distinguishes "no previous target" from "a target that changed": the first is a
window being born (or arriving from another workspace), and it already has D2's
open transition. Crossing two animations there would be motion for its own sake,
and there is no honest value to fade *from* — the alternative is fading from the
opposite state, which would make every launch flash the wrong ring colour.

## 12.3 Manual QA on FEMU — what to look at, and why by hand

D2 §10.5 is the standing rule and it applies here in full: **a transition is
about the frames between two states, and every mechanical check in this repo is
about the states.** B8's goldens wait for three identical frames, so they
*cannot* see a crossfade; the unit tests cover the mapping and the tweener,
which were correct in D2 as well — both of that task's real bugs were in the
wiring. And the catalog's own acceptance clause ("no ring stuck half-faded") is
a between-frames property by construction.

So slow it down first:

```bash
ffx target ssh 'sed -i s/^duration_scale.*/duration_scale\ =\ 5.0/ \
  /data/persistent/session-manager:0/children/session:session:0/children/camellia_wm:0/data/camellia.toml'
```

(or restart the session — the packaged default is already 5.0). Then, with two
or three windows open:

1. **The basic crossfade.** Click window A, then window B. A's accent ring
   should *dissolve* into muted while B's does the reverse, both over the same
   ~0.6 s (120 ms x 5). The **shadow** should deepen under B and lighten under A
   at the same time — that is the half most likely to have been missed, since it
   is subtle at 1x.
2. **The titlebar is expected to snap.** Its text and control glyphs recolour
   instantly while the ring fades: that is C2 §11's raster, deliberately not
   animated (§11.3). Confirm it looks acceptable rather than broken — if it
   reads badly at `duration_scale = 5.0`, check again at 1.0 before concluding
   anything.
3. **Ping-pong.** Click rapidly between two windows, then stop. Exactly one ring
   must end fully accent and every other fully muted — **no window left at a
   half-faded colour**. This is the acceptance clause, and the one an
   interruption bug would break.
4. **Focus-walk the same thing from the keyboard** (`Mod+H/J/K/L` in tiling
   mode). This path is where C5's focus-flip defect lived, so it is worth
   exercising separately from clicking.
5. **A layout mid-fade must not snap it.** Start a focus change and, while it is
   fading, do something that forces a layout — open a window, or press `Mod+Up`
   on the focused one. The fade should continue smoothly rather than jumping to
   an endpoint. This is what §11.1's level ownership exists for, and it is
   invisible to every counter.
6. **A newly launched window must not fade its ring in** (§12.2): launch an app
   and watch the ring, which should be at its final colour from the first frame
   of D2's open animation.
7. **Minimize and workspace switch.** Minimize the focused window
   (`Mod+M`): focus moves to a survivor, whose ring should fade in, and the
   minimizing window should not fade its own ring while shrinking. Then
   `Mod+2` / `Mod+1`: windows arriving on a workspace switch must appear at
   their resting colours, not fade.
8. **Motion off is the old behaviour.** Set `duration_scale = 0.0` and confirm
   focus changes flip instantly, exactly as before D4 — this is the D6 claim and
   the reason B8's goldens still pass.

Counters to check afterwards (`ffx inspect show
core/session-manager/session:session/camellia_wm`): `chrome_bytes_written_total`
should move **only** by the two titlebar re-rasters a focus change already cost
before D4 — a crossfade must not add raster. `rings_active` and `shadows_active`
unchanged.

Smoothness is *not* the question here (~11 Hz frame signals); correctness is.
The 60 fps reading is H0 on the NUC.

---

# 13. D4 close-out (2026-08-28) — QA'd on FEMU

Operator hand pass at `duration_scale = 5.0`, per §12.3. **All six checks pass**,
and unlike D2's first sitting this one found no defects — which is worth
recording as evidence for *why*, not as a boast: D4 reused D2's machinery
wholesale, and both of D2's real bugs were in wiring that D4 does not have. It
adds no call sites (§11.2), no new terminal side effect, and no interaction with
the park sweep or the z-order.

## 13.1 Verified

| check | result |
|---|---|
| Ring dissolves accent↔muted on both windows, shadow deepens/lightens with it | ✅ |
| Titlebar snaps while the ring fades (C2 §11's raster, deliberate) | ✅ reads as intended |
| Ping-pong settles with exactly one ring accent, none half-faded | ✅ |
| A layout mid-fade does not snap it (§11.1's level ownership) | ✅ |
| A newly launched window does not fade its ring in (§12.2) | ✅ |
| Keyboard focus walking crossfades like a click does | ✅ *in tiling mode* — see §13.2 |

## 13.2 `Mod+H/J/K/L` walks focus in tiling mode only, and that is A13's

The operator noted that keyboard focus walking exercises D4 **in tiling mode**.
That is the existing, documented behaviour and not a D4 gap: `Workspace::move_focus`
delegates to the tiling tree, so with every window floating there is nothing to
walk — the exact defect **A13** exists to fix (ROADMAP_WM, found by the A11
spike). D4 is indifferent to which verb moves focus, because §11.2 watches the
*model*, not the callers; when A13 lands, directional focus over floating
windows will crossfade with no D4 change at all.

## 13.3 What this task did not need

Worth stating, because the next D-epic task (D3, D5) will want to know:

- **No new machinery.** §1's non-goal held — D4 is a consumer of D1, exactly as
  the catalog promised, and the only D1 change was one enum variant.
- **No new config.** `[animations] duration_scale` already governs it, which is
  D6's switch, and `0.0` restores the pre-D4 instant flip.
- **No raster.** A focus change costs what it cost before D4 — the two titlebar
  re-rasters C2 §11 introduced — plus three `SetOpacity` calls per animated
  frame. `chrome_bytes_written_total` unmoved by the fade itself.

**Remaining in Epic D:** D3 (move/resize smoothing), D5 (workspace transitions),
D6 (the reduced-motion default plus its test). All three should budget a
hand-driven pass at a raised `duration_scale` as part of acceptance — D2 §10.5's
rule, which D4 followed and which is the reason this close-out is short.

---

# 14. D2b — animating maximize and restore (2026-08-28)

New requirement: **maximize animates, and so does restoring to normal size** —
from `Mod+Up`, from a double-click on the header (SSD *and* CSD), and from a
window control. **Dragging a maximized window by its header keeps snapping
instantly**, because there the window is following the pointer and any
animation would fight it.

## 14.1 Goals & Non-Goals

**Goals**

- A window growing to fill the work area, or shrinking back to its normal rect,
  moves there over ~200 ms instead of jumping.
- Every path that changes a window's managed geometry animates, without each
  one having to remember to ask.
- The drag-to-restore gesture (A6/C6a) stays instant.

**Non-Goals**

- No per-frame client resize. The client is told its new size **once**, exactly
  as it is today; the motion is transform-only on the C5a frame.
- No new animation machinery. This is D1 tweens and D2's transition
  bookkeeping, with one new kind.
- Not tiling reflow (a window opening and pushing its neighbours around). That
  is a different animation with different anchoring, and it belongs with D5.

## 14.2 The seam: `finish_state_change`, which already runs before the layout

Every managed geometry change ends the same way — mutate the model, then call
`finish_state_change`, which lays out and presents. That function runs **before**
`layout_tiles`, which means `laid_out_rects[id]` still holds the window's
*previous* on-screen rect at the moment it is entered. So it can capture the
before-rect, lay out, read the after-rect, and start a transition between the
two — with **no call sites**, exactly as D4 does for focus.

That covers all four routes the requirement names, none of which have anything
in common except this function:

| Route | Path |
|---|---|
| `Mod+Up` | `action_maximize` |
| A WM titlebar control (SSD) | `maximize_tile` |
| Double-click a title bar or CSD drag band | `maximize_tile` (A6 amendment) |
| A libcosmic app's own maximize button | `handle_request_state` → `StateAction::Maximize` |
| `Mod+Down` restoring a managed window | `action_restore_or_minimize` |

**And the drag exception is free.** `restore_under_cursor_for_drag` — the A6
gesture C6a made one function — calls `layout_tiles` directly and never touches
`finish_state_change`. So "dragging the header snaps" needs no special case; it
is the *absence* of one. That is worth stating because it only became true when
C6a collapsed three copies of that gesture into one function: before it, this
requirement would have needed a flag threaded through three call sites.

## 14.3 Direction: commit the state first, then animate *backwards* into it

There are two ways to animate a rect change, and they differ in where the
stretched frame appears.

**Rejected:** hold the window at its old layout, grow it into place, and commit
the real size at the end. The client is then told its new size at the *moment
the animation finishes*, so the last frame of the motion is stretched content
and the crisp repaint lands after it — the eye catches exactly that.

**Chosen:** apply the state change immediately (so the client is resized once,
now, and starts repainting at its final size), then set **entry values** that
put the window back where it visually came from and tween them to identity.
This is precisely D2's `Restoring` pattern, and it means the animation *ends* on
a crisp, correctly-sized frame; any stretching is at the start, where the eye is
still following the gesture.

Entry values, for a window moving from rect `b` (before) to `a` (after):

```
entry scale  = (b.w / a.w,  b.h / a.h)
entry offset = (b.x - a.x,  b.y - a.y)
```

both tweening to identity — `(1, 1)` and `(0, 0)`.

## 14.4 Translation is derived from the scale, again

D2 §9.3 removed translation tweens because a transition that retargets scale
but not translation leaves a window scaled about the wrong point. The same
applies here, so the origin travel is **derived** from how far the scale has
come, exactly as `minimize_progress` derives minimize travel:

```
progress = (s - s_entry) / (1 - s_entry)      # 0 at entry, 1 at rest
offset   = (1 - progress) * (b.origin - a.origin)
```

with one wrinkle this shape has and minimize does not: **a state change can
leave one axis unchanged.** A left-half snap becoming a maximize keeps the
height; `s_entry` on that axis is 1 and the formula divides by zero. So progress
is read from whichever axis actually moved, and if neither did there is nothing
to animate.

## 14.5 What must not stack

`minimize_tile` and `action_restore_last` already start a D2 transition and
*then* call `finish_state_change`. Without a guard they would get a second,
geometry transition on top — two tweens fighting over the same frame's scale.
So a geometry transition is skipped when the tile already has an active
transition. D2's `ActiveTransition` map is the existing record of that; no new
state is needed to ask the question.

## 14.6 Which states this covers

Anything that flows through `finish_state_change` and changes the rect:
maximize, restore-to-normal, **snap** (`Mod+Left`/`Right`, and the drag-to-edge
commit) and **fullscreen**. Snap and fullscreen are beyond the letter of the
requirement, and they are included deliberately: excluding them would need a
rule saying they are a different kind of geometry change, and they are not — a
user who has just watched maximize animate will read an instant snap as a bug.
Called out here so it can be vetoed on sight during QA.

The drag-to-edge snap *preview* (A6's translucent overlay) is unaffected; it is
the commit on release that animates, which is the same "arrives at its new size"
motion as any other snap.

## 14.7 Cost

Per state change: one extra Flatland `SetScale` and `SetTranslation` per frame
of the animation, on a transform that already exists (C5a's frame), plus D1's
tween tick. **No extra raster** — the titlebar re-rasters once at the new width,
exactly as it does today, because layout still runs exactly once. The client is
resized once, as today. Nothing about B4's idle-to-zero property changes: the
tweens retire and the WM goes quiet.

## 14.8 Test plan

Pure (`render/transitions.rs`):

1. `geometry_entry` returns the documented scale and offset for a
   before/after pair, and identity when the rects match.
2. Progress derivation: for a pair that changes only width, progress is read
   from X and the Y axis contributes nothing; for a pair that changes neither,
   the transition is declined rather than dividing by zero.
3. The offset reaches `(0, 0)` exactly when the scale reaches `(1, 1)`, at every
   interpolation point in between — the "scale drives translation" invariant,
   stated for this kind the way `minimize_travel` states it for minimize.
4. Reduced motion (D6): the geometry transition lands on its endpoint in a
   single tick with `done`, like every other kind.

Wiring (unit-testable parts only; the rest is the FEMU pass):

5. A tile that already has an active transition does not gain a second one
   (§14.5).

## 14.9 Build (2026-08-28) — built and unit-tested; hand pass outstanding

`fx test camellia_wm_tests`: **405 passed**. Six new tests in
`render/transitions.rs`.

**What shipped:** `TransitionKind::Rescaling`, `geometry_entry`,
`GeometryEntry::{progress, offset_at}` and `geometry_steps` (pure);
`ActiveTransition.geometry`; `wm.rs::start_geometry_transition`, called from
`finish_state_change`; a `Rescaling` arm in `complete_transition` and in
`apply_anchored_offset`.

**One design change the build forced, and D2 predicted it.** D2 §9.2 keyed a
transition's completion on its **opacity** tick, and noted the failure mode:
*"if a future transition animates a different number of properties, the count is
wrong"*. D2b is that transition — it animates scale only, because a window
changing size neither appears nor vanishes and fading it would read as a
flicker. Keyed on opacity it would never have completed normally; it would have
run until the 2x hard cap force-completed it, blocking the next geometry change
meanwhile. So the signal became **`TransitionKind::signal_property()`**, a
property of the kind rather than a constant, and a test now asserts that every
kind signals on a property it actually animates.

## 14.10 Manual QA on FEMU

The packaged `duration_scale` is **5.0**, so every transition below runs about
a second — long enough to watch on an ~11 Hz frame signal. The emulator and
`fx serve` are running and the session is up with a CSD app
(`cosmic_gallery_app`) and an SSD one (`hello_world_app`).

**The four routes the requirement names.** Each should *grow into place* rather
than jump, and each should shrink back the same way:

1. **`Mod+Up`** on the SSD window, then `Mod+Up` again to restore.
2. **Double-click the SSD title bar**, then double-click again.
3. **Double-click the CSD drag band** — the top ~10 px of the gallery window,
   above its own headerbar — then again.
4. **The CSD app's own maximize button**, then again. This one travels
   `RequestState` and is the path most likely to differ.
5. **The WM's own maximize control** on the SSD titlebar.

**The exception, which is the requirement's other half:**

6. Maximize a window, then **drag it by its header**. It must **snap** to its
   normal size under the cursor *immediately* and follow the pointer with no
   animation. If it animates here, the window will lag behind the pointer for
   the length of the tween — the failure is unmistakable.

**Must not have changed:**

7. **`Mod+M`** minimizes with D2's shrink-toward-the-anchor, with no second
   scale fighting it — watch for a stutter or a double-take at the start.
8. **`Mod+Shift+M`** restores from minimized exactly as before.
9. **Open and close** a window: unchanged.

**Deliberately included beyond the letter of the requirement** — veto on sight
if either reads wrong and I will restrict the kind to maximize/restore:

10. **`Mod+Left` / `Mod+Right`** snap, and the drag-to-edge snap commit.
11. **`Mod+F`** fullscreen.

**Robustness:**

12. **Hammer `Mod+Up`** a dozen times quickly. The window must end at the right
    geometry with no residual scale or offset — a window left slightly too big,
    or offset by a few pixels, is the signature of a transition that did not
    complete.
13. **Force a layout mid-animation**: start a maximize and, while it is
    growing, open another window or change focus. The animation should continue
    rather than snapping.

**Counters** (`ffx inspect show core/session-manager/session:session/camellia_wm`):
`chrome_bytes_written_total` should rise by **one titlebar raster per state
change**, not per animated frame — layout still runs exactly once. If it climbs
steadily during a maximize, the transition is re-laying-out and that is a bug.

**The log** says `D2b: <id> rescaling from Rect { .. } to Rect { .. }` on every
animated state change, and says nothing on the drag path — which is the quickest
way to tell routes 1-5 from route 6.

## 14.11 Close-out (2026-08-28) — QA'd on FEMU

Operator hand pass at `duration_scale = 5.0`. **All routes pass**, including the
exception, and one bug was found and fixed.

| check | result |
|---|---|
| `Mod+Up` maximizes and restores, animated | ✅ |
| Double-click an SSD title bar | ✅ |
| Double-click a CSD title bar *and* the CSD drag band | ✅ |
| A libcosmic app's own maximize button (via `RequestState`) | ✅ |
| The WM's own maximize control | ✅ |
| **Dragging a maximized window by its header snaps instantly** | ✅ the exception holds |
| Minimize, restore and close unchanged | ✅ no stacking |
| `Mod+F` fullscreen | ✅ |
| `Mod+Left` / `Mod+Right` snap | ✅ *after §14.12* |
| Hammering `Mod+Up` leaves no residual scale or offset | ✅ |

## 14.12 The bug: a pure move is not a small resize

**Symptom, as reported:** snapping animated, but toggling `Mod+Left` and
`Mod+Right` back and forth did not — *"not all the time"*.

Left-half and right-half are rects of **identical size**. That is a pure move,
and it broke in two independent ways, either of which alone would have been
enough:

1. **The offset is derived from the scale** (D2 §9.3's rule, inherited here).
   With both axes at 1.0 there is nothing to read, so `progress` reported
   "arrived" on the first frame and the window teleported.
2. **A `1.0 -> 1.0` scale tween is a no-op inside lilt** — the same
   `value != new_value` guard in `transition_internal` that D6's `finish_all`
   had hit an hour earlier. So nothing ever reported `done`, the transition
   stayed in the map until the 2x hard cap released it, and **the next snap was
   blocked by the guard against stacking**. That is precisely what "not all the
   time" meant: the first snap (normal -> half) resized and animated; the
   toggles did not, and one after could be swallowed too.

**Fix:** `geometry_steps` picks its shape from the geometry — a resize animates
scale with the offset derived, a pure move animates translation directly. The
completion signal moved from `TransitionKind::signal_property()` onto the
transition itself, because D2b's answer now depends on the *geometry* rather
than the kind, and it is read from the steps actually started so the two cannot
disagree.

**Two things worth keeping from this.** First, **lilt's no-op-on-equal-target
guard has now caused two bugs in one day**, in unrelated code, both of them
silent: an API that does nothing when you are already heading somewhere cannot
be used to change *how* you get there, and cannot be relied on to signal
anything. Second, the boundary between the two shapes is now pinned by its own
test — *changing one dimension only is still a resize* — because that is where
the two paths would quietly drift into each other.

## 14.13 What D2b did not need

- **No new machinery**: D1's tweens, D2's transition bookkeeping, one new kind.
- **No call sites**: `finish_state_change` sees every managed geometry change,
  and the drag path is excluded because it does not go through there.
- **No extra raster**: layout still runs exactly once per state change, so the
  titlebar re-rasters once, as it did before.
- **No config**: `[animations] duration_scale` governs it, D6's switch.

---

# 15. D2c — animating the tiling-mode toggle (2026-08-28)

New requirement: **`Mod+Space` animates.** Toggling global tiling mode moves
every window on the workspace from its floating rect into its tiled cell, or
back again, and until now all of them teleported at once.

## 15.1 Goals & Non-Goals

**Goals**

- Every window that moves or resizes as a result of `Mod+Space` travels there,
  over the same ~200 ms D2b uses, so entering and leaving tiling reads as one
  rearrangement rather than a cut.
- Reuse D2b entirely. This is the same transition kind, applied to N windows
  instead of one.

**Non-Goals**

- **Not "animate every layout change".** That is the tempting generalisation
  and it is wrong: `layout_tiles` runs during drags, on every window open, on
  workspace switches and on config reloads, and animating those would fight
  D3's grab smoothing, duplicate D2's open transition and pre-empt D5. The
  trigger stays explicit — this one gesture.
- No stagger in v1 (§15.4).
- No animation for windows entering or leaving the visible set; toggling tiling
  does neither.

## 15.2 The mechanism, which is D2b's with a loop around it

`toggle_tiling_mode` calls `layout_tiles` directly rather than
`finish_state_change`, so D2b never sees it. The change is three lines in that
function, in the same shape D2b established:

```
snapshot every window's laid-out rect        (before)
... existing model mutation ...
layout_tiles()                               (after, written into laid_out_rects)
start a Rescaling for each window whose rect changed
```

`start_geometry_transition` is unchanged and already does the per-window work:
it computes the entry, skips a negligible change, skips a minimized window,
refuses to stack on an existing transition, and picks the scale or pure-move
shape (§14.12). Applied N times it is the whole feature.

**The selection rule is pure and gets its own function.** `layout_changes`
takes the before and after maps and returns the windows to animate with their
entries — so "which windows move, and by how much" is unit-testable, rather
than being a loop whose behaviour can only be checked by eye on a device.

## 15.3 The one visual artifact, recorded rather than hidden

A floating window's viewport is inset by `floating_inset` (4 px for SSD, 0 for
CSD since C6); a tiled one is not. That inset is a **local offset inside the
frame**, applied by the layout instantly, while the frame itself animates. So a
window's body shifts by 4 px within its frame at the moment the toggle starts,
and the ring and titlebar geometry follow the frame.

It is 4 px on a ~200 ms move of hundreds of pixels, and fixing it properly
would mean animating the viewport's local offset as a fifth property. Recorded
here so it is a known quantity; if it reads badly on device the fix is a
translation tween on the viewport transform, not a redesign.

## 15.4 Stagger: available, deliberately unused

`Style.delay_ms` exists (D1) and D6 already scales it, so staggering the
windows — each starting a few tens of milliseconds after the last — is a
one-line change. It is left out of v1 because a stagger reads as *sequence*
("these things happened one after another") where a tiling toggle is one event
("the layout rearranged"), and because it multiplies the QA surface at the exact
moment the underlying mechanism is new. D5's workspace switch is where a
stagger genuinely belongs, and this is the second consumer that will want the
same helper if so.

## 15.5 Test plan

Pure (`render/transitions.rs`):

1. `layout_changes` returns an entry for each window whose rect changed, and
   **nothing** for a window whose rect is identical — so a toggle that leaves a
   window where it was does not animate it.
2. A window present only in `after` (opened during the toggle) or only in
   `before` (closed) yields no entry: there is nothing to travel between.
3. The entries it returns are exactly `geometry_entry`'s, so the single-window
   and multi-window paths cannot diverge.
4. Sub-threshold moves are excluded, inheriting `geometry_entry`'s rule.

The rest — that N transitions actually run, and that they look right — is the
FEMU pass, for the reason D2 §10.5 gives: a transition is about the frames
between two states and every mechanical check here is about the states.

## 15.6 Build (2026-08-28) — built and unit-tested; hand pass outstanding

`fx test camellia_wm_tests`: **413 passed**. Four new tests over
`layout_changes`.

**What shipped:** `render/transitions.rs::layout_changes` (pure — the
multi-window selection rule), and `wm.rs::animate_layout_change`, called from
`toggle_tiling_mode` between the layout and the present. Nothing else changed:
the per-window work is D2b's `start_geometry_transition`, unmodified.

## 15.7 Manual QA on FEMU

The emulator, `fx serve` and the session are running with **three** windows on
the new build — `cosmic_gallery_app` (CSD), `hello_world_app` (SSD, iced) and
`cosmic_hello_app` (CSD) — all floating. `duration_scale` is 5.0, so each move
takes about a second.

**The feature:**

1. **`Mod+Space`** — every window should *travel* into its tiled cell:
   simultaneously, each along its own path, arriving together. Then
   **`Mod+Space`** again — each returns to exactly the floating rect it had
   before, which is `pre_tile_states` doing its existing job.
2. Move a window first, then toggle twice. It must come back to where **you**
   put it, not to where it was when the session started.

**The artifact to judge** (§15.3, known and recorded):

3. A floating SSD window's viewport is inset 4 px inside its frame and a tiled
   one is not, and that inset is applied instantly while the frame animates. Look
   for a small hitch in the window's *contents* at the instant the toggle starts
   — 4 px on a move of hundreds. If it reads badly, say so: the fix is a
   translation tween on the viewport transform, not a redesign.

**Must not have changed:**

4. `Mod+Up`, double-click maximize, `Mod+Left`/`Right` snap: all still animate
   (D2b).
5. `Mod+M` minimize and `Mod+Shift+M` restore: still D2's own transitions, no
   stacking, no stutter.
6. **Dragging a window while tiled** still swaps/does nothing as before —
   `Mod+Space` is the only new trigger; ordinary layouts must not animate. The
   check for this is that **opening a window does not make the others slide**:
   launch a fourth app in tiling mode and the existing windows should re-tile
   *instantly*, because animating that is D5's business, not this task's.

**Robustness:**

7. **Toggle rapidly** — `Mod+Space` several times in quick succession. Windows
   must end at the correct geometry for the final state, with no residual scale
   or offset, and no window left mid-flight.
8. **Toggle during another animation**: maximize a window and press `Mod+Space`
   while it is still growing. The guard against stacking means that window
   keeps its maximize animation and does not also get a tiling one; the others
   animate normally. Nothing should end up in the wrong place.

**Counters:** `chrome_bytes_written_total` should rise by one titlebar raster
**per window**, once — layout still runs exactly once per toggle. If it climbs
throughout the animation, something is re-laying-out per frame.

**The log** prints `D2c: animating N window(s) through a layout change`
followed by one `D2b: <id> rescaling …` per window, each naming its signal
(`ScaleX` for a resize, `TranslateX` for a pure move). If a window does not
move, its absence from that list says so immediately.

---

# 16. D2d — shrink with the old frame, not the new one (2026-08-28)

Operator observation, after D2b/D2c landed: *"for maximize-to-restore, why not
use the existing application frame as it is maximised and scale that to the
restored position, then redraw? It will look smoother."*

It is right, and the reason it is right also says exactly **where** to apply it.

## 16.1 Why the two directions are not symmetric

D2b commits the state change first, so the client is resized once and repaints
at its final size while the frame animates from the entry values. What is on
screen during the animation is therefore *the new buffer, scaled*:

| Direction | Entry scale | What the client's buffer does |
|---|---|---|
| **Maximize** (small → big) | `before/after` < 1 | The new **big** buffer is **downscaled** to the old small footprint, then grows to native. |
| **Restore** (big → small) | `before/after` > 1 | The new **small** buffer is **upscaled** — 2.4x for 1920 → 800 — for the whole animation, sharpening only at the end. |

**Upscaling looks bad and downscaling looks fine.** That asymmetry is the whole
finding: maximize is already showing a downscaled image and needs nothing, while
restore spends its entire animation magnifying a small buffer. On FEMU the
client repaints in a frame or two, so nearly the whole 200 ms is the blurry
version; on hardware at 60 Hz it is ~10 of 12 frames.

So D2d changes the **shrinking** direction only, and leaves growing alone. A
change that treated both the same would make maximize worse to make restore
better.

## 16.2 The mechanism already exists — it is A1's resize proxy

The obvious reading of the suggestion ("hold the whole old layout, scale it,
commit at the end") would mean deferring the layout itself, which is a change to
`layout_tiles` — the most load-bearing function in the WM — plus holding the
chrome, the ring and the shadow at the old geometry too. That is a real
redesign.

It is not necessary. **The window manager already knows how to show a client's
old buffer at a new size**: A1's interactive-resize proxy pins a resizing
window's viewport `logical_size` to its *start* rect and applies a compensating
`SetScale` on the viewport transform, so the client is never told a new size
mid-drag and its last frame is stretched (D3's re-scope, 2026-08-28, records
that this is where that machinery lives). D2d is the same trick with a different
trigger:

```
while a *shrinking* Rescaling transition is live:
    viewport logical_size := the before size      (client keeps its big buffer)
    viewport transform scale := after / before    (constant, not animated)
```

The body is then displayed at `after.size x frame_scale(t)` — **exactly what the
chrome, ring and shadow are already doing**, because the frame scale applies to
all of them. Nothing about the animation changes; only which pixels fill the
body. At `t = 0` the client's buffer is at its native size (crisp), and it is
downscaled from there.

On completion the pin is dropped: `logical_size` becomes the real one, the
client resizes and repaints once — the same single resize it gets today, just a
few hundred milliseconds later.

## 16.3 What this costs

- **One extra layout pass** at completion, to drop the pin. The chrome
  re-rasters once more than before (the titlebar was already rastered at the
  final width when the state changed). Bounded and small.
- **The client keeps its larger buffer alive** for the duration — one window's
  worth of already-allocated memory, for ~200 ms. Same class of bounded
  retention D2 §5 accepted for the close animation.
- **A client that repaints during the animation** paints into its old, larger
  surface, which is correct and costs it nothing extra.

## 16.4 Non-goals

- The growing direction stays exactly as it is (§16.1).
- No change to `layout_tiles`, the chrome, the ring or the shadow.
- Not the interactive-resize path: that already has this behaviour, from A1.

## 16.5 Test plan

Pure:

1. `shrinks()` on a `GeometryEntry` is true exactly when the window is getting
   smaller in either dimension, and false for a pure move and for growth — the
   trigger, stated as a predicate rather than as an inline comparison.
2. The pin size is the *before* rect and the compensating scale is
   `after/before`, so the composed display size equals what the un-pinned path
   would have produced. That composition is the correctness property: D2d must
   change **which pixels**, never **what geometry**.

The rest is the FEMU pass: the animation should look sharp throughout the
shrink rather than blurring and resolving.

## 15.8 D2c close-out (2026-08-28) — QA'd on FEMU

`Mod+Space` animates: every window travels into its tiled cell and back to the
floating rect it had before. Verified with three windows (two CSD, one SSD).

**One bug, and it is the same shape as D2 §10.2.** The first pass showed a
**flash of the finished layout** before the windows started moving.
`animate_property` calls `queue_present`, and `queue_present` **presents
synchronously** when the scheduler grants a credit — so starting the first
window's tween put a frame on screen while the *other* windows were still at
their new layout positions. With one window there is nothing left at the
destination to flash, which is why D2b never showed it; the bug only exists
above N = 1.

Fixed by splitting `start_geometry_transition` into `prepare_` (compute the
entry, apply the entry values, record the transition — starting nothing) and
`start_prepared_steps`, and running prepare for **every** window before starting
any. The generalised rule: *a transition's entry values must be applied before
the first present that reveals the new state* — and with N windows, "before the
first present" means before **any** of them starts.

---

# 16.6 D2d close-out (2026-08-28) — QA'd on FEMU

Restoring from maximized is now sharp for the whole shrink, on CSD and SSD
windows alike, and `Mod+Space` (which shrinks most windows on the way into
tiling) gets it too. Growing is unchanged, as designed.

**The bug worth recording: the pin was registered one step too late.** The first
implementation prepared the transition *after* `layout_tiles`, so the order was:

1. `layout_tiles` — hands the client its new small size, and it repaints small;
2. the transition is recorded, and with it the pin.

By then the pass that would have honoured the pin had already run, and **a
client that has repainted small cannot be un-repainted**. The pin would have
taken effect on the next layout, which during a 200 ms animation may never come.
The symptom was exactly the artifact D2d exists to remove.

The fix needs the destination rect *before* laying out, so `predicted_rects()`
asks the model for the arrangement first — pure layout arithmetic with no
Flatland in it — and the entry values and the pin are both in place when
`layout_tiles` runs. Both call sites were reordered the same way:
`finish_state_change` and `toggle_tiling_mode`.

**This is the third ordering bug around the layout pass in one feature** — D2's
one-frame flash (§10.2), D2c's multi-window flash (§15.8), and this. The
invariant they share is worth stating once:

> Anything a transition needs the **layout** to know must be registered before
> `layout_tiles` runs; anything it needs the **screen** not to show must be
> applied before the present. The two are different deadlines, and
> `queue_present` presents synchronously, so they are closer together than they
> look.

## 16.7 What D2d did not need

- No change to `layout_tiles`, the chrome, the ring or the shadow.
- No held layout: the viewport pin alone is enough, because the body then
  displays at `after x frame_scale`, which is what the chrome was doing anyway.
- No new mechanism: this is A1's interactive-resize proxy with a different
  trigger, which is also why the property that keeps it honest — *pinning
  changes which pixels, never what geometry* — could be stated as a test.

---

# 17. The tiling toggle scrambled the stacking order (2026-08-31)

**Symptom:** `Mod+Space` sometimes reordered the windows on the animation's
**first frame** — a previously occluded window jumping to the front — and only
then did they travel to their new rects.

**Cause, and it is entirely in the model.** `Workspace::toggle_float` moves a
window between the tiling tree and the floating stack, and re-floating goes
through `FloatingStack::insert`, which **always assigns a fresh top z**: it has
no way to know the window used to live in that stack. `toggle_tiling_mode`
re-floats every window in `model.window_ids()` order, so each one lands on top
of the last and the resulting stack is `window_ids()` order — arbitrary, and
unrelated to what the user had arranged. `layout_tiles` then applies it
immediately, because leaving tiling mode makes every placement `Floating` and so
turns the z-order reorder back on.

It was invisible in the other direction and that is not luck: **entering** tiling
mode leaves every placement `Tiled` and in the `App` band, so `needs_reorder` is
false and the child order is simply left alone — which is exactly the behaviour
wanted. The bug only had somewhere to show itself on the way out, where the
windows overlap again.

**Fix:** capture the floating stack order when the toggle turns tiling **on**
(`pre_tile_z`, the companion to `pre_tile_states`, which already does this for
each window's rect) and re-impose it on the way out with
`Workspace::restore_floating_order`, which raises the saved ids bottom-to-top.
A window opened *during* tiling mode is not in the saved order and is raised
after them: it has no place in the old stack to be returned to, and it is the
newer window.

**Worth keeping:** `pre_tile_states` was already the admission that the toggle
destroys per-window state that has to be put back. Stacking order is state of
exactly the same kind, and it was the one piece nobody had listed — because it
lives in the stack rather than on the window. **When a mode switch saves and
restores per-object state, ask what state belongs to the *container*.**

## 17.1 That was only half of it: the entry direction reorders too

The fix above was written after reasoning that **entering** tiling mode cannot
reorder anything, because every placement is then `Tiled` in the `App` band and
`layout_tiles`'s `needs_reorder` is false. The operator's next pass said
otherwise, and the reasoning had a missing term: `needs_reorder` is **also** true
whenever `self.shell_surfaces` is non-empty — and the packaged `camellia.toml`
has shipped E1's stub `[[shell_surface]]` since 2026-08-29. On any device whose
`/data/camellia.toml` came from the package, the reorder runs on **every** layout
in **both** modes, and entering tiling mode adopts the BSP tree's leaf order.

**That makes it structural, not incidental**: E2 replaces that stub with the real
panel, so from then on every desktop has a shell surface and the reorder is
unconditional. A fix that relies on `needs_reorder` being false would have been
dead the day the panel landed.

**The general fix, which subsumes both directions: a transition must not change
a window's z.** `layout::stacking::apply_z_pin` holds the previous
bottom-to-top order over the layout's own for the duration of the toggle
animation; `wm.rs` captures `laid_out_z` before the model changes and arms the
pin *before* `layout_tiles` (D2c/D2d's ordering rule), and
`complete_transition` releases it once **no** transition is left — the toggle
animates every window at once, so the order has to hold until the last one
arrives. Releasing it schedules one more layout, and by then the destination is
either non-overlapping (tiling) or the order §17 restored (floating), so nothing
visibly moves.

Windows the pin does not name sort after the pinned ones: they were opened since
the pin was taken and had no place in the old scene to be held at. An empty pin
is a no-op, which is what makes the call safe to make unconditionally.

**The lesson is about the diagnosis, not the fix.** "This code path cannot run"
was true of the *default* build and false of the *shipped* config, and the
difference was one `[[shell_surface]]` block added by an unrelated task. A
predicate over global configuration is not a predicate you can evaluate by
reading the function it appears in.

## 17.2 Leaving tiling mode hands back the focused window, on top

By request, and it needed two things the toggle had never done.

**`toggle_float` sets `focused` to whatever it last touched**, so the toggle's
own iteration order decided focus — and therefore, on the way out, which window
ended up on top of the restored floating stack. The focus is now captured before
the loop and put back after it, in both directions. `Workspace::focus` raises as
well as focuses, which is exactly the pair wanted: leaving tiling mode hands you
the window you were working in, unoccluded.

**And the pin is now armed on entry only.** The asymmetry is the point: the pin
exists to stop a z change being *seen*, and z is only visible where windows
overlap. Entering tiling mode the scene starts overlapping (floating) and ends
not (tiled), so the order to hold is the one being left. Leaving, it starts not
overlapping and ends overlapping — so the destination order should apply from
the first frame. Pinning there would have held the tiling-era order through the
travel and snapped to the real one at the end, which is the same artifact this
mechanism exists to remove, moved to the other end of the animation.

Stated as the rule: **hold the order the scene is leaving when the destination
cannot show it; adopt the destination's when the origin cannot.**
