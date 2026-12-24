# Camellia — Claude Code context

Camellia is a **floating-first, COSMIC-style desktop shell and window
manager/compositor** for Fuchsia, written in Rust (plus a C++ media service).
This directory is `//src/camellia` inside a full Fuchsia checkout at
`$FUCHSIA_DIR`. It builds in-tree with `fx` / `gn` /
`ninja` — it is **not** a Cargo project.

This file is orientation: how Camellia is built and why, and the rules the
code depends on. Task history lives in the per-task design docs.

## Doc map

- [README.md](README.md) — getting started: syncing Fuchsia to F33, adding
  Camellia, building, running, testing, hardware, troubleshooting. **Read
  before substantive work.**
- [camellia_wm/README.md](camellia_wm/README.md) — the WM as a user sees it:
  shortcuts, behaviour, protocols, source map.
- [SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md) — target architecture,
  protocols, rendering strategy, licensing.
- [ROADMAP_WM.md](ROADMAP_WM.md) / [ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md)
  — open work (WM + shell; client runtime + GPU port +
  internationalisation).
- [ROADMAP.md](ROADMAP.md) — index of completed tasks, each linked to its
  design doc, plus the lessons they established.
- `documentation/<id>_*.md` — per-task design docs and close-outs. This is the
  authoritative detail for any completed task.
- [documentation/tech_debt.md](documentation/tech_debt.md) — known structural
  debt, each with its fix and the trigger for doing it; check it before
  touching the greeter, the Settings app, the harness or `wm.rs`.
- [DEVELOPMENT_RECIPE.md](DEVELOPMENT_RECIPE.md) — design doc → build → tests
  → QA, for every feature.
- [third_party_patches/README.md](third_party_patches/README.md) — every change
  outside `//src/camellia` (forks, `Cargo.toml`, `//local`), blessed for
  recovery, plus the Fuchsia-upgrade recipe.
- [LIBCOSMIC_FUCHSIA_PLAN.md](LIBCOSMIC_FUCHSIA_PLAN.md) /
  [LIBCOSMIC_APPS_PLAN.md](LIBCOSMIC_APPS_PLAN.md) — runtime port and app
  porting (cosmic-edit etc.).

## Status

Epics A, B, C, D, E, K and T are complete (what remains in them is deferred,
or waits on hardware), as is Epic F but F4b's Wi-Fi
picker (F0-F10: applets, volume OSD, network, power, the workspace indicator,
third-party applets, display), and G1/G3-G9 (G4b: app cursor shapes; G8, with Epic N and
A12b: language, region and translations), accounts (U0-U2, U4-U8), storage and
files (S0-S6e), P1a, H7, H0d (the appliance image, an alpha), app delivery
P0-P7c, GPU rendering W0-W5 (wgpu; apps cpu+gpu on a hardware GPU, the shell on
the CPU), the System Monitor (M1) and the browser demo (BR0-BR3, BR5, BR6, BR8,
BR9). The desktop is feature-complete for a single display: floating + tiling
WM, full chrome and motion, panel, dock, launcher, notifications, applets,
Settings, wallpapers, keyboard layouts, HiDPI scale, a curated font collection,
encrypted per-user accounts with a greeter and lock, the Files app, the system
file chooser, the Text Editor, the Calculator, file associations, the Store with automatic app
and system updates, per-app permissions with consent, Camellia Browser
(Chromium's WebEngine; a demo, also built for the GPU), the System Monitor with
Quit and Force Quit, app sizes and a low-space warning, and a one-command test
suite. Open debt (DEBT7, DEBT11) waits on its triggers
(`documentation/tech_debt.md`).

The tree is **Fuchsia F33** (`releases/f33`, fuchsia `08effcaa`, integration
`e469c5671bf5`). A new tree is set up by README sections 3-4; moving to a
later release is `third_party_patches/README.md`, "Moving to a new Fuchsia
release" (worked example: `documentation/f33_fuchsia_uptake.md`).

**Next** (see the forward roadmaps): H0a/H0 (Intel 11th Gen NUC bring-up and 4K
measurement — smoothness cannot be judged on FEMU; it decides W6, the NUC's
Intel Vulkan driver), then F4b (Wi-Fi, on the NUC); and before real devices P0d/P0c (a release image and
hosting on R2). P8 (channels) is deferred while there is one alpha channel.
Publishing today: `camellia_store/README.md`.

## Build, deploy, test

```
fx set workbench_eng.x64 --balanced \
  --with //src/camellia --with //src/camellia:tests \
  --assembly-override=//local:camellia_standalone \
  --args=rust_cap_lints='"warn"' --cargo-toml-gen
```

- `//local:camellia_standalone` makes `camellia_session` the boot session,
  puts the system (session, shell fleet, greeter, Settings, `*_ctl`) in
  **base** and the applications in **cache** (`//local/BUILD.gn`, blessed
  as `third_party_patches/local-BUILD.gn`, imports both lists from
  `base_packages.gni`). A **new package launched by absolute
  `fuchsia-pkg://` URL must be added to one of the lists by hand**
  (package targets, not groups); a session subpackage needs no entry. An
  application (cache) sets `repository = "camelliadesktop.org"` and is
  named `fuchsia-pkg://camelliadesktop.org/<package>` everywhere (P0 §3.4);
  base packages stay `fuchsia.com`, which pkg-cache imposes. F5: it also
  sets `platform.setui.interface` (`session/config/setui_interfaces.json`:
  setui's defaults plus **Audio**, which owns the system volume); a path
  in a developer override is converted only if assembly lists its field
  (`third_party_patches/assembly-setui-paths.patch`).
- **Upgradable packages are on** (P0): `camellia_store` calls
  `SetUpgradableUrls` at boot with every installed app and every
  preinstalled one at its image version (it needs the eng component-policy
  patch, `third_party_patches/component-policy-package-cache.patch`). Only
  pkg-cache's own full resolver reads the pins, so the user layer's
  `#elements` and `#files_app` resolve `fuchsia-pkg` through
  `camellia_app_resolver`, which the store forwards to pkg-cache's
  `Resolver-full` (P0 §4.5). Since F33 that resolver is upstream's routing
  and also the session's default (`documentation/f33_fuchsia_uptake.md`;
  `camellia_app_resolver` may now be redundant); Camellia only offers it on
  (`pkg-cache-full-resolver.patch`, the eng policy allowlists). A launch
  shows in `ffx inspect show bootstrap/pkg-cache` with
  `authority = upgradable`. **Camellia is the update checker**
  (`update_checker = "product_provided"`): the store stages a system update
  with the reboot held and asks with a "Restart to update" notification
  (P0b), and checks by itself on an armed timer (P6: app updates at
  strictly newer versions only; the system only from a semver release). FEMU takes an update only from a UEFI boot (P0 §11.5).
- **A build reaches the device only via a bare `fx build` plus an emulator
  restart** (or a flash). `fx build //src/camellia` alone does not republish
  and the device silently keeps the old binary. If a change seems to have no
  effect, run `python3 src/camellia/testing/run_all.py --only build` (compares
  the running WM's merkle root with the build's) before debugging the change.
- `--with //src/camellia:tests` is required; test packages are `testonly` and
  otherwise `fx test //src/camellia` silently matches nothing.
- **Tests:** `python3 src/camellia/testing/run_all.py` runs everything (the
  harness's own host tests, build check, `fx test //src/camellia` unit + hermetic e2e, golden screenshots and
  scripted scenarios with `--reset`). Set `FUCHSIA_NODENAME` (or have one
  target) or every `ffx` call costs 2 s. Single package:
  `fx test camellia_wm_tests`.
- **Scale matrix (C12, opt-in, ~10 min):** `run_all.py --only matrix` pins
  camellia-dark/-light at 1.0 / 1.35 / 2.0 (`testing/golden/matrix.toml`,
  crops anchored to a window or the display in scaled design units). Run it
  before committing any chrome, theme or scale change; the base suite pins
  cosmic-dark at 1.0 only.
- **GPU scenarios (W5, opt-in):** `run_all.py --only gpu` runs the scenarios
  marked `gpu = true`, which draw on FEMU's software Vulkan (SwiftShader via
  gfxstream); its host side can abort the emulator when a Vulkan client
  tears down, so they are kept out of the default run. Run them before
  committing a change to the GPU path.
