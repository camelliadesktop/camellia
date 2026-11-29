# P5 — The Store app

Status: **done** (2026-11-22; close-out §7). Epic P. Inputs: P1 (metadata, icons), P2
(the catalogue), P3/P3b (`Catalog`, `Installer`, per-account installs,
uninstall), G6 (the Settings app, the WM's `#privileged` collection).
cosmic-store is GPL: a behavioural reference only (SHELL_ARCHITECTURE §7).

## 1. Goals and non-goals

Goals:
- **Store** (`org.camelliadesktop.Store`): a libcosmic app to browse the
  catalogue (each app's icon, name, summary; a page with its description,
  release notes, developer, licence, rating, privacy label, permissions and
  links), **install**, **open**, **update** (one app, or all) and
  **uninstall** (asking whether to keep the app's files, S0 §4.6), plus the
  system update when the catalogue names one.
- From P4: each app's own icon in **Files' Open With** menu.

**Acceptance:** from the Store, install Sample, open it, uninstall it
keeping its files; an update listed for an app is applied from the Updates
page; Files' Open With shows the apps' own icons.

Non-goals: screenshots (none exist yet; the page shows them when the
catalogue has them, P2 §3.1, later); the update timer and notifications
(P6); permissions consent (P7); paid apps, ratings, reviews, search ranking.

## 2. Where it runs, and why

The Store holds `Installer` and `Catalog`, which are privileged (P3: what
an account installs is its own; installing changes the system). Privilege
is a fact of the component graph: like Settings (G6), the Store is launched
by the **window manager into `#privileged`**, the only place these
protocols are offered, through one verb per privileged app:
**`WindowManager.OpenStore`** (on the existing protocol: the protocol
budget). The library lists it as the verb `camellia:store`, as Settings is
`camellia:settings`. It is a **base** package: part of the system, updated
by OTA.

Offered into `#privileged` for it: `camellia.apps.Catalog`, `Installer`
(from the store daemon, through the WM) and `camellia.apps.Launcher` (to
open an installed app; the WM already holds it).

## 3. The daemon side

- **`Catalog.GetIcon(package) -> buffer`**: the icon from the last good
  catalogue. At each refresh the store copies the catalogue package's
  `data/icons/*.svg` to `/data/catalog_icons/<package>.svg` with the
  catalogue (same last-good rule), so browsing works offline.
- Nothing else is new: `List`, `GetListing`, `Refresh`, `Install*`,
  `Uninstall`, `StartSystemUpdate` exist (P2, P3, P0b).

## 4. The app

Pages (nav bar): **Explore** (every app in the catalogue), **Installed**
(what this account has: the image's apps and its own), **Updates** (apps
with an update, "Update all", and the system update if the catalogue names
one). Each row: icon, name, summary, and one action:

| State | Action |
|---|---|
| Not installed | Install |
| Installed, no update | Open (and Uninstall on its page) |
| Update available | Update |
| Image app, never updated | Open ("Included with Camellia"; no uninstall) |
| Image app, updated by this account | Open, Update; "Remove update" on its page |

The app page shows the listing (P1 fields) and the same actions. Uninstall
asks: **"Uninstall <name>?"** with **Keep its files** (`AppData/Uninstalled`),
**Delete its files**, **Cancel**. Errors are shown in words:
`APP_BUSY` "Close <name> first: it has unsaved work", `NOT_LOGGED_IN`,
`ID_TAKEN` ("conflicts with an installed app"), fetch failures ("Can't reach
the Store; try again"). A call shows a spinner on its row; one change at a
time (the daemon serialises anyway).

The row state is a pure function of `CatalogEntry` (and "is it an image
app": `Installer.List`), unit-tested.

## 5. Files' Open With icons

The store's `app_icons` directory is offered to the user layer and on to
`#files_app` (optional, read-only); the Files fork's Open With entries draw
`camellia_apps::AppEntry::icon_file_path()` when the file is there, else
the name, as the launcher and dock do (P1).

## 6. Tests

- Units: the row state (`model.rs`: every state's action and removal, the
  Installed and Updates pages, package names from pinned URLs, paragraphs).
  The icon copy's last-good rule is structural (`catalog::fetch` saves the
  icons only after the catalogue is fetched and validated) and was checked
  on device rather than with a fake package directory.
- T3 golden `store_offline`: the Store opened by the WM verb (`wm-ctl
  store`, new) with no repository (the harness has none): the nav, "Can't
  reach the Store yet" and Try again, "Nothing to show yet".
- On FEMU with the test repository: the acceptance (§1), by hand with
  `wm-ctl input`.

## 7. Close-out (2026-11-22)

Shipped as designed: `camellia_store_app` (base) with `model.rs` (pure
row state), `client.rs` (FIDL on the runtime's worker, one message per
answer) and `main.rs` (libcosmic: nav pages, app page, uninstall dialog);
`WindowManager.OpenStore`; `Catalog.GetIcon`; `CatalogEntry.app_id` and
`InstalledPackage.in_image` (what the row state needs); the library verb
`camellia:store` handled by the launcher and dock; `wm-ctl store`.

Follow-up the same day: the panel's **system menu** gains **Application
Store** under System Settings (the same `OpenStore` request), so the Store
is reachable from the menu, the launcher and the dock. Tested by the
`system_menu` golden (the whole menu, the first golden of it) and the T3
`system_menu_store` (open the menu, click the row, the Store window
appears focused).

Acceptance on FEMU against the test repository, all from the Store's own
buttons: Explore lists the catalogue's eight apps with their own icons
(Open for the account's, Install for Sample); **Install** fetched and
pinned Sample and the row turned to Open; **Open** started it
(`elements:org.camelliadesktop.Sample`); its page showed the whole listing
(developer, version, About, What's new, licence, rating, privacy, links);
**Uninstall > Keep its files** closed its window, stopped it and removed
its folders (nothing to keep: it had written none); after reinstalling
0.1.0 and publishing 0.1.1, **Updates** listed it and **Update all**
installed 0.1.1 ("Everything is up to date"). Files' **Open with...** on a
text file showed Text Editor and Hello with their own icons.

Found on the way:
- `Catalog` and `Installer` were offered into `#privileged` as optional
  while the Store uses them as required: the route failed
  (`TargetHasStrongerAvailability`). The offer is now required -- the
  store daemon is a static session child, always present.
- The first refresh on a fresh device waits for pkg-resolver's TUF update
  (about 40 s on FEMU); the Store shows "Loading the Store..." meanwhile.
- COSMIC's `application-default` and `software-update-available` symbolic
  icons are both cogs; the nav uses `package-x-generic` (Installed) and
  `view-refresh` (Updates).
- The Store read the catalogue only when it opened; opening **Updates** now
  refreshes too, until P6's timer.

Not exercised on device: Remove update (an image app updated by the
account: needs a newer build of an image app published), the system update
button (P0b's path, exercised then through `store-ctl`), `APP_BUSY` from
the Store (unit-tested in P3b). Screenshots remain for a catalogue that
carries them.
