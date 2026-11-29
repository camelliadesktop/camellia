# camellia_dock

Camellia's dock (ROADMAP E3): a content-sized pill on the bottom, left or
right screen edge holding a launcher button, the favourite applications and
every running one. An ordinary libcosmic application that the window manager
launches as a shell surface from the `dock` section of the configuration.

- **Items:** the launcher button (toggles `camellia_launcher`, E4), the
  favourites (the app library's `favorites`, by id -- `camellia.settings.
  Library`), a separator, then running applications
  that are not favourites, in first-seen order. Windows on every workspace
  count. A dot per window (up to three): accent for the focused application,
  pulsing for one requesting attention.
- **Pointer:** click launches, activates the topmost window, or cycles the
  application's windows when one is focused (a single focused window: does
  nothing). Right click or a long press opens a menu: each window, Minimize
  all, Close all, Pin/Unpin (disabled until favourites are writable). Hover
  shows the name above the item. Middle click does nothing.
- **Drops (S6e):** files dragged from Files onto an application's icon open
  in that application (Open With, by Files), if it opens their type; the icon
  lights as on hover. Each icon is a drop target with a stable id that the
  dock maps to its app for the runtime (`dnd::set_drop_apps`).
- **Motion:** press-down dip, a breathing pulse while a launch has not yet
  shown a window, neighbours sliding apart on add/remove. The show/hide slide
  and auto-hide (`dock.autohide`: `never`, `always`, `dodge`) belong to the
  window manager.
- **Size:** the dock reports its content size (`WindowSelf.SetShellSize`) and
  the window manager centres a surface of exactly that size on the edge, so
  the surface is the pill and clicks beside it reach the windows beneath.

Source: `src/model.rs` (items, click policy, menu -- pure), `src/motion.rs`
(tweens -- pure), `src/settings.rs` (the `dock` slice of `Config`; the library comes through
`camellia_apps::watch`),
`src/main.rs` (the application). Design:
`../documentation/e3_camellia_dock.md`. Look: `dock.radius`, `dock.background` (a colour; empty is the theme's
surface), `dock.opacity` (`0.2` by default) and `dock.border`,
all live, in the Settings application's Dock & Panel page.
Inspect: `root/dock/items`, the number of items shown (the launcher button,
favourites and running apps), which scenarios wait on.
Tests: `fx test camellia_dock_tests`;
B8's `dock` golden.
