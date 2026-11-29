# camellia_launcher

Camellia's application launcher (ROADMAP E4): a centred list of every
application in the app library, filtered as you type. An ordinary libcosmic
application and a **toggleable overlay shell surface** the window manager
launches from the `launcher` section of the configuration and keeps hidden
until asked.

- **Open** with `Mod+Enter`, the dock's first button, or the panel's system
  menu -> Launcher. **Close** with `Escape`, a press outside it, a workspace
  switch, or by choosing something.
- **Rows** come from the app library (`camellia.settings.Library`,
  `camellia_settings/data/apps.ron`); hidden entries are skipped. Typing
  filters by case-insensitive substring over the name and the keywords.
- **Choosing** (Enter or a click): a running application is activated --
  its topmost window -- otherwise it is launched; the Settings entry opens
  the Settings application through the window manager.
- **Keys** reach it while it is shown because the window manager forwards
  them (the shell keyboard grab); it is never a focused window, so
  dismissing it hands typing back to the window you were in.
- **Look:** `launcher.width`/`height`/`radius`/`background`/`border` in the
  configuration; the surface is the theme's opaque surface colour by
  default.

Source: `src/main.rs` (the application), `src/settings.rs` (its
configuration slice). The list, filter and launch rule live in
`../camellia_apps`. Design: `../documentation/e4_camellia_launcher.md`.
Tests: `fx test camellia_launcher_tests camellia_apps_tests`; B8's
`launcher` golden (`wm-ctl show launcher`).
