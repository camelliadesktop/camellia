# Design Document: A7 — Stacking order & raise policy (baseline)

This document defines the architecture and design for the stacking-order (z-order)
and raise policy in `camellia_wm`. It implements the **baseline** slice of ROADMAP
task **A7** and establishes the layer-band model that Epic E (shell surfaces) and
E0 (`camellia.window` `ActivateSelf`) build on.

## 1. Goals & Non-Goals

### Goals

- Define an explicit, deterministic **z-order** for a floating-first desktop as a
  small stack of **layer bands** (bottom-to-top):

  ```
  Background  <  Bottom  <  App  <  Top  <  Overlay
  ```

  App windows (both floating and, in the opt-in tiling mode, tiled) live in the
  **App** band. The four remaining bands are reserved for shell surfaces — the
  wlr-layer-shell analog (SHELL_ARCHITECTURE.md §3b/§3d) that Epic E slots into.
  The load-bearing property: **a shell surface in `Top`/`Overlay` always renders
  above every App window, and a shell surface in `Background`/`Bottom` always
  renders below every App window — regardless of raise.**
- **Raise-on-focus, band-scoped.** Focusing a floating window raises it to the top
  of its own band (highest intra-band z). Raise can never lift an App window above
  a `Top` shell surface, nor below a `Bottom` one, because raise only reorders
  within a band.
- **Chrome-click raise (baseline).** Clicking a window's WM-owned chrome (title
  bar / border — the only pixels the WM can observe a pointer over, per the
  constraints below) focuses and raises it. This is already wired through
  `focus_tile_by_id` → `Workspace::focus`; A7 formalizes and tests the policy.
- Keep the model **pure and unit-tested off-device** (the layout-engine
  discipline: pure model, Fuchsia only in the `wm.rs` driver).

### Non-Goals (explicitly deferred / gated)

- **Cooperative body-click-to-raise (E0-gated).** "Click anywhere in a window's
  body to raise it" cannot be observed by the WM: mouse dispatch is
  hover/top-hit-only (`fuchsia.ui.pointer/mouse.fidl`) and the `LocalHit`
  augmentation is touch-only/a11y-scoped (ROADMAP "Constraints"; SHELL_ARCHITECTURE
  §3d). For libcosmic apps this arrives cooperatively when
  `winit_fuchsia_runtime` reports pointer-down to the WM via `camellia.window`
  `ActivateSelf` (**ROADMAP E0**). Third-party/foreign apps (Chromium
  `web_instance`, non-runtime elements) will still only raise on clicking WM-owned
  chrome. **Out of scope for A7.**
- **Universal pointer-raise (G4-gated).** If the WM-root pointer interposer proves
  out (**ROADMAP G4**), the WM sees every pointer event and body-click-raise
  becomes universal, making the E0 cooperative path redundant. **Out of scope for
  A7.**
- **Actually registering shell surfaces into the non-App bands.** That is shell-
  surface embedding (**ROADMAP E1**). A7 provides only the stacking model (the
  bands + the band-scoped sort + the per-window layer assignment) that E1 drives;
  no shell surface entity exists in the WM yet, exactly as A6 built the window-
  state machine that E0 will later expose.
- **Keyboard raise of a specific floating window.** There is no keybind to focus
  an arbitrary floating window by direction yet (focus-walk `Mod+H/J/K/L` is
  defined over the tiling grid); when such focus does land on a floating window it
  raises via the same `Workspace::focus` path. No new keybind in A7.

## 2. Constraints to design around (verified)

- **The WM cannot observe pointer events inside child views.** Scenic routes a
  pointer sample to the deepest view under the cursor; a click inside a child
  viewport goes to the child, never to the WM (SHELL_ARCHITECTURE.md §4; the WM's own
  `pointer.rs` only receives events over WM-owned chrome hit regions). So
  compositor-side "raise on any body click" is impossible today — hence the
  chrome-click baseline and the E0/G4 gating above.
- **Flatland draws children in attachment order.** There is no per-child z-index;
  the last-attached child is frontmost. `layout_tiles` therefore realizes z-order
  by detaching and re-attaching child viewports in bottom-to-top order. The model
  must hand `wm.rs` a total bottom-to-top ordering.

