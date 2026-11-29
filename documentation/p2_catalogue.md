# P2 — The catalogue: a signed package of what the repository offers

Status: **done** (2026-11-21; close-out §6). Epic P, ROADMAP_WM.md. Inputs: P0
(`p0_software_delivery_spike.md`: one TUF repository, the store, the
staging name), P1 (`p1_app_metadata.md`: `data/app.ron`, `data/icon.svg`).

## 1. Goals and non-goals

Goals:
- **The catalogue is a package**, `fuchsia-pkg://camelliadesktop.org/catalog`,
  in the same TUF repository as the apps and the system, so it is signed by
  the same root and cannot be altered without the keys (P0 §3.1).
- It lists every app the repository offers: the **exact version** (a
  pinned URL), that version's P1 metadata (the listing), its icon, and its
  screenshots; and, optionally, the current **system update**.
- It is **built with the apps**: a build step reads each app package's hash
  and `app.ron`, so the catalogue can never name a version that was not
  built.
- The store fetches it, keeps the **last good copy** on disk (browsing
  works offline), and uses it: install and update by package name (no
  hashes typed), "what has an update", and the system update's URL.

**Acceptance (ROADMAP):** a tampered catalogue is refused, and the store
keeps the last good one.

Non-goals:
- The Store app (P5) and the `Catalog` protocol it reads (P3). P2's
  surface is `store-ctl` through `Installer`.
- An armed refresh timer and notifications (P6). P2 refreshes at boot and
  on request.
- Several versions per app (P0 §6.4); the format allows it later
  (`requires.system` is already in each listing).

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| An unpinned URL that is not pinned resolves through TUF, then the image | P0 §2 | The catalogue is never pinned, so every refresh asks the repository |
| A blob whose content does not match its hash is refused while it is written (`IO_DATA_INTEGRITY`) | P0 §11.4 #7 | Tampering with a catalogue blob fails its fetch |
| A package manifest (`package_manifest.json`) names each blob's merkle; `meta/`'s is the package hash | the build | The build can compose each app's pinned URL |
| `app.ron` is RON with comments, and RON nests | P1 | The generator embeds each `app.ron` as the entry's `metadata` verbatim; no RON parser in the build |

## 3. Design

### 3.1 `data/catalog.ron`

```ron
(
    format: 1,
    apps: [
        (
            package: "camellia_edit",
            url: "fuchsia-pkg://camelliadesktop.org/camellia_edit?hash=...",  // the version on offer
            icon: "data/icons/camellia_edit.svg",       // in the catalogue package
            screenshots: [                              // in the catalogue package
                (file: "data/screenshots/camellia_edit/1.png", caption: "...", theme: "dark"),
            ],
            metadata: ( /* that version's app.ron, verbatim */ ),
        ),
    ],
    // Optional: the current system release (P0b), added at publish time.
    system: Some((version: "0.1.0", update: "fuchsia-pkg://camelliadesktop.org/update?hash=...")),
)
```

