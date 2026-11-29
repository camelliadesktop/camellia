# C6a — Moving and resizing a client-decorated window

Task: the follow-on to [c6_csd_detection.md](c6_csd_detection.md). Depends: C6,
G4/G4.2 (the pointer interposer), A1 (interactive grabs), E0 (`WindowSelf`).
Feeds D2/D4 nothing; unblocks every libcosmic app being usable with a mouse.

## 1. Goals & Non-Goals

**Goals**

- A client-decorated window can be **moved and resized with a mouse**, by the
  gesture a user would try first: dragging its headerbar.
- The same gesture works for a window that declares nothing and implements
  nothing — a foreign app, a Chromium view, a carnelian example — so window
  movement is never a function of client cooperation.
- Resize gets fixed by the same seam. `drag_resize_window` is stubbed in the
  same file as `drag_window`, and shipping one without the other would leave a
  CSD window resizable only by its 10 px side bands.

**Non-Goals**

- No move/resize *animation* or snapping behaviour beyond what A6's drag-to-edge
  snap already does — this task changes how a grab **starts**, not what a grab
  does.
- No touch. G4 deliberately does not interpose touch, and a touch device has no
  modifier key; the touch story is its own task.
- No client-driven *positioning* (`set_outer_position`). A client asking to be
  moved to a coordinate is a different, less defensible verb than a client
  asking the WM to run an interactive grab, and nothing needs it.

## 2. The problem, precisely

The client-side chain already exists and terminates in a stub:

```
header_bar .on_drag                       libcosmic/src/app/mod.rs:782
  -> Action::Drag => core().drag(None)    libcosmic/src/app/cosmic.rs:898
  -> command::drag(id) -> iced -> winit
  -> Window::drag_window()                winit-fuchsia/src/window.rs:260
        Err(NotSupportedError::new("drag_window is not supported"))
```

`drag_resize_window` (`window.rs:265`) is the same stub.

C6's `csd_drag_band` works — an operator confirmed a drag in the top 10 px moves
a CSD window — but it is a 10 px sliver that looks exactly like the app's
headerbar. The gesture a user actually performs is a drag 15-40 px down, which
is client area, which routes to the app, which calls `drag_window()`, which
fails silently. The window appears unmovable.

**Widening the band is the wrong fix and is rejected explicitly.** A headerbar
is not inert: it holds the app's own window controls, menus, nav buttons and
search fields. The WM cannot know which of those pixels are safe to steal, so
any band deep enough to be discoverable is deep enough to swallow a control the
user meant to click. This is the same reasoning C6 §3 decision 1 used to refuse
pixel/behaviour detection: the WM must not guess about client-owned pixels.

## 3. Architecture — a floor and a refinement

Two mechanisms, deliberately layered, because they fail in different directions.

```
                        ┌─────────────────────────────────────────┐
  Mod + drag  ─────────►│  WM-only. No protocol, no cooperation.  │  the floor
  (anywhere in a window)│  Works for every window that exists.    │
                        └─────────────────────────────────────────┘
                        ┌─────────────────────────────────────────┐
  headerbar drag ──────►│  WindowSelf.StartMove / StartResize.    │  the
  (libcosmic's on_drag) │  The app knows which pixels are drag-   │  refinement
                        │  gable, because it drew them.           │
                        └─────────────────────────────────────────┘
                        ┌─────────────────────────────────────────┐
  top 10 px band ──────►│  C6's csd_drag_band. Unchanged.         │  the fallback
                        └─────────────────────────────────────────┘
```

**Why this order.** `Mod`+drag is the *floor* because it is the only one of the
three that cannot be withheld by a client. A CSD app that never implements
`on_drag`, a foreign app that never heard of Camellia, an app whose headerbar is
wall-to-wall widgets with no empty space to grab — all of them stay movable. It
is also the idiom the target audience already has in their fingers from
Hyprland, i3 and COSMIC, and it is keyboard-first, which is Camellia's stated
character (SHELL_ARCHITECTURE §1).

`StartMove` is the *refinement* because it makes the obvious gesture work. It is
strictly better where it applies and strictly unavailable where it does not,
which is exactly what a refinement should be.

C6's band stays as the fallback for the narrow case of a CSD app that
implements neither — and because it costs nothing now that it exists.

## 4. Design decisions

