# S6d: drag-and-drop across apps

Status: **done** (2026-11-08; close-out §10). Builds on S6c (in-window drag-and-drop,
s6_trash_recents_dnd.md section 4.3), B36 (the clipboard,
b36_clipboard.md) and S2/S4 (Open With).

## 1. Goals and non-goals

Goals:
- A drag that starts in one window can end in any window: the WM owns the
  pointer for the whole drag, draws the drag icon, and tells the window under
  the pointer what is over it.
- **Files dropped on another app open in it** (Open With). Text and other
  data dropped on another app arrive as data.
- Every drag, even one inside its own window, follows one model. Data that
  stays in its own process never leaves it.

Non-goals:
- The drop position inside an app for files (insert an image where it
  lands). A file drop opens the files in the app, as a double-click does.
- Dropping on shell surfaces: an app's icon in the dock (a natural
  follow-up: Open With that app), the panel, or the desktop.
- Drag-and-drop to or from the greeter (never), or while the curtain is up.
- A drag icon the source animates.

## 2. How other systems do it

- **macOS.** Every drag is a window-server session (`NSDraggingSession`),
  even inside one view. The source supplies the drag image; the system adds
  a count badge. A Finder drag carries file URLs, not bytes: the target
  decides (TextEdit opens, Preview shows, Mail attaches, Photos imports). A
  sandboxed target gets access to exactly the dropped files with the drop;
  no separate grant step. A drop on an app's Dock icon is Open With.
- **Wayland.** `wl_data_device.start_drag` needs the press's serial (a drag
  only from a real press); the compositor owns the pointer, the source
  supplies an icon surface, and the target gets enter / motion / leave / drop
  and reads the data through a pipe from the source. An internal drag (no
  data source) still goes through the compositor. Files are `file://` paths;
  a Flatpak target gets them exported by the document portal.

