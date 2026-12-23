# store-ctl

`store-ctl` is the operator's tool for the store daemon: install, update
and uninstall apps, browse the catalogue, run the update check, decide
permissions, and start a system update, from `ffx`. It runs inside
`camellia_store_ctl`, a namespace in the session that gets
`camellia.apps.Installer` (the URL-taking one, which only this tool has),
`Catalog` and `Apps` from `camellia_store`. Users use the Store app and
Settings > Apps instead.

How to publish what it installs (new app versions, new apps, system
images): `camellia_store/README.md`, "Publishing".

```sh
C="ffx component explore core/session-manager/session:session/camellia_store_ctl \
    -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_store_ctl"
$C -c "store-ctl list"
$C -c "store-ctl catalog refresh"
$C -c "store-ctl catalog"
$C -c "store-ctl install <package>"
$C -c "store-ctl install fuchsia-pkg://camelliadesktop.org/<package>?hash=<meta.far hash>"
$C -c "store-ctl uninstall <package> keep|delete"
$C -c "store-ctl listing <package>"
$C -c "store-ctl system-update [fuchsia-pkg://.../update?hash=<hash>]"
$C -c "store-ctl restart"
$C -c "store-ctl check-updates"
$C -c "store-ctl permissions"
$C -c "store-ctl allow|deny <app id> <permission>"
```

If `ffx component explore` says the instance is not resolved, run
`ffx component resolve core/session-manager/session:session/camellia_store_ctl`
first.

- `catalog` (P2) lists what the last good catalogue offers against what is
  pinned, with "update available"; `catalog refresh` fetches it now (the
  store also does at boot). A refused or unreachable catalogue keeps the
  last good one.
- `install <package>` installs the catalogue's version of it.
- `install <url>` takes a **pinned** URL in Camellia's repository. It fetches the
  package under `staging.camelliadesktop.org` (only the blobs not already on
  disk), records it in the store's `installed.ron`, then pins it; the next
  launch runs it, offline too. Installing another hash of an installed
  package is an update.
- Installs and uninstalls are the **logged-in account's** (P3); with nobody
  logged in they are refused.
- `uninstall <package> keep|delete` (P3, P3b): a running repository app is
  asked to close (`APP_BUSY` if it declines, and nothing changes), then
  removed; its hidden folder is deleted, and its documents kept in
  `Application Data/Uninstalled/<app name>` (`keep`) or deleted.
- `install` refuses (`ID_TAKEN`) a package whose app id belongs to another
  package (P3b: one id, one package). It leaves the
  account's library at once; pkg-cache cannot drop a pin, so the pin goes
  at the next boot once no account has the package, and the first GC after
  that reclaims its blobs. For an image app it removes the account's update.
- `listing <package>`: the whole catalogue entry (listing, screenshots).
- `system-update` (P0b) stages a system update (with no URL, the
  catalogue's release) in the background with the
  reboot held; when it is staged a "Restart to update" notification asks.
  `restart` does what its Restart now does. FEMU needs a UEFI boot to take
  an update (`documentation/p0_software_delivery_spike.md` §11.5).
- `list` shows every pinned URL and who installed it, or `(image)` for the
  image's own preinstalled version.
- `check-updates` (P6) runs the automatic update check now: refresh the
  catalogue, install the account's app updates (strictly newer versions),
  start a newer system release; it prints what it updated. Offline it
  fails (`Unavailable`) and changes nothing.
- `permissions` (P7) lists each app this account runs with its declared
  permissions, granted or denied; `allow` / `deny` changes one, for the
  next time the app starts (Settings > Apps does the same, and offers to
  restart it).
- `size <app id>` (M1) prints one app's sizes in bytes, as Settings > Apps
  shows them: its package (uncompressed, each file once), the part of it
  shared with another app's package, and this account's data and documents
  folders, measured now.
- `disk` (M1) checks free space now, as the store's update timer and every
  install do: the logged-in account's volume (the store's own data with
  nobody logged in), its level (`ok`, `low` below the smaller of 10% and
  2 GiB, `critical` below 500 MiB, where installs are refused with
  `NoSpace`), and a notification when the level gets worse. `disk simulate
  <bytes>` makes the store read that as the free space until `disk clear`
  or a restart, for tests; the disk itself is untouched.

The device needs a repository named `camelliadesktop.org` with
`staging.camelliadesktop.org` as a second name: `camellia_store/README.md`
§0-§1.