1. **`Mod`+drag is a classification change, not new machinery.** The WM already
   receives every pointer sample (G4's infinite hit region) and already tracks
   `mod_pressed` (`wm.rs:1169`, maintained by `keyboard.rs:201`). The change is
   in the press path: when the modifier is held, a press that would resolve to
   `HoverTarget::Body` instead begins a grab.
2. **`Mod`+left moves; `Mod`+right resizes**, and the resize edge is chosen from
   **which quadrant of the window the press landed in** — the standard idiom, and
   it means a resize can be started from the middle of a window rather than only
   from a 10 px band. `ResizeEdge` (`grabs.rs:29`) already has all eight values;
   a press in the lower-right quadrant is `BottomRight`, and so on.
3. **A modifier-held press never reaches the client.** `render/injection.rs`'s
   router resolves it to `Route::Wm` before injection, so the app does not see a
   click it would otherwise act on. This is what makes `Mod`+drag safe over a
   button: the button is never pressed.
4. **`StartMove` is validated against the WM's own press latch — not a serial.**
   See §6; this is the load-bearing security decision and the one place C6a
   differs interestingly from Wayland.
5. **Taking over a grab must CANCEL the client's injected stream.** See §5.3.
6. **One grab at a time, first wins.** `Grab` (`grabs.rs:59`) is a single enum,
   not a set. A `StartMove` that arrives while a grab is already active is
   ignored, which also makes a client that spams the verb harmless.

## 5. Topology and dataflow

### 5.1 `Mod`+drag (WM-only)

```
mouse sample ──► wm.rs::handle_mouse_sample
                   │
                   ├─ hover::classify  ──► HoverTarget::Body(id)
                   │
                   └─ if mod_pressed && this sample takes the press latch:
                        left  button ──► Grab::begin_move(id, rect, x, y)
                        right button ──► Grab::begin_resize(id, quadrant_edge(rect, x, y), ...)
                        route = Route::Wm   (the client never sees the press)
```

Everything after that is the existing A1 grab machinery, including D7's
resampled motion and A6's drag-to-edge snap preview. No new state.

### 5.2 `StartMove` / `StartResize` (cooperative)

```
app: press on its headerbar
  │   (the WM injected it — Route::Child(id), latch taken)
  ▼
libcosmic on_drag ──► winit Window::drag_window()
  │                      └─► FuchsiaCallbacks::drag_window   (new, C1b's seam)
  ▼
winit_fuchsia_runtime ──► WindowSelf.StartMove(view_ref_koid)
  │
  ▼
camellia_wm::handle_start_move
  ├─ validate: is the router's press latch on THIS window, right now?   (§6)
  ├─ CANCEL the client's injected stream                                 (§5.3)
  └─ Grab::begin_move(id, rect, resampled_pointer_x, resampled_pointer_y)
```

The client sends **no coordinates**. The anchor is the WM's own pointer
position, taken from D7's resampler, so there is nothing stale to correct and
nothing to spoof.

### 5.3 The hand-off: CANCEL, then grab

When the WM takes a grab over from a client mid-press, the client is in the
middle of its own drag state machine. `fuchsia.ui.pointerinjector`'s
`EventPhase::CANCEL` (`event.fidl:26` — "the event stream is no longer
available") is what unwinds it. Without the CANCEL the client keeps tracking a
pointer whose events stop arriving, and both the app and the WM believe they are
dragging.

This needs one new `InjectAction` variant beside `Add` / `Change` / `Remove`
(`render/injection.rs:44`), and it is the single most likely thing to get wrong
in this task, so it gets its own unit test (§7.4).

## 6. API & Protocol / Security

Two methods on the existing `camellia.window/WindowSelf` — protocol budget
intact (SHELL_ARCHITECTURE's four shell FIDLs, unchanged):

```fidl
/// Asks the window manager to begin an interactive move of the caller's
/// window, as though the user had grabbed a titlebar.
strict StartMove(struct {
    view_ref_koid uint64;
});

/// Asks the window manager to begin an interactive resize from `edge`.
strict StartResize(struct {
    view_ref_koid uint64;
    edge ResizeEdge;
});
```

### The serial problem, and why Camellia does not have one

Wayland guards `xdg_toplevel.move` with a **serial** from a recent input event,
so a client cannot yank its window around without the user having touched it.
The serial exists because the Wayland compositor hands input to the client and
then has to be told, credibly, that it happened.

**Camellia does not need one, because G4 made the WM the pointer authority.**
The WM holds the entire mouse stream and re-injects into clients; the
`injection::Router` already maintains a press-drag latch naming the window
currently under a press (`render/injection.rs:81`, `is_latched()` at :95). So
the validation is a question the WM asks *itself*:

> Is there a live press latched to this window, right now?

That is unforgeable by construction — a client cannot fabricate a press it never
received, because the WM is the party that decided whether to deliver one. It
needs no token, no cross-process nonce, and no replay window. It is a strictly
stronger guarantee than a serial, obtained for free from an architecture chosen
for other reasons, and it is worth recording as such.

Rejected requests are **silent**: both verbs are one-way and advisory, matching
`ActivateSelf` and `SetTitle`. A client has no useful fallback to run, and a
reply would only tell an ill-behaved client whether its probe landed.

Threat model beyond that: none. No new capability, no new protocol, no
client-supplied geometry. The worst a lying client achieves is a move it could
have achieved by asking during a press the user really performed.

## 7. Automated testing instructions

Unit (`--test-filter csd_move` / `--test-filter start_move`):

1. **Quadrant → edge** (pure, table-driven over `ResizeEdge`): a press in each
   of the four quadrants and on both centre lines maps to the expected edge;
   degenerate rects do not panic.
2. **Modifier press classification** (pure): with the modifier held, a `Body`
   press yields a move grab (left) or a resize grab (right); without it, the
   same press yields `Route::Child` and no grab. Chrome targets are unaffected
   either way — `Mod`+drag on a titlebar is still a titlebar drag.
3. **`StartMove` validation** (pure, over the router's latch state): granted
   only when the latch names the requesting window; refused when the latch is
   absent, when it names another window, and when a grab is already active.
4. **CANCEL on hand-off**: taking a grab from a latched child emits exactly one
   `InjectAction::Cancel` for that child and no further `Change` for the rest of
   the drag. This is §5.3's failure mode, stated as an assertion.
5. **Regression pin**: C6's `csd_drag_band` classification is unchanged — the
   fallback must survive the refactor that adds the other two paths.

On-FEMU QA (needs a mouse — the standing B8 prerequisite):

- `cosmic_hello_app`: drag its **headerbar** (not the top band) and the window
  moves; the app's own controls still click normally; the drag does not
  double-apply.
- `hello_world_app` and a foreign app: `Mod`+drag from the middle of the body
  moves; `Mod`+right-drag from each quadrant resizes from that corner.
- The C6 fallback still works: a drag in the top 10 px still moves.
- `chrome_redraws_total` and `chrome_bytes_written_total` unmoved across all of
  it — a grab is transform-only and C5a made a move one `SetTranslation`.

## 8. Files (anticipated)

FIDL: `fidl/camellia.window/window.fidl` (+2 methods, reusing a `ResizeEdge`
enum that must be added there — the WM's own lives in `grabs.rs` and stays the
pure one).
WM: `render/injection.rs` (a `Cancel` action, the latch query), `grabs.rs`
(`quadrant_edge`, pure), `wm.rs` (the modifier press path, two handlers),
`window_service.rs`, `camellia.toml` (whether `Mod`+drag is enabled, and which
button resizes).
Forks: `winit_cosmic/winit-fuchsia` (`drag_window` / `drag_resize_window` +
two `FuchsiaCallbacks` entries), `winit_fuchsia_runtime` (two messages).
Both forks need re-blessing per `third_party_patches/README.md`; no
`Cargo.toml` change, so no `update-rustc-third-party` gates.

## 9. What this leaves open

- **Double-click a headerbar to maximize.** libcosmic already emits
  `on_double_click`, and E0's `RequestState` already accepts the state — so once
  the `FuchsiaCallbacks` seam exists this is a call site, not a task.
- **Touch.** Deliberately out of scope (§1). A touch device has no modifier and
  G4 does not interpose it; a long-press-to-move gesture is the likely answer
  and belongs with whatever task first takes touch seriously.
- **`Mod`+drag on a *tiled* window.** A6's model says moving a tiled window is a
  swap, not a free drag. The natural behaviour is drag-to-swap with a preview,
  which is a layout feature, not an input one — out of scope here, and the
  interim behaviour is that `Mod`+drag on a tiled window does nothing.

---

# 10. Build design (2026-08-27) — built and unit-tested; FEMU QA outstanding

Landed as designed. `fx test camellia_wm_tests`: **380 passed, 0 failed**
(9 new). Nothing in §1-§9 was rejected; the notes below are what the build
found that the design had not said, and one behaviour it had not covered.

## 10.1 What shipped

**Pure (all unit-tested off-device):**

- `grabs.rs::quadrant_edge` — the press quadrant to a **corner**. Always a
  corner and never a single edge: a quadrant names two axes, and a corner grab
  dragged along one axis behaves exactly like an edge grab anyway. The centre
  lines belong to the bottom-right quadrant, arbitrarily but consistently, so
  the mapping is total and a degenerate rect cannot panic.
- `grabs.rs::mod_drag_intent` + `ModDragConfig` — the press classification.
  Returns `None` for anything that is not a modifier-held press of a bound
  button **inside a client's own pixels**, which is where the "chrome is
  unaffected" clause of §7.2 lives.
- `self_requests.rs::decide_start_grab` — the `StartMove`/`StartResize` policy
  over a three-valued `LatchState`, with four refusals.
- `render/injection.rs` — `InjectAction::Cancel`, `Router::latched_tile`,
  `Router::take_over`.

**Wiring:** `injector.rs` (the `CANCEL` phase), `window_service.rs` (two
request arms and the FIDL-to-pure `ResizeEdge` mapping), `wm.rs`
(`begin_mod_drag`, `handle_start_grab`, the shared `start_grab_on`, the press
path), `camellia.toml`, and the FIDL (`StartMove`, `StartResize`, and a
`ResizeEdge` enum on the wire).

**Forks:** `winit-fuchsia`'s `drag_window` / `drag_resize_window` stubs are
implemented against two new `FuchsiaCallbacks` entries, and
`winit_fuchsia_runtime` forwards them as one `Message::StartGrab(Option<edge>)`
over the `WindowSelf` connection C6's decoration declaration already opened.
Blessed per `third_party_patches/README.md`; no `Cargo.toml` change, so no
`update-rustc-third-party` gates.

## 10.2 Five things worth remembering

**(1) `take_over` must re-point the latch, not clear it.** §5.3 says to CANCEL
the client's stream; that is necessary and not sufficient. With the latch merely
cleared, the very next sample is classified by position — and the pointer is
still over the client's pixels, so the router would `Add` a fresh stream and
hand the application a new drag *underneath* the one the window manager is now
running. `take_over` therefore sets the latch to `Route::Wm` for the remainder
of the press. That is also what makes it idempotent, and therefore what makes a
client spamming the verb harmless. The unit test asserts both halves, and the
second half is the one that would have shipped broken.

**(2) A grab now remembers which button started it.** Before C6a every grab
began on button 1, so `on_pointer_button` could return early for anything else —
and `Mod`+right-drag resize would have had its *release* filtered out by that
same guard, leaving the window following the pointer forever. `grab_button` is
set wherever a grab begins and cleared everywhere one ends (including the two
non-release paths: the window being removed, and being moved to another
workspace). This is a real defect the design did not anticipate, found by
reading the release path rather than by a test — no pure test covers it, because
the guard is in the Flatland-facing half.

**(3) A modifier press is routed as though it landed on the desktop.** No new
`Route` variant and no bypass: `route()` is called with `HoverTarget::Desktop`,
which latches the WM for the whole drag *and* emits a clean `Remove` for
whatever child held the open stream. Design decision 3 ("a modifier-held press
never reaches the client") falls out of the existing router rather than being
enforced beside it.

**(4) `Mod`+drag on a maximized window restores it under the cursor**, which the
design did not mention. The title-bar path has done this since A6 (the Win11
gesture), and a modifier drag that instead moved a full-screen rect around would
be the one behaviour every other window manager agrees is wrong. Same code
shape, same `restore` verb.

**(5) A tiled window is refused explicitly, with a reason.** §9 leaves tiled
drag-to-swap out of scope, so `decide_start_grab` returns
`Refuse(NotFloating)` and `begin_mod_drag` focuses the window and logs. The
alternative — starting a floating grab on a tiled window — would be stomped by
the next layout pass, which is a confusing way to say "not implemented".

## 10.3 On-FEMU QA — what only a human can do here

**No input can be synthesised on this FEMU at all** (`InputDeviceRegistry` is
unreachable from the device shell and `input-tools` will not resolve), and G4
does not interpose touch. Every check below therefore needs a real mouse and a
real modifier key, and none of it can be scripted or added to B8 until that
blocker lifts. What *is* mechanical is the counter evidence, which the operator
reads before and after by hand.

Set-up, once:

```bash
fx build //src/camellia //build/images/updates    # NOT fx build //src/camellia
ffx session restart
ffx component resolve core/ui/input-helper        # C3 §9: ffx input gets GC'd
```

Counters, before and after each group below:

```bash
ffx inspect show core/session-manager/session:session/camellia_wm \
  | grep -E "chrome_bytes_written_total|full_repaints|presents_total|windows"
```

The acceptance is that a whole drag session moves `chrome_bytes_written_total`
by **zero** — C2 measured chrome as a zero-byte property for a move and C5a made
one a single `SetTranslation`, so a new *input* path must not cost pixels.

**Group A — the floor (`Mod`+drag), which is the part that cannot regress.**

1. Launch `cosmic_hello_app` (CSD) and `hello_world_app` (SSD, iced).
2. `Mod`+left-drag from the **middle of the body** of each. The window moves,
   and the pointer keeps its offset — the window must not jump to centre itself
   under the cursor.
3. During that drag, drag to a screen edge: A6's snap preview appears and
   commits on release, exactly as a title-bar drag does.
4. `Mod`+right-drag from each of the four quadrants in turn. Each resizes from
   *that* corner: press in the lower-right and the top-left stays pinned.
5. Release the right button and confirm the window **stops**. (This is the
   `grab_button` defect in §10.2(2); if it regresses, the window follows the
   pointer with no button held, which is unmistakable.)
6. `Mod`+left-drag a **maximized** window: it restores to its normal size under
   the cursor and then moves.
7. `Mod`+left-drag a **tiled** window (`Mod+T` to toggle): it focuses and does
   nothing else. The log line names it.
8. **The press must not reach the app.** `Mod`+click directly on a
   libcosmic *button* (a control in its headerbar, or a widget in the gallery):
   the button must not activate. This is design decision 3 and the reason the
   gesture is safe over client controls.
9. **Chrome is untouched.** `Mod`+drag on a WM titlebar still moves normally;
   `Mod`+click on the WM close button still closes.

**Group B — the refinement (`StartMove`), which is what the task is for.**

10. Drag `cosmic_hello_app` by its **headerbar** — not the top 10 px band, but
    15-40 px down, where a user actually grabs. The window moves. This is the
    gesture that silently did nothing before C6a.
11. During that drag the app must **not** also be dragging: no ghost highlight
    stuck under the pointer, no button left in a pressed state when the drag
    ends over it. That is the CANCEL of §5.3, and a failure here looks like a
    headerbar button lit up for the rest of the session.
12. Release over a headerbar button: it must **not** fire. A cancelled stream is
    not a completed click.
13. The app's own controls still work normally on a plain click — the take-over
    must not have poisoned the stream permanently.
14. Resize a libcosmic window by dragging its **client edge** (libcosmic's own
    `drag_resize_window`), if the app exposes one.

**Group C — nothing regressed.**

15. C6's fallback: a drag in the **top 10 px** of a CSD window still moves it.
16. SSD title-bar drag, ring-edge drag-resize, and the three window controls all
    behave as they did.
17. `chrome_bytes_written_total` unchanged across all of the above;
    `full_repaints` moves only for a config reload.

**Negative check, no mouse needed.** With **no button held**, an application
calling `StartMove` must be refused. There is no client that does this today,
so the cheap version is to watch the log during Group B: every granted request
logs `C6a: StartMove granted for <tile>` and every refusal logs
`C6a: StartMove for koid N refused (NoPress)` or similar. A grant with no press
in flight would be the security-relevant failure, and §6 is the argument for why
it cannot happen.

## 10.4 Still open after this

- **Double-click a headerbar to maximize** (§9) — now a call site, since the
  `FuchsiaCallbacks` seam exists.
- **Tiled drag-to-swap** (§9) — a layout feature; the interim behaviour is
  "focus only", and it now says so in the log.
- **Touch** (§1) — unchanged, and still its own task.

---

# 11. First FEMU pass (2026-08-27) — what worked, and three defects it found

Operator hand pass on FEMU, since nothing here is scriptable. **The task's
headline works:** a libcosmic window moves by its **headerbar**, which is the
gesture §2 says silently did nothing before C6a. C6's 10 px band still moves a
CSD window, and the WM log shows the protocol behaving exactly as §6 designs it:

```
C6a: StartMove granted for id=zg98oopgvis80jhr at (624.0, 138.0)
C6a: begin move grab on id=zg98oopgvis80jhr
```

Three defects, in ascending order of how long they had been there.

## 11.1 The button numbering was wrong, and it was in the log all along

`Mod`+drag did nothing at all — neither button. The cause is one line: the press
path derived the button as `newly_pressed.trailing_zeros() + 1`, while the
button pump ten lines below has always used `trailing_zeros()` with **no
adjustment**. The pressed mask uses bit N for button N (bit 0 unused), so a left
press arrived at `mod_drag_intent` as button **2** — bound to neither verb — and
the intent came back `None` every time.

The same pass also settled what the secondary button *is* on this device. The
operator's log line reads:

```
WM PointerButton button=2 pressed=true at (783.0, 138.0)
```

That is a right press, reported as **2**. C6a had defaulted
`mod_resize_button = 3`, which is the X11 numbering and simply does not occur
here. Both the default and the doc comment now say bit-index, and the unit test
asserts that button 3 is *not* bound — the assertion that would have caught it.

Worth keeping: **the evidence was already in the operator's log**, printed by a
line that predates this task, and it took a hand pass to put it next to the
code. A gesture that silently does nothing produces no error to grep for.

## 11.2 `mod_pressed` has been permanently `false` since A4

Fixing the button number was not enough, because the flag it is gated on was
never set. `mod_pressed` was maintained with

```rust
if Some(key) == parse_key(&self.config.mod_key) { ... }
```

and `parse_key("Mod")` — the **default** `mod_key` — is `None`. "Mod" is a
*policy* name meaning "Meta or Alt", not a key; `parse_key` knows `LeftMeta` and
`LeftAlt` and nothing called "Mod". So on a default config the branch never ran.

It survived a year because **nothing read the flag**. A hotkey is a chord, so
`KeyCombo::matches` reads the modifier state carried on the event that
*completes* the chord and never needs to know when the modifier alone went
down — which is why `Mod+1..4` and `Mod+T` have always worked. The only consumer
of `mod_pressed` was the `_ =>` fallback arm for custom modifiers like CapsLock.
A modifier-held **mouse** drag is the first feature that has to know the
modifier is down *between* key events, and it read a flag nobody was writing.

Fixed with `keyboard::is_mod_key(config, key)` — the same "Meta or Alt" rule
`KeyCombo::matches` applies to a chord, in one place now — plus a unit test over
all four policy names and the custom-key fallback.

**This is the fifth instance of the pattern ROADMAP_WM predicts** (each stronger
feature exposing an older, quieter defect), and the first where the defect was
in *keyboard* state rather than in rendering.

## 11.3 A maximized CSD window would not restore

An SSD window dragged by its titlebar restores to its normal size under the
cursor (A6's Win11 gesture); a maximized **libcosmic** window dragged by its
headerbar stayed maximized. C6a's build had added the restore to the modifier
path and to the titlebar path's existing copy, but not to `handle_start_grab` —
and `StartMove` is the *only* move path a CSD window has. Now
`restore_under_cursor_for_drag` is one function called by all three, which is
also how the two copies became one.

## 11.4 Still to re-verify

The whole of §10.3 Group A (`Mod`+drag), which has never actually run: the first
pass proved only that it did nothing. Group B's cancel checks (11, 12) and the
`chrome_bytes_written_total` reading also want a second look now that the
modifier path can reach a grab.

## 11.5 The client crash — a use-after-unmap in the runtime, not a C6a bug

The second pass hit a **client** crash (`cosmic_gallery_app`) immediately after
a maximized CSD window was restored by a headerbar drag. It is real, it is
pre-existing, and C6a is a very good way to trigger it. The log tells the whole
story in four lines:

```
54.629  Committing drag snap Maximize        -> app: Resizing surface to 1920x1080
55.868  C6a: StartMove granted ...
55.869  C6a: begin move grab                 -> app: Resizing surface to 1000x720
55.906  CRASH: read not-present page fault at 0x2f0cd1cbf44
        #0 tiny_skia::pipeline::lowp::load_8888
        #13 iced_tiny_skia::engine::Engine::draw_quad
```

**The fault is a dangling mapping, not an out-of-range index.** `not-present
page` means the address was *unmapped*, and 37 ms before it the runtime rebuilt
its surface. `winit_fuchsia_runtime` runs its FIDL/message loop on a **spawned
thread** while winit and iced render on the main one (the standing
"never a second executor on the `#[fuchsia::main]` thread" rule). `Message::Resize`
did `*surf = FuchsiaSurface::new(...)`, which drops the previous
`FuchsiaSurface` and therefore **unmaps its VMOs** — while softbuffer's
zero-copy path (B10.1) was holding a raw `*mut u32` into exactly those pages for
the duration of a frame. `buffer_mut` takes the lock, takes the pointer, drops
the lock, and then tiny-skia rasterizes for milliseconds with nothing keeping
the mapping alive.

The provider closure's `surf.width != width` check is not the protection it
looks like: it stops a *new* pointer being handed out for a stale size, and does
nothing about one already in flight.

**Fix: a rebuilt surface is retired, not dropped.** The previous generation is
moved into `retired_surfaces` and released only once a frame has actually been
presented into the *new* surface — which proves the winit thread completed a
frame after the resize and cannot still hold the old pointer. That release point
already exists: it is where `surface_needs_present` clears (A10/B10.4). Cost is
one extra generation of buffers alive for a few frames after a resize;
`log::debug!` reports both the retire and the release.

**Why C6a surfaced it.** A resize normally happens when a *user* maximizes or
tiles a window — a moment when the app is not usually mid-frame. C6a's
restore-under-cursor fires a resize **during a press, on a window that was just
raised and is actively repainting**, and does it 1.2 s after a previous resize.
That is the narrow window this race needs, handed to it twice in a row. The same
hazard has been live for every resize since B10.1.

**What to watch on the next pass:** the crash should not recur; if it does, the
remaining suspect is the *single-copy* path rather than the zero-copy one, and
the next step is a `surface_generation` stamped into `FuchsiaBufferInfo` and
re-checked at present time. This finding belongs to the client track and should
be reflected in ROADMAP_LIBCOSMIC.md's B10 line.

---

# 12. C6b — grab mode, because FEMU has no held modifier (2026-08-28)

## 12.1 The measurement that forced it

C6a's floor assumed a modifier can be *held* across a mouse press. On this
emulator it cannot. With the transition log in place, pressing LeftAlt alone
produces:

```
00074.528367  C6a: modifier LeftAlt down (mod_pressed=true)
00074.528712  C6a: modifier LeftAlt up   (mod_pressed=false)
```

**0.345 ms apart.** The key is not delivered as a held state at all — it
arrives as a synthesised press/release pair, and only ever alongside the chord
it completes (`Mod+2` and `Mod+R` in the same capture show the pair bracketing
the action). So `mod_pressed` is false by the time any mouse button arrives, and
no amount of correctness in `mod_drag_intent` can save a gesture whose precondition
never holds. This is a **platform property, not a bug in the WM**: it is the
same class of finding as "no input can be synthesised on this FEMU" and "Scenic
delivers ~11 Hz frame signals here", and it should be re-measured on the NUC
(H0a), where a real USB keyboard may well report the held state correctly.

## 12.2 The mechanism

`Mod+G` **latches** the same gesture instead of requiring it to be held:

```
Mod+G           -> grab mode armed; the cursor over any window body becomes Move
next press      -> primary drags to move, secondary resizes from that quadrant
                   (the latch is spent by the press it arms)
Esc, or Mod+G   -> cancelled
```

Four things make this cheap rather than a second implementation:

1. **`mod_drag_intent` did not change shape.** Its `mod_pressed` parameter is
   now `armed`, and the call site passes `self.mod_pressed || self.grab_armed`.
   The two arming sources are deliberately indistinguishable below that line, so
   there is exactly one press classification, one quadrant rule, and one grab —
   and a unit test states that equivalence directly.
2. **The latch is spent by the press it arms**, so a user is never stranded in a
   mode they must remember to leave. A held modifier arms every press until
   released; that difference is the only behavioural gap between the two.
3. **The mode has an affordance.** Over a window body the cursor becomes
   `Move` while armed, recomputed on arm/disarm rather than waiting for the next
   pointer motion. Without it the mode would be invisible — and invisibility is
   precisely the complaint that makes a held modifier unusable here.
4. **Chrome is untouched, as with C6a.** `Mod+G` then clicking a titlebar is
   still an ordinary titlebar drag, because the intent function still refuses
   every non-`Body` target.

`Mod+G` is a **config binding** (`"Mod+G" = "grab_mode"`), not a hard-coded
chord, so it is rebindable like every other action — and the action name must
round-trip from the file, which is its own test.

## 12.3 What this does and does not settle

C6a's headline (a libcosmic window moves by its headerbar) was already verified
and does not depend on any of this: `StartMove` carries its own arming in the
press latch. C6b restores the **floor** — the mechanism no client can withhold —
on a platform where the original arming signal is unavailable.

Whether `Mod`+drag proper works on real hardware is still open, and is now an
**H0a** question rather than a C6a one. Both paths stay in: if a NUC reports a
held modifier, `Mod`+drag works there with no further change, and grab mode
remains for anyone who prefers a latched gesture (or a keyboard-first user, which
is Camellia's stated character).

## 12.4 Second pass — grab mode works; two defects (2026-08-28)

Operator hand pass: **`Mod+G` then a body drag moves both CSD and SSD windows**,
which restores C6a's floor on a platform with no held modifier. Two defects.

**(1) The resize button was dead, and the arm message said so.** The log reads

```
C6b: grab mode armed -- ... button-3-drag to resize ...
C6a: modifier-held press button=2 over Body(...) started no drag
```

§11.1 fixed the *Rust* default to 2 but left `mod_resize_button = 3` written in
the packaged `camellia.toml`, and **the file wins**: `load_config` copies it to
`/data` on first run and parses that, so every `#[serde(default)]` is overridden
by whatever the shipped file says. The default was right and unreachable.

The lesson generalises past this task: **a serde default is not the shipped
value.** Any key present in `camellia.toml` makes its Rust default dead code, so
changing one without the other is a silent no-op — and for a *binding* it
produces no error at all, just a gesture that does nothing.

Pinned by `the_packaged_config_agrees_with_the_code_defaults`, which parses the
real file via `include_str!` and asserts the two agree (and that `Mod+G` is
bound, since the mode is unreachable without it). That also proves the packaged
file **parses**, which is worth having alone: a malformed one is not a bad
default, it is a window manager that will not start. The file is declared in
`BUILD.gn` as `inputs`, not `sources` — the carnelian font pattern; GN rejects
non-source files in `sources`, and the depfile verifier rejects compiled-in
files that are in neither.

**A stale `/data/camellia.toml` keeps the old value**, so a device that booted
the previous build needs it deleted (see §12.5).

**(2) The move cursor outlived the grab.** C7 pins the cursor shape to an active
grab, so ending one changes what the cursor should say — but the shape was only
recomputed on the next pointer *sample*, and a release is usually the last event
before the user stops moving the mouse. The stale "move" cursor then sat on
screen indefinitely. `on_pointer_button`'s release path now calls
`refresh_cursor_shape`, the same helper arm/disarm uses.

Worth noting the shape of both bugs: neither is visible in any counter, and
neither produces an error. One was a config value that silently won, the other a
cursor that was simply never asked to change. This is the same reason C6a's own
`Mod`+drag failure needed a log line rather than a metric.

## 12.5 Clearing a stale device config

`/data/camellia.toml` is copied from the package on first run and never
re-synced, so a key added or changed in the packaged file does **not** reach a
device that has already booted an older build:

```bash
ffx target ssh 'rm -f /data/persistent/session-manager:0/children/\
session:session:0/children/camellia_wm:0/data/camellia.toml'
ffx session restart
```

The same trap is recorded for C2's palette (`documentation/c2_rounded_corners.md`
§9) and B8's harness works around it by installing its own file.

**This is deliberately not automated.** An automatic re-copy on a version stamp
was proposed and **declined by the operator (2026-08-28)**: deleting the file or
restarting FEMU is a workaround they are happy with, and it keeps the WM from
ever overwriting a config a user has edited. Remember the trap; do not offer the
fix again.

---

# 13. Close-out (2026-08-28) — C6a and C6b done, QA'd on FEMU

Both mechanisms are verified on device by hand (nothing here is scriptable —
`InputDeviceRegistry` is unreachable on this emulator and G4 does not interpose
touch). 383 unit tests green.

## 13.1 What is verified

| clause | result |
|---|---|
| A libcosmic window moves by its **headerbar** | ✅ the task's headline; `StartMove` granted against the press latch |
| A **maximized** CSD window restores under the cursor, then moves | ✅ after §11.3 |
| The hand-off leaves **no ghost drag** in the client | ✅ no stuck widget, no phantom click on release |
| C6's 10 px **band** still moves a CSD window | ✅ unchanged |
| **`Mod+G`** then a body drag moves — CSD *and* SSD | ✅ C6b |
| **Secondary**-drag resizes from the pressed quadrant | ✅ after §12.4(1) |
| The **cursor** advertises the armed mode, and stops when the grab ends | ✅ after §12.4(2) |
| Chrome untouched: titlebar drag, ring resize, the three controls | ✅ |
| `Mod`+drag proper (held modifier) | ⛔ **unverifiable on FEMU** — §12.1 |

## 13.2 The one clause that did not run, and why that is not a failure

`Mod`+drag needs a modifier that stays down across a mouse press, and this
emulator never reports one: LeftAlt arrives as a press/release pair 0.345 ms
apart, only ever bracketing the chord it completes. The gesture's precondition
cannot hold here, so the code path is correct-but-unexercised, exactly like
D2's minimize animation and B8's snap scenarios. It joins the **H0a** list: on
the NUC, with a real USB keyboard, it either works unchanged or the finding is
that Fuchsia's `input3` never reports held modifier state, which is worth
knowing either way. C6b is not a workaround for that — it is a latched gesture
with its own merits on a keyboard-first desktop — but it is what makes the floor
available today.

## 13.3 Defects found, and the pattern

Four, and **three were older than this task**:

1. **Button numbering** (C6a's own) — `trailing_zeros() + 1` against a pump that
   has always used the bit index directly, plus an X11 assumption that the
   secondary button is 3 when this device reports 2.
2. **`mod_pressed` never set** (since A4) — maintained with `parse_key("Mod")`,
   which is `None`, because "Mod" names a policy rather than a key. Nothing read
   the flag until C6a, because a chord reads the modifier bits on the event that
   completes it.
3. **A use-after-unmap in the client runtime** (since B10.1) — a rebuilt surface
   was dropped, unmapping VMOs softbuffer was mid-raster into. C6a triggered it
   by resizing a window *during a press* on a window that was actively
   repainting.
4. **The packaged config overrides the Rust default** — so a corrected default
   with a stale file beside it is dead code, and for a *binding* it produces no
   error at all.

That is the fifth, sixth and seventh entries in ROADMAP_WM's "each new feature
is also a probe for older defects" list, and the first two live in **input**
rather than rendering. The transferable part: **all four were invisible to every
counter the WM exposes.** Each needed either a log line placed at the exact
decision point (1, 2), a crash backtrace read for its *fault type* rather than
its frames (3), or a test that reads the shipped artifact rather than the code
(4). Budget a diagnostic log, not a metric, for anything whose failure mode is
"nothing happens".

## 13.4 Still open

- **`Mod`+drag on real hardware** — H0a.
- **Tiled drag-to-swap** (§9) — a layout feature; the interim behaviour is
  focus-only and says so in the log.
- **Double-click a headerbar to maximize** (§9) — now a call site, since the
  `FuchsiaCallbacks` seam exists.
- **Touch** (§1) — its own task, unchanged.
- ~~**A config version stamp**~~ so a changed packaged key re-copies to
  `/data` (§12.5) — **declined by the operator 2026-08-28.** The workaround
  (delete `/data/camellia.toml`, or restart FEMU) is acceptable to them, and
  the automatic re-copy is not wanted. Do not propose it again; just remember
  the trap when a packaged config key changes.

# 14. The stuck modifier (2026-08-30)

## 14.1 The report

> "When I double click an SSD header the `Mod` button seems to be stuck down
> (not physically) and I cannot type in another window — any key, e.g. `F`,
> goes fullscreen and `M` minimizes."

Intermittent, and only on FEMU. It is nevertheless a window-manager defect,
and one this task owns: `mod_pressed` is C6a's flag.

## 14.2 What was wrong

`mod_pressed` was a **latch driven by `PRESSED` and `RELEASED` alone**. `input3`
has four event types, and `sdk/fidl/fuchsia.ui.input3/events.fidl:34-76` says in
as many words what the other two mean for a recipient like this one: a client
that "keeps track of the keyboard state" should read `SYNC` as actuated and
`CANCEL` as de-actuated. The window manager keeps keyboard state and was
ignoring both. So a lost `RELEASED` latched the modifier on **forever**, and
only another `PRESSED` could ever clear it.

`CANCEL` is exactly what arrives when focus leaves a view with a key still
down — and the window manager causes a focus change on every focus change.
`apply_focus_change` calls `request_scenic_focus(child)`, handing Scenic focus
to the client, and the focus-chain listener (`wm.rs`, the "keyboard-first
interposer" comment) pulls it straight back, because **`input3` notifies only
the focused leaf, not its ancestors**. For the length of that round trip the
interposer is keyboard-dead. A key de-actuated inside it never arrives as
`RELEASED` at all.

The amplifier is the **packaged `mod_key = "LEFTALT"`**. That is a *custom*
modifier name, so `KeyCombo::matches` falls to its `_ =>` arm, which resolves
the chord through this flag and **never looks at the event's own modifier
bits**. With `mod_key = "Mod"` or `"Alt"` a chord reads the pipeline's
ALT/META bits and a stale flag could not hijack anything; with `LEFTALT` a
stuck latch turns every bare key into a `Mod+` chord — which the window
manager then *swallows* (`KeyEventStatus::Handled`) instead of forwarding, so
the focused client goes deaf as well. That is the whole reported symptom: `F`
fullscreens, `M` minimizes, and typing is dead.

## 14.3 The evidence was already in the log, mislabelled

A healthy chord logged **three** `modifier LeftAlt down` lines and one `up`:

```
00202.952043  C6a: modifier LeftAlt down (mod_pressed=true)
00202.952308  Restored minimized ...          <- the chord's action
00202.955052  C6a: modifier LeftAlt down (mod_pressed=true)
00202.955651  C6a: modifier LeftAlt down (mod_pressed=true)
00202.956520  C6a: modifier LeftAlt up   (mod_pressed=false)
```

Three presses of one key in four milliseconds is not what that is. The extra
lines are the `CANCEL`/`SYNC` pair bracketing the focus round trip, printed as
"down" because **§11's line logged the flag and never the event type** — an
ignored event and a repeated press are indistinguishable in it. The stuck
episodes are the chords where that pair appears with no `RELEASED` after it:

```
00236.367369  C6a: modifier LeftAlt down (mod_pressed=true)
00236.367679  [scenic] Client lost focus  ... koid 46312
00236.368027  [scenic] Client gained focus... koid 46312
00236.368257  C6a: modifier LeftAlt down (mod_pressed=true)   <- CANCEL, ignored
              ... no `up`, ever
```

Every later press logs `C6a: modifier-held press ... started no drag`, which is
the flag confessing on its own.

## 14.4 The fix

`keyboard::mod_latch(current, type_)` — total over all four event types,
`PRESSED | SYNC -> true`, `RELEASED | CANCEL -> false`. That is the protocol's
own answer, so it closes the gap **at its source** rather than timing the latch
out or polling for a truth the WM cannot see. The log line now prints
`{type_:?}`, so the next reader can tell a `CANCEL` from a press.

`the_mod_latch_honours_sync_and_cancel` in `tests.rs` states the property that
matters: no event type can leave a `true` that only a `PRESSED` could clear.

## 14.5 Why FEMU, why intermittent, and why that is not an excuse

Two host-side facts make the lost release common here and rare on hardware.
`Alt` is the host compositor's own modifier (the operator runs Hyprland), so
AEMU can be handed the press and have the release swallowed above it; and §12.1
already measured that this emulator never reports a *held* `LeftAlt` at all —
it synthesises a 0.345 ms press/release pair around the chord. The window
therefore has to line up with a millisecond-scale focus round trip, which is
why the bug came and went.

But **a lost key release is a thing a window manager must survive**, the
protocol supplies the events that say so, and the defect would outlive the
emulator: any client that takes focus at the wrong moment reproduces it.

## 14.6 Two things deliberately left alone

1. **The focus round trip itself.** `request_scenic_focus(child)`, immediately
   undone by the focus-chain listener, is a no-op with a harmful transient, and
   removing it would delete the keyboard-dead window rather than tolerate it.
   That is a focus-*policy* change, not a bug fix, and it wants its own task —
   E0's `WatchFocused` is what tells a client it is focused now, so the Scenic
   hand-off may simply be vestigial. Recorded in ROADMAP_WM.
2. **`mod_key = "LEFTALT"` in the packaged config.** Changing it to `"Alt"`
   would also have masked the symptom, by routing chords through the event's
   modifier bits. Masking is what it would have been: the latch is still read
   by C6a's `Mod`+drag and C6b's arming, neither of which has a completing
   event to read bits from.

## 14.7 The transferable part

**A latch fed by edge events on a channel that can drop them is a bug, not an
optimisation** — and the way to find out whether it can drop them is to read
what the protocol says about its *other* event types. `SYNC` and `CANCEL` exist
precisely for a stateful recipient across a focus change; they had been
arriving all along.

And the diagnostic lesson repeats §13.3's: the failure was invisible to every
counter, and the one log line that covered the decision point **logged the
state instead of the input**, which turned three distinct events into one
indistinguishable string. Log the event, not the variable it happened to set.

## 15. A15: the focus round trip is gone (2026-09-13)

§14 left the round trip in place and recorded it as A15. It is now removed.
`apply_focus_change`, the dismiss path and the two state-change paths used to
call `request_scenic_focus(child)`, and the focus-chain listener -- which must
keep Scenic focus on the WM root, because `input3` notifies only the focused
*leaf* -- pulled it straight back on the next `OnFocusChange`. Every focus
change therefore cost one keyboard-dead round trip.

The hand-off carried no information. A client learns it is focused from E0's
`WatchFocused` (`publish_focus`), not from Scenic; and since G4 the WM owns an
infinite hit region, so no child can *acquire* Scenic focus by being clicked
-- the one case the listener's "focus chain update -> focusing tile" branch was
written for is unreachable. The four call sites now request focus for the WM
root only (a no-op when it already holds it), `request_scenic_focus` is
deleted, and the listener stays as the safety net for a system view that
takes focus. `mod_latch` keeps honouring `SYNC`/`CANCEL`: the gap it was
written for is closed, but the protocol still allows one.

Verified: the WM's unit suite unchanged, B8's goldens unchanged, and the
operator's hand pass (typing after several focus changes; a modifier held
across a focus change) is the acceptance, since no input can be synthesised
on this FEMU.
