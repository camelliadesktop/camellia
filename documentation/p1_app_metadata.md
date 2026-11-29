# P1 — App metadata: every package describes itself

Status: **done** (2026-11-21; close-out §8). Epic P, ROADMAP_WM.md. Inputs: P1a (the
app id and the app host), P0 (`documentation/p0_software_delivery_spike.md`:
the store, the pins, cache packages under `camelliadesktop.org`), S4 (file
associations: `mime_types`), E4 (the library, `camellia.settings.Library`).

## 1. Goals and non-goals

Goals:
- Every application package carries **`data/app.ron`** and its own icon,
  **`data/icon.svg`**. The metadata is an app store's listing, modelled on
  AppStream (freedesktop; behind Flathub and COSMIC Store): identity,
  version, icon, summary, description, release notes, developer, links,
  categories, keywords, licence, content rating (OARS), languages, MIME
  types, permissions with reasons, a privacy label, the lowest system it
  runs on. One schema, in `camellia_apps`.
- A GN template, **`camellia_app_package()`**, that installs both files
  and puts the package in Camellia's repository, so an app cannot ship
  without them.
- **The library is derived from the packages.** `apps.ron` keeps only what
  no package can say (the `camellia:` verbs, the favourites, the default
  order); each app's entry comes from its own `app.ron`, read at run time by
  the store from the version it pinned. S4's `mime_types` move into the
  packages.
- **The shell draws each app's own icon** (decided 2026-11-21, pulled
  forward from P4): the store copies it out of the package, and the
  launcher and dock draw it, with the system icon name as the fallback.
- An app installed from the repository (P0) appears in the library, with
  its icon, with no image change.

**Acceptance (ROADMAP):** the launcher shows a bundled app's name and icon
read from its own package; changing them in the package alone changes the
launcher.

Non-goals:
- Screenshots (decided 2026-11-21): they belong to the catalogue (P2), with
  captions and light/dark variants, not to the installed package.
- Translations of the listing (Epic N): `languages` declares them; the
  per-language files come with N.
- Enforcing permissions (P7). P1 declares them, with the reason P7 shows.
- The catalogue (P2), which repeats each version's metadata for apps not
  yet installed.
- Per-account installed lists in the library (P3): P1 lists every app the
  store has pinned.
- Icons elsewhere than the launcher and dock (Files' Open With menu keeps
  the fallback name until P4).

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| The library is one RON document served by `camellia_settings` as `camellia.settings.Library`: compiled-in `apps.ron` under machine and user overrides, lists replaced whole | `camellia_settings/src/main.rs:51`, `store.rs:294` | A package layer goes **under** the overrides, as the defaults |
| Only `settings-ctl` and the S4 associations writer touch the library overrides; neither writes `apps` | `camellia_settings_ctl`, `associations.rs` | Composing `apps` from packages loses nothing |
| Readers (launcher, dock, app host, Files, the picker, Settings, the WM) take document order | `camellia_apps::Library::visible` | The composed list must keep today's order, or every launcher golden moves |
| A pinned app resolves by its **unpinned** URL to the pinned hash; a pinned URL of a pinned name is refused | P0 §2 | The store reads `app.ron` by resolving `fuchsia-pkg://camelliadesktop.org/<package>` |
| The store already holds the pinned set and the full resolver | P0 §3.2, §4.5 | The store is where package metadata is read |
| Every `Watch` uses `camellia_hanging_get` (`Watchers` for a generation) | CLAUDE.md | The new watch does too |

## 3. Design

### 3.1 `data/app.ron`

