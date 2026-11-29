# Design Document: A9 — Workspaces model

This document defines the architecture and design for **workspaces** (virtual
desktops) in `camellia_wm`. It implements ROADMAP task **A9** and unblocks D5
(workspace/overview transitions) and F6 (the workspaces applet).

## 1. Goals & Non-Goals

### Goals

- **N workspaces**, count set from `/data/camellia.toml` (default 4). Each
  workspace is an independent window set with its own tiling + floating layout
  and its own focus.
- **Switch** the active workspace by keybind (`Mod+1`…`Mod+N`).
- **Move** the focused window to another workspace by keybind
  (`Mod+Shift+1`…`Mod+Shift+N`). **Since 2026-08-28 the move follows the
  window**: the active workspace switches with it and the moved window is
  focused on arrival. The original behaviour — move and stay put — was changed
  on operator report: a window sent somewhere invisible just vanishes, with
  nothing on screen to confirm it arrived or where, so the user had to switch
  and check by hand every time. One gesture, one visible result.
- **Windows retain geometry per workspace.** A window keeps its rect, mode
  (tiled/floating), and A6 window-state when moved, and each workspace's layout
  is untouched while it is inactive.
- **Composite, don't destroy.** Switching workspaces **translates inactive
  windows off-screen** (Flatland `SetTranslation`) and never releases their
  Flatland viewports/images — an inactive app keeps running and re-appears
  instantly (SHELL_ARCHITECTURE.md §6). This also sets up D5 to animate the
  switch as a transform slide.
- **Expose workspace state** for E0 (`camellia.window`) to reflect later:
  active index, count, and per-window workspace membership are queryable on the
  model.

### Non-Goals

- The `camellia.window` FIDL surface that *publishes* workspace state to a dock/
  applet — that is ROADMAP **E0**. A9 builds the WM-internal model E0 will
  expose; it adds no FIDL.
- Workspace **switch animation** (slide/zoom). That is ROADMAP **D5**; A9
  provides the instant show/hide D5 animates.
- Per-monitor workspaces / moving workspaces between displays (multi-display is
  ROADMAP **G2**).
- Persisting which workspace a window was on across runs. A3.5 persists window
  *geometry* keyed by app URL; restored windows open on the active workspace.
- Dynamic per-window "always on all workspaces" (sticky) windows. Shell surfaces
  (panel/dock) will be handled by the struts/shell-surface path (E1), not the
  workspace model.

## 2. Architecture & Topology

All logic lives in the compositor, `camellia_wm`, and — following the project's
"pure, unit-tested model; Fuchsia only in the driver" split — the multi-workspace
container is a new Fuchsia-free module in the layout engine.

```
        keyboard.rs                         wm.rs (Flatland driver)
  Mod+1..N   ─▶ execute_action ─▶ switch_workspace(i) ─┐
  Mod+Shift+1..N ─▶            ─▶ move_focused_to(i) ───┤ layout_tiles():
                                                        │  - arrange ACTIVE workspace
                                                        │  - park every tile NOT visible
                                                        │    (inactive workspaces + minimized)
                                                        ▼
                              layout/workspace_set.rs  (pure)
                                WorkspaceSet { workspaces: Vec<Workspace>, active }
                                  Deref/DerefMut ──▶ workspaces[active]
                                  switch_to / move_window_to / workspace_of
                                  remove & contains span ALL workspaces
                                                        │
                                                        ▼
                              layout/workspace.rs  (unchanged model, per workspace)
                                extract() / inject()  ← window transfer for move
```

### 2.1 `WorkspaceSet` — active-workspace transparency via `Deref`

`CamelliaWm.model` changes type from `Workspace` to **`WorkspaceSet`**, which
holds `Vec<Workspace>` plus the active index. It implements
`Deref`/`DerefMut` to `workspaces[active]`, so **every existing `self.model.*`
call (insert, arrange, focus, floating_rect, the A6 state methods, …) keeps
operating on the active workspace unchanged** — the ~30 call sites and the
`grabs.rs` `&mut Workspace` parameter need no edits (deref coercion handles the
grab). This keeps the diff focused on genuinely new workspace behavior.

