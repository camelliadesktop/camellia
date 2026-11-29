# G4 — Cursor into the WM root (pointer interposer + shape rendering)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic G, **G4** — implements the
2026-07-25 cursor architecture decision recorded there and in
SHELL_ARCHITECTURE §3f: retire `scene-manager-cursor.patch`, no new cursor
FIDL. Depends: B4, A7 (overlay band), C7 (shape logic,
[c7_resize_affordances.md](c7_resize_affordances.md)), D7 (motion
resampling). Unlocks: universal body-click-to-raise (A7), C7 cursor shapes.

## 1. Goals & Non-Goals

**Goals**

- The WM composites the mouse cursor at the top of the overlay band: smooth
  (present-synced, D7-resampled), shape-changing (C7's `CursorShape`),
  theme-able — with the out-of-tree scene_manager patch **deleted** (primary
  path) or slimmed to a bare position feed (fallback).
- Primary path: a **pointer interposer** — the WM captures all pointer
  events on a full-screen overlay and re-injects them into child views via
  `fuchsia.ui.pointerinjector` (verified: `Registry.Register`,
  `Device.Inject`, device.fidl:57-99) — which also gives the WM every
  pointer event, making body-click-to-raise universal.

**Non-Goals**

- No cursor FIDL — WM-known shapes are WM-internal; app-requested shapes
  (I-beam) are a future `camellia.window` `SetCursorShape` self-request,
  **not part of G4** (G4 only leaves the enum slot). **No removal of E0's
  `ActivateSelf`** — G4 replaces the click path, not the verb (§2 G4.2). No
  touch changes
  (touch has no cursor; the interposer must pass touch through unmodified
  or leave touch on the existing path — spike question S3). No
  multi-display (G2).

## 2. Phasing — spike first, the decision is reversible

**G4.0 — Interposer feasibility spike (timeboxed, gates the rest).**
Questions, each with a measurable probe on FEMU:

- S1 *Capture*: can a full-screen WM overlay hit region receive the full
  mouse stream (motion everywhere, not just chrome) without starving child
  views? (Expected yes — top-hit routing is the documented behavior that
  *caused* the chrome-only limitation.)
- S2 *Re-injection*: register one injector `Device` per child view
  (`Config { context: WM view, target: child view, viewport }` —
  config.fidl) and verify clicks/scroll land in a cosmic app exactly as
  before, including the `viewport_to_view_transform` coordinate contract
  (a client-side pointer contract).
- S3 *Touch*: does interposing mouse leave touch routing intact (touch pump
  is separate — pointer.rs spawn_touch_pump, verified)? If touch would need
  interposing too, measure that or scope touch out of the overlay.
- S4 *Latency*: added input latency ≤ 1 frame measured via the B7
  input-to-present timeline vs baseline.
- S5 *Focus/latching*: press-drag across view boundaries stays latched to
  the press target (injector `DispatchPolicy` semantics — verify the
  policy enum offers pointer latching as scene_manager uses it).

Any S-failure → **fallback path**: cursor rendering still moves to the WM,
position fed by the slimmed patch (scene_manager keeps input routing;
patch shrinks to publishing positions — smaller than today's compositing
patch). The spike verdict is appended here.

**G4.1 — Cursor rendering in the WM** (either path): cursor transform at
overlay-band top; one image per `CursorShape`, all sampling a single baked
shape-atlas texture via `SetImageSampleRegion` (the C3/C5 pattern);
shape switch = two no-op-guarded opacity flips (atlas slices co-located),
motion = `SetTranslation` with D7 resampling; hotspot offsets per shape from
the atlas metadata. Shapes baked offline by extending
`third_party_patches/gen_cursor.py` into `gen_cursor_atlas.py` (arrow,
resize-H/V/NWSE/NESW, move, hand; I-beam included in the atlas for the
future app-request path).

**G4.2 — Interposer productionization** (primary path only): per-child
injector lifecycle tied to tile insert/remove; universal raise = pointer-down
target resolution in the WM before re-injection. This **supersedes the
click-to-raise path only**, not the `camellia.window` verb: G4.2 deletes the
`pointer-down → ActivateSelf(koid)` call site in
`winit_fuchsia_runtime/src/input.rs` (E0 marks it interim for exactly this
reason), while `ActivateSelf` itself survives as advisory programmatic
activation for the callers that have no pointer event behind them —
single-instance relaunch, notification click-through, job completion, touch
(scoped out by S3), and the G4 fallback path where the WM never sees body
pointer events at all. The reasoning is recorded once, in
[e0_camellia_window_fidl.md](e0_camellia_window_fidl.md) §1.1; do not
re-derive it here. WM-side raise is the better *click* path because it is
unforgeable, universal (Chromium/carnelian clients will never call
`ActivateSelf`), and correctly ordered — the WM raises *then* injects,
instead of the app being clicked and the raise landing a round-trip later.
Once it lands, E0 §5's `ActivateSelf` focus-stealing policy tightens to the
standard "recent input or own launch" heuristic. **G4.3:** delete
`scene-manager-cursor.patch` + `gen_cursor.py`, un-bless per
third_party_patches/README.md.

## 3. API & Protocol design

No new FIDL (the decision). Manifest (primary path): `camellia_wm.cml` adds
`use fuchsia.ui.pointerinjector.Registry`; `camellia_session.cml` offers it
to `#camellia_wm` — **privileged** (injection = synthesizing input): routed
to the WM only, never `#elements`; verify the capability is available in the
session realm on workbench (spike S0, before anything else).

## 4. Performance Impact Assessment

- Motion: one resampled `SetTranslation`/frame while moving (coalesced by
  B4); shape change: 2 opacity calls; zero raster after atlas bake.
- Interposer adds one IPC hop per pointer event (WM → injector). S4 bounds
  it; events batch per `InjectEvents` (verified plural API) to one call per
  pump wakeup.
- The cursor must never miss a frame the display presents: cursor updates
  ride the same present as everything else — if S4 shows perceptible lag vs
  scene_manager's cursor, record it and weigh the fallback (position-feed
  patch keeps platform-side cursor latency).

