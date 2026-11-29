# Design Document: A4 — TOML configuration (`/data/camellia.toml`)

This document defines the architecture and design for the configuration loading and reloading system in `camellia_wm`.

## 1. Goals & Non-Goals

### Goals
- Enable user-configured options (keybindings, gaps, struts, theme/appearance, dock contents, animations) via a simple, readable configuration format.
- Package a default template configuration at build time, and copy it to `/data/camellia.toml` at startup if it does not exist.
- Implement live reload of configuration on modification ("change-without-rebuild") dynamically and transparently when shortcuts are processed or layout changes.
- Add support for inner and outer layout gaps for tiled windows.
- Support configurable struts to reserve space for shell panels and docks.
- Support configurable modifier keys (e.g. standard Alt/Meta modifiers, or custom keys).

### Non-Goals
- Support watching system configuration over D-Bus/zbus or external settings services (that will be part of Tier 1 in task G3b).
- Define interactive keybinding customization interfaces inside the window manager itself.

## 2. Architecture & Topology

The window manager reads configuration at startup and caches the parameters in its state. To achieve "change-without-rebuild" dynamic updates, `camellia_wm` performs a lightweight file modification time check when processing key events or layouts.

```
                  +--------------------------------+
                  |   /pkg/data/camellia.toml      |
                  +--------------------------------+
                                   | Copies if missing
                                   v
                  +--------------------------------+
                  |      /data/camellia.toml       |
                  +--------------------------------+
                                   |
                          Reads & parses TOML
                                   v
+------------------+     KeyEvent     +----------------------+
| Keyboard Listener| ---------------> |      CamelliaWm      |
+------------------+                  | - Checks last_mod    |
                                      | - Reloads if newer   |
                                      +----------------------+
                                           |          |
                                  Updates  |          | Re-lays out
                                           v          v
                                     +----------+  +------------+
                                     |  Chrome  |  | Workspace  |
                                     |  Palette |  | Tiled Gaps |
                                     +----------+  +------------+
```

### Configurable Modifier Keys (mod_key)
The user can specify the `mod_key` parameter at the root level of the TOML config.
- **Standard Modifiers** (`"Mod"`, `"Alt"`, `"Meta"`, `"Ctrl"`): Directly matched against the keyboard modifier flags in the input events.
- **Custom Modifiers** (e.g. `"CapsLock"`): The window manager intercepts press/release events for the key to track its active state. Standalone presses of the custom modifier key are consumed by the window manager so they do not alter client application behavior (e.g. toggling Caps Lock inside a terminal). CapsLock did not work during FEMU testing.

### Layout Gaps Implementation
Inner and outer gaps are applied during window arrangement in `Workspace::arrange`.
For each tile, the window manager checks:
- If a tile boundary matches the outer screen/workspace boundary (minus struts), we subtract `outer_gap` from that boundary.
- If it is adjacent to another tile, we subtract `inner_gap / 2` (and `(inner_gap + 1) / 2` for the second tile to prevent rounding drifts) from that boundary.

### Struts Implementation
Struts are subtracted from the logical display size when computing `root_rect()`. This automatically constrains the tiled and floating layout boundaries to the remaining work area.

## 3. API & Protocol (FIDL) Design

No new FIDL protocols are required. `camellia_wm` reads directly from `/data/camellia.toml` in its own namespace. 
- The persistent storage capability `data` is provided via standard capability routing to `/data`.
- The `toml` crate (vendored as a dependency in the tree under `//third_party/rust_crates:toml`) is used to parse the file.
- The default static configuration is packaged as a resource target in `BUILD.gn` and deployed to `/pkg/data/camellia.toml`.

## 4. Performance Impact Assessment

- **File I/O**: File metadata check is highly efficient (less than 1ms). We only perform a full reload and parse of the TOML file if the modification timestamp has actually advanced, avoiding any performance degradation on the key input path.
- **Memory Allocation**: Dynamic configuration loading allocates memory only during configuration reload. Bounded configuration parsing is extremely cheap and has no impact on frame presentation times.
- **CPU Overhead**: Chrome re-rasterization and layout computation only fire if a configuration change is detected or if a key triggers a layout action.

## 5. Security Threat Model & Sandboxing

The component manifest (`camellia_wm.cml`) is updated to include comments explaining the rationale for requiring data storage. The capability routes remain secure:
- The `/data` capability is scoped and isolated to `camellia_wm`, preventing other components from reading or writing its private configuration unless explicitly allowed.
- Key combinations map strictly to actions defined within the window manager, avoiding injection or elevation risks.
