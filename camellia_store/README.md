# camellia_store

The store daemon (Epic P): the one owner of which app versions this device
runs, of the catalogue, of automatic updates, of each account's permission
decisions, and of the system update. A static, eager child of
`camellia_session`, in **base** (it updates by OTA, never itself from the
store). Design: `documentation/p0_software_delivery_spike.md` (the
architecture) and `p1`...`p7c_*.md` (each step).

## What it does

- **Pins the installed set at boot.** pkg-cache's upgradable packages
  (`PackageCache.SetUpgradableUrls`) get every account's installed apps
  and every image app at its image version. A launch resolves the pinned
  version, offline too. Pins are insert-only and not persisted, so the
  union is set again at every boot (`installed.rs::plan`).
- **Serves the app collections' resolver** (`camellia_app_resolver`):
  each connection goes to pkg-cache's full resolver, the only one that
  honours the pins (blessed `pkg-cache-full-resolver.patch`).
- **Installs, updates, uninstalls** for the logged-in account: a new
  version is fetched under the staging name `staging.camelliadesktop.org`
  (only missing blobs), recorded in `installed.ron`, then pinned; uninstall
  stops the app (it may decline) and removes its folders through the app
  host (`installer.rs`).
- **The catalogue** (`fuchsia-pkg://camelliadesktop.org/catalog`):
  refreshed at boot, by the update check and on request; the last good
  copy and its icons are kept for offline browsing (`catalog_service.rs`).
- **Automatic updates** (`check.rs`): an armed timer (2 min after boot,
  1 min after a login, then every 6 h; offline retries from 15 min,
  doubling) refreshes the catalogue, installs the logged-in account's app
  updates at **strictly newer** versions (applied on next launch, one
  notification), and starts a system update when the catalogue's release
  is newer than the running one.
- **Permissions** (`apps_service.rs`): the logged-in account's decisions,
  kept on its own volume (`UserState.store`); the effective grants the
  app host routes to an app at launch.
- **The system update** (`system_update.rs`): `fuchsia.update.installer`
  with the reboot held, then a "Restart to update" notification.
- **App sizes** (M1, `sizes.rs`): each listed app's package (uncompressed,
  each file once) and the part shared with another app's package, from
  `meta/contents`, read at the first `Apps.List` and kept per version;
  `Apps.GetStorage` asks the app host for its folders.
- **Free space** (M1, `disk_space.rs`, `space.rs`): the logged-in
  account's volume on the update timer and before every install, update
  and system update; a notification when it gets low (below the smaller
  of 10% and 2 GiB) or critical (500 MiB), where installs are refused
  (`NO_SPACE`).

## Protocols (`camellia.apps`) and who gets them