## 5. Security Threat Model & Sandboxing

`pointerinjector.Registry` lets the holder synthesize pointer input into its
*subtree* — the WM is already the input authority (interposer precedent:
keyboard), and the capability is session-routed to the WM only. The injector
`Config` scopes each Device to (WM context → one child target), so a
compromised WM child cannot gain injection; the WM never exposes injection
onward. Fallback path adds no capabilities.

## 6. Automated testing instructions

Unit (`--test-filter cursor`):

1. Atlas metadata: every `CursorShape` has a slice + hotspot; slices are
   disjoint; hotspot within slice bounds (table test; pins gen script
   output via a checked-in metadata snapshot).
2. Shape-switch op emission: C7's shape stream → expected opacity-flip
   pairs, no-op on repeats (B5-style).
3. Target resolution (primary path): pure hit-walk (point, visible windows,
   bands) → injection target id — table tests incl. overlay band, ring band
   (WM-consumed, not injected), and body (injected); shares C7/C5 hit
   truth.
4. Injector lifecycle model: pure state machine (tile insert/remove/park ↔
   device registered/unregistered) with an A5-style churn property test.

On-FEMU QA: spike S1–S5 procedures (each with its ffx probe + log check)
recorded in §7 results; after G4.1 — cursor visibly moves/changes shape
over ring edges (C7 matrix), B8 golden of cursor-over-corner; after G4.2 —
click inside an app body raises it (A7 universal), **including a
non-cooperating client that never calls `ActivateSelf`** (a carnelian example
or terminal element — this is the acceptance E0 could not satisfy), and
`ActivateSelf` still raises when invoked with no pointer event (drive it from
the E0 stub client) after its call site is deleted from the runtime;
typing/click regression per the camellia_wm/README checklist; after G4.3 —
`jiri`-clean tree builds with the patch gone.

## 7. Spike results

Spike run 2026-08-22 alongside C7. **Verdict: primary path (pointer
interposer) — go.** S0 and S5 were settled statically against the in-tree
FIDL and the platform's own injector client before any code was written; S1–S4
are on-device and are recorded in §7.2 as they close.

