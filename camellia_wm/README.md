# camellia_wm

Camellia's window manager and compositor: the scene root of the
`camellia_session`, built on Scenic Flatland. Floating-first with an opt-in
BSP tiling mode, in the style of COSMIC.

It presents application windows, draws their decorations, owns the mouse and
the keyboard shortcuts, animates window transitions, hosts the shell (the
panel and its applets, popups, the Settings application), and takes every
setting it has from the settings provider.

## Running on FEMU

Build and serve per the top-level [README.md](../README.md), then:

```sh
ffx session launch fuchsia-pkg://fuchsia.com/camellia_session#meta/camellia_session.cm

# Add applications as windows.
ffx session add fuchsia-pkg://camelliadesktop.org/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm
ffx session add fuchsia-pkg://camelliadesktop.org/camellia_play#meta/camellia_play.cm
```

Logs: `ffx log`. Counters: `ffx inspect show
core/session-manager/session:session/camellia_wm`.

### Keyboard shortcuts on FEMU

AEMU keeps host chords for itself by default. In **Extended Controls >
Settings > General**, set "Send keyboard shortcuts to" to **Virtual device**.
`Mod+Tab` still never arrives (the host desktop takes `Alt+Tab` first); use
`Mod+A` / `Mod+Shift+A`, which are bound to the same actions. FEMU also never
reports a *held* modifier, so `Mod`+drag does not work there; use `Mod+G` grab
mode instead.

## Windows

- **Floating by default.** New windows cascade; a window an application has
  opened before comes back at its remembered size (the logged-in account's
  `window_states.json`, U6).
- **Tiling mode** (`Mod+Space`) tiles every window into a BSP tree and back.
  Focus walks the grid with `Mod+Left/Right/Up/Down`, windows swap with the
  `Shift` variants or by dragging a tiled window's header onto another cell.
- **Window states:** maximize, fullscreen, minimize, left/right snap (press
  again to cycle half, third, two-thirds), restore. Drag a floating window's
  title bar to the top edge to maximize or to a side to snap; drag a
  maximized window's title bar to restore it under the cursor.
- **Workspaces:** `N` independent window sets (`workspaces.count`), switched
  with `Mod+1..N`; `Mod+Shift+N` moves the focused window along and follows it.
- **Focus cycling:** `Mod+Tab` walks the workspace's windows most-recently-used
  first; `Escape` cancels back to where the walk started.
- **Stacking:** app windows live in one band; shell surfaces sit in bands
  above or below it, so a panel is never covered by a window and a fullscreen
  window covers the panel. Clicking anywhere in a window raises it.
- **New Window:** an application can ask for another instance of itself
  (`WindowSelf.NewWindow`); the app host starts it, one request per application
  at a time ([new_window.md](../documentation/new_window.md)).
- **Multi-window applications:** an application can open further toplevels
  and popups, and can refuse a close request; a window that stops responding
  to a close is force-closed after a deadline.
- **Drag and drop (S6d, S6e):** the window manager owns every drag an
  application starts from a press: it draws the icon (the application's
  image, or a text / image / file glyph, faded where nothing would take the
  drop), asks the window under the pointer whether it takes it, and delivers
  the drop. Files dropped on another app's window, or on its icon in the dock,
  open there through Open With. `Escape` cancels; an auto-hidden dock reveals
  at its edge during a drag.

### Default shortcuts

`Mod` is `LEFTALT` by default (`mod_key`). All of these are editable in the
Settings application's Keyboard page.

