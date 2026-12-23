# DEBT20: folder watching over `fuchsia.io/Directory.Watch`

Status: done (2026-12-20); close-out in section 9. Tracking: `tech_debt.md` DEBT20 (Done).

## 1. Context

notify (the crate cosmic-files, the file chooser, the Text Editor and
libcosmic's cosmic-config use to watch paths) has no Fuchsia backend, so on
Fuchsia its `RecommendedWatcher` is `PollWatcher`
(`forks/notify/src/lib.rs:434`): every watched path is rescanned every 30 s.
A file another app adds, removes or rewrites shows up in Files up to 30 s
late (ROADMAP_WM "Files' change polling"), and the Editor reloads an open
file changed elsewhere up to 30 s late. In DEBT19's idle trace the only
syscalls Files made were notify's debouncer threads' `nanosleep`s, about 8
per second each.

### 1.1 Facts this design rests on (checked 2026-12-20)

- **Fxfs serves `Directory.Watch`** and emits `ADDED` and `REMOVED` on
  create, unlink and rename (`src/storage/fxfs/platform/src/fuchsia/
  directory.rs`: `did_add`, `did_remove`; a rename over an existing name is
  `REMOVED` then `ADDED` for it), plus `EXISTING` and `IDLE` at the start.
  There is no event for a file's contents changing.
- **An atomic save is visible**: written to a temporary name and renamed over
  the original, it is `REMOVED` + `ADDED` of the saved name. Only an
  in-place write is not.
- **The files service forwards `files/` to Fxfs** as a remote
  (`camellia_files_service/src/main.rs`, `add_remote("user_root", ...)`), so
  Files' folders watch straight through.
- **Open With documents do not**: `/documents/...` is the files service's own
  one-entry `DocumentDir`, whose `register_watcher` answers `NOT_SUPPORTED`
  (`document.rs:231`). The Editor's commonest case (a file opened from
  Files) is one of these.
- **cosmic-files' watches are non-recursive** (`app.rs`, `dialog.rs`,
  `mime_app.rs`), but **two users watch recursively** (found while
  implementing): cosmic-config watches its config folder with
  `RecursiveMode::Recursive` (`cosmic-config/src/lib.rs:383`), and the
  Editor watches an open project folder recursively (`main.rs:952`);
  otherwise it watches single files.
- **Every user names notify's `RecommendedWatcher`**: cosmic-files
  (`Debouncer<RecommendedWatcher, RecommendedCache>`), cosmic-edit
  (`notify::recommended_watcher`), cosmic-config's subscription. The
  cosmic-edit handler reloads a tab on any event naming its file except
  `Access` and metadata-only `Modify` (`main.rs:3438`).
- **Only Camellia builds notify for Fuchsia.** The tree's other users
  (ffx, fuchsia-repo, usb_rs) are host tools.
- **A `rust_crates` crate can depend on in-tree GN targets** through its
  `[gn.package]` `deps` (precedent: `mock-omaha-server` on
  `//src/lib/fuchsia-async`).

### 1.2 Goals

- Files shows a file another app adds, removes or renames in its open folder
  within about a second; a file rewritten in place no later than today
  (30 s).
- The Editor reloads an open file another app saves (atomically) within
  about a second; an in-place write within a few seconds.
- Few idle wake-ups from watching itself: blocked on channels, plus one
  scan of a watched folder's entries every 30 s (§3.4).
  (notify-debouncer-full's own tick is the debouncer's, §8.)
- The file chooser and cosmic-config get the same through the same type,
  with no edit to the cosmic forks.

### 1.3 Non-goals

- Content-change events from Fxfs (fuchsia.io has none; §3.4 polls).
- Sending the backend upstream: notify would not take a Fuchsia FIDL
  dependency, and hand-encoded FIDL is not an option (§2).

## 2. Where it lives

Decision: **a backend in the notify fork**, `forks/notify/src/fuchsia.rs`,
selected as `RecommendedWatcher` on `target_os = "fuchsia"`.