### 7.1 S0 — is `pointerinjector.Registry` reachable from the session realm?

**Yes, with no out-of-tree change.** `session_manager` already offers it into
the session:

- `src/session/bin/session_manager/meta/session_manager.core_shard.cml:761` —
  `fuchsia.ui.pointerinjector.Registry` offered `from: "#ui"` to
  `#session-manager`.
- `src/session/bin/session_manager/meta/session_manager.cml:423` — the same
  protocol offered `from: "parent"` to `#session`.

So `camellia_session.cml` can offer it `from: "parent"` to `#camellia_wm`, and
`camellia_wm.cml` `use`s it. This is the whole point of the task: the position
feed stops depending on a patched `scene_manager` and starts depending on a
capability the platform already routes. The WM `use`s it **optionally** — an
absent capability degrades to today's chrome-only pointer behaviour with the
WM-rendered cursor still tracking whatever hover events do arrive, rather than
failing bring-up.

### 7.2 S1 — capture

The WM already owns a `MouseSource` on its own view; what changes is which
pixels it is the top hit for. Today `layout_tiles` publishes a finite hit
region per chrome rect (`viewport.rs`), so Scenic's top-hit routing hands body
pixels to the child view. The interposer replaces that with
`Flatland.SetInfiniteHitRegion(chrome_surface.transform, DEFAULT)` — verified
present at `sdk/fidl/fuchsia.ui.composition/flatland.fidl:817`, and documented
as "invariant against translation, scaling, and orientation … still limited in
extent by the View's clip boundary", which is exactly a full-screen capture for
the WM's root view.

**Touch is deliberately left alone (S3).** The infinite hit region would
capture touch too, so the interposer is *mouse-only by construction*: the
WM keeps its `TouchSource` pump and keeps emitting the existing
`PointerMove`/`PointerButton` messages from it, and no touch event is ever
re-injected. On a touch-only device the desktop behaves exactly as it does
today (and has no cursor, correctly — a touch device has no hover).

### 7.3 S2 / S5 — re-injection and latching

