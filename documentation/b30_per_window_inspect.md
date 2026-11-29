# B30 — Per-window Inspect nodes

Status: **done 2026-09-26** -- unit test + FEMU check green (see §5). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B30. Small change; one doc.

## 1. The defect

Every `WindowRuntime` built its five Inspect nodes — `present_pipeline`,
`buffer_pool`, `damage`, `envelope`, `visibility` — directly under the
component's Inspect **root**. A8 phase 1 passed `inspector.root()` in and
promised a `root/windows/<koid>` layout for phase 2; it never happened. So as
soon as an application had a second toplevel, a popup, or (for the panel) an
applet popup, the root held duplicate siblings with the same names, and any
selector — `ffx inspect`, a QA script, B8, H6 — read whichever the tool
happened to pick.

## 2. Design

```
root/
  windows/
    <koid>/
      role = "window" | "shell_surface" | "popup"
      present_pipeline/ ...
      buffer_pool/ ...
      damage/ ...
      envelope/ ...
      visibility/ ...
```

- `run_runtime` creates `root/windows` once, for the process's lifetime.
- `WindowRuntime::new` creates `windows/<koid>` and records `role` on it, then
  builds the five nodes under it exactly as before. It owns the node, so a
  window's subtree disappears when the window is torn down (close, A8 teardown,
  B27 failure).
- The koid is the node name because it is the one identifier every other log
  line and the window manager already use for the window.

**No mirror at the root.** The roadmap offered keeping the bootstrap window
mirrored at the root for existing tooling. Not done, by decision: a mirror is a
second set of properties written on every frame (the counters are updated per
present and per acquire), and it would keep an ambiguous path alive. There is
one Inspect subtree per window and nothing else.

**Tooling impact.** Nothing in-tree reads a client's root-level nodes: B8's
harness reads the **window manager's** `root/present_pipeline`, which is a
different component and unchanged. The documented `ffx inspect show ... | grep`
recipes still work, since they match property names; selectors that named
`root/present_pipeline` directly must now name `root/windows/*/present_pipeline`.

## 3. Tests

- `window_loop.rs`: the role names are stable (`WindowRole::as_str`), and the
  node name is the koid in decimal.
- The tree shape is checked on FEMU.

## 4. FEMU acceptance

`ffx inspect show cosmic_gallery` shows `root/windows/<koid>/` with
`role = "window"` and the five nodes; opening a dropdown adds a second
`windows/<koid>` with `role = "popup"`, and closing it removes that subtree. No
`present_pipeline` directly under `root`.

## 5. Close-out (2026-09-26)

- **Build:** clean, 0 clippy warnings; no fork change.
- **Unit test:** `window_loop::tests::window_roles_and_node_names_are_stable`;
  `fx test //src/camellia` 21/21.
- **FEMU:** `cosmic_gallery` shows one `root/windows/<koid>` subtree
  (`role = window`) with the five nodes and nothing directly under `root`;
  `cosmic_multi_window_app` with two toplevels shows two sibling
  `windows/<koid>` subtrees, each with its own counters -- the case that used
  to produce duplicate `present_pipeline` siblings.

### 5.1 How to read it

Name the component; `ffx inspect show` matches it:

```
ffx inspect show cosmic_gallery
ffx inspect show cosmic_multi_window_app
watch -n1 "ffx inspect show cosmic_gallery | grep -E 'presents_total|acquire_waits_total'"
```

A glob such as `'core/*/cosmic_gallery*'` does **not** match an application:
elements live at `core/session-manager/session:session/elements:<random id>`,
several levels below `core/`, and the id changes every launch. Shell surfaces
and applets are children of the window manager
(`.../camellia_wm/shell:camellia_panel`, `.../applets:clock`) and are found the
same way, by name (`ffx inspect show camellia_panel`).
