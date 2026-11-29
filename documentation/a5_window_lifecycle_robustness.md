# Design Document: A5 — Window-lifecycle Robustness

This document defines the architecture and design for the robust window lifecycle management and focus handoff mechanisms in `camellia_wm`.

## 1. Goals & Non-Goals

### Goals
- Centralize window/tile teardown to avoid memory, listener, and Scenic viewport/transform leaks.
- Eliminate pointer grab race conditions (`Tile not found` errors) by automatically canceling/resetting any active move or resize grab if the target window dies or is dismissed.
- Gracefully hand over keyboard/pointer focus to a remaining window (survivor) when the focused window is closed.
- If no windows remain on screen, hand focus back to the window manager's own view to prevent keyboard-dead states.
- Classify benign race conditions (e.g., duplicate client dismiss or died messages) at the `info` log level rather than triggering false error alarms.

### Non-Goals
- Support multi-user/multi-seat concurrent focus.
- Restore layout configurations from crashed components (covered under window state restore A3.5).

## 2. Architecture & Topology

The window manager (`camellia_wm`) manages the `Workspace` (which holds tiling and floating layouts) and handles communication with Scenic Flatland.
Teardown events can originate from:
1. The client requesting a dismiss (`ViewControllerRequest::Dismiss`).
2. The client dying / disconnecting (channel closure on `ChildViewWatcher` or `ViewController`).
3. The WM dismissing the client directly (e.g., user clicking the close button on the window chrome).

With the new architecture, all window deletion and teardown paths are unified through a single `remove_tile` helper method:

```
                  +--------------------------------+
                  | Teardown Trigger               |
                  | (Dismiss / ClientDied / Chrome) |
                  +--------------------------------+
                                  |
                                  v
                       +----------------------+
                       |  wm::remove_tile()   |
                       +----------------------+
                                  |
            +---------------------+---------------------+
            |                     |                     |
            v                     v                     v
  +------------------+  +------------------+  +-------------------+
  |  Self.tiles.rm   |  | Self.grab.end()  |  | Self.model.remove |
  |  & release VMOs  |  | (if target matches)| | & focus handoff   |
  +------------------+  +------------------+  +-------------------+
                                                        |
                                                        v
                                             +--------------------+
                                             | Scenic focus request|
                                             | - Survivor OR WM   |
                                             +--------------------+
```

### Centralized `remove_tile` Flow:
1. **Remove Tile Entry**: Remove the `ChildView` from the `self.tiles` map.
2. **Keyboard Listener Cleanup**: If the tile's `ViewRef` was resolved, remove its entry from `self.client_listeners` by KOID.
3. **Active Grab Guard**: If the `self.grab` target is equal to the removed `TileId`, end the grab immediately (`self.grab.end()`). This prevents pointer moves from operating on a dead/missing tile.
4. **Layout Removal**: Remove the tile from the workspace `Workspace::remove` and update on-screen positions via `layout_tiles()`.
5. **Scenic Resource Release**: Release the Flatland viewport and transform nodes.
6. **Focus Handoff**: If the closed tile was the one currently holding focus:
   - If there is a survivor window (now focused in `self.model`), request Scenic focus for it.
   - If no windows remain, request Scenic focus for the WM's own `wm_view_ref`.
7. **Present**: Queue a Flatland present credit-gated frame update.

## 3. API & Protocol (FIDL) Design

No new FIDL protocols are defined. We use the existing:
- `fuchsia.ui.composition.Flatland` for releasing viewports/transforms.
- `fuchsia.ui.views.Focuser` to issue Scenic focus requests.
- `fuchsia.element.ViewController` to handle client dismiss.

## 4. Performance Impact Assessment

- **Focus Handoff Overhead:** Duplicate view reference operations and Scenic `RequestFocus` calls only happen once per window closure.
- **Benign Races Logs:** Reducing log severity to `info!` avoids disk/memory write overhead associated with verbose error logging in crash-recovery test pipelines.

## 5. Security Threat Model & Sandboxing

No modifications to the sandboxing profile or component manifests are required. Focus handoff remains secure:
- The WM has the root Scenic focus authority.
- The interposer ensures keyboard inputs are forwarded securely to the active view.
- When no views are active, focus is returned to the WM root sandbox, preventing input leaks or deadlocks.
