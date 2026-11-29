# P3b — Hardening the store: identity, accounts, uninstall

Status: **done** (2026-11-21; close-out §4). Epic P. The fixes from the review of P3
(`p3_store_per_account.md`), agreed with the operator, in their order.

## 1. The fixes

| # | Problem in P3 | Fix |
|---|---|---|
| 3 | An account switch between the store's decision and the app host's action could remove the new account's folders | The store passes the account in `RemoveApp`; the app host opens the user layer **first**, then checks the logged-in account is that one; every later call goes through that layer's exposed directory, which dies with the layer, so a switch after the check fails safe |
| 4 | `Installer.List` showed every account's installs | `List` shows what the logged-in account sees; `InstalledPackage.accounts` is replaced by `installed` (this account installed it) |
| 1 | An app's id came from its own `app.ron`, so a package could claim another app's id: its storage, its library slot, its folders on uninstall | **One id, one package.** The store reads the fetched package's `app.ron` before pinning and refuses (`ID_TAKEN`) an id another package (an image app, or one already installed) has, or an update that changes its package's id. `installed.ron` records each installed package's id (`ids`); uninstall uses that record, not the package's word. The listing drops a duplicate id, the image's app winning |
| 2 | Kept documents went to `AppData/<name>`: a name equal to an app id became that app's future storage; and Files protects every folder directly in Application Data, so the user could not delete it | Kept documents go to **`AppData/Uninstalled/<name>`**: `Uninstalled` can never be an app id (no `org.camelliadesktop.` prefix), and folders inside it are ordinary (Files protects only Application Data's own children). A name that is an app id is refused |
| 5 | Uninstall destroyed a running app outright | The app host asks the app's windows to close through the window manager (`AppActivator.CloseApp`, the title-bar close path, as logout's `CloseApps`); if the app **declines** (unsaved work), the uninstall stops (`APP_BUSY`) and nothing changes; otherwise its element is removed through `element_manager` (`RemoveElement`), keeping its bookkeeping |
| 6 | The app could be relaunched between being stopped and its folders going | The app host, the one launch path, refuses to launch an app id while it is being removed (`LaunchError.UNINSTALLING`), including `ffx session add` |
| API | `keep_documents bool`; two protocols named `AppStorage`; two id validators | `camellia.files.AppDocuments { KEEP, DELETE }`; the app host's protocol is **`camellia.apps.AppRemover`**; `camellia_apps::is_component_name` (any element name) and `is_app_id` (a Camellia app id) are the one validator, used by the files service too |

## 2. Protocol changes

- `camellia.files`: `type AppDocuments = flexible enum { KEEP = 1; DELETE = 2; }`;
  `AppStorage.Remove(app_id, name, documents AppDocuments)`.
- `camellia.apps`: `Installer.Uninstall(package, documents)`;
  `InstallError` gains `ID_TAKEN`, `APP_BUSY`; `InstalledPackage` loses
  `accounts`, gains `installed`; `AppStorage` becomes `AppRemover`:
  `RemoveApp(account, app_id, name, documents)`, `RemoveAppError` gains
  `WRONG_ACCOUNT`, `DECLINED`; `LaunchError`/`OpenError` gain `UNINSTALLING`.
- `camellia.window`: `AppActivator.CloseApp(app_id) -> (declined bool)`
  (host-only, as `ActivateApp`; on the existing protocol, no new one).

## 3. Tests

Units: the id rule (taken by the image, by another package, an update that
changes id, the listing's dedupe); the kept folder's place and the refused
names; the WM's per-app close run (settles on gone, declined, deadline);
the validator's shared cases. On FEMU: the P3 proof again (install, other
account, uninstall keep/delete), plus: uninstall while Sample runs (asked to
close, then removed); a launch during removal refused; `List` of the second
account shows no Sample.

## 4. Close-out (2026-11-21)

Built as designed (§1-2). One extra finding while building: the new
app-host-to-accounts edge (`SessionObserver`, fix 3) closed a dependency
cycle (accounts -> app host -> WM -> accounts); it is a **weak** offer, as
the app host only asks it a question at uninstall time.

On FEMU with the test repository, as Golden and Golden2:

| Fix | Check | Result |
|---|---|---|
| 1 | Install a package (`camellia_sample` rebuilt with `id: "org.camelliadesktop.Files"`, the image's Files' id) | `IdTaken`; logged "claims org.camelliadesktop.Files, which belongs to another package"; nothing pinned. The real Sample then installs |
| 4 | Golden2's `store-ctl list` | No Sample, nothing marked installed |
| 5 | Uninstall (keep) while Sample runs | WM: "CloseApp org.camelliadesktop.Sample: asking 1 window(s) to close ... 0 of 1 declined"; then the element removed through `element_manager` |
| 2 | Its documents | In `AppData/Uninstalled/Sample` (note intact); nothing new directly in Application Data |
| (enum) | Reinstall, `uninstall ... delete` | Its folder removed; `Uninstalled/Sample` untouched |
| 3 | The account check | Passed on every uninstall (the layer's account was the store's); a switch mid-request is refused by construction, not exercised by hand |
| 6 | The launch guard | Unit-tested (`Removing`); a launch fired 0.3 s into an uninstall arrived after it had finished (the removal takes a few ms for an app with no close handler), so the refusal was not observed on device |

Not exercised on device: an app **declining** to close (needs an app with
unsaved work; the WM's decline path is the one logout's `CloseApps` uses)
and `WRONG_ACCOUNT`. Both are single comparisons on the paths shown.

Noted: after an uninstall the package's pin stays until the next boot
(P0 §2), so `ffx session add` by URL can still start it until then (the
library no longer offers it). A developer-tool path only.

Unit tests: `installed::identity_ok`, `prune` of ids, the per-account
`visible`, `Packaged::rebuild`'s image-wins dedupe, `app_storage` (the
`Uninstalled` folder, a name that is an app id, a non-Camellia id),
`camellia_apps::is_component_name`, the app host's `Removing` guard.