Two operations are **overridden** on `WorkspaceSet` itself (inherent methods
shadow the deref'd ones) because they must span all workspaces:

- **`remove(id)`** — a client can die while on an *inactive* workspace, so
  removal searches every workspace.
- **`contains(id)`** — "is this tile already inserted anywhere?" gates the
  insert path; a moved-away tile must still count as present.
- **`set_gaps(inner, outer)`** — config applies to every workspace.

New multi-workspace methods: `active_index`, `count`, `set_count`, `switch_to`,
`move_window_to`, `workspace_of`, `active_window_ids`.

### 2.2 Switching — park what isn't visible

`layout_tiles` today arranges `self.model` (now the active workspace) and parks
minimized windows off-screen. A9 **generalizes the parking**: after arranging
the active workspace, it builds the set of on-screen ids from the placements and
parks **every** tile in `self.tiles` not in that set at `(-9999, -9999)`. That
one sweep covers (a) minimized windows in the active workspace and (b) *all*
windows belonging to inactive workspaces — no separate bookkeeping. Switching is
then just: change the active index, `layout_tiles` (shows the new active set,
parks the rest), redraw chrome, and move Scenic focus to the new active
workspace's focused window (or the WM root if it is empty).

Because viewports are only translated — never released — an inactive app is not
torn down; it keeps its buffers and, per B10/A10, idles to 0 fps while hidden.

### 2.3 Moving a window between workspaces

`Workspace::extract(id) -> Option<ExtractedWindow>` pulls a window (its mode,
floating rect, A6 state, and restore rect) out of a workspace, fixing up that
workspace's focus to a survivor. `Workspace::inject(ExtractedWindow)` re-adds it
to the target workspace preserving mode/geometry/state and focusing it there (so
it is focused when the user follows it). `WorkspaceSet::move_window_to(id, target)`
composes the two. After a move the window belongs to an inactive workspace, so
`layout_tiles` parks it automatically and active focus falls to a survivor —
behaviorally a "send away" that mirrors minimize's hide.

### 2.4 Config-driven count & reload

`WorkspacesConfig { count }` (default 4) is read from `camellia.toml`.
`set_count` grows the vector, and shrinks only *empty, non-active* trailing
workspaces (never dropping a workspace that owns windows or is active), so a live
`check_reload_config` can raise the count safely. The active index is clamped
into range.

## 3. API & Protocol (FIDL) Design

**No new FIDL.** A9 stays within the four-protocol budget:

- Switch / move are driven by existing `fuchsia.ui.input3` keyboard events via
  new TOML `[keybindings]` entries and matching `Action` variants
  (`workspace:N`, `move_to_workspace:N`, 1-indexed for users).
- Workspace **state exposure** is deferred to E0. A9 only adds the model
  accessors (`active_index`, `count`, `workspace_of`) E0 will read; the existing
  `fuchsia.session.window.Manager.List` continues to list the *active*
  workspace's windows (full cross-workspace enumeration lands with E0).

### 3.1 New default keybindings (`camellia.toml`)

| Combo | Action | Behavior |
|---|---|---|
| `Mod+1` … `Mod+4` | `workspace:N` | Switch to workspace N. |
| `Mod+Shift+1` … `Mod+Shift+4` | `move_to_workspace:N` | Move the focused window to workspace N (stays on current view). |

New `[workspaces]` section: `count = 4`. Switching to the current workspace, or
to an out-of-range index, is a no-op.

## 4. Performance Impact Assessment

- **Composite, don't repaint.** A switch is `SetTranslation` transform ops only
  (show the active set, park the rest) plus one chrome re-rasterize for the newly
  visible titlebars — no per-window buffer reallocation, no client resize. Routed
  through the existing credit-gated `queue_present`.
- **No allocation storms.** Switching/moving are `Vec`/`HashMap` operations on
  small structs; the parking sweep is a single pass over `self.tiles` doing one
  `set_translation` per hidden tile. No per-frame or per-input allocation.
- **Idle inactive workspaces.** Hidden apps are only translated off-screen, so
  (per B10/A10) they stop presenting and fall to 0 fps until shown again — no
  ongoing CPU cost for windows on other workspaces.
- **No new IPC.** Reuses the one Flatland session; no new channels or protocols.

## 5. Security Threat Model & Sandboxing

- **No manifest change, no new capability.** Switch/move ride the
  `fuchsia.ui.input3.Keyboard` the WM already owns; nothing new is routed.
- **Input isolation preserved.** The WM stays the Scenic focus owner. On a
  switch, focus moves to the newly active workspace's focused window (or the WM
  root); windows on inactive workspaces are off-screen and unfocused, so a hidden
  app cannot receive keyboard input. Pointer hit regions are only published for
  the active workspace's chrome.
- **Least privilege.** The workspace model is WM-internal; apps cannot enumerate
  or switch workspaces (that privileged surface is reserved for E0's shell-only
  routing).

## 6. Testing Strategy

Pure-model unit tests (`fx test camellia_wm_tests`, off-device) cover:

- `WorkspaceSet::new(n)` builds n workspaces; `active_index` starts at 0.
- Insert lands in the active workspace; `switch_to` changes which set `arrange`/
  `leaves` returns; each workspace retains its own windows and geometry.
- `contains` and `remove` span all workspaces (remove a window that lives on an
  inactive workspace).
- `move_window_to` transfers a window preserving its floating rect and A6 state,
  removes it from the source, focuses it in the target, and hands source focus to
  a survivor.
- `switch_to` is a no-op for the current/out-of-range index; focus follows the
  active workspace.
- `set_count` grows, and refuses to drop a non-empty or active workspace.
- `Action::parse` for `workspace:N` / `move_to_workspace:N` and
  `WorkspacesConfig` TOML deserialization.

On-device (FEMU) verification is added to `camellia_wm/README.md`: `Mod+1..4`
switches (windows appear/disappear, keeping their layout); `Mod+Shift+1..4` sends
the focused window to another workspace; switching back shows it unchanged.