- **Store installs (F8, opt-in):** `run_all.py --only repository` runs the
  scenarios marked `repository = true` against a throwaway test repository
  it creates, publishes and registers (`testing/golden/repository.py`;
  fresh keys in the build directory, never the real trust root).
- **A new application starts from the template**: `tools/new_app.py
  org.camelliadesktop.<Name> "<Name>" [--applet]` (T-APP, `templates/README.md`).
- **Every new task lands with its scripted test** — a T3 scenario
  (`testing/golden/scenarios.toml`) or a T4 e2e case (`camellia_e2e_tests/`).
- **Scripted input:** `ffx component explore core/ui --tools
  fuchsia-pkg://fuchsia.com/camellia_wm_ctl -c "wm-ctl input 'chord Mod+Up'"`
  (virtual keyboard + mouse; `camellia_wm_ctl/README.md`).
- **Inspect:** `ffx inspect show core/session-manager/session:session/camellia_wm`;
  for an app use its component name (`ffx inspect show cosmic_gallery`);
  per-window client nodes are `root/windows/<koid>/`.
- Targets: day-to-day `workbench_eng.x64` on FEMU (do not change the board
  unprompted); on an Intel host's GPU with
  `tools/aemu_host_layer/run_femu_gpu_host.sh` (H0d; the goldens stay on
  SwiftShader). The appliance image (`appliance/`, H0d) runs the same build
  in AEMU on ordinary PCs. Hardware: **primary Intel NUC11TNHi5** (Iris Xe, x64, same
  product) at **4K @ 60 Hz**; secondary VIM3 (ARM) at a reduced resolution.
  Install or live-USB recipes: README section 10,
  `documentation/h0a_nuc_bringup.md`, `documentation/h0b_live_usb.md`.

## Architecture

### Component topology

