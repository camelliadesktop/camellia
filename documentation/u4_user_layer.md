# U4 — The user layer

Status: **done (2026-11-01)**. Epic U, ROADMAP_WM.md. Builds on U0
(§7.4: a dynamic per-user child receives the volume root by dynamic offer and
backs `#elements` storage with it), U1 (§6.4 logout order), U2 (the daemon
and `user_root`), S1 (the files service and the storage layout) and H7 (the
window manager survives what this tears down). Acceptance (roadmap): logout
with five apps destroys every app component and viewport, the panel
relaunches, the system layer never restarts.

Decisions (operator, 2026-10-31):

| Question | Decision |
|---|---|
| Boot before the greeter (U5) | **No user until `accounts-ctl login`**; the test harness creates and logs in its own account. No auto-login |
| What moves per user now | **Apps and files**: `element_manager`, `#elements` (storage on the user volume), the files service, `files-ctl`. Notifications, settings overrides, window geometry, favourites stay system-wide until U6 |
| Open apps at logout | **Asked to close first** (the A8 close request, which an app may decline); a decline cancels the logout and is reported; `force` closes anyway |

## 1. Goals and non-goals

Goals:
- `camellia_session` is the system layer; one `user:session` child, created
  at login and destroyed at logout, is the user layer.
- The user's apps, their two folders, the media folders and the files
  service run on the unlocked volume; nothing of theirs is on the system
  volume (`/data/users/default` goes).
- Logout asks every app window to close, then destroys the user layer, then
  locks the volume (U1 §6.4); the system layer (window manager, settings,
  notifications, fonts, accounts, app host, supervisor) never restarts.
- The shell surfaces relaunch when the account changes (they will carry
  per-user state in U6).
- Every path that reached `element_manager` or `#elements` keeps working:
  the launcher, the dock, hotkeys, Open With, the supervisor, `ffx session
  add`.

Non-goals: the greeter and lock screen (U5), per-user settings,
notifications and window geometry (U6), more than one logged-in user.

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| Nothing can be routed statically *from* a dynamic child | CF | System components reach the user layer at runtime: `Realm.OpenExposedDir(user:session)` |
| A dynamic offer carries a directory, with rights and `subdir`, from a static sibling into a collection child; that child can declare `storage` on it for its own `#elements` | U0 §7.4 (`camellia_cf_probe_tests`) | `user_root` from `#camellia_accounts` by dynamic offer; app storage declared inside the user layer |
| Storage paths are the moniker relative to the declaring component (`elements:<id>/data`) | U0 §7.4 | Every user volume has the same layout; the user layer's name never appears |
| `element_manager` needs `GraphicalPresenter`, its parent's `Realm`, the `stopped` event stream, optional `data` | `element_manager.cml` | All three are offered down into `#user`, and on to it inside the layer |
| The session exposes `fuchsia.element.Manager` for `ffx session add` | `camellia_session.cml` | The app host serves it, forwarding to the current user's `element_manager` |
| `WindowManager.Close` follows the A8 path: an app that called `WatchCloseRequested` may `CancelClose`; one that does neither is closed at the deadline | `window.fidl` | Logout's "ask first" is one new WM verb over the existing mechanism |
| The window manager restarts its shell on bring-up | H7 §2.1 | Relaunching the shell on an account change reuses that path |

## 3. Design

### 3.1 Topology

```
camellia_session (system layer)
├── camellia_wm, camellia_settings, camellia_notifications, fonts, icons,
│   wallpapers, media player, camellia_supervisor, camellia_app_host,
│   camellia_accounts, the *_ctl tools
└── collection user (transient, static_and_dynamic offers)
    └── session = camellia_user_session   created at login by camellia_accounts
          dynamic offer: user_root (rw) from #camellia_accounts
          ├── element_manager
          ├── camellia_files_service   uses user_root from parent
          ├── camellia_files_ctl
          ├── storage data, documents  from #camellia_files_service user_root
          └── collection elements      the user's apps
```

`camellia_user_session` is a realm with no program. It exposes
`fuchsia.element.Manager` (from `element_manager`) and
`fuchsia.component.Realm` (from framework), which the app host opens at run
time. Everything the apps and `element_manager` used from the session is
offered to `#user` and on inside the layer, unchanged.

### 3.2 Login and logout (`camellia_accounts`)

The daemon gets the session's `fuchsia.component.Realm` (its collections
are `user` only) and, for logout, `camellia.window.WindowManager`.

- **Login** (after U1 §6.2's mount): `CreateChild(user, "session",
  camellia_user_session)` with a dynamic offer of `user_root` from
  `#camellia_accounts`. A failure unmounts and is `INTERNAL`.
- **Logout** (`Session.Logout(force)`):
  1. `WindowManager.CloseApps()` (new, §3.4): every app window gets the
     close request; the reply lists the windows that declined.
  2. Declined and not `force`: the logout stops, the session stays as it
     was, and the reply is the new `AccountError.APPS_STILL_OPEN`.
  3. `DestroyChild(user:session)`: every app, `element_manager`, the files
     service. Their connections into the volume close with them.
  4. U1 §6.4 as before: `user_root` withdrawn, volume shut down, crypt
     child destroyed.
- **Start-up**: any `user:*` child left by a crashed daemon is destroyed
  (its volume shut itself down, U0 §7.3).

### 3.3 The app host as the gate

