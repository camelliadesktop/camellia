# S4 — File associations and the Open With menu

Status: **done** (2026-11-06; close-out §10). Epic S, ROADMAP_WM.md. Builds on S0 (the
file model, §4.4-4.5), S2 (Open With: documents, the app host's delivery,
the runtime's `DocumentHandler`), S3.2 (Files in the user layer) and S3.6
(the Text Editor). P1 (app metadata in packages) is not built; S4 does not
wait for it (§3, decision 2).

## 1. Goals and non-goals

Goals:
- Apps declare the file types they open; the system knows a file's type,
  which apps open it, and the user's default for it.
- In Files: **double-click** opens a file with its default app; **Open
  With** lists the apps for its type (and every other app below them); the
  properties pane's **Open with** sets the user's default for the type.
- The app gets the file through S2's Open With (a document: it reads and
  saves the user's file in place, nothing more); the Text Editor and Hello
  handle it.
- **Acceptance** (ROADMAP_WM.md S4): double-click a `.txt` in Files, the
  Text Editor opens it, saves back.

Non-goals: P1 (metadata inside each package; S4 keeps it in the app
library, which P1 will derive), a Settings page for defaults (Files sets
them; Settings can list them later), URL schemes (`x-scheme-handler`),
types declared by apps (UTI-style exported types), opening several files
in one app call from Files' multi-selection beyond what S2 already
carries, the in-app "Open Recent" across apps (S6).

## 2. How other systems do it

| | Linux (freedesktop) | macOS (LaunchServices) | Camellia (S4) |
|---|---|---|---|
| A file's type | `shared-mime-info`: name globs, then magic bytes; parent types (`text/x-python` < `text/plain`) | UTI by extension (and type codes); conformance tree (`public.python-script` < `public.plain-text`) | MIME by extension; magic bytes and a text check only when the extension says nothing; `text/*` < `text/plain` |
| What an app opens | `MimeType=` in its `.desktop` file | `CFBundleDocumentTypes` in `Info.plist`, registered at install | `mime_types` in its app-library entry (P1: in its package) |
| The user's default | `mimeapps.list`, user over system | LaunchServices database, set by Open With > Always / Change All | `default_apps` in the user's library overrides (U6), set from Files |
| Who resolves | every app, reading files (no daemon) | the `lsd` service | every client, from the library it already watches (no new service) |
| Who may set a default | anyone who can write the user's home | any app through the service | Files only, through a narrow setter (routing) |

## 3. Decisions (2026-11-06)

1. **No new service.** Resolution is a pure function over the app library,
   which already reaches every client that lists apps (Files, the launcher,
   the dock). A LaunchServices-like service is a later option once a second
   caller needs the same answer; the data model does not change if it
   comes.
2. **The app library carries the types now.** Each entry gains
   `mime_types`; P1 later moves the source into each package and derives
   the library, and no consumer changes.
3. **Defaults live in the user's settings layer, set from Files.** A map
   `default_apps` (MIME type to app id) in the library document, written
   only through a narrow privileged setter (`AssociationsManager`), routed
   to Files and to `settings-ctl`. Files never gets `LibraryManager` or
   `ConfigManager`.
4. **Type detection: extension first, content as the fallback.** A known
   extension decides; with no extension, or one `mime_guess` does not
   know, the first 8 KB decide: magic bytes (`infer`), else UTF-8 text
   without NUL is `text/plain`, else `application/octet-stream`. An empty
   file is `application/x-zerosize` (the Text Editor declares it, as
   upstream).

## 4. Design

### 4.1 Declaring types (`camellia_apps`, `apps.ron`)

`AppEntry` gains `mime_types: Vec<String>` (default empty: an app with none
appears only under "Other apps"). Entries are MIME essences (`text/plain`)
or a whole family (`text/*`). Today:

| App | `mime_types` |
|---|---|
| Text Editor (`org.camelliadesktop.Edit`) | `text/plain`, `text/*`, `application/json`, `application/x-zerosize` (upstream's `.desktop` plus the family, so every text type it can edit lists it) |
| Hello (`org.camelliadesktop.CosmicHello`) | `text/plain` (S2's sample handler) |

The library's per-user overrides replace lists whole (`store::merge`), so a
user can retarget an app's types; nothing in S4 does.

### 4.2 Detecting a file's type (`camellia_mime`, new)

A small BSD crate, used by the cosmic-files fork's Fuchsia `mime_for_path`
(today `mime_guess` alone) and by `files-ctl`:

```rust
pub fn detect(path: &Path) -> Mime;          // the rule of decision 4
pub fn by_name(name: &OsStr) -> Option<Mime>; // extension only, no I/O
pub fn by_content(bytes: &[u8]) -> Mime;      // magic, text check, octet-stream
pub fn parents(mime: &Mime) -> Vec<Mime>;     // text/* < text/plain, a small table
```

- `by_content` reads at most 8 KB; a file that cannot be read is
  `application/octet-stream` (never an error in a listing).
- `parents` is what cosmic-files' `parent_mime_types` returns on Fuchsia
  (today `None`): the `text/*` rule, plus a few freedesktop subclass pairs
  (`application/json` < `text/plain`, `application/x-shellscript` <
  `text/plain`, `application/xml` < `text/plain`). A table, not a
  database.
- Directories, symlinks and special files keep the fork's own handling
  (`inode/directory`, ...); `detect` is for regular files.

### 4.3 Resolving (`camellia_apps`)

```rust
impl Library {
    /// Apps for `mime`, best first: the user's default, exact declarations,
    /// family declarations (`text/*`), then the same for each parent type.
    pub fn handlers_for(&self, mime: &str, parents: &[&str]) -> Vec<&AppEntry>;
    /// The app a double-click uses: the user's default if it is still in
    /// the library, else the first handler.
    pub fn default_for(&self, mime: &str, parents: &[&str]) -> Option<&AppEntry>;
}
```

Strings, not `Mime`: the schema target (the app host's and the settings
service's) stays free of dependencies.

Hidden apps are never offered. A default naming an app that is no longer
in the library is ignored (and left for the user to change), not an error.

### 4.4 Storing defaults (`camellia.settings.AssociationsManager`, new)

```fidl
/// Privileged. Routed only to the Files app and settings-ctl.
@discoverable
closed protocol AssociationsManager {
    /// The user's default app for `mime` (an essence, `text/plain`).
    /// `app_id` must name an app in the library.
    strict SetDefault(struct {
        mime string:255;
        app_id string:255;
    }) -> () error AssociationError;
    /// Back to the library's order for `mime`.
    strict ClearDefault(struct { mime string:255; }) -> () error AssociationError;
};
type AssociationError = flexible enum {
    INVALID_MIME = 1;   // not `type/subtype`
    UNKNOWN_APP = 2;
    NOT_LOGGED_IN = 3;  // defaults are a user's, never the machine's
};
```

`camellia_settings` writes `default_apps: { "<mime>": "<app id>" }` as a
fragment into the logged-in account's **library** overrides (maps merge key
by key; `ClearDefault` takes the key out with the store's existing
`take_path`), with the account epoch like every U6 write, and publishes the
library to its watchers. So Files sees its own change the way it sees any
library change, and a default survives logout with the account.

The library document gains `default_apps: BTreeMap<String, String>`
(empty in `apps.ron`).

### 4.5 Files (the cosmic-files fork, `camellia_files`)

cosmic-files already has the whole UI and logic; on Fuchsia its data
source is an empty stub and its launches are `spawn_detached`. The fork
fills those in through hooks the `camellia_files` main installs (the
transport-free pattern of `set_app_names`, S2's activation feed and S3.5's
chooser):

- **The cache.** `MimeAppCache::reload` on Fuchsia (a child module,
  `mime_app/fuchsia.rs`, since it fills private fields) builds `apps` and
  `cache` from the library: each app's `mime_types`, a family declaration
  (`text/*`) cached under that key, which `get` falls back to; the user's
  `default_apps` first and marked. An app that takes no documents (no types,
  or a WM verb such as Settings) is `no_display`: never offered, not even
  among the other apps, which is S2's rule ("an app that serves no
  `DocumentHandler` is not offered") stated in the library.
  Upstream's `get_apps_for_mime` then orders them as on Linux (exact,
  `text` → `text/plain`, parents, other apps). `parent_mime_types` and
  `mime_for_path` call `camellia_mime`.
- **Launching.** Every launch in cosmic-files ends in `spawn_detached`, so
  that is the one seam: an app's `Exec` is `camellia-open-with <app id> %F`
  (one command for every selected path), and on Fuchsia `spawn_detached`
  calls `fuchsia::spawn`, which hands it to the Open With hook; any other
  program (a terminal, an executable) is `Unsupported`, as it could not
  start anyway. The main's hook calls `camellia.files.OpenWith.Open(paths,
  app_id, writable: true)` on the runtime's worker, each path relative to
  `/files` (Files' home; a path outside it is refused before anything is
  sent). Failures are logged, as upstream logs a failed spawn.
- **No handler.** A double-click on a type nobody declares opens the Open
  With dialog (upstream falls back to `xdg-open`; on Fuchsia that is
  `Unsupported`).
- **Setting a default.** The properties pane's Open with dropdown sends
  `SetOpenWith(mime, id)`; on Fuchsia `set_default` calls the hook
  (`AssociationsManager.SetDefault`) instead of writing `mimeapps.list`.
  The cache updates when the library snapshot comes back.
- **Live library.** `camellia_files` reads the first snapshot before the
  window (Application Data's names) and then follows `Library` on the
  runtime's worker, handing every snapshot to the fork (`set_library`,
  replacing S3.2's one-shot `set_app_names`); a subscription reloads the
  cache on each. A default set in Files comes back this way.
- **Writable.** Files passes `writable: true`: the user opened their own
  file in an app they chose. Protected folders (S3.2b) are folders, not
  files; a file inside an app's folder is the user's to open elsewhere.

### 4.6 The apps

- **The Text Editor** (cosmic-edit fork): it takes files only as
  command-line arguments on Linux (a new process per open). On Fuchsia it
  implements libcosmic's `Application::dbus_activation`: `Details::Open {
  url }` opens each URL's path in a tab (`open_tab`), exactly as an
  argument would; the manifest includes `document_handler.shard.cml`.
  Saving needs nothing: its save is `fs::write(path)`, an in-place write,
  which S2 measured lands on the user's file through a document. Save As
  from such a tab starts the system picker in the editor's own folder
  (`/open/<n>` is not one of its places, §4.13 of S3).
- **Hello** already handles documents (S2); it gains its `mime_types`.
- The runtime and the app host need **no change**: S2's path delivers.

### 4.7 Routing

- `camellia.files.OpenWith`: from `#camellia_files_service` to
  `#files_app` (S0 planned it for the Files app; S2 routed it only to
  `files-ctl`).
- `camellia.settings.AssociationsManager`: from `camellia_settings` (system
  layer) into the user layer's `#files_app` (beside `Library`), and to
  `camellia_settings_ctl` (`settings-ctl assoc set|clear|show`).
- Nothing else gets either.

## 5. Order

```
1  camellia_mime (detect, parents) + camellia_apps (mime_types, default_apps,
   handlers_for, default_for); unit tests
2  AssociationsManager (FIDL, camellia_settings, settings-ctl); unit + hermetic
3  the cosmic-edit fork handles Details::Open; the Text Editor's shard
4  the cosmic-files fork: cache, launch, set default through hooks; camellia_files
   watches the library and serves the hooks; routes
5  acceptance: T3 scenarios, QA on FEMU
```

## 6. Tests

- **Unit, `camellia_mime`:** known extensions (`.txt`, `.rs`, `.json`,
  `.png`); an extension-less PNG, PDF, ZIP by magic; `README` and
  `Makefile` (UTF-8) as `text/plain`; bytes with a NUL as
  `application/octet-stream`; an unknown extension with text content as
  `text/plain`; an empty file as `application/x-zerosize`; an unreadable
  path as `application/octet-stream`; `parents`.
- **Unit, `camellia_apps`:** `mime_types` and `default_apps` parse (and an
  old library without them still does); `handlers_for` order (default,
  exact, family, parents; hidden apps out; no duplicates); a default naming
  an unknown app ignored.
- **Unit and hermetic, `camellia_settings`:** `SetDefault` writes the
  user's library overrides and publishes; `ClearDefault` removes the key;
  `INVALID_MIME`, `UNKNOWN_APP`, `NOT_LOGGED_IN`; a stale-epoch write is
  dropped (U6).
- **Unit, the fork's `fuchsia.rs`:** a Files path to `OpenWith`'s
  `files/`-relative path; outside `/files` refused.
- **T3 scenarios** (the real session, the harness's `Golden` account):
  - `files_open_default`: stage `files/Notes/hello.txt`; double-click it
    in Files: the Text Editor opens focused with its text (crop); type,
    Ctrl+S; `accounts cat` reads the edit (the acceptance).
  - `files_open_with`: right-click > Open With on the file: the dialog
    lists Text Editor and Hello, then other apps (crop).
  - `files_set_default`: in the properties pane, Open with: Hello;
    double-click opens Hello (crop of its title); teardown clears the
    default (`settings-ctl assoc clear text/plain`).
  - `files_open_sniffed`: an extension-less `files/Notes/README` (text)
    opens in the Text Editor.
- **QA on FEMU:** a folder of 1,000 extension-less files: listing time in
  Files before and after (decision 4 reads 8 KB of each); recorded in the
  close-out, a cap or lazy detection if it shows.

## 7. Performance

A known extension costs nothing new. Sniffing reads at most 8 KB of a file
whose name says nothing, once per listing of it (cosmic-files caches the
type in the item). Launch costs are S2's.

## 8. Security

- Files gains `OpenWith`, which S0 always intended it to hold: it can hand
  any of the user's files to any app, which is what the user asked by
  double-clicking. Apps still get exactly one file per document (S2 §6).
- `AssociationsManager` changes one map in the user's library overrides
  and nothing else; an app id must exist in the library. A compromised
  Files could retarget defaults, never settings or the library's apps.
- Detection reads only files Files can already read.

## 9. Open questions

1. **The Settings page** for defaults (list, clear): with U7's pages, later.
2. **Several selected files** of one type: upstream launches one app with
   all of them; `OpenWith.Open` takes a vector, so the fork can pass them in
   one call. Planned, measured in step 4.

## 10. Close-out (2026-11-06)

**Built as §4**, in the order of §5, with these changes found on the way:

- **One launch seam.** Every launch in cosmic-files ends in `spawn_detached`,
  so on Fuchsia that is where Open With is taken (an app's `Exec` is
  `camellia-open-with <id> %F`), not three edited call sites. Failures are
  logged, as upstream logs a failed spawn (no toast).
- **Apps that take no documents are never offered.** QA showed the Open
  With dialog's "Other applications" listing Files itself, Settings (a WM
  verb) and apps without a `DocumentHandler`, which would fail
  `NO_HANDLER`. An app declaring no types, or a verb, is now `no_display`:
  S2's rule stated in the library.
- **No handler asks.** A double-click on a type no app declares opens the
  Open With dialog (upstream falls back to `xdg-open`).
- **The library is live in Files**: the first snapshot before the window
  (Application Data's names), then followed on the runtime's worker;
  `set_library` replaces S3.2's one-shot `set_app_names`. A default chosen
  in Files comes back through it.
- **cosmic-edit** handles Open With with the in-app Open's rule (an
  untouched new tab is replaced), in its own loop: going through
  `OpenFileResult` would also drop an open dialog, whose answer would then
  be lost.
- **Strings in `camellia_apps`.** The resolver takes `&str`, so its schema
  target (the app host's, now also the settings service's and the Files
  fork's) gains no dependency.
- **The harness** gains `{ settings = { cli = "..." } }` (a `settings-ctl`
  command, for teardown).

**Tests.**
- Unit: `camellia_mime_tests` (8, with the timing below),
  `camellia_apps_tests` (4 new: order, defaults, parsing, the packaged
  library opening text in the Text Editor), `camellia_settings_tests` (5
  new: essences, a default is the account's, clearing, refusals; a map key
  with dots and slashes round-trips the store), `cosmic_files_tests` and
  `cosmic_files_client_tests` (4 new each: paths relative to `files/`, only
  Open With runs, the `Exec` line, the cache following the library
  including `no_display`).
- T3 scenarios: `files_open_default` (the acceptance: double-click a
  `.txt`, the Text Editor opens it focused, the edit saved with Ctrl+S
  reads back), `files_open_with` (Text Editor ticked, Hello, nothing else),
  `files_open_sniffed` (an extension-less `README` opens in the Text
  Editor), `files_set_default` (Hello chosen in the details pane; a
  double-click then opens Hello).
- `run_all.py`: GREEN, 46/46 unit packages, 62 goldens.
- QA by hand on FEMU, as the scenarios, plus `settings-ctl assoc set` of a
  bad type refused, and a default set from the command line applying in a
  running Files at once.

**Performance.** `detect` over 1,000 extension-less files: 27 ms on FEMU
(memfs, one read of up to 8 KB each). Known extensions read nothing. No cap
or lazy detection needed.

**Found, not S4.**
- Files keeps its details pane's open state across launches: ordinary app
  state, kept. A scenario that opens the pane closes it again.
- The Open with dropdown's popup touching the window's right edge: fine.
- **A stale preview, fixed (2026-11-07).** After an edit saved through
  Open With, the details pane still showed the old text. Upstream
  cosmic-files reloads only the size and date when a file's contents change
  (`NotifyEvents`, its `//TODO item.thumbnail_opt =`); editors that save by
  rename hide this on Linux, cosmic-edit's in-place write does not, and on
  Fuchsia the polling watcher reports a write as a new modification time.
  The fork now clears the item's preview on either, and the existing
  thumbnail subscription rebuilds it. T3 `files_preview_refresh` (with a
  new harness `pause` step: the watcher polls every 30 s, and nothing
  signals a pass).

**Not yet.** A Settings page listing defaults (§9.1); several selected
files of one type go in one `OpenWith` call already (`%F`), not measured
with more than one; URL schemes; types an app exports.

