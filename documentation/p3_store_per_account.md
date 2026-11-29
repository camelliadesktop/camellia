# P3 — The store per account: installed lists, the catalogue protocol, uninstall

Status: **done** (2026-11-21; close-out §7). Epic P, ROADMAP_WM.md. Inputs: P0 (the
store, the pins), P1 (each app's metadata, the library composed from it),
P2 (the catalogue), U4/U6 (the user layer, the account), S0 §4.6
(uninstall's folders), P1a §9 (the app host).

## 1. Goals and non-goals

Goals:
- **Installed apps are per account.** The library of the logged-in account
  is the image's apps plus the apps *that account* installed; another
  account does not see them. (Blobs and pins stay system-wide, P0 §3.2.)
- **The store follows the logged-in account**: `Installer` acts for it
  (no `account` argument any more); with nobody logged in, installing and
  uninstalling are refused (`NOT_LOGGED_IN`).
- **`camellia.apps.Catalog`**: browsing, separate from changing:
  `Refresh`, `List`, `GetListing(package)` (the whole listing, for the
  Store app's page). `Installer` keeps install, uninstall and the system
  update.
- **Uninstall cleans up (S0 §4.6)**: the app is stopped if it is running,
  its hidden folder (`apps/<id>`) is deleted, and its visible folder
  (`files/AppData/<id>`) is either **kept**, renamed after the app
  ("Sample") so it stays in Files and no app uses it, or **deleted**: the
  caller says which (the Store app will ask).

**Acceptance (ROADMAP):** install an app from the hosted repository that is
not in the image; it appears in the launcher and runs; uninstall it and it
leaves the launcher, its folders handled as asked; another account never
saw it.

Non-goals:
- The Store app (P5) and Settings pages (P4); `store-ctl` stays the client.
- Per-account *versions*: an update is system-wide (one pin per package);
  only the installed set is per account.
- Uninstalling an image app: it stays; `Uninstall` of an image app that
  was updated removes the update (the image's version again from the next
  boot), its folders untouched.

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| A protocol cannot be routed from a dynamic collection member | CLAUDE.md | The files service (in `user:session`) cannot be offered to the store statically |
| The app host opens the user layer's exposed directory at run time, holds its `Realm`, and can destroy an element | `camellia_app_host/src/main.rs` (`user_layer`, `realm`, `remove_broken`) | The app host stops the app and reaches the files service for the store |
| An app's folders are `apps/<id>` and `files/AppData/<id>` on the user's volume, served by the files service | S3.2a, `camellia_files_service/src/layout.rs` | The files service removes them |
| `camellia_session_client::AccountWatch` reports account changes | U6 | The store follows the account with it |

## 3. Design

### 3.1 The installed set per account

`installed.ron` already keeps `accounts: {account: {package}}` (P0). The
**pins** stay the union (any account's apps, every image app). What the
store **lists** (`PackagedApps`, so the library) becomes the account's:
every image app, plus the packages in the logged-in account's list;
nobody logged in: the image's apps. The store republishes on every account
change, so settings recomposes the library at login, logout and switch.

### 3.2 Protocols

`camellia.apps.Installer` (privileged; all calls for the logged-in
account):
- `Install(url)`, `InstallFromCatalog(package)`;
- `Uninstall(package, keep_documents)`;
- `List()`, `StartSystemUpdate(url)`, `RestartForUpdate()` as before.

`camellia.apps.Catalog` (privileged too: what is installed is the
account's business): `Refresh() -> apps`, `List() -> (entries,
system_update)`, `GetListing(package) -> buffer` (the `CatalogApp` as
RON: listing, screenshots, icon path in the catalogue).

`camellia.apps.AppStorage` (served by the **app host**, routed to the
store alone): `RemoveApp(app_id, name, keep_documents)`: destroys the
app's element if it is running, then calls
`camellia.files.AppStorage.Remove` in the user layer.

`camellia.files.AppStorage` (served by the **files service**, exposed by
the user layer, opened only by the app host): `Remove(app_id, name,
keep_documents)`: deletes `apps/<id>`; moves `files/AppData/<id>` to
`files/AppData/<name>` (`<name> (2)` and on if taken) or deletes it.
`app_id` must be an app id (no path can be built from it).

### 3.3 Uninstall, in order

1. Refuse if nobody is logged in, or the account does not have it.
2. Repository app: the app host stops it and removes its folders as asked
   (a failure here fails the uninstall: nothing else has changed yet).
3. Remove it from the account's list, persist, republish (the library
   drops it at once). The pin goes at the next boot once no account has it.
4. Image app with an update: drop the update from the account's list (no
   folders touched); the image's version is pinned from the next boot.

## 4. Security

- `Installer`, `Catalog` and the store's `AppStorage` are privileged: the
  store's `AppStorage` reaches only the app host; `camellia.files.AppStorage`
  is opened only by the app host (the user layer exposes it to the
  session, which routes nothing from it).
- Removal is confined: the files service accepts only an app id and a
  display name with no separators, and touches only `apps/<id>` and
  `files/AppData/`.

## 5. Tests

- Units: the per-account list (`installed`), the folder removal (files
  service, on a temp dir: keep, keep with a taken name, delete, a bad id).
- On FEMU, with the test repository: a repository-only app (§6) installed
  by name for account A appears in A's launcher and runs; account B's
  library does not list it; uninstall with keep moves its documents folder
  under its name, with delete removes it; it leaves A's launcher.

## 6. The repository-only app

`camellia_sample` ("Sample", `org.camelliadesktop.Sample`): the Counter's
component in its own package with its own `app.ron`, built and listed in
the catalogue but in neither base nor cache. It is what a user installs
from the store, and the acceptance app.

## 7. Close-out (2026-11-21)

Built as designed:
- `camellia.files.AppStorage.Remove` (files service, `app_storage.rs`:
  confined to `apps/<id>` and `files/AppData/`, ids and names validated,
  unit-tested on `/tmp`), exposed by the user layer.
- `camellia.apps.AppStorage.RemoveApp` (app host): destroys the app's
  element in `elements` or `files_app` if present, then calls the files
  service through the user layer's exposed directory.
- The store follows the account (`AccountWatch`); `Installer` acts for it
  (`NOT_LOGGED_IN` otherwise); `PackagedApps` lists the image's apps plus the
  account's (`installed::visible`, unit-tested) and is republished on every
  account change; `Uninstall(package, keep_documents)` in §3.3's order;
  `camellia.apps.Catalog` (`Refresh`, `List`, `GetListing`) split from
  `Installer`.
- `camellia_sample` ("Sample", `org.camelliadesktop.Sample`): repository-
  only, in the catalogue (8 apps now).
- `store-ctl`: `install <package|url>`, `uninstall <package> keep|delete`,
  `listing <package>`; no account arguments.

Acceptance on FEMU (test repository, P0 §11.4):

| Step | Result |
|---|---|
| Golden: `install camellia_sample` | The library gains "Sample"; launched, it runs; the dock shows its own icon (from its package) |
| A document in `AppData/org.camelliadesktop.Sample` | Written |
| Golden2 (a second account) | Its library has no Sample; its catalogue says "installed -" |
| Golden, Sample running: `uninstall camellia_sample keep` | The app host stopped the element; the hidden folder deleted; the documents moved to `AppData/Sample` (note intact); "Sample" left the library at once |
| Reinstall, a document, `uninstall camellia_sample delete` | `AppData/org.camelliadesktop.Sample` gone; the earlier `AppData/Sample` untouched |
| `uninstall` again / `install` logged out | `NotInstalled` / `NotLoggedIn` |