| Keys | Action |
|---|---|
| `Mod+Tab` / `Mod+Shift+Tab`, `Mod+A` / `Mod+Shift+A` | Cycle focus forward / back |
| `Mod+Left` `Right` `Up` `Down` | Focus left / right / up / down (tiling mode) |
| `Mod+Shift+Left` `Right` `Up` `Down` | Swap the focused window left / right / up / down (tiling mode) |
| `Mod+Left` / `Mod+Right` | Snap left / right (floating mode) |
| `Mod+Space` | Toggle tiling mode |
| `Mod+Q` | Close the focused window |
| `Mod+Shift+F` | Maximize / restore |
| `Mod+F` | Fullscreen / restore |
| `Mod+M` / `Mod+Shift+M` | Minimize / restore the last minimized |
| `Mod+H` | Hide window (instant) |
| `Mod+R` | Resize mode: `H/J/K/L` or the arrows resize; `Esc` leaves |
| `Mod+G` | Grab mode: the next left-drag on a window moves it, right-drag resizes; `Esc` cancels |
| `Mod+1..9` / `Mod+Shift+1..9` | Switch to / move the window to workspace 1–9 |
| `Mod+Shift+Space` | Next keyboard layout (`input.layouts`) |
| `Mod+Enter` | Show / hide the launcher |
| `Mod+Escape` | Lock the screen |
| `Mod+Shift+Escape` | Open the System Monitor (M1) |

## Keyboard layouts

The window manager translates every key it forwards through the active
keyboard layout (`input.layouts`, an ordered list of the 25 shipped xkb
layouts: US, GB, Greek, German, French, Spanish, Italian, Nordic, Polish,
Czech, ... generated from xkeyboard-config). `Mod+Shift+Space` cycles the
list; the choice persists per account (`keyboard_layout.ron`, U6). Dead keys compose
as on Linux (tonos + alpha, acute + e); a `Ctrl`- or `Meta`-held press keeps
its Latin meaning so application shortcuts work in every layout; the window
manager's own chords match the physical key and are layout-independent.
Inspect: `root/input/keyboard_layout`.

## Mouse

The window manager composites the cursor and receives the whole mouse
stream, re-injecting into each application the events that belong to it.
The cursor is GNOME's Adwaita set, drawn from SVG at the display scale and
the chosen pointer size (Settings > Input). It changes shape over resize
edges and during drags, and over an application's content shows what the
application asks for (`WindowSelf.SetCursor`: an I-beam over text, a hand
over a link); the panel, the dock, the launcher and the greeter show the
arrow. Typing hides it until the mouse moves, except over an app that has
stopped responding. Resize bands reach mostly
outside a window's edge, into its shadow, and along the top edge too.
Title-bar drag moves, edge and corner drag resizes, the three controls
minimize / maximize / close, and a double-click on a title bar maximizes.
Client-decorated windows (every libcosmic application) are moved by their
own header bar and resized by their edges; a thin band along the top of such
a window is a window-manager drag handle as well.

Over the content of an app that has not answered a click or a key for 3 s the
cursor is the spinner (G4c), until it answers. Its close button works, after 5 s
or on a second press.

## Decorations

- **Server-side decorations** for windows that do not draw their own: a
  title bar with the window's live title and libcosmic's own control glyphs,
  metrics and colours matched to a libcosmic header bar, a hover chip behind
  each control.
- **Client-side decorations** for applications that declare them: the
  application keeps the whole cell; the window manager adds no title bar.
- For every window: rounded corners, an accent **ring** (the accent colour
  when focused, a muted grey otherwise), and a drop shadow. Fullscreen has no
  decorations at all.
- **Transitions:** open, close, minimize, restore, maximize, snap, the tiling
  toggle and swap, focus changes and workspace switches all animate;
  `animations.enabled` and `duration_scale` control them.
- A wallpaper behind everything (`camellia_bg`, a shell surface in the
  `background` band, chosen in the Settings application from the bundled
  set), over a solid desktop colour that shows when there is none or where
  a fitted image leaves bars.
- Desktop **scale** (`scale.factor`) scales chrome, cursor and every client,
  read at session start.

Every colour, radius, width and gap above comes from the active theme; every
metric from the configuration. Both update live.

## Shell

- **Shell surfaces** (`shell_surface` in the configuration): components the
  window manager launches into its `shell` collection and places at a screen
  edge with a reserved strut -- the panel today -- or, anchored `fill`, cover
  the display below every window: the wallpaper layer. Relaunched with
  backoff if they crash. This collection is the only holder of
  `camellia.window.WindowManager`.
