# D3b — Chrome draws true through a geometry transition

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D3b**. A follow-on to
[D3a](d3a_sliced_title_bar.md), asking for the same fidelity during an
*animation* that D3a gave a *drag*.
Depends: D3a (a header's width is free to change), C5 (the ring is nine-sliced),
C3 (so is the shadow), A1/D2d (the viewport already carries its own scale),
D2b (the transition this changes).

## 0. The observation

D3a made a **resize drag** correct: the header keeps its true 47 px height and
its true corner radius at every width, because the header is sliced and only a
column of flat background is stretched.

A **maximize** does not. D2b animates the window by scaling its C5a frame, and
the frame is the parent of everything — so for the length of the animation the
header, the accent ring and the shadow are all scaled along with the client's
pixels. Maximizing a 400x300 window draws its 47 px header at

```
47 x (300/1080) = 13 px
```

on the first frame, growing back to 47. The corner radius, the control glyphs,
the title text and the ring's 4 px band are squashed by the same factor.

The request: **draw the chrome at its correct size throughout, and scale only
the window's content.**

## 1. Goals & Non-Goals

**Goals**

- Through a geometry transition — maximize, restore, snap, fullscreen, the
  tiling toggle, a swap — the **header keeps its true height, its true corner
  radius and its true control glyphs**, and its *width* animates.
- The **accent ring** keeps its true band width, and the **shadow** its true
  margin.
- The **client's content** still scales, exactly as today. It has one buffer at
  one size; stretching it is the whole reason the animation is cheap, and D2d's
  choice of *which* buffer to stretch is unchanged.
- No extra raster. The header's width is free to change (D3a) and the ring and
  shadow are nine-sliced, so all three re-fit with property calls only.

**Non-Goals**

- **Not the other transitions.** Open, close, minimize and restore-from-minimize
  scale the *whole* window on purpose — a window shrinking toward the dock is one
  object leaving, and holding its header at 47 px while its body shrank to a
  thumbnail would look like a bug. §2.4 states the rule this draws.
- **Not per-frame client resize.** The client is told its size once, as today.
- No new animation machinery, no new config, no FIDL.

## 2. Architecture

### 2.1 The scale moves off the frame and onto the body

Today `Rescaling` drives `frame.set_scale`, and the frame parents the shadow,
the body viewport, the title tile and the ring, so one call scales all four.
That is exactly why the chrome is wrong.

The body viewport **already has a scale of its own** — A1's interactive-resize
proxy and D2d's shrink pin both drive `set_scale` on `viewport_transform_id`.
So the fix is not to invent a compensating scale for each chrome surface; it is
to put the animation's scale where only the content will feel it:

| | before D3b | after D3b |
|---|---|---|
| frame scale | animated | **always 1** |
| frame anim offset | derived from scale | the interpolated origin |
| body viewport | pinned + compensating scale | pinned + **interpolated** scale |
| header / ring / shadow | scaled by the frame | **re-fitted to the interpolated rect** |

### 2.2 The interpolated rect

The tween stays exactly as it is — `ScaleX`/`ScaleY` from
`entry.scale = (before.w/after.w, before.h/after.h)` to `(1, 1)`, or D2b's pure
translation for an equal-size move. Nothing about `geometry_entry`,
`geometry_steps`, `signal_step` or `progress` changes. What changes is the
*interpretation*: instead of handing the value to `SetScale`, the emission point
turns it into the rect the window should occupy this frame.

```
size   = (after.w * sx, after.h * sy)
origin = after.origin + entry.offset_at((sx, sy))
```

At the entry scale that is exactly `before`, and at `(1, 1)` exactly `after` —
which is the same rect the frame scale *appeared* to produce, so the motion is
unchanged and only its fidelity improves. `render/transitions.rs::interpolated_rect`
is the one implementation, pure and tested against both endpoints.

### 2.3 The body's scale, generalised from D2d

D2d already answers "which buffer do we stretch": a **shrinking** window keeps
its old, larger buffer (pinned to `before`) because upscaling a small one looks
bad, while a growing one uses its new, larger buffer downscaled. D3b keeps that
choice and only changes what the compensating scale is measured against:

```
viewport scale = interpolated viewport size / pinned viewport size
```

- **Growing** (`pinned = after`): at entry this is `before/after` — the new big
  buffer downscaled, as today — and reaches 1 at rest.
- **Shrinking** (`pinned = before`): at entry this is 1 — the old big buffer at
  native size, which is D2d's whole point — and reaches `after/before` at rest.

Both endpoints match what the composed frame-scale produced before, which is the
check that says the content's behaviour is genuinely unchanged.

### 2.4 Which transitions this applies to, and the rule behind it

**`Rescaling` only.** The other kinds keep scaling the whole window, and the
distinction is not arbitrary:

> A transition that changes a window's **size** keeps its chrome true.
> A transition that changes a window's **presence** scales it as one object.

Open, close and minimize are the second kind: the window is arriving or leaving,
and it is a single thing while it does. A minimizing window flying toward the
dock with a full-size 47 px header stuck to a thumbnail body would read as
broken. Maximize is the first kind: the window is *staying*, at a different
size, and a window that stays should look like itself the whole way.

### 2.5 What re-fits each frame, and what it costs

Per animated frame, per window:

- **header** — `ChromeTile::set_geometry(w, metrics, radius)`. D3a made this
  two or three no-op-guarded Flatland calls and **zero bytes**; it is the reason
  this task is cheap rather than a redesign. A title that fits is repositioned,
  never re-shaped (D3a §12.2).
- **ring** — `WindowRing::set_rect(rect, style, rounding)`: sixteen
  no-op-guarded property calls over the shared texture, no raster.
- **shadow** — `WindowShadow::set_rect(rect, geom, offset_y)`: the same shape.
- **body** — one `SetViewportProperties` and one `SetScale`.
- **frame** — one `SetTranslation`; the `SetScale` it used to make is gone.

So a Rescaling frame goes from ~2 Flatland calls to ~25, all of them property
writes on objects that already exist, and none of them a raster or an
allocation. Against a 200 ms animation that is a few hundred extra calls, all
coalesced under B4's single present.

**The counter that proves it:** `header_cap_rasters_total` and
`header_title_rasters_total` must not move during the animation. A width change
alone rasters nothing since D3a; if either climbs, the header is being re-fitted
in a way it should not be.

## 3. API & Protocol design

No FIDL, no config, no manifest. Internal:

- `render/transitions.rs` — `interpolated_rect(after, entry, live)`, pure.
- `wm.rs` — the `ScaleX`/`ScaleY` arm of `emit_animated_property` routes a
  `Rescaling` to a new `apply_rescaling_frame`; `ActiveTransition` carries the
  live scale, so the value no longer has to be read back off the frame it is no
  longer written to.
- `viewport.rs` — the per-window chrome application factored out of the three
  reconcilers so the animation tick and the layout pass call **one** function
  each, rather than the tick re-implementing what the layout does. (C6c's rule
  again: two paths driving the same visual must share the function.)

## 4. Performance Impact Assessment

Covered in §2.5. In summary: no raster, no allocation, no client resize, ~25
property calls per animated frame per window instead of 2. Idle is untouched —
the tweens still retire and B4 still settles to zero presents/s.

The one thing to watch is a **multi-window** Rescaling: `Mod+Space` moves every
window at once, so N windows cost 25N calls per frame. At the three-to-six
windows a tiling desktop actually holds that is 75-150 calls per frame, which is
comfortable; it is called out because it is the first per-frame cost in this
codebase that scales with window count.

## 5. Security Threat Model & Sandboxing

None. No capability, no manifest change, no client-reachable surface.

## 6. Automated testing instructions

`fx test camellia_wm_tests --test-filter interpolated`:

1. **Endpoints.** `interpolated_rect(after, entry, entry.scale) == before` and
   `interpolated_rect(after, entry, (1, 1)) == after`, for random rect pairs.
   These two are the whole correctness claim: the motion is unchanged, only its
   fidelity improves.
2. **Monotonic size**, so a growing window never transiently shrinks.
3. **The viewport scale composes to the same displayed size** as the pre-D3b
   frame-scale path did, at every interpolation point and in both directions —
   the check that the *content's* behaviour is genuinely unchanged while the
   chrome's changes.
4. **The pin choice is still D2d's**: shrinking pins to `before`, growing to
   `after`, asserted through `GeometryEntry::shrinks`.
5. **Only `Rescaling` re-fits chrome**: the other kinds still report a frame
   scale, so a minimize is unaffected.

## 7. On-FEMU QA — the operator's steps

`duration_scale = 5.0` makes every transition about a second, which is what
makes the fidelity judgeable at all on an ~11 Hz frame signal.

**The feature** — one SSD window (`hello_world_app`), floating:

1. **`Mod+Up`** to maximize. Watch the **header** the whole way: its height, its
   corner radius, its control glyphs and its title must look **exactly as they
   do at rest**, while the window's outline grows. Before D3b the header started
   about a quarter height and grew.
2. **`Mod+Up`** again to restore. Same check shrinking.
3. **The accent ring** must keep its 4 px band throughout, and **the shadow** its
   margin — no hairline at the start of a maximize.
4. **The client's content is still expected to stretch.** It has one buffer;
   that is unchanged and correct. The point of the task is that the *chrome*
   no longer stretches with it.

**The other transitions must NOT have changed** (§2.4):

5. **`Mod+M`** minimize — the whole window, header included, shrinks toward the
   bottom-centre anchor as one object. If the header stays 47 px while the body
   shrinks, the gate is wrong.
6. **`Mod+Shift+M`** restore — the same in reverse.
7. **Open and close** a window: unchanged.
8. **`Mod+1` / `Mod+2`** workspace switch: unchanged (it translates, never
   scales).

**The rest of the Rescaling family, which now all inherit this:**

9. **`Mod+Left` / `Mod+Right`** snap, and **`Mod+F`** fullscreen.
10. **`Mod+Space`** in and out — every window at once, which is also the
    multi-window cost check.
11. **`Mod+Shift+L`** (D2e) and a **header drag swap** (A14).

**Counters:**

```
header_cap_rasters_total     must not move during any of the above
header_title_rasters_total   may move only if a title ellipsizes/un-ellipsizes
layout_passes_total          one per state change, not one per animated frame
presents_total               stops once the animation settles
```

`layout_passes_total` is the one that would catch the tempting wrong
implementation — animating by re-laying-out every frame would produce correct
chrome and would resize the client sixty times a second, which is precisely what
A1 and D2 exist to prevent.

---

# 8. First FEMU pass (2026-08-29) — the fidelity worked, the hand-back did not

Operator report: **maximize and restore look right**, and the counters confirm
the design — a maximize moved `header_cap_rasters_total` by 2 (C2's
maximize-glyph swap, which `rendered_caps` correctly schedules),
`header_title_rasters_total` by **0**, and `layout_passes_total` by **1**, not
one per animated frame.

Two defects followed, and they turned out to be one rule I had not written.

## 8.1 A displaced transition kept the chrome it had borrowed

**Symptom:** minimizing shortly after a maximize/restore left the header frozen
— stuck at a size the window was no longer, with the body fading away from
underneath it.

**Cause:** `start_transition` inserts **over** whatever is running. Before D3b,
displacing a live `Rescaling` left only a stale frame scale, which the next
tween immediately overwrote. After D3b a `Rescaling` also owns the window's
**chrome geometry**, and a minimizing window has *left `placements`* — so no
reconciler ever visits it again and nothing puts the chrome back.

The operator's log named the sequence exactly: maximize at `01196`, restore at
`01197`, minimize at `01199` — all inside a ~1 s animation at
`duration_scale = 5.0`.

**Fix:** `release_rescaling_geometry`, called wherever a `Rescaling` stops
owning the geometry — completion, the hard cap, and displacement by another
transition. Plus `ActiveTransition.after`, so `rescaling_rect` refuses a
transition the layout has moved on from: composing a **stale entry** with a
**current** committed rect yields a geometry belonging to neither, which is what
put a window's header at one size and its content at another during a workspace
switch.

**The rule:** *chrome geometry borrowed by an animation must be handed back when
the animation stops owning it, and there is more than one way for that to
happen.*

## 8.2 The real cause of "header wider than the content" was older

Both of the operator's reports also had a second, independent cause, and it
predates D3b entirely.

`reconcile_rings` and `reconcile_shadows` each end with a cleanup loop that
hides the surface the instant a window leaves `placements`. For a `defers_park`
transition — **minimizing**, or **sliding off on a workspace switch** — the
window has left `placements` and is *still on screen animating*.

And hiding C5's ring does not merely remove a decoration. **C5 draws the ring
inward**, filling the `floating_border` gutter a floating window has always
reserved (C5 §9.1). Take it away and four pixels of desktop show down each side
of the content while the header still spans the whole cell — which is exactly
"the header looks bigger than the content", on both paths.

**Fix:** one predicate, `on_screen_ids` — the placed windows plus anything whose
transition defers the park or the teardown — used by both cleanup loops.

**This is C6 §11's lesson for the second time** — *gating a surface off is not
the same as removing what it was covering* — and D2 §10.1's for the third. D2
found that a park-deferred window must answer for its **z**; D5 found it must
answer for its **position**; this is its **ring and shadow**. Four things now
have to agree about "is this window still on screen", which is why it is one
function rather than four copies of a filter.

## 8.3 On sequencing the animations

The operator asked whether transitions should be *sequenced* — queued, so a
second gesture waits for the first.

**No, and the evidence here argues against it.** D1 decision 3 chose
retarget-never-queue because queueing means pressing `Mod+M` during a restore
does nothing for a second, and D2 §3.4's whole interruption matrix is built on
it. More directly: **sequencing would not have fixed either defect.** Neither is
an interruption bug — §8.2 reproduces from a standing start, and only *looked*
like one because it was hit after a maximize.

What the run does say is that *"on screen but not in `placements`"* was a state
with too many independent owners, each rediscovering it separately. That is now
one predicate. Sequencing would have made the states rarer and left the cause in
place.

---

# 9. Close-out (2026-08-29) — QA'd on FEMU

Operator hand pass at `duration_scale = 5.0` with three windows.

| check | result |
|---|---|
| Maximize: header height, corner radius, control glyphs and title constant throughout | pass |
| Restore: the same, shrinking | pass |
| The ring keeps its band and the shadow its margin throughout | pass |
| Minimize still scales the **whole** window as one object (§2.4's gate) | pass |
| The header fades uniformly — no darker patch around the text (D3a §15) | pass |
| Workspace switch keeps the outgoing window's ring and shadow (§8.2) | pass |
| B8 goldens | 4/4, 9 of 10 crops bit-exact |

**The counters are the acceptance, and they decompose exactly:**

| action | `header_cap_rasters_total` | `header_title_rasters_total` | `layout_passes_total` |
|---|---|---|---|
| maximize | **+2** | **0** | **+1** |
| restore | **+2** | **0** | **+2** |
| minimize | **0** | **0** | **+1** |

- **+2 caps on a state change** is C2's maximize↔restore glyph swap reaching both
  caps through D3a's `rendered_caps` companion check — not the animation.
- **0 title rasters**, because D3a made a width change free and the title only
  re-fits when it stops fitting.
- **+1 layout per state change**, +2 for a restore (D2d drops the shrink pin) —
  and crucially **not one per animated frame**, which is the number that would
  have caught the tempting wrong implementation: animating by re-laying-out would
  produce correct chrome and resize the client sixty times a second, which is
  what A1 and D2 exist to prevent.
- **Minimize rasters nothing**, which is the gate working: it scales the frame,
  and a frame scale touches no chrome geometry.

## 9.1 What D3b did not need

- **No new tween, no new property, no new config.** `geometry_entry`,
  `geometry_steps`, `signal_step` and `progress` are untouched; only the
  *interpretation* of the tween's value changed.
- **No client-visible change.** The client is still told its size once, and
  D2d's choice of which buffer to stretch is unchanged — the endpoints of the
  viewport scale are the same as the pre-D3b frame-scale path composed, which is
  asserted rather than assumed.
- **No extra raster.** The whole task is affordable only because D3a made a
  header's width free and C3/C5 are nine-sliced; on any earlier build this would
  have been a redesign rather than a re-plumbing.
