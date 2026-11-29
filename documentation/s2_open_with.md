# S2 — Open With

Status: **done** (2026-10-31). Epic S, ROADMAP_WM.md. Design:
`s0_files_design.md` §4.4-4.5 (the flow, documents, saving) and §6 (FIDL
draft). Depends on S1 (the user root), P1a step 2 (the app host, §9) and
the libcosmic half of B35 (ROADMAP_LIBCOSMIC.md), which lands here.

## 1. Goals and non-goals

Goals:
- `camellia.files`: `Document`, `DocumentHandler` (apps), `OpenWith`
  (privileged).
- The files service makes **documents**: a directory with one entry, the
  file. Opens of the file go straight to Fxfs; any other name is a staging
  file in `state/staging/`; renaming it onto the file's name replaces the
  file atomically.
- The app host delivers documents: start or bring forward the app, then
  `DocumentHandler.Open`.
- `winit_fuchsia_runtime` serves `DocumentHandler` for every libcosmic app,
  mounts each document at `/open/<n>/`, and hands libcosmic
  `Details::Open { url }`; the fork gets those types without zbus.
- Hello opens, shows and saves a text file (the sample that proves it).
- `files-ctl`, a developer tool: `open-with`, plus `put`/`cat` on the user
  root so a test can stage and check a file before the Files app exists.