- **The dock** (`camellia_dock`, E3): a content-sized pill on the bottom,
  left or right edge -- launcher, favourites, running applications with a
  dot per window. Its shell surface is synthesised from the `dock` settings
  section (position, `autohide`: `never` reserves a strut, `always` reveals
  on an edge press, `dodge` hides only while a window overlaps), and the
  window manager slides it on and off screen itself. Its applications
  are the app library's, as the launcher's are.
- **The launcher** (`camellia_launcher`, E4): a toggleable overlay shell
  surface, centred in the work area and hidden until asked -- `Mod+Enter`,
  the dock's first button or the panel's Launcher row. While it is shown
  the window manager forwards keys to it; `Escape`, a press outside it, a
  workspace switch or a launch hide it. It shows the **app library** as icons by category
  (`camellia.settings.Library`: each app's own `data/app.ron` composed
  with `camellia_settings/data/apps.ron`, P1), which is also where the
  dock's favourites come from.
- **Popups:** any application can open a popup anchored to one of its
  surfaces (menus, the clock's date). The window manager places it, keeps it
  above its parent, gives it a shadow and dismisses it on an outside click.
- **Dialogs (S3.3):** a window can have one modal dialog
  (`WindowSelf.CreateTransient`, by the parent's `ViewRef`). It opens centred
  on its window and focused, stays above it, minimizes, restores and changes
  workspace with it, and is asked to close when its window closes. While it
  is open a click on the window focuses the dialog and never reaches the
  window, and focusing the window (a dock click, `Mod+Tab`, `ActivateSelf`)
  focuses the dialog. It belongs to its window's app: a dock or switcher
  shows the window, not the dialog. It always floats, even in tiling mode.
  The system file chooser's dialogs are these (S3.4): another component's
  window, attached by the app's `ViewRef`. Any window closed before its
  `ViewRef` resolves is removed at once rather than faded.
- **Hosted views:** a shell surface can declare views it embeds (applets), so
  their popups anchor correctly.
- **Notifications:** `camellia_notifications` (a session child, not the
  window manager) keeps the active set, the timers and a session-scoped
  history behind `camellia.notifications`; the panel's notifications applet
  shows each one as a **sticky popup** under its bell -- placed, shadowed and
  faded by the window manager like any popup, but surviving clicks elsewhere,
  Escape and workspace switches -- and its history in an ordinary popup.
  `notify-ctl` posts one from the host (`camellia_notifications_ctl/README.md`).
- **The privileged applications** (Settings, the Store, About, the System
  Monitor) are launched by the window manager when the shell asks
  (`WindowManager.OpenSettings` and the like), each into a collection of its
  own (`#settings`, `#store`, `#about`, `#monitor`) that is offered only what
  it uses: only `#settings` gets the settings managers. Their windows never
  hold up a logout, and close, unasked, whenever the logged-in account
  changes; a lock keeps them (M1 §10.7).
- **The greeter and lock screen** (`camellia_greeter`, U5): whenever nobody
  is logged in or the session is locked, the window manager raises a
  *curtain* -- the greeter fills the display, every window is taken off the
  screen, popups and toasts are refused, and every key and click goes to the
  greeter; no shortcut runs. The greeter sets up the first account (showing
  its recovery key once), lists the accounts, logs in, recovers a forgotten
  passphrase and unlocks. `Mod+Escape` locks, and so does `lock.idle_minutes`
  (packaged 5, `0` off; Settings > Display > Lock after) without a key or
  pointer event. Unlocking puts every
  window back where it was. The greeter runs in its own `greeter`
  collection, the only one offered `camellia.accounts.Greeter`.

## Configuration

There is no configuration file. The window manager watches
`camellia.settings.Config` and `camellia.settings.Theme` from
`camellia_settings` and applies every change as it arrives (except
`scale`, which needs a session restart). Change settings in the Settings
application or with `settings-ctl`; the defaults are
`camellia_settings/data/defaults.ron`. See `camellia_settings/README.md`.

## Protocols

`fidl/camellia.window/window.fidl` (who gets each: [fidl/README.md](../fidl/README.md)):

- `WindowSelf` (every application): activate, request a state, watch focus /
  state / scale / close requests, set title and decorations, start a move or
  resize from a header-bar drag, dismiss self, create a toplevel, a dialog
  (`CreateTransient`, S3.3) or a popup,
  register a preferred size, start a drag and register as a drop target
  (`StartDrag`, `RegisterDragTarget`, S6d); a shell surface reports its content size
  (`SetShellSize`, E3) and is centred on its edge at that size, and a
  toggleable one watches whether it is shown (`WatchShellVisible`, E4) and may
  change its own placement within its configuration's `grants`
  (`SetShellProperties`, E6). Also the cursor's shape (`SetCursor`, G4b), "are
  you there?" (`WatchPing`, G4c) and another instance (`NewWindow`).
- `WindowManager` (shell only): enumerate and control windows, watch
  workspaces, register hosted views, open Settings, show/hide/toggle a
  toggleable shell surface (the launcher), open the privileged applications.
- `DesktopControl` (the display applet only, F10): tiling, and "keep the screen
  on", which ends with the connection that asked for it or at logout.
- `AppActivator` (the app host only): bring an app, or one instance of it,
  forward; ask it to close.
- `FocusObserver` (the clipboard only): who has the keyboard (B36), and
  which view may read a drop's data (S6d).
- `Popup`: reposition and dismiss. A `Positioner` may be `sticky` (E5): the
  popup then outlives an outside press, Escape and a workspace switch.

## Source

| Path | Role |
|---|---|
| `src/main.rs`, `wm.rs` | The component and the window manager's state and message loop. |
| `src/layout/` | Pure, unit-tested layout: floating placement, BSP tiling, window states, stacking bands, workspaces, shell struts, popups, hosted views, closing. |
| `src/viewport.rs`, `frame.rs`, `chrome_tile.rs`, `ring_tile.rs`, `shadow_tile.rs`, `chip_tile.rs`, `desktop.rs`, `cursor.rs`, `popup.rs`, `shell.rs`, `privileged.rs` | The Flatland side: per-window frames and their surfaces, shell and privileged collections. |
| `src/render/` | Pure rendering and policy: header slicing, corners, control icons, title text and caches, ring and shadow textures, hover classification, pointer resampling, transitions and tweens, present scheduling, damage, metrics, the liveness watchdog. |
| `src/keyboard.rs`, `pointer.rs`, `grabs.rs`, `injector.rs` | Input: the `input3` interposer and shortcuts, pointer routing and re-injection, drag grabs. |
| `src/curtain.rs` | U5: the curtain (logged out or locked), the lock key and the idle lock. |
| `src/drag_session.rs`, `drag_icon.rs`, `layout/drag.rs` | S6d: drags across windows (the grab, drop targets, the clipboard's grant, the icon; the pure decisions in `layout/drag.rs`). |
| `src/window_service.rs`, `self_requests.rs`, `snapshot.rs` | The `camellia.window` server. |
| `src/messages.rs`, `dispatch.rs`, `bootstrap.rs`, `scope.rs` | The message loop: what it is sent, what each message does, how it starts, who owns its tasks. |
| `src/lifecycle.rs`, `window_ops.rs`, `focus.rs`, `close_apps.rs`, `view_registry.rs` | Windows arriving and leaving, their verbs, focus and cycling, closing for a logout, what is known of a view before its `ViewRef` resolves. |
| `src/present.rs`, `animation.rs`, `display_corners.rs` | The present pipeline, motion, the display's rounded corners. |
| `src/pointer_input.rs`, `listeners.rs` | Pointer routing, hover and snap zones; the input listeners. |
| `src/screen_power.rs` | F3: the screen off when idle. |
| `src/config.rs`, `settings.rs`, `reconfig.rs`, `intl.rs` | The configuration, its settings and theme clients, applying a change live, following the language. |
| `src/user_state.rs`, `window_store.rs` | U6: the account's remembered windows and keyboard layout. |
| `src/inspect.rs`, `window_inspect.rs` | Inspect. |
| `src/chrome.rs`, `chrome_fonts.rs` | Chrome configuration, palette and fonts. |

## Tests

```sh
fx test camellia_wm_tests                 # unit tests
fx test camellia_e2e_tests                # end to end, in a realm of its own
python3 src/camellia/testing/run_all.py   # everything, with the screenshots and scenarios on a running FEMU
```
