# S0 — Design: folders, app folders, Open With

Status: **draft for review** (2026-10-31); **revised 2026-11-02 and
2026-11-05** by S3 (`s3_file_chooser.md`): the file dialog (§4.3) is drawn
by a system picker but shows only what the app can already reach, so it
grants nothing; the Files app moves to the user layer (§5).
Epic S, ROADMAP_WM.md. Inputs: U0 (`u0_encrypted_volumes_spike.md` §5
user-root contract, §7.4 storage and offers across a dynamic boundary), P1a
(app identity and launch contract), SHELL_ARCHITECTURE.md §3i.

**The rule, as a user hears it:** *every app has its own folder; it can
look at your Music, Pictures and Videos; anything else it sees, you gave
it with Open With. Its file dialog shows exactly its folder and the media
folders. The Files app is the only thing that moves files between
folders.*

## 1. Goals and non-goals

Goals:
- Fix the user's folder layout and who can read or write each folder.
- Access is decided by **where a file is**, enforced by component routing,
  with no runtime permission checks and no per-file grants on the common path.
- **Open With** gives one app one file, to view or edit, and brings a
  running app forward.
- Apps save an Open With file the same way they save in their own folders,
  including the crash-safe temporary file + rename.
- Unmodified libcosmic apps keep working: their file dialog is the system
  file chooser (S3), and `Open` activation delivers `file://` URLs.

Non-goals:
- Per-app media permissions. The initial release has **bundled apps only**,
  so all of them read the media folders. Declared permissions are P7.
- A shared Downloads folder. There is none: an app saves what it downloads
  into its own folder.
- Trash, recents, share sheet (S6), cloud sync (S7), drag-and-drop.
- Accounts and volumes (U). S runs on `/data/users/default/` until U2.

## 2. Decisions (2026-10-31)

| Question | Decision |
|---|---|
| Standard folders | **Music, Pictures, Videos.** No Documents, Desktop or Downloads |
| Shared folders | **read-only to every app**; written only by the Files app |
| Per-app folders | **two per app**: a hidden one (settings, caches) and a visible one |
| Visible app folders | shown in Files under **Application Data**, one folder per app |
| Where an app saves | only its own two folders |
| User documents | live in the app that made them (a letter lives in the editor's folder) |
| Open With | view **and edit**, saved back to the original |
| Open With, running app | its window is brought forward and given the file |
| Save safety | **the app's job**, as in its own folders; Open With only makes the safe pattern (temporary file + rename) possible (§4.5) |
| Uninstall | asks whether to keep the app's visible folder |
| Third-party apps | none in the initial release |
| File dialog (2026-11-05) | the **system file chooser** (S3): cosmic-files' dialog in its own component, showing only the app's own folder (rw) and the media folders (ro), which the app hands it with the request. No grants, no "Save As anywhere" |

## 3. Facts this design rests on

| Fact | Source | Consequence |
|---|---|---|
| A `storage` capability gives every component its own directory, keyed by moniker | CF; U0 §7.4 | Per-app folders, isolated by CF, **with no code of ours** |
| Storage can be backed by a directory on the user volume, across a dynamic boundary | U0 §7.4 | Both per-app folders live on the user's encrypted volume |
| A directory offer with `subdir` and `r*` refuses writes; `..` is refused by the server | U0 §7.4 | Read-only media folders are safe by construction |
| Directory rights cannot express "add files but not delete" | `fuchsia.io.Operations` (`MODIFY_DIRECTORY` covers create, rename and unlink) | No shared writable folder; each app writes only its own |
| The parent of `#elements` can open an element's exposed directory | `Realm.OpenExposedDir`; element_manager does this for `ViewProvider` | Open With can call a protocol the app serves, with no per-instance plumbing |
| libcosmic opens files via `dbus_activation::Details::Open { url }` | libcosmic `src/dbus_activation.rs` | The runtime can deliver Open With as libcosmic's own message |
| …but that module is behind the `single-instance` feature, which pulls in zbus | libcosmic `src/lib.rs:131` | The fork needs the message types without zbus (B35) |
| `fdio::Namespace::installed()?.bind(path, dir)` | `src/lib/fdio/rust/src/lib.rs:717` | The runtime mounts an Open With document at a private path |
| `Directory.Rename` within one volume is atomic | `fuchsia.io` | An app that writes a temporary file and renames it over the original saves crash-safely, with no help from us |

## 4. How it works

### 4.1 Layout on the user volume

Under the user root (U0 §5):

```
apps/                         hidden per-app storage   (the app's /data)
  <app id>/
files/                        what the Files app shows
  Music/  Pictures/  Videos/   shared, read-only to apps
  AppData/                    shown as "Application Data"
    <app id>/                 the app's visible folder (its /documents)
  <any>/                      folders the user makes with Files
state/                        shell state; state/staging/ for Open With temporary files
```

- On-disk names are fixed and English. Files shows display names
  ("Application Data", the app's name from `apps.ron`/P1 metadata, and later
  translations, Epic N).
- **An app's folders are named by its app id** (S3.2a, s3_file_chooser.md
  §4.10). CF would name them `elements:<app id>:0/data` (the moniker, a
  meaningless `:0` and a compatibility `data` level, in a layout CF calls
  temporary); the files service serves the storage's backing directories
  and maps that name onto `<app id>`. Folders made before S3.2a are moved
  once at its start.
