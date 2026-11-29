# SEC2: a window is acted on only by whoever holds its `ViewRef`

Status: **done** (2026-11-25); close-out in §8. Found while designing E6, which adds
shell-surface properties to the same protocol; lands before it, on its own,
with the curtain's z-order fix (§5).

## 1. The gap

`camellia.window.WindowSelf` reaches every application. 18 of its 19
methods name their subject by **koid** -- a number the caller supplies --
and the window manager acts on whatever koid it is given:

| Method | What another app could do to your window |
|---|---|
| `DismissSelf` | close it, skipping its "unsaved changes?" question |
| `SetTitle`, `SetDecorations` | retitle it (a counterfeit prompt), strip its frame |
| `CreatePopup`, `CreateToplevel` (parent) | hang a popup or child window off it |
| `ActivateSelf`, `RequestState` | steal focus while you type; minimise, maximise, fullscreen it |
| `StartMove`, `StartResize` | move or resize it (from a real press of its own) |
| `WatchFocused`, `WatchState`, `WatchCloseRequested`, `WatchScale` | watch it |
| `CancelClose` | keep it open after you asked it to close |
| `SetShellSize`, `WatchShellVisible` | resize the panel or dock; watch the launcher |
| `StartDrag`, `RegisterDragTarget` | drag as it; receive its drops |

Koids are allocated in sequence, so a guess is cheap. Nothing on the wire
proves the caller owns the view it names.

`CreateTransient` (S3.3) already took the parent's `ViewRef` itself:
"holding a duplicate is the authority". SEC2 makes that the rule for every
method.

## 2. The fix

Every `view_ref_koid uint64` (and `parent_view_ref_koid`) becomes the
`fuchsia.ui.views.ViewRef` it named (`view_ref`, `parent`); each request
struct becomes a `resource struct`. The window manager derives the koid from
the handle (`zx_object_get_info` on it) and acts exactly as before -- the
rest of the WM still works in koids.

**Why a handle is proof.** A handle's koid names the kernel object the
handle refers to; a caller can only send handles it holds. So a request
names a view only if its sender holds that view's `ViewRef`: its owner (who
made the `ViewRefPair`), or someone the owner gave a duplicate to on
purpose (the parent that embeds it, the file chooser an app hands its
window to, the clipboard). No other app holds one.

A handle of any other type cannot even be sent: the bindings declare the
`ViewRef`'s handle type and the kernel refuses the channel write
(`WRONG_TYPE`; found in testing). The window manager checks again (an event
pair, or the connection is closed, logged) for a caller writing the channel
by hand.

### 2.1 Runtime

`winit_fuchsia_runtime` gains `views.rs`, the process's own views -- the
registry `clipboard.rs` kept for B36, made the runtime's: each view's
`ViewRef` (a duplicate) by koid, registered where the view is made
(`flatland.rs`, which creates the `ViewRefPair`), so it exists before any
call can need it, and forgotten when the window goes. Every call site asks
`views::view_ref(koid)` for a fresh duplicate and sends it; a koid this
process does not own has no `ViewRef`, so the call is not sent (logged).
The clipboard reads the same registry.

`iced_fuchsia` (the bring-up runtime) and `camellia_play` hold their own
view's `ViewRef` and send a duplicate.

### 2.2 Compatibility

A wire change to strict methods: an application built before SEC2 fails
to decode against a window manager after it, and loses `WindowSelf`.
Every Camellia application is built from this tree and shipped with the
image or from the same repository at the same version, so none can be
older than its window manager; an operator-pushed older package would be.
Accepted for the alpha channel (P8 defers channels); no shim.

## 3. API

```fidl
strict DismissSelf(resource struct { view_ref fuchsia.ui.views.ViewRef; }) -> ();
strict CreatePopup(resource struct {
    parent fuchsia.ui.views.ViewRef;
    positioner Positioner;
    popup server_end:Popup;
}) -> (...) error ...;
// ... and likewise for the other sixteen; StartDrag's table field 1 becomes
// `view_ref fuchsia.ui.views.ViewRef`.
```

`WindowManager` (shell only) is unchanged: its callers are the shell and
act on windows by id, by design.

## 4. Performance

One `ViewRef` duplicate per call (a `zx_handle_duplicate`) and one
`zx_object_get_info` per request in the window manager. The hot paths
(input, presents) do not use `WindowSelf`; the busiest callers are the
hanging gets, one call per change.

## 5. The curtain: nothing above the greeter

While the curtain is up, its opaque fill is placed immediately below the
greeter in the attach order (`curtain::fill_slot`). Nothing put the greeter
*last*: within the overlay band, order is `shell_order`, and
`relaunch_shell_fleet` -- at every login and logout -- stops and relaunches
every surface but the greeter, re-appending them **after** it. So after the
first logout an overlay surface sits above the lock screen. Invisible today
(the launcher, the only other overlay, is transparent and off-screen while
hidden); E6's on-screen display would have drawn over the lock screen.

