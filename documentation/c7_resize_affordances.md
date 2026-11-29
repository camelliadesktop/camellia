# C7 — Resize-handle & cursor affordance polish

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C7**. Depends: C5 (the ring
is the handle surface), C2; cursor *shapes* land with G4
([g4_wm_cursor.md](g4_wm_cursor.md)) — C7 defines the shape-selection logic
so G4 only has to render it.

## 1. Goals & Non-Goals

**Goals**

- Hovering a resize edge/corner highlights the affordance (subtle ring-band
  brightening / handle glow) with **zero rasterization** — opacity on
  pre-existing C5 surfaces only.
- One WM-internal `CursorShape` state machine (arrow / resize-H / resize-V /
  resize-NWSE / resize-NESW / move) driven by the same hover logic; consumed
  by G4's renderer when it lands, inert until then.
- Larger *logical* grab targets than visual ring width (grab_margin
  inflation, already specified in C5's hit regions).

**Non-Goals**

- No I-beam/text shapes (app-side, A11/E0 territory — see G4 §API). No
  hover effects inside client content (the WM cannot see pointer motion
  there — platform constraint). No touch hover (no such event).

## 2. Architecture

```
MouseEvent stream over WM chrome (pointer.rs pump — verified; motion events
arrive whenever the top hit is a WM-owned surface, i.e. the ring/title)
        │ position, per-event
        ▼
render/hover.rs (NEW, pure): HoverTracker
  classify(point, &window_frames) -> HoverTarget
     { None | Title(id) | RingEdge(id, ResizeEdge) | Handle(id, corner) }
     (reuses C5's hit-region→ResizeEdge mapping — one shared fn, one truth)
  transitions emit HoverDelta { leave: Option<Target>, enter: Option<Target> }
        │
        ├─► highlight: enter → SetOpacity(handle_glow, on) on the C5
        │   ring slice(s)/handle quads of that edge; leave → off.
        │   No-op-guarded like all B5 cached ops. During an active grab the
        │   grabbed edge stays highlighted regardless of position (state
        │   from grabs.rs::is_active/target — verified API).
        ▼
  cursor_shape(HoverTarget, GrabState) -> CursorShape   (pure table)
     stored on the WM; G4 renders it; until G4, it is dormant state
     (NOT wired to the scene_manager patch — that patch stays frozen,
      per the G4 architecture decision).
```

Corner priority over edges at overlap; hysteresis of a few px on
leave-transitions so the highlight doesn't flicker at the boundary
(constant, unit-tested).

## 3. Design decisions

1. **Highlight = opacity on C5 surfaces** — C7 allocates nothing; the
   focused-ring texture already contains the handle-glow variant regions
   (C5's texture gains a per-edge brighter band addressable as extra slices;
   co-located, opacity-0 by default — same two-texture crossfade pattern).
2. **Hover state is per-pointer, single-pointer v1** (Fuchsia mouse); touch
   ignores hover by construction.
3. **Shape logic now, rendering later** — decouples C7 from G4's schedule
   and gives G4 a tested input.

## 4. API & Protocol / 6. Security

No FIDL (shape enum is WM-internal — the G4 decision). TOML: `grab_margin`,
`handle_glow_opacity` (perceptual). Security: none.

## 5. Performance Impact Assessment

Per mouse-move over chrome: one pure classify (O(visible windows), no
allocation) + at most 2 no-op-guarded opacity calls on transitions. Motion
inside client bodies never reaches the WM (platform routing), so the common
case costs nothing. No new surfaces beyond C5's glow slices.

## 7. Automated testing instructions

Unit (`--test-filter hover`):

1. Classification: table-driven points → targets for a two-window layout
   (edges, corners with priority, title, outside); mirrors C5's hit test so
   divergence fails.
2. Hysteresis: a point sequence oscillating ±1 px across the boundary emits
   one enter and one leave, not N.
3. Grab pinning: with an active resize grab, classify-away does not emit
   leave for the grabbed edge; grab end restores hover truth.
4. Shape table: exhaustive (HoverTarget × GrabState) → CursorShape matrix
   test (small, total — pins G4's input contract).
5. Opacity-op emission: enter/leave produce exactly the expected slice ops,
   no-op on repeat states (B5-style cached-op test).

On-FEMU QA: mouse over ring edges/corners glows and un-glows without
`chrome_redraws_total` movement; during a drag-resize the glow sticks to the
grabbed edge; B8 golden of a hovered corner. Cursor-shape assertions join
G4's QA when it lands.

## 8. Landing note (2026-08-22) — logic now, glow with C5

C7 was scheduled together with **G4** because G4 needs C7's shape stream as
its input. C5 (the accent ring) has **not** landed, so the surfaces §3
decision 1 puts the highlight on do not exist yet. Rather than invent
throw-away surfaces, C7 lands exactly the half that is ready, which is also
the half G4 consumes — decision 3 ("shape logic now, rendering later")
applied one dependency further out:

**Landed now** (`camellia_wm/src/render/hover.rs`, pure, unit-tested):

- `ChromeMetrics` + the geometry predicates (`title_bar_rect`,
  `close_button_rect`, `resize_edge_at`) — and `viewport.rs`'s `hit_chrome` /
  `classify_floating` now **delegate to them**, so the press path and the
  hover path share one hit truth by construction rather than by review
  (the §7.1 "mirrors C5's hit test so divergence fails" requirement, met by
  removing the second copy instead of testing two copies against each other).
- `grab_margin` inflation (TOML `[theme] grab_margin`, default 4 px): the
  resize band is `floating_border + grab_margin` measured **inward** from the
  window edge, so the logical grab target is larger than the visual ring. The
  same metrics feed `floating_hit_rects`, so the Scenic hit regions grow with
  it and the WM actually receives the events in the inflated band. Inward-only
  is deliberate: outward inflation would collide with C3's shadow region.
- `HoverTracker` — classification, corner-over-edge priority, leave-hysteresis,
  and grab pinning.
- `cursor_shape(HoverTarget, &Grab) -> CursorShape` — the total table, which
  is G4's input contract.
- `highlight_ops(HoverDelta) -> Vec<HighlightOp>` — the enter/leave op stream,
  no-op-guarded, computed and unit-tested but **not yet applied**: there is no
  glow surface to apply it to until C5. `handle_glow_opacity` is parsed from
  TOML now so the config surface does not change when C5 wires it up.

**Deferred to C5** (nothing else): applying `HighlightOp` to the ring slices,
and the B8 golden of a hovered corner. C5 wires the existing op stream to its
new surfaces; it does not re-derive any of the logic above.

The visible payoff today is therefore the **cursor shape** changing over
edges, corners, title bars and the close button (G4 renders it), plus the
larger grab targets — not the glow.

## 9. Close-out — DONE, verified on FEMU 2026-08-22

Landed with G4, which renders the shapes C7 selects. On-device: hovering a
floating window's left/right edge shows a horizontal double arrow, the bottom
edge a vertical one, and the two bottom corners their distinct diagonals; the
title bar and the window interior show the plain arrow; the close button shows
the hand; a drag pins the shape to the grabbed edge. `grab_margin = 4` is
live, so the arrows appear ~4 px before the visual ring — the affordance is
discoverably larger than it looks, which was the point of the task.

**The one defect QA found was in this file's hysteresis rule**, not in G4
(found on the first FEMU pass, fixed, and confirmed on a second):
the close button is nested inside the title bar, so "stay on the current
target while the pointer is within the band around it" meant the tracker never
left `Title` and the hand cursor never appeared. §2's rule now carves out the
nested case — an inner region contained by the current one wins immediately,
because it has its own crisp boundary and cannot flicker against its parent.
Full write-up: [g4_wm_cursor.md](g4_wm_cursor.md) §8.4.

Worth keeping in mind for C5 and anyone else writing region tests here: every
unit test in the original set compared **disjoint** regions, which is why a
total, table-driven suite still missed this. The regression test
(`nested_close_button_beats_hysteresis`) is the containment case.

Still deferred, and the owner has changed: applying the `HighlightOp` stream to
real glow surfaces, plus the B8 golden of a hovered corner.

**Status correction (2026-08-26).** §8 said this was "deferred to C5". C5
landed on 2026-08-25 and did **not** wire it — it built the ring surfaces the
glow needs but left the op stream unconsumed (see
[c5_accent_border_ring.md](c5_accent_border_ring.md) §9). So the wiring is an
open C follow-on in its own right, listed in ROADMAP_WM.md's sequencing rather
than owned by another task. Nothing about C7's side needs to change: the
`(HoverTarget x Grab) -> CursorShape` table, the hysteresis and the
`HighlightOp` stream are all built and tested; what is missing is only the
consumer.

The B8 golden is now cheap to add — B8 landed 2026-08-26 — but needs pointer
input to stage a hover, which cannot be synthesised on this FEMU
(`InputDeviceRegistry` is unreachable; see
[b8_golden_screenshots.md](b8_golden_screenshots.md) §9.14). It joins the same
queue as B8's snap scenarios.

---

# 10. Scope cut (2026-08-27) — edge glow and title glow dropped

Two of the three `HighlightOp` variants are **withdrawn as requirements**. What
remains of §1's first goal is the hover state on the **window controls**, which
is now its own task: **C8** in [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C.

## 10.1 What was dropped, and why

- **`SetEdgeGlow` (the resize-affordance highlight).** §1 wanted it to say
  "this edge is grabbable, and the target is bigger than the ring you can see".
  Both halves of that are already said, better and earlier, by the **cursor
  shape** — which this task's own table selects and G4 renders, QA'd on device
  2026-08-22: a horizontal double arrow over a side, a vertical one over the
  bottom, distinct diagonals at the corners, and it appears ~4 px before the
  visual ring precisely because `grab_margin` inflates the logical band. The
  glow's only unique contribution would have been disambiguating *which window*
  in a dense overlapping stack, which is not a problem anyone here has had.
  Note also what it would **not** have done: it lights the slices of the hovered
  edge, not the whole ring, because `HoverTarget::RingEdge` carries a specific
  `ResizeEdge` — lighting the whole ring would say "hoverable", not
  "this edge resizes", and would collide with C5's focus signal.
- **`SetTitleGlow`.** It signals that a strip is draggable. Every desktop has
  taught that already, and C6's `csd_drag_band` means the rule is not even
  uniform across window kinds. Dropped outright.

**`SetControlGlow` survives**, for the reason C8 states: at C2's 40 px button
pitch the highlight is hit confidence, not decoration, and an SSD window sits
next to CSD windows that light their own controls.

## 10.2 What this simplifies

Very little of what is *built*, and a great deal of what would have been.

In the existing code the cut is small and local: the `SetEdgeGlow` and
`SetTitleGlow` variants of `HighlightOp`, their two arms in `push_glow`, and the
`highlight_ops` cases that cover them — around thirty lines, all pure. Nothing
else moves. **`HoverTarget` keeps every variant**: `RingEdge` still drives the
cursor shape and the resize grab, `Title` still drives the move grab and the
hysteresis, and the nested-region rule §9 fixed is untouched. `grab_margin`,
`floating_hit_rects` and the shared `hit_chrome` truth are all unaffected.

The saving is in the work that will now never be done, and it is the part that
would have been genuinely awkward:

- **C5's ring texture stays a four-band texture.** An edge glow needed a glow
  variant of every band, so `Band` would have grown a `glow` axis and
  `band_for(pos, focused, rounding)` a third dimension — multiplying against
  C2's per-corner square/rounded rule, which is exactly the interaction §9.3.3
  of the C5 doc calls "free because each slice is its own image". Free, but only
  while the axes stay small.
- **No per-slice `SetImageSampleRegion` churn on the hover path.** An edge
  enter/leave would have re-pointed one to three slices per transition, on the
  highest-frequency event in the system, on a call that C3 §8 records as
  **erroring** if the rect ever leaves the image. A hover bug would have been a
  channel teardown.
- **No hover coupling into D4/D5.** A tween over eight ring slices sharing an
  opacity with the focus crossfade was a real interaction to design; a solid-fill
  quad on the frame transform is one `SetOpacity` and D-epic territory only if
  someone wants it to fade.
- **C8 touches `render/ring.rs` not at all.** The control highlight is a new,
  self-contained surface on C5a's frame transform, which is why it can land
  without re-opening C5's texture, its property tests or its goldens.

The three lines of dead-ish code (`handle_glow_opacity`, the trace-log drop in
`wm.rs`, and the two withdrawn variants) are best removed *by* C8 rather than
ahead of it: C8 replaces the trace-log site with the real consumer and keeps
`handle_glow_opacity`, so removing the two variants is one hunk in the same
change.

## 10.3 Status of this task

C7 itself remains **done** as of §9. What §9 listed as "still deferred, and the
owner has changed" now resolves as: **edge and title glow — withdrawn**;
**control glow — C8**; **the B8 golden of a hovered corner — withdrawn with the
edge glow**, replaced by C8's golden of a hovered control, which waits on the
same pointer-injection blocker.