- CF's storage *key* is still the moniker, `elements:<app id>`. It is stable
  only because P1a makes the element name the app id, and only while the
  collection is called `elements`. **Rule: the `#elements` collection is
  never renamed** (U4 keeps the name in the user layer).
- The files service creates Music, Pictures and Videos on first start, and
  does not recreate one the user deleted (`state/files.ron`).
- The user can make their own folders anywhere under `files/` with Files.
  No app sees them; a file in one reaches an app by Open With (§4.4) or by
  being moved into the app's folder.
- `AppData` and the app folders in it cannot be renamed, moved or deleted,
  and nothing can be added to `AppData` itself (every app's visible folder
  lives in it; S3.2b, enforced by the Files app, s3_file_chooser.md §4.11).
  Music, Pictures and Videos can; a user folder later named `Music`
  is the shared Music again, because the route is by name.

### 4.2 What an app sees

```
/data                 its hidden folder     read/write   (storage "data")
/documents            its visible folder    read/write   (storage "documents")
/media/Music          shared                read-only    (directory, subdir, r*)
/media/Pictures       shared                read-only
/media/Videos         shared                read-only
/open/<n>/<name>      a file given with Open With (§4.4), while open
```

All of it is routed **statically** to `#elements` in the session manifest:

- two `storage` capabilities, declared `from` the files service's
  `user_root` with `subdir: "apps"` and `subdir: "files/AppData"`;
- three `directory` offers of `user_root` with `subdir: "files/Music"` etc.
  and `r*` rights.

Because a storage capability gives every component its own directory, the
same static offer gives each app a different, private folder. No app can
name another app's folder.

The Files app (S3.2, user layer) is the only component with `files/`
read/write. It shows Music, Pictures, Videos, Application Data and the
user's own folders, and creates, moves or copies between them. To let an
app use a file, the user moves it into that app's folder, or uses Open
With.

### 4.3 The file dialog (S3 = B35)

*Revised 2026-11-02, then 2026-11-05.* This section first planned an
**in-app** dialog listing `/documents` and `/media/*`. That kept the right
access model but cannot be built well: cosmic-edit runs cosmic-files' own
(GPL) dialog in-process, and libcosmic apps cannot link it.

The dialog is the **system file chooser** (`s3_file_chooser.md`):