Camellia takes both: the WM owns every drag (Wayland, macOS), a file drop is
the file itself given to the target app (macOS; our S2 document is the
portal's export), and data is copied once into the clipboard under B36's
rules (no source-to-target pipe).

## 3. Decisions (2026-11-08)

| Question | Decision |
|---|---|
| Where data lives during a drag | The clipboard's **drag slot**, separate from the clipboard; only the view the drop lands on may read it, once |
| Files dropped on another app | **Open With that app**: the WM reports the app, Files calls `OpenWith(paths, app)`; no bytes copied, no new grant |
| What can cross apps in S6d | Text, other data, and files (as Open With) |
| Drag icon | The source's image (libcosmic renders one; Files' is the file's type icon), size-capped, drawn by the WM; a WM type glyph (text, image, file, several with a count) when the source sends none |
| Drags inside one window | The WM tracks every drag; over the source's own window it sends the events back and the data never leaves the process. S6c's local tracking is the fallback when the WM is gone |

## 4. Design

### 4.1 The model

A drag has one **source** window, a **kind** (data or files) and the WM's
**grab**:

```
press in window S, toolkit decides "drag" (threshold)
  runtime(S): Clipboard.OfferDrag(...)           data only, before StartDrag
  runtime(S): WindowSelf.StartDrag(...)  ------> WM: grab = Drag, cursor + icon
pointer moves                                    WM hit-tests windows
  WM -> runtime(T): DragTarget.Enter / Motion / Leave   (T may be S)
release
  over T accepting:  DragTarget.Drop -> runtime(T) reads the data
                     (its own if T == S, else Clipboard.ReadDrop)
  files over app A:  StartDrag answers DROPPED_ON_APP(A) -> Files: OpenWith
  elsewhere / Esc:   StartDrag answers CANCELLED
```

### 4.2 `camellia.window` (no new library)

On `WindowSelf`, two methods, and one protocol served by the runtime:

```
/// Begins a drag from the caller's window. Refused (answers REFUSED) unless
/// the window has the pointer pressed now: a drag needs a press, as
/// Wayland's serial. Answers when the drag ends.
StartDrag(resource table {
    view_ref_koid uint64;
    kind DragKind;                       DATA | FILES
    mime_types vector<string>:16;        what the offer has (FILES: each file's type)
    actions DragActions;                 COPY | MOVE (bits)
    count uint32;                        items (the glyph's badge)
    icon DragIcon;                       optional: BGRA image, <= 256x256 px, hotspot
}) -> (DragOutcome);                     CANCELLED | REFUSED | DROPPED_HERE(action)
                                         | DROPPED_ON_WINDOW(action) | DROPPED_ON_APP(app_id)

/// Registers the window as a drop target: the WM calls `target` while a
/// drag is over it. One per window, given once (the runtime does it at
/// window creation).
RegisterDragTarget(resource struct {
    view_ref_koid uint64;
    target client_end:DragTarget;
});

protocol DragTarget {
    /// The drag came over the window (logical coordinates in the window).
    /// The answer says whether a drop there would be taken, and how; the WM
    /// shows it (icon state) and uses it for the drop.
    Enter(struct { x, y float64; kind; mime_types; actions; same_app bool })
        -> (DragAcceptance);             { accepted bool; action }
    /// Coalesced: the WM sends the next only after the previous answer.
    Motion(struct { x, y }) -> (DragAcceptance);
    Leave();
    /// The drop. The target reads the data (its own, or Clipboard.ReadDrop)
    /// before answering, so the drag ends only when the data has moved.
    Drop(struct { x, y }) -> (struct { taken bool });
};
```

`DragActions` and the acceptance mirror `dnd::DndAction`. Two FIDL
additions to one library: inside the protocol budget.

### 4.3 The WM

- **The grab.** `grabs.rs` gains `Grab::Drag { source, kind, ... }`, the
  same state machine as move and resize: started only if the source window
  is the press-latch target and a button is down (`pointer.rs` already
  latches press-drags); every pointer event then goes to the drag, never
  injected into a client (the WM already owns pointer delivery). A pure
  `drag.rs` in `src/layout/` holds the target logic (which window, enter /
  leave pairs, coalescing, outcome), unit-tested off device.
- **Targets.** The topmost window under the pointer (A7 bands, as clicks
  resolve), its `DragTarget` if registered. Shell surfaces, popups and the
  desktop are not targets in S6d. While the curtain is up there are no
  drags (`Curtain` answers, as for keys).
- **File drags over another app** (`kind = FILES`, target's app is not the
  source's): no `DragTarget` call. The window is accepted if its app is in
  the drag's `accepting_apps`, which Files computes from the app library (the
  same answer as its Open With list; the WM holds no library). It is a hint
  for the icon only: the drop is Open With, which the app host checks. The
  drop answers `DROPPED_ON_APP(app_id)`. Feedback is the icon's state
  (dimmed when a drop would not be taken), for data and files alike; no ring
  change.
- **Escape** (the WM's interposer) cancels; so does a source window
  closing. A watchdog-style timeout on `DragTarget` answers (250 ms): a slow
  target is treated as not accepting, never blocks the WM.
- **The icon.** Overlay band, beside the cursor's hotspot: the source's
  image as one Flatland image, moved by `SetTranslation` with the cursor
  (composite, don't repaint), dimmed when not accepted (a filled-rect veil,
  not group opacity); else a type glyph transcribed into tiny-skia geometry
  like the control glyphs: text (`text/*`), image (`image/*`), file
  (anything else, and files), with a count chip when `count > 1`. Rasterized
  once per drag.
- **Telling the clipboard.** `FocusObserver` gains
  `WatchDrop() -> (view_koid, drag_id)`: at a data drop, the view that may
  read the drag slot, once. Routed to the clipboard alone, as today.

### 4.4 The clipboard's drag slot (`camellia.clipboard`)

```
OfferDrag(view_ref, payloads) -> () error    the source's offer, at drag start
ReadDrop(view_ref, accepted) -> (mime, Buffer) error   the drop target, once
```

- `OfferDrag` takes B36's checks (hostile VMOs refused, sizes, types; the
  caller must be the keyboard owner -- the source window has just been
  pressed, so it is) and replaces any older offer. It never touches the
  clipboard proper.
- `ReadDrop` succeeds only for the view the WM named in `WatchDrop`, once;
  the slot empties then, at the next `OfferDrag`, or when the session is not
  active. Inspect: `drag_bytes`, `drops`, `refused_not_target`.
- No offer is made for `FILES` (the paths stay in Files) or when the source
  is also the target (the runtime knows: `same_app`).

### 4.5 The runtime and the window_clipboard platform

- **Source.** `start_dnd` (S6c) now calls `StartDrag` on the worker; for
  `DATA` it first offers the bytes. The icon is the toolkit's `Icon::Buffer`
  (iced renders the drag widget to a buffer), scaled down to the cap. The
  outcome becomes `Source(Dropped / Finished)` or `Cancelled`; for
  `DROPPED_ON_APP` the platform hands the app id to a new hook the app can
  install (`fuchsia::set_file_drop_hook`); Files' hook calls Open With.
- **Target.** The runtime serves `DragTarget` per window: `Enter` /
  `Motion` / `Leave` become the S6c `Offer` events through the same provider
  (the destination rectangles decide acceptance, as now); `Drop` sends
  `Drop` then `Data`, taking the bytes from the in-process offer when the
  drag is the app's own, else from `ReadDrop`.
- **Pointer.** While the WM's grab lasts no pointer events reach the
  window; S6c's local routing stays, used only when `StartDrag` cannot be
  sent (the WM gone, H7).
- **Kind.** The platform marks a drag `FILES` when its offer is a
  `text/uri-list` of `file:///files/...` paths from an app that holds Open
  With (the hook installed): today, Files only.

### 4.6 Files

- Its drags are `FILES` with each file's type (`camellia_mime`) and count;
  dropped on another app, its hook calls `OpenWith(paths, app_id)` (as its
  Open With menu); a refusal (`NO_HANDLER`) is logged and shown as its
  usual operation error.
- Inside Files nothing changes: the WM sends the events back
  (`same_app`), the drop moves or copies locally (S6c).

## 5. Order

1. FIDL (`camellia.window`, `camellia.clipboard`), blessed nothing outside.
2. The WM: pure `drag.rs` + grab, icon, `DragTarget` calls, `WatchDrop`.
3. The clipboard's slot.
4. The runtime and the window_clipboard platform (source and target),
   with S6c's path as the fallback; libcosmic unchanged.
5. Files' file-drop hook.
6. Tests, QA, close-out.

## 6. Tests

- **Unit (WM, `drag.rs`):** enter / leave pairs across windows and bands,
  coalesced motion, a target that never answers, Escape, the source window
  closing, file drags accepted by the library, the curtain refusing, no drag
  without a press.
- **Unit (clipboard):** the slot (offer, only the named view reads, once,
  emptied by a lock), hostile offers.
- **Hermetic (clipboard):** `ReadDrop` by the named view and refused for
  any other, with a fake `WatchDrop` feed.
- **T3:**
  - `drag_file_to_editor`: drag a `.txt` from Files onto the Text Editor:
    it opens in a tab (acceptance for files).
  - `drag_text_between_apps`: drag selected text from a text field in one
    app into a text field in another (libcosmic's text input is a source and
    a target; the apps are chosen in implementation).
  - `files_drag` (S6c) passes unchanged, now through the WM.
  - `drag_icon`: a slowed capture mid-drag shows the icon by the cursor.
- **T4 e2e:** none (DEBT12's trigger would apply); the WM's logic is
  unit-tested and the paths are T3.

## 7. Performance

One two-way call per pointer frame to the window under the drag, coalesced
(at most one outstanding); the icon is rasterized once and moved by a
translation. Data crosses once (source to clipboard to target), capped by
B36's limits; files cross not at all.

## 8. Security

- A drag needs a real press in the source window (the WM checks), so a
  background app cannot start one.
- Drag data is readable by one view, the drop's, once (the WM names it to
  the clipboard; the clipboard checks the `ViewRef`), and is dropped with
  the session. B36's VMO rules apply.
- Files reach another app only through Open With, which only Files holds:
  dropping is the same grant as double-clicking, decided by the user's hand.
- The icon is untrusted pixels: size-capped, shown in the overlay band only
  for the drag's life, never above the curtain.
- No drag reaches or leaves the greeter.

## 9. Open questions

1. Settled on device (§10): Files' drags carry no image of their own (its
   rows render as a surface, not a buffer), so the window manager draws the
   file glyph; that reads well.