Fix: `shell_band_transforms` puts the greeter last, always (a stable
partition; the band sort is stable), so it is the topmost shell surface,
its popups follow it, and the fill is directly beneath it. Stated as one
pure function in `curtain.rs` (`greeter_last`) with a unit test, and a test
of `attach_order` over the result: with any overlay surface listed after
the greeter, the greeter is still last.

## 6. Security threat model

- **After**: a `WindowSelf` call acts only on a view whose `ViewRef` the
  caller holds. An app can still act on its own windows (that is the
  protocol) and on views it was handed on purpose.
- `ViewRef`s are not broadcast: Scenic and the embedding parent hold each
  view's; the WM's observers (`FocusObserver`, `WatchWindows`) hand out
  koids, never `ViewRef`s; the clipboard keeps the ones it is sent and
  forwards none. Holding one is therefore delegation, never ambient.
- **Out of scope**: the privileged `WindowManager` (shell only, by
  routing); `RegisterHostedSurface` (on `WindowManager`).

## 7. Tests

- WM (`window_service.rs`): every request through the pump arrives keyed by
  the koid of the `ViewRef` it carried (a `ViewRefPair`'s, compared with
  `view_ref_koid`); a handle that is not an event pair cannot be sent at all
  (the bindings and the kernel refuse the write, `WRONG_TYPE`) and is
  refused by `view_ref_koid` if written by hand.
- Runtime (`views.rs`): a registered view is named by duplicates until
  forgotten; a view the process never made has no `ViewRef`.
- `curtain.rs`: `nothing_is_ever_above_the_greeter` -- `greeter_last` after
  a relaunch order, and through `attach_order` the greeter is last with the
  fill directly beneath it.
- `run_all.py`: every scenario exercises the converted calls (titles,
  moves and resizes, popups and menus, drags and drops, close
  negotiation, focus, scale, the launcher's visibility, the dock's size).

The hermetic "second client" case first planned here is not writable: a
client holding only another window's koid cannot build a `WindowSelf`
call at all -- the type is a handle it does not have -- and one sending its
own `ViewRef` names its own window, which the pump test above pins.

## 8. Close-out (2026-11-25)

As designed: all 18 `WindowSelf` methods and
`WindowGeometryRegistry.RegisterPreferredGeometry` name their view by
`ViewRef`; the WM derives the koid at the request pump
(`window_service::view_ref_koid`; `StartDrag`'s table in `drag_session.rs`)
and nothing behind it changed. The runtime's `views.rs` replaced the
clipboard's registry, registering each view where `flatland.rs` makes it
(the clipboard registered after `WindowRuntime::new`, whose pumps could
already have called). `camellia_play` and `iced_fuchsia` send their own.
The greeter is the last shell surface (`curtain::greeter_last`).

Found: the kernel already refuses a handle of the wrong type on a typed
FIDL channel (`WRONG_TYPE` at the write), so the WM's own type check is a
second line, not the first.

## 9. SEC2b: hosted views by `ViewRef` too (2026-11-25)

An audit of every Camellia protocol for a view or window named by a
number, after SEC2:

| Protocol | Reaches | Names views by |
|---|---|---|
| `WindowSelf`, `WindowGeometryRegistry` | every app | `ViewRef` (SEC2) |
| `camellia.clipboard` | apps, shell, Settings | `ViewRef` (B36) |
| `camellia.files.FileChooser` | apps | the parent's `ViewRef` (S3.4) |
| `WindowManager` (`Activate`, `Close`, `Minimize`, ...) | the shell, the accounts daemon, the supervisor, the shell probe | window **ids**, by design: the shell acts on any window |
| `WindowManager.RegisterHostedSurface` / `UnregisterHostedSurface` | the same | **caller-supplied koids** -- fixed here |
| `AppActivator` | the app host | app id |
| outputs: `WindowInfo.id`, `transient_for`, `window_id`, `FocusObserver`'s koids, `WatchDrop`'s | -- | numbers the WM tells, never acts on |

The hosted-view pair was the last place a caller named a view by a number:
only shell surfaces reach it, and they can already close any window, so it
was no escalation -- but it broke SEC2's rule, and a buggy or compromised
shell surface could claim to host a view it did not hold. Both now take
`ViewRef`s (`view_ref`, `host`); the WM derives the koids at its pump, as
for `WindowSelf`. The panel's runtime keeps each applet's `ViewRef` (a
duplicate of what `ChildViewWatcher.GetViewRef` gave, which the pointer
injector consumes) in its registry entry, and sends its own window's from
`views.rs`. Test: `hosted_surfaces_are_named_by_view_ref` (both koids at
the message loop are the handles'); on device, `toast`, the clock's
calendar and the F0 applet scenarios anchor popups to hosted views.