```ron
(
    // Identity and launch
    id: "org.camelliadesktop.Edit",            // P1a app id; = libcosmic APP_ID
    name: "Text Editor",
    version: "0.1.0",                          // MAJOR.MINOR.PATCH; compared by the store
    component: "meta/camellia_edit.cm",        // within this package
    icon: (file: "data/icon.svg", fallback: "accessories-text-editor"),

    // The listing
    summary: "Edit plain text and code",       // one line, <= 80 characters
    description: "...",                        // paragraphs; "- " lines are bullets
    release_notes: "...",                      // what is new in this version
    developer: (name: "Camellia Desktop contributors", website: "https://camelliadesktop.org"),
    links: (homepage: "...", support: "...", source: "...", privacy_policy: "..."),
    categories: ["Utility", "TextEditor"],     // freedesktop; the first is primary
    keywords: ["text", "editor", "code", "notes"],
    license: "GPL-3.0-only",                   // SPDX
    content_rating: (oars: "1.1", ratings: {}),  // OARS; {} = suitable for everyone
    languages: ["en"],

    // Behaviour
    mime_types: ["text/plain", "text/*"],      // S4
    permissions: [(name: "media.read", reason: "Open your music and pictures")],  // P7
    privacy: (collects: [], network: false),   // an app store's privacy label
    requires: (system: "0.1.0"),               // the lowest system release (P0 §6.4)
    hidden: false,                             // kept out of the launcher
)
```

**Required**: `id`, `name`, `version`, `component`, `summary`,
`icon.file`, `license`, `developer.name`; everything else has a default.
`parse_metadata` refuses a file missing one, or with an id that is not an
app id, a version that is not three numbers, a component that is not
`meta/<name>.cm`, a summary that is not one line of 1-80 characters, an
icon that is not `data/<name>.svg`, a `requires.system` that is not a
version, or a permission without a reason.

The **URL is not in the file**: a package does not know which repository
serves it. The store composes it: `fuchsia-pkg://camelliadesktop.org/<package>#<component>`.

The seven bundled apps say "Camellia Desktop contributors" as developer;
Files and the Text Editor credit COSMIC Files and COSMIC Text Editor
(System76, GPL) in their descriptions. Each `icon.svg` starts as the
cosmic-icons icon the app showed before (CC-BY-SA-4.0); an original icon
replaces it with no other change.

### 3.2 `camellia_app_package()`

`camellia_apps/camellia_app_package.gni`:

```gn
camellia_app_package("camellia_edit") {
  app_metadata = "app.ron"        # installed as data/app.ron
  app_icon = "icon.svg"           # installed as data/icon.svg
  deps = [ ":component" ]         # everything else as fuchsia_package
}
```

It is `fuchsia_package` plus a `resource` each for `app_metadata`
(`data/app.ron`) and `app_icon` (`data/icon.svg`), and
`repository = "camelliadesktop.org"`, so every cache app gets all three. A host
unit test in `camellia_apps` parses every bundled `app.ron` (the list is
the test's), so a broken file fails `fx test`, as `apps.ron` does today.

### 3.3 The store reads it

At boot, after `SetUpgradableUrls`, and after every install or uninstall,
the store resolves each pinned `camelliadesktop.org` package by its
unpinned URL, reads `data/app.ron`, and keeps it by hash (a version is
read once). A package without the file, or with one that does not parse,
is left out of the list and logged; it still launches by URL.

It also copies the app's `icon.file` to `/data/app_icons/<app id>.svg`
(atomically) and serves that folder read-only as the **`app_icons`**
directory: session to the WM (weak; the WM only passes it on), WM to the
shell, and the launcher and dock use it at `/app_icons` (optional; without
it, or without a copy, they draw `icon.fallback`). The copies persist, so
an offline boot draws them before any network.

It serves **`camellia.apps.PackagedApps.Watch`**, a hanging get
(`Watchers`, generation-numbered) whose answer is a RON buffer:
`[(package: "camellia_edit", url: "fuchsia-pkg://...#meta/camellia_edit.cm",
icon_file: "org.camelliadesktop.Edit.svg", metadata: (...)), ...]`. Each
library entry then carries `icon` (the fallback name) and `icon_file`;
readers call `Library::resolve_icons` once per library (it drops files not
on disk) and draw `icon_file_path()` or else `icon_name()`. Routed to `camellia_settings` alone. Off-axis
(`camellia.apps`), like `Installer`.

### 3.4 `camellia_settings` composes the library

`apps.ron` becomes the **system** part:

```ron
(
    apps: [ ( id: "org.camelliadesktop.Settings", url: "camellia:settings", ... ) ],
    favorites: [ ... ],
    // The default order of the library, by id; apps not listed follow,
    // by name.
    order: [ "org.camelliadesktop.CosmicGallery", "org.camelliadesktop.Files", ... ],
)
```

`camellia_apps::compose(system, packaged) -> Library` (pure, unit-tested):
the system entries plus one entry per packaged app (a packaged app whose
id a system entry already has is dropped and reported), ordered by `order`
then by name. Settings serialises it and installs it as the library's
**defaults** (`Store::set_defaults`), under the overrides, bumping the
generation; readers see one document, as before.

Until the store's first answer the library is the system part alone (the
Settings entry). The store answers within about a second of boot, before a
user can log in; the launcher and dock already follow the hanging get.