## 10. Close-out (2026-11-08)

Built as designed, with the changes below. `run_all.py` result in the
commit.

**What landed.**
- `camellia.window`: `StartDrag` (answers with the outcome),
  `RegisterDragTarget`, `DragTarget`, `FocusObserver.WatchDrop`; the hint
  `accepting_apps` on `StartDrag` (below). `camellia.clipboard`:
  `OfferDrag`, `ReadDrop`.
- The WM: `layout/drag.rs` (pure: targets, enter and leave pairs, one call
  in flight per target with motion coalesced, generations for stale
  answers, the release), `drag_session.rs` (the grab from a real press,
  `DragTarget` calls off the loop with deadlines, the clipboard's grant
  acknowledged by its next `WatchDrop` before the target's `Drop`),
  `drag_icon.rs` (one envelope; the source's image or a type glyph; faded
  when a drop would not be taken), Escape and a closing window cancel, no
  drag behind the curtain (`Curtain::allows_drag`). Inspect
  `input/drags_dropped_total`, `drags_cancelled_total`.
- The clipboard's drag slot: offered by the keyboard owner, granted to one
  view by the WM, read once, emptied with the session.
- The runtime's `dnd.rs` and the `window_clipboard` platform: drags go to
  the WM (the S6c in-window path is the fallback when it is gone), every
  window serves a `DragTarget`, a drop from another app is read from the
  slot. Files installs `set_file_drops` (Open With, and the hint).
- libcosmic's text input is a drag source and target on Fuchsia (its
  drag-and-drop gates were Wayland-only).

