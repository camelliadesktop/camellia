# A19 — Window-state persistence off the compositor thread, atomically

Status: **done 2026-09-27** -- unit tests + FEMU (§5). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) A19.

## 1. The defects

A3.5's store, `/data/window_states.json` (component URL -> restore rect):

- `save_window_state` **reads, parses and rewrites** the whole file
  synchronously on the compositor's executor at every drag end, every
  maximize/snap/state change and **every keyboard resize step**
  (`keyboard.rs`, one per auto-repeat).
- `load_saved_window_state` re-reads and re-parses it on every window open
  (four call sites on the open path).
- It writes with `File::create`, which **truncates first**, so a crash or power
  loss mid-write leaves an empty or partial file and loses every saved
  position.

## 2. Design (`camellia_wm/src/window_store.rs`)

- **Load once.** `WindowStore::open` reads the file at bring-up into a
  `HashMap<String, SavedWindowState>`. `get` and `set` work on the map.
- **Write behind, off the thread.** `set` (a no-op when the rect is
  unchanged) serialises the map and hands the text to one **writer
  `std::thread`** over a `std::sync::mpsc` channel. The writer keeps only the
  latest text and writes it once the stream has been quiet for **1 s**, or at
  the latest **5 s** after the first unwritten change, so a key held forever
  is still persisted. Serialising a map of a few dozen rects on the compositor
  thread is microseconds; the file system work is not on it at all.
- **Atomic.** The writer writes `window_states.json.tmp`, `sync_all`s it and
  renames it over the file -- `camellia_settings`' `write_atomically`
  pattern plus the fsync, since this is the one place a power cut matters.
- **The file stays the truth when someone else changes it.** Two existing
  workflows delete the file under a running WM: B8's harness
  (`remove_wm_file("window_states.json")` before and after a run, without
  `--reset`) and the README's "clear the saved geometry" recipe. A load-once
  cache would silently ignore both. So the store remembers the file's
  **signature** (length + mtime, or "absent") as of its own last load or
  write, and `get`/`set` re-read the file when the signature differs --
  unless a write of ours is still pending, in which case ours is newer by
  construction. That is one `stat` per window open or state save, not a
  parse.
- **Testability.** File access goes through a small `Disk` trait (stat, read,
  atomic replace) with a `std::fs` implementation and an in-memory one for
  tests, since the unit-test package has no `/tmp`.
- **Shutdown.** Dropping the store closes the channel; the writer then writes
  anything pending and exits. A WM that is killed loses at most the last
  second of changes, never the file.

Unchanged: the tiling-mode bypass, the spawned-toplevel exclusion and the
restore-rect choice in `save_window_state`; the JSON format.

## 3. Tests

- The coalescer: a burst of 50 updates is one write of the last value; two
  bursts separated by more than the quiet period are two writes; a stream that
  never goes quiet is still written by the cap; closing the channel flushes.
- The store: a set is visible to `get` at once and reaches disk once; an
  unchanged set sends nothing; the file deleted underneath reads as empty; the
  file replaced underneath is re-read; a pending write of ours is not
  clobbered by the stale file.

## 4. FEMU acceptance

1. Move and resize a floating window, close it, reopen it: it comes back
   where it was (and after a session restart).
2. Hold a keyboard resize key for a few seconds: `ffx log` shows one
   `A19: persisted` line about a second after release, not one per step.
3. `rm /data/window_states.json` under a running WM (as B8 does), then open an
   app: it opens at its preferred size, not the remembered one.
4. The file on disk is valid JSON after each write (`cat` it over
   `ffx target ssh`).

## 5. Close-out (2026-09-27)

- **Build:** clean, 0 clippy warnings; `fx test //src/camellia` 23/23, with 9
  new tests in `window_store.rs` (4 coalescer, 5 store).
- **FEMU (operator):** all four acceptance checks passed -- windows restore
  their rect across close/reopen and a session restart; a held keyboard resize
  produced one `A19: persisted` line after release rather than one per step;
  the file on disk is valid JSON with no `.tmp` left beside it; and deleting
  the file under a running WM made the next launch open at its preferred size,
  with the store logging that it re-read the file.
- One thing worth remembering: `gen` is a **reserved keyword in edition
  2024** (for `gen` blocks), so it cannot be a closure parameter name -- the
  first build failed on exactly that.
