# S3 — Design: the system file chooser

Status: **draft for review** (2026-11-02; revised 2026-11-03: concurrency and
the fork's source layout, §5.1; **revised 2026-11-05: apps see only their own
folder and the media folders, so there are no grants**, §2). Epic S,
ROADMAP_WM.md **S3** = ROADMAP_LIBCOSMIC.md **B35**. Inputs: S0
(`s0_files_design.md`), S2 (`s2_open_with.md`), the spike
(`s3_cosmic_files_spike.md`), A8 (multi-window, `CreateToplevel`), U4 (the
user layer), SHELL_ARCHITECTURE §7d (GPL components).

**The rule, as a user hears it:** *every app has its own folder, which it
can read and write, and it can look at your Music, Pictures and Videos. Its
file dialog shows exactly those. Anything else reaches an app through the
Files app: move or copy it into the app's folder, or use Open With.*

## 1. Goals and non-goals

Goals:
- An app opens and saves files through a dialog drawn by the system's
  **picker**, never by the app, showing **only what the app can already
  reach**: its own visible folder (read/write) and the media folders
  (read-only).
- **No new access mechanism.** The picker hands back paths the app can
  already open. S1's storage and routes are the whole of an app's access;
  Open With (S2) stays the one deliberate way to give an app a file from
  elsewhere.
- **Unmodified COSMIC apps** work through both APIs they use:
  - libcosmic's `cosmic::dialog::file_chooser` (cosmic-player and others);
  - cosmic-files' `cosmic_files::dialog` (cosmic-edit).
- The dialog **is COSMIC's**: cosmic-files' own dialog mode, the same GPL
  code as the Files app, in its own component.
- The dialog is **modal to the window that asked**: centred on it, kept
  above it, closed with it.
- The **Files app** sees all of the user's files, in the user layer, with
  readable names in Application Data (S3.2, pulled forward from S5).

Non-goals:
- Opening or saving anywhere else from inside an app ("Save As anywhere").
  The user moves files with the Files app. A "Browse other folders..."
  path with grants is a possible later addition (§10), not part of S3.
- Grants of any kind from the picker: no documents, folder grants or
  pending saves. Open With keeps S2's documents, unchanged.
- Network locations, trash, recents (S6), thumbnails from subprocesses.

## 2. What changes, and why

S0 §4.3 planned an in-app dialog listing `/documents` and `/media/*`. The
2026-11-02 review replaced it with a system picker seeing all of `files/`
and handing out S2 grants. The 2026-11-05 decision keeps the system picker
and drops the grants:

| Fact | Consequence |
|---|---|
| cosmic-edit does not call libcosmic's `file_chooser`; it runs `cosmic_files::dialog` in-process | A libcosmic back end alone fixes nothing for the editor; both APIs must reach one picker |
| cosmic-files' dialog is GPL; libcosmic apps are MPL/BSD | It cannot be drawn inside those apps: one picker component draws it for all (§3, option B rejected) |
| The access model "own folder rw, media ro" is S0's and S1's, already built and enforced by routing | If the dialog shows only that, the app can already open every result: **no grant is needed** |
| The app holds exactly those directories in its namespace | It can **hand them to the picker** with the request; the picker needs no access to the user's files and no knowledge of which app asked |
| Apps on phones work the same way (iOS, Android scoped storage) | The rule is short and familiar |

What stays: S1's layout and storage, S2's Open With (documents, saves through
a document), the rule that an app writes only its own folder, and the Files
app as the only thing that moves files between folders.

## 3. Decisions (2026-11-05)

| Question | Decision |
|---|---|
| What an app can reach | its own visible folder (`/documents`, rw) and Music, Pictures, Videos (`/media/*`, ro). Nothing else, unless given with Open With |
| What the dialog shows | **exactly that**: the places the app hands over with the request |
| Who draws the dialog | the **picker**, `camellia_file_chooser`: cosmic-files' dialog mode in its own component |
| Rejected: drawing it inside the app | libcosmic apps cannot link the GPL dialog, so they would need a second, home-made dialog that looks different from cosmic-edit's |
| What the picker can see | **only the directories each request brings**, for that request. No `files/`, no `Grants`, no app identity |
| What an app gets back | a place and a relative path, which its runtime turns into an ordinary `file://` URL in its own namespace (`file:///documents/letter.txt`) |
| Save | only into a writable place (the app's own folder); onto an existing name, the dialog asks to replace it (cosmic-files' own `Replace` page); the app writes the file itself |
| Licence | picker and Files app GPL-3.0-only, isolated (SHELL_ARCHITECTURE §7d.2); everything that talks to them stays BSD/MPL |
| Where the picker lives | the user layer (`camellia_user_session`), a static child, `startup: lazy`; its own state (last folder) on the user's volume |
| Modality | modal to the asking window, enforced by the WM (§4.5) |
| Concurrency | **one open dialog per parent window**; any number of apps and windows at once (§4.9) |
| The Files app | cosmic-files itself, a static child of the user layer with `files/` read/write, launched by app id (§4.2, S3.2) |

## 4. How it works

### 4.1 The flow

```
app (libcosmic file_chooser, or cosmic_files::dialog on Fuchsia)
  │ runtime: FileChooser.Open/Save(
  │            parent = dup of the asking window's ViewRef,
  │            places = [documents (rw), music, pictures, videos (ro)],  <- the app's own handles
  │            title, filters, ...)
  ▼
camellia_file_chooser (GPL, user layer, no access of its own)
  │ binds the places at /request/<n>/<place>/ in its own namespace
  │ WindowSelf.CreateTransient(parent ViewRef) ──▶ camellia_wm: transient window,
  │                                                centred on and modal to the parent
  │ cosmic-files dialog over those places: user browses, picks, confirms
  │ unbinds the places
  ▼
reply: [(place, relative path)]                  (or error CANCELLED)
  │
app runtime: place "documents" -> /documents, "music" -> /media/Music, ...
             returns file:///documents/<path> through libcosmic's FileResponse
             or cosmic-files' DialogResult; the app opens it as it always could
```

The picker gets nothing the app did not already have, and only for the
length of the request. The app gets nothing new at all: only a path it
could already open.

### 4.2 Placement

Both GPL components live in the user layer (`camellia_user_session`), as
static children: that is where the user's volume is, and nothing routes out
of the user layer statically (U4).

- **`camellia_file_chooser`** needs nothing from the volume but its own
  `data` storage (the last folder used). Started by the first `FileChooser`
  connection and kept for the session; it goes with the user layer at
  logout.
- **`camellia_files`** (S3.2) is offered `user_root` with `subdir: files`,
  read/write (and `OpenWith` with S4, when its menu uses it). It is launched by app id like any app: the app
  host already opens the user layer at run time (U4), and learns to start a
  static child there and present its view (`ViewProvider`, as the WM does for
  Settings in `#privileged`). Its `apps.ron` entry makes it a launcher and
  dock app.

### 4.3 What each shows

**The picker** shows only the request's places, as the sidebar:

| Place | Label | Rights |
|---|---|---|
| `documents` | the app's name, from the runtime (else "Documents") | read/write |
| `music`, `pictures`, `videos` | Music, Pictures, Videos | read-only |

Open lists all of them; Save lists only writable ones. The dialog opens in
the app's folder (or the request's `directory`, when it names a path inside
a place). Hidden: Home, Recents, Trash, Network, and every path outside the
places. **MIME**: the fork asks `mime_guess` (by extension) on Fuchsia, so
filters by extension work and MIME filters match through its table.

