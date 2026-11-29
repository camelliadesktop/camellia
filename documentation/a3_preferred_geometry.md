# Design & Architecture - Task A3: Preferred Geometry Registry

This document details the design and architecture for Task A3 (Honoring preferred size/aspect ratio via a custom geometry registry protocol).

## Goals & Non-Goals

### Goals
- Allow client applications using the `winit_fuchsia_runtime` / `libcosmic` toolkit to request initial sizes dynamically.
- Implement a discoverable registry protocol `camellia.window.WindowGeometryRegistry` that links view instances via their `ViewRef` kernel object ID (`koid`) to their requested size.
- Apply unique geometries to test components: `cosmic_hello_app` (square 400x400) and `cosmic_gallery_app` (phone vertical 360x720) without hardcoding component URL resizing rules in the window manager (`camellia_wm`).
- Eliminate timing races between the asynchronous window manager layout registration and Scenic view creation.

### Non-Goals
- Bypassing standard Fuchsia component presentation model (`fuchsia.ui.app.ViewProvider`).
- Dynamically resizing views on the fly after initial window mapping (this protocol handles initial placement/geometries).
- Multi-window layout topology.

## Architecture & Topology

The topology maintains standard orchestration:

```
+------------------+                   +--------------------+
|  element_manager |                   |    camellia_wm     |
+--------+---------+                   +---------+----------+
         |                                       ^
         | (CreateView2)                         | (RegisterPreferredGeometry)
         v                                       |
+--------+---------+                   +---------+----------+
|  Client Component|<------------------|   winit Backend    |
|   (ViewProvider) |                   |  (on_window_created|
+------------------+                   +--------------------+
```

1. **Orchestration**: `element_manager` commands the element to launch via `fuchsia.ui.app.ViewProvider`.
2. **Window Creation**: The application initializes. `libcosmic` creates a winit window, passing preferred size attributes (`Settings.size`).
3. **Winit Callback**: The `winit-fuchsia` backend intercepts window creation and triggers a new callback `on_window_created(WindowId, PhysicalSize<u32>)`.
4. **Registry Dispatch**: `winit_fuchsia_runtime` catches the callback, retrieves the view's `view_ref_koid`, and connects asynchronously to `camellia.window.WindowGeometryRegistry` (served by `camellia_wm`) to publish the size.
5. **Compositing**: `camellia_wm` matches the koid to the active `TileId` and resizes/re-lays out the window.

## API & Protocol (FIDL) Design

We define a new discoverable protocol in the `camellia.window` library:

```fidl
library camellia.window;

@discoverable
closed protocol WindowGeometryRegistry {
    strict RegisterPreferredGeometry(struct {
        view_ref_koid uint64;
        width uint32;
        height uint32;
    }) -> ();
};
```

This protocol is exposed by the window manager and offered to client components in `#elements` transient collection.

## Performance Impact Assessment

- **Memory Allocation**: Zero allocations on the input or hot rendering path. The geometry registration is called exactly once per window lifecycle on startup.
- **IPC Frequency**: A single Zircon channel request and method invocation per window.
- **Resource Footprint**: The WM holds a tiny lookup table (`pending_geometries`) to prevent startup races, which is instantly cleaned up once the `ViewRef` matches.

## Security Threat Model & Sandboxing

- **Least Privilege**: Only the minimal `WindowGeometryRegistry` interface is offered to client elements under `#elements`. The highly privileged interfaces (workspace list, close/raise, struts) remain isolated and offered only to shell components.
- **Input Isolation**: Client views remain isolated inside their Flatland sub-viewports. They cannot inspect or intercept event streams or layouts of other windows.

## Interaction with Window State Persistence

- **Saved State Override**: To preserve user window customizations, if a component has a saved window state (dimensions and coordinates) persisted in `/data/window_states.json`, the window manager restores the saved state on presentation and ignores any startup preferred size requests.
- **Tiling Mode Interaction**: If the window manager is currently in global tiling mode (toggled via `Mod+Space`), all window state persistence (writing/reading from `/data/window_states.json`) is bypassed. Newly launched windows are automatically tiled, and any incoming preferred size requests are cached in memory under the window's pre-tile state. When exiting tiling mode, these cached geometries are restored, and the windows are serialized back to `/data/window_states.json`.
- **Anti-Overlapping**: Restored window positions are checked for collisions with existing windows and shifted iteratively by 30 pixels horizontally and vertically to prevent exact overlays.