### 3.5 What moves

| From `apps.ron` | To |
|---|---|
| The seven package apps' id, name, icon, url, keywords, mime_types | each app's `app.ron` (url as `component`) |
| Settings (`camellia:settings`) | stays: a verb, not a package |
| favorites, default_apps | stay |
| the order | `order` |

`cosmic_open_dialog` stays without one: it is the file chooser's test
fixture, launched by URL as `org.cosmic.OpenDialogDemo` (libcosmic's own
id, which the picker shows in a golden), not a library app. It remains a
cache package in Camellia's repository; it just has no library entry, as
today.

The P1a test that each libcosmic app's `APP_ID` matches its library entry
reads the `app.ron` files instead. A new test composes the packaged
library from `apps.ron` and the `app.ron` files and checks it equals
today's (same ids, order, names, icons, keywords, types), so no golden
moves.

## 4. Performance

Boot: nine resolves of packages already on disk and nine small file reads,
after the pins; about the cost of one app launch. The answer is one
VMO-backed RON buffer (a few KB per dozen apps). Nothing per frame.

## 5. Security

- `app.ron` is inside the package, so it is covered by the package's hash
  and TUF: it cannot be changed without changing the version the store
  pinned.
- Its fields are display data and declarations: the URL is composed by the
  store from the package name, never taken from the file, so a package
  cannot point its library entry at another package. `permissions` grants
  nothing until P7 (which shows them for consent).
- `PackagedApps` goes to `camellia_settings` alone; everyone else reads the
  composed library as before.

## 6. Tests

- `camellia_apps`: `parse_metadata` (valid, each refusal), `entry`,
  `compose` (order, unknown order ids, duplicate ids, hidden), every bundled
  `app.ron` parses, APP_IDs match, the composed library equals today's.
- `camellia_store`: the RON it serves round-trips into `PackagedApp`s.
- On device: the suite's goldens unchanged (launcher, dock, Open With);
  **acceptance**: rename an app in its `app.ron`, rebuild, and the launcher
  shows the new name (a T3 scenario is not needed for a one-off check;
  the composition test pins the mapping).

## 7. Follow-ons this enables

- P0 §3.4 reconciliation: the store compares the image's version with the
  pinned one using `version`.
- P2's catalogue embeds the same `AppMetadata` per version.
- P4 adds icon files; P7 reads `permissions`.

## 8. Close-out (2026-11-21)

- Built as designed, with the icons pulled forward from P4 and the listing
  fields added at the operator's request (§1, §3.1).
- On FEMU: the store reads 7 apps' metadata and copies their icons at boot
  (`packaged_apps = 7`, `packaged_read_ms` 18-68); settings composes the
  library from them; the dock sees `/app_icons/<app id>.svg`.
- Full suite GREEN: the goldens (launcher, dock, Open With) are unchanged,
  so an icon drawn from the app's own file is identical to the one drawn by
  name, and the composed library equals the one `apps.ron` held
  (`the_composed_library_is_the_library_before_p1`).
- **Acceptance**: Counter's name and icon changed in its package alone
  (`app.ron`, `icon.svg`) showed in the launcher as "Counter (from its
  package)" with the new icon after a rebuild; reverted.
- `cosmic_open_dialog` stays without metadata (a test fixture launched by
  URL); the store logs that at INFO.
- `links.source` is `https://camelliadesktop.org` until the project's
  repository has its public home.
