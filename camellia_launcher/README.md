# camellia_launcher

Camellia's application launcher: a floating panel of icons, grouped by category
and filtered as you type. An ordinary libcosmic application and a **toggleable
overlay shell surface** that the window manager launches from the `launcher`
section of the configuration and keeps hidden until asked.

- **Open** with `Mod+Enter`, the dock's first button, or the panel's system
  menu -> Launcher. **Close** with `Escape`, a press outside it, a workspace
  switch, or by choosing something.
- **Apps** come from the app library (`camellia.settings.Library`); hidden ones
  are skipped. They stand under a heading per category (Productivity, Media,
  Internet, System, Utilities), which comes from the `categories` of the app's
  own `app.ron`. Every category is shown, also an empty one.
- **The category buttons**, or `Tab` and `Shift+Tab`, show one category alone.
- **Typing** searches every app's name and keywords, whatever category is
  chosen; the best match comes first and is selected.
- **The arrow keys** move the selection in all four directions, and the grid
  scrolls to keep it in view.
- **A dot** under an icon: the app is running.
- **Choosing** (`Enter` or a click): a running application is activated -- its
  topmost window -- otherwise it is launched; Settings, the Store and the System
  Monitor are opened by the window manager.
- **Keys** reach it while it is shown because the window manager forwards
  them (the shell keyboard grab); it is never a focused window, so
  dismissing it hands typing back to the window you were in.
- **Look:** `launcher.width`/`height`/`radius`/`background`/`border` in the
  configuration; the number of columns follows the width, at least 640.

## Source

| Path | Role |
|---|---|
| `src/main.rs` | The application. |
| `src/grid.rs` | Pure: where every tile is, where an arrow key goes, how far to scroll. |
| `src/settings.rs` | Its slice of the configuration. |
| [camellia_apps](../camellia_apps/README.md) | The library, the categories, the search and the launch rule. |

## Tests

`fx test camellia_launcher_tests camellia_apps_tests`, and the scenarios
`launcher`, `launcher_keyboard`, `launcher_grid`, `launcher_category` and
`launcher_paste`.

## Design

[e4b_launcher_grid.md](../documentation/e4b_launcher_grid.md); the surface and
the library: [e4_camellia_launcher.md](../documentation/e4_camellia_launcher.md).