`camellia_session` is the **system layer** (static children): `camellia_wm`,
`camellia_settings` (config + theme + app library), `camellia_notifications`
(store, timers, history), `camellia_font_server`, `camellia_icons`,
`camellia_zoneinfo` and
`camellia_wallpapers` (routed read-only directories),
`camellia_media_player`, `camellia_app_host` (the one launch path by app id;
P1a §9; U4: the run-time gate into the user layer), `camellia_accounts`
(local accounts on per-user encrypted Fxfs volumes, U2: the only holder of
`Volumes`, one `fxfs-crypt` child per unlocked account; U4: creates and
destroys the user layer), `camellia_supervisor` (H7: restarts the WM when it
dies and relaunches the apps that were open, through the WM's `Binder`),
plus the `*_ctl` tools (the operator's host-side tools: `accounts-ctl`,
`settings-ctl`, `store-ctl`, ...).

The **user layer** (U4) is `user:session` (`camellia_user_session`),
created at login with the volume root as a dynamic offer and destroyed at
logout: `element_manager` + the `#elements` collection (ordinary apps; their
`data` and `documents` storage on the user's volume, named by app id:
`apps/<id>`, `files/AppData/<id>`; F8: an app's panel applet runs in
`#applets`, created by the app host and sharing its app's `apps/<id>`;
S3.2a: the files service serves the
storage's backing directories; P7: Music, Pictures and Videos only by a
per-app grant, a dynamic offer the app host adds at launch through
Camellia's `element_manager` patch -- `ffx session add` grants nothing;
P7b: the network too, and apps get no other platform capability than
audio and codecs; BR1/BR8: `web.content` -- `fuchsia.web.ContextProvider`,
executable memory (`fuchsia.kernel.VmexResource`, also named per app id by
the security policy, `component-policy-browser.patch`), pointer injection
into the app's own child views, `fuchsia.process.Launcher`, and WebEngine's
remaining platform dependencies -- the browser's),
the `#files_app`
collection (S3.2: the Files app, cosmic-files, GPL; the only app offered the
whole of `files/` read/write; Camellia's own `element_manager` config sends
its URL there; S3.2b: it protects Application Data and the app folders in
it), `camellia_files_service` (the user root; S1; Open With
documents, S2), `camellia_file_chooser` (S3.4: the system file chooser,
GPL, cosmic-files' dialog for every app over the folders each request
brings; no access of its own; `FileChooser` to `#elements` and
`#files_app`) and `files-ctl`. Nothing routes out of it statically; the app host opens it at
run time. With nobody logged in no app can start (`NOT_LOGGED_IN`); the
golden harness logs in its own `Golden` account.

**Launching**: everything launches by app id through `camellia_app_host`
(`camellia.apps.Launcher`), which proposes to `element_manager` with the
element named by the id, or brings a running app forward through the WM
(`camellia.window.AppActivator`, host only). The session's
`fuchsia.element.Manager` (`ffx session add`) is the app host's, forwarded to
the logged-in user's `element_manager` **with no grants** (any
`dynamic_offers` annotation is stripped): such an app has no media folders,
no network and no GPU, and only `--name <app id>` gives it its own storage.
A scenario that needs grants launches through the launcher (`chord
Mod+Enter`, `type`, `key Enter`).

`camellia_wm` owns these collections:
- `#shell` — shell surfaces (panel, dock, launcher, wallpaper `camellia_bg`);
  the only holder of the privileged `camellia.window.WindowManager`.
- `#settings` and `#store` (P7c: one collection per privileged app, each
  offered only what it uses) — the Settings app, the only holder of the
  settings managers, `camellia.apps.Apps` and `AppRestarter` (Settings >
  Apps), and the Store app (P5, `WindowManager.OpenStore`), the only
  holder of `Catalog`;
  both use `StoreInstaller` (P6b: never the URL-taking `Installer`, which
  only `store-ctl` has). `#about` (About Camellia) and `#monitor` (M1: the
  System Monitor, `WindowManager.OpenMonitor`, `Mod+Shift+Escape`; the only
  holder of `camellia.apps.AppControl`, Quit and Force Quit by app id, and
  of the platform's `RootJobForInspect` and memory_monitor2's
  `MemoryMonitor`, routed by Camellia's core shard and eng policy patch).
- `#greeter` — `camellia_greeter` (U5: setup, login, recovery, unlock); the
  only shell-side holder of `camellia.accounts.Greeter`.

The panel's applets are its **static children** (F0), each offered exactly
its own capabilities; the panel starts and stops them through
`Realm.OpenController` (a framework capability), shows them by name from
the account's `panel.applets` (`camellia_panel/src/applets.rs`'s catalogue,
held to the manifest by a test) and relaunches a dead one with
`camellia_relaunch`'s backoff. **Privilege is a component-graph fact**: who can call
what is decided by routing, never by runtime checks. A protocol cannot be
routed *from* a dynamic collection member, so anything others must reach
(notifications store, wallpapers, fonts) is a static session child.

### Protocols (`fidl/`)

- `camellia.window` — `WindowSelf` (every app; SEC2: **every method names its
  view by `ViewRef`, never a koid** -- holding it is the authority; the
  runtime's `views.rs` keeps each view's: activate, request state, watch
  focus/state/scale/close, set title/decorations, start move/resize, create
  toplevel/popup, start another instance (`NewWindow`), create a transient -- S3.3: a modal dialog, by the
  parent's `ViewRef`, modelled in `layout/transients.rs` -- register
  preferred geometry, shell size/visibility; E6: `SetShellProperties`, a
  shell surface's own anchor, layer, margin, zone, keyboard, pointer and
  visibility within its entry's `grants`; G4b: `SetCursor`, Wayland's
  cursor-shape-v1 model -- a named `CursorShape` (Wayland's 36, its
  numbering) or hidden, kept per view until the view changes it, never an
  image; G4c: `WatchPing`, asked after a press or key and answered from the
  event loop -- silent for 3 s, the window's body shows the `wait` cursor),
  `WindowManager` (shell only: enumerate/control windows, workspaces, layouts,
  hosted surfaces, open Settings, the Store, the Monitor and About, toggle
  shell surfaces), `Popup` /
  `Positioner`, `WindowGeometryRegistry`, `AppActivator` (the app host
  only: bring an app forward by app id), `DesktopControl` (F10: the display
  applet's: tiling, and "keep the screen on", held until logout or until the asking
  connection closes).
- `camellia.apps` — `Launcher` (`Launch`, `Open` with documents, and
  `LaunchAnother`, New Window: another instance is the element
  `<app id>.<n>`; an element's app is always `camellia_apps::app_of(name)`;
  WM, shell and files service; the app host serves it); `AppletHost` (SEC3:
  the panel's alone, by the WM's dynamic offer to the panel's child; F8:
  `EmbedApplet`, an app's declared applet into the user layer's `#applets`
  behind the `panel.applet` permission, its view to the panel's token, its
  lifetime an `AppletController` channel; the WM bounds an installed
  applet's popups -- a third of the display, never sticky -- by
  `RegisterHostedSurface`'s `installed`; installed applets share a third of
  the bar, the rest behind the panel's `<<` popup); `Installer` (P0:
  `Install` a pinned `camelliadesktop.org` URL -- fetch under the staging
  name, persist, pin -- `InstallFromCatalog`, `CheckForUpdates` (P6), `Uninstall(package,
  keep_documents)`, `List`, the system update; P3: always for the logged-in
  account; M1: `CheckDiskSpace` -- the account volume's free space, a
  notification when it gets low, and `NO_SPACE` for any install below
  500 MiB -- with `SimulateFreeSpace` for tests) and `Catalog` (`Refresh`, `List`, `GetListing` over the signed
  catalogue package `fuchsia-pkg://camelliadesktop.org/catalog`, built by
  `camellia_catalog`), both served by `camellia_store`: `Installer`
  to `store-ctl` alone, `Catalog` to it and the Store app (P5), which installs
  through `StoreInstaller`; `AppRemover` (the app host, for the store
  alone, P3b: checks the account against the user layer it acts on, asks
  the app to close through `camellia.window.AppActivator.CloseApp`, removes
  it through `element_manager`, refuses its launches meanwhile, then
  `camellia.files.AppStorage` removes its folders: documents kept in
  `AppData/Uninstalled/<name>` or deleted, `AppDocuments`). Each account's
  library is the image's apps plus its own installed apps. P7c:
  `Apps` (Settings > Apps, store-ctl) and `Grants` (the app host alone):
  the account's apps and permission decisions (on its own volume,
  `UserState.store`), served by the store. M1: `AppInfo`'s package size
  and its shared part (the store, from `meta/contents`), and
  `Apps.GetStorage` -> `AppRemover.StorageUsage` -> `AppStorage.Usage` for
  an app's folders, measured only when Settings > Apps opens. **One id, one
  package**: the store refuses an install whose `app.ron` id another
  package has (the id is storage, library slot and uninstall target);
  `camellia_apps::is_app_id` / `is_component_name` are the one validator.
- `camellia.files` — `OpenWith` (privileged: the Files app, `files-ctl`), `DocumentHandler` (served by the runtime in apps that include
  `document_handler.shard.cml`), `Document` (one file, a one-entry
  directory), `FileChooser` (S3.4: every app; the picker serves it; the app
  sends its parent `ViewRef` and its own folders, `Place`, and gets back
  `Picked` paths inside them -- nothing is granted; S3.5: libcosmic's
  `cosmic::dialog::file_chooser` reaches it through the runtime's
  `chooser.rs`, apps get it from `user_files.shard.cml`, and the picker
  labels the app's folder with the `app_name` `CreateTransient` answers;
  S3.6: cosmic-files' own `dialog::Dialog` is a client of it in the fork's
  second build, `camellia_files:cosmic_files_client`, so an app embedding
  it, `camellia_edit` (cosmic-edit, GPL), uses the picker unchanged).
  S4: Files holds `OpenWith` (double-click, its Open With menu); a
  file's type is `camellia_mime` (extension, then content), the apps for
  it come from each library entry's `mime_types`, and the user's default
  per type is the library's `default_apps`, written only through
  `camellia.settings.AssociationsManager` (Files, Settings, settings-ctl).
  S6a: `Trash` (Files alone): the files service keeps the Trash on the
  user's volume outside `files/` (`state/trash/`), with its items read-only
  to Files as the `trash` directory.
  S6d: drag-and-drop across apps. `WindowSelf.StartDrag` (only from a real
  press) hands the pointer to the WM, which draws the icon and calls the
  `DragTarget` each window registers; data goes through the clipboard's drag
  slot (`OfferDrag` / `ReadDrop`, one reader named by the WM's
  `FocusObserver.WatchDrop`); files dropped on another app open there by
  Open With (Files' `set_file_drops`). S6e: also on an app's dock icon --
  the dock's drop targets name their app (`DragAcceptance.app_id`,
  `dnd::set_drop_apps`).
- `camellia.clipboard` — `Clipboard` (B36: served by `camellia_clipboard`, a
  static session child; every app, Files, the picker, the shell and
  Settings, never the greeter). Only the view that has the keyboard reads
  or writes, learned from the WM's `camellia.window.FocusObserver` (routed
  to the clipboard alone; one answer, `Curtain::keyboard_owner`, also routes
  keys); every call carries the caller's `ViewRef`; MIME-typed payloads in
  VMOs, hostile ones refused; emptied whenever the session is not active,
  and everything refused while focus or session state is unknown. Apps reach
  it through `window_clipboard`'s Fuchsia platform, a backend the runtime's
  `clipboard.rs` installs (a synchronous call, 250 ms deadline, from the
  focused window).