| Protocol | Holders | For |
|---|---|---|
| `Installer` | `store-ctl` only | install by pinned URL, any system update URL (the operator's); M1's free-space check and its test override |
| `StoreInstaller` | the Store app, Settings | catalogue installs, uninstall, the offered system update |
| `Catalog` | the Store app, `store-ctl` | browse, listings, icons |
| `Apps` | Settings, `store-ctl` | every app with details and permissions; grant / revoke |
| `Grants` | the app host only | what an app is granted, at each launch |
| `PackagedApps` | `camellia_settings` | the pinned apps' metadata, for the library |
| `app_icons` (dir) | the WM (shell), the user layer (Files) | each app's own icon |

Privilege is routing; `src/routing.rs` holds the manifests to this table
(parsed with `testing/camellia_cml`).

## State

| Where | What |
|---|---|
| `/data/installed.ron` | the installed set, per account (machine-wide: boot pins every account's installs before anyone logs in) |
| `/data/catalog.ron`, `/data/catalog_icons/` | the last good catalogue and its icons |
| `/data/app_icons/` | the pinned apps' icons (served as `app_icons`) |
| the account's volume, `state/system/store/permissions.ron` | that account's permission decisions (bound at `/user_state` while it is logged in) |

## Inspect

`ffx inspect show core/session-manager/session:session/camellia_store`:
`boot/` (the pins set at boot), `installs`, `uninstalls`, `catalog_*`,
`updates/` (`checks`, `last_result`, `next_check_s`, `apps_updated`,
`running_version`), `account/decisions_bound`, `system_update`,
`disk_space/` (`free_bytes`, `total_bytes`, `level`).

## Source map

| File | |
|---|---|
| `main.rs` | boot (pins), the packaged-apps list, following the account, serving |
| `installer.rs` | `Installer`, `StoreInstaller`: install, uninstall, pins, the system update's start |
| `catalog_service.rs` | `Catalog`, what the catalogue offers this device |
| `check.rs` | the update timer and check |
| `apps_service.rs` | `Apps`, `Grants`, the account's decisions |
| `disk_space.rs` | the free-space check and its notification |
| `installed.rs`, `packaged.rs`, `catalog.rs`, `permissions.rs`, `updates.rs`, `system_update.rs`, `sizes.rs`, `space.rs` | pure rules and helpers, unit-tested |
| `routing.rs` | the routing tests |

---

# Publishing: new app versions, new apps, new system images

There is **one** repository for everything: the system image, the apps and
the catalogue, signed with one TUF root. Its hosting on Cloudflare R2
(`pkg.camelliadesktop.org`) and the one-command release are **P0c**, and a
release image that trusts it out of the box is **P0d** (both open,
ROADMAP_WM.md). Until then you publish to a **local test repository** that
the device trusts by registration. Everything below works today on FEMU.

All commands run from `$FUCHSIA_DIR` unless stated otherwise.
`store-ctl` is:

```sh
S=core/session-manager/session:session
C="ffx component explore $S/camellia_store_ctl -l namespace \
    --tools fuchsia-pkg://fuchsia.com/camellia_store_ctl"
# $C -c "store-ctl <verb>"; run `ffx component resolve $S/camellia_store_ctl` once if needed
```

(For the **tests**, the harness does all of this itself with a throwaway
repository and fresh keys in the build directory: `run_all.py --only
repository`, `testing/golden/repository.py`. What follows is for a
repository whose keys you keep.)

## 0. Once: the repository and its keys

```sh
R=~/camellia-repo                      # anywhere; keep it between releases
ffx repository create $R               # creates $R/keys (root, targets, snapshot, timestamp)
```

The keys are the trust root of every Camellia device. For anything beyond a
throwaway test, keep them encrypted with `age` and offline copies
(`p0_software_delivery_spike.md` §11.5, "Keys"):

```sh
tar -C $R -c keys | age -p > ~/secure/camellia-repo-keys.tar.age
# to publish: age -d ~/secure/camellia-repo-keys.tar.age | tar -x -C /dev/shm
```

## 1. Serve it to the device

```sh
ffx repository server start --address "[::]:8084" --repository camellia-test \
    --repo-path $R --trusted-root $R/repository/1.root.json \
    --alias camelliadesktop.org --alias staging.camelliadesktop.org
```

The device must know the repository under **both** names: Camellia's apps
are `fuchsia-pkg://camelliadesktop.org/...`, and the store fetches new
versions under `staging.camelliadesktop.org`. After every emulator
**restart** (which also wipes `/data`), register it again:

```sh
ffx target repository register -r camellia-test \
    --alias camelliadesktop.org --alias staging.camelliadesktop.org
```

(`ffx target reboot` keeps both the registration and `/data`.) Leave
`fx serve` running too: it serves `fuchsia.com`, which the system update's
contents use (§4).

## 2. A new version of an app

1. **Bump `version` in the app's `app.ron`** (`major.minor.patch`). Devices
   update automatically only to a **strictly newer** version: a rebuild at
   the same version is offered by the Store's Update button but never taken
   automatically (taken, it could replace a newer image build with an older
   repository one; p6 §6). Write `release_notes`.
2. Build: `fx build`. This rebuilds the app's package **and the
   catalogue**, which names every app at the exact hash just built.
3. Publish the app's package and the catalogue, from the **output
   directory** (the manifests name their blobs by paths relative to it):

   ```sh
   cd out/workbench_eng.x64-balanced
   ffx repository publish --trusted-keys $R/keys \
       --package obj/src/camellia/<app dir>/<package>/package_manifest.json \
       --package obj/src/camellia/camellia_catalog/catalog/package_manifest.json \
       $R
   ```

   Always publish the catalogue **from the same build** as the apps it
   names: it lists their hashes. Publishing several apps is several
   `--package`s.
4. **Trigger the update** (any of):
   - wait: the store checks 1 min after a login and every 6 h after;
   - `$C -c "store-ctl check-updates"`: the same check, now (it prints what
     it updated);
   - the Store app's **Updates** page (it checks again when opened), then
     **Update** or **Update all**.
5. The new version runs at the app's **next launch** (a running app keeps
   its open package). One notification names the apps updated.

What changes with a version:
- A **new permission** in `app.ron` is not granted by the update; the
  user allows it in Settings > Apps (an image app keeps only what its
  image version declared).
- The **app id** must not change (P3b: the store refuses it).

## 3. A new app (not in the image)

1. Give it a directory with `app.ron` (`camellia_apps/README.md`; id
   `org.camelliadesktop.<Name>`; permissions it needs, with reasons) and
   `icon.svg` (an SVG document, at most 64 KiB), and build its package
   with `camellia_app_package()` (`camellia_apps/camellia_app_package.gni`),
   as `camellia_sample/` does.
2. Add it to the catalogue's `_apps` in `camellia_catalog/BUILD.gn` (and
   **not** to `base_packages.gni`: a repository-only app is in neither base
   nor cache). Add its package to `//src/camellia:camellia` so `fx build`
   builds it.
