# P7b — Settings > Apps, and more grants

Status: **done** (2026-11-22; close-out §4). Epic P. Builds on P7
(`p7_permissions.md`): per-app grants as dynamic offers, decided by the
store per account.

Operator decisions (2026-11-22):
- **Remove the ambient privileged capabilities** every app could reach.
- **One `network` permission** ("Connect to the internet"), granted per
  app like the folders; an app's privacy label must agree.
- **Separate write names**: `files.music.write` etc., each read and write.
- **Settings offers "Restart app"** after a change to a running app.

## 1. Goals

1. **No ambient authority in `#elements`.** The user layer offered every
   app `fuchsia.paver.Paver`, `fuchsia.update.installer.Installer`,
   `fuchsia.net.stack.Stack`, `fuchsia.wlan.wlanix.Wlanix`, Bluetooth
   (`fuchsia.hardware.bluetooth.Service`, `dev-bt-hci`), battery, routes,
   interfaces and `fuchsia.update.CommitStatusProvider`: inherited from the
   workbench product, used by no bundled app. A third-party app declaring
   `Paver` could rewrite the system partitions. They are no longer offered
   to `#elements` nor passed into the user layer. Apps keep audio and
   codecs.
2. **`network`**: `fuchsia.posix.socket.Provider`, `fuchsia.net.name.Lookup`
   and the `root-ssl-certificates` directory, granted only to an app that
   declares `network`. (`fuchsia.net.http.Loader`, which Play uses, was
   never routed to apps; it stays unrouted.) Play declares it (it streams).
   `app.ron` validation: `privacy.network` is true exactly when the app
   declares `network`.
3. **Write grants**: `files.music.write`, `files.pictures.write`,
   `files.videos.write`, each the folder read-write. A permission now names
   one or more capabilities (`camellia_apps::permissions`):

   | Name | Grants (as dynamic offers) |
   |---|---|
   | `files.<folder>` | `user_root` `files/<Folder>`, `r*`, as `media_<folder>` |
   | `files.<folder>.write` | the same, `rw*` |
   | `network` | `fuchsia.posix.socket.Provider`, `fuchsia.net.name.Lookup` (from the user layer's parent), `root-ssl-certificates` (`r*`) |

   A use's rights are static, so an app that writes a folder uses it
   read-write: the media `use`s leave `user_files.shard.cml` for
   `media_read.shard.cml` (every current app) and `media_write.shard.cml`
   (an app that declares a `.write`).
4. **Settings > Apps, the rest** (from P4): every app the account runs,
   each with its details (version, developer, from the image or the
   Store), the file types it opens with the default for each ("Make
   default", `camellia.settings.AssociationsManager`, now routed to
   Settings), its permissions, **Uninstall** / **Remove update**
   (`StoreInstaller`, already offered to `#privileged`), and **Restart**
   after a permission change while it runs.
5. **Restart**: `camellia.apps.AppRestarter.Restart(app_id)` (the app host,
   routed to Settings alone): asks the app to close as uninstall does
   (`AppActivator.CloseApp`: unsaved work can refuse, `APP_BUSY`), then
   launches it, with its new grants.

Non-goals: camera, microphone, removable drives (no hardware yet); a
writable media folder in the file chooser's Save (the chooser offers media
read-only; a writing app writes its folder itself).

## 2. Interfaces

- `Permissions.List` lists **every** app the account runs (not only those
  with permissions) with `version`, `developer`, `package`, `removal`
  (`NONE`, `UNINSTALL`, `REMOVE_UPDATE`); the field set grows, the call
  does not change.
- `camellia.apps.AppRestarter { Restart(app_id) -> () error LaunchError }`
  (`LaunchError` gains `APP_BUSY`).

## 3. Tests

- Units: the permission table (each name's offers, write implies read,
  network's protocols), the privacy rule, the Apps page model (defaults,
  removal, restart offered only after a change to a running app).
- The routing test: none of the removed capabilities is offered to
  `#elements` or `#user`; `AppRestarter` reaches Settings alone;
  `AssociationsManager` reaches Settings.
- T3 `grants` extended: Play sees the network (`/svc/fuchsia.posix.socket.Provider`
  connects) and Hello does not; no app sees `fuchsia.paver.Paver`.
- FEMU: a denied network grant takes Play offline at its next start; a
  write grant lets an app create a file in Pictures; Settings > Apps:
  details, Make default, Uninstall, Restart.

## 4. Close-out (2026-11-22)

Shipped as designed (§1-§3). Notes:
- **Ambient authority removed.** The user layer offers apps audio and
  codecs only; the session passes the user layer those plus the network
  pieces (sockets, name lookup, root certificates) that the `network`
  grant routes from its parent. A routing test lists every removed
  capability and asserts that the `#user` offers it inspects were found
  (a vacuous pass is not a pass).
- **Grants** are a table of capabilities per permission
  (`camellia_apps::permissions::Grant`: a folder read-only or read-write, a
  platform protocol, a platform directory). `grants_of` offers each
  capability once and lets write win over read for a folder (two offers
  of one name would fail the app's creation).
- **Shards**: `user_files.shard.cml` = `user_files_core` + `media_read`;
  an app that writes a folder takes `user_files_core` + `media_write`.
- **Restart** leaves an app that is not running alone (it would otherwise
  launch an app the user had closed); `stop_app` is shared with
  uninstall.
- **Settings > Apps** reads the library through `camellia_apps::watch` (as
  the launcher does) for each app's file types and the defaults; its
  `Library` use is optional, as the window manager offers it.

On FEMU:
- Play (declares `network`) has `/svc/fuchsia.posix.socket.Provider`,
  `fuchsia.net.name.Lookup` and `/config/ssl`; Hello has none; neither has
  Paver, the update Installer or the network stack.
- With a temporary build of Hello declaring `files.pictures.write` (and
  `media_write.shard.cml`), Hello wrote a file into Pictures; Play,
  granted Music read-only, was refused (`Permission denied`). Reverted.
- Settings > Apps: every app with version, developer and origin; Play's
  three switches; Make default turned `text/plain` to "Default"; turning
  Play's Videos off showed "Restart Play", which closed Play and started it
  again without Videos, then with them after switching back (the app
  host's log shows each launch's grants); Uninstall on Sample asked Keep /
  Delete / Cancel and, with Keep, removed it and its decisions.

Tests: units (the permission table, grants_of, the privacy rule, the
offers of each kind, the Apps page model); the routing test (§3); the T3
`grants` extended with the network; the golden `apps_page`.

Not exercised on device: an app declining a restart (`APP_BUSY`, the
uninstall path's mechanism, P3b); Remove update from Settings (needs an
image app updated from the repository).