| Option | For | Against |
|---|---|---|
| **notify fork backend** (chosen) | One seam: every user, debouncer defaults and cosmic-config included, changes with no fork edit; mirrors DEBT19's polling backend | Edits a fork fuchsia.git tracks (`forks/notify`), so it is blessed as a patch; its GN deps on `fuchsia_fs`, `fuchsia_async` and `fidl_fuchsia_io` are platform-scoped to Fuchsia |
| A Camellia crate implementing `notify::Watcher` | Camellia-owned code, free deps | Three forks change their types under `cfg` (cosmic-files twice, cosmic-edit, libcosmic's cosmic-config), each rebased on every update |
| `fdio_watch_directory` | No FIDL in Rust | Blocks one thread per folder, no cancellation |
| Hand-encoded `Directory.Watch` | No Fuchsia crate deps | Breaks silently when fuchsia.io changes |

| What | Where |
|---|---|
| The backend | `third_party/rust_crates/forks/notify/src/fuchsia.rs` and the `RecommendedWatcher` arm in its `lib.rs` |
| Its GN deps | `[gn.package.notify."8.2.0".platform."cfg(target_os = \"fuchsia\")"]` in `Cargo.toml`, the tree's pattern for target-only deps (rustix, tokio), so host builds of notify (ffx) get none of them (`cargo-toml.patch`) |
| Blessing | `forks/notify` is tracked by fuchsia.git, unlike DEBT19's new polling fork: its change is a patch, `third_party_patches/notify-fuchsia-backend.patch` (listed in the README), not a copy under `third_party_patches/forks/`; `check-blessed.sh` requires a patch for a modified tracked file |
| `Watch` for Open With documents | `camellia_files_service/src/document.rs` (§3.5) |
| Tests | `camellia_fs_watch_tests` (hermetic), T3 scenarios |

## 3. Design

### 3.1 One thread, no polling

`FuchsiaWatcher::new` starts one thread running a `fuchsia_async`
`LocalExecutor` (a single `zx_port_wait` loop). It owns every watch; the
`Watcher` methods (`watch`, `unwatch`, `configure`) send commands to it on an
`mpsc` channel and wait for the answer, so `watch` returns its error
synchronously as notify's other backends do. Dropping the watcher closes the
channel; the thread drops every watch and ends.

The event handler runs on that thread, so a handler that called `watch` or
`unwatch` on its own watcher would wait on itself. No user does (cosmic-files,
cosmic-edit and notify-debouncer-full only send the event on); the methods
check the thread and return an error instead of deadlocking.

### 3.2 Watching a folder

`watch(path, NonRecursive)` on a directory: open it (`fuchsia_fs::directory::
open_in_namespace`, read rights), `fuchsia_fs::directory::Watcher::
new_with_mask(ADDED | REMOVED | DELETED)`, and spawn a task that maps
messages to notify events. The watch is live once `Watch` answers `OK`
(`new_with_mask` returns then; it does not wait for `IDLE`), so `watch`
returns only after that and no change made after it is missed. `EXISTING`
and `IDLE` are not asked for: they would stream a large folder's whole
listing only to be dropped (review, 2026-12-20).

| fuchsia.io | notify |
|---|---|
| `ADDED name` | `Create(Any)` for `path/name` |
| `REMOVED name` | `Remove(Any)` for `path/name` |
| `DELETED` (the folder itself) | `Remove(Folder)` for `path`; the watch ends |
| channel closed | `Error` to the handler; the watch ends |

A rename within the folder is `REMOVED old` + `ADDED new`: two events, as
inotify gives without its cookie; cosmic-files rescans the folder on either.

### 3.3 Watching a file

`watch(file, NonRecursive)`: watch its parent folder as in §3.2, filtered to
the file's name, so an atomic save (`REMOVED` + `ADDED` of the name) is
reported as `Remove` then `Create` for the file, which is what the Editor
reloads on. One `Directory.Watch` per folder is shared by everything watched
in it: the folder's entry records whether the folder itself is watched and
the set of its files that are, and events go to the folder's subscribers
or to the file's. `unwatch` removes one of them; the channel is closed only
when the folder is no longer watched and no file in it is, so watching
`/files/Docs` and `/files/Docs/a.txt` and dropping one keeps the other.

### 3.4 Content changes

An in-place write raises no event. For each watched *file*, the thread
keeps its size and modification time and re-reads them every 2 s
(`FILE_POLL`); a change is `Modify(Data(Any))`. (Not `Config::
poll_interval`: its default is the polling watcher's 30 s, which every user
passes.) A watched *folder*'s entries are re-read every 30 s
(`FOLDER_POLL`, as often as the polling watcher rescans today), reporting
only `Modify(Data)` for an entry whose size or time changed: creates and
removes come from `Watch` at once. Without it, Files would never show a
file another app rewrote in place, where today it does within 30 s
(implementation finding: Fxfs sends nothing for a write). One timer, armed
for the soonest due poll and not at all when nothing is watched.

### 3.4a Recursive watches

A recursive watch holds a `Directory.Watch` on every folder in the tree
(walked with walkdir when it is made); an `ADDED` folder inside it is
walked and joined, a `REMOVED` one leaves with everything under it. Each
folder in it gets the 30 s entry scan. cosmic-config's tree is one or two
folders; an Editor project is as large as the project, as with the
polling watcher today, which rescans it all every 30 s.

### 3.5 Open With documents

Two options for `/documents/...`, whose `DocumentDir` refuses `Watch`:

- **(chosen) `DocumentDir` serves `Watch`**, as any fuchsia.io directory
  would, so every standard client works, not only this backend:
  `register_watcher(scope, mask, watcher)` opens a watch on the real parent
  directory in Fxfs (which the files service holds) and forwards, honouring
  `mask`: `EXISTING` and `ADDED`/`REMOVED` only for the document's name (the
  one-entry directory shows the same name), `IDLE` when the parent's starting
  listing ends, and `DELETED` if the parent goes. The forwarding task is
  spawned on the given `scope` (never detached; DEBT14) and ends when the
  client closes its end or `unregister_watcher` is called. Camellia code,
  small, and the Editor then needs nothing special.
