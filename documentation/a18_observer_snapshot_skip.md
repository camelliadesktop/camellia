# A18 — Publish the observer snapshots only when something changed

Status: **done 2026-09-27** -- unit tests + FEMU (§6). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) A18.

## 1. The cost

`notify_observers` runs after **every** handled message (E0's rule: the
message loop is the one place guaranteed to run after each mutation, so no
future change can forget to notify). Whenever a shell client is watching --
the dock, the panel and the applets always are -- it rebuilt the whole window
snapshot (a metadata `HashMap` cloning every title and component URL, then a
row per window cloning them again), the workspaces row, and a koid -> state
`HashMap`, only to find nothing changed. Almost every message is a pointer
sample, a frame callback or a buffer release, none of which changes anything a
shell can see: a window's rect is not in the snapshot.

## 2. Options considered

- **Skip message kinds that "cannot" change a snapshot.** Rejected: they can.
  D7 applies the grab and completes transitions inside `OnNextFrameBegin`
  (a closing window's teardown lands there), and pointer *motion* past the
  drag slop restores a maximized window (A6). A kind list would be a second,
  silently-drifting copy of that knowledge.
- **A generation counter bumped by every mutation.** Rejected for the same
  reason E0 rejected a dirty flag: a mutation site that forgets to bump is a
  shell that silently goes stale.
- **Chosen: fingerprint the inputs.** Keep the once-per-message call and the
  `PartialEq` change detection, but before building anything, hash what the
  snapshots are derived from and skip when it equals the hash last published.

## 3. Design

- `snapshot.rs` gains one private `walk` that enumerates the snapshot's
  windows in snapshot order with every input a row is derived from
  (`tile, workspace, metadata, state, focused`). `build_windows_with` builds
  rows from it; `fingerprint` hashes it (plus the workspace count and active
  index, which with the per-window workspace cover the workspaces row). One
  walk means an input the rows start reading is an input the fingerprint
  hashes: the closure's parameters are the contract.
- Metadata is **borrowed** (`MetaRef<'a>`, a lookup into `tiles` and
  `attention`), so neither path builds a map or clones a string to *look*; the
  build path clones only for the rows it actually publishes.
- `CamelliaWm::observer_fingerprint` adds the focused koid and every tile's
  `(id, koid, state)` -- the inputs of `publish_focus` and `publish_state`.
- `notify_observers`: if nobody is watching, clear the stored fingerprint and
  return; otherwise compute it and return if it equals the stored one;
  otherwise store it and publish exactly as before.
- **Why skipping is safe:** a watcher's *first* `Watch` is answered in its own
  handler from a freshly built snapshot, never from `notify_observers`, and
  every parked watcher's last-sent value is the snapshot as of the last
  publish. So "inputs unchanged since the last publish" implies "nothing to
  send". The one hole is a gap with no watchers: the state can change and
  change back while nobody is watching, and a watcher that joined in between
  was told the intermediate state. Clearing the fingerprint whenever the set
  is empty closes it -- the next pass always builds.
- Inspect: `root/render/observer_publishes_total` and
  `observer_publishes_skipped_total`.

## 4. Tests

- The existing `snapshot` and `window_service` suites, unchanged in meaning
  (the owned `WindowMeta` survives as a test fixture).
- `the_fingerprint_moves_exactly_with_the_snapshots`: across open, focus,
  maximize, minimize, retitle, attention, app id, workspace switch and an open
  on another workspace, the fingerprint changes **iff** either snapshot does,
  and a no-op leaves both alone.
- `moving_a_window_does_not_move_the_fingerprint`.

## 5. FEMU acceptance

With the panel and dock running, watch
`ffx inspect show core/session-manager/session:session/camellia_wm | grep observer_publishes`:

1. Drag a window around for a few seconds: `observer_publishes_skipped_total`
   climbs with the pointer samples; `observer_publishes_total` stays still
   until the drag changes something a shell sees (focus on press, say).
2. Open, focus, minimize, restore and close windows; switch workspaces; retitle
   (the gallery changes its title): the dock and panel follow every change
   exactly as before.

## 6. Close-out (2026-09-27)

- **Build:** clean, 0 clippy warnings; `camellia_wm_tests` 706/706, including
  the two new fingerprint tests and the unchanged `snapshot` and
  `window_service` suites.
- **FEMU (operator):** during a window drag `observer_publishes_skipped_total`
  climbed with the pointer samples while `observer_publishes_total` stayed
  still, and the dock and panel followed opening, focusing, minimizing,
  restoring and closing windows and switching workspaces exactly as before.
