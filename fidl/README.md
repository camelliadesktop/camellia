# fidl

Camellia's own protocols, one FIDL library per folder. Each builds Rust
bindings (`<library>_rust`) and, where a C++ component needs them, C++ ones.

## The shell-to-compositor axis: four libraries

New shell-to-compositor capabilities ride these four; do not add a fifth.

| Library | Protocols | Who gets them |
|---|---|---|
| `camellia.window` | `WindowSelf` | every app: its own windows, named by `ViewRef` |
| | `WindowManager` | shell components only: all windows, workspaces, layouts, hosted surfaces |
| | `Popup`, `WindowGeometryRegistry`, `DragTarget` | apps, for popups, preferred sizes, drops |
| | `FocusObserver` | the clipboard alone |
| | `AppActivator` | the app host alone |
| | `DesktopControl` | the display applet alone |
| `camellia.notifications` | `Notifier` / `Notifications` | apps send / the shell shows |
| `camellia.clipboard` | `Clipboard` | apps, Files, the file chooser, the shell, Settings |
| `camellia.settings` | `Config`, `Theme`, `Library` | everyone who reads settings |
| | `ConfigManager`, `ThemeManager`, `LibraryManager` | Settings and the operator's `settings-ctl` |
| | `AssociationsManager` | the default app per file type: the same two, and Files |
| | `ModeManager` | light, dark or automatic: the same two, and the display applet |

## System services

| Library | Protocols | Who gets them |
|---|---|---|
| `camellia.accounts` | `Greeter`, `Session`, `SessionObserver`, `AccountManager`, `UserState` | the greeter, the shell, Settings, system components; apps get none |
| | `PowerKey` | the window manager alone: a keyboard's power key |
| `camellia.apps` | `Launcher` | the window manager, the shell, the files service |
| | `AppletHost`, `AppletController` | the panel |
| | `Installer` / `StoreInstaller`, `Catalog`, `Apps`, `AppRestarter` | the store's tools and apps (`store-ctl`, the Store, Settings) |
| | `AppControl` | the System Monitor alone: Quit and Force Quit |
| | `Grants`, `AppRemover`, `PackagedApps` | between the app host and the store |
| `camellia.files` | `OpenWith`, `Trash`, `AppStorage` | Files, `files-ctl`, the store |
| | `FileChooser`, `DocumentHandler` | every app |
| `camellia.fonts` | `Manager` | Settings and `settings-ctl` (installing fonts); reading fonts is the platform's `fuchsia.fonts` |
| `camellia.media.playback` | `Player` | the media player service (`camellia-media-player`) serves it; Play uses it |
| `camellia.test.puppet` | `Controller` | tests only |

Who may call what is decided by capability routing in the session
manifests (`session/meta/`), never by a check inside a server. A protocol a
client never needs is not routed to it.

## Conventions

- **A caller names a view by its `ViewRef`, never by a number.** A koid a
  client sends proves nothing; a handle it sends proves it holds the view.
- **Every `Watch*` is a hanging get** with one contract
  ([camellia_hanging_get](../camellia_hanging_get/README.md)).
- **Never invent a platform method name**: check the `.fidl` source or the
  generated bindings.

## Design

[SHELL_ARCHITECTURE.md](../SHELL_ARCHITECTURE.md) §3 (the protocols) and
[CLAUDE.md](../CLAUDE.md), "Protocols"; per library, the design documents in
`documentation/` (e.g. `e0_camellia_window_fidl.md`, `b36_clipboard.md`,
`u2_accounts_daemon.md`, `s1_files_service.md`, `p0_software_delivery_spike.md`).