- (fallback) the backend treats `NOT_SUPPORTED` from `Watch` as "poll this
  path" (§3.4's timer), so an unwatchable path still works, late.

The backend does the fallback anyway, for any directory that refuses
`Watch`, and logs it once per path, so it is a measured decision, not a
silent one.

### 3.6 Errors and edge cases

- A path that does not exist: `Error::path_not_found`, as notify's others.
- A folder that refuses `Watch` is polled whole (names and stamps) every
  2 s; its listing is taken when it is opened, so the first poll reports
  nothing. A folder whose watch channel ends is polled whole from then on
  (never reopened in a loop), and the handler gets the error.
- `unwatch` of a path not watched: `Error::watch_not_found`.
- Watching the same path twice replaces the first, as notify documents.

## 4. Performance

Idle: one thread blocked in `zx_port_wait`, one channel per watched folder,
no timer unless a single file is watched. A change costs one FIDL message
and one callback. Files' 30 s rescans of its open folders stop. The
debouncer (notify-debouncer-full) keeps its own 250 ms tick thread in Files
while a watch exists (§8).

## 5. Security

No new capability: the backend opens only paths already in the component's
namespace, with read rights. `DocumentDir`'s `Watch` forwards events for
its one name only, so a document holder learns nothing about its
neighbours.

## 6. Test plan

**Hermetic** (`camellia_fs_watch_tests`, a temp directory in the test's
`/tmp`, memfs, which serves `Watch`):
1. A file created in a watched folder: one `Create` for its path, within
   1 s.
2. Removed: `Remove`; renamed within the folder: `Remove` + `Create`.
3. A watched file saved atomically (write `x.tmp`, rename over `x`):
   `Remove` + `Create` for `x`, nothing for `x.tmp`.
4. A watched file written in place: `Modify(Data)` within 3 s.
5. `unwatch`: no further events; dropping the watcher ends its thread.
6. Errors: a missing path, `unwatch` of an unknown path. 6b: a recursive
   watch reports a file created in a folder made after it. 6c: unwatching a
   file keeps its folder's watch. 6d: a watched folder removed is
   `Remove(Folder)`.
7. A directory that refuses `Watch`: the fallback reports a change by
   polling. The directory must really answer `NOT_SUPPORTED` (vfs's
   `simple()` directories *do* serve `Watch`): a small test `Directory`
   whose `register_watcher` refuses, served into the test's namespace.
   No events in its first 3 s (no flood of creates), then an added and a
   removed entry. Also `/pkg` (package-directory refuses `Watch`): quiet.
4b. (Review) a folder written every 300 ms does not starve the file poll.
8. Idle: with one folder watched and nothing changing, the test process's
   CPU time grows by under 2 ms in 1 s (the watcher's thread is not
   reachable from the test, so the whole process, whose other threads
   sleep).

**T3 scenarios**:
- `files_external_change`: Files open on a folder; `accounts put` a file into
  it; Files lists it (its Inspect, or a crop) within 2 s.
- `edit_external_change`: a document opened in the Editor through Open With;
  `files-ctl` rewrites it atomically; the Editor's text shows the new
  contents within 2 s.
- Both kept under `apps_idle_cpu` (DEBT21).

## 7. Steps

1. This design doc.
2. The backend in the notify fork; `[gn.package.notify]` deps; hermetic
   tests 1-8.
3. `DocumentDir` `Watch`; its unit test.
4. The two scenarios; FEMU; `apps_idle_cpu`; `run_all`.
5. Blessing (`notify-fuchsia-backend.patch` from `git diff` of
   `forks/notify`, `cargo-toml.patch`, the README's patch list,
   `check-blessed.sh`); close-out.

## 8. Risks and open questions

