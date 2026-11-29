# Design Document: A2 — Floating-first placement model

This document defines the architecture and design for the floating-first window placement model in `camellia_wm`.

## 1. Goals & Non-Goals

### Goals
- New views presented to the window manager open in **Floating** mode by default.
- Choose a sensible default size (60% of the work area/screen dimensions) and cascade placement coordinates.
- Prevent newly opened windows from going off-screen by clamping them to the work area.
- Tiling mode becomes an opt-in toggle (via `Mod+Space`).

### Non-Goals
- Handle client-requested preferred sizes or aspect ratio constraints (this is deferred to Task A3).
- Implement workspaces or struts (this is handled in Epic A9 and other tasks).

## 2. Architecture & Topology

The compositor (`camellia_wm`) holds a hybrid tiling + floating model (`Workspace` struct).
Currently, when a new client view provider registers a view (via `GraphicalPresenterPresentView` in `wm.rs`), the window manager inserts it into the workspace model via `Workspace::insert`.
With A2, we change the default insert policy:
- `Workspace::insert` takes `bounds: Rect` parameter (the screen work area).
- The default window mode is set to `WindowMode::Floating`.
- A cascaded placement is calculated relative to the number of existing floating windows, wrapping when exceeding screen width/height, and clamped fully within the bounds.

### Cascade Placement Logic
For a screen bounds `bounds`:
1. Calculate default size:
   - `w = (bounds.w * 60%)` bounded by a minimum of 320.
   - `h = (bounds.h * 60%)` bounded by a minimum of 240.
2. Calculate offset using the current count of floating windows (`num_floating`):
   - `offset_x = 50 + (num_floating * 30)`
   - `offset_y = 50 + (num_floating * 30)`
3. Wrap position inside screen using modulo:
   - `max_offset_x = bounds.w - w` (minimum 50)
   - `max_offset_y = bounds.h - h` (minimum 50)
   - `x = bounds.x + (offset_x % max_offset_x)`
   - `y = bounds.y + (offset_y % max_offset_y)`
4. Clamp the resulting `Rect` to `bounds`.

```
+-------------------------------------------------+
| bounds (screen)                                 |
|   +-----------------------+                     |
|   | Window 0 (cascade 0)  |                     |
|   |                       |                     |
|   +-----------------------+                     |
|         +-----------------------+               |
|         | Window 1 (cascade 1)  |               |
|         |                       |               |
|         +-----------------------+               |
+-------------------------------------------------+
```

## 3. API & Protocol (FIDL) Design

No new FIDL protocols are required. The keybindings (Mod+Space) handle toggling the window state using `Workspace::toggle_float`, which swaps the window between the tiling BSP tree and the floating layer.

## 4. Performance Impact Assessment

- **Zero Allocation overhead**: The cascade calculation uses simple coordinate math and has no heap allocations.
- **Zero rendering overhead**: The placement is translated directly to Scenic Flatland transforms, requiring no CPU repaint.