**Changed from the design.**
- The WM holds no app library: Files sends the apps that open the files
  (`accepting_apps`), a hint for the icon; the drop is Open With, which the
  app host checks. Feedback is the icon's state, not a ring.
- A release over a window the drag talks to always sends `Drop`; the target
  decides at the drop's own point. Found on FEMU: the answer for the point of
  release was routinely still in flight, so a decision on the last answer
  refused drops that the target would take.
- X11 target names (`UTF8_STRING`, `STRING`, `TEXT`) are not offered:
  the clipboard takes MIME types only, and refused a whole offer that had
  them.

**Found.**
- `wm-ctl`'s `drag` moved 40 ms after its press, against T1's rule that a
  press on a client needs a frame first; an app started the drag only
  sometimes. It now waits 150 ms after the press. This is the likely cause of
  `files_drag`'s one unexplained failure in S6's full run.
- The harness runs without the panel and at scale 1.0, so coordinates
  measured by hand do not carry over; the scenarios use window marks.
- Opening a dropped file took the editor out of its snapped half. Not the
  drag, not the WM: libcosmic un-minimizes the main window on every
  activation (an Open With document, a second launch), which on Wayland does
  nothing to a window that is not minimized, and the runtime turned every
  un-minimize into a request for NORMAL. Fixed in the runtime
  (2026-11-08): an un-minimize asks for NORMAL only when the window manager
  last reported the window minimized (`input::unminimize_request`, unit
  test); `drag_file_to_editor` checks the editor is still snapped. Every
  activation path benefits (Open With, a second launch, notifications).

**Tests.** Unit: `layout::drag` (eight cases), the drag icon's glyphs, the
curtain's rule, the clipboard store's slot (four cases), the runtime's MIME
filter, `wm-ctl`'s settled press. Hermetic: the clipboard's `ReadDrop` by
the named view alone. T3: `drag_file_to_editor`, `drag_text_between_apps`,
and `files_drag` (now through the WM). The icon was checked by hand mid-drag
(a held drag cannot be captured by the harness: its input tool releases
everything when it exits); the harness gained `activate`.

**Not yet.** Drops on the dock (Open With that app), the panel or the
desktop; the drop position for files; a drag icon the source animates.
