# A17 — One per-koid view registry

Status: **done 2026-09-27** -- unit tests + FEMU check green (see §5). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) A17.

## 1. The defects

The window manager learns about a client view by its `ViewRef` koid, often
**before** it can match the koid to a surface (the `ChildViewWatcher` race C1b
first met). It kept one side table per fact it might have to hold meanwhile,
each with its own bound and its own removal code:

| table | bound | removed when |
|---|---|---|
| `pending_titles` | 32, arbitrary eviction | the koid resolves to a window |
| `pending_decorations` | 32, arbitrary eviction | the koid resolves to a window |
| `pending_geometries` | **none** | the koid resolves to a **window** |
| `pending_shell_sizes` | 8 | the koid resolves to a shell surface |
| `scale_aware` | 32, then **refuses** | **never** |
| `client_listeners` | none | a **window** is removed |

Two real bugs and two slow leaks came out of that:

1. **Geometry misattribution.** The client runtime sends
   `RegisterPreferredGeometry` for every winit window, popups, toasts and shell
   surfaces included. When the koid matched no window, the WM fell back to "the
   single tile whose `ViewRef` has not resolved yet" (`pending.len() == 1`), so
   a toast or menu appearing during an application's first ~100 ms sized the
   new window to the popup.
2. **`scale_aware` saturation.** Every view that asks `WatchScale` at bootstrap
   was inserted and none was ever removed; after 32 views in a session new
   windows were not recorded as scale-aware (visible only under
   `content_mode = "flatland"`, where they would be scaled twice).
3. **`pending_geometries` grew** by one entry per popup, toast and shell
   surface for the life of the session.
4. **`client_listeners` kept a dead proxy** per shell-surface relaunch (only
   window removal dropped one).

Plus: `toplevel_counts` kept a zero entry per application that ever spawned a
toplevel.

## 2. Design

### 2.1 `view_registry.rs` (pure)

One record per koid the WM has heard from:

```rust
struct Record {
    parked: Parked,     // geometry, title, decorations, shell size
    scale_aware: bool,
    resolved: bool,     // matched to a live window, popup or shell surface
    seq: u64,           // first contact, for eviction order
}
```

- **`park_*`** records a fact for a koid that has not resolved.
- **`resolve(koid) -> Parked`** marks the record live and hands its parked facts
  to whichever surface the koid turned out to be. A window applies them; a
  popup discards them; a shell surface takes its size.
- **`declare_scale_aware` / `is_scale_aware`** -- the G1 flag, on the same
  record.
- **`forget(koid)`** removes the record. Called from **one** WM method,
  `forget_view`, which also drops the keyboard listener, and which the three
  teardown paths call: window removal, popup destruction, shell-surface
  release.
- **Bound:** only *unresolved* records are capped (64); when full, the
  **oldest** unresolved record is evicted (deterministic, unlike the old
  `HashMap::keys().next()`). A resolved record lives exactly as long as its
  view, so the live set needs no cap -- it is bounded by the windows, popups
  and shell surfaces that exist.

### 2.2 Geometry

- The `pending.len() == 1` fallback is **deleted**. Parking plus
  apply-on-resolve (`ReceivedClientViewRef`) already covers the race it was
  written for, and it was the misattribution.
- **Client half:** `winit_fuchsia_runtime` registers a preferred geometry only
  for a **window** (the `WindowRole` B30 introduced is now stored on the
  `WindowRuntime`); a popup's size is its positioner's and a shell surface's is
  E1's.

### 2.3 `toplevel_counts`

A count that drops to zero is removed.

### 2.4 Inspect

`root/render/views_tracked` and `root/render/views_unresolved` (beside B12a's
`windows_detached`): after opening and closing many popups, `views_tracked`
returns to the number of live views and `views_unresolved` to ~0.

## 3. Tests

`view_registry.rs`: park-then-resolve hands every fact over once; resolve with
nothing parked is empty; forget removes the scale-aware flag (no saturation
after 1000 views); the unresolved cap evicts the oldest; a resolved record is
never evicted; parking for a resolved koid is refused (the caller applies it
directly).

## 4. FEMU acceptance

1. Open and close ~20 menus and toasts, then read
   `ffx inspect show core/session-manager/session:session/camellia_wm | grep views_`
   (the bare name `camellia_wm` is ambiguous: its children match too): `views_unresolved` back to ~0,
   `views_tracked` equal to the live views.
2. Launch an app while a toast is appearing (`notify-ctl` in a loop): the app
   opens at its own size.
3. Ordinary launches still get their preferred size, title and decorations
   (B8 goldens).

## 5. Close-out (2026-09-27)

- **Build:** clean, 0 clippy warnings; `fx test //src/camellia` 23/23 (6 new
  tests in `view_registry`).
- **FEMU:** after opening and closing menus and toasts, `views_tracked = 9`
  and `views_unresolved = 2` at rest; launching the gallery while toasts were
  arriving gave it its own size; ordinary launches, spawned toplevels,
  minimize/restore and close unchanged.

### 5.1 The two unresolved records were the applets

`views_unresolved = 2` matched the panel's two applets (the clock and the
notifications bell). An applet is a view the **panel** hosts, not the WM, so it
never resolves as a window, popup or shell surface, yet it declares scale
awareness at bootstrap -- leaving a record only the unresolved cap would ever
evict. Fixed the same day:

- `RegisterHostedSurface` now **resolves** the hosted view's record and
  `UnregisterHostedSurface` **forgets** it, so an applet's record lives exactly
  as long as its hosting.
- **A pre-existing leak found on the way:** `HostedSurfaces::remove_host` was
  written and unit-tested with A8 phase 4d but gated `#[cfg(test)]` and never
  called, so a panel that died left its applets' hosted entries behind (a dead
  host never sends `UnregisterHostedSurface`). `release_shell_surface` now calls
  it and forgets each hosted view.

**Verified on FEMU (2026-09-27, after a session restart):** `views_unresolved
= 0` at rest.