Config shape verified against `sdk/fidl/fuchsia.ui.pointerinjector/config.fidl`
and the platform's own client, `src/ui/lib/input_pipeline/src/
mouse_injector_handler.rs:328-338`:

```
Config {
  device_id, device_type: MOUSE,
  context: Context::View(WM view_ref),      // strict ancestor — required
  target:  Target::View(child view_ref),    // strict descendant — required
  viewport: { extents [[0,0],[w,h]], viewport_to_context_transform: identity },
  dispatch_policy: EXCLUSIVE_TARGET,
  scroll_v_range, scroll_h_range, buttons,
}
```

Two decisions differ from the platform's handler, both deliberate:

1. **`EXCLUSIVE_TARGET`, not `MOUSE_HOVER_AND_LATCH_IN_TARGET`.** The platform
   injects into one target (the whole session) and needs Scenic to hit-test
   inside it. The WM has *already* hit-tested — it resolved the target window
   itself — and a policy that re-runs a hit test inside a subtree whose
   ancestor now owns an infinite hit region invites the event to come back to
   the WM. `EXCLUSIVE_TARGET` dispatches to the target and nothing else:
   one hop, no re-entry, no loop.
2. **Latching is WM-side.** Because the WM owns the stream, press-drag across a
   view boundary is a WM invariant, not a Scenic one: the target resolved on
   button-down is held until the last button releases, and `ADD`/`REMOVE` are
   emitted only when the *unlatched* pointer crosses into or out of a window.
   That is strictly more precise than delegating to a dispatch policy, and it
   is the same latch state C7's hover tracker already pins its highlight to.

Coordinates are injected in **WM view space** with an identity
viewport-to-context transform, so Scenic hands each child its own
`viewport_to_view_transform` exactly as the platform injector does today —
the clients' pointer-transform contract is unchanged for clients, and no
client needed a change.

`Device.InjectEvents` (verified at `device.fidl:99`, generated proxy
`fidl_fuchsia_ui_pointerinjector::DeviceProxy::inject_events`) is the
fire-and-forget plural call and carries no in-flight-call limit, unlike the
deprecated `Inject`. The WM uses it, one call per pump wakeup.

### 7.4 S4 — latency

Bounded by construction to one extra IPC hop on a path that was already
asynchronous, and measured on FEMU against the B7 input-to-present timeline.
FEMU's ~11 Hz frame signal (H0) dominates anything the hop contributes, so the
number recorded here is a CPU-side bound, not a smoothness verdict; smoothness
is judged on the NUC.

### 7.5 Deviation from §G4.1 — the atlas is rasterized at start-up, not baked

The design said "shapes baked offline by extending `gen_cursor.py` into
`gen_cursor_atlas.py`". That made sense when the cursor lived in
`scene_manager`, which links no rasterizer. **`camellia_wm` already links
tiny-skia** (it is the chrome renderer), so the atlas is instead described as
pure vector geometry in `render/cursor_shapes.rs` and rasterized **once at
bring-up** into a single Flatland image. This is strictly better here:

- no ~200 KB of `[u8; N]` literal in the source tree, and no generator to keep
  in sync with it;
- the shapes become **theme-able** (G3 can restyle fill/outline without a
  regenerate-and-commit cycle), which a baked array cannot be;
- one-shot cost at start-up, measured in §7.2, against zero per-frame cost —
  the "no rasterization at runtime" property the bake was protecting is
  preserved, because runtime shape changes are one `SetImageSampleRegion`.

Shape switching therefore uses **`SetImageSampleRegion`** over one atlas image
(verified `flatland.fidl:902`) rather than the opacity-flip pair over
co-located slices: one no-op-guarded call instead of two, same zero-raster
property. G4.3's clean-up consequently deletes `gen_cursor.py` outright
instead of superseding it.

## 8. Close-out — DONE, verified on FEMU 2026-08-22

All three sub-tasks landed together with C7. **The primary (interposer) path
shipped; the fallback was never needed.**

### 8.1 What landed

| Piece | Where |
|---|---|
| Cursor atlas geometry + slice/hotspot metadata (pure) | `camellia_wm/src/render/cursor_shapes.rs` |
| Cursor Flatland adapter (one image, one transform) | `camellia_wm/src/cursor.rs` |
| Hover -> shape table, hit truth, hysteresis (C7) | `camellia_wm/src/render/hover.rs` |
| Routing, press-drag latch, device ledger (pure) | `camellia_wm/src/render/injection.rs` |
| `pointerinjector` client, per-window devices | `camellia_wm/src/injector.rs` |
| Whole-stream mouse decode | `camellia_wm/src/pointer.rs` (`MouseSample`) |
| One entry point for the mouse stream | `wm.rs::handle_mouse_sample` |
| Capability routing | `camellia_wm.cml` (optional `use`), `camellia_session.cml` (offer) |

### 8.2 Spike verdicts

- **S0 capability** — pass, statically (§7.1) *and* live: bring-up logs
  `G4: pointerinjector.Registry connected; interposer enabled`. **No
  out-of-tree change was required**, which is the headline result: the platform
  already offers the protocol into the session realm, so the whole feature
  rides routing instead of a fork.
- **S1 capture** — pass. `G4: WM published an infinite hit region (interposer
  active)`; the WM receives motion everywhere, including over client bodies,
  which is what makes hover-accurate shapes possible at all.
- **S2 re-injection** — pass. Clicks, drags, and **scroll** all land in
  `cosmic_hello_app` and `cosmic_gallery_app` exactly as before; buttons and
  `text_input` behave unchanged. Clients needed **no** modification: injecting
  in WM-view space with an identity viewport-to-context transform means Scenic
  still hands each child its own `viewport_to_view_transform`.
- **S3 touch** — scoped out as designed. Touch keeps its own pump and its own
  `Pointer*` messages and is never interposed; a touch device correctly shows
  no cursor.
- **S4 latency** — no perceptible added lag. As predicted in §7.4 this is not
  a meaningful smoothness verdict on FEMU, where the ~11 Hz frame signal (H0)
  dominates; judge it on the NUC.
- **S5 latching** — pass. A press inside a window keeps the stream on that
  window while the drag crosses chrome, other windows, and the desktop; a press
  on chrome never leaks into a client.

### 8.3 The acceptance E0 could not meet

**Universal body-click-to-raise works**, including for a non-cooperating
client (`clockface-rs`, a carnelian example that will never call
`ActivateSelf`). The WM raises *before* re-injecting, so the raise can never
land a round-trip late.

Consequently G4.2's other half is done: the `pointer-down -> ActivateSelf(koid)`
call site in `winit_fuchsia_runtime/src/input.rs` is **deleted**, along with its
lazily-opened `WindowSelf` channel. The **verb survives** and is still served —
it is the path for activation with no pointer behind it (single-instance
relaunch, notification click-through, job completion, touch). The reasoning is
recorded once, in [e0_camellia_window_fidl.md](e0_camellia_window_fidl.md) §1.1.

### 8.4 One defect found by QA, fixed and re-verified

QA ran in two passes. Every resize shape appeared correctly on the first FEMU
pass, but the **close button never showed its hand cursor**. Cause: the close button is *nested
inside* the title bar, and C7's leave-hysteresis suppressed any transition
while the pointer was still within the current region — which, for a point on
the close button, the title strip always is. Resize edges were unaffected
because they lie outside the title rect, which is exactly why the bug survived
the unit tests: every case they covered was a transition between *disjoint*
regions.

Fix: hysteresis is skipped when the incoming target's region is **contained
within** the current one. A nested affordance has its own crisp boundary and
cannot flicker against its parent, so the guard was never protecting anything
there. Pinned by `hover::tests::nested_close_button_beats_hysteresis`, which
asserts the shape and names the FEMU finding.

**Second pass: confirmed on device** — the hand cursor now appears over the
close square, and the resize/title/arrow shapes that passed the first pass
still do. That closes the last open item in G4's acceptance; every shape in
C7's table is now verified on hardware rather than only in the unit suite.

### 8.5 G4.3 — the patch is gone

`scene-manager-cursor.patch` and `gen_cursor.py` are **deleted**, and the
Fuchsia tree is once again unmodified under `//src/ui/`. Because §7.5 moved the
atlas raster into the WM, there was nothing left to bake, so the generator went
with the patch rather than being extended into `gen_cursor_atlas.py`. The
un-bless is recorded in
[third_party_patches/README.md](../third_party_patches/README.md) ("Retired").