3. `fx build`, then publish its package and the catalogue (§2.3).
4. Users install it from the Store (Explore; Install shows what it asks for,
   and installing is consent) or `$C -c "store-ctl install <package>"`.

To **preinstall** an app instead (in the image, still updatable), list its
package in `base_packages.gni`'s `camellia_cache_packages` and the
`camellia_apps` test list; it then ships with each system image.

## 4. A new system image

The base (the session, the WM, the store, the shell, Settings, the Store
app, the greeter) changes only by a system update.

1. Build: `fx build`. The build's `update` package names the whole image.
2. Its hash, from `fx serve`'s repository (it serves `fuchsia.com`):

   ```sh
   ffx repository package list --repo-path out/workbench_eng.x64-balanced/amber-files \
       --full-hash | grep '^update/0 '
   ```

   The update package also names the image's **preinstalled apps**, under
   `camelliadesktop.org`, and the update fetches them at the new image's
   hashes. So publish them to your repository first (each of
   `camellia_cache_packages`' package manifests, with the catalogue, as in
   §2.3), or, in development, register `fx serve`'s repository under
   `camelliadesktop.org` and `staging.camelliadesktop.org` as well
   (README.md section 9). Without either the update fails at `fetch`
   (`RepositoryNotFound` for `camelliadesktop.org`).
3. Start the update on the device:

   ```sh
   $C -c "store-ctl system-update fuchsia-pkg://fuchsia.com/update?hash=<hash>"
   ```

   It downloads and stages the new image in the background (only changed
   blobs) with the reboot held, then posts **"Restart to update"**
   (Restart now / Later). `store-ctl restart` does what Restart now does.
   Either restarts through `camellia.accounts.Session.Shutdown` (F7): every
   app is asked to close first; if one declines (unsaved work) the
   notification becomes "Some apps did not close" with **Restart anyway**,
   and `store-ctl restart` fails with `APP_BUSY`. The store holds no
   `statecontrol.Admin`.
4. **FEMU takes an update only from a UEFI boot** (the default boot has no
   partitioned disk; the paver fails `stage`):

   ```sh
   ffx emu start --headless --uefi --device local/camellia_emu_large.json \
       --vbmeta-key third_party/android/platform/external/avb/test/data/testkey_atx_psk.pem \
       --vbmeta-key-metadata third_party/android/platform/external/avb/test/data/atx_metadata.bin
   ```

   The UEFI emulator is plain QEMU with **no display** (no virtual GPU, so
   Scenic waits for one forever): run it `--headless` and drive it from the
   host; the notification and the Store cannot be seen there, and
   `ffx target screenshot` hangs. Goldens stay on the default boot.
   After the reboot `system-update-committer` commits the new slot, or the
   bootloader falls back.

**Automatic system updates** (the store starts one by itself) need two
things that do not exist yet:
- the catalogue naming the release (`system: (version, update)`): the
  store and the Store app read it, but `make_catalog.py` has no input for
  it yet; P0c's release command adds it;
- a running image whose product version is `major.minor.patch`: developer
  builds report a timestamp, which the store never treats as older (by
  design, a developer image never updates itself); P0d sets it.

Until then a system update is started by hand (step 3).

## 5. Checking what happened

```sh
$C -c "store-ctl catalog"        # what the catalogue offers vs. what runs
$C -c "store-ctl list"           # every pin and who installed it
$C -c "store-ctl permissions"    # each app's permissions for this account
ffx inspect show $S/camellia_store
ffx log --filter camellia_store dump | grep -E "P0|P2|P6"
```

A launch of an updated app shows `authority = upgradable` in
`ffx inspect show bootstrap/pkg-cache`, and `ffx component show <app>`
its new Merkle root.
