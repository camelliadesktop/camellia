# S6: Trash, recents and drag-and-drop

Status: **done** (2026-11-07; close-out §10). Epic S (s0_files_design.md); builds on S1
(the files service), S2 (Open With), S3 (Files, the picker) and B36 (the
clipboard).

## 1. Goals and non-goals

Goals:
- **S6a, Trash.** "Move to trash" in Files really moves the file, and Trash
  lists, restores, deletes and empties. Today the `trash` crate's freedesktop
  backend is selected on Fuchsia: it reports "Moved 1 item to Trash" and the
  file stays where it was (found on FEMU while starting S6).
- **S6b, Recents.** Files' Recents works; the Text Editor's Open Recent
  keeps only entries it can reopen.
- **S6c, drag-and-drop within one app.** Files: drag items between folders,
  tabs and the sidebar. Today a drag does nothing, even inside one window,
  because `window_clipboard`'s Fuchsia drag-and-drop half is a no-op (B36).

Non-goals (decided 2026-11-07):
- **S6d, drag-and-drop across apps** is the next task, its own design: the WM
  tracks the drag (it sees every pointer event), the B36 clipboard holds the
  offer, and the WM delivers enter, move and drop to the target window. Files
  between apps after that, as S2 documents.
- **The share sheet** is deferred until there are apps to share to (mail,
  chat, transfer; with Epic P). Recorded in ROADMAP_WM.md.
- **System-wide recents.** A recent item is a location, not a copy or a
  grant, and each app keeps its own (§4.2). No recents protocol, no reopen
  grants (those go with P7 if ever).
- Trash for apps other than Files. An app deletes inside its own folders,
  permanently, as today.

## 2. How other systems do it

- **freedesktop (Linux, COSMIC):** `~/.local/share/Trash/{files,info}`, a
  `.trashinfo` per item with the original path and the deletion date; one
  trash per mount (`.Trash-$uid`). Any app may write it. Recents: one
  `recently-used.xbel` per user, any app may write it.
- **macOS:** `~/.Trash`, managed by Finder; apps trash through
  `NSFileManager.trashItem`, which asks the system. Recents per app
  (`NSDocumentController`), plus a system list.
- **Windows:** the Recycle Bin per volume, written by the shell; recents are
  per-user shortcuts to locations ("Recent Items").

Camellia's shape: Files is the only app that sees the user's whole tree, so
trash is a Files feature, but **its storage belongs to the service that owns
the tree**, not to Files: the trash is outside `files/`, so nothing that can
see the files can see or damage the trash, and every move is a rename by the
one component that holds the whole volume.

## 3. Decisions (2026-11-07)

| Question | Decision |
|---|---|
| Who owns Trash | The files service: `state/trash/` on the user's volume, a privileged `camellia.files.Trash` held only by Files |
| Recents | In-app only: a recent item is a location. Files keeps its own list (in its `/data`); the Text Editor keeps its own and drops `/open/<n>` entries |
| Drag-and-drop | S6c in-app now; S6d cross-app text next; files between apps after |
| Share sheet | Deferred |
| Auto-empty | None: items stay until the user deletes them or empties the Trash (as COSMIC); a storage setting may add it later |
| Drag icon (S6c) | None: the pointer as is, the destination highlights; S6d brings a WM-drawn icon |

## 4. Design

### 4.1 S6a: Trash

**On disk** (the user's volume, beside `files/`; layout.rs gains the
constants and `ensure` creates the folders):

```
state/trash/files/<id>        the item, renamed here whole (file or folder)
state/trash/info/<id>.ron     { name, original: "Music/a.txt", deleted: <UTC s> }
```

`<id>` is the deletion time in nanoseconds plus a counter: unique, sortable,
and never derived from the item's name (a name can be anything).

**Move** (one item): write `info/<id>.ron` atomically, then rename
`files/<path>` to `state/trash/files/<id>`. Both are on one Fxfs volume
under one directory connection, so the rename is atomic and costs nothing
whatever the item's size. If the rename fails the info file is removed. A
crash between the two leaves an info file with no item: swept at start (§4.1
"Start-up").

**Restore**: rename back to `original`. If something now has that name,
`COLLISION` for that item (the user renames or deletes the other first, as on
COSMIC); a missing parent folder is recreated.

**Delete permanently / Empty**: remove the item (recursively) and its info.
Removal of a large folder runs on the service's worker so the protocol stays
responsive; Empty answers when done.

**Start-up**: info without an item is dropped; an item without info is kept
with `original` = its id under a "Recovered" name, so nothing is ever lost
silently.

**The protocol** (`camellia.files`, `open protocol Trash`, flexible methods;
paths are relative to `files/`, checked like S2's: no `..`, no absolute
paths, nothing under `AppData/` itself or an app folder, S3.2b):

