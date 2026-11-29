# P6 — Automatic updates

Status: **done** (2026-11-22; close-out §6). Epic P. Inputs: P0/P0b (pins, the staging
name, the system update with "Restart to update"), P2 (the catalogue), P3
(per-account installs), P5 (the Store). Operator decisions (2026-11-21):
**automatic download, then "Restart to update"**; no channels yet (P8).

## 1. Goals and non-goals

Goals:
- The store checks for updates **by itself**, on an armed timer (one
  deadline, re-armed after each check; no poll loop): a refreshed
  catalogue, then every app with an update for the logged-in account is
  installed (fetched, pinned), and a newer system release is downloaded
  and staged.
- **Apps apply on next launch**: a pin changes what the next launch
  resolves; a running app keeps its open package until it is closed.
- One **notification** when apps were updated ("Sample was updated"; "3
  apps were updated: ..."). The system update keeps P0b's "Restart to
  update" notification.
- `Installer.CheckForUpdates()` runs the check now (the operator's
  `store-ctl check-updates`, tests).

**Acceptance:** with the test repository, an installed app with a newer
version in the catalogue is updated without the user doing anything (the
check run by `store-ctl check-updates`, and by the timer after a login),
the notification appears, and the app's next launch runs the new version;
offline, a check fails quietly and is retried sooner.

Non-goals: a setting to turn automatic updates off (with Settings > Apps,
P7), update channels (P8), metered-network awareness, updating while
nobody is logged in (apps are per account: their updates wait for the
account), a "last checked" line in the Store.

## 2. When it checks

| Event | Next check |
|---|---|
| Boot | 2 min (after the session has settled) |
| An account logs in | 1 min (its apps are now known), replacing a later deadline |
| A check that reached the repository | 6 h |
| A check that could not (offline) | 15 min, doubling up to 6 h |

The deadline is monotonic (FEMU and the NUC do not suspend yet; a boot
clock is the change when suspend arrives). Pure in `updates.rs`, unit-tested.

## 3. What a check does

1. `refresh_catalog()` (P2). Unavailable: offline, back off (§2), nothing
   else. Invalid: keep the last good one, same backoff.
2. **Apps**, if an account is logged in: every catalogue entry with
   `update_available` (P3's rule, for an app this account runs, image apps
   included) at a **strictly newer** version (another build at the same
   version stays a manual update in the Store, §6) is installed
   with the existing `install` (one at a time, under the store's lock). If
   the account changes during the check it stops. Failures are logged and
   counted; the rest go on.
3. **System**: if the catalogue's `system.version` is **newer** than the
   running release (`fuchsia.buildinfo.Provider`'s `product_version`, both
   as `major.minor.patch`), and no system update is running or waiting,
   start it (P0b: staged, then "Restart to update"). A running version that
   is not a semver (a developer build: a timestamp) never updates
   automatically; the operator's `store-ctl system-update` still does.
4. Notify the updated apps, if any (E5 `Notifier`, normal urgency, no
   action).

`Catalog.List`'s system update becomes **the update this device should
take**: the catalogue's only when it is newer than the running release
(the Store's "Update the system" button was shown for any).

## 4. Interfaces

- `camellia.apps.Installer.CheckForUpdates() -> (UpdateCheck) error
  CatalogError`; `UpdateCheck { 1: updated vector<name>; 2: failed
  vector<name>; 3: system_update_started bool }`.
- `fuchsia.buildinfo.Provider` offered to `camellia_store` (the session
  already has it).
- Inspect `updates/`: `checks`, `last_result` (`updated`, `up_to_date`,
  `offline`, `invalid`, `no_account`), `next_check_s`, `apps_updated`,
  `app_update_failures`, `running_version`.
- `store-ctl check-updates`.

## 5. Tests

- Units: the schedule (§2), the version rule (§3.3), the notification text.
- T3 `updates_offline`: the harness has no repository: `CheckForUpdates`
  answers `UNAVAILABLE`, `updates/last_result` reads `offline`.
- On FEMU with the test repository: the acceptance (§1).

## 6. Close-out (2026-11-22)

Shipped as designed: `camellia_store/src/updates.rs` (the schedule, the
version rules, the notification text; unit-tested), the timer and the
check in the daemon (`update_timer`, `check_for_updates`, a
`system_updates` worker so a staged update waiting on the user never holds
a check), `Installer.CheckForUpdates`, `fuchsia.buildinfo.Provider` to the
store, `Catalog.List` offering the system update only when it is newer,
`store-ctl check-updates`, and a `store` step in the golden harness.

On FEMU with the test repository:
- **The timer**: after a login (next check re-armed to 59 s), with Sample
  0.1.0 installed and no catalogue yet on the fresh device, the one check
  fetched the catalogue, updated Sample to 0.1.1 and showed the toast; the
  next check was set 6 h out.
- **`store-ctl check-updates`**: `updated: camellia_sample`; the next
  launch of Sample ran Merkle root `6b328b...`, 0.1.1's build.
- The running release reads `2026-09-20T09:20:47+00:00` (a developer
  build's timestamp), so no system update started, as designed.

Found on the way: the first run of the timer also "updated" five image
apps from 0.1.0 to 0.1.0. P3's rule counts another build at the same
version as an update, which suits a button the user presses; applied
automatically it replaced this image's newer builds with the test
repository's older ones. The automatic check now takes **strictly newer
versions** only; a same-version rebuild stays a manual Update in the
Store. Publishing (P0c) must bump an app's version for its users to get it
automatically.

Not exercised on device: an automatic system update (needs a release
build with a semver product version, P0d, and a newer release in the
catalogue; the rule is unit-tested and P0b proved the update path),
backoff timing beyond the first offline answer (unit-tested).