- **notify's `Watcher` trait** (read from the fork, `lib.rs:318`): `new(
  handler, Config)`, `watch(path, RecursiveMode)`, `unwatch(path)`, and
  provided `paths_mut` (a batch over `watch`/`unwatch`), `configure` and
  `kind`; `Config::with_poll_interval` exists (`config.rs:58`). The
  `PollWatcher` and `INotifyWatcher` implementations are the model.
- **gnaw and the fork's deps**: the platform-scoped `[gn.package]` `deps`
  add in-tree targets to the generated GN for Fuchsia only, and the Rust code
  is `cfg(target_os = "fuchsia")`, so host builds of notify (ffx) see
  neither. To be proven by step 2's build, host and target.
- **memfs in the test** may differ from Fxfs in which events it sends for a
  rename over a name; the scenarios (on Fxfs) are the authority.
- **The debouncer's tick**: notify-debouncer-full wakes every 250 ms while a
  watch exists, independent of the backend. Files keeps that cost (small);
  removing it is upstream's design, not this task's.
- **A folder's files rewritten in place** show within 30 s (§3.4), not at
  once. Faster costs a wake-up per scan; measured on the NUC first.

## 9. Close-out

**What landed.**
- `FuchsiaWatcher` in the notify fork (`forks/notify/src/fuchsia.rs`; `lib.rs`
  makes it `RecommendedWatcher` on Fuchsia and adds `WatcherKind::Fuchsia`;
  `README.fuchsia` says so), blessed as `notify-fuchsia-backend.patch`. Its
  deps are platform-scoped `[gn.package.notify]` (`cargo-toml.patch`);
  regenerated with `fx update-rustc-third-party --no-min-publish-age` (an
  unrelated serde publish-age check), `Cargo.lock` unchanged. Host notify
  (ffx) builds with none of it.
- `DocumentDir` serves `Watch` (`camellia_files_service/src/document.rs`).
- `accounts-ctl replace` (an atomic save from outside) and the harness verb.

**Departures from the design, found implementing.**
- Recursive watches are supported (§3.4a), not refused: cosmic-config and
  the Editor's projects watch recursively.
- Watched folders' entries are scanned every 30 s (§3.4): Fxfs sends nothing
  for a write in place, and without the scan Files would never show such a
  change, where the polling watcher did within 30 s. `files_preview_refresh`
  (in place, 35 s pause) still passes on the scan.
- A folder joining a recursive watch is watched before it is reported, and
  what is already in it is reported after it (the test caught the race).
- memfs closes a removed folder's watch without `DELETED`; a watch that ends
  on a folder that no longer exists is reported as `Remove(Folder)`.
- `Config::poll_interval` is not used: every user passes the default 30 s.

**Review fixes (2026-12-20).** Poll deadlines are stored (`next_file_poll`,
each folder's `next_scan` at 2 s when polled whole, 30 s otherwise), so
folder events arriving faster than the poll no longer put it off, and a
poll reads only what is due (regression test 4b, a folder written every
300 ms while a file is written in place); `DocumentDir` clears its
forwarding handle when the real folder's watch fails, so the next watcher
retries; a link to a folder does not join a recursive watch; `watch` maps
only `NotFound` to `PathNotFound`.

**Evidence.**
- `camellia_fs_watch_tests`: 17 cases on device, all pass (memfs, `/pkg`, a
  served directory that refuses `Watch`). An idle folder watch: 39-44 us of
  CPU in 1 s for the whole test process.
- `camellia_files_service_unittests`: two new cases (a watch lists `.` and
  the document, then only its saves; the mask is honoured), and the
  hermetic `camellia_files_service_tests`, pass.
- Lints: the backend compiled with lints uncapped, rustc and clippy: no
  diagnostic in `fuchsia.rs` (the generated target's unused `libc` is
  pre-existing).
- T3 `files_external_change` (listed 2 s after another app writes it) and
  `edit_external_change` (an Open With document saved atomically by another
  app, reloaded within 2 s); goldens checked by eye. With `files_preview_
  refresh`, `files_idle_cpu`, `apps_idle_cpu`, `files_open_default`,
  `files_trash`, `files_app`, `edit_save`, `files_recents`, `files_drag`,
  `files_set_default`: 12/12 pass; no backend warning in the device log.
- `check-blessed.sh` passes.

**Open.**
- `edit_external_change` cannot tell the `DocumentDir` watch from the file's
  2 s poll (both land within its 2 s); the watch path is held by the unit
  tests.
- The debouncer's own 250 ms tick in Files remains (§8); the 30 s folder
  scan and any faster cadence are for the NUC's idle-power measurement.