## 3. Architecture & Topology

All logic lives in the compositor, `camellia_wm`. Following the "pure, unit-tested
model; Fuchsia only in the driver" split:

```
                       keyboard.rs / pointer.rs            wm.rs (Flatland driver)
   chrome-click ──▶ hit_chrome → focus_tile_by_id ─┐
                                                    │  layout_tiles():
   focus-walk   ──▶ walk_focus → move_focus ────────┤   - arrange() → bottom-to-top vec
                                                    │   - detach+reattach children in
                                                    │     that order (global z-order)
                                                    ▼   - park off-screen tiles
                                    layout/workspace.rs  (pure model)
                                      layers: HashMap<TileId, Layer>   (absent = App)
                                      focus(id) → floating.raise(id)   (band-scoped)
                                      arrange(root) → Vec<Placement>   (globally ordered)
                                                    │
                                                    ▼
                                    layout/stacking.rs  (pure)
                                      Layer { Background, Bottom, App, Top, Overlay }
                                      Layer::rank() → 0..4
```

### 3.1 The layer-band model (`layout/stacking.rs`, new)

A new Fuchsia-free module defines:

```rust
pub enum Layer { Background, Bottom, App, Top, Overlay }
impl Layer { pub fn rank(self) -> u8 { /* 0..=4, ordered bottom-to-top */ } }
```

`Layer::rank` is the single source of truth for band ordering; a higher rank is
closer to the viewer. `Layer::parse` maps the wlr-layer-shell-style strings
(`"background" | "bottom" | "top" | "overlay"`) to a band for the future E1 shell-
surface registration path (mirrors A6's `states::parse_initial_state`); unknown
values yield `None`. It is unused by app windows today (they default to `App`) but
tested, so E1 wires it in without re-deriving the mapping.

### 3.2 Per-window layer + band-scoped arrange (`layout/workspace.rs`)

`Workspace` gains one map:

- `layers: HashMap<TileId, Layer>` — a window absent from the map is `App` (so the
  common case allocates nothing and every existing window is unaffected).

New surface: `set_layer(id, layer)` / `layer_of(id) -> Layer`. App windows never
call `set_layer`, so they stay in the `App` band; E1 will call it when it registers
a shell surface.

`arrange` is extended to produce a **globally** bottom-to-top-ordered vector across
bands. It builds the same per-window `Placement`s as before (tiled leaves first,
then floating ascending z — the existing within-App order), tags each with its
`Layer`, then performs a **stable** sort by `layer.rank()`. Stability preserves the
existing App-band order (tiled below floating, floating by z), while any
`Top`/`Overlay` window sorts after (above) every App window and any
`Background`/`Bottom` window sorts before (below) it. With no shell surfaces
registered, every window is `App`, the stable sort is a no-op, and the output is
**bit-for-bit identical to today** — a pure, additive change.

`Placement` gains a `layer: Layer` field so the driver (and future E1 chrome
suppression) can see each window's band; `z` keeps its existing meaning (intra-
floating stacking index), and the **vector order remains the authoritative bottom-
to-top paint/attach order**.

### 3.3 Raise is band-scoped by construction

Raise (`FloatingLayout::raise`, called from `Workspace::focus`) bumps a window's
intra-floating `z` to the maximum. Because `arrange` sorts by `(layer.rank(),
…intra-band order…)` with `rank` dominating, a raised App window can never sort
above a `Top` shell surface or below a `Bottom` one. No extra clamping is needed;
the two-level ordering gives band-scoped raise for free. This is the deterministic
"shell always above app windows" guarantee, and it is what the unit tests pin.

### 3.4 Driver realization (`wm.rs::layout_tiles`)

`layout_tiles` already detaches and re-attaches every child viewport in
`placements` order whenever anything floats (Flatland attachment order == z-order).
A7 keeps that mechanism and simply relies on `arrange` now returning a globally
band-ordered vector, so re-attachment realizes the full band order. The reattach
is still gated on "there is something to reorder" (any floating window or any
non-`App` layer); a pure tiling grid keeps its insertion order with no churn, as
today. No change to chrome rasterization or hit-region publishing.

## 4. API & Protocol (FIDL) Design

**No new FIDL.** A7 baseline is entirely WM-internal model work:

