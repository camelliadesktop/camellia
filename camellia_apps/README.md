# camellia_apps

The application library (ROADMAP E4) as a Rust crate: the schema of the one
list of what a user can start, the pure rules every reader shares, and the
hanging-get pump that delivers it to a libcosmic application. Used by
`camellia_launcher` and `camellia_dock`.

Fuchsia has no `.desktop` files and `fuchsia.element.Manager` cannot
enumerate, so names, icons and URLs come from a document served by the
settings provider as `camellia.settings.Library`, with per-user overrides
layered on top (`LibraryManager.Set`, lists replaced whole) -- the same
shape as the configuration.

**P1: each application describes itself** in its own package, `data/app.ron`
(`metadata::AppMetadata`: id, name, summary, version, component, icon,
categories, keywords, MIME types, permissions, screenshots, licence).
`camellia_store` reads it from the version it pinned and serves the list
(`camellia.apps.PackagedApps`); `camellia_settings` composes the library
from it and `camellia_settings/data/apps.ron`, which keeps only what no
package can say: the `camellia:` verbs, the favourites, the default order
(`metadata::compose`). See `documentation/p1_app_metadata.md`.

**Adding an application:** give it an `app.ron` and an `icon.svg`, build
its package with `camellia_app_package()` (`camellia_app_package.gni`:
installs both and sets Camellia's repository), add it to the catalogue
(`camellia_catalog/BUILD.gn`'s `_apps`); to preinstall it, list the package
in `base_packages.gni`'s `camellia_cache_packages`, add the file to this
crate's test list (`APP_RONS` in `src/lib.rs`, and BUILD.gn's `inputs`),
and, for a place other than last, its id to `apps.ron`'s `order`.

**Instances.** An app's second window from New Window is another instance, the
element `<app id>.<n>`. `app_of(name)` gives the app of any element name, and is
the only way to: storage, permissions and the dock all go by it.

**N3: other languages.** `app.ron` may carry the name, the summary and the
permission reasons in other languages; whatever is left out shows in English:

```ron
translations: {
    "el": (
        name: "Αρχεία",
        summary: "Περιήγηση και οργάνωση των αρχείων σας",
        reasons: {"network": "Συγχρονισμός των αρχείων σας"},
    ),
},
```

`de` also serves `de-AT`. `languages` is something else: what the app's own
interface is translated into, for its Store page.

**E4b: categories.** The launcher groups apps by `categories`, freedesktop's
words for what an app is (`Office`, `AudioVideo`, `Network`, ...).
`src/category.rs` maps them to the launcher's five; an app that names none of
them is in Utilities. `search` is the launcher's search, best match first.

**P7: permissions.** An app declares what it needs in `app.ron`, each
with a reason the user is shown:

```ron
permissions: [
    (name: "files.videos", reason: "Play the videos in your Videos folder"),
    (name: "network", reason: "Play videos and music from the internet"),
],
privacy: (collects: [], network: true),
```

The names are a closed set, `permissions::ALL` (the single authoring
point; `app.ron` validation refuses any other):

| Name | Grants |
|---|---|
| `files.music`, `files.pictures`, `files.videos` | that folder, read-only, at `/media/<Folder>` |
| `files.<folder>.write` | that folder, read-write (include `media_write.shard.cml` with `user_files_core.shard.cml` instead of `user_files.shard.cml`; a test holds bundled apps to it) |
| `network` | sockets, name lookup and root certificates; `privacy.network` must be `true` exactly when it is declared |
| `web.content` | `fuchsia.web.ContextProvider`, `fuchsia.kernel.VmexResource` (executable memory, also allowed per app id by the security policy, `component-policy-browser.patch`), `fuchsia.ui.pointerinjector.Registry` (input into the app's own embedded views), `fuchsia.process.Launcher`, `fuchsia.buildinfo.Provider`, `fuchsia.device.NameProvider`, `fuchsia.memorypressure.Provider`, `fuchsia.scheduler.RoleManager`: Camellia Browser's |
| `panel.applet` | nothing routed: the consent to show the app's applet in the panel (F8); declared exactly when `applet` is |

**F8: an applet.** An app may ship a panel applet, another component in its
package, declared with its slot's width (24 to 240 logical pixels):

```ron
applet: (component: "meta/weather_applet.cm", width: 96),
```

The app host runs it in the user layer's `#applets` with the app's grants
(sharing its `data` folder) and the panel embeds its view, at the end of
the bar unless `panel.applets` places it (`documentation/f8_third_party_applets.md`).

The store decides per account (an image app keeps what its image version
declares; installing from the Store is consent; a permission new in an
update is not granted until the user allows it) and the app host routes
the grants at launch (`camellia_app_host/README.md`).

The window manager does not depend on this crate: it knows windows and
surfaces, not applications.

## The document

```ron
(
    apps: [
        (
            id: "org.camelliadesktop.CosmicGallery",
            name: "Demo: Widget Gallery",
            icon: "applications-graphics",
            url: "fuchsia-pkg://camelliadesktop.org/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm",
            keywords: ["widgets", "demo"],
        ),
    ],
    favorites: [
        "org.camelliadesktop.Files",
        "org.camelliadesktop.Edit",
        "org.camelliadesktop.Play",
    ],
)
```

- `id` -- reverse-DNS application id (`org.camelliadesktop.<Name>`), which
  matches each libcosmic app's `APP_ID` and what the window manager reports as
  a window's `app_id`, so a running window and its entry meet on one key.
  Unique.
- `name`, `keywords` -- what the launcher searches.
- `icon` -- a name from the bundled icon set (`camellia_icons`); empty or
  unknown draws `application-x-executable`.
- `url` -- a component URL to launch, or a `camellia:` verb the window
  manager performs itself (`camellia:settings` opens the Settings app).
- `hidden` -- keeps an entry out of the launcher.
- `favorites` -- the dock's pinned apps, in order, by id.

## The rules

- `parse` -- the document plus a list of warnings rather than a failure: a
  duplicate id (the first entry is kept), an empty id, an id that is not its
  URL's resource leaf (kept, but no running window will ever match it), and a
  favourite that is not in the library. A document that does not parse gives
  an empty library and one warning.
- `filter` -- case-insensitive substring over name and keywords, in document
  order; an empty query matches everything.
- `launch_kind` -- what choosing an entry does: **activate** the app's
  topmost window if it is running, otherwise **launch** the URL; `Settings`
  for `camellia:settings`; `Store` for `camellia:store`; `UnknownVerb` for any
  other `camellia:` verb.
- `app_id_from_url` -- the same URL-to-id rule as the window manager's
  snapshot.

## The pump

`watch::start(tag)` runs `Library.Watch` on the runtime's fasync worker
(`winit_fuchsia_runtime::shell::run_on_worker`) and `watch::events()` is the
stream for an iced `Subscription::run`. It borrows its receiver on each poll,
so iced recreating the subscription loses nothing.

## Tests

```sh
fx test camellia_apps_tests
```

The tests compose the library an image ships (`apps.ron` and every bundled
`app.ron`) and hold it to the code: each `app.ron` parses and validates, the
composed library parses with no warnings, every entry has a name and a
component URL (or is a verb), every icon is in `camellia_icons`, every
favourite exists, each libcosmic app's `APP_ID` is its id, and the composed
library equals the one `apps.ron` listed before P1
(`testdata/apps_before_p1.ron`).