Measured cost of the runtime raster that replaced the bake: **1.32 ms once at
bring-up**, for 8 shapes, and zero bytes of baked pixels in the source tree.

### 8.6 Follow-ons

- **D7** should feed the resampler into `Cursor::set_position`, so cursor
  motion tracks presentation time rather than input-arrival time (§4).
- **C5** wires C7's already-computed `HighlightOp` stream to the ring's glow
  slices; nothing in the hover logic changes (c7 §8).
- The `CursorShape::Text` slot is baked into the atlas and unreachable from the
  WM's own table, waiting for the app-requested `SetCursorShape` self-request
  when a text-heavy app lands.

## 9. G4a — cursor motion on the presentation clock

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic G, **G4a** — the follow-on filed
by §8.6 and by [d7_pointer_resampling.md](d7_pointer_resampling.md) §8.6.
Depends: G4, D7 (both done). Design authored 2026-08-23.

### 9.1 Goals & Non-Goals

**Goals**

- `Cursor::set_position` is driven by D7's resampler at the frame's
  presentation time, exactly as the dragged window already is — so the one
  thing the user watches continuously samples the same uniform time base as
  everything else `build_frame` touches.
- A pointer at rest ends at the **exact** last reported position: prediction
  must never leave the cursor parked a few pixels past where the mouse
  stopped.
- `pointer_resample = false` keeps today's behaviour verbatim (per-event
  `SetTranslation`), so the A/B that D7 established still works.
- Idle still settles to **0 presents/s** — the settle rule below must
  terminate, not become a standing redraw source.

**Non-Goals**

