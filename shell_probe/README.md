# `camellia_shell_probe` *(development probe)*

> **Status: Development probe** — non-eager session child, not user-facing.

The first client of the privileged half of `camellia.window` (ROADMAP **E0**),
and the harness for developing the shell fleet (E2 panel, E3 dock, F applets)
against a live window manager.

It exists because `WindowManager` is a **shell** capability: `#elements` is
never offered it, by construction, so anything that consumes it has to be a
session child. That makes this probe the right shape for E2/E3 to grow from
rather than a throwaway test binary.

## What it does

Holds **two** `WindowManager` connections — windows and workspaces, the
panel + dock shape — logs every snapshot, and, a couple of snapshots in,
calls `Activate` **once** on the bottom-most window so the dock-click path is
visible on screen.

> That one-shot `Activate` is deliberate but surprising if you start the probe
> while working on something else: a window will raise itself. Everything else
> is read-only.

## Running it

It is a **non-eager** session child — nothing starts it during normal
operation.

```
ffx component start core/session-manager/session:session/camellia_shell_probe
ffx log --filter camellia_shell_probe
```

Stop it with `ffx component stop <same moniker>`.

## Reading the output

```
WatchWindows #1: 3 window(s)
  id=Some(1) app_id=Some("org.camelliadesktop.CosmicGallery") state=Some(Normal) workspace=Some(0) focused=Some(false) ...
WatchWorkspaces: count=Some(4) active=Some(0) occupancy=Some([3, 0, 0, 0])
```

Invariants worth knowing, so a regression is obvious:

- Windows are **bottom-to-top**, and the focused window sorts **last** (A7
  raise-on-focus).
- Exactly **one** `focused=Some(true)` per snapshot — and **none** when the
  active workspace is empty, since focus is workspace-scoped.
- Window ids are stable for a window's whole life and never reused.
- **Silence is correct.** The `Watch*` calls are hanging gets: an idle desktop
  produces no output at all. Switching between two *empty* workspaces should
  wake the workspace watcher but **not** the window watcher — the window
  snapshot genuinely has not changed. A steadily growing log while nothing
  happens means change detection has regressed.

Full protocol and close-out:
[`documentation/e0_camellia_window_fidl.md`](../documentation/e0_camellia_window_fidl.md).
