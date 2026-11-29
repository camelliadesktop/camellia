# Design Document: A6 — Window-state model (minimize / maximize / fullscreen / restore + edge-snap)

This document defines the architecture and design for the window-state model in
`camellia_wm`. It implements ROADMAP task **A6** and is the foundation that D2
(minimize animation) and E0 (state exposure over `camellia.window`) build on.

## 1. Goals & Non-Goals

### Goals

- Model four window states on top of the floating-first layer
  ([A2](a2_floating_first.md)):
  - **Maximize** — fill the work area (screen minus struts).
  - **Fullscreen** — fill the whole display (ignore struts).
  - **Minimize** — hide the window (Flatland transform off-screen) and remember
    its restore rect.
  - **Snap** — Win11-style edge tiling: `Mod+Left/Right` snaps the focused window
    to a screen **half**; pressing the same direction again cycles the fraction
    to a **third** and then **two-thirds** (`Mod+arrow+arrow` = third, per the
    roadmap). Snapping only resizes/moves the window — it does **not** enter the
    global BSP tiling mode.
- **Restore** returns a window to the *exact* rect it had before it left the
  Normal state.
- Drive all transitions from the keyboard (primary, keyboard-first UX) and, for
  snapping, from **drag-to-edge with a live preview** overlay (the "Win11-grade
  snap feel" quality bar).
- Let a cooperating app request an initial state via a
  `camellia:window_state` element annotation (`maximized` / `fullscreen`), the
  only app-facing channel available before E0 lands.

### Non-Goals

- The `camellia.window` **self-request** FIDL surface (an app asking the WM to
  fullscreen/minimize/restore itself at runtime). That is owned by ROADMAP
  **E0**; A6 only provides the WM-internal state machine E0 will expose and the
  static `camellia:window_state` annotation.
- Minimize **animation** (scale/fade to a target). That is ROADMAP **D2**; A6
  provides the hide/restore semantics D2 animates.
- Quarter-tile snapping and multi-monitor snap targets (single work area only;
  multi-display is ROADMAP G2).
- State transitions for **tiled** windows. Window states are floating-first
  constructs; in the opt-in global tiling mode (`Mod+Space`) the BSP engine owns
  geometry and state keybinds are no-ops (documented below).
- Persisting the *state label* across runs. Only the restore geometry is
  persisted (via the existing `/data/window_states.json` path, A3.5); a window
  reopens Normal at its restore rect.

## 2. Architecture & Topology

All logic lives in the compositor, `camellia_wm`. Following the project's
"pure, unit-tested model; Fuchsia only in the driver" split, the state machine
and all geometry math are a new Fuchsia-free module in the layout engine; the
Flatland/FIDL side (hiding minimized viewports, drawing the snap preview,
focus) stays in `wm.rs` / `viewport.rs` / `chrome.rs`.

```
                       keyboard.rs                     wm.rs (Flatland driver)
   input3 KeyEvent ──▶ process_key_event ─▶ execute_action ─┐
                                                            │  layout_tiles():
   pointer drag  ────▶ PointerMove/Button ─▶ snap detect ───┤   - apply floating rects
                                                            │   - hide minimized viewports
                                                            │   - draw snap preview (chrome.rs)
                                                            ▼
                                    layout/workspace.rs  (pure model)
                                      states: HashMap<TileId, WindowState>
                                      restore_rects: HashMap<TileId, Rect>
                                      maximize/fullscreen/minimize/restore/snap
                                                            │
                                                            ▼
                                    layout/states.rs  (pure geometry math)
                                      WindowState, SnapEdge, SnapFraction
                                      snap_rect(area, edge, fraction)
```

### 2.1 Where state lives

`Workspace` (`layout/workspace.rs`) gains two maps:

- `states: HashMap<TileId, WindowState>` — a window not present is `Normal`.
- `restore_rects: HashMap<TileId, Rect>` — the floating rect to return to.

The window's **actual** geometry continues to live in the existing
`FloatingLayout` rect. A managed state simply overwrites that rect with a
computed target (maximized/fullscreen/snapped); `arrange` / `layout_tiles` /
`chrome` read the floating rect unchanged. This keeps the change small and means
the whole render path needs no new geometry source. Minimize is the one state
that also removes the window from `arrange` / `leaves` / `windows_for_hit`.

### 2.2 The restore rule (keeps "restore returns the exact prior rect" crisp)

`restore_rects[id]` is captured **only** on a transition *out of* `Normal`, and
cleared on the transition back *to* `Normal`. Transitions *between* managed
states (Maximized → Snapped, Snapped fraction cycling, any → Minimized) never
overwrite it. Therefore:

- Normal → Maximized captures the small rect; Restore returns exactly it.
- Maximized → Snapped(Left, Half) keeps the original small rect as the restore
  target; the snapped rect is computed from the work area, not from restore.
- Snapped(Left, Half) → Snapped(Left, Third) is a fraction cycle: same restore
  rect, new computed rect.

**Simplification (documented):** Minimize does not stack the pre-minimize
*state*; a maximized-then-minimized window restores to its Normal rect. Restoring
still yields the exact prior Normal geometry, satisfying the acceptance
criterion; layering minimize over other states is deferred to D2/E0 if needed.

### 2.3 Minimize hide + restore-last

Minimized windows are hidden by translating their Flatland viewport transform
off-screen (reusing the existing `(-9999, -9999)` convention) and are filtered
out of `arrange` / `leaves` / `windows_for_hit`, so they draw no chrome and take
no pointer hits. Focus moves to a survivor (mirroring `remove`'s focus logic).

Because Camellia has no dock/taskbar yet (that is ROADMAP E3), a hidden window
cannot be clicked to restore. The WM keeps a **minimize order stack**
(`Vec<TileId>`); `Mod+Shift+M` (`restore_last`) pops the most-recently-minimized
window still minimized, restores it, and focuses it. When the dock lands it will
drive the same `restore(id)` path.

### 2.4 Drag-to-edge snap with preview

During an active title-bar **move grab** (`grabs.rs` `Grab::Move`), `wm.rs`
computes a candidate snap zone from the pointer position:

- pointer within `SNAP_EDGE_PX` of the **top** → Maximize preview,
- within `SNAP_EDGE_PX` of the **left** / **right** → Snap Left / Right (half).

The candidate rect is stashed in `chrome_surface.snap_preview` and drawn as a
translucent accent rectangle on the next present. On pointer **release**, if a
snap zone is pending, the WM applies that state (via `enter_state`) instead of
committing the dragged rect, then clears the preview. Moving the pointer away
from every edge clears the preview and commits a normal move.

Starting a move/resize grab on a window already in a managed geometry state
(Maximized/Fullscreen/Snapped) first **restores it to Normal**, re-anchoring the
grab offset proportionally so the window snaps to its restore size under the
cursor without a visual jump (the Win11 "drag off the top to un-maximize"
gesture).

## 3. API & Protocol (FIDL) Design

**No new FIDL.** A6 deliberately stays within the four-protocol budget:

- **User-initiated** transitions come from `input3` keyboard events already
  routed to the WM (new entries in the TOML `[keybindings]` table and matching
  `Action` variants).
- **App-initiated initial state** rides the existing
  `fuchsia.element` annotation channel already delivered to
  `GraphicalPresenter.PresentView`: a cooperating app sets
  `camellia:window_state = "maximized" | "fullscreen"`. The WM parses it with a
  new `extract_initial_window_state(view_spec)` helper (sibling of the existing
  `extract_component_url`) and applies the state after inserting the tile.
- **Runtime** app self-requests (fullscreen a video player mid-run) are
  explicitly **out of scope** and reserved for `camellia.window` in E0.

### 3.1 New default keybindings (`camellia.toml`)

| Combo | Action | Behavior |
|---|---|---|
| `Mod+Up` | `maximize` | Toggle Maximized ↔ restore. |
| `Mod+Down` | `restore_or_minimize` | If managed (max/full/snap) → restore; if Normal → minimize. |
| `Mod+Left` | `snap_left` | Snap left; repeat cycles half → third → two-thirds. |
| `Mod+Right` | `snap_right` | Snap right; repeat cycles the fraction. |
| `Mod+F` | `fullscreen` | Toggle Fullscreen ↔ restore. |
| `Mod+Shift+M` | `restore_last` | Un-minimize + focus the most-recently minimized window. |

These use the previously-unbound arrow keys (focus walking stays on
`Mod+H/J/K/L`; the `Mod+R` resize sub-mode still intercepts arrows only while
active).

## 4. Performance Impact Assessment

- **Zero allocation on the hot path.** State transitions are `HashMap`
  insert/remove on small `Copy` enums plus integer rect math; no per-frame or
  per-input-event heap traffic. Snap-edge detection during a drag is a handful
  of integer comparisons per `PointerMove`.
- **Composite, don't repaint, where possible.** Minimize hides via a Flatland
  `SetTranslation` (GPU transform), not a repaint. Maximize/fullscreen/snap do
  change the child viewport `logical_size` (one `set_viewport_properties` +
  `set_translation` per transition) — a single, deliberate, non-storm resize
  routed through the existing credit-gated `queue_present`, unlike the throttled
  interactive-resize path (A1). The snap **preview** is a single extra
  `fill_rect` into the already-redrawn chrome pixmap (no new buffer).
- **No new IPC.** No new channels or protocols; transitions reuse the existing
  Flatland session and the one `queue_present` coalescer.

## 5. Security Threat Model & Sandboxing

- **No manifest change.** A6 adds no capabilities. User transitions arrive on
  the `fuchsia.ui.input3.Keyboard` the WM already exposes; the app-facing
  `camellia:window_state` rides the `fuchsia.element` annotation channel already
  routed to the WM's `GraphicalPresenter`.
- **Least privilege preserved.** The state machine is WM-internal; an app can
  only *suggest* an initial state via a free-form annotation the WM validates
  (unknown values are ignored). Apps cannot enumerate or control other windows —
  that privileged surface is reserved for E0's shell-only routing.
- **Input isolation unchanged.** The WM remains the Scenic focus owner and
  keyboard interposer; minimized windows lose focus to a survivor, so a hidden
  window never silently retains keyboard input.

## 6. Testing Strategy

Pure-model unit tests (`fx test camellia_wm_tests`, off-device) cover:

- `snap_rect` geometry for every edge × fraction, including that Left/third and
  Right/two-thirds tile the work area exactly.
- `SnapFraction::next` cycles half → third → two-thirds → half.
- Restore returns the exact pre-transition rect after maximize, fullscreen, and
  snap (including after a fraction cycle and a state-to-state hop).
- Minimize hides the window from `arrange` / `leaves`, moves focus to a
  survivor, and `restore` re-shows it at its prior rect with focus.
- The restore-capture rule: capture only from Normal; preserve across managed
  hops.
- `Action::parse` for the new actions and `extract_initial_window_state`
  annotation parsing.

On-device (FEMU) verification checklist is added to `camellia_wm/README.md`:
`Mod+Up/Down/Left/Right/F` and `Mod+Shift+M` cycle states; drag a floating title
bar to a screen edge to see the snap preview and drop to snap.