Schema: `camellia_apps::catalog::Catalog`. `parse_catalog` validates it:
`format` known, every `url` pinned in Camellia's repository and naming
`package`, every `metadata` valid (P1's rules), ids and packages unique,
`icon` and screenshot paths under `data/`. A catalogue that fails is
refused whole.

### 3.2 Building it

`//src/camellia/camellia_catalog`: an `action` runs
`tools/make_catalog.py` over the app packages (their `package_manifest.json`
and `app.ron`, listed in its BUILD.gn) and writes `catalog.ron`; a
`fuchsia_package("catalog")` (Camellia's repository) holds it and each
app's icon as `data/icons/<package>.svg`. It is in **neither base nor
cache**: it exists only in the repository, where the publish step puts it
with everything else. The output is deterministic (no timestamps), so an
unchanged build makes an unchanged catalogue.

Screenshots: an app may keep `screenshots/` beside its `app.ron` with a
`screenshots.ron` (file, caption, theme); the build copies them into the
catalogue. None exist yet.

### 3.3 The store uses it

- **Refresh**: resolve `fuchsia-pkg://camelliadesktop.org/catalog`
  (unpinned: TUF), read `data/catalog.ron`, `parse_catalog`, then write it
  atomically to `/data/catalog.ron`. Any failure (no network, a refused
  blob or signature, a catalogue that does not validate) keeps the last
  good copy and is logged and counted. At boot the store loads the saved
  copy, then refreshes in the background (it does not delay pins or
  launches).
- **`Installer`** gains `RefreshCatalog`, `ListCatalog` (each app: package,
  name, the catalogue's version, the pinned version if any, whether that is
  an update) and `InstallFromCatalog(package, account)` (the catalogue's
  pinned URL, then P0's install path). `StartSystemUpdate` with an empty
  URL takes the catalogue's `system.update`.
- `store-ctl`: `catalog`, `catalog refresh`, `install <package> <account>`
  (a name, not a URL), `system-update` (no URL: the catalogue's).

## 4. Security

- The catalogue is covered by TUF like any package: its URL is resolved
  through the repository's signed metadata and its blobs are verified by
  hash. A changed catalogue needs the targets key.
- It is **advice, never a grant**: installing still fetches the named
  version through the full resolver (verified), and the URL it names must
  be in Camellia's repository (`parse_catalog`). The metadata it carries is
  display data; the library still reads each app's own `app.ron` once
  installed (P1).
- Only the store holds it; `ListCatalog` is privileged (`store-ctl`, later
  the Store app and Settings).

## 5. Tests

- `camellia_apps`: `parse_catalog` (a valid catalogue; each refusal), and
  the generator's output for the bundled apps parses (a host-side check on
  a checked-in sample is not needed: the store test below parses the real
  one on device).
- On FEMU, with the test repository (P0 §11.4) holding the build's apps and
  catalogue: refresh lists the seven apps with their versions; `install
  <package>` by name; then **acceptance**: tamper with the catalogue's
  `catalog.ron` blob in the repository and refresh: refused, the last good
  copy still listed.

## 6. Close-out (2026-11-21)

Built as designed: `camellia_apps::catalog` (schema, `parse_catalog`; P1's
`validate` split out of `parse_metadata` so a listing that arrives in the
catalogue is held to the same rules), `//src/camellia/camellia_catalog`
(`make_catalog.py` over the seven app packages, the `catalog` package with
`data/catalog.ron` and `data/icons/<package>.svg`, in neither base nor
cache), the store's refresh (boot, in the background; `RefreshCatalog`),
the last good copy in `/data/catalog.ron`, `ListCatalog`,
`InstallFromCatalog`, `StartSystemUpdate` defaulting to the catalogue's
release, and `store-ctl catalog [refresh]`, `install <package>`,
`system-update` with no URL. Inspect: `catalog_apps`, `catalog_refreshes`,
`catalog_failures`, `catalog_last_error`.

On FEMU, with the test repository (P0 §11.4) holding this build's apps, a
Counter 0.2.0 renamed "Counter 2", and the catalogue built with it:

| Check | Result |
|---|---|
| Boot with no repository registered | Refresh fails (`RepoNotFound`), counted and logged; pins, launches, the library untouched |
| `store-ctl catalog refresh`, `catalog` | 7 apps; only Counter shows `0.2.0 installed 0.1.0 update available` (the others are the image's builds) |
| `store-ctl install hello_world_app_pkg Golden` (a name, no hash) | Installed; the launcher shows "Counter 2" at once (the library recomposed from the new version's `app.ron`, no reboot) |
| **Acceptance**: a newer catalogue whose `catalog.ron` blob was corrupted in the repository | Refused while written (fxblob `IO_DATA_INTEGRITY`); `RefreshCatalog` returns `UNAVAILABLE`; the listing is still the last good catalogue ("Counter 2", not the tampered one's "Counter 3") |
| Reboot with the repository stopped | "loaded the saved catalogue (7 app(s))"; refresh fails; `store-ctl catalog` still lists |

Notes:
- `ffx repository publish` reads blobs at the paths in each package
  manifest, relative to the build directory and including source files
  (`app.ron`): publish from `out/<build>` before the sources move on.
- The catalogue's icons are in the package for the Store app (P5); the
  store does not copy them yet (installed apps' icons come from the apps,
  P1).
- Screenshots: the format and validation are in; no app has any yet, and
  `make_catalog.py` writes an empty list until one does.
