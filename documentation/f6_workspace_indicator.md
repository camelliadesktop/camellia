# F6: the workspace indicator

Status: **done** (2026-11-26; decisions in §4, close-out in §6). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic F, F6. Closes F6.

## 1. What F6 was, and what it is now

F6 was "app-list and workspaces applets". The **app list is not required**
(operator, 2026-11-26): the dock is the app list (E3), and no taskbar is
wanted. The **workspaces** half becomes a visual indicator in the panel --
part of the panel, not an applet (it needs `WindowManager`, which only
shell surfaces hold, and is not worth offering onward).

## 2. The indicator

Where the panel showed `2/4`, it shows one small rounded rectangle per
workspace, numbered:

| State | Look |
|---|---|
| **Current** | solid accent fill, the number in the accent's text colour |
| **Has visible windows** | a faint accent tint (30%), the number in the bar's text colour |
| **Empty** | no fill, the number dimmed (45%) |

- **Visible windows** are those not minimized. A workspace whose windows
  are all minimized shows as empty. The panel counts per workspace from
  `WatchWindows` (each window's state and workspace); the WM's
  `occupancy` counts minimized windows too, so it is not used.
- **A click** switches to that workspace (`WindowManager.SwitchWorkspace`).
- **The wheel** over the indicator steps to the next or previous workspace,
  stopping at the ends (no wrap).
- **Hovering** a rectangle for 600 ms shows a label under it: "Workspace 2
  -- 3 windows" ("1 window", "empty"). It is a popup, like the dock's, since
  the bar is too short to draw it in. It closes when the pointer leaves or
  on a press, and never opens over the system menu.

## 3. Pieces

- Runtime: `Request::SwitchWorkspace { index }`.
- Panel:
  - `src/workspaces.rs` (pure): each workspace's state from the active
    index and the windows, the label's text, the wheel's step.
  - The view, the hover timer and the label popup.
  - Inspect `root/workspaces`: `active`, `states` (e.g. `"current,
    occupied,empty,empty"`).

## 4. Decisions (operator, 2026-11-26)

1. The app list is not required; F6 closes with this indicator.
2. Current: accent fill; with windows: an accent tint; empty: a dimmed
   number, no fill.
3. Minimized windows do not count.
4. Click to switch; the wheel steps; a hover label names the workspace and
   its window count.

## 5. Tests

- Unit: the states (current wins; minimized ignored; windows on other
  workspaces), the label's text, the wheel at both ends.
- T3 `workspace_indicator`:
  - a window on workspace 1; the indicator reads `current,empty,...`;
  - a click on rectangle 2 switches (the WM's active workspace);
  - rectangle 1 is then `occupied`;
  - a golden of the indicator;
  - hovering shows the label (a popup open).

## 6. Close-out (2026-11-26)

As designed:
- the runtime's `Request::SwitchWorkspace`;
- the panel's `workspaces.rs`: `visible`, `looks`, `label`, `step`, and
  `index_at` -- which rectangle an x position falls on;
- the view, the label popup and Inspect `root/workspaces`;
- the panel now watches every window (`WatchWindows`).

Found:
1. **A press on a rectangle captures the pointer events after it**, and
   libcosmic's `mouse_area` (the fork's iced) hands an event to its
   content first and stops if the content captured it. A surrounding area
   for the hover and the wheel therefore went deaf after the first click.
   The hover and the wheel now come from the window's own pointer events
   (a subscription sees every event, captured or not), mapped onto the
   indicator's measured bounds with `index_at`. The rectangles keep their
   own clicks.
2. **Opening the label popup makes the toolkit report the pointer leaving
   the bar.** The wheel uses the last position the pointer moved to (the
   window manager sends a wheel only to the surface under the pointer); a
   leave still ends the hover.
3. The fork's `mouse_area` publishes `on_enter` twice, as it did
   `on_scroll` (F5). That is moot here (enter is not used), and recorded
   for anyone who uses it.

Tests:
- unit: the states, minimized windows ignored, the label's text, the
  wheel at both ends, `index_at`;
- T3 `workspace_indicator`:
  - the states before and after a click;
  - the hover label opens and closes;
  - the wheel clamps at the last workspace;
  - no golden: the indicator sits on the translucent bar, whose shade
    varies with what earlier scenarios left beneath it (a crop failed in
    the full run); its looks are Inspect's `states`.
