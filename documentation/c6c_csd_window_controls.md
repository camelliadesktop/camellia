# C6c — Wiring a client-decorated window's own minimize and maximize buttons

Task: the third C6 follow-on, after [C6a](c6a_moving_csd_windows.md) (move and
resize) and C6b (grab mode). Depends: C6 (CSD suppression), E0 (`WindowSelf`,
`RequestState`), C6a (the `FuchsiaCallbacks` seam). Unblocks nothing; finishes
making a libcosmic application usable with a mouse.

## 1. Goals & Non-Goals

**Goals**

- The **minimize** and **maximize** buttons a libcosmic app draws in its own
  headerbar do what they say, through the same window-manager verbs the WM's own
  titlebar buttons and `Mod+Up` / `Mod+Down` already drive.
- **Maximize is a toggle**, not a one-way trip: pressing it on a maximized
  window restores it.
- An application can **learn its own window state**, because it cannot draw a
  correct maximize/restore affordance without knowing it.

**Non-Goals**

- No new *policy*. `RequestState` already exists and is already advisory; C6c
  adds no way for a client to do something it could not ask for.
- Not the close button. `Window::close` on Fuchsia is the runtime exiting its
  own process, which already works; the interesting half is state.
- No fullscreen button (libcosmic's headerbar does not draw one) and no
  `SNAPPED` (window-manager policy, refused by E0 by construction).

## 2. The problem, precisely

C6 removed the WM titlebar from a CSD window and gave the strip's pixels back to
the app, so the buttons on screen are **the app's**. Their chain already exists
and terminates in two stubs:

```
header_bar minimize  -> Action::Minimize -> core().minimize(None)
   -> iced_runtime::window::minimize(id, true)
   -> Window::set_minimized(true)        winit-fuchsia/src/window.rs:202  {}

header_bar maximize  -> Action::Maximize -> core().toggle_maximize(None)
   -> iced_runtime::window::toggle_maximize(id)
   -> iced_winit: window.raw.set_maximized(!window.raw.is_maximized())
   -> Window::set_maximized(true)        winit-fuchsia/src/window.rs:210  {}
```

Two empty bodies, so both buttons are inert — the same shape as C6a's
`drag_window`, and found the same way.

**The trap is in the third line of the second chain.** iced implements
"toggle" as `set_maximized(!is_maximized())`, and `is_maximized()` on Fuchsia
returns a hard-coded `false`. Wiring only the setter would therefore give a
maximize button that maximizes an already-maximized window forever and can never
restore it. **A truthful `is_maximized()` is not polish here; it is half the
feature** — and it cannot be answered locally, because the window manager
decides window state: `Mod+Up`, a WM titlebar button, E0's
`WindowManager.Minimize` from a future dock, and a drag-to-top snap all change
it behind the app's back.

## 3. Architecture — one new hanging get, and two call sites

```
app clicks its own minimize/maximize button
  |
  v winit Window::set_minimized / set_maximized       (implemented here)
  v FuchsiaCallbacks::set_minimized / set_maximized   (new, C1b/C6a's seam)
  v winit_fuchsia_runtime  Message::RequestWindowState(state)
  v camellia.window/WindowSelf.RequestState(koid, state)   (E0, unchanged)
  v wm.rs::handle_request_state -> self_requests::decide_request_state
        Minimize / Maximize / Restore -- the same verbs Mod+Up drives

window state changes, for ANY reason
  |
  v wm.rs::notify_observers -> observers.publish_state(...)
  v WindowSelf.WatchState(koid) -> WindowState        (new hanging get)
  v runtime task -> winit_fuchsia::inject_window_state(koid, ...)
  v WindowState atomics -> Window::is_maximized() / is_minimized()
```

The **request** direction is entirely existing machinery: two stubs filled in,
two messages, one `RequestState` call. The **report** direction is the new part,
and it is one hanging get built exactly like E0's `WatchFocused`, for the same
reason: a Camellia child view is never the resting focus leaf and is never told
anything by Scenic, so `WindowSelf` is an application's only channel for facts
about its own window.

## 4. Design decisions

1. **Report state, do not mirror it optimistically.** The client could assume
   its request was honoured and flip a local flag. That is wrong twice over:
   `RequestState` is advisory and may be declined (E0 §5 — an active grab
   declines every state change), and the WM changes state on its own constantly.
   An optimistic mirror desynchronises on the first `Mod+Up`, and a
   desynchronised toggle is worse than an inert button, because it is
   intermittent.
2. **One `WatchState` per connection, keyed by koid**, exactly like
   `WatchFocused` — same `HangingGet`, same double-call penalty (close the
   channel), same unknown-koid rejection. No new hanging-get machinery.
3. **The wire type is E0's existing `WindowState` enum**, not a pair of bools.
   The states already exist and the WM already computes them; collapsing to two
   booleans at the FIDL boundary would throw away what the next client (a dock,
   a taskbar) wants. Winit's two-boolean view is a winit detail, so the collapse
   belongs in the runtime.
4. **`SNAPPED` and `FULLSCREEN` collapse to "maximized" for winit.** Both mean
   "not at its natural size", so a restore affordance is the correct thing to
   draw, and pressing it sends `NORMAL` — which is what A6 already does for a
   snapped window.
5. **No new capability, no new protocol, no policy change.** Everything a client
   can do after C6c, it could already ask for in E0.

## 5. Performance

One extra parked FIDL responder per CSD window, and one reply per **state
change** — not per frame, not per input event. `publish_state` runs in
`notify_observers` beside the two existing publishes and is skipped when nothing
is watching. The runtime's watch task is idle between changes. Zero raster.

## 6. Automated testing instructions

Unit (`--test-filter watch_state` / `--test-filter window_state`):

1. **The hanging get behaves like `WatchFocused`**: first call answers
   immediately, second parks, a state change wakes it, an unknown koid is
   rejected, two concurrent calls on one connection close it.
2. **Only the watcher's own window wakes it**: a state change on window B must
   not wake A's watcher.
3. **The toggle round-trip** through the runtime's collapse:
   `NORMAL -> MAXIMIZED -> NORMAL`, so iced's `!is_maximized()` implementation
   is pinned by a test rather than by this document.
4. **`SNAPPED` and `FULLSCREEN` collapse to maximized** (decision 4).

On-FEMU QA (needs a mouse; nothing here is scriptable):

- `cosmic_gallery_app`: click its own **minimize**; the window parks.
  `Mod+Shift+M` brings it back.
- Click its own **maximize**; it fills the work area. Click again; it restores.
  That second click is the entire point of the report direction.
- `Mod+Up` on the same window, *then* click its maximize button: it **restores**,
  proving the app learned about a change it did not initiate.
- The WM's own SSD controls on an iced app still behave (C2 regression).
- `chrome_bytes_written_total` moves only by the re-rasters a state change
  legitimately causes.

## 7. Files

FIDL: `fidl/camellia.window/window.fidl` (+1 method).
WM: `window_service.rs` (the `WatchState` arm, `Observers::watch_state` /
`publish_state`), `wm.rs` (the message, the dispatch, one line in
`notify_observers`).
Forks: `winit_cosmic/winit-fuchsia` (two callbacks, two implemented setters,
truthful `is_maximized`/`is_minimized`, `inject_window_state`),
`winit_fuchsia_runtime` (two messages, the `RequestState` call, the watch task).
No `Cargo.toml` change, so no `update-rustc-third-party` gates.

---

# 8. Close-out (2026-08-28) — built, tested, QA'd on FEMU

Landed as designed. `fx test camellia_wm_tests`: **386 passed**;
`winit_fuchsia_runtime_tests` green (2 new).

## 8.1 Verified on device

| clause | result |
|---|---|
| The app's own **minimize** button parks the window | ✅ |
| `Mod+Shift+M` brings it back | ✅ |
| The app's own **maximize** button fills the work area | ✅ |
| Clicking it **again restores** | ✅ — the report direction, and the whole reason `WatchState` exists |
| `Mod+Up`, *then* the app's button → **restores** | ✅ the app learned about a change it did not initiate |
| SSD windows unaffected | ✅ |
| The minimize button **animates** | ✅ re-verified after the §8.2 fix |

The third row is the one that would have failed with an optimistic client-side
mirror, and the fifth is the one that would have failed with *any* design that
lets the client track its own state: the WM changed it, the client was told.

## 8.2 The defect QA found: a verb with two implementations

The app's minimize button worked but **did not animate**, while the WM's own
titlebar control, `Mod+Down` and E0's `WindowManager.Minimize` all did.

`handle_request_state`'s `Minimize` arm called `model.minimize` directly, and
D2's `TransitionKind::Minimizing` is started by `minimize_tile` — so
`RequestState` was the one minimize path that skipped it. The arm now
**delegates to `minimize_tile`** rather than repeating two of its three steps.

Operator-confirmed on a second pass: the app's own minimize button now shrinks
and fades exactly as `Mod+Down` does, which closes the last open clause of §6.

The `Restore` arm had the mirror-image gap and is fixed with it: un-minimizing
through `RequestState` now starts D2's `Restoring` transition, with the same
before-`finish_state_change` ordering `action_restore_last` records (that
function lays out *and presents*, so a transition started afterwards shows one
frame of the finished state first). Returning from maximized or snapped still
does not animate — that is D3/D4's territory, not D2's.

**This is the same shape as C6a's restore-under-cursor bug**: a verb reachable
three ways, with one caller carrying an extra step the others did not. Both were
invisible to tests, because the model ends in the right state either way — what
differs is only the frames in between, which is exactly what D2's close-out
warned about ("budget a slowed-down hand pass into every D-epic acceptance").
The rule worth keeping: **when a request path and a UI path drive the same verb,
the request path must call the UI path's function, not repeat its body.**

## 8.3 Left open

- **Fullscreen** has no headerbar button in libcosmic, so nothing drives it;
  `RequestState(FULLSCREEN)` already works for a client that asks.
- **Double-click the headerbar to maximize** (C6a §9) is now genuinely one call
  site: libcosmic emits `on_double_click`, and `toggle_maximize` already works
  end to end.
- **A dock** reading `WatchState` per window is E3's, and gets it free — the
  wire type kept the real state rather than winit's two booleans (decision 3).