- The layer bands are an internal `enum`; shell surfaces register into them via
  **E1** (well-known-URL config in v1) and the layer is promoted onto
  `camellia.window` in **E6**. A7 introduces neither.
- Raise is driven by existing inputs: the `input3` keyboard path
  (`focus_tile_by_id`) and WM-owned chrome pointer hits (`hit_chrome`), both
  already routed to the WM. The E0 `ActivateSelf` self-request (cooperative
  body-click-raise) is documented as the gated follow-up, not built here.

## 5. Performance Impact Assessment

- **Zero allocation on the hot path** for the common case. App windows never touch
  the `layers` map (absent = `App`), so no new heap traffic on insert/focus/raise.
- **arrange sort is O(n log n)** on the window count (a handful of windows), on the
  same path that already clones the floating vector; negligible, and a no-op
  reorder when all windows are `App`.
- **Composite, don't repaint.** Raise/reorder is realized as Flatland
  detach/attach transform-graph edits (GPU compositing), not a CPU re-rasterization
  of window content — consistent with the "composite, don't repaint" principle.
- **No new IPC.** No new channels or protocols.

## 6. Security Threat Model & Sandboxing

- **No manifest change, no new capability.** A7 adds no routes. Raise is triggered
  by keyboard/chrome input the WM already owns.
- **Least privilege preserved.** The layer bands are WM-internal. When E1/E6 expose
  shell-surface registration, that privileged surface routes only to shell
  components (never `#elements`) — the routing hygiene called out in
  SHELL_ARCHITECTURE §3f. A7 introduces no app-facing control of stacking; an app
  cannot place itself in a shell band or raise another window.
- **Input isolation unchanged.** The WM stays the Scenic focus owner; raising a
  window on chrome-click also requests Scenic focus to that tile through the
  existing `focus_tile_by_id` path.

## 7. Testing Strategy

Pure-model unit tests (`fx test camellia_wm_tests`, off-device):

`layout/stacking.rs`:
- `Layer::rank` orders `Background < Bottom < App < Top < Overlay`.
- `Layer::parse` accepts the four wlr-style names (case-insensitive) and rejects
  unknown values / `"app"`.

`layout/workspace.rs`:
- Default layer is `App`; `set_layer`/`layer_of` round-trip.
- With all windows `App`, `arrange` output is unchanged (tiled-then-floating, focus
  flag) — the additive-change guarantee.
- A window placed in `Top` sorts **above** every App window in `arrange`, and a
  `Background` window sorts **below** every App window.
- **Band-scoped raise:** raising an App floating window does **not** move it above a
  `Top` window (the shell-always-on-top guarantee under an explicit raise).
- Raising an App floating window still reorders it above other **App** floating
  windows (chrome-click/focus raise still works within the band).

On-device (FEMU) verification is added to `camellia_wm/README.md`: click an
occluded floating window's title bar and confirm it comes to the front and takes
keyboard focus; overlapping windows stack deterministically. (Shell-band
occlusion is verified with E1 when a real shell surface exists.)

## Addendum (2026-08-22) — universal click-to-raise landed with G4

A7 shipped with raise-on-click limited to **WM-owned chrome**, because the
compositor could not observe pointer events inside child views. That gap is
closed. **G4**'s pointer interposer gives the WM an infinite Scenic hit region
and the whole mouse stream, so it resolves the pointer-down target itself and
raises **before** re-injecting the event into the client
(`render::injection::Routing::raise` -> `wm::handle_mouse_sample`).

Three properties this buys, none of which the cooperative path could:

- **Universal** — it works for clients that will never speak `camellia.window`
  (verified on FEMU with a carnelian example). This was the acceptance E0 could
  not satisfy.
- **Unforgeable** — the raise comes from an event the WM observed, not from a
  request an app can send whenever it likes.
- **Correctly ordered** — the restack happens before the app sees the click,
  rather than a round-trip later.

Raise remains **band-scoped** exactly as specified here: a body click brings a
window to the top of its own layer band and never above a `Top` shell surface.
Touch is not interposed, so a touch tap still raises only via chrome or the
`ActivateSelf` verb.

Details: [g4_wm_cursor.md](g4_wm_cursor.md) §8.3.