- `camellia.accounts` — `Greeter` (greeter / lock screen), `Session`
  (shell: state, lock, logout; F7: `Shutdown` -- restart or power off,
  ending the session first; the daemon is the session's only holder of
  `statecontrol.Admin`, and the panel, greeter and store reach it only
  through `Session`; F3: `WatchPowerButton` -- the daemon is also the only
  holder of the platform's power button, sets its action to ignore, and
  publishes presses with the session state: the panel answers an active
  session's, the greeter a logged-out one's, nobody a locked one's;
  F3b: `PowerKey`, the WM's alone -- x64 has no ACPI power button driver,
  so a keyboard's `Key.POWER` is the button, and the WM hands each press
  to the daemon to publish the same way),
  `AccountManager` (Settings); apps get none.
  `Greeter` and `Session` reach the greeter (U5); `AccountManager` the
  Settings application, through the WM to `#settings` alone (U7); all three
  reach `accounts-ctl` (U2), with the unlocked volume's `user_root`; `Session`
  also reaches the WM (U4: it relaunches the shell on an account change;
  U5: its state raises the curtain). `Recover` does not log in (U5). `Logout(force)` asks every app to close first
  through `WindowManager.CloseApps` (U4); the privileged windows are not
  asked, and close unasked once the account changes (M1 §10.7). U7: an admin's `Create` returns
  no recovery key; the account's `Login` answers `MUST_CHANGE_PASSPHRASE`
  until `Greeter.SetFirstPassphrase` replaces the admin's temporary
  passphrase and makes the key (no escrow). U8: what survives a logout is
  audited by Inspect -- the daemon's `session/volume_mounted` and
  `volume_shutdown_failures_total`, and what each U6 consumer holds
  (`account/loaded`, `user_state/bound`, `store/*`, `installed_files`); a new
  per-user consumer publishes its gauge and joins `logout_audit`. U6: `SessionObserver` (state
  only; settings, fonts, notifications, Settings) and `UserState` (one
  system component's `state/system/<name>/` on the account's volume,
  served as `UserState.<name>` and routed to that component alone).
  Clients use `camellia_session_client` (`account_of`, `is_admin`,
  `AccountWatch` -- account changes, not lock/unlock -- and
  `bind_user_state`); never re-derive these. The names of `UserState`
  live in `camellia_accounts/src/volume.rs::SYSTEM_STATE`; a unit test there
  holds the daemon's, the session's and each consumer's manifest to it.
