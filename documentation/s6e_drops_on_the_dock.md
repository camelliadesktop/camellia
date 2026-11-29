# S6e: drops on the dock

Status: **done** (2026-11-08). Follows S6d (documentation/s6d_cross_app_dnd.md).

## 1. Goal

A file dragged from Files onto an app's icon in the dock opens in that app,
as on macOS: Open With by a gesture. Only an app that opens the file's type
takes it; the icon lights up as on hover. Out of scope: the panel and the
desktop as targets (nothing on them stands for an app), data drags on the
dock, reordering the dock by dragging.

## 2. Design

- **The dock names the app, Files opens it.** The dock is a shell surface
  with a drop target per app icon (libcosmic's `DndDestination`, taking
  `text/uri-list`, with a stable id per app: FNV-1a of the app id, top bit
  set). It tells its runtime which app each id stands for
  (`winit_fuchsia_runtime::dnd::set_drop_apps`, at each rebuild).
- **`camellia.window.DragAcceptance.app_id`** (new, optional): a shell
  surface's answer to `Enter` / `Motion` names the app under the pointer. The
  runtime fills it for a `FILES` drag over a target that stands for an app.
- **The WM** (`layout::drag`): for a `FILES` drag, a shell surface with a
  registered `DragTarget` is a target (`Over::shell`); the answer is accepted
  only if its app is among the drag's `accepting_apps` (Files' hint from the
  app library), and a release there is `DroppedOnApp(app)` with a `Leave` to
  end the dock's highlight. The dock never receives the files: Files calls
  Open With, which only it holds, and the app host checks it, exactly as for
  a drop on the app's window (S6d).
- **Reveal.** An auto-hidden dock reveals at its edge during a drag too (the
  WM's auto-hide watched the pointer only outside drags).

## 3. Tests

- Unit: `layout::drag::files_on_a_dock_icon_open_in_its_app` (an icon whose
  app does not open the files refuses; between icons nothing opens; the
  dock gets its `Leave`); the runtime's `a_files_drag_over_a_dock_icon_names_its_app`.
- T3 `drop_on_dock`: dropped on the player's icon nothing opens (one window);
  on Hello's, Hello shows the file.
- By hand: with the dock in its default `dodge` mode, a drag pressed against
  the bottom edge reveals it, Hello's icon lights, and the drop opens there.
