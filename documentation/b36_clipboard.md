# B36 — The clipboard (`camellia.clipboard`)

Status: **done** (2026-11-07; progress and close-out §10). ROADMAP_LIBCOSMIC.md B36. Models
`camellia.clipboard` on RFC-0179 (`docs/contribute/governance/rfcs/
0179_basic_clipboard_service.md`; Fuchsia's own clipboard, since removed).
The fourth shell-to-compositor FIDL of the protocol budget
(SHELL_ARCHITECTURE.md §5).

## 1. Goals and non-goals

Goals:
- Cut, copy and paste in every libcosmic app, within a window and between
  apps, with no change to any app: libcosmic's `window_clipboard` gains a
  Fuchsia platform.
- Typed content (MIME types) in VMOs: text of any length an editor holds,
  HTML, images.
- Only the focused window reads or writes; the clipboard is emptied when the
  screen locks and when the user logs out.
- **Acceptance:** text copied in one app pastes in another; a read by an app
  that is not focused is refused; the clipboard is empty after a lock; the
  Text Editor copies and pastes (T3).

Non-goals: drag-and-drop (`window_clipboard`'s DnD half; S6); X11's primary
selection (middle-click paste); a clipboard history; files copied between
apps (a path only means something in the copying app's namespace: Files
keeps its own in-app cache for its file copies, which already works); the
greeter (passphrase fields never get a clipboard).

## 2. Facts

| Fact | Source | Consequence |
|---|---|---|
| iced reads the clipboard synchronously: `ClipboardProvider::read(&self) -> Result<String>`, called inside widget event handling (a text input's Ctrl+V, the text editor's paste) | `forks/window_clipboard_cosmic/src/lib.rs`, `forks/libcosmic/iced/winit/src/clipboard.rs` | The answer must come back on the UI thread: a synchronous FIDL call there (§4.4) |
| libcosmic also uses typed reads and writes (`read_data`/`write_data`, `read_raw(mimes)`, `AsMimeTypes::available`/`as_bytes`) | same; cosmic-files `clipboard.rs` (`text/uri-list`, images, video) | MIME-typed items, each offered in several types at copy time |
| On Fuchsia `window_clipboard` is its no-op platform (`dummy.rs`): every read fails, every write is dropped | the fork's `src/lib.rs` cfg | The platform to add; one file plus the cfg |
| The WM holds Scenic focus permanently; apps learn focus only through `WindowSelf.WatchFocused` | CLAUDE.md, A11 | Scenic's focus chain says nothing: only the WM knows which window is focused |
| Windows are keyed by their `ViewRef` koid in the WM (`view_registry`) | `camellia_wm` | Focus is a koid; a caller proves which view it is by handing over its `ViewRef` |
| `camellia.accounts.SessionObserver.WatchState` gives the session state (active, locked, logged out) to system components | `fidl/camellia.accounts` (U6) | The clipboard learns of a lock without a new protocol |
| A protocol cannot be routed *from* a member of a dynamic collection; the user layer is one (`#user`) | CLAUDE.md (component topology) | A clipboard the shell (`#shell`) and Settings (`#privileged`) reach must be a static session child, as the notifications store is |
| RFC-0179 v1: focus-dependent access, text up to 32 KB inline, VMOs as future work; its stricter "shell-mediated" level unbuilt | RFC-0179 §Design | Our level is its v1's; our payloads go further (VMOs) |

## 3. Decisions (2026-11-07)

1. **A separate component**, `camellia_clipboard`, not the WM: the data is
   kept out of the compositor, and a WM crash or restart (H7) does not lose
   it. The WM tells it which view is focused (§4.2). It is a static session
   child (§4.1).
2. **Focus only** (RFC-0179's level): the focused window may read and write
   at any time; nothing else may.
3. **Typed items, VMO payloads**: each copy offers one or more MIME types,
   each payload in a VMO, up to a cap.
4. **Eager, cleared on lock and logout**: the content is copied into the
   clipboard when the user copies, so it survives the copying app closing;
   it is emptied when the screen locks and when the user logs out. No
   history.

## 4. Design

### 4.1 Placement and routes

`camellia_clipboard` is a **static session child** in the system layer, as
the notifications store is: the shell (`#shell`, the launcher's search
field) and Settings (`#privileged`) must reach it, and nothing can be routed
from a member of the dynamic `#user` collection. It uses:
- `camellia.window.FocusObserver` (§4.2), from the WM;
- `camellia.accounts.SessionObserver`: anything but *active* (locked,
  logged out, switching) empties it.

It serves `camellia.clipboard.Clipboard` to the WM (offered onward to
`#shell` and `#privileged`) and into the user layer (`#elements`,
`#files_app`, `camellia_file_chooser`). Not to `#greeter`. It holds no handle
into the user's volume; it joins U8's logout audit with an Inspect gauge
(`bytes`, 0 after a logout).

### 4.2 Who is focused: `camellia.window.FocusObserver`

```fidl
/// B36: which view has keyboard focus, for the clipboard. Privileged:
/// routed only to camellia_clipboard.
@discoverable
closed protocol FocusObserver {
    /// Hanging get: the koid of the focused view's `ViewRef` (a window, a
    /// dialog, a shell surface holding the keyboard grab, the greeter), or
    /// 0 when nothing is. Answers at once on the first call.
    strict WatchFocused() -> (struct { view_koid uint64; });
};
```

The WM publishes the koid where its focus already changes (`sync_focus_levels`
and the shell keyboard grab), through `camellia_hanging_get::Watchers`. The
clipboard keeps the latest value; a read or write compares the caller's
koid with it locally (no round trip to the WM per paste). Until the first
answer, and while the WM is gone, the focused koid is 0: everything is
refused, never allowed (fail closed).

It is part of `camellia.window`, so the shell-to-compositor axis stays at
four libraries (`window`, `notifications`, `clipboard`, `settings`).

### 4.3 `camellia.clipboard`

```fidl
library camellia.clipboard;

const MAX_MIME_TYPE_LENGTH uint32 = 255;
const MAX_TYPES uint32 = 16;
/// The largest item: all of one copy's payloads together.
const MAX_ITEM_BYTES uint64 = 16777216; // 16 MiB

/// One representation of what was copied.
type Payload = resource struct {
    /// e.g. `text/plain;charset=utf-8`, `text/html`, `image/png`.
    mime_type string:MAX_MIME_TYPE_LENGTH;
    /// The bytes, `size` of them.
    data fuchsia.mem.Buffer;
};

type ClipboardError = flexible enum {
    /// The caller's view does not have keyboard focus.
    UNAUTHORIZED = 1;
    /// Nothing is on the clipboard, or none of the asked types.
    EMPTY = 2;
    /// The `ViewRef` is not a view handle.
    INVALID_VIEW_REF = 3;
    /// More than `MAX_ITEM_BYTES` or `MAX_TYPES`, or a malformed type.
    INVALID = 4;
};

@discoverable
closed protocol Clipboard {
    /// Copy: replace the clipboard with these representations of one item.
    strict Write(resource struct {
        view_ref fuchsia.ui.views.ViewRef;
        payloads vector<Payload>:MAX_TYPES;
    }) -> () error ClipboardError;

    /// Paste: the first of `accepted` (in the caller's order of preference)
    /// that the clipboard holds. An empty `accepted` means text.
    strict Read(resource struct {
        view_ref fuchsia.ui.views.ViewRef;
        accepted vector<string:MAX_MIME_TYPE_LENGTH>:MAX_TYPES;
    }) -> (Payload) error ClipboardError;

    /// The types on the clipboard, for a paste that chooses (or none).
    strict Types(resource struct {
        view_ref fuchsia.ui.views.ViewRef;
    }) -> (struct {
        mime_types vector<string:MAX_MIME_TYPE_LENGTH>:MAX_TYPES;
    }) error ClipboardError;

    strict Clear(resource struct {
        view_ref fuchsia.ui.views.ViewRef;
    }) -> () error ClipboardError;
};
```

- **Identity.** Each call carries the caller's `ViewRef`; the server takes
  the koid from the handle it received, so a caller cannot name another
  view. No registration step (RFC-0179's `FocusedReaderRegistry`): a call is
  stateless, so a fresh connection costs nothing and a closed one leaves no
  state.
- **Payloads are untrusted VMOs.** A writer's VMO may be hostile: backed by
  a user pager that never supplies its pages (a read would block the
  clipboard, and every app's paste with it), larger or smaller than it
  claims, or resized while read. So `Write`:
  - refuses a VMO that is not plain anonymous memory (`ZX_INFO_VMO`:
    pager-backed, physical, contiguous or discardable is `INVALID`);
  - takes `size` from the `Buffer`, refuses it past the cap, and reads
    exactly that many bytes (`vmo_read`), never mapping the writer's VMO;
  - copies into a VMO the clipboard creates and never writes again (the
    writer's handle is dropped at once).
  `Read` answers with a duplicate of that VMO with reduced rights (read,
  map, get-property; no write, no resize), so readers share it and cannot
  change it. Text is `text/plain;charset=utf-8`; a reader asking for
  `text/plain` gets it.
- **Matching.** Exact MIME essence first, then `text/plain` for any
  `text/plain;charset=...` asked. No conversion between types.
- **Clearing, failing closed.** When `SessionObserver` reports anything but
  *active* (a lock, a logout) the store is dropped. Until the first state
  arrives, and whenever the session state is unknown (the accounts daemon
  gone, its channel closed), the store is dropped and every call refused:
  the clipboard never keeps content it cannot prove the screen is unlocked
  for. The same holds for focus: unknown focus (no answer yet, the WM gone)
  refuses everything.
- **Nothing of the content leaves the store.** No log line, Inspect value or
  error carries a payload or a part of one: only counts, byte totals and
  MIME types.

### 4.4 The app side

`window_clipboard` (fork, `forks/window_clipboard_cosmic`) gains
`src/platform/fuchsia.rs`, transport-free like libcosmic's file chooser
(S3.5): a `ClipboardProvider` whose `read`, `write`, `read_raw`,
`write_data`/`read_data` call a hook (`set_backend`) that
`winit_fuchsia_runtime` installs at bootstrap. Primary-selection calls
answer `None`; the DnD half stays the no-op.

The runtime's `clipboard.rs` implements the hook:
- **On the UI thread, synchronously**: iced's read is synchronous (§2), so
  the backend uses a `ClipboardSynchronousProxy` (a Zircon channel call with
  a deadline, no executor needed) on the calling thread, with a **250 ms
  deadline**: a slow or absent clipboard costs a failed paste, never a hung
  app. One proxy per process, reconnected after an error.
- **Which view**: the app's focused window (the runtime's own record from
  `WatchFocused`, as the file chooser's parent), its `ViewRef` duplicated
  per call. A paste comes from the focused window, so this is the window
  the user acts in.
- **Writes** offer every type `AsMimeTypes::available()` lists, each
  `as_bytes` copied into a VMO; text writes are one `text/plain;charset=utf-8`
  payload.
- **Reads** pass iced's accepted types (`AllowedMimeTypes::allowed()`) in
  its order; text reads ask for `text/plain;charset=utf-8`.

Apps include a shard (`clipboard.shard.cml`, in `user_files.shard.cml`'s
place: every app with user files gets it, and the shell manifests include it
directly) that uses `camellia.clipboard.Clipboard`, optional: an app in a
realm without one gets the no-op behaviour, logged once.

### 4.5 Errors as the user sees them

A refused or failed read is an empty paste; a refused write leaves the
clipboard as it was. Both are logged once per cause in the app (not per
keystroke) and counted in the clipboard's Inspect (`reads`, `writes`,
`refused_unfocused`, `refused_invalid`, `cleared_on_lock`, `bytes`); never the
content (§4.3).

## 5. Order

```
1  FIDL (camellia.clipboard, camellia.window.FocusObserver)
2  camellia_clipboard: store, focus gate, lock clearing; unit + hermetic tests
3  the WM publishes focus (FocusObserver); unit test at the focus seam
4  window_clipboard's Fuchsia platform (fork) + the runtime's backend
5  routes and shards; T4 e2e through the puppet; T3 in the Text Editor
```

## 6. Tests

- **Unit, `camellia_clipboard`:** the focused koid writes and reads; any
  other koid is `UNAUTHORIZED`, and so is everything before the first focus
  answer (0); type matching (exact, `text/plain` charset); caps (`INVALID`
  past 16 MiB or 16 types); a lock empties the store; a write replaces all
  types at once; **a lost session state** (the observer's channel closed)
  empties the store and refuses; **a hostile VMO**: a pager-backed VMO whose
  pager never answers is refused at once (the call returns, the clipboard
  serves the next call), a `Buffer` whose `size` exceeds its VMO is
  `INVALID`; a reader's VMO has no write or resize right; **no content
  escapes**: with a recognisable payload on the clipboard, every log line
  the component emits and its whole Inspect tree are searched for it.
- **Hermetic (`camellia_clipboard_tests`):** the real component with a fake
  `FocusObserver` and `SessionObserver`: two views, focus moves, reads follow
  it; a lock clears; a `ViewRef` that is not a view handle is refused.
- **WM unit:** the focused koid published on focus changes, dialog focus
  and the shell keyboard grab; 0 while the curtain is up.
- **T4 e2e (`camellia_e2e_tests`, in a new file per DEBT12):** two puppets;
  A copies (focused), B pastes after focus moves and reads A's text; A,
  unfocused, cannot read; a large text (1 MiB) round-trips. The puppet gains
  `copy`/`paste` commands through libcosmic's clipboard API.
- **T3:** the Text Editor: type, select all, copy, new tab, paste; the tab
  shows the text (crop). Then lock and unlock: paste gives nothing.
- **Logout audit (U8):** `logout_audit` reads the clipboard's `bytes` gauge:
  0 after a forced logout with text on the clipboard.

## 7. Performance

A paste is one synchronous round trip on the UI thread (a local IPC, far
below a frame); a large paste maps a VMO, no copy through the channel.
The focus check is a comparison with a cached koid.

## 8. Security

- **Accepted v1 risk: focus-only** (RFC-0179's level, decided 2026-11-07).
  A focused app may read the clipboard silently, and may overwrite it at any
  time (the known malware pattern of swapping a copied payment address).
  **Upgrade path**, before third-party apps (P7): reads and writes only
  within ~1 s of a key press or click in that window. The WM sees every
  input; `FocusObserver` would carry the last user activation time beside
  the koid, and the clipboard would check both. No app changes.
- A focus change reaches the clipboard one message after the WM makes it:
  for that instant the window losing focus can still use it. Negligible.
- **A `ViewRef` is the authority.** It proves possession, not ownership:
  whoever holds a view's `ViewRef` can use the clipboard as that view while
  it is focused (RFC-0179 has the same property). So a `ViewRef` is handed
  only where it is needed, and not kept. Who holds an app's today: the app;
  the WM (it embeds the view); the file chooser, only from the request
  until `CreateTransient`, to which it moves it (S3.4; it keeps no copy, and
  that is now a rule, held by a test that the picker's `Ask` is consumed).
  Any new protocol carrying a `ViewRef` (S6's drag-and-drop) must state who
  keeps it and for how long. A `ViewRef` is declared as an event pair, so
  FIDL refuses any other handle type before a message leaves the caller
  (`WRONG_TYPE`, measured in the hermetic test); the server checks the
  object type again before taking the koid.
- The greeter is not routed the clipboard; while the screen is locked
  nothing is focused but the greeter and the clipboard is empty.
- Content is the user's: in memory only, never written to disk, dropped at
  lock and logout (audited, U8).
- Payloads are not validated against their declared type (as RFC-0179): a
  reader must treat them as untrusted input.

## 9. Open questions

1. The DnD half of `window_clipboard` (S6): the same component can hold a
   drag's offer, with the WM deciding the drop target.
2. Files between apps: a path must become something the receiving app can
   open (an S2 document); with S6.

## 10. Progress

- **Step 1 (2026-11-07):** the FIDL (`camellia.clipboard`,
  `camellia.window.FocusObserver`).
- **Step 2 (2026-11-07):** `camellia_clipboard` (`store.rs` pure, `vmo.rs`
  Zircon, `main.rs` FIDL, both feeds reconnecting after a second).
  `camellia_clipboard_tests`: 15 unit cases (the focus gate, failing closed,
  lock and lost-session clearing, type matching, caps, no content in
  `Debug`; a pager-backed VMO refused without a read, a copy-on-write child
  refused, a lying size refused, the reader's copy without write or resize
  rights, the writer's VMO not kept). `camellia_clipboard_integration_tests`:
  7 hermetic cases against fake feeds (reads follow focus, 1 MiB round trip,
  a lock empties it, a lost session feed empties it and refuses until it is
  back, a handle of another type refused by FIDL itself, a hostile VMO
  refused while the clipboard keeps serving, Inspect counts the content and
  never shows it, `bytes` to 0 on a lock). Not yet in the session (step 5).
- **Step 3 (2026-11-07):** the WM serves `FocusObserver`. "Who has the
  keyboard" is now one function, `Curtain::keyboard_owner` (the greeter
  behind the curtain, else a shown launcher, else the focused window), used
  by key routing and the feed alike, so the view that types is the view
  that may paste. Published from `notify_observers` after every message,
  ahead of A18's fingerprint skip (the curtain and the launcher are not in
  the fingerprint). Tests: `curtain` (the owner in each case),
  `window_service` (answer, park, wake on change, forget on disconnect);
  `camellia_wm_tests` 760 pass.
- **Step 4 (2026-11-07):** `window_clipboard`'s Fuchsia platform
  (`src/platform/fuchsia.rs` in the fork, blessed) and the runtime's backend
  (`winit_fuchsia_runtime/src/clipboard.rs`, installed for every start, the
  windowless picker included). The caller is the window that last reported
  focus, else the main window: a shell surface such as the launcher has the
  keyboard without ever being told it is focused. Window `ViewRef`s are kept
  (as duplicates) for the main window and spawned toplevels, and dropped
  when the window goes; popups are never focused. Unit tests: the caller
  choice, views kept and forgotten.
- **Step 5 (2026-11-07):** routes and uses. `camellia_clipboard` is an eager
  static session child; `FocusObserver` from the WM to it alone;
  `SessionObserver` to it; `Clipboard` into the user layer (`#elements`,
  `#files_app`, the picker) and, as a **weak** offer, to the WM, which passes
  it on to `#shell` and `#privileged` without connecting (the clipboard
  depends on the WM's focus feed, so a strong edge would be a cycle). Apps
  get it from `user_files.shard.cml`; Files, the picker, the launcher and
  Settings use it directly; the greeter does not.

**Acceptance.** By hand on FEMU, then as T3:
- `edit_clipboard`: text typed, selected and copied in the Text Editor (the
  clipboard's `bytes` gauge reads its length) pastes into a new tab.
- `launcher_paste`: text copied in the Text Editor pastes into the
  launcher's search field, another component (the cross-app acceptance).
- `clipboard_lock`: Mod+Escape empties the clipboard (`bytes` 0); after
  unlocking with the passphrase a paste gives nothing.
- `logout_audit` reads the clipboard's `bytes` after a forced logout (0).

The design's T4 case (two puppets, an unfocused read refused) is covered
instead by the hermetic tests against fake feeds (reads follow focus, the
unfocused view refused) plus `launcher_paste` on the real session; the
puppet would need a clipboard route and commands for no new evidence.

`run_all.py`: GREEN, 48/48 unit and e2e packages (the two clipboard packages
new), 66 goldens.

**Found.**
- A `ViewRef` of the wrong handle type cannot even be sent: FIDL refuses it
  in the caller (`WRONG_TYPE`). The server's own check stays as the second
  line.
- Key routing and focus were two answers before (the curtain and the
  launcher were folded in at the keyboard only); `Curtain::keyboard_owner`
  is now the one answer, so the view that types is the view that may paste.
- The clipboard's counters are cumulative for the component's life, so a
  scenario can only assert on `bytes` (state), not on `reads`.

**Not yet.** Drag-and-drop (S6); files between apps (S6); the
user-activation gate before third-party apps (P7, §8).

**Follow-up (2026-11-07): pasting into Files.** Found while starting S6:
cosmic-files asks for up to 18 MIME types (images) and lists X11 target
names among them (`UTF8_STRING`, `STRING`, `TEXT`). The accepted list had
the 16-type limit of a copy's representations, so the call failed to
encode, and a name that is not a MIME type failed the whole read. Now a
paste may ask for `MAX_ACCEPTED` (64) types, the runtime keeps an app's
first 64, and a non-MIME name is skipped. Tests: a store case and a hermetic
case with 18 image types and the X11 names reading text. On FEMU, text
copied in the Text Editor pasted into Files' Music folder becomes
"Pasted Text.txt" with that text.