`Launch`, `Open` and the forwarded `fuchsia.element.Manager` open
`user:session`'s exposed directory through the session's `Realm` on each
call, and from it the user layer's `Realm` (for `elements:<id>`) and
`element_manager`. With no user layer:
`LaunchError.NOT_LOGGED_IN` (new), `OpenError.NOT_LOGGED_IN` (new), and
`ManagerError.NOT_FOUND` for a forwarded proposal (the enum has nothing closer).

### 3.4 Window manager

- `WindowManager.CloseApps() -> (struct { declined vector<WindowInfo> })`:
  close every application window (not shell surfaces, not Settings) through
  the A8 path, and reply once each has closed, declined, or been closed at
  its deadline. Rides the existing protocol (budget unchanged).
- Watches `camellia.accounts.Session.WatchState`; when the active account
  changes (login, logout, a different user), it destroys and relaunches its
  shell surfaces.

### 3.5 Files service

Uses `user_root` (rw) from its parent instead of its own storage; lays it
out and sweeps staging exactly as S1/S2 did. `/data/users/default` and the
service's `data` storage go.

### 3.6 Tools and harness

- `accounts-ctl logout [--force]`.
- `files-ctl` lives at `.../session:session/user:session/camellia_files_ctl`.
- The golden harness and `run_all` log in a `Golden` account (created if
  missing) before anything that launches an app; element monikers are
  `user:session/elements:<id>`.

## 4. Performance

Login adds one `CreateChild` (milliseconds; U0 measured child creation at
~4 ms). Launch adds one `OpenExposedDir` per call. Logout is bounded by the
A8 close deadline when an app is slow.

## 5. Security

- The user's apps, storage and files service exist only while the volume
  is unlocked, and only inside `user:session`; logout destroys them before
  the volume locks.
- The session's `Realm` goes to the accounts daemon (create and destroy the
  user layer) and the app host (open it); the only session collection is
  `user`, so neither can create anything else.
- `WindowManager` (privileged) goes to the accounts daemon for `CloseApps`
  only.
- `#elements` gets nothing new; its capabilities are the ones it had.

## 6. Tests

- Hermetic (`camellia_accounts_tests`): login creates `user:session`, logout
  destroys it before the volume locks; a declined close cancels logout
  (fake WindowManager), `force` does not.
- Hermetic (`camellia_app_host_tests`): restructured onto a test user layer;
  `NOT_LOGGED_IN` with none.
- Hermetic (`camellia_files_service_tests`): `user_root` from a fake volume.
- Unit (WM): the `CloseApps` bookkeeping.
- Device (golden `logout`): five apps open; logout; every element and
  viewport gone, the panel relaunched, the window manager and settings never
  restarted (their start counts); login again, an app launches.

## 7. A stop must lock the volume (found here)

`ffx session restart` (the golden harness's `--reset`) destroyed the
session while a user was logged in, and the next login failed with
`Volume.Mount: ALREADY_BOUND`, a minute later and indefinitely: Fxfs still
held the volume, no daemon or crypt process was left, and nothing outside
Fxfs can unmount it (`Volumes.Remove` refuses a mounted volume). The
account was unusable until a reboot. The framework stops a component's
children before the component, so the crypt child died first and nothing
shut the volume down.

Fix, fshost's own: the daemon `use`s the `fuchsia.fxfs.CryptService`
service from its `#crypt` collection (never called; it is the dependency
that orders the stop), asks for `lifecycle: { stop_event: "notify" }`, and
on `Lifecycle.Stop` shuts the volume down with `Admin.Shutdown`, its keys
still alive, then exits. The user layer, which depends on the daemon through
its dynamic offer, has already stopped by then. A daemon *crash* can still
leave the volume bound (recorded as a limit; a reboot clears it).

## 8. Results (2026-11-01, FEMU)

- **Device, by hand**: create and log in an account; `ffx session add`
  (forwarded by the app host) starts Hello at
  `user:session/elements:org.camelliadesktop.CosmicHello`; the WM relaunches
  the shell on the account change; `files-ctl` at its new moniker writes to
  the user's volume; logout asks Hello to close, destroys the layer and locks
  the volume in 341 ms. A session restart now locks the volume first, and the
  next login succeeds.
- Golden `logout` (new `accounts` harness step): five apps; the multi-window
  app's close confirmation declines and nothing changes; a forced logout
  leaves no user layer and no window, the wallpaper draws again, the window
  manager's present count never goes back (no restart); login, `Mod+H`
  launches Hello. 13 steps pass. `wm_restart` and `open_with` pass on the new
  topology.
- `camellia_accounts_tests`: 8/8, with "an app that declines to close stops
  the logout unless forced" (a fake `WindowManager`).
- `camellia_app_host_tests`: 3/3 on a test user layer the test creates and
  destroys, with "nothing launches with nobody logged in, and a new login
  starts clean" (`NOT_LOGGED_IN`, and `fuchsia.element.Manager` forwarded).
- `camellia_files_service_tests`: 2/2 with `user_root` from a stand-in
  volume.
- `camellia_wm_tests`: 740/740 with the `CloseApps` bookkeeping cases.
- `run_all.py`: GREEN: build check, 39/39 unit and e2e packages, 37 golden
  scenarios (every scenario now runs in the harness's logged-in user layer).

Findings:
- §7: a component that holds a resource its children serve must make the
  framework stop it first (use something of theirs) and release the
  resource on `Lifecycle.Stop`.
- The harness logs in its own `Golden` account (created on a device with no
  accounts) before anything that launches an app, and after every session
  restart (`device.ensure_logged_in`).
- A shell surface that has just relaunched publishes its Inspect tree a
  moment later; the harness's waits now retry an unreadable tree until their
  deadline.