**The Files app** (S3.2) shows all of `files/`: Home is `files/`, with
Music, Pictures, Videos, **Application Data** and the user's own folders. On
disk an app's visible folder is `AppData/<app id>` (S3.2a, §4.10); the fork
shows it as the app's name. The names come from `camellia.settings.Library`
(the launcher's `apps.ron`). This is one patch in the fork's location naming.
(Rejected: a files-service view of `files/` with display names, which would
put every Files write through a translating vfs layer.) Application Data and
the app folders in it cannot be renamed, moved or deleted (S3.2b, §4.11).

### 4.4 Save

Save offers only writable places, so only the app's own folder. The user
picks a folder in it and a name; if the name exists, the dialog asks to
replace it. The reply is the path, and the app writes the file itself, as
it does for any file in its folder (S0 §4.5: saving is the app's job). A
cancelled save leaves nothing behind, because nothing was created.

### 4.5 The window: transient and modal

`WindowSelf.CreateToplevel` takes a parent the caller owns, and refuses any
other (`NOT_A_WINDOW`). The picker owns no window when a request arrives, so
S3 adds one method on the same protocol (the budget holds):

```
WindowSelf.CreateTransient(parent ViewRef, annotations) -> (token, window id)
```

- **Proof by possession.** The parent is a `fuchsia.ui.views.ViewRef`
  handle, not a koid. The app's runtime made that `ViewRef`
  (`ViewRefPair::new()` in `flatland.rs`) and duplicates it into its request.
  No other app holds it, so nobody can attach a dialog to a window it does
  not own.
- **Placement.** Centred on the parent, clamped to the work area, at the
  dialog's preferred size (A8's `camellia:preferred_*` annotations; the
  fork's 1024x640 default).
- **Stacking.** Raised with its parent (`raise_over` the parent), never
  below it. Follows the parent's workspace. Minimizing the parent minimizes
  it.
- **Modality.** While a transient is open, a press on its parent focuses
  the transient instead, and keyboard focus requests for the parent go to the
  transient. The parent is not dimmed (no group opacity in Flatland; design
  rules).
- **Lifetime.** If the parent closes, the WM closes the transient (an
  ordinary close request), and the picker answers the app `CANCELLED`.
- **Chrome.** An ordinary CSD libcosmic window: ring, shadow and corners as
  any other.
- **Identity.** A transient belongs to its parent's app, not to the picker:
  `WatchWindows` reports it with the parent's `app_id` and marks it
  transient, so the dock shows no "file chooser" app and the app switcher
  does not list the dialog on its own. Activating the parent's app brings
  the transient up with it.

The picker's runtime takes the parent from a call the picker makes before
`window::open` (`winit_fuchsia_runtime::set_next_transient_parent`). Its
spawner then calls `CreateTransient` instead of `CreateToplevel`. Everything
after the token is A8's existing path.

### 4.6 The app side

Both APIs end in the same runtime call, in `winit_fuchsia_runtime`
(`chooser.rs`):

1. Pick the parent: the app's **focused** window, else its main window, and
   duplicate its `ViewRef`.
2. Collect the places from the app's own namespace: `/documents` (opened
   read/write) and whichever of `/media/Music`, `/media/Pictures`,
   `/media/Videos` exist (read-only; they are optional routes). Save sends
   only `/documents`.
3. Open a **fresh `FileChooser` connection for this request** and call it on
   the FIDL worker (`shell::run_on_worker`). A connection per request keeps
   requests from different windows of one app independent (§4.9). It is not
   a WM protocol, so `wm_link` does not apply.
4. Turn each `(place, path)` into `file:///<mount>/<path>` for the place's
   mount in the app's namespace.

**libcosmic** (the fork, MPL): `cosmic::dialog` compiles on Fuchsia with a
third back end, `file_chooser/fuchsia.rs`, beside `portal` and `rust_fd`.
Every builder method the xdg back end has is available on Fuchsia
(`accept_label`, `choice`, `current_filter`, `filter`, `modal`, `directory`,
`file_name`), so app code written for Linux compiles unchanged. `FileFilter`
is the fork's own type with the `ashpd` shape (`new`, `glob`, `mimetype`).
Errors map onto the existing `Error` (`Cancelled` for `CANCELLED`).

**cosmic-files' dialog** (the cosmic-files fork, GPL): on Fuchsia,
`cosmic_files::dialog::Dialog::new` issues the same runtime call in its
`Task` and maps the reply to `on_result`. `view` draws nothing and
`contains_surface` is false. cosmic-edit, which links cosmic-files, then
uses the system picker with no change. The picker itself builds the real
dialog: the switch is a feature (`fuchsia-client`, on by default on Fuchsia,
off in the picker).

### 4.7 The picker component

`camellia_file_chooser`: a small GPL crate (~300 lines, the role of
xdg-desktop-portal-cosmic's `file_chooser.rs`) on the cosmic-files fork.

- A libcosmic app with no main window (`exit_on_close(false)`). It serves
  `FileChooser`. Per request it binds the places at
  `/request/<n>/<place>/` (`fdio::Namespace::bind`, as the runtime mounts
  S2's documents), opens one cosmic-files `Dialog` over them in a transient
  window, maps the picked paths back to `(place, relative path)`, and
  unbinds.
- Requests are independent, each with its own dialog window (COSMIC's
  portal does the same: `HashMap<window::Id, Dialog>` in one process).
  cosmic-files' process-wide state is read-only caches and a thumbnail
  semaphore, so dialogs share nothing mutable. A request whose parent
  already has an open dialog fails `BUSY` (§4.9).
- Manifest:
  - **uses** `WindowSelf`; the usual client protocols (Flatland, sysmem,
    fonts, icons, `camellia.settings.Theme`); its own `data` storage. **No
    `files/`, no files-service protocol.**
  - **exposes** `camellia.files.FileChooser`, offered to `#elements`.
- `program.environ`: `HOME` and the XDG variables under its own `/data`
  (as `camellia_files`' manifest does).

### 4.8 `camellia.files` additions (FIDL draft)

```fidl
/// One folder an app can reach, handed to the picker for one request.
type Place = resource table {
    /// "documents", "music", "pictures", "videos": how the app's runtime
    /// maps a result back to its namespace.
    1: id string:32;
    /// Shown in the sidebar (the app's name for "documents").
    2: label string:255;
    3: directory client_end:fuchsia.io.Directory;
    4: writable bool;
};

/// A pick: a path relative to one of the request's places.
type Picked = struct {
    place string:32;
    path string:4095;
};

type FileFilter = table {
    1: name string:255;
    2: globs vector<string:255>:64;       // "*.txt"
    3: mime_types vector<string:255>:64;  // "text/plain"
};

type ChooserError = flexible enum : uint32 {
    CANCELLED = 1;   // the user closed the dialog, or its parent closed
    BUSY = 2;        // this parent window already has an open dialog
    INVALID = 3;     // parent missing or not a live window; no usable place
    FAILED = 4;
};

type OpenKind = flexible enum : uint32 { FILE = 1; FILES = 2; FOLDER = 3; FOLDERS = 4; };

/// Unprivileged: every app. Served by the picker.
@discoverable
open protocol FileChooser {
    flexible Open(resource table {
        1: parent fuchsia.ui.views.ViewRef;
        2: places vector<Place>:8;
        3: kind OpenKind;
        4: title string:255;
        5: accept_label string:64;
        6: filters vector<FileFilter>:32;
        7: current_filter uint32;
        8: directory Picked;              // where to open, if inside a place
    }) -> (struct { picked vector<Picked>:64; }) error ChooserError;

    flexible Save(resource table {
        1: parent fuchsia.ui.views.ViewRef;
        2: places vector<Place>:8;        // writable ones are used
        3: title string:255;
        4: accept_label string:64;
        5: suggested_name string:255;
        6: filters vector<FileFilter>:32;
        7: current_filter uint32;
        8: directory Picked;
    }) -> (struct { picked Picked; }) error ChooserError;
};
```

xdg-portal choices (extra combo boxes) are left out of the first FIDL; the
tables are flexible, so they can be added if a bundled app needs them.
`camellia.window` gains `WindowSelf.CreateTransient` (§4.5). The exact names
are checked against the generated bindings at implementation, per CLAUDE.md.

### 4.9 Many apps, many dialogs

- **Modality is per window.** App A's dialog blocks only the window that
  asked; app B, with or without a dialog of its own, is untouched. Each
  dialog follows its own parent's workspace and closes with it.
- **One open dialog per parent window**, which is what modal means. The
  picker keys pending requests by the parent's `ViewRef` koid; a second
  request for the same window fails `BUSY` (libcosmic maps it to
  `Error::Open`). Two windows of one app may each have one, because the
  runtime opens a connection per request (§4.6).
- **Each dialog sees only its own app's places**: two apps' dialogs open at
  once show two different app folders, from two different requests.
- **The picker crashing** ends every open dialog together: each waiting
  app's call fails (`Error::Response`, not `Cancelled`, and not a hang),
  the WM closes the orphaned transients, and the next request starts the
  picker again (a lazy static child restarts on its next connection).

### 4.10 App folders on disk: `AppData/<app id>` (S3.2a)

**The problem.** Each app's two folders are CF storage, and CF names a
storage folder after the component's moniker relative to the storage
declaration: `elements:<app id>:0/data`. The `:0` and the `data` level mean
nothing (component_manager's `generate_moniker_based_storage_path` keeps
them "for backwards compatibility"; `:0` was once an instance number), and
the same comment calls the layout "only temporary, until the storage
instance id migration changes this layout". Left alone, a Fuchsia upgrade
could rename every app's folder on the user's volume, and the on-disk name
is noise in recovery tools and backups.

**The decision: Camellia owns the name.** On disk an app's folders are
`apps/<app id>` (hidden) and `files/AppData/<app id>` (visible): the app id,
nothing else. Apps, manifests, `element_manager` and the launch path do not
change; apps still get `data` and `documents` storage.

**How.** A storage capability is backed by a directory capability, and
component_manager reaches the folder only through that directory:

1. once per app it opens the backing directory and creates
   `elements:<app id>:0`, then `data` inside it (`create_directory_recursive`,
   one `MAYBE_CREATE` open per level);
2. each time the app opens its storage, it opens
   `elements:<app id>:0/data/<rest>` in the backing directory.

So the files service serves the backing directories itself
(`app_data` and `app_documents`, `app_folders.rs`) instead of handing out
plain subdirectories of the user root:

- `<collection>:<app id>:0` is a small virtual directory whose one entry is
  `data`; opening it makes sure the real `<app id>` folder exists;
- `<collection>:<app id>:0/data/<rest>` is forwarded to `<app id>/<rest>` on
  the real volume, on the app's own channel. After the open the app talks to
  Fxfs directly, as before: the service is in the open path only, where
  `user_root` already put it.
- Anything else (a deeper moniker: an app's own child components with
  storage; a malformed name) is refused and logged. No app has one today.

The collection is dropped from the name: an app id is in one collection
only (`element_manager`'s `url_to_collection`), so the Files app's hidden
folder is `apps/org.camelliadesktop.Files` like any other.

**Existing folders** are moved once, at the service's start, before
anything is served: `<base>/<collection>:<id>:0/data` becomes `<base>/<id>`
(one Fxfs rename) and the empty moniker level is removed. A clash (both
exist) leaves both and logs it, never merges.

**What still depends on CF.** The storage *key* is still the moniker: the
element is named by the app id (P1a) and `#elements` is never renamed (S0
§4.1). What no longer depends on CF is the on-disk layout. CF deletes an
app's storage only for a collection without `persistent_storage`; both user
collections keep it, so that path never runs (if it did, it would fail at
our virtual level, not delete a user's folder).

### 4.11 Protected folders (S3.2b)

Renaming, moving or deleting an app's folder loses its files from the
app's point of view: the next open makes a new, empty folder under the old
name, and the user's files sit elsewhere. S0 §4.1 already says
`AppData` cannot be renamed or deleted. Directory rights cannot express it
(`MODIFY_DIRECTORY` covers create, rename and unlink together), and the
Files app is the only component that can reach these folders, so the rule
lives in the fork, in one function (`fuchsia::protected`):

- **`files/AppData` and each folder directly in it** cannot be renamed,
  moved, cut, deleted or trashed;
- **`files/AppData` itself takes no new entries**: no New Folder, New File,
  paste or drop at that level. A user folder there would be an orphan no app
  sees, or, named like an app id, the folder of an app installed later;
- **everything inside an app's folder stays editable**: moving a file in is
  how the user gives it to the app (S0 §4.3).

Enforced at the seam every gesture reaches (the operation queue: rename,
move, delete, trash, paste), and shown in the UI (the menu entries greyed,
the keyboard shortcuts doing nothing), so a path a menu does not cover is
still refused. Context menus are libcosmic popups over the popup FIDL the
global menu and the applets already use; S3.2b's test is their first use in
cosmic-files.

### 4.12 The picker in detail (S3.4)

What §4.7 leaves open, settled against the code (2026-11-05).

**A windowless runtime.** Every client so far starts from the session's
`CreateView2`. The picker has no window of its own, so the runtime gains
`bootstrap_windowless()`: fonts, theme and the FIDL worker, no
`ViewProvider`, no bootstrap window. winit's Fuchsia back end already
handles an app with no registered view (its first `create_window` goes to
the spawner), and libcosmic's `Settings::no_main_window(true)` runs the app
as an iced daemon that opens windows only when asked: COSMIC's own portal
draws its dialogs this way. Each spawned window fetches its own scale, as A8
toplevels do.

**Serving a protocol from an app.** The runtime owns the outgoing
directory. `winit_fuchsia_runtime::serve(name, handler)`, called before
bootstrap, adds a protocol to it; the handler runs on the FIDL worker. The
picker serves `FileChooser` there and talks to the iced app over a channel
(a subscription), the shape S2's `DocumentHandler` already has.

**The picker asks for the window, not the runtime.** If
`CreateTransient` fails inside `window::open`, iced turns the failed
`create_window` into a panic, and one bad request would end every open
dialog. So the picker calls `CreateTransient` itself, on the worker, before
anything is drawn: a parent that is not a live window answers `INVALID` and
nothing else happens. The token goes to the runtime as
`TransientParent::Created`, and the next `window::open` uses it instead of
asking the WM. The runtime's "next window" slot is one slot, so the picker
opens one dialog at a time and starts the next request's window only after
the previous one has opened (milliseconds; requests still run concurrently
once open).

**Per request, on the worker:** check the request (at least one place;
`Save` needs a writable one; a parent with a dialog already pending or open
is `BUSY`), bind each place at `/request/<n>/<place id>`, get the
transient's token, hand the request to the app, await its answer, unbind,
reply. The worker owns the namespace binds, so a request is always unbound,
whatever the dialog did.

**Per request, in the app:** one cosmic-files `Dialog` (the portal's
`HashMap<window::Id, Dialog>`), built with the request's places, kind,
title, accept label, filters, start folder and suggested name. Its result is
mapped back to `(place, relative path)`: the path must be inside one of
**this request's** places, have only normal components, and for `Save` be
in a writable place; anything else is `FAILED` and logged. A close request
for the dialog's window (its parent closing, S3.3) answers `CANCELLED`.

**The dialog sees only its places: four hooks in the fork** (`fuchsia.rs`,
one-line call sites):

1. `DialogSettings::places` carries the places (path and label) into the
   dialog;
2. the sidebar shows exactly those places (no Recents, favourites or
   mounts);
3. the path bar stops at a place, showing its label, as it stops at Home
   on Linux (`folder_name`);
4. **confinement**: a dialog's `Tab` gets the places as its roots, and
   `Tab::change_location`, the only place a tab's location changes, refuses
   a location outside them. That covers every way of navigating: sidebar,
   path bar, going up, typed paths, history and search. Two dialogs in one
   process therefore cannot see each other's places, although both are in
   the picker's namespace.

The start folder is used as given on Fuchsia (no `canonicalize`).

**Testing without the app side.** The runtime's `chooser.rs` and
libcosmic's back end are S3.5, so S3.4's client is the test puppet. It
calls `FileChooser` directly, with the `ViewRef` of its main window (the
runtime gains `main_view_ref()`) and a folder of its own in `/tmp` as its
`documents` place, and publishes the answer in Inspect. The T4 realm gains
the picker as a child, routed as the user layer routes it. The T3 golden of
the dialog over its parent needs a product app that opens one, so it moves
to S3.5.

### 4.13 The app side in detail (S3.5)

What §4.6 leaves open, settled against the code (2026-11-06).

**libcosmic cannot call the runtime; the runtime installs a hook.** The
runtime depends on libcosmic, not the other way round, and libcosmic has no
FIDL. So the fork's back end, `dialog/file_chooser/fuchsia.rs`, is
transport-free, the shape S2's `dbus_activation_fuchsia.rs` and G3's
`theme::fuchsia` already have: it turns a builder into a plain `Request`
(kind, title, accept label, start folder, file name, filters, current
filter), hands it to a function the runtime installed at bootstrap
(`set_chooser`), and gets back URLs or an `Error`. With no hook (an app
outside Camellia's runtime) every call fails `Error::Open`, never a hang.

- `dialog` compiles on Fuchsia (`cfg(any(xdg_portal, feature = "rfd",
  target_os = "fuchsia"))`); the xdg back end's builder methods
  (`accept_label`, `choice`, `current_filter`, `modal`) are compiled for
  Fuchsia too, so code written against the portal builds unchanged.
- `FileFilter` and `Choice` on Fuchsia are the fork's own types with
  ashpd's constructors (`FileFilter::new(..).glob(..).mimetype(..)`,
  `Choice::new`/`insert`/`boolean`). Choices are not sent (§4.8); a
  response's `choices()` is empty.
- The current filter is sent as its index among the filters when it is one
  of them, and appended to them otherwise (the portal's rule).
- Errors: `CANCELLED` is `Error::Cancelled`; `BUSY`, `INVALID`, `FAILED`
  are `Error::Open` (or `Error::Save`) carrying the reason; a picker that
  goes away mid-request (the call's channel closes) is `Error::Response`.
- A save the user cancels is `Error::Cancelled`, as on the portal (rfd's
  `Ok(Response(None))` is rfd's own).

**The runtime's client** (`winit_fuchsia_runtime/src/chooser.rs`):

1. **Parent.** The worker's loop answers a `DialogParent` message from its
   own window table: the window that last reported focus
   (`WatchFocused`), if it is still an ordinary window of this process (not
   a popup, shell surface or dialog), else the main window. In practice the
   asking window: its button was just pressed.
2. **Places** from the app's own namespace: `/documents` opened
   read/write as `documents`, and each of `/media/Music`, `/media/Pictures`,
   `/media/Videos` that is present, read-only. A missing optional route
   fails its open, and that place is left out. `Save` sends only the
   writable places. The runtime labels them "Documents", "Music", ...; the
   picker relabels the app's folder (below).
3. **The start folder** given as a path (`directory(...)`) is sent only
   when it lies inside one of those mounts, as a `Picked`.
4. **A fresh `FileChooser` connection per request**, on the worker. The
   chooser is not a WM protocol, so `wm_link` does not apply.
5. **URLs**: each `Picked` becomes `file:///<mount>/<path>` for its place's
   mount, each segment percent-encoded. An answer naming a place this
   request did not send is `Error::Response`.

Apps get the protocol from `user_files.shard.cml` (an optional protocol
use: an app with the user's files can ask for a dialog over them).

**The app's folder is called by the app's name** (decided 2026-11-06,
closing open question 2). In Files it is Home > Application Data > *the
app's name*; a dialog saying "Documents" names a folder the user can find
nowhere. The name is not looked up: the app host already resolved the app's
display name at launch and annotated the element with it, so the window
manager holds it per window (the launch title, kept apart from what the
window sets later). `CreateTransient` answers it as `app_name` (else the
app id), and the picker puts it on the `documents` place. The picker learns
exactly that one string about the app, and gets no app library: reading the
whole library to name one folder was the first version and was dropped.
An app launched by URL, not through the app host (the golden harness), has
no launch name; its folder then shows a name made from its package URL.

**Size, in the app's units (G1).** A dialog's size is logical, like any
window's preferred geometry: `CreateToplevel` and `CreateTransient`'s
`preferred_*` annotations are now scaled by the window manager exactly as
`RegisterPreferredGeometry` always was (before, they were taken as device
pixels, so at the shipped scale 1.35 every spawned window and dialog came
out 26% small). The picker's dialog is **720x480** (cosmic-files' own
1024x640 would be 1382x864 device pixels at 1.35, three quarters of a
1080p screen), with the details pane closed by default (the user's choice
is kept), which leaves the sidebar and a list room; the picker hands the
same size to the dialog's window, so there is no second resize. A dialog's
size is its own, never its parent's: over a small window it extends past
it, centred, kept inside the work area. A resize registered after creation
re-centres a dialog on its parent (`apply_preferred_size`). In tiling mode a
dialog floats, as since S3.3. No minimum size: the WM has none for any
window yet; noted, not needed for legibility.

**Acceptance with an unmodified example.** libcosmic's `examples/open-dialog`
is built from the fork's own `src/main.rs`, as a module of a Camellia
`main` (`#[path]`), which starts the runtime and runs the example's public
`App` with the example's own settings, as `camellia_files` wraps
cosmic-files. The example is compiled with its default feature
(`xdg-portal`), so it builds its filter with `glob`. It opens the file with
`tokio::fs`, and the tree's tokio has no `fs` on Fuchsia, so tokio gains it
there (a Fuchsia-only `[gn.package]` cfg, blessed with `cargo-toml.patch`):
any COSMIC app that opens what its dialog returns needs the same. The
example only opens; saving is accepted through the test puppet, which now
asks through libcosmic's API as an app does.

### 4.14 cosmic-files' dialog as a client, and cosmic-edit (S3.6)

Settled against the spike (`s3_6_cosmic_edit_spike.md`, 2026-11-06).
Decided: S3.6 lands **without a clipboard** (ROADMAP_LIBCOSMIC.md B36), and
apps keep iced's **tokio executor** (one worker, time driver only; spike §9).

**The client dialog** (cosmic-files fork, GPL). cosmic-edit calls
`cosmic_files::dialog::Dialog` in-process, at three sites: open files, open
folders, save. With the cfg `feature = "fuchsia-client"` the fork's `dialog`
module keeps its public types (`Dialog`, `DialogKind`, `DialogMessage`,
`DialogResult`, `DialogSettings`) and replaces `Dialog` with a client in a
new child module, `dialog/client.rs` (it reads `DialogSettings`' fields
without new accessors; upstream's `Dialog` and its `impl` get one `cfg`
each):

- `Dialog::new(settings, mapper, on_result)` builds libcosmic's
  `file_chooser` request from the settings and returns a `Task` that awaits
  it and yields `on_result(result)`. No window is opened: the system picker
  draws the dialog, over the app's focused window (§4.13).
- `DialogKind` maps one to one: `OpenFile` / `OpenMultipleFiles` /
  `OpenFolder` / `OpenMultipleFolders` to `open_file` / `open_files` /
  `open_folder` / `open_folders`, `SaveFile { filename }` to `save_file`
  with `file_name(filename)`. Titles and accept labels stay cosmic-files'
  own (`DialogKind::title`, `accept_label`), so the dialog reads as it does
  in-process.
- `DialogSettings::path` is the start folder (`directory`), as in-process:
  cosmic-edit passes a document's folder and its name in `SaveFile`.
- Results: picked URLs become paths (`Url::to_file_path`; a URL that is not
  `file:` is dropped), `DialogResult::Open(paths)`; `Cancelled` is
  `DialogResult::Cancel`; any other error is logged and is `Cancel` too
  (cosmic-files' dialog has no error result, and the app then does
  nothing, as when the user cancels).
- The `Task` stores the result and yields an empty `DialogMessage`; the app
  hands it to `update`, as it does every dialog message, and `update` answers
  `on_result` (which need not be `Send`). `subscription` and `set_focused`
  do nothing; `view` draws nothing; `window_id` is a fresh `window::Id` no
  window will have.
- The request leaves in `new`: `set_title`, `set_accept_label`,
  `set_choices` and `set_filters` keep their signatures and cannot reach it
  (cosmic-edit calls none of them).

The type of `Dialog::new` and the result's timing are the in-process
dialog's: one `on_result` message after the dialog closes. Pure mapping
(settings to request, response to `DialogResult`) is a function with unit
tests; only the `Task` touches the runtime.

**Two builds of one fork.** The picker needs the real dialog; cosmic-edit
the client. GN builds the fork twice from the same sources (S3.1's
`rustc_library`, now a template in `camellia_files/BUILD.gn`):
`cosmic_files` (Files, the picker) and `cosmic_files_client` (same crate
name, `--cfg feature="fuchsia-client"`, declared in the fork's
`Cargo.toml`). The client build compiles the whole crate; the linker keeps
what the dialog types reach. Both builds have unit tests
(`cosmic_files_tests`, `cosmic_files_client_tests`): Camellia's own, in
`fuchsia.rs` and `dialog/client.rs`. Until S3.6 the fork's tests were
never built (the library had no `with_unit_tests`). Upstream's five test
modules are gated off on Fuchsia (one `cfg` each): they need `test-log`,
which the tree does not vendor, and a Linux home.

**cosmic-edit** (`third_party_patches/forks/cosmic_edit`, GPL, built by GN
like cosmic-files, §5.1; submodule at `epoch-1.11.0`), packaged as
`camellia_edit`, an ordinary element with `user_files.shard.cml`, in the app
library (`apps.ron`). Its fork, as the spike measured, plus:

- **Off on Fuchsia** with `cfg` gates on the existing lines: `fork::daemon`;
  git integration (`git.rs` runs the `git` binary; the git pane stays
  empty; `patch` and `nom` 7 are not vendored); save as root (`pkexec`);
  New window (the action is hidden: it starts a second copy of the
  executable); `env_logger` (the component logs through
  `#[fuchsia::main]`); `open::that_detached` (a `fuchsia.rs` shim failing
  `Unsupported`; links later go through the app host).
- **Entry point**: as `camellia_files` and `cosmic_open_dialog`, a Camellia
  `main.rs` starts the runtime and runs the fork's `App`, the fork's `main`
  built as a module (`#[path]`).
- **cosmic-config and state** under the app's `/data`, as every libcosmic
  app.

**The tree** (blessed in `cargo-toml.patch` and `third_party_patches/forks`):

- **cosmic-text** moves from `vendor/` to `forks/cosmic-text-0.19.0` with
  one change: its `syntect` dependency drops default features for
  `default-fancy` (pure-Rust `fancy-regex`, no Oniguruma). The consumer entry
  gains `features = ["syntect", "vi"]`. Every user of cosmic-text (the WM,
  every app) builds them; the stripped binaries of the WM and of one app are
  measured before and after (step 1's close-out).
- **New crates** (spike §6, minus git's and `env_logger`): `syntect`
  (`default-fancy`), `two-face` (`syntect-default-fancy`), the `grep` family,
  `cosmic-syntax-theme` (MPL; a git dependency vendored like libcosmic's,
  with its `build.rs` output, `cosmic_dark.tmTheme` and
  `cosmic_light.tmTheme`, checked in under `compat/` and `OUT_DIR` set to it,
  as `palette` does).

## 5. Components

| Component | Layer | Licence | Change |
|---|---|---|---|
| `third_party_patches/forks/cosmic_files` | — | GPL-3.0 | the fork (S3.1, §5.1); display names (§4.3, S3.2); protected folders (§4.11, S3.2b); the place-restricted dialog for the picker and the Fuchsia dialog client (§4.6) |
| `camellia_files` | user | GPL-3.0 | S3.2: a static child of the user layer with `files/` rw and `OpenWith`; `apps.ron` entry |
| `camellia_app_host` | system | BSD | S3.2: start a static child of the user layer by app id and present its view |
| `camellia_file_chooser` | user | GPL-3.0 | new: serves `FileChooser` over the request's places (§4.7) |
| `camellia_user_session.cml` | user | BSD | both children and their offers; `FileChooser` to `#elements` |
| `camellia_wm` | system | BSD | `CreateTransient`; transient placement, stacking, modality, lifetime, identity (§4.5) |
| `winit_fuchsia_runtime` | in apps | BSD | `chooser.rs` (§4.6); `set_next_transient_parent` (§4.5) |
| libcosmic fork | in apps | MPL | `dialog` on Fuchsia, `file_chooser/fuchsia.rs` (§4.6) |
| `fidl/camellia.files`, `fidl/camellia.window` | — | BSD | §4.8 |
| `user_files.shard.cml` | apps | BSD | uses `camellia.files.FileChooser` |

`camellia_files_service` gains only S3.2a's backing directories (§4.10):
there are no grants.

**Licence boundary.** GPL code is in the cosmic-files fork and the two GPL
packages (`camellia_files`, `camellia_file_chooser`). Each carries the
GPL-3.0 text and an SPDX line. `FileChooser` is FIDL (BSD), and every client
of it is BSD/MPL. cosmic-edit links cosmic-files and is GPL already.
Shipping a binary of the picker or the Files app means offering their source
(SHELL_ARCHITECTURE §7d, LICENSE).

### 5.1 The cosmic-files fork: source layout and upstream sync

The same two records as libcosmic (`third_party_patches/README.md`), but
**not** in `//third_party/rust_crates`:

```
third_party_patches/submodules/cosmic_files          pristine upstream at the epoch tag (epoch-1.11.0)
third_party_patches/forks/cosmic_files               the fork: blessed copy AND the copy the build reads
third_party_patches/patches/cosmic-files-fuchsia.patch   the delta, regenerated with every fork edit
```

- **Built by GN from `//src/camellia`.** libcosmic sits in
  `rust_crates/forks` only because cargo must resolve it and Bazel's
  `crates_vendor` sandbox cannot see `//src/camellia`. cosmic-files needs no
  cargo: it is a hand-written `rustc_library` (in `camellia_file_chooser`'s
  tree, or `third_party_patches/forks/cosmic_files/BUILD.gn`) whose
  `source_root` is the fork's `src/lib.rs` and whose deps are
  `//third_party/rust_crates` groups, like every Camellia crate.
  - Its permissive dependencies are vendored the normal way (spike §6): named
    as consumer deps in `rust_crates/Cargo.toml` so their groups exist, with
    the features the fork asks for.
  - What its `build.rs` and Cargo would set goes in `rustenv`: the i18n
    macros read `CARGO_MANIFEST_DIR` (for `i18n.toml`) and `CARGO_PKG_NAME`,
    as libcosmic's `[gn.package]` env does. `xdgen` (desktop files) is not
    needed.
- **Why not `rust_crates`:** it keeps GPL code out of Fuchsia's third-party
  tree and its licence gate (which would refuse GPL-3.0), and there is one
  copy, so the blessed-vs-live drift trap cannot happen.
- **`sync-submodules.sh`** verifies the patch round-trip for cosmic-files
  (a new entry in its patched list) but never deploys it: there is nothing
  to copy.
- **Upstream sync: libcosmic and cosmic-files move together, by epoch.**
  A mismatched pair does not compile (spike §4). Each bump is S3.0's
  method: move both submodules to the new epoch's tag/rev, three-way merge
  each fork, regenerate and `--verify-only` the patches, build, review the
  goldens.
- **A small patch, by construction.** Camellia's behaviour lives in new
  files in the fork (`fuchsia.rs`, the Fuchsia dialog client,
  display names, the `mime_guess` path), and upstream files get only
  one-line hooks and `cfg` gates. A merge conflict then needs upstream to
  edit one of those lines.
- **GPL hygiene:** upstream's `LICENSE` (GPL-3.0) stays in the fork
  directory; `camellia_file_chooser` carries GPL-3.0 and an SPDX line;
  NOTICE gains the source offer for both.

## 6. Order and dependencies

Reordered 2026-11-05: the Files app's place in the user layer comes first,
because the picker builds on the same placement and the user gets a working
Files app with the whole of their files.

```
S3.0  libcosmic at COSMIC Epoch 1.11                      (done 2026-11-02, s3_0_cosmic_epoch_1_11.md)
S3.1  cosmic-files runs on Fuchsia as camellia_files      (done 2026-11-05, §11)
S3.2  Files in the user layer: files/ rw, launched by app id from the launcher and
      dock, Music / Pictures / Videos / Application Data with app names    (was S5)
S3.2a app folders on disk are AppData/<app id> (files service, §4.10)
S3.2b Application Data and app folders protected in Files; context menus (§4.11)
S3.3  WM: CreateTransient + modality (unit tests, T4 e2e)          (done 2026-11-05, §11)
S3.4  camellia_file_chooser: cosmic-files' dialog over the request's places (done 2026-11-06, §11)
S3.5  runtime chooser.rs + libcosmic fuchsia back end -> acceptance (done 2026-11-06, §11)
S3.6  cosmic-files' dialog as a FileChooser client (lands with the cosmic-edit port, §4.14):
        1 cosmic-text fork: syntect default-fancy, `syntect` + `vi`; sizes measured
        2 vendor syntect, two-face, grep, cosmic-syntax-theme
        3 the fork's dialog/client.rs and the cosmic_files_client build
        4 the cosmic-edit fork, camellia_edit
        5 acceptance (§9)
```

## 7. Performance

- The first dialog of a session starts the picker (libcosmic start, theme,
  fonts, first frame). Later dialogs open in one `CreateTransient` round trip,
  a few namespace binds and a folder listing. Measure the cold start on FEMU
  in S3.4; on FEMU it is a correctness number only (H0).
- While a dialog is open, cosmic-files watches the shown folder with
  notify's `PollWatcher` (no Fuchsia backend). Measure CPU on the NUC; if it
  matters, rescan on focus instead.
- Results cost nothing after the reply: the app opens its own files
  directly, with no service in the path.

## 8. Security and threat model

- **No escalation, by construction.** The picker receives only directory
  handles the asking app already holds (its own folder rw, the media folders
  ro) and returns paths inside them. An app can only hand over what it has,
  so a request can never widen anyone's access; the picker itself has no
  access to the user's files.
- **The picker holds the handles only for the request** and unbinds them
  when it replies; it keeps nothing of an app's between requests.
- **An app drawing a fake dialog gains nothing**: there is nothing to gain.
- **Modality cannot be aimed at another app.** `CreateTransient` needs the
  parent's `ViewRef` handle, which only the parent's owner has (§4.5).
- **Dialog spam** is bounded at one open dialog per parent window (§4.9),
  and a dialog is attached to its parent's workspace and closes with it.
- **The Files app is the trust boundary** for the whole of `files/` (rw):
  it alone moves files between folders and calls `OpenWith`.
- **Logout** ends both components with the user layer.
- Paths are logged only relative to a place or to `files/`, and only at
  debug.

## 9. Testing

- **S3.2** (T3, extending `files_app`): Files launched from the launcher
  shows Music, Pictures, Videos and Application Data, and an app's folder
  under its name; a file staged with `files-ctl put` into an app's folder
  appears there; a copy from Pictures into an app's folder lands where the
  app sees it (read back through `files-ctl cat`).
- **S3.2a** (unit, `app_folders.rs` and `layout.rs`): moniker names to app
  ids (accepted, refused); old folders moved, a clash left alone, a second
  start a no-op. Hermetic (`camellia_files_service_tests`): an app's files
  land in `apps/<name>` and `files/AppData/<name>`, no moniker level is
  created, a relaunch finds them. The move of existing folders runs for real
  on the harness's `Golden` account, which has old-layout folders (log line
  and the account's files checked once). T3 `files_app_data` stages its file
  at the new path.
- **S3.2b** (T3): right-click an app folder in Application Data: Rename,
  Move to Trash / Delete and Cut are greyed; F2 and Delete do nothing; New
  Folder in Application Data is refused; right-click a file inside the app's
  folder: the entries are live, and a rename works.
- **S3.3, as landed**: unit tests in `layout/transients.rs` (one dialog per
  window, no cycles, the chain's top takes input, a dialog paints above its
  window, chains settle), `layout/workspace.rs` (focus redirect, minimize and
  restore together, maximize keeps the dialog focused, always floats,
  closing either end), `layout/workspace_set.rs` (a window moves workspace
  with its dialog) and `layout/floating.rs` (`centered_on`); T4 e2e
  `a_dialog_is_centred_focused_and_modal`, `closing_a_dialog_unblocks_its_window`,
  `a_dialog_minimizes_and_restores_with_its_window`. The parent-closes case
  and `WatchWindows` with two apps wait for S3.4, whose picker is a second
  component (below).
- **WM** (unit, `src/layout/`): transient placement (centred, clamped),
  stacking with the parent across raises, workspace switch, minimize; focus
  redirect; closing the parent closes the transient; a `ViewRef` that is not
  a live window is refused.
- **Runtime and libcosmic back end** (unit): the places collected from a
  namespace (media optional); `(place, path)` to URL; builder to FIDL
  mapping; `CANCELLED` to `Error::Cancelled`.
- **Picker** (hermetic): a request's places are visible at `/request/<n>/`
  during the request and gone after it; a pick outside every place cannot be
  returned; Save is refused when no writable place was sent.
- **S3.4, as landed**: unit tests in `camellia_file_chooser/src/request.rs`
  (places bound per request, `Save` offers only writable places, bad ids
  refused, the start folder only inside a place, answers only inside this
  request's places and with normal components, a save needs a name in a
  writable place) and in the fork's `fuchsia.rs` (a tab stays inside its
  places, a place names itself in the path bar; not built until S3.6,
  §4.14); T4 e2e
  `the_chooser_opens_a_dialog_of_the_asking_window`,
  `the_chooser_picks_a_file_in_the_apps_folder` (after going up and back),
  `the_chooser_saves_into_the_apps_folder`,
  `a_second_request_for_one_window_is_busy`,
  `closing_the_window_cancels_its_dialog`,
  `two_apps_each_get_their_own_dialog`,
  `a_maximized_dialog_keeps_the_picker`, with the test puppet as the client
  (`open_chooser`).
- **S3.5, as landed**: unit tests in `winit_fuchsia_runtime/src/chooser.rs`
  (picks to URLs in the app's namespace, answers outside the request
  refused, the start folder only inside a place, errors onto libcosmic's,
  kinds and filters to FIDL, the parent is the focused window else the
  main one) and `camellia_file_chooser/src/request.rs` (the app's folder
  takes the app's name); T4 e2e, the puppet now asking through libcosmic's
  API: the S3.4 cases read back the picked and saved files,
  `a_save_onto_an_existing_name_asks_to_replace`,
  `stopping_the_picker_fails_every_open_dialog` and
  `a_dialog_is_sized_in_the_apps_units` (scale 2); T3 goldens
  `open_dialog_example` (the dialog over libcosmic's unmodified example) and
  `open_dialog_example_read` (the example showing the file it was given).
- **S3.6** (§4.14): unit tests in the fork's `dialog/client.rs` (each
  `DialogKind` to its request, cosmic-files' title and label kept, the
  start folder from `path`, picked URLs to paths, a non-`file:` URL dropped,
  `Cancelled` and other errors to `Cancel`) and, now built, its
  `fuchsia.rs`. Acceptance is T3, on the real session, not T4: the hermetic
  realm cannot see what the editor shows (cosmic-edit publishes no
  Inspect of its buffer), and the test puppet cannot link the client
  dialog without becoming GPL. Scenarios `edit_open_dialog` (cosmic-edit's
  Open over its folder and the media folders), `edit_open_music` (a file
  staged in Music opens and shows its text) and `edit_save` (typed text
  saved as a new file in its folder, read back by the harness's new
  `{ accounts = "cat <path> <text>" }` check). No new e2e cases, so
  DEBT12's trigger moves to the next task that adds some.
- **T4 e2e** (`camellia_e2e_tests`): a puppet asks to open, scripted input
  picks a file staged in its folder, the puppet reads the right bytes; save
  to a new name, then to an existing name with the replace confirmed;
  cancel; close the parent while the dialog is open.
- **Concurrency** (T4 e2e, §4.9): two apps open dialogs at once and each
  sees its own folder; two windows of one app each open one; a second
  request for the same window fails `BUSY`; killing the picker with two
  dialogs open fails both calls and closes both transients, and the next
  request works; `WatchWindows` lists each transient under its parent's app.
- **T3 golden** (S3.5, the first product app that opens a dialog): the open
  dialog over its parent, settled (cosmic-dark, 1.0; the matrix at 1.35 and
  2.0 for the chrome).
- **Acceptance (B35):** libcosmic's unmodified `examples/open-dialog` opens
  and saves a file through the picker. With the cosmic-edit port (S3.6):
  cosmic-edit opens a file from Music and saves a new file into its folder.

## 10. Open questions

1. **"Browse other folders..."** If users miss opening files from their own
   folders inside an app, a later step can add it: the picker would gain
   read access to `files/` for that one path and hand the pick back as an S2
   document (Open With's mechanism). `FileChooser`'s tables are flexible, so
   it would not break the first version. Not planned.
2. ~~**The app's folder label.**~~ Settled in S3.5 (§4.13): the app's launch
   name, from the window manager.

## 11. Close-outs

### S3.0 (done 2026-11-02)

`s3_0_cosmic_epoch_1_11.md`.

### S3.1 (done 2026-11-05): cosmic-files runs on Fuchsia

**What landed.**

- **Records** (§5.1): `submodules/cosmic_files` at epoch-1.11.0 (`3cc4b80`),
  the fork in `forks/cosmic_files`, and `patches/cosmic-files-fuchsia.patch`
  (304 lines: the manifest, the new `src/fuchsia.rs`, and hooks in
  `lib.rs`, `app.rs`, `tab.rs`, `mime_icon.rs`). `sync-submodules.sh`
  verifies it and never deploys it.
- **`//src/camellia/camellia_files`** (GPL-3.0): `rustc_library("cosmic_files")`
  from the fork (sources in a generated `.gni`), the binary
  (`bootstrap()`, then `cosmic_files::fuchsia::run()`), an ordinary element
  manifest with `HOME=/documents` and the XDG directories under `/data`.
- **The tree** (blessed in `third_party_patches/README.md` §7a-b):
  - a consumer block for cosmic-files' direct dependencies, which vendored
    74 crates (ICU4X 2.2 components and data, compio, trash, ignore,
    notify-debouncer-full, ...). Two existing crates moved: `writeable`
    0.6.3 -> 0.6.4 (compatible), and iana-time-zone's `windows-core`, now
    an empty stub at 0.61.2;
  - `num_cpus`, `tar`, `zip` declared for Fuchsia;
  - `md5-0_10` with `group_name = "md-5-0.10"`;
  - `sha2-0.10` visible to `//src/camellia/*`;
  - `[gn.package]` sections for the build-script crates;
  - two compio forks (three `AsRawFd` gates);
  - empty `windows` 0.62.1 / `windows-core` 0.61.2 stubs;
  - `camellia_files` on the `regex` allowlist (`rust-crates-visibility.patch`);
  - compio-runtime on `scoped-tls`'s allowlist, which tags the package
    non-production (DEBT10);
  - libcosmic gains `surface-message`, which is inert on Fuchsia (a8 §6.2).
  - Not taken: libcosmic's `tokio` (it would change every app's executor)
    and `advanced-shaping` (every app's shaping): cosmic-files compiles
    without both.

**Measured on FEMU.**

- It renders as COSMIC Files (cosmic-dark under the harness, camellia-dark
  otherwise): sidebar, folder list with sizes and dates, and Home marked.
- It opens in Home. New Folder (Ctrl+Shift+N) and copy/paste ("(Copy 1)")
  work, so compio's operations engine runs on Fuchsia: poll(2) wakes it and
  file I/O goes through its blocking pool.
- Stripped binary 17.4 MB, against Hello's 8.3 MB. Most of the difference
  is ICU4X data.
- Tests: T3 `files_app` (New Folder through the keyboard, pinned
  window-relative, three runs). The full suite with the matrix is GREEN with
  the new dependencies, i.e. no existing app changed.

**Found.**

1. **Pair a COSMIC app with the fork's real base**, never its recorded rev
   (spike §4, S3.0).
2. **cosmic-files' `main` installs a `tracing_subscriber` global**, which
   collides with the component's logger. The fork's `fuchsia::run()` is
   upstream's `main` without it, without argument parsing and without
   daemonizing.
3. **`dirs` 5 (recently-used-xbel's) ignores `XDG_DATA_HOME` on Fuchsia**, so
   recents would have been written into the user's visible folder. Recents
   are off and saved off through the config handler: the app reloads its
   config from cosmic-config, so setting the field alone did not hold.
   They come back with S6.
4. **cosmic-files creates only the last level of its cache path**, so
   `run()` creates the XDG parents. Its one remaining "failed to create
   directory" log is upstream's own message, logged unconditionally ("can be
   expected on first run").
5. **gnaw cannot name a group from an alias of a hyphenated crate**
   (`md-5-0_10` emitted a second `group("md-5")`). Name it with
   `group_name`.
6. **`enforce_source_listing = false` is itself allowlisted**; a GN library
   outside `rust_crates` lists its sources.
7. **A scenario that creates a file must remove it first.** The harness
   account's volume outlives the run, and apps' folders are not part of the
   state the harness resets. Without the removal, the second run's New Folder
   dialog stayed open on "a folder with that name already exists" and its
   caret never let the frame settle. `{ accounts = "rm <path>" }` (and
   `accounts-ctl rm` of an empty folder) is the tool.

**Not yet** (at S3.1). The Files app saw only an app's view; S3.2 below
gives it the whole of `files/`.

### S3.2 (done 2026-11-05): the Files app in the user layer

**What landed.**

- **Placement without new launch machinery.** Camellia builds its own
  `element_manager` package from upstream's component and manifest
  (`session/BUILD.gn`), with one config change: `url_to_collection` sends
  `camellia_files`' URL to a new user-layer collection, `#files_app`. Every
  other app still goes to `#elements`. Presenting, naming and lifetime stay
  upstream's, and no Fuchsia-tree file changed.
- **`#files_app`** (`camellia_user_session.cml`) gets the client offers
  `#elements` gets (fonts, theme, window, graphics, icons, logs, `data` and
  `tmp` storage), minus the per-app folders and the audio/network/Bluetooth
  set, plus `user_root` `subdir: files` read/write as `files` and
  `camellia.settings.Library` (the session now offers `Library` to the user
  layer). `element_manager`'s `stopped` events cover both collections.
  `OpenWith` is not routed until S4 uses it.
- **The app host** looks an app id up in both collections (`find_child`); a
  collection the layer does not have (a test realm) counts as not holding it.
  Launch, bring-forward, broken-child removal and Open With all go through it.
- **`apps.ron`**: Files (`org.camelliadesktop.Files`,
  `system-file-manager`), in the launcher; not a dock favourite.
- **The fork** (`fuchsia.rs` and three one-line hooks in `tab.rs`):
  - Home is `/files`; `user-dirs.dirs` names Music, Pictures and Videos for
    `dirs`, so cosmic-files' own favourites find them;
  - Application Data is a `Favorite::Named` added once, while the
    favourites are still upstream's defaults;
  - in Application Data an app's folder shows its library name (loaded by
    `camellia_files`' main at start) and opens at its `data` level;
  - the path bar skips the moniker level.

**Measured on FEMU.** Home lists Application Data, Music, Pictures and
Videos with their special-folder icons. Application Data shows "Hello", not
`elements:org.camelliadesktop.CosmicHello:0`. Opening it shows Hello's
files, under Home › Application Data › Hello. Launching Files by app id while
it runs brings it forward (one window). Tests: T3 `files_app` (Home and
sidebar, New Folder) and `files_app_data` (the names, the path bar, the
relaunch), three runs each. The launcher goldens (base and the six matrix
variants) were re-blessed for the new Files row, after Gallery. run_all with
the matrix: GREEN, 42/42 unit, 49 goldens, 42 matrix scenarios.

**Found.**

1. **`element_manager`'s `url_to_collection`** is the cheapest way to give
   one app different offers: a second collection, no new launcher.
2. **The harness's last-resort reset knew only `elements:`.** Files
   survived `--reset`; `destroy_stray_elements` now clears `files_app:` too.
3. **A test-realm user layer has no `files_app`**: `CollectionNotFound` must
   read as "not here", or every launch in the app host's hermetic test
   would see a broken child.
4. **Home is shared by every scenario.** S2's `open_with` stages `Notes/`
   in the harness account's files, so a crop of Home's whole list failed in
   the full suite and passed alone. Pin only what no other scenario can
   disturb (the rows that sort first).

**Not yet** (at S3.2). Moving or renaming an app's folder in Application
Data was not prevented (S0 says it should not be possible): S3.2b. Context
menus were unexercised: S3.2b. Trash and recents are S6; Open With from the
menu is S4.

### S3.2a (done 2026-11-05): app folders on disk are `AppData/<app id>`

**What landed** (§4.10).

- **`camellia_files_service/src/app_folders.rs`**: `AppFolders`, a vfs
  directory per storage root, exposed as `app_data` (over `apps/`) and
  `app_documents` (over `files/AppData/`). `<collection>:<id>:0` is a
  virtual level holding `data`; `data/<rest>` is forwarded to `<id>/<rest>`
  on Fxfs on the app's own channel; anything else is `NOT_FOUND` and logged.
  The app id is checked as an element name (`[A-Za-z0-9._-]`, not `.` or
  `..`).
- **`layout::migrate_app_folders`**, at start before serving: one rename per
  folder, the empty moniker level removed, a clash left alone and logged.
- **Manifests**: the user session's `user_app_data` and `user_documents`
  storage are backed by `app_data` and `app_documents` (no `subdir`); the
  hermetic test realm, line for line.
- **The fork** lost two of S3.2's three hooks (`open_target`, which opened
  an app folder at its `data` level, and `hidden_in_path`, which hid the
  moniker in the path bar) and `app_id_of`: the folder name is the app id.

**Measured.** Unit: 16/16 (`app_id` accepted and refused, path resolution,
nothing else reachable; the move, a clash, a second start, user folders
untouched). Hermetic: `camellia_files_service_tests` passes with
`app_dir` now asserting `<root>/<name>` and no `:` name anywhere under the
storage roots, through two apps, a quit and a relaunch. On FEMU: old-layout
folders planted in a fresh `Golden` account before the service's first start
were moved (`S3.2a: app folders moved to their app ids:
apps/org.camelliadesktop.CosmicHello, files/AppData/org.camelliadesktop.CosmicHello`)
with their files; the Files app's own hidden folder is created as
`apps/org.camelliadesktop.Files`. The `files_app_data` goldens (path bar,
folder list) pass unchanged without the two removed hooks.

**Found.**

1. **component_manager reaches a storage folder only through its backing
   directory**, and every open of an app's storage is a fresh open of
   `<moniker>/data/<rest>` in it (`OutgoingDirConnector`). Owning the layout
   costs no extra hop: the service was already in the open path through
   `add_remote("user_root")`, and the app's connection is Fxfs's.
2. **CF creates the levels one open at a time** (`create_directory_recursive`,
   `MAYBE_CREATE` each), so the virtual level must be a real directory
   connection whose `data` child comes back to us; forwarding the first
   level to Fxfs would create CF's name on disk.
3. **FEMU restarts from a fresh disk**: the harness's account is recreated
   at each emulator start, so a migration is tested by planting the old
   layout before the service's first start, not by upgrading a device.

### S3.2b (done 2026-11-05): protected folders; context menus

**What landed** (§4.11), all in the fork:

- `fuchsia::protected` (Application Data and the folders directly in it)
  and `closed` (Application Data takes no new entries);
- **enforcement** at the top of `App::operation` (`refused`: delete,
  permanent delete, move or rename of a protected path, permissions on one;
  a move, copy, extract, new file, new folder or archive into Application
  Data itself), so every gesture (menu, shortcut, paste, drop) is covered;
- **shortcuts** refused at the top of `update` (`guarded` names the tab a
  message acts on, `refuses` decides), so F2, Delete, Ctrl+X, Ctrl+V and
  Ctrl+Shift+N do nothing where the entry is greyed;
- **menus**: the context menu and the menu bar grey Rename, Cut, Move to and
  Move to trash / Delete permanently for a protected selection, and New
  Folder, New File, Paste, Compress and Extract here in Application Data.

**Measured on FEMU.** The context menu is a libcosmic popup and works over
`camellia.window` popups as it does for the global menu and the applets.
T3, three runs each: `files_protected_menu` (an app folder's menu: Rename,
Cut, Move to, Compress and Move to trash greyed; Open, Copy, Copy to, Show
details, Add to sidebar live), `files_protected_keys` (F2, Delete and
Ctrl+Shift+N in Application Data: no dialog, Hello still there),
`files_app_folder_menu` (a file's menu inside Hello's folder: nothing
greyed), `files_app_folder_rename` (F2 renames `notes.txt` to
`renamed.txt`, checked on disk too). The patch is 595 lines (S3.2: 427).

**Found.**

1. **Compress is an add.** It writes the archive into the current folder,
   so on an app folder it would add to Application Data; the first probe
   showed it live. Greyed with New Folder and Paste.
2. **A menu crop must not touch the row under the pointer**: the row's
   Modified column is a clock and its name column depends on which files
   other scenarios left. The menu crops start inside the menu's border.
3. **The harness captures once, at the end of a scenario**, so a story
   with several settled screens is several scenarios.

**Not yet.** "Open in terminal" and "Open with..." are in the menus and do
nothing on Fuchsia (no terminal; Open With is S4). A refused drop or paste
is only logged, with no message to the user. Trash and recents are S6.

### S3.3 (done 2026-11-05): dialogs in the window manager

**What landed** (§4.5).

- **FIDL**: `WindowSelf.CreateTransient(parent ViewRef, annotations) ->
  (token, window id)`, `CreateTransientError {NOT_A_WINDOW, BUSY}`, and
  `WindowInfo.transient_for` (the parent's window id). `WindowSelf` holds;
  the protocol budget is unchanged.
- **The model** (`layout/transients.rs`, pure): a parent has at most one
  transient, a transient may have its own, and the windows form a chain
  whose top takes the input. `Workspace` owns one per workspace and applies
  it in one place each: `focus` (and every path that sets focus:
  `move_focus`, maximize, fullscreen, snap, restore, inject) hands focus to
  the chain's top, raising each link; `minimize` and `restore` act on the
  whole chain, whichever window is asked; `toggle_float` leaves a transient
  floating (so the global tiling toggle cannot tile it); `arrange` lifts any
  transient found below its parent (a property of the paint list, not only
  of the raises). `WorkspaceSet` moves a chain to another workspace whole
  and answers transient queries across workspaces.
- **The WM** (`lifecycle.rs::create_transient`): the parent is found by the
  `ViewRef`'s koid (holding it is the proof); a shell surface, a popup or a
  window on another workspace is `NOT_A_WINDOW`; a parent with a dialog, or a
  chain `MAX_TRANSIENT_DEPTH` (4) deep, is `BUSY`. The window is A8's
  spawned toplevel with the parent's URL and app id, not charged to the
  caller (who may own no window), placed by `floating::centered_on` at its
  preferred size (else up to 640x480), clamped to the work area.
  `close_tile_now` unlinks a closing window at once (so focus handed on does
  not bounce back to it during its fade), hands a closing dialog's focus to
  its parent, and asks a closing parent's dialog to close; `remove_tile`
  does the same for a parent that died without a close.
- **Modality at the pointer** (`handle_mouse_sample`): a press on a window
  with a dialog, body or chrome, is routed as if it landed on the desktop
  (as C6a's modifier-drag does), so the press, its drag and its release go to
  no client, and it focuses the dialog. Counted in
  `input/modal_presses_total`. Keys follow focus, which is the dialog's.
- **Identity**: `WatchWindows` and `windows/by_id/<id>/transient_for` report
  the link; `Mod+Tab` skips dialogs (focusing the window focuses the
  dialog).
- **The runtime**: `winit_fuchsia_runtime::set_next_transient_parent(Main |
  ViewRef)` makes the next `window::open` a dialog; the spawner calls
  `CreateTransient` instead of `CreateToplevel` and everything after the
  token is the existing path. The puppet gained `open_transient` and
  `close_transient`.

**Measured.** WM unit tests pass (16 new). T4 e2e: the three cases pass, five
runs each, and the whole e2e suite (15 cases) passes. In the first case the
dialog is centred on its window within 2 px, `WatchWindows` gives it the
window's app id and `transient_for`, a click on the window's exposed body
is counted blocked with the dialog still focused and **no press or release
reaching the window**, and a key reaches the dialog, not the window.

**Found.**

1. **Focus is set in eleven places in `Workspace`**, and each one is a way
   round modality. One private `redirect_focus` called at the end of each,
   plus the paint-list lift, rather than a check at each WM call site.
2. **A closing window must leave the relation at the start of its fade**,
   not at removal: it stays in the model while it fades, and a focus handed
   to its parent would be redirected straight back to it.
3. **Modality needs no new routing**: C6a's "route a press as the desktop"
   already gives a press, its drag and its release to nobody.

**Not yet.**

- **The parent-closes case** is unit-level here: the puppet's two windows are
  one component, and closing its main window ends the app. S3.4's picker is
  a second component, which makes it testable (and the `CANCELLED` reply
  with it).
- **A parent on another workspace is refused** (`NOT_A_WINDOW`) rather than
  given a dialog there; a background app asking for a dialog is not a case
  the picker has yet.
- **No golden**: no product app opens a dialog until S3.4, whose T3 golden
  is the dialog over its parent.
- Minimizing animates only the window asked; the rest of its chain is
  hidden without the minimize fade.

**Fixed after S3.3: an app that quits on its own could not be launched
again.** Found in QA: Files closed from its own header button, then the
launcher's launch did nothing ("Files is running; brought it forward", "has
no window yet"). `element_manager` destroys an element only when the
presenter closes its `ViewController`, and the WM closed it only on a close
it had armed (its own close button, or `DismissSelf`). cosmic-files' close
ends the process without either, so the WM removed the window but kept the
`ViewController` open; the element stayed in `files_app`, stopped, and the
app host, which counts an existing child as running, kept bringing forward
an app with no window. Any app that crashed had the same fate, and so did an
app whose presented window closed while a second window stayed open (the
second carried no `ViewController`).

`remove_tile`, the one place a window goes, now hands the `ViewController`
to another window of the same app (`sibling_window`, by A8's toplevel
root), or closes it with `ZX_OK` when this was the app's last window,
whether or not a close was armed. T4:
`an_app_that_exits_releases_its_element` presents a puppet with a
`ViewController` as `element_manager` does, has it exit
(`camellia.test.puppet` `exit`: `std::process::exit` with its window
open), and waits for the `ViewController` to close with `ZX_OK`. It passes
five runs of five, and times out against the old `remove_tile`.

### S3.4 (done 2026-11-06): the picker

**What landed** (§4.7, §4.12).

- **FIDL**: `camellia.files.FileChooser` (`Open`, `Save`), `Place`,
  `Picked`, `FileFilter`, `ChooserError`, `OpenKind`, as drafted in §4.8.
- **The runtime**: `bootstrap_windowless()` (no `ViewProvider`, no session
  window; winit's first `create_window` goes to the spawner);
  `serve::<P>(handler)` (a protocol in the runtime's outgoing directory,
  handled on the FIDL worker); `create_transient(parent, size)` and
  `TransientParent::Created(token)` (the app asks the window manager first,
  so a bad parent is an error for that request, not a panic in
  `create_window`); `main_view_ref()`. A dialog window (`is_dialog`) whose
  parent viewport closes gets a `CloseRequested`.
- **The fork** (four hooks, `fuchsia.rs`): `DialogSettings::places`, a
  sidebar of exactly the places, the path bar stopping at a place under its
  label, and `Tab::roots` checked in `Tab::change_location`, so every way
  of navigating stays inside the request's places.
- **`camellia_file_chooser`** (GPL): `service.rs` checks, claims the parent
  window (`BUSY`), binds the places at `/request/<n>/<id>`, gets the
  dialog's token, and answers; `picker.rs` is a libcosmic daemon with one
  cosmic-files `Dialog` per request, its tasks, subscription and view
  tagged with the request; windows open one at a time (the runtime's "next
  window" slot is one slot). Inspect `root/file_chooser`. A static child of
  the user layer with its own minimal offers; `FileChooser` goes to
  `#elements` and `#files_app`.
- **The window manager**: a window closed before its `ViewRef` resolves is
  removed at once instead of fading.
- **libcosmic** (blessed): the tiny-skia compositor answers a buffer
  shorter than the viewport with `SurfaceError::Outdated` (reconfigure and
  redraw) instead of panicking.

**Changed from the plan.** The picker's dialog settings go to its `/tmp`,
not a `data` storage: the user layer's storage is keyed by app id, which a
static child has not. The T3 golden of the dialog over its window moves to
S3.5, the first product app that opens one.

**Measured.** Picker unit tests pass. The seven T4 cases pass fifteen
iterations each, run in parallel (2026-11-06). Against the old compositor
the pick and maximize cases panicked the picker in their first iteration;
with the change one run logged "a 761600 px buffer under a 1280x800
viewport; reconfiguring" (the pre-maximize 1280x595) and went on.

**Found.**

1. **A transient is placed and focused before its client has drawn.** The
   window manager makes the tile at `CreateTransient`, so "visible and
   focused" in its Inspect precedes the picker's window by up to a few
   hundred ms; keys sent in that gap reach no listener. The tests wait on
   the picker's `shown_dialogs`.
2. **The window manager can close a window it cannot ask.** With the
   `ViewRef` unresolved there is no koid to find a close watcher by; the
   fade it started was undone when the view resolved, leaving a live,
   orphaned dialog. Now removed at once, and the client learns from its
   viewport.
3. **A buffer configured for one size under a viewport of another** reached
   the compositor's `expect` in the picker's windows (not in an ordinary
   app's second window), most often on a maximize right after opening.
   Treated as `Outdated`; where iced lets the two drift is not yet found.
4. **`Closed` is not an answer.** cosmic-files closes its window and sends
   its result in one batch, so the close can arrive first; the picker
   answers only on the dialog's result or a `CloseRequested`.
5. **`Option::then_some` is eager**: a `Claim` built for the `BUSY` path was
   dropped at once and released the first request's claim.
6. **cosmic-files focuses the name field when the listing arrives**, which
   can precede the window; the picker focuses it again when the window
   opens.

**Not yet.**

- No app asks yet: the runtime's `chooser.rs` and libcosmic's back end are
  S3.5, cosmic-files' dialog client S3.6.
- The picker logs an ERROR once creating its thumbnail cache's `x-large`
  folder in `/tmp` (upstream calls it expected on a first run); harmless,
  not investigated.
- Keys typed into a dialog before its window is up are lost (as for any new
  window).


### S3.5 (done 2026-11-06): the app side, and acceptance

**What landed.**

- **libcosmic** (the fork, MPL): `cosmic::dialog::file_chooser` compiles
  on Fuchsia with a transport-free back end (`dialog/file_chooser/fuchsia.rs`:
  portal-shaped `FileFilter` and `Choice`, a `Request`, `set_chooser`).
  Every builder method of the portal back end is there, so Linux code builds
  unchanged.
- **The runtime's client** (`winit_fuchsia_runtime/src/chooser.rs`): the
  parent is the window that last reported focus, else the main window (the
  worker's loop answers `DialogParent` from its window table); the places
  are `/documents` (rw) and the `/media/*` folders that are present (ro); a
  fresh `FileChooser` connection per request; picks become
  `file:///documents/...` URLs. Apps get the protocol from
  `user_files.shard.cml`.
- **The app's folder carries the app's name**, from the window manager
  (`CreateTransient` answers `app_name`, the app's launch name), not from an
  app library (§4.13).
- **Sizes are logical everywhere (G1).** The WM scales `CreateToplevel` and
  `CreateTransient` sizes as it always scaled `RegisterPreferredGeometry`;
  the picker's dialog is 720x480 with its details pane closed, one size for
  the WM and the dialog's window, re-centred if the client registers
  another (§4.13).
- **Acceptance:** libcosmic's `examples/open-dialog`, its source unmodified,
  built by `//src/camellia/cosmic_open_dialog` as a module of a Camellia
  `main` (`#[path]`; edition 2024, the tree allows no older one outside
  `//third_party`), opens the system's dialog over its own folders, is
  answered `file:///documents/hello.txt`, reads it with `tokio::fs` and
  shows "hello". Saving is accepted through the puppet (the example only
  opens).
- **The test puppet** asks through libcosmic's API, writes what it saves and
  reads back what it picked (`root/chooser/contents`); its own folder is
  `tmp` storage at `/documents`.

**Changed from the plan.**

- tokio gains `fs` on Fuchsia (a Fuchsia-only `[gn.package]` cfg), and
  `apply` a public group: the unmodified example needs both. Any COSMIC app
  that opens what its dialog returns needs the first.
- The picker learns the asking app's name (one string, from the WM): §3's
  "no app identity" is narrowed to "no app library and nothing else".
- The dialog is 720x480 logical, not cosmic-files' 1024x640, details closed.
- The libcosmic back end has no unit tests of its own: the fork is not
  test-built. Its mapping is exercised by the e2e cases and the goldens; the
  runtime's half is unit-tested.

**Measured.** The fourteen chooser and dialog e2e cases (the S3.4 ones with
read-back, replace, stopping the picker, and `a_dialog_is_sized_in_the_apps_units`
at scale 2) passed 8 of 8 package runs after the exit fix (finding 4). The
two goldens passed 3 of 3 runs after their final capture. `run_all` GREEN
(build, unit 43/43, golden 55); the scale matrix GREEN (42 scenarios at
1.35 and 2.0, unchanged by the scaling of spawned windows).

**Found.**

1. **Spawned windows and dialogs ignored the UI scale.** `preferred_*`
   annotations were taken as device pixels while `RegisterPreferredGeometry`
   was scaled: at 1.35 every window an app opened beyond its first, and every
   dialog, was 26% small. Invisible to the goldens, which pin scale 1.0.
2. **A late preferred size grew a dialog from its corner.** The dialog's
   window registered cosmic-files' 1024x640 after the WM had centred an
   840x540 one; it was applied as a floating size, off-centre. Now one size
   end to end, and a dialog is re-centred on any registered size (one
   `apply_preferred_size` for both arrival orders, which had been two copies).
3. **A dialog could draw unfocused for good.** The picker runs only the
   focused dialog's subscription, and the window's `Focused` event can
   arrive before that subscription starts; the dialog's own core never
   heard it. The picker now forwards focus and unfocus to the dialog
   (`Dialog::set_focused`). Seen as a golden that flipped between grey and
   accent headers.
4. **Closing a dialog could end the picker** (latent since S3.4). Each
   cosmic-files dialog has a libcosmic `Core` of its own whose main window
   is the dialog's window, and a default `Core` exits the application when
   its main window closes. When the window's `Closed` reached the dialog
   before the picker had taken its result (S3.4's finding 4), the dialog
   ran `iced::exit`: the picker ended, and the answer was `FAILED` (seen as
   `the_chooser_saves_into_the_apps_folder` failing about one package run in
   six). libcosmic gains `Core::set_exit_on_main_window_closed`, and the
   fork turns it off for a dialog on Fuchsia.
5. **The example draws text under the window ring.** It has no padding, and
   since C11 the ring is inward over content. An app trait, not the
   chooser's; recorded as DEBT11 (`tech_debt.md`).

**After review** (2026-11-06): `main_view_ref()` removed from the runtime
(its only user, S3.4's puppet client, is gone); the place ids are FIDL
constants (`camellia.files.PLACE_DOCUMENTS`, ...) that the runtime and the
picker both use, instead of a string written on each side; the
stop-the-picker case matches the runtime's own message, not libcosmic's
error text; the e2e file's size is DEBT12.

**Not yet.**

- cosmic-files' own dialog as a client (cosmic-edit): S3.6.
- No minimum window size in the WM (a dialog resized very small); not
  needed for legibility, noted for the WM.
- Keys typed before a window is up, as in S3.4. (The picker's
  thumbnail-cache ERROR at every start is gone: it now makes the cache's
  size folders itself; upstream logs that ERROR before a make that then
  succeeds.)

### S3.6 (done 2026-11-06): cosmic-files' dialog as a client, and cosmic-edit

Plan and decisions: §4.14 (from `s3_6_cosmic_edit_spike.md`).

**Step 1 (2026-11-06): cosmic-text with `syntect` + `vi`.** cosmic-text is
a fork (`forks/cosmic-text-0.19.0`, two manifest lines): syntect on
`default-fancy`. Vendoring added syntect 5.3, fancy-regex 0.16, plist,
quick-xml 0.38, yaml-rust, time, modit and `cosmic_undo_2` (no licence file:
MIT from `apply-vendor-licenses.sh`; its build script only sets unused
cfgs, so an empty `[gn.package]` section acknowledges it). No Oniguruma
anywhere in the build. **Sizes** (stripped, before -> after): camellia_wm
4,763,776 -> 4,771,968 (+8 KB); camellia_settings_app 9,797,280 ->
9,805,472 (+8 KB); camellia_clock_applet unchanged; cosmic_open_dialog
+4 KB; camellia_files -12 KB, camellia_file_chooser -8 KB (relinked with the
step 3 changes). The linker drops the syntax and vi code in everything that
does not call it: nothing to pay for it outside the editor.

**Step 3 (2026-11-06): the client dialog.** `dialog/client.rs` in the fork
and the second GN build, `cosmic_files_client`, as §4.14. Found on the
way: the fork's own unit tests (S3.4's `fuchsia.rs`) had never been built;
both builds now have test packages, and 8 cases pass on FEMU
(`cosmic_files_tests` 2, `cosmic_files_client_tests` 2 + 6). The GN
template gives the client's test binary its own name: `with_unit_tests`
names both `cosmic_files_lib_test`, a duplicate output.

**Step 2: the crates.** `grep` (project search), `two-face`
(`syntect-default-fancy`) and `syntect` are consumer entries.
cosmic-syntax-theme is a fork (`forks/cosmic-syntax-theme`, MPL) with no
build script: its two rendered themes are checked in under
`compat/cosmic-syntax-theme/` and `OUT_DIR` points there, so handlebars is
not vendored. Found while vendoring: three grep crates take `bstr`'s
default features, so the tree's review of `bstr` now covers `unicode`
(segmentation tables; its `unsafe` is `to_str_unchecked` on DFA-matched
UTF-8); `notify` was declared for the host only (cosmic-files reaches it
through `notify-debouncer-full`) and is now declared for Fuchsia too;
two-face reads `CARGO_PKG_VERSION`, which GN sets only when told.

**Step 4: the cosmic-edit fork.** A submodule at epoch-1.11.0 (`4ac1cc8`),
the fork, `cosmic-edit-fuchsia.patch` (236 lines) and `camellia_edit`
(13.8 MB stripped), in the app library as Text Editor
(`org.camelliadesktop.Edit`). The plan's `#[path]` wrapper (as
`cosmic_open_dialog`) does not work here: cosmic-edit's modules name
`crate::`, so its `main.rs` must be the crate root. The fork's `main` on
Fuchsia is `#[::fuchsia::main]` (the fork's own `mod fuchsia`, the `open`
shim, shadows the crate) and calls upstream's body, now `run`. Git is
`git_fuchsia.rs` (upstream's types, no repository) through one
`#[cfg_attr(path)]`; pkexec, New window (menu entry and Ctrl+N),
`fork::daemon` and `env_logger` are gated off. The manifest gives it
`/data` for cosmic-config (`XDG_*`) and its own folder as `HOME`.

**Step 5: acceptance.** By hand on FEMU first: Ctrl+O in cosmic-edit opens
the system picker as a dialog of its window, over its folder, Music,
Pictures and Videos; `notes.txt` staged in Music opens with its text;
typed text saved with Ctrl+S (the save dialog offers only the editor's
folder) is `AppData/org.camelliadesktop.Edit/new.txt`, read back by
accounts-ctl. Then as T3 scenarios: `edit_open_dialog`, `edit_open_music`,
`edit_save` (the last with the harness's new `accounts` `cat` check). The
dialog's clicks and crops are anchored on the dialog (`mark` with
`focused = 1`: it carries the editor's app id), not the editor: the
editor's size is the account's last, and the dialog is centred on it.
Found in the harness: its unit test of scenario step kinds had not passed
since H7 (the list lacked `crash`, `accounts`, `settings`, ...) because no
runner runs `test_golden.py`; the list is complete again.

**Not yet.**

- No clipboard: cut, copy and paste do nothing (B36).
- Off on Fuchsia: git, save as root, New window, links (`open`).
- The harness launches the editor by URL, so its folder shows a name made
  from the package URL (`camellia_edit`); from the launcher it is "Text
  Editor" (§4.13).
- Syntax highlighting with fancy-regex: two-face ships a syntax set built
  for it, but a syntax whose patterns fancy-regex rejects would show
  unhighlighted; not seen in the cases run, not measured across languages.

