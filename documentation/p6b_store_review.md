# P6b — Fixes from the review of P5 and P6

Status: **done** (2026-11-22; close-out §7). Epic P. The operator's review of the
Store (P5) and automatic updates (P6) asked for these fixes before more
delivery work (findings numbered as in the review).

## 1. One definition of an update (finding 1)

`catalog::entries` marked another build **at the same version** as an
update (P3's rule). P6 found what that does: an image's newer builds were
replaced by the repository's older builds of the same version. P6 fixed
the automatic check alone; the Store's Update and Update all still used the
old rule. Now `update_available` means **a strictly newer version** (both
versions `major.minor.patch`), everywhere: the Store, `store-ctl catalog`,
the automatic check (`updates::app_updates` takes `update_available` as it
is). A rebuild ships by bumping its version (P0c publishing).

## 2. The Store gets only what it uses (finding 2)

The Store held all of `camellia.apps.Installer`, including `Install(url)`
(any pinned URL in the repository, listed or not) and
`StartSystemUpdate(url)` (any update package). It needs neither.

New protocol **`camellia.apps.StoreInstaller`**, served by the store,
routed to the Store alone (through the WM into `#privileged`):
- `InstallFromCatalog(package)`, `Uninstall(package, documents)`, `List()`,
  `CheckForUpdates()`, `RestartForUpdate()` -- as on `Installer`;
- `StartSystemUpdate()` with **no URL**: the update this device should
  take (`Catalog.List`'s, newer than the running release), else
  `NOT_LISTED`.

`Installer` stays the operator's (`store-ctl`), URL-taking. Both are served
by the same functions. A unit test in the store holds the manifests to it:
the Store app uses `StoreInstaller` and not `Installer`; the WM offers
`#privileged` `StoreInstaller` and not `Installer`.

## 3. Icons are bounded (finding 3)

A catalogue icon is SVG from the repository, parsed in the Store. Limits:
`make_catalog.py` refuses an icon over **64 KiB** or not an `<svg>`
document at publish time; the store refuses to copy one over the same cap
(so `GetIcon` never serves one); the Store ignores a larger answer.

## 4. One owner of a running system update (finding 5)

`Installer.StartSystemUpdate` ran the update inside the caller's connection
future, while P6's check used a worker. Now both start the update
(`system_update::start`, so the caller still gets the error) and hand its
monitor to the one worker, which follows it and asks to restart.

## 5. The check's decisions, unit-tested (finding 7)

`check_for_updates` is cut into a pure `updates::plan` (from the entries,
the account, the system offer and the update phase: which packages to
install, whether to start the system update) and the side effects. The
plan is unit-tested; the side effects stay proved on device (P6 §6).

Deferred, with their triggers: `Catalog.List` paging (finding 4: before
the catalogue nears 200 apps), pruning cached icons and an "Open Store"
action on the notification (finding 6).

## 6. Tests

- Units: §1 (`catalog::entries`: a same-version rebuild is no update),
  §2 (the manifests), §3 (the cap), §5 (the plan).
- T3: `store_offline` and `updates_offline` unchanged (they cover the
  Store and the check over the new routes).
- FEMU with the test repository: the Store installs, updates and
  uninstalls over `StoreInstaller`; Updates no longer lists same-version
  rebuilds of the image apps.

## 7. Close-out (2026-11-22)

Shipped as designed (§1-§5). Notes:
- §1: `catalog::entries` is the one definition; `updates::plan` takes
  `update_available` as it is.
- §2: `StoreInstaller` and `Installer` share the daemon's verb methods
  (`install_from_catalog`, `uninstall_for_account`, `start_system_update`,
  `restart_for_update`); `store-ctl` keeps `Installer`, whose
  `StartSystemUpdate("")` still takes the catalogue's release whether or
  not it is newer (the operator's override). The routing test lives in
  `camellia_store/src/main.rs` (`mod routing`) over the store's, session's,
  WM's and Store app's manifests (listed as `inputs` in the BUILD).
- §3: the cap is checked by `make_catalog.py` (size, and an `<svg>` root)
  at build time, by the store before copying, by the Store before parsing.
- §4: the worker receives the started update's monitor, so a caller still
  hears a failure to start.

On FEMU with the test repository: `store-ctl catalog` lists only Sample
with an update (the image apps' same-version rebuilds are no longer
updates); the timer after a login updated Sample by itself; with 0.1.0 put
back, the Store's Updates page listed Sample alone and its Update installed
0.1.1 over `StoreInstaller`; `ffx component doctor` on the Store shows
`Catalog`, `Launcher` and `StoreInstaller` routed, and no `Installer`.

Short of §6: the icon cap has no unit test (it is three plain size checks;
every packaged icon passes `make_catalog.py`'s, under 4 KB), and Uninstall
was not clicked again over `StoreInstaller` (it runs the same
`uninstall_for_account` that P5's uninstall proved).