- A picker component in the user layer (`camellia_file_chooser`,
  cosmic-files' dialog mode, GPL-3.0) draws it, modal to the asking window.
- It shows **exactly what the app can reach**: the app's runtime hands it
  the app's own `/documents` (read/write) and `/media/*` (read-only) with
  the request. The picker has no access of its own.
- The result is a path the app could already open
  (`file:///documents/letter.txt`): nothing is granted. Save offers only the
  app's own folder.
- libcosmic's `file_chooser` and cosmic-files' `dialog` both reach it, so
  apps need no changes.

### 4.4 Open With

Built in S2 (`s2_open_with.md`).

```
Files app ──OpenWith(path, app id, writable)──▶ camellia_files_service
                                                  │ makes a document (§4.5)
                                                  ▼
                                    app host (P1a) ──▶ start the app if not running
                                                  │  Realm.OpenExposedDir(elements:<id>)
                                                  ▼
                              app: camellia.files.DocumentHandler.Open(documents)
                                   runtime binds /open/<n>,
                                   sends libcosmic Details::Open { url }
                     app host ──AppActivator.ActivateApp(id)──▶ WM: switch workspace, focus
```

1. The user picks Open With in Files (associations from P1 MIME types, S4).
2. Files calls the privileged `OpenWith` on the files service with the path
   relative to `files/`, the app id, and whether it may edit.
3. The files service makes one **document** (§4.5) and asks the app host to
   deliver it to that app.
4. The app host (P1a §9) starts the app if it is not running, opens its
   exposed directory and calls `DocumentHandler.Open`, then asks the WM to
   bring the app forward (`AppActivator`), switching workspace if needed.
5. The app's runtime (`winit_fuchsia_runtime`) serves `DocumentHandler`
   for every app, mounts the document at `/open/<n>/`, and hands libcosmic
   a `Details::Open { url: file:///open/<n>/<name> }`. The app does not
   activate itself: the WM would refuse it across workspaces.

An app that serves no `DocumentHandler` is not offered in Open With.

### 4.5 A document, and saving

A document is a directory served by the files service with **one entry**:
the file, under its real name. It is the only kind of grant in the design,
and only the files service makes them, only when Files asks.

**Saving is the app's job, everywhere.** In its own folders an app writes
straight to Fxfs and nothing of ours is involved; a document behaves the
same way. The files service does not try to make saves safe; it only
makes sure the safe way to save **works** through a document.

- **Open the file, read or write**: forwarded to the real file. Reads and
  writes go straight to Fxfs, with no copy and no extra hop. What the app
  writes lands at once, exactly as it would in its own folder.
- **The safe pattern: write a temporary file, then rename it over the
  original.** A document holds only one name, so without help the app could
  not create its temporary file. So:
  - creating any other name in the document directory creates the file in
    `state/staging/<document>/` (never in the user's folders), and the
    app's connection to it goes straight to Fxfs;
  - renaming that name onto the document's name moves it over the original
    in one atomic `Rename` (same volume);
  - the app may delete its own temporary names; leftovers are swept at the
    next start.
- **Refused**: renaming or deleting the document itself, `..`, and any
  path below the entry. An app that saves by first renaming the original to
  a backup (`name~`) must fall back to one of the two ways above (S2 checks
  cosmic-edit, §11).
- Lifetime: until the app closes it, exits, or the user logs out (every
  document derives from the user root, U0 §5).

**Why saving is the app's job:**

- **Autosave works as the app intends.** Every write lands when the app
  makes it, so an app that keeps a file open and autosaves loses nothing
  it has written.
- **No copies, no extra hop.** Frequent saves of a large file cost the
  same as in the app's own folder.
- **A small service.** It handles opens, creates and renames in a
  document, never file contents.
- **One rule everywhere.** An app saves the same way in its own folders and
  through Open With, as on Linux, macOS and Windows.

An app that writes in place can damage a file if it crashes mid-save, as on
any OS. The fix for that belongs in the app, or in a versions feature (S6).

### 4.6 Uninstall (P3)

Removing an app deletes its hidden folder and **asks** about its visible
one: *"Keep PDF Viewer's files?"* Keep moves them to a folder in Application
Data named after the app, still shown in Files, and no longer used by any
app. Delete removes them.

## 5. Components

- **`camellia_files_service`** (S1, static session child; moves to the user
  layer with U4). Holds the user root (`/data/users/default` until U2, then
  from `camellia_accounts`) and exposes it as `user_root` for the session's
  storage and directory declarations. Creates the standard folders, makes
  documents, holds Open With temporary files in `state/staging/` and sweeps them. Serves `OpenWith`
  (privileged). No UI.
- **App host** (`camellia_app_host`, P1a §9): beside `element_manager`,
  the one launch path by app id. Holds the session's `Realm` to know
  whether an app is running and to open its exposed directory; S2 adds
  "start if needed, then call `DocumentHandler.Open`".
- **Files app** (S3.2): `files/` read/write plus `OpenWith`. It is
  cosmic-files itself (GPL-3.0), and lives in the **user layer**, not
  `#privileged`: `files/` cannot be routed out of the user layer (S3 §4.2).
- **File chooser** (S3, `camellia_file_chooser`, user layer): no access to
  `files/`; it serves `FileChooser` to apps over the folders each request
  brings.
- **`winit_fuchsia_runtime`**: serves `DocumentHandler` from every app's
  outgoing directory (beside `ViewProvider`), mounts documents, and emits
  libcosmic's `Open`.

## 6. `camellia.files` (FIDL draft)

As built: `fidl/camellia.files/files.fidl` (S2 adds `INVALID_PATH`).

Off-axis by the protocol budget: it is file access, not compositing. It
has one unprivileged protocol, served by apps, and one privileged protocol.

```fidl
library camellia.files;

using fuchsia.io;

/// A directory containing exactly one entry, `name`: the file.
type Document = resource table {
    1: name string:255;
    2: directory client_end:fuchsia.io.Directory;
    3: writable bool;
};

/// Served by every app that opens files (the runtime does it) and exposed
/// to the app host. Called when the user opens files with this app.
@discoverable
open protocol DocumentHandler {
    flexible Open(resource struct { documents vector<Document>:64; }) -> ();
};

type OpenWithError = flexible enum : uint32 {
    NOT_FOUND = 1;   // no such file under files/
    NO_HANDLER = 2;  // the app does not open files
    LAUNCH_FAILED = 3;
};

/// Privileged: the Files app and the shell only.
@discoverable
open protocol OpenWith {
    /// `paths` are relative to files/.
    flexible Open(struct {
        paths vector<string:4095>:64;
        app_id string:255;
        writable bool;
    }) -> () error OpenWithError;
};
```

The files service ↔ app host call is P1a's protocol (`camellia.apps`),
taking an app id and `vector<Document>`.

## 7. Order and dependencies

```
S1  files service, folders, storage + media routes (hermetic test)   needs: P1a step 1
S2  Open With: documents, temp+rename saves, DocumentHandler         needs: S1, P1a app host
S3  = B35: system file chooser, Files in the user layer (S3.2)       needs: S2
S4  associations from P1 MIME types; Open With menu                   needs: S2, P1
S5  (pulled forward as S3.2: Files app with Application Data)
S6  trash, recents, share sheet
S7  cloud sync (deferred)
P7  per-app media permissions (replaces "every bundled app reads media")
```

**P1a step 1 comes first:** with random element names, the visible folder
would be a new one at every launch (U0 §7.5), so S1 cannot land before
stable names.

## 8. Performance

Not on a hot path. App folders and media are plain Fxfs directories, with no
service in the I/O path. Open With costs one launch or activation plus a few
messages; after that, reads and writes go straight to Fxfs. Only opens,
creates and renames inside a document pass through the files service.

## 9. Security and threat model

- **Isolation is routing.** Each app's folders are separated by the
  component framework's storage, and media is `r*`. There are no runtime
  checks to get wrong.
- **No shared writable folder**, so one app cannot delete another's files.
- **Every grant starts with the user** (Open With in Files) and names one
  app and one file. Apps cannot request files: the file chooser shows only
  what the app can already reach and grants nothing (S3 §8).
- **Known accepted exposure (initial release):** every bundled app reads all
  of Music, Pictures and Videos, including photo metadata such as location.
  Acceptable while only bundled apps exist; P7 makes it a declared
  permission before third-party apps ship.
- **Logout** ends every document and folder with the volume (U8 audits).
- Paths are logged only relative to `files/`, and only at debug.

## 10. Testing

- S1 hermetic test (`cf_probe`-style): app A cannot see app B's folders;
  `/media/*` refuses writes; both folders persist across relaunch and logout.
- S2 hermetic test: a document refuses `..`, deleting or renaming the
  document, and paths below it; an in-place write lands at once; a temporary
  file + rename replaces the original atomically and leaves nothing in the
  user's folders; a save killed before the rename leaves the original intact
  and the temporary file is swept.
- S2/S4 T4 e2e: Open With on a running app (window comes forward, file
  opens) and a not-running app; edit and save back.
- B35: an unmodified libcosmic sample opens and saves through the system
  file chooser (S3 §9).

## 11. Open questions

1. **How bundled apps save** (S2's first test): cosmic-edit and the other
   bundled editors must save either in place or by temporary file + rename.
   One that renames the original to a backup first needs a fork patch.
2. **libcosmic `Open` without zbus** (B35): resolved by S2
   (`dbus_activation_fuchsia.rs`).
3. **Saving into the user's own folders**: decided by S3 (2026-11-05): an
   app saves only into its own folder; the user moves the file with Files.
   A later "Browse other folders..." with grants stays possible (S3 §10).