```
Move(paths)            -> vector<result: id | error>       one per path
List(iterator request) -> TrashEntry { id, name, original, deleted, size, kind }
Restore(ids)           -> vector<result>                    COLLISION, NOT_FOUND
Delete(ids)            -> vector<result>
Empty()                -> ()
WatchCount()           -> uint64   hanging get (camellia_hanging_get): the
                                   sidebar's full or empty icon
```

`List` pages through an iterator so a large trash never meets the channel
limit. Sizes are computed by the service (a folder's entry count, a file's
bytes), as the `trash` crate reports them.

**Seeing inside the trash.** Upstream lets the user open a trashed folder
and preview a trashed file. The service also exposes `state/trash/files`
**read-only** as a directory, routed only to Files at `/trash`; Files lists
from `List` and shows contents through `/trash/<id>`. Writes go only through
the protocol.

**Files (the fork).** One file, `src/trash_fuchsia.rs`, behind the existing
`TrashExt` seam and three `cfg` gates in `operation/mod.rs` (delete, restore,
purge/empty): it maps `trash::TrashItem` to and from `TrashEntry` (`id` as
the item's id, `original_parent` from `original`), so the rest of the app
keeps upstream's code. A synchronous proxy with a deadline, called from the
operation's blocking task (operations already run off the UI thread). A
failure is an operation error the user sees, never a silent success.

**Routing.** `camellia.files.Trash` and the `trash` directory from
`#camellia_files_service` to `#files_app` alone. Not the picker, not apps.

### 4.2 S6b: Recents

- **Files.** Upstream records every file opened from Files (double-click,
  Open With) in `recently-used.xbel`, by location. The `recently-used-xbel`
  crate hard-codes `$HOME/.local/share` (it ignores `XDG_DATA_HOME`), and
  Files' `$HOME` is `/files`, so the list would land inside the user's files.
  The fork routes the crate's four calls through `src/recents_fuchsia.rs`,
  which does the same at `/data/share/recently-used.xbel` (Files' private
  storage, per user). Recents is turned back on. A file deleted or moved
  since drops off when it fails to open, as upstream.
- **The picker** runs cosmic-files' dialog, which also records picks; its
  paths are the asking app's, meaningless elsewhere, so the picker build
  records nothing (`cfg` on the dialog's call).
- **The Text Editor** keeps `recent_files` in its own config, by location:
  its own folders and the media folders, which it can reopen. An Open With
  document is mounted at `/open/<n>` only while the app runs, so the fork
  does not record a path under `/open/`, and drops any such entry when the
  list loads (from an older build).

### 4.3 S6c: drag-and-drop within one app

libcosmic's drag-and-drop goes through `window_clipboard`'s `DndProvider`
(`init_dnd`, `start_dnd`, `register_dnd_destination`, `set_action`,
`end_dnd`, `peek_offer`) and answers with `dnd::DndEvent`s through the
sender `init_dnd` gave it: `Offer(Enter | Motion | LeaveDestination | Drop |
Data)` to the destination and `Source(Action | Dropped | Finished |
Cancelled)` to the source. On Wayland the compositor sends those, even for a
drag inside one window. On Fuchsia the runtime already sees every pointer
event of its own windows (the WM latches a press-drag to the window it
started in), so the fork's Fuchsia platform produces them itself:

- `start_dnd` keeps the content (its MIME types and bytes) and the source
  surface; `register_dnd_destination` keeps each surface's rectangles (with
  their accepted types and actions).
- The runtime gains one hook, `window_clipboard::fuchsia::dnd_pointer(surface,
  x, y, phase)`, called from the pointer path while a drag is active: motion
  finds the topmost destination rectangle under the pointer and sends Enter /
  Motion / LeaveDestination; release over a destination sends Drop, then
  Data with the bytes for the type it chose, then `Source(Dropped)` and
  `Finished`; release elsewhere or Escape sends `Cancelled`.
- Drop actions: copy or move as the destination selects (`set_action`);
  Files' own rules decide (move within a volume, Ctrl to copy).
- **No drag icon** (§3): the pointer as is, and the destination highlights;
  S6d's WM draws one, since a cross-app drag crosses windows.
- A pointer leaving the window during the drag gives `LeaveDestination`; a
  release outside cancels (S6d makes that a cross-app drop).

Found while designing (2026-11-07): in libcosmic's iced, starting a drag
(`Event::StartDnd` to `start_dnd_winit`) and registering destinations
(`build_user_interface`) run on every platform; only `init_dnd`, which hands
the provider the event loop's sender, is behind `cfg(wayland_platform)`. So
the libcosmic fork gains one gate (`target_os = "fuchsia"` beside Wayland).
And on Wayland the compositor takes the pointer for the drag: the source
window gets no motion or release while it lasts. The runtime does the same:
while a drag is active, pointer events go to the provider, not to winit, so a
drop never also clicks the widget under it.

Nothing crosses a process boundary, so S6c needs no protocol and no routing.

## 5. Order

1. S6a: FIDL, the service (pure layout + operations, unit-tested on a temp
   directory), routes, the Files backend; T3 scenarios.
2. S6b: the two fork changes; T3 scenario.
3. S6c: the fork's DnD provider + the runtime hook; T3 scenario.
4. Close-out; ROADMAP rows; S6d and the share sheet stay open in ROADMAP_WM.

## 6. Tests

- **Unit (files service):** move, list, restore, delete, empty on a temp
  root; a name with every awkward character; restore collision and a missing
  parent; the start-up sweep (info without item, item without info); path
  checks (`..`, absolute, `AppData`, an app folder).
- **Hermetic (files service):** the protocol against a temp root, including
  paging a list longer than one page and `WatchCount` after a move.
- **Unit (fork):** `TrashEntry` to `TrashItem` mapping; the Text Editor's
  `/open/` filter.
- **T3:**
  - `files_trash`: delete a file in Music (Delete), the file is gone
    (`accounts-ctl cat`), Trash lists it (screenshot), Restore, it is back.
  - `files_trash_empty`: trash two items, Empty Trash, both gone and the
    trash count 0 (Inspect).
  - `files_recents`: open a file from Files, Recents lists it (screenshot);
    nothing written under `files/` (`accounts-ctl ls`).
  - `files_drag`: drag a file onto a folder in the same window; it moved.
- `logout_audit` is unchanged: the files service goes with the user layer.

## 7. Performance

A move or restore is one rename: constant time, any size. Listing reads one
small file per item (paged). Emptying a large trash is the only slow
operation and runs off the service's protocol loop. DnD adds a rectangle
lookup per pointer event during a drag only.

## 8. Security

- The trash is outside `files/`: an app with `files/` access (only Files)
  sees it only through the read-only `/trash`; no other app sees it at all.
- `Trash` is routed to Files alone; privilege is the route (no runtime
  check).
- Paths are checked server-side as S2's are; ids are parsed, never joined as
  given.
- Info files are written by the service only, so `original` cannot be forged
  by a file in the tree.
- Recents hold locations only, in each app's private storage.
- In-app DnD carries bytes inside one process only.

## 9. Open questions

None (both settled in §3, 2026-11-07).

## 10. Close-out (2026-11-07)

**S6a, Trash.** As designed: `camellia_files_service/src/trash.rs` (pure,
8 unit tests on a scratch root: round trip, folders, awkward names, order,
collisions and missing folders, delete and empty, path and id checks, the
start-up sweep), served as `camellia.files.Trash` with a paged listing and
a `WatchCount` hanging get (`camellia_hanging_get`), work off the protocol
loop (`fasync::unblock`), and the items read-only as the `trash` directory;
both routed to `#files_app` alone. Hermetic: move 40 long-named items (more
than one page), refusals per item, the count, the read-only view, restore,
empty. Files: `trash_fuchsia.rs` behind the fork's `TrashExt` seam and four
`cfg`s in `operation/mod.rs`; `camellia_files` installs the backend and
follows the count. Undo of a trash works unchanged (it restores). Items
inside a trashed folder can be opened but not restored alone (the view is
read-only): the user restores the folder.

**S6b, Recents.** `recently-used-xbel` forked (MPL-2.0, a
`[patch.crates-io]` redirect): `dir()` honours `$XDG_DATA_HOME`, and a
file system with no creation time (Fuchsia's std) gives the modification
time instead of failing every update. Files seeds an empty list, turns
Recents back on once (older builds saved it off), and the picker records
nothing. The Text Editor drops `/open/<n>` documents from Open Recent.
Recents now heads Files' sidebar, so every sidebar entry moved down 40 units:
the Files scenarios' clicks moved with it, and two goldens show the new row.

**S6c, drag-and-drop in one window.** `window_clipboard`'s Fuchsia platform
makes the events a Wayland compositor would; the libcosmic fork hands it
the event loop's sender on Fuchsia (§4.3); the runtime routes the window's
pointer to an active drag and logs how each one ended
(`S6c: drag released at (x, y): dropped on <id> as <type> (<action>)`).
Found on FEMU:
- The toolkit lists drop targets outer first only sometimes: a file dropped
  on a folder row landed on the folder view behind it. The target is now
  the smallest under the pointer.
- Files rescanned a tab after an operation only when its selection matched
  the result, leaving the rest to its file watcher, which polls every 30 s on
  Fuchsia: a dragged file stayed listed for up to 30 s. On Fuchsia the active
  tab is rescanned after every operation.

**Tests.** T3: `files_trash`, `files_trash_empty`, `files_recents`,
`files_drag`; the harness gained `gone`, `count` and `empty-trash` (host
tests for `count`). Unit: the service's trash, the fork's mapping, the Text
Editor's filter (`camellia_edit_tests`, new). Hermetic: the Trash protocol.

**Not yet.** S6d (drag-and-drop across apps, then files as S2 documents);
the share sheet (deferred); a drag icon (S6d); Escape cancelling a drag (a
release outside a target cancels).