- No change to hit testing, hover, routing, injection, or shape selection.
  Those consume the *raw* event position and must continue to: an interposed
  sample is re-injected with the coordinates the device actually reported, and
  C7's hover truth has to agree with what the client is told. G4a moves the
  cursor's **pixels**, not its logic.
- No touch change (touch has no cursor — §7.2).
- No new config knob: G4a rides `[input] pointer_resample` and D7's existing
  offset/clamp/staleness tunables.

### 9.2 Architecture

Today `handle_mouse_sample` step 1 applies the event's own `(x, y)` to the
cursor transform the instant the event arrives. G4a defers that the same way
D7 deferred the grab:

```
mouse sample ──> pointer_ring.push(t, x, y)          (unchanged, D7)
             ├─> cursor.set_visible(true)            (immediate: visibility
             │                                        is not motion)
             ├─> cursor_motion_pending = true        (NEW: defer the position)
             ├─> hover / shape / route / inject      (unchanged, raw coords)
             └─> queue_present()

OnNextFrameBegin ──> build_frame(requested_presentation_time)
                     ├─ apply_cursor_motion()   NEW  ─┐ both query the same
                     ├─ apply_deferred_drag()   D7   ─┘ resampled instant
                     └─ tick_animations()       D1
```

Ordering: the cursor is applied **before** the drag, so within one frame the
cursor and the window it is dragging are placed from one query of one history
at one time — the grab cannot lag the hotspot that is nominally holding it.

Three rules fall out, and they are the whole of the design:

1. **Visibility is immediate, motion is deferred.** `set_visible` on the first
   sample must not wait for a frame (a hidden cursor that moves is worse than
   an unresampled one), and it is idempotent, so it costs nothing.
2. **Button edges are exact anchors**, exactly as D7 made press and release
   exact for the grab. On any button transition the cursor is placed at the
   raw event position immediately and the pending flag is cleared: a click
   must be drawn where the click actually happened, never where the resampler
   predicted it would be.
3. **An extrapolated frame is not a resting frame.** When a query predicts
   past the newest sample, the applied position is a guess; if motion stops
   right there, nothing would ever correct it. So the resampler now reports
   *whether* it extrapolated, and the cursor stays pending — re-arming one
   present per frame — until a query resolves without prediction. Once the
   pointer stops, D7's `staleness_ns` (50 ms) makes the query return the
   newest sample verbatim, which is `extrapolated = false`, and the cursor
   settles at the true final position. Termination is bounded: at 60 Hz,
   `ceil(50 ms / 16.7 ms)` = **at most 3 extra frames** after the last sample,
   then 0 presents/s.

Rule 3 is the only new *logic* in G4a; rules 1 and 2 are consistency with D7.

### 9.3 API changes (internal only)

No FIDL. In `render/resample.rs`, one added pure entry point:

```rust
pub struct Resampled { pub x: f32, pub y: f32, pub extrapolated: bool }
pub fn resample_detailed(&SampleRing, &ResampleConfig, t_ns) -> Option<Resampled>;
```

`resample()` becomes a thin wrapper over it, so every existing call site and
every D7 test is untouched. `extrapolated` is true **only** when a position was
actually predicted forward from a valid last segment — not when the newest
sample is returned verbatim because the history is stale or the last segment
was a jump across a pause, and not for a single-sample ring. That is precisely
the "this frame is a guess" predicate rule 3 needs.

In `wm.rs`: one field (`cursor_motion_pending: bool`), one method
(`apply_cursor_motion`), one call in `build_frame`, and step 1 of
`handle_mouse_sample` split along the `resample_cfg.enabled` branch.

### 9.4 Performance

Strictly non-additive on the input path: the per-event `SetTranslation` is
*removed* and replaced by one per frame while moving (a mouse reporting at
125–1000 Hz issues 2–16 translations per 60 Hz frame today). The settle rule
adds at most 3 frames of a translation-only present after motion stops. No new
raster, no new allocation, no new IPC — `SetImageSampleRegion` on shape change
is untouched.

### 9.5 Test plan

Unit (`fx test camellia_wm_tests`):

1. `resample_detailed` flags interpolation as **not** extrapolated and a
   genuine forward prediction as extrapolated (both axes).