- `camellia.notifications` (`Notifier` for elements, `Notifications` shell
  only), `camellia.settings` (`Config`, `Theme`, `Library` + their
  privileged managers; F10: `ModeManager`, light/dark/auto alone, also the
  display applet's), `camellia.fonts` (`Manager`, privileged),
  `camellia.media.playback`, `camellia.test.puppet` (test only).
- **Protocol budget:** the shell-to-compositor axis stays at four FIDLs
  (`window`, `notifications`, `clipboard`, and settings in place of
  `theme`). New capabilities ride existing protocols. Off-axis system services
  (`accounts`, `files`, `apps`) get their own.

### The WM (`camellia_wm`)

- **Message loop**: single-threaded; `dispatch.rs` routes message families;
  state in `wm.rs`, lifecycle in `lifecycle.rs`, motion in `animation.rs`.
  **Pure logic lives in `src/layout/` and `src/render/`** with inline unit
  tests; the Flatland side stays thin.
- **Three view classes, one hit list**: windows (in a `WorkspaceSet` of
  `Workspace`s, floating or BSP-tiled, A6 states: normal / minimized /
  maximized / fullscreen / snapped), **shell surfaces** (not windows: own
  map, on every workspace, anchored placement + per-edge-MAX struts that shrink
  the work area, relaunched with backoff, synthesised for the dock and
  launcher from their settings sections; E6: each has a keyboard mode --
  `none` / `on_demand` / `exclusive` -- and a pointer mode, defaulting to
  today's rules (`toggle` takes the keyboard, `fill` is click-through), and
  may change its own properties within its machine entry's `grants`; the
  live `spec` is the `configured` one plus what it asked for; F5: an entry
  may name its own `show_fade_ms` / `hide_fade_ms`, default 120; G4b: its
  `cursor` is `arrow` by default -- the toolkit's hand and resize arrows are
  dropped, the I-beam kept -- or `app`, and covers what it hosts and opens),
  and **popups** (anchor x gravity
  placement with flip → slide → resize, chains, dismissal, `sticky` toasts).
  A **hosted view** (an applet inside the panel) resolves to its host's id and
  its own origin for popup anchoring. Unresolved-koid facts are parked in one
  per-koid `view_registry` until the `ViewRef` resolves.
- **Z-order**: A7 bands `background < bottom < windows < top < FULLSCREEN <
  overlay`; Flatland child order *is* z-order. Raises are relative
  (`raise_over`) so App windows never cross shell bands. The display's
  rounded black corners (C21) are the last `top` entry: over the panel, under
  a fullscreen window.
- **Per-window frame (`frame.rs`)**: one transform carrying position = layout
  + animation offset + drag offset (one owner each); children in local coords
  attached once, bottom to top: shadow, body viewport, title tile, chip, ring
  (`lifecycle.rs::attach_window_surfaces`). A move is one `SetTranslation`;
  **the frame's child order is the within-window z-order**.
- **Chrome**:
  - Header (`chrome_tile.rs`, `render/header.rs`): one atlas per window
    sliced into left cap / 1-px mid (with 3 guard texels) / right cap / title,
    placed in **disjoint** slots; a resize re-rasters nothing, a fitting title
    never re-fits.
  - Ring (C5) and shadow (C3): one shared pre-baked texture each,
    nine-sliced per window (`render/nine_slice.rs`). Focus is two
    `SetOpacity` calls. The ring is drawn **inward**, filling the
    `floating_border` gutter (`ring_width == floating_border`).
  - Corners: an alpha mask from `corners::rounding_for`, the single
    authoring point; only fullscreen is square.
  - Control glyphs are transcribed from cosmic-icons into tiny-skia geometry,
    with a hover chip (C8). Metrics and colours are libcosmic's own.
  - `DecorationMode` is `Server | Client | None`; `None` is derived for
    fullscreen by `decorations::effective`. A CSD window gets no title tile,
    a 10 px WM move band, and fills its whole cell.
  - Desktop colour: a Flatland filled rect. Snap preview: a filled rect.
- **Present pipeline**: `render/present.rs` — credit-gated, coalescing,
  one present per frame signal, vsync-targeted; `build_frame` (top of the
  present) is the only code clocked off `requested_presentation_time`: it
  resamples the pointer (D7), places the cursor (G4a), applies the grab, and
  ticks tweens (D1, `lilt`). Idle = 0 presents/s. A liveness watchdog reports
  (never auto-recovers) a stuck pipeline.
- **Animation** (`render/animate.rs`, `render/transitions.rs`): one tween
  per `(window, property)`, retarget-never-queue. Geometry transitions commit
  the state first and run backwards from entry values; size changes keep chrome
  true (scale lives on the body viewport, chrome is re-fitted per frame);
  presence changes (open/close/minimize) scale the frame as one object.
  `duration_scale = 0` completes rather than skips.
- **Input**: the WM holds Scenic focus permanently and runs the `input3`
  interposer (hotkeys, keyboard-layout translation with compose, shell
  keyboard grab, CANCEL/SYNC on target changes). It owns an **infinite hit
  region**, composites the cursor (G4b: GNOME's Adwaita SVGs drawn with
  resvg into one atlas at pointer size x scale; one decision,
  `hover::cursor_for`: drag > grab > chrome > a held press > the app's
  request > arrow; typing hides it), and re-injects mouse events into each
  child via `fuchsia.ui.pointerinjector` with `EXCLUSIVE_TARGET`; press-drag
  latching is WM-side. Clients learn focus via `WindowSelf.WatchFocused`.
  Touch is not interposed.
- **Parking**: hidden windows (minimized, other workspace) are **detached**
  from the scene graph (`render/parking.rs`), except windows awaiting their
  first layout.
- **The curtain (U5, `curtain.rs`)**: up while the session is logged out or
  locked, and **until the accounts daemon first reports** (fail closed; only
  a realm with no daemon lowers it). It shows the greeter (a synthesised
  `fill`/`overlay` toggle surface, never relaunched by an account change),
  lays out no window (all detached), puts the WM's own opaque fill over the
  rest -- below the greeter, or over everything if the greeter crashed --
  refuses popups except the greeter's, sends every key to the greeter before
  the hotkey table, and makes the greeter the only pointer target. Every such
  rule is a method of `curtain::Curtain` (unit-tested); call sites ask it,
  they do not test `curtain().up`. `Mod+Escape` and the idle timer (`lock.idle_minutes`) call
  `Session.Lock`. F3: the same tick turns the screen off after
  `power.screen_off_minutes` (`screen_power.rs`): the WM's black fill as the
  root's last child, and Scenic's `DisplayPower` asked; any input wakes it
  and is swallowed.
- **Persistence** (U6: the logged-in account's, `user_state.rs`):
  `/user_state/window_states.json` (written off-thread, atomically; the
  writer is joined before an account switch and flushed by `CloseApps`),
  `/user_state/keyboard_layout.ron`. The WM has no `/data`. Everything else
  comes from `camellia_settings`.
- **HiDPI**: one `scale.factor` multiplied into the config exactly once
  (`scale_config_in_place`); the WM cancels Scenic's global DPR with
  `SetScale(1/dpr)` and works in device pixels. Scale-aware clients ask via
  `WatchScale`; others get `content_mode` `none` or `flatland`. A foreign
  engine that knows only Scenic's ratio is given the desktop scale through
  its own knob (BR1 §9: Chromium's `page_scale`); never fold Scenic's ratio
  in. Scenic's ratio is `scene_manager`'s guess from the display (1.0 on
  FEMU, 2.0 for a 3840x2160 panel unless assembly pins it).
- **Hanging gets** (every Camellia `Watch*`): `camellia_hanging_get` --
  the one state machine, and `Watchers` for a generation-numbered value. Do
  not hand-roll another.
- **Observability**: Inspect under `root/{present_pipeline,render,windows,
  input,frame_timing}`; `camellia` trace category.

### Client runtimes

| | toolkit | runtime | softbuffer fork | iced |
|---|---|---|---|---|
| **libcosmic path** (the product) | libcosmic | `winit_fuchsia_runtime` | `forks/softbuffer_cosmic` | libcosmic's forked iced |
| **iced-0.14 path** (bring-up, golden fixture) | iced 0.14 | `iced_fuchsia` | `forks/softbuffer` | vendored `iced_tiny_skia` |

New work targets the libcosmic path. `winit_fuchsia_runtime`:
- `bootstrap()` serves `ViewProvider`; `bootstrap_windowless()` (S3.4, the
  picker) starts with no window; `serve::<P>()` adds a protocol to the
  runtime-owned outgoing directory; one `WindowRuntime` per window/popup;
  **sizes a client sends are logical** (G1: preferred geometry and the
  `preferred_*` annotations of `CreateToplevel`/`CreateTransient`; the WM
  applies the scale);
  FIDL lives on a fasync **worker** thread while iced runs on **tokio** —
  `shell::run_on_worker` is the bridge (tokio can await a channel, not a
  Zircon handle). `SurfaceRole` distinguishes window / shell surface / popup.
  A view an app embeds is a child viewport (`shell::embed_child_viewport`);
  BR1: an *interactive* one gets the pointer re-injected (the applet path),
  and `key_sink` hands it the window's keys -- the WM routes keys and
  pointer only to the window's own view. BR2: one embedded *under* the
  window (`embed_interactive_child_viewport_under`) moves the window's
  picture onto a child transform drawn over it (`flatland::Picture`), so the
  app's in-window overlays show over the view; the app leaves the slot
  transparent and calls `set_child_viewport_covered` while an overlay that
  takes clicks is over it. BR8: child viewports, pointer routing, and the key
  sink are keyed per window `koid` (`*_for` variants; main-window helpers
  default to `views::main_koid()`), and `PlaceChildViewport` /
  `RemoveChildViewport` serialize onto the worker loop.
- **Present pipeline**: three-buffer sysmem pool, credit-gated, vsync-paced;
  renders straight into the VMO at the sysmem stride width (B10.1); damage +
  buffer age so only changed pixels are rasterized (B17); a grow-only
  envelope makes resizes allocation-free (B11; `live_resize`); a blocking
  33 ms acquire gives backpressure (B28); stale-size frames are presented
  stretched (B16c); the redraw ledger discharges on *present*, not injection
  (B16a); a client watchdog mirrors the WM's (B23b); parked windows release
  their buffers (B12b); a failing window is torn down alone (B27).
- Theme from `cosmic::theme::fuchsia` (libcosmic's own `SystemThemeChange`);
  fonts from the font server; scale from `WatchScale`.
- Knobs in a manifest's `program.environ`: `CAMELLIA_DAMAGE`,
  `CAMELLIA_ENVELOPE_STEP` (`0` disables), `CAMELLIA_ENVELOPE_TRIM_MS`,
  `CAMELLIA_PARK`, `CAMELLIA_PARK_RELEASE_MS`, `CAMELLIA_ACQUIRE_WAIT_MS`;
  GPU builds: `CAMELLIA_GPU_SYNC`, `CAMELLIA_GPU_ALLOW_SOFTWARE`.
- **Render backends (Epic W)**: an app links one cosmic stack, chosen at
  compile time with `camellia_cosmic_stack(render_backend = ...)`
  (`render/render_backend.gni`): `cpu` (tiny-skia; the shell), `cpu+gpu`
  (wgpu on a hardware GPU, else tiny-skia; Files, Text Editor, Settings,
  Store, the file chooser) or `gpu`. A GPU app gets the Vulkan loader only by
  declaring `render` in its app.ron (or, outside `#elements`, a static route
  by name). Design: `documentation/w0_w3a_wgpu_backend.md`.

### Shell fleet

Each is an **ordinary libcosmic app** plus configuration: `camellia_panel`
(set `cosmic::applet`-style flags yourself, and `resizable(Some(0.0))`, or
resize edges take the clicks near its sides: no headerbar, no content
container), `camellia_dock` (WM-owned auto-hide; `SetShellSize` makes the
surface exactly the pill), `camellia_launcher` (E4b: a grid of icons by category, from `app.ron`'s
`categories`, with a search; a toggleable overlay; hidden =
attached, opacity 0, parked off-screen — a detached viewport never links),
`camellia_notifications_applet` (toasts are sticky popups),
`camellia_clock_applet` (the model for new applets), `camellia_network_applet`
(F4: interfaces and reachability, read-only; F4b's Wi-Fi section over
wlancfg's single controller, taken per action; `camellia_network`),
`camellia_power_applet` (F3: battery_manager; a drawn battery glyph, or the
mains plug; the x64 board's fake battery is removed, scenarios simulate one
with `power-ctl` in the `toolbox`), `camellia_display_applet` (F10: the mode,
tiling, keep the screen on), `camellia_monitor_applet`
(M1: CPU and memory sparklines from `fuchsia.kernel.Stats` and the memory
pressure level; off until an account turns it on, the catalogue's `shown:
false`), `camellia_audio_applet`
(F5: a client of setui's `fuchsia.settings.Audio`, as is `camellia_osd`,
the volume keys' centred overlay card -- hidden until a key, then shown at
once and faded out by the WM; both share `camellia_volume`), `camellia_bg` (a
`fill`-anchored background surface), `camellia_settings_app`. The app list is
`camellia.settings.Library` (the `camellia_apps` crate): since P1 each
application's own `data/app.ron` (built by `camellia_app_package()`, read by
the store from the pinned version, `camellia.apps.PackagedApps`) composed
with `camellia_settings/data/apps.ron`, which keeps only the `camellia:`
verbs, the favourites and the default order (`camellia_apps/README.md`).

### Settings and theme

`camellia_settings` serves `Config` (compiled-in `defaults.ron` under
deep-merged overrides) and `Theme`
(COSMIC's dark/light builders + mode, built once there; snapshots carry the
derived `cosmic_theme::Theme` *and* a typed `Chrome` table the WM overlays on
its config). Everything is a hanging get and applies live except `scale`.
Change settings with the Settings app or `settings-ctl` (`ffx component
explore ... -l namespace --tools`). Defaults: themes `camellia-dark` /
`camellia-light` (golden harness pins `cosmic-dark`), packaged `scale.factor`
1.35 and `duration_scale` 2.0 (operator-tuned; never overwrite
`defaults.ron` values without asking).

**Three layers (U6)**: `defaults < machine (/data) < user` (the logged-in
account's `state/system/settings`). The machine keys (`machine_keys.rs`:
the display's -- `scale.factor`, `scale.content_mode`,
`display.corner_radius` -- G8a, `intl.time_zone` and `intl.login_language`,
and, SEC1, what the WM launches with privilege,
`shell_surface` and `greeter`) come from the machine layer only and need an
admin (`SetError.NOT_ADMIN`); **a setting that names a component run with
privilege is a machine key**. Everything else a logged-in account writes is
its own; with nobody logged in, writes go to the machine layer (the operator's
tools). A user theme replaces the machine's whole. The greeter gets
`MachineTheme` (as `Theme`): never a user's look. Writes carry the account
epoch and are dropped after a switch.

### Fonts

`camellia_font_server` serves `fuchsia.fonts.Provider` (+ `experimental`)
from a curated collection (`camellia_font_server/fonts/` + `catalog.ron`:
aliases, groups, stars, fallback chain) and `camellia.fonts.Manager` for
user-installed fonts. Clients register the **whole collection lazily**
(`fontdb::push_face_info`, one VMO per file, mapped on first read) via
`camellia_fonts`. Defaults: **IBM Plex Sans** Regular (interface) and **JetBrains
Mono** (monospace), unhinted, with stem darkening and a light-text correction
(K11, one glyph flag, `CacheKeyFlags::STEM_DARKENING`; a switch in Settings >
Fonts); text an app shapes itself takes `iced_graphics::text::rendering_flags()`; per-script **companion fallback** (Plex
Arabic/CJK…) ahead of Noto. No fonts are embedded in binaries. An interface
family must have every weight with italics (cosmic-text uses the requested
family only at an exact weight). The WM's text front door is `ChromeFonts`
(`shape_title` / `raster_title`, two-level cache).

### Assets

`camellia_icons` (COSMIC symbolic set, routed `/icons`, read by libcosmic at
runtime; a missing icon name renders as nothing, unchecked),
`camellia_wallpapers` (routed directory + index), font server above.
Cursors: `camellia_wm/cursors/` (GNOME's Adwaita, CC BY-SA 3.0, cut from
GNOME's sheet by `third_party_patches/gen_camellia_cursors.py`; regenerate,
never hand-edit), packaged as the WM's `/pkg/data/cursors`.

## Design rules (distilled from the close-outs)

Rendering and Flatland:
- **Composite, don't repaint.** State changes are `SetTranslation` /
  `SetScale` / `SetOpacity`; rasterize only on content change. **Allocate an
  envelope once, then crop** with `SetImageSampleRegion` +
  `SetImageDestinationSize`.
- **No group opacity in Flatland** — overlapping translucent surfaces
  double-darken. Keep slots disjoint; never make opaque things translucent to
  signal state (focus is the ring colour).
- **Colour (C0)**: images are `B8G8R8A8` sRGB (swap channels from tiny-skia);
  `SetSolidFill` takes **linear** floats (no byte swap, do convert). Client
  images blend `SrcOver`; filled rects default to `SRC`.
- A one-texel sample that will be stretched needs flat guard texels either
  side. An atlas change and a visual change never land in one commit
  (tiny-skia is not bit-exactly translation-invariant).
- **Gating a surface off is not removing what it covered.** Derive one answer
  (e.g. `DecorationMode::None`) instead of adding per-surface gates.
- **Detach before release** unless the parent goes too (`ReleaseTransform`
  only frees an unreferenced transform). `RemoveChild` of a detached child or
  `Inject()` at a detached target **closes the Flatland session** — guard with
  an `attached` flag. A viewport only links when reachable from the root.
  Flatland acts only on `Present()`; a state change with no message must ask
  for its own frame.

Model and ordering:
- **A mutator that commits, followed by a guard asking whether the mutation
  is needed, swallows the side effect.** Return the transition, or watch the
  model from one seam (`sync_focus_levels`) instead of instrumenting every
  verb. Focusing and raising are two operations (`focus_and_raise`).
- **When a request path and a UI path drive the same verb, the request path
  calls the UI path's function.** Any gesture on a title area has two entry
  points (WM chrome hit and `WindowSelf.StartMove`).
- **One property, one owner.** Sum channels (layout + anim + drag) instead of
  two authorities on one value.
- Anything a transition needs the *layout* to know is registered before
  `layout_tiles`; anything the *screen* must not show is applied before the
  present. Chrome geometry borrowed by an animation is handed back on
  completion, cap and displacement.
- **A caller names a view by its `ViewRef`, never by a number** (SEC2): a
  koid a client supplies proves nothing (they are sequential); a handle it
  sends proves it holds the view. New per-view verbs take a `ViewRef`.
- **Koid races are real**: a client's message routinely arrives before its
  `ViewRef` resolves — park it in `view_registry`.
- **Nothing below the WM opens a new connection to a WM-served protocol
  once the WM has gone** (H7). While the WM stops, the framework destroys its
  subtree; a fresh open routed to it queues a start behind the stop, sits in
  the opener's execution scope, and the WM's stop waits for that scope:
  deadlock, and no restart. The runtime's one door is `wm_link::connect`
  (latched shut on the first sign of the WM going); never call
  `connect_to_protocol` for `camellia.window` protocols directly. The WM in
  turn creates no child while the session may be ending (`launch_hold`).
- A size check written when "size changed" implied "buffers replaced" is
  wrong once an envelope decouples them: ask *fits the allocation* or
  *matches the window* explicitly. A new state (no buffers, oversized
  allocation) means auditing every predicate that could not previously be wrong.
- **Every legitimate block must be an input to the watchdog**, not a
  comment. Watchdogs report, never auto-recover.
- Never derive a completion signal from a tween you have not checked actually
  moves (`lilt` no-ops `1.0 -> 1.0`). A gate must read state at the moment of
  decision, not a cached value. A periodic flush is a rate limit, not a debounce.
- **A latch fed by edge events on a lossy channel is a bug** — handle
  `SYNC`/`CANCEL`. Log the *event*, not the variable it set.

Evidence:
- A state machine unit-tested in every transition is not wired until its
  effect is measured on device. Goldens pin settled scenes only; transitions
  need slowed-down passes (and H0 hardware for smoothness).
- Never settle on someone else's idle counter — compare frames. A quiescence
  check needs a liveness precondition.
- A regression suite is evidence only about the states it visits (e.g.
  aligned widths). A refactor whose acceptance is "nothing changes" gets a
  pixel diff first.
- **A capability a client never needed is not routed to it**, and a sane
  fallback makes that look like a decision — log both branches. A route that
  resolves proves declaration, not that the source serves it.
- Font stacks degrade silently in family, weight and code point; only ink
  measurement proves anything.

## Platform facts and gotchas

- `fuchsia_async::LocalExecutor::default()`, not `::new()`; never a second
  executor on the `#[fuchsia::main]` thread.
- `zx::Unowned<_>::koid()`, not `::get_koid()`.
- tiny-skia is pinned to **0.11** (`iced_tiny_skia 0.14`); `PixmapMut` has no
  stride — pixmap width **is** the buffer row width; `from_bytes` accepts a
  too-long slice (shears silently).
- Don't add `fuchsia.sysmem2_rust` as a direct dep (trips
  `unused-crate-dependencies`; `BufferCollectionAllocator` wraps it).
- First `Present()` has credit 1 without `OnNextFrameBegin`; Scenic grants
  credits in batches — present at most once per frame signal.
- Scenic's `device_pixel_ratio` is **global**; Camellia clients ignore it.
- `SetClipBoundary` is rectangle-only; no rounded clip, no blur.
- Only the root transform gets a default hit region.
- `fuchsia.ui.shortcut` and `fuchsia.ui.clipboard` do not exist in this
  tree (`camellia.clipboard` follows RFC-0179).
- **Upstream components take configuration as capabilities from their
  parent** (F33: element_manager's `fuchsia.element.UrlToCollection` and
  `DefaultCollection`, declared and offered by `camellia_user_session.cml`).
  Packaged structured-config values for an upstream component are silently
  ignored once it migrates; only the golden suite notices.
- **Bazel-migrated upstream targets have closed visibility lists.** A GN
  `Dependency not allowed` on one is fixed in its `BUILD.bazel`
  (`"//src/camellia:__subpackages__"`), regenerated with
  `fx bazel2gn -d <dir>`, and blessed in `bazel-visibility.patch`.
- `fx build -- -k 0` keeps going past failures, so one build lists every
  compile error (ninja options go after `--`).
- `ChildViewWatcher.GetStatus` is a hanging get — pump it.
- FEMU: ~11 Hz frame signals; never reports a held key (use `wm-ctl input`);
  host takes `Alt+Tab` (use `Mod+A`); reports pointer at `y = 1080` on a
  1080-row display (clamp half-open edge checks).
- cosmic-text panics on an empty font database; `FontSystem::new_with_fonts`
  scans Linux dirs — use `new_with_locale_and_db`.
- Adding crates to `//third_party/rust_crates/Cargo.toml` triggers
  `fx update-rustc-third-party` policy gates; its license gate aborts before
  regenerating BUILD.gn and looks like success. Local bypass is fine; never
  push bypasses.
- `ffx target screenshot --format png` pads the file — decoders stop at `IEND`.
- An **optional storage `use`** is not served in the session ("Optional
  storage ... was not available" although `ffx component route` succeeds),
  and opening it hangs and can wedge `ffx component` until a restart. Make
  storage uses required (S1 §8, H7 §2.3); optional directories are fine.
- **A routed directory is opened once per client and cached.** A
  long-lived component given a directory whose backing changes (an account's
  volume) keeps a dead connection after the first logout ("Broken pipe").
  Serve a protocol that opens afresh (`camellia.accounts.UserState`) and
  rebind it in the namespace (`fdio::Namespace::bind`) at each change (U6 §7).
  Call it synchronously when synchronous file I/O follows on the same
  thread: a pipelined open in a spawned task is never sent.
- **The framework stops a component's children before it**, unless it uses
  something of theirs. A component whose children hold what it must release
  on stop (the accounts daemon's crypt children hold its volume's keys) uses
  a service from their collection and handles `Lifecycle.Stop`; otherwise a
  session restart leaves the Fxfs volume bound until a reboot (U4 §7).
- A component whose **stop or destroy never finishes** is waiting on its
  execution scope (an in-flight open or framework call) or a queued start:
  bisect by destroying children one by one (H7 §2.3).
- libcosmic's iced **carries widget state across views by widget `Id`**:
  two differently built widgets sharing an `Id` (a plain and a secure text
  input) panic in layout (`Downcast widget state`). An `Id` is an identity,
  not a focus handle (U5 §8).
- iced's **text editor inserts Ctrl+<letter> as text** when it has no
  binding for it, so an app shortcut used while an editor has focus must be
  an editor `key_binding` (S2 §7). fdio resolves `..` client-side: test path
  escapes with fuchsia.io, not `std::fs`.
- The tree's **`zeroize` is a deliberate no-op fork** (empty bodies,
  visible to `//vendor/*` only): never rely on it, or on a crate's
  `zeroize` feature. Wipe secrets with `camellia_accounts/src/secret.rs`
  (U2 §3).
- **cosmic-config works on Fuchsia** in any app whose manifest sets
  `XDG_CONFIG_HOME` (its own `/data`), and a cosmic-config subscription sends
  its stored value -- the defaults, in an empty `/data` -- on start. A
  libcosmic feed Camellia replaces (theme, mode, toolkit) is switched off
  while the runtime's is installed, not assumed dead (G3a).
- **A pointer re-injector declares the real mouse** (`buttons` in priority
  order, ranges, from `MouseEvent.device_info`): Chromium aborts on a device
  with no `buttons`, where Camellia's own runtime never noticed (BR1 §8).
- **A component that hands its `/svc` to another files the other's logs and
  Inspect under its own moniker** (Chromium under the browser's): read every
  tree `ffx inspect show` returns for a moniker (`waits.merge_roots`).
- **A setting the Settings app edits is a string in `defaults.ron`.** A serde
  enum on the WM side rejects the whole document (G4b: the WM then runs on its
  compiled-in defaults); parse the string with a fallback.
- **Archivist's `fuchsia.diagnostics.ArchiveAccessor` reaches the session
  only in the `diagnostics-accessors` dictionary** (F33): offer it `from:
  "parent/diagnostics-accessors"`. A plain `from: "parent"` has no source,
  and a reader on it gets an empty snapshot, not an error --
  `WaitForReady` exposes it (M1 §10.4).
- `ffx component explore --tools` needs **`-l namespace`** for the tool to
  see the component's `/svc`; without it every call fails `NOT_FOUND`.
- **fdio's `poll` is an emulation with blind spots** (DEBT19): `POLLRDNORM`
  / `POLLWRNORM` wait on nothing, pipes and sockets map only `POLLIN`,
  `POLLOUT` and `POLLRDHUP` (`POLLHUP` and `POLLPRI` alone wait on nothing;
  a peer's close reads as `POLLIN | POLLRDHUP`), and a `ppoll` in which no fd
  can be waited on returns 0 at once, so a loop on it spins. polling (compio's
  reactor) waits on a Zircon port in Camellia's fork; anything else resting
  on `poll`/`epoll` semantics gets a device test, and Camellia code waits
  through FIDL on `fuchsia_async`.
- **tokio's I/O driver works on Fuchsia only by a narrow path** (DEBT22,
  measured for ports; Camellia's own networking stays on `fuchsia_async`,
  e.g. `fuchsia_hyper`): mio's `TcpListener::bind`, `TcpStream::connect` and
  `UdpSocket::bind` make **blocking** sockets (use `TcpSocket`, or socket2 +
  `from_std`, as hyper-util does), `UnixStream::pair` fails `EPROTOTYPE`,
  std's `set_nonblocking` fails `ENOTTY` on a socket (socket2's `fcntl`
  works), and zxio reports a local `shutdown(Write)` as `POLLHUP`, so a
  half-closed stream loses its reads under mio. Never `enable_all()` for
  every libcosmic app.
- **notify's `RecommendedWatcher` on Fuchsia is the fork's `FuchsiaWatcher`**
  (DEBT20: `fuchsia.io/Directory.Watch`, one `fuchsia_async` thread), not the
  30 s polling watcher. fuchsia.io has no event for a write in place (Fxfs
  sends `ADDED`/`REMOVED` only, so an atomic save is both), so watched files
  are polled every 2 s and watched folders' entries every 30 s; memfs closes
  a removed folder's watch without `DELETED`. A directory Camellia serves
  that apps may watch serves `Watch` (`DocumentDir` does).
- Never `git checkout`/`stash` in the Fuchsia tree (uncommitted blessed
  changes live there).

## Rust workflow — analyze first

rust-analyzer ships at
`$FUCHSIA_DIR/prebuilt/third_party/rust-analyzer/rust-analyzer` (MCP wrapper:
`prebuilt/third_party/mcp-language-server/linux-x64/mcp-language-server`).
1. **Analyze before writing**: confirm FIDL types and method names via
   hover/definition or Grep against the bindings/`.fidl` source. FIDL Rust
   bindings are renamed across versions — never guess.
2. Implement to match neighbouring code (Carnelian, `//examples/`, existing
   Camellia crates); unit-test pure logic off-device.
3. Verify with `fx build`; fix trait-bound / borrow errors by analysis.
Prefer narrow Grep/Read; delegate checkout-wide searches to the Explore agent.

## Conventions

- **Style: [STYLE.md](STYLE.md)** (Fuchsia's, every language). Format with
  `python3 src/camellia/tools/format.py` before committing; `run_all.py`'s
  host stage fails on an unformatted file. Never reformat the forks.
- Copyright header on new files:
  `// Copyright 2026 The Camellia Contributors. All rights reserved.` plus the
  BSD-style line (match `src/camellia/BUILD.gn`).
- Rust edition **2024** for all Camellia crates (`gen` is reserved).
- No emojis in source or docs unless requested.
- User-visible text in a component with a catalogue goes through `fl!`
  (`camellia_l10n/README.md`); a live language or time zone comes from
  `camellia_intl::watch_profile`, never another `PropertyProvider` loop.
- Do not invent FIDL method names; if not found in bindings, stop and ask.
- Anything edited outside `//src/camellia` is blessed per
  `third_party_patches/README.md`.
- Follow DEVELOPMENT_RECIPE.md: design doc in `documentation/` first, then
  build, tests, FEMU QA. Close-outs go in the design doc; ROADMAP.md gets a
  one-line index entry; this file changes only if the architecture or a
  standing rule does.
- Licensing: libcosmic (MPL) is reused directly; COSMIC shell apps are GPL-3.0
  and are behavioural references only (SHELL_ARCHITECTURE.md §8).
- Code review: follow `$FUCHSIA_DIR/.gemini/g-review_prompt.md` and
  `docs/development/api/{rust,fidl}.md`; commit messages per
  `docs/contribute/commit-message-style-guide.md`.
