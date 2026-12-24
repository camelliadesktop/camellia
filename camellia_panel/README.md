# camellia_panel

The desktop's top bar: a libcosmic application that the window manager runs
as a **shell surface** -- anchored to the top edge, present on every
workspace, reserving its height so windows lay out beneath it, and never
covered by an ordinary window.

## What is on it

From left to right:

- **System menu** -- a button that opens a popup with: About Camellia, System
  Settings (opens the Settings application), Application Store, Launcher,
  Restart, Shut Down, Lock Screen and Log Out. The last four are
  `camellia.accounts.Session` verbs (F7): the accounts daemon asks every app
  to close, ends the session, and only then restarts or powers off. If an
  app declines (unsaved work), the menu reopens on "Some apps did not
  close" with Cancel and "... Anyway". There is no Sleep until suspend
  works on x64. The menu is a separate popup surface placed by the window
  manager, so it is not clipped to the bar's height; clicking anywhere else
  dismisses it.
- **Workspace indicator** (F6) -- one numbered rectangle per workspace: the
  current one filled with the accent, one with a visible window tinted, an
  empty one dimmed (minimized windows do not count). A click switches
  (`WindowManager.SwitchWorkspace`), the wheel steps, and hovering shows
  "Workspace 2 -- 3 windows". From `WatchWorkspaces` and `WatchWindows`.
- **Clock** -- not drawn by the panel: the slot hosts `camellia_clock_applet`,
  a separate component the panel launches and embeds as a child view. Clicking
  it opens the applet's calendar popup and right-clicking cycles its formats.
  While the applet is starting, or if it is not running, the slot is empty.
Right to left the bar ends with the bell, then the battery, network,
volume, display and keyboard layout; an installed app's applet that no setting
places comes before the keyboard layout (F8). Slots are sized to their
icons with 4 px between them, about 16 px between icons, macOS-style.

- **Keyboard layout** (A12, A12b) -- the active layout's code, drawn by the
  panel; a click lists the installed layouts by name, the active one ticked,
  and choosing one switches to it. `Mod+Shift+Space` cycles them.
- **Volume** -- `camellia_audio_applet` (F5): the level's icon; the wheel
  steps it 5% a notch; a click opens the slider, mute and the output's name.
- **Network** -- `camellia_network_applet` (F4): wired or Wi-Fi, online /
  limited / offline; a click lists each interface and its addresses (and,
  with a Wi-Fi interface, the Wi-Fi section, F4b).
- **Power** -- `camellia_power_applet` (F3): the battery (a drawn glyph at
  its level) or, with none, the mains plug; a click says which, with the
  level and time left. The power button, while the session is active,
  opens this menu's Shut Down confirmation (`src/power_button.rs`).
- **Notifications** -- `camellia_notifications_applet`, the bell.
- **Display** -- `camellia_display_applet` (F10): light, dark or
  auto; tile windows; keep the screen on until logout.
- **System Monitor** -- `camellia_monitor_applet` (M1), off until turned on
  in Settings > Dock & Panel: CPU and memory sparklines; a click opens the
  last minute's graphs, the figures and the memory pressure level.

The bar has no background of its own: the wallpaper layer (`camellia_bg`)
shades the wallpaper under it (C25). The panel draws only its contents, and
restyles live when the theme changes.

## How it is launched

The panel is one entry in the configuration's `shell_surface` list (anchor,
layer, size, exclusive zone, margin) and is launched by `camellia_wm` into its
`shell` collection. That collection is the only place the privileged
`camellia.window.WindowManager` is offered, which is what lets the panel
enumerate workspaces, open the Settings application and register the applet
view it hosts. A crash is contained: the window manager relaunches the panel
with backoff, and its strut is released for the length of the downtime.

## Applets

An applet is an ordinary libcosmic application in its own component, and a
**static child** of the panel (F0), offered exactly what it uses: the clock
its local time and preferences, the volume applet setui's Audio and the
device enumerator, the network applet the interfaces, reachability and
wlancfg's client provider, the power applet battery_manager, the bell the
notification store, the monitor applet the kernel's statistics and the
memory pressure level, the display applet `DesktopControl` and `ModeManager`, each the drawing set.
Pointer samples forwarded to an applet carry the wheel (F5). Which applets show, in which zone (start, center, end) and
order, is the logged-in account's `panel.applets`:

```sh
settings-ctl config set '(panel: (applets: (start: [], center: ["clock"], end: ["display", "audio", "network", "power", "notifications"])))'
```

A name the panel does not declare is ignored and logged; a setting cannot
name a component. The panel starts a shown applet (`Controller.Start`),
embeds its view as a child viewport at its slot, forwards pointer events
that land in the slot to it, and tells the window manager which view it
hosts so the applet's popups anchor correctly. Hiding an applet stops it;
an applet that dies is relaunched after 1 s, doubling to 30 s, and given up
after five quick failures (until the layout names it again). Inspect:
`root/applets` -- the layout, and per applet `shown`, `ready`,
`embeddings_total`, `failures`, `gave_up`. The panel and an applet share no
code; each is a process of its own.

## Source

- `src/main.rs` -- the application: the bar's zones and slots, the
  system-menu popup, the workspace watcher, the applet relaunch policy.
- `src/applets.rs` -- the applet catalogue, the layout from settings and what
  a change starts and stops (pure, unit-tested, held to the manifest).
- `src/settings.rs` -- the `panel.applets` feed from `camellia.settings.Config`.
- `src/menu.rs` -- the system menu's pages and rows (pure, unit-tested).

Shell-surface bootstrap, the popup and applet machinery, and the FIDL bridge
come from `winit_fuchsia_runtime`.

## Tests

```sh
fx test camellia_panel_tests
```