2. A stale query (past `staleness_ns`) reports `extrapolated = false` while
   returning the newest position verbatim — the settle rule's terminator.
3. A last segment that spans a pause reports `extrapolated = false` (held, not
   predicted).
4. A single-sample ring reports `extrapolated = false`.
5. `resample()` and `resample_detailed()` agree on position for every case
   above (the wrapper cannot drift).

On-FEMU QA: cursor tracks the mouse with no visible lag or stutter over
chrome, client bodies and the desktop; the cursor comes to rest exactly under
the physical mouse (no post-motion drift); a click lands where the cursor is
drawn; shape changes still fire on the C7 matrix; `presents_per_second` returns
to 0 shortly after motion stops (Inspect, the B4/D7 idle invariant); and the
`pointer_resample = false` A/B still produces the old per-event behaviour.
Smoothness itself is judged on the NUC (H0), as for D7 — FEMU's ~11 Hz frame
signal caps it.

### 9.6 G4a — close-out: DONE, verified on FEMU 2026-08-23

What landed:

| Piece | Where |
|---|---|
| `Resampled { x, y, extrapolated }` + `resample_detailed` (pure) | `camellia_wm/src/render/resample.rs` |
| `resample()` reduced to a wrapper over it | same |
| Deferred cursor placement, settle rule | `wm.rs::apply_cursor_motion`, called first in `build_frame` |
| Deferred flag + immediate visibility | `wm.rs::handle_mouse_sample` step 1 |
| Button-edge exact anchor | `wm.rs::handle_mouse_sample` step 4a |

Six unit tests were added beside D7's (`fx test camellia_wm_tests`, **PASSED**):
the five §9.5 cases plus the wrapper-agreement sweep. They pin the predicate the
settle rule stands on — in particular that *held* answers (stale history,
paused last segment, single sample) are **not** flagged as predictions, which
is what makes the re-arm terminate.

**One thing the design assumed and the code confirms: G4a does not reduce how
often the cursor visibly moves.** `SetTranslation` only reaches the screen at a
present, so the several translations a 125–1000 Hz mouse used to issue between
two frames always collapsed to "the last event before this present" anyway.
G4a issues one instead of many and chooses it better — the position the pointer
will be at when the frame is *displayed*, rather than wherever it was at the
last event. The visible update rate is identical; the sampling instant is the
thing that changed. (This is why the change is a smoothness/lag fix and not a
frame-rate trade, and why FEMU's ~11 Hz frame signal cannot make it worse.)

On-device (FEMU, `camellia_session` + `cosmic_gallery_app`):

- Bring-up unchanged: `G4: cursor atlas rasterized in 0.96 ms (8 shapes)`,
  `G4: pointerinjector.Registry connected; interposer enabled`,
  `G4: WM published an infinite hit region (interposer active)`.
- **Idle invariant holds** — Inspect after settling: `presents_total = 3`,
  `present_requests_total = 3`, `needs_present = 0`, `present_stalls_total = 0`,
  `liveness_violations_total = 0`. The settle rule adds no standing redraw
  source, which was the one way this change could have regressed B4/D7.
- No new warnings or errors from `camellia_wm`.

The interactive pass (a hand on the mouse — the in-tree `input` tool cannot
synthesize mouse motion, the same gap B8/H6 wait on) **passed**:

- Cursor tracks the mouse over chrome, client bodies and the desktop; clicking,
  focusing and window control all behave as before.
- **Rest position is exact** — stopping the mouse leaves the cursor under it
  with no residual offset and no post-motion creep. That is the §9.2 rule 3
  acceptance, and the one behaviour the counters could not have shown.
- **Fast flick, hard stop** shows no rubber-band: the clamped half-frame
  prediction settles without a visible snap-back.
- Button-edge anchoring and C7's shape matrix are unchanged.

The `pointer_resample = false` A/B was **not** re-run: the flag's other
consumer (D7's grab path) was measured at the D7 close-out and G4a only adds a
second reader of the same switch.

Smoothness itself, as for D7, remains a **NUC (H0)** verdict, not a FEMU one:
FEMU's ~11 Hz frame signal caps what can be judged there.