Non-goals: the Files app and its Open With menu (S4/S5), associations,
the in-app file dialog (the rest of B35), several documents in one app
window (Hello shows the last one).

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| The Rust `vfs` crate serves fuchsia.io for a type implementing `Directory` + `MutableDirectory` (open, read_dirents, unlink, rename) and enforces rights at the connection | `//src/storage/lib/vfs/rust/src/directory/entry_container.rs` | The document is one small type, not a hand-written fuchsia.io server |
| A vfs `open` receives the client's `ObjectRequest`; forwarding it to a real directory's `Open` connects the client to Fxfs directly | vfs `ObjectRequest`, fuchsia.io `Directory.Open` | File reads and writes do not pass through the files service |
| fuchsia.io `Rename(src, dst_parent_token, dst)` is atomic within a volume | fuchsia.io | `state/staging/` and `files/` are one volume (the service's storage, the user volume after U2), so a commit is one Fxfs rename |
| `fdio::Namespace::installed()?.bind(path, dir)` | `src/lib/fdio/rust/src/lib.rs` | The runtime mounts a document; libcosmic and the app read it with `std::fs` |
| libcosmic's app API is `Application::dbus_activation(msg)` with `Details::Open { url }`, behind `single-instance` (zbus) | `forks/libcosmic/src/app/mod.rs:503`, `src/dbus_activation.rs:101` | The fork must expose the types and the call without zbus (B35) |
| The fork's Fuchsia theme feed: the runtime installs a source at bootstrap; a `cfg(target_os = "fuchsia")` subscription in `cosmic.rs` reads it | `forks/libcosmic/src/theme/fuchsia.rs`, `src/app/cosmic.rs:696` | The activation feed copies it |
| An element's exposed directory lists the protocols its manifest exposes | CF | The host can tell "serves no `DocumentHandler`" before calling |

## 3. Design

### 3.1 FIDL

`camellia.files` as S0 §6, plus `INVALID_PATH`:

```fidl
type Document = resource table {
    1: name string:255;
    2: directory client_end:fuchsia.io.Directory;
    3: writable bool;
};
@discoverable open protocol DocumentHandler {
    flexible Open(resource struct { documents vector<Document>:64; }) -> ();
};
type OpenWithError = flexible enum : uint32 {
    NOT_FOUND = 1; NO_HANDLER = 2; LAUNCH_FAILED = 3; INVALID_PATH = 4;
};
@discoverable open protocol OpenWith {
    flexible Open(struct {
        paths vector<string:4095>:64; app_id string:255; writable bool;
    }) -> () error OpenWithError;
};
```

`camellia.apps.Launcher` gains:

```fidl
type OpenError = flexible enum { UNKNOWN_APP = 1; FAILED = 2; NO_HANDLER = 3; };
flexible Open(resource struct {
    app_id string:255;
    documents vector<camellia.files.Document>:64;
}) -> () error OpenError;
```

### 3.2 The document (files service)

`OpenWith.Open(paths, app_id, writable)`:
1. Each path is relative to `files/`: no empty, `.` or `..` component, no
   leading `/` (`INVALID_PATH`); it must name a file (`NOT_FOUND`).
2. For each, a `Document`: a new staging directory
   `state/staging/<k>/` (`k` a per-start counter), and a vfs connection to
   a `DocumentDir { name, parent, staging }`, `PERM_READABLE` plus
   `PERM_WRITABLE` only if `writable`.
3. `Launcher.Open(app_id, documents)`; its error maps to `NO_HANDLER` or
   `LAUNCH_FAILED`.

`DocumentDir`:
- `open(name)`: forwarded to `parent` (the file's real directory). Opening
  it as a directory, or creating it, is refused.
- `open(other)` with a single-component path: forwarded to `staging`
  (create, write, reopen: straight to Fxfs). Paths with more than one
  component are refused.
- `read_dirents`: `.`, the name, and what is in `staging`.
- `unlink(other)`: in `staging`; `unlink(name)` is refused.
- `rename(src, dst)` within the document: `dst == name` and `src` in
  staging commits (`staging.Rename(src, parent token, name)`); a rename
  between two staging names is done in staging; renaming `name` away is
  refused.
- `sync`, `update_attributes`: forwarded to `parent` / refused.
- Rights are the vfs connection's: a read-only document refuses creates,
  renames, unlinks and write opens before `DocumentDir` sees them.

`state/staging/` is emptied at start (S0: leftovers are swept). A document
lives while the app holds its connection.

### 3.3 Delivery (app host)

`Launcher.Open(app_id, documents)`: the Launch path (start, or bring
forward; Dt coalescing applies), then `Realm.OpenExposedDir(elements:<id>)`.
If `camellia.files.DocumentHandler` is not in it: `NO_HANDLER`. Otherwise
`DocumentHandler.Open(documents)`, then `AppActivator.ActivateApp(id)` (an
app that was joined or freshly started has no window, or has it on the
active workspace; the call is then a no-op). If the call fails with the
channel closed (the app was quitting), `Open` reports `FAILED` and the user
tries again: the documents went with the failed call, and a retry loop is
not worth that complexity.

### 3.4 The app side

- **Manifest**: `camellia_files_service/meta/document_handler.shard.cml`
  declares and exposes `camellia.files.DocumentHandler` from self. The
  runtime serves it in every libcosmic app, but only an app that **handles**
  `Details::Open` includes the shard (Hello today; Gallery and Windows do
  not), so `NO_HANDLER` is a manifest fact: an app is never offered files it
  would silently ignore, and the host never calls one that does not serve
  the protocol.
- **Runtime** (`winit_fuchsia_runtime::documents`): serves
  `DocumentHandler` from the outgoing directory beside `ViewProvider`. For
  each document: bind its directory at `/open/<n>` (`n` counts up), and
  push `file:///open/<n>/<name>` to the activation feed. `Open` replies
  once every document is mounted and queued.
- **Fork (B35's activation half)**: `dbus_activation`'s `Message` and
  `Details` move to a module compiled on Fuchsia without zbus
  (`single-instance` keeps re-exporting them); `Application::dbus_activation`
  and `Action::DbusActivation` exist on Fuchsia; `activation::fuchsia`
  holds a source the runtime installs, and `cosmic.rs` subscribes to it on
  Fuchsia only. Apps see exactly the Linux message.
- **Hello**: on `Details::Open`, reads the file into a text editor; Save
  (the button or Ctrl+S) writes `<name>.camellia-save` next to it and
  renames it over the file (the safe pattern through a document); the title
  shows the name. With no file open it is the counter, pixel for pixel.
  Ctrl+S is one of the **editor's key bindings**: iced's text editor inserts
  any character it has no binding for, Ctrl held or not, so a shortcut the
  app listens for never arrives while the editor has focus.

### 3.5 Routing

- files service: exposes `OpenWith`; uses `camellia.apps.Launcher` (from
  `#camellia_app_host`).
- `OpenWith` to `#camellia_files_ctl` (new static session child, like the
  other `*_ctl` tools; S5 adds the Files app in `#privileged`).
- `#elements` is never offered `OpenWith` or `user_root`.

## 4. Tests

- Unit (files service): path validation.
- Hermetic (`camellia_files_service_tests`, extended): the test calls the
  real service's `OpenWith`; the test root offers it a fake `Launcher`
  that, given documents, runs the checks below against them (the app id
  names the case) and writes a report:
  - reads the file; writes in place and the user's file changes;
  - creates `x.tmp`, writes, renames onto the name: the user's file has the
    new contents and `x.tmp` is gone from staging;
  - sees only the name (and its own temporary) in a listing;
  - cannot rename or unlink the name, create a directory, or open `..`;
  - a read-only document refuses a write open and a create;
  - `INVALID_PATH` for `../x`, `NOT_FOUND` for a missing file.
- Hermetic (`camellia_app_host_tests`, extended): `Open` starts a handler
  app and hands it two documents in one call, then a third while it runs
  (and brings it forward); an app without the handler is `NO_HANDLER`; an
  unknown id `UNKNOWN_APP`.
- On device (golden `open_with`, a new `files` harness step running
  `files-ctl`): put `Notes/hello.txt`, Open With Hello: Hello starts
  focused; click into the editor, type, Ctrl+S: the user's file reads the
  edit and `Notes` holds only `hello.txt`. Then from workspace 2, Open With
  again: the WM is back on workspace 1 with Hello focused, one window.

## 5. Performance

Reads and writes of the file are Fxfs connections; the files service sees
only opens, listings, unlinks and renames inside a document.

## 6. Security

- A document reaches exactly one file; nothing else in `files/` is
  reachable through it (single-component paths, no `..`, the name cannot
  be renamed away).
- Temporary files live in `state/staging/`, never in the user's folders.
- `OpenWith` is privileged by routing (the ctl tool now, the Files app in
  S5); `files-ctl put`/`cat` exist because the tool is a developer tool, as
  `settings-ctl` writes settings.

## 7. Results (2026-10-31, FEMU)

- `camellia_files_service_unittests`: path validation (inside `files/`,
  and nine ways out refused) and the staging sweep, with S1's six layout
  cases.
- `camellia_files_service_tests`: as §4, through fdio in a fake app host:
  a listing shows only the file (and the app's own temporary while it
  exists); saving in place and by temporary + rename both reach the user's
  file, with nothing left beside it; renaming the file away, unlinking it,
  `mkdir`, a two-component path and `..` / `../<sibling>` (sent on the wire)
  are refused; a read-only document refuses a write open and a create.
  `INVALID_PATH`, and `NOT_FOUND` for a missing file and for a folder.
- `camellia_app_host_tests`: as §4 (the two tests share one realm and run
  one at a time).
- Golden `open_with`: 15 steps pass on FEMU, as §4.
- `run_all.py`: build check, 35/35 unit and e2e packages, 35 golden
  scenarios (Hello's counter goldens unchanged: no document, no change).

Findings:
- **fdio resolves `..` on the client.** `read_dir("/open/0/..")` lists the
  app's own namespace root, not anything of the files service's; a path
  never carries `..` to a document. The escape test sends `..` on the wire
  with fuchsia.io, where the document refuses it.
- **iced's text editor eats Ctrl+<letter>** as text (above). Any app
  shortcut used while an editor has focus must be an editor key binding.
- The harness `type` step drops a leading space (unrelated to S2; the
  scenario's text avoids one).
- The libcosmic half of B35 is done here: on Fuchsia `cosmic::dbus_activation`
  is `src/dbus_activation_fuchsia.rs` (same `Message`/`Details`, a
  runtime-installed source instead of zbus), and `Action::DbusActivation`,
  `Application::dbus_activation` and its subscription are compiled on
  Fuchsia. The in-app file dialog is the rest of B35.
