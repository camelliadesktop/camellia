# A8 — Multi-window, popups, and the applet host

**Status:** design, for review. Supersedes the A8 spike entry in ROADMAP_WM.md
and closes SHELL_ARCHITECTURE.md §3g's open "Option 1 vs Option 2" decision in
favour of **Option 1 (cooperative multi-window)**. Also the design of record for
**F1** (applet host in panel) and for the client-side half of
ROADMAP_LIBCOSMIC.md **W4**.

Related: [E0](e0_camellia_window_fidl.md) (the protocol this rides),
[E1](e1_shell_surface_embedding.md) (the second view class, and the pattern the
third one copies), [C6](c6_csd_detection.md) (decoration modes),
[G4](g4_wm_cursor.md) (the WM owns the pointer — which is what makes popup
dismissal free and applet input expensive).

---

## 0. What was verified first

House rule, earned by B10.1, B17 and C6: check the premises before designing
against them. Five of the assumptions this task started from were wrong or
incomplete, and each one changed the shape of the work.

**0.1 — `CreateToplevel` already exists and the window manager already
implements it.** `camellia.window/WindowSelf.CreateToplevel`
(`fidl/camellia.window/window.fidl`) and `wm.rs::create_toplevel`
(`camellia_wm/src/wm.rs:4523`) landed with E0 on 2026-07-30: the WM mints the
`ViewCreationToken`/`ViewportCreationToken` pair, keeps the viewport half,
creates a tile through the ordinary `create_child_tile` path, and returns the
view half plus a `window_id`. **The server side of Option 1 is done.** A8 is
almost entirely client-side work plus popup and applet machinery the WM has
never had.

**0.2 — but it silently drops most of its own annotations.** The FIDL says
`annotations` "follow the existing element conventions (title, preferred size,
decorations)". The implementation reads exactly one key,
`camellia:window_state`, and calls `create_child_tile(.., title: None,
decorations: Default::default(), ..)`. A spawned window therefore comes up with
no title, SSD decorations and no preferred geometry, whatever the caller asked
for. `sanitize_client_title`'s own doc comment already claims to cover "the
annotation and `CreateToplevel` paths that share this function"
(`wm.rs:1066`) — that sharing does not exist yet.

**0.3 — the quota is keyed on the wrong subject, and is therefore not a
quota.** `MAX_TOPLEVELS_PER_APP = 16` is counted in
`toplevel_counts: HashMap<u64 /* parent koid */, u32>`. A window spawns 16
children; each child is itself a live window with its own koid and its own
fresh count of zero, so it may spawn 16 more. The bound is 16 per *parent*, not
16 per *application*, and the reachable total is unbounded. This is a real
defect in shipped code, found by the design pass, not by the runtime — because
nothing has ever called the method.

**0.4 — the two client-side registries are already multi-window.** Both
`winit_cosmic/winit-fuchsia/src/lib.rs` (`Registry { pending, callbacks,
states }`) and `softbuffer_cosmic/src/fuchsia.rs` (`registry(): HashMap<u64,
Arc<RegisteredView>>`) are keyed by `ViewRef` koid and hold N entries by
construction. `FuchsiaWindow::new` takes a `CreateView2Args` and reads only its
`view_creation_token`, so a second window is one more call to it. **The single
window assumption lives in exactly one place:** `winit_fuchsia_runtime::
run_runtime`, ~700 lines whose entire per-window state is loop-local
(`window`, `shared_surface`, `compositor`, `redraw`, `watchdog`,
`pending_frame`, `presents_total`, `surface_generation`, the trim and release
timers, and the Inspect handles).

**0.5 — libcosmic's `applet` feature cannot be ported, and its
`multi-window` feature does not do what its name suggests.** Detail in §6. The
short version: `applet` is hard-bound to Wayland (`crate::cctk::sctk`,
`SctkPopupSettings`, xdg `Anchor`/`Gravity`, layer-shell) and to
`cosmic-panel-config`, a git dependency on the **GPL-3.0** pop-os/cosmic-panel
repository; while `multi-window` is not a per-app mode at all but a *capability*
switch on the toolkit — with it on, a single-window app behaves exactly as it
does today.

---

## 1. Goals & Non-Goals

### Goals

1. **A libcosmic application may open a second, fully independent toplevel
   window** — its own Flatland view, its own chrome, its own entry in the
   window model, movable and resizable on its own. The path is E0's
   `CreateToplevel`; the work is the client runtime.
2. **Single-window and multi-window applications coexist in one build.** This
   is the user-facing requirement behind the task: `cosmic_gallery_app` stays a
   single-window app; a future cosmic-edit port opens one window per file.
3. **A popup view class:** an undecorated, parent-anchored, non-focus-stealing
   surface that may leave its parent's bounds, dismissed by the window manager
   on outside-click or Escape. Serves applet menus, overflowing context menus,
   and E4's launcher.
4. **An applet host (F1):** the panel embeds applet views as Flatland
   sub-viewports, each applet its own component, with pointer input reaching
   them and popups working from them.
5. **A `camellia_applet` crate** giving applet authors the shape of
   `cosmic::applet::Context` over Camellia primitives, so an applet is a
   libcosmic app plus a small amount of glue — and so F2–F7 are each a UI, not
   an integration.
6. **A window close may be refused.** The window manager asks before it kills,
   so an editor can put up "you have unsaved changes". Rides `camellia.window`
   as a hanging get, opt-in by asking, and bounded by a deadline so a wedged
   client cannot make a window unclosable (§3.3, §4.8).
7. **libcosmic's `about` support, documented and demonstrated.** It is already
   enabled and already works; the deliverable is a demo and a policy for
   `on_url_press`.

### Non-Goals

- **Transient / modal dialog windows are out of scope, by decision.**
  libcosmic renders `Application::dialog()` in-surface as a centred popover
  (`src/app/mod.rs:876-883`), which works on Camellia today with no change at
  all. A8 documents that and stops. If a real transient toplevel is ever
  wanted, the WM needs a parent relation it does not have (see §9.1) — that is
  a separate task, and this design deliberately does not build the mechanism
  speculatively.
- **`applet-token`** — never. See §6.4: it is a raw Wayland connection doing
  XDG activation, and the requirement it serves is already met by E0's
  `WindowManager.Activate` / `WindowSelf.ActivateSelf`.
- **Wayland subsurfaces and layer-shell surfaces** (`surface::Action::
  Subsurface`, `LayerShell`). Camellia's answer to layer-shell is E1; its
  answer to subsurfaces is that iced draws in-surface already.
- **Popup input grabs in the Wayland sense** (an exclusive keyboard/pointer
  grab owned by the client). The WM owns the pointer since G4 and owns the
  keyboard since the input3 interposer; dismissal is a window-manager decision,
  not a client-held grab.
- **The GPU leg.** Everything here is the tiny-skia path; W4 inherits the same
  seam.
- **Multi-display popup constraint solving.** One display, per G2.

---

## 2. Architecture: the third view class

The window manager will host **three** kinds of view:

| | **Window** (A2/A6) | **Shell surface** (E1) | **Popup** (A8, new) |
|---|---|---|---|
| Created by | `GraphicalPresenter.PresentView`, or `WindowSelf.CreateToplevel` | WM launches from `[[shell_surface]]` config | `WindowSelf.CreatePopup` (an applet's request is proxied by the panel — §7.5) |
| Parent | none | none | **a surface the WM itself owns** — a window, a shell surface, or another popup |
| Lives in | `tiles` + a `Workspace` | `shell_surfaces` map | `popups` map |
| Chrome | header, ring, shadow, corners | none | **shadow only** -- the corners are the client's own pixels, see §17.1 -- **no** header, **no** ring |
| Motion | D2 open/close/minimize | none | D2 opacity fade in/out (§9.2) |
| Geometry | WM policy (float/tile/state machine) | anchored + strut | positioner, relative to a parent rect |
| Focus | yes, MRU, click-to-raise | no | **no** — a popup never takes focus |
| In E0 snapshots | yes | no | no |
| Workspaces | on one | on all | follows its parent; dismissed on switch |
| Z-order | A7 App band | A7 `Background`..`Overlay` band | **immediately above its parent**, whatever band that is |

The two structural rules from E1 carry over verbatim, and they are the reason
this is cheap:

- **A popup is not a window.** Its own map, not `tiles`. No `Workspace`, no
  MRU, no A6 state machine, no `Placement`, no chrome reconciler, no
  `WindowFrame`. E1 proved that a second view class costs a placement function
  and an attach-order rule, not a parallel window model.
- **`hover.rs` needs no new branch.** A popup is a `HitWindow` with
  `WindowMode::Tiled` + `DecorationMode::None`, which is already the encoding
  of "the WM owns no pixels in this rect", so `classify_window` can only answer
  `Body`. That was E1's finding and it is exactly reusable.

### 2.1 Dataflow — spawning a second toplevel

```
  app (winit thread)                runtime (worker thread, fasync)          camellia_wm
  ------------------                ------------------------------          -----------
  iced: window::Action::Open
    -> iced_winit Control::CreateWindow
      -> event_loop.create_window(attrs)        [SYNCHRONOUS, panics on Err]
         |
         |  pending queue empty -> spawn path
         v
      FuchsiaSpawner::spawn_toplevel(attrs) --std::sync::mpsc--> SpawnToplevel{attrs, reply}
                                                  |
                                                  |  WindowSelf.CreateToplevel(parent_koid, annotations)
                                                  |------------------------------------------------>
                                                  |                        mint token pair
                                                  |                        create_child_tile
                                                  |<---- ViewCreationToken, window_id -------------
                                                  |  FuchsiaWindow::new(token)   [2nd Flatland session]
                                                  |  FuchsiaSurface::new         [3 VMOs]
                                                  |  softbuffer::register_view_with_provider(koid,..)
                                                  |  winit_fuchsia::register_window(koid, cbs, size, scale)
         <----------------- reply: Ok(koid) ------+
      claim_window() pops that koid  (UNCHANGED PATH)
      -> Window { koid }  -> raw_window_handle = koid
    <- Box<dyn CoreWindow>
                                                  |  NOW start the input/focus/layout/status pumps
                                                  v
```

The last line is load bearing; see §4.4.

**Every new view costs one FIDL round trip and one new Flatland session.** That
is true of both entry points and of popups, because all three converge on the
same place — iced's `window::Action::Open` -> `iced_winit`'s
`Control::CreateWindow` -> `ActiveEventLoop::create_window`, which is where our
backend turns it into Fuchsia:

1. `WindowSelf.CreateToplevel` (or `CreatePopup`) — the WM mints the token pair,
   keeps the viewport half, returns the `ViewCreationToken`.
2. `connect_to_protocol::<FlatlandMarker>()` — **a new Flatland session**, then
   `CreateView2(token, ..)` on it. It has to be a new session: `CreateView2`
   sets *the* view for a Flatland instance, so one connection is one view.
3. Its own sysmem collection, `ParentViewportWatcher`, `ViewRefFocused`, and
   mouse/touch sources.

No new protocol is minted for any of it: `CreateToplevel` already exists and the
WM already implements it (§0.1), and `CreatePopup` is one method added to the
same `WindowSelf` (§3).

### 2.2 Dataflow — an applet popup

```
  camellia_panel (a shell surface)        applet component            camellia_wm
  -------------------------------        ---------------            -----------
  Realm.CreateChild("applets", url)  ->  applet starts
  CreateViewport(sub-viewport)       ->  ViewProvider.CreateView2
  pointer sample arrives (WM re-inject into the panel)
  panel re-injects into applet view  ->  applet sees the click
  AppletHost.CreatePopup(          <--   anchor_rect in APPLET coords,
     anchor_rect, size, ..)              size, anchor, gravity
  + applet's offset in the bar
  = anchor_rect in PANEL coords
  WindowSelf.CreatePopup(
     parent_koid = the PANEL's view koid,
     positioner, popup: server_end)   ------------------------------->
                                                                     panel rect is a rect
                                                                     the WM owns; place +
                                                                     constrain to display
                                      <---- ViewCreationToken -------
  forward the token             -->      binds a 2nd Flatland view
  ...
  user clicks outside                                                WM hit-tests, no popup hit
                                         <---- Popup.OnDismissed ---
                                         drops the view
```

Two things in that diagram are load bearing.

**The popup itself is a direct child of the window manager**, not of the panel:
a menu must escape the panel's 32 px strip, and a child of the panel's viewport
is clipped to it. It is also what keeps popup input simple — a direct WM child
is a G4 injection target with no extra hop.

**But the *request* goes through the panel**, because of a rule that falls out
of ownership: **a popup's parent must be a surface the window manager itself
owns.** An applet's view is created by the *panel's* Flatland session, so the WM
has never seen that koid and holds no handle to it; it cannot turn applet-local
coordinates into display coordinates however much it would like to. The WM knows
the panel's rect; the panel knows the applet's offset inside it; neither alone
is enough. So the panel translates and asks on the applet's behalf, with its own
koid as the parent. Full reasoning and the alternatives in §7.5.

---

## 3. Protocol design (`camellia.window` delta)

No new library and no new discoverable protocol **for the window-manager side**:
three methods on the existing unprivileged `WindowSelf` — `CreatePopup` (§3),
`WatchCloseRequested` and `CancelClose` (§3.3) — plus one non-discoverable
per-object protocol, `Popup`, reached only through the first. The one new
library A8 does add is `camellia.applet`, a panel-to-applet protocol rather than
a shell-to-compositor one; its cost is argued where it is incurred, in §7.5.

```fidl
/// Where a popup attaches to its parent's anchor rectangle, and which of its
/// own corners meets that point. The nine values and their meaning are
/// xdg_positioner's, because that is the vocabulary every toolkit already
/// speaks and libcosmic's applet code is written against.
type PopupAnchor = strict enum {
    CENTER = 1; TOP = 2; BOTTOM = 3; LEFT = 4; RIGHT = 5;
    TOP_LEFT = 6; BOTTOM_LEFT = 7; TOP_RIGHT = 8; BOTTOM_RIGHT = 9;
};
type PopupGravity = strict enum { /* same nine */ };

/// What the window manager may do when the placed rectangle would leave the
/// display. Applied in the order flip, slide, resize, per axis.
type ConstraintAdjustment = strict bits : uint32 {
    SLIDE_X = 0x01; SLIDE_Y = 0x02;
    FLIP_X  = 0x04; FLIP_Y  = 0x08;
    RESIZE_X = 0x10; RESIZE_Y = 0x20;
};

type Positioner = table {
    /// The rectangle the popup anchors to, in the parent surface's own
    /// coordinates. A menu button reports its own bounds here.
    1: anchor_rect fuchsia.math.RectU;
    2: size fuchsia.math.SizeU;
    3: anchor PopupAnchor;
    4: gravity PopupGravity;
    5: offset fuchsia.math.Vec;      // `Vec_` in the Rust bindings only -- §17.1
    6: constraint_adjustment ConstraintAdjustment;
};

type CreatePopupError = flexible enum {
    /// `parent_view_ref_koid` is not a live window, shell surface, or popup.
    NOT_A_SURFACE = 1;
    /// The caller is at the popup limit, or the chain is too deep.
    LIMIT_EXCEEDED = 2;
    /// Zero size, or a rectangle that cannot be placed on any display.
    INVALID_POSITIONER = 3;
};

/// One popup's lifetime. Deliberately a channel rather than an id:
/// closing it from the client destroys the popup, and closing it from the
/// window manager after `OnDismissed` is how a dismissal cannot be missed.
/// Not `@discoverable` — it is only ever reached through `CreatePopup`, so it
/// does not enter the four-protocol shell budget.
closed protocol Popup {
    /// Re-place the popup. The anchor rectangle moved (the widget scrolled),
    /// or the content resized. Cheaper and less flickery than destroy+create,
    /// and it is what makes an autosizing menu possible.
    strict Reposition(struct { positioner Positioner; });

    /// The window manager dismissed this popup: a press outside it and outside
    /// its chain, Escape, the parent going away, a workspace switch, or the
    /// parent losing focus. The client must drop the popup's view; the window
    /// manager closes this channel immediately afterwards.
    strict -> OnDismissed();
};

// added to WindowSelf:

    /// Requests a popup surface anchored to one of the caller's own surfaces.
    ///
    /// `parent_view_ref_koid` may name a window, a shell surface, or another
    /// popup the caller owns — a submenu is a popup whose parent is a popup,
    /// and the whole chain dismisses together.
    ///
    /// A popup never takes keyboard focus and never appears in
    /// `WindowManager.WatchWindows`. It is not a window: it has no title, no
    /// state, no workspace of its own, and no chrome beyond a shadow and
    /// rounded corners.
    strict CreatePopup(resource struct {
        parent_view_ref_koid uint64;
        positioner Positioner;
        popup server_end:Popup;
    }) -> (resource struct {
        view_creation_token fuchsia.ui.views.ViewCreationToken;
    }) error CreatePopupError;
```

`CreateToplevel` is unchanged on the wire. Its **implementation** gains the
annotations it already documents, and its quota is re-keyed (§0.2, §0.3).

### 3.1 Why a channel and not an id

Every other `WindowSelf` method is one-way and koid-addressed, and that is
right for advisory soft state (a title, a decoration declaration, an activation
request). A popup is not soft state: it has a lifetime, exactly one interested
party, and a dismissal the client *must* observe or it leaks a Flatland view
and shows a stuck menu. A channel gives lifetime for free in both directions —
client drop is destroy, WM drop after `OnDismissed` is dismiss — and needs no
id space, no `pending_popups` parking, and no "unknown ids are ignored" clause.
The koid identity convention still names the *parent*, because the parent is
pre-existing state the caller must prove it owns.

### 3.2 Dismissal is free because the WM owns the pointer

G4 gave the WM an infinite hit region and every mouse sample. Deciding "this
press is outside the popup chain" is a hit test the WM already performs on
every press to route it, so outside-click dismissal costs **one extra
comparison per press** and needs no client cooperation, no serial, and no
Wayland-style grab. This is the second time G4's pointer ownership has turned a
protocol problem into an arithmetic one (C6a's `StartMove` validation was the
first).

### 3.3 Closing: the window manager must ask before it kills

Today it does not. `wm.rs::dismiss_tile_by_id` (`:6412`) calls
`view_controller.shutdown_with_epitaph(zx::Status::OK)` and starts D2's closing
fade, unconditionally — for C2's close button, for `WindowManager.Close(id)`
from a dock, for every route. The client is never consulted and cannot be.

Two more methods on `WindowSelf`, in `WatchFocused`'s exact shape:

```fidl
    /// Fires when the window manager wants the caller's window closed: its own
    /// close button, a dock's `WindowManager.Close`, a session shutdown.
    ///
    /// Hanging get, and **asking is the declaration**: a window whose client
    /// has never called this is closed immediately, as it is today, which is
    /// what keeps every existing and foreign application working unchanged.
    /// (The same convention `WatchScale` uses -- the request is the opt-in.)
    ///
    /// The window manager does not wait indefinitely. A client that neither
    /// closes its view nor calls `CancelClose` within the close deadline is
    /// closed anyway, and a second close gesture from the user closes
    /// immediately -- the "not responding" escape hatch every desktop has.
    strict WatchCloseRequested(struct {
        view_ref_koid uint64;
    }) -> ();

    /// Declines a close the window manager just requested: the application is
    /// putting up a confirmation, or has decided not to exit.
    ///
    /// One-way and advisory, like `ActivateSelf`. Valid only while a request
    /// for this window is outstanding; anything else is ignored.
    strict CancelClose(struct {
        view_ref_koid uint64;
    });
```

WM side, all of it inside `dismiss_tile_by_id`:

- No parked `WatchCloseRequested` responder for this tile -> today's path,
  byte for byte.
- One parked -> fire it, record `close_pending: HashMap<TileId, Timestamp>`,
  return. **No epitaph, no fade** — nothing visible happens, because the
  window may well survive.
- A `CancelClose` -> drop the entry, log at debug.
- The client closing its view -> A5's existing `ClientDied` path. **No new
  teardown code**: "the client went away" is already how every window dies.
- Deadline expiry (`[layout] close_deadline_ms`, default 5000) or a second
  close gesture -> today's path, plus a WARN naming the window. The deadline is
  not optional and is not a tunable nicety: without it any client, wedged or
  hostile, holds a window on screen forever. B23a's rule — *detect, do not
  trust* — applied to a protocol instead of a scheduler.

**One behavioural fix comes with it.** `shutdown_with_epitaph` kills the
*component*, so closing an application's primary window kills every window it
owns. That is right today (one window per component) and wrong the moment
`Settings::exit_on_close(false)` exists (§4.7). So: the epitaph is sent only
when the tile is the application's **last** live window — `toplevel_owner`
already records the grouping, and a `CreateToplevel`-spawned tile has no
`view_controller` of its own, so the check is a count, not a new relation.


---

## 4. The client runtime: `run_runtime` becomes N windows

This is the largest single piece of A8 and the only place the single-window
assumption actually lives (§0.4).

### 4.1 The refactor

New file `winit_fuchsia_runtime/src/window_loop.rs`:

```rust
/// Everything `run_runtime` currently holds as loop-local state, for one
/// window. Constructed identically whether the view came from
/// ViewProvider.CreateView2 (the first window) or WindowSelf.CreateToplevel
/// (every later one).
pub(crate) struct WindowRuntime {
    koid: u64,
    window: FuchsiaWindow,          // its own Flatland session
    surface: Arc<Mutex<FuchsiaSurface>>,
    compositor: FuchsiaCompositor,
    redraw: RedrawLedger,           // B16a
    watchdog: LivenessWatchdog,     // B23b
    visibility: VisibilityState,    // B12b
    pending_frame: Option<PresentRequest>,
    presents_total: u64,
    surface_generation: u64,
    next_content_id_base: u64,
    release_tx: mpsc::UnboundedSender<u64>,
    metrics: PresentMetrics,        // now rooted at root/windows/<koid>/
    envelope: EnvelopeInspect,
}
impl WindowRuntime {
    async fn handle(&mut self, msg: Message) { /* today's match arms, verbatim */ }
}
```

`run_runtime` keeps `HashMap<u64, WindowRuntime>` and the message type gains an
address:

```rust
enum RuntimeMessage {
    CreateView(CreateView2Args),        // process-level: the bootstrap view
    Window { koid: u64, msg: Message }, // everything else
}
```

with a `WindowTx { koid, tx }` handle that stamps the address, so a pump keeps
sending a bare `Message` and cannot forget which window it belongs to. Every
pump already knows its koid (`spawn_input_pumps(&window, koid)`,
`spawn_layout_pump`, `spawn_status_pump`, the Flatland event pump, the softbuffer
present callback, and all eight `FuchsiaCallbacks` closures, which currently take
a `_window_id` they ignore) — so **stamping the koid is a rename, not a
rewiring.**

Four decisions taken while building it, each of which the one-window code did
not have to make:

- **Task lifetime is a `fasync::Scope` per window**, not `Task::detach()`.
  `Scope::drop` aborts every task in it (`executor/scope.rs:256`), so dropping a
  `WindowRuntime` cancels its four pumps and its outstanding release-fence
  watchers — which is exactly what §4.7's teardown needs, and what
  DEVELOPMENT_RECIPE asks for and the current code does not do. Retrofitting
  lifetime onto pumps in Phase 2, while also adding the spawn path, is the
  harder order.
- **One timer for the whole process, not one per window.** The design first said
  `FuturesUnordered`; the simpler shape is `WindowRuntime::next_deadline() ->
  Option<MonotonicInstant>` (the earlier of B11's trim and B12b's release), a
  global `min()` across the map, and a single `select!` arm that sweeps every
  window when it fires. It preserves B11/B12b's load-bearing property exactly —
  **no window armed, no timer at all**, so A10's wake-free idle survives — with
  no per-window future to keep alive.
- **The buffer-release fence sends straight into the main channel.** Today it
  goes through a private `mpsc<u64>` whose only consumer is a `select!` arm that
  forwards it as `Message::BufferReleased`; with N windows a bare `content_id`
  is ambiguous, because content ids are per-Flatland-session and two windows can
  mint the same one. Handing `hand_over_release_fence` a `WindowTx` instead
  removes the extra channel *and* the ambiguity. It arrives one loop iteration
  earlier than before, which is strictly less latency and cannot reorder
  anything — the destination queue is the same FIFO either way.
- **Inspect ownership moves; the tree does not.** `PresentMetrics`,
  `EnvelopeInspect`, `VisibilityInspect` and `PoolCarry` become fields of
  `WindowRuntime`, constructed from an injected `&Node` which in Phase 1 is
  `inspector.root()` — so the published tree is byte-identical and "nothing
  changes" is literally checkable. §4.2's split (per-window nodes plus process
  aggregates) lands in **Phase 2**, which is also the first moment an aggregate
  has more than one thing to aggregate.

**Acceptance for this phase is "nothing changes":** B8's ten golden crops still
pass at `worst = 0`, and the B17/B16c/B11 counters read the same on the same
scenario. C5a is the precedent — a pure refactor whose acceptance was a
zero-pixel diff, and where the pixel diff, not the counters, is what caught the
one regression.

### 4.2 Inspect: keep the aggregates where they are

Per-window state means per-window counters, and B8's harness, B7's tooling and
H6's future baselines all read fixed paths like
`root/present_pipeline/presents_total`. Moving them breaks all three silently.
So: per-window nodes at `root/windows/<koid>/{present_pipeline,damage,
buffer_pool,envelope,visibility}`, **and** the existing process-level paths
retained as sums. A single-window app's tree then reads identically to today,
which is also what keeps B8 honest.

### 4.3 `create_window` must round-trip synchronously

`iced_winit` handles `window::Action::Open` with
`event_loop.create_window(window_attributes).expect("Create window")`
(`libcosmic/iced/winit/src/lib.rs:420-470`, dispatched from `:2137`) — on the
winit thread, synchronously, with a panic on failure. Every other winit backend
can satisfy that because its display connection is on the same thread. Ours is
not: the Flatland session lives on the runtime worker thread's
`fasync::LocalExecutor`.

So `winit-fuchsia` grows a process-level spawner beside its existing registry:

```rust
pub struct FuchsiaSpawner {
    /// Called from `create_window` when no pre-registered view is pending.
    /// Blocks the winit thread until the window manager has allocated a
    /// toplevel and the runtime has bound a view to it; returns its koid.
    pub spawn_toplevel:
        Arc<dyn Fn(&WindowAttributes) -> Result<u64, String> + Send + Sync>,
}
pub fn register_spawner(s: FuchsiaSpawner);
```

`ActiveEventLoop::create_window` becomes: *claim a pending koid if there is one
(the bootstrap window, unchanged); otherwise call the spawner, then claim.* The
spawner's implementation in the runtime is a `std::sync::mpsc` request/reply
pair across the two threads.

**Deadlock analysis.** The runtime thread never blocks on the winit thread —
its only cross-thread waits are the bootstrap `oneshot` (sent once, before the
winit loop exists) and unbounded channel sends. So a blocking wait in the other
direction cannot close a cycle. The wait is bounded by a timeout anyway
(5 s), and a timeout returns `Err`, which iced turns into a panic. That is
acceptable and matches every other platform, where `create_window` failure is
also fatal — but it means the *expected* failure, `LIMIT_EXCEEDED`, must not
reach that path: the runtime pre-checks its own count and refuses locally,
returning an `Err` that libcosmic can be taught to surface. **Open item**, §9.3.

### 4.4 Do not start a spawned window's pumps before `create_window` returns

E0a — "a CSD window can come up believing it is unfocused" — is exactly this
bug in the bootstrap window: `inject_focus` runs from the focus pump as soon as
the view exists, which can precede `create_window`, and an injected event
addressed to a `WindowId` the loop has not created goes nowhere. The WM never
re-sends, because focus never *changes*.

For spawned windows the race is not merely possible, it is *guaranteed* to be
tight: the runtime creates the view inside the spawn round trip, and
`create_window` returns microseconds later. So the rule is structural — the
spawn reply carries the koid, and the runtime starts that window's input,
focus, layout and status pumps only after it has been acknowledged by the winit
thread. **This is also the shape of E0a's fix**, and A8 should land it for the
bootstrap window too rather than leaving one window on the old ordering.

### 4.5 A spawned window must declare its own decorations, or it gets two header bars

`winit_fuchsia_runtime/src/lib.rs:672-692` sends **one**
`WindowSelf.SetDecorations(koid, CLIENT_SIDE)` before the message loop, for the
bootstrap window. C6 makes that declaration **per window koid** — it has to,
because decoration mode is a property of a window, not of a process, and the WM
parks it in `pending_decorations` against the koid until the `ViewRef` resolves.

So a spawned toplevel that does not declare gets `SERVER_SIDE`, which is the
documented default for "any window that does not say otherwise". A libcosmic
window always draws its own headerbar, so the result is the exact defect C6 was
built to prevent: **the app's header bar with the window manager's above it.**

Upstream makes this easy to miss. `examples/multi-window/src/window.rs` passes
`decorations: false` in `iced::window::Settings` and then draws
`header_bar()` itself on secondary windows — which is correct on Wayland,
where that field reaches the compositor. On Camellia **`window::Settings` never
leaves the process**: SHELL_ARCHITECTURE §3g's finding is that a child cannot
demand geometry or decoration through any platform channel, which is precisely
why C6 minted `SetDecorations`. The field is inert here, and an app that trusts
it is drawing under a titlebar it thinks it turned off.

**Rule: the spawn path declares decorations before the winit thread is
unblocked.** It belongs in the same sequence as `register_window`, next to
`fetch_ui_scale` (which the spawned window equally needs, or it lays out at
scale 1.0 on a scaled desktop — the G1 §13 defect, where a sane fallback made a
missing declaration look like a decision). Concretely, the `SpawnToplevel`
handler does, in order: `CreateToplevel` -> `FuchsiaWindow::new` ->
`fetch_ui_scale` -> `SetDecorations` -> surface + registries -> reply. The
existing `window_self` proxy is process-wide and already held, so this is one
extra call on a channel we have, not a second connection.

**Generalisation worth stating once:** every per-window declaration the runtime
makes today runs exactly once, on the bootstrap path, and each is a latent
second-window bug. The full list is `SetDecorations` (C6), `WatchScale` (G1),
`RegisterPreferredGeometry` (A3), `SetTitle` (C1b), and the four pumps (§4.4).
Auditing that list is a Phase 2 checklist item, not a discovery to make on
device — this is B12b's lesson in a different register: *the work in such a task
is not the new state, it is auditing every predicate that could not previously
be wrong.*

### 4.6 Where a window's size and placement come from

**There is a FIDL, and it is `WindowGeometryRegistry.RegisterPreferredGeometry`
(A3).** The chain for the *first* window today:

```
Settings::default().size(Size::new(1000.0, 720.0))     // the app
  -> winit WindowAttributes.surface_size
  -> create_window  -> FuchsiaCallbacks::on_window_created
  -> Message::WindowCreated { width, height }          // runtime lib.rs:1021
  -> WindowGeometryRegistry.RegisterPreferredGeometry(koid, w, h)
  -> wm.rs:3282  parked in `pending_geometries` if the ViewRef has not resolved,
     otherwise `model.set_floating_size` + relayout            (wm.rs:3160)
```

Two things about it that matter for A8:

- **A3.5's saved state wins.** If `load_saved_window_state(component_url)`
  returns something, the registered size is *ignored* and the saved rect is
  restored (`wm.rs:3161-3175`). That is correct for one window per app and
  **wrong for N**: the store is keyed by **component URL**, so a second window
  of the same application collides with the first — both restore to one rect,
  and whichever closes last wins the write. This is a real gap A8 opens, not one
  it inherits, and it needs a per-window discriminator in the key (the
  application's own window ordinal, carried in an annotation, is the cheapest
  honest one). §9.3-5.
- **It arrives late by construction.** The WM has already created the viewport
  at its 640x480 default (`create_child_tile`, `wm.rs:3624`) before the app has
  computed anything, so the registration is a *correction* — which is fine for a
  window the session launched, because nothing was on screen yet.

**A spawned window must not use that path as its primary channel.** It has a
better one: `CreateToplevel` takes `annotations` *before* the viewport exists,
so `camellia:preferred_width` / `preferred_height` let the WM size the window
correctly on creation instead of resizing it on its second frame. Those
annotations are exactly the ones §0.2 found are currently parsed and dropped, so
fixing that is what makes secondary-window sizing work at all. The spawner
therefore translates the `iced::window::Settings` it is handed:

| `window::Settings` field | Camellia channel |
|---|---|
| `size` | `camellia:preferred_width` / `_height` annotation on `CreateToplevel` |
| `decorations` | **ignored** — `WindowSelf.SetDecorations` per koid (§4.5) |
| `position` | ignored; placement is WM policy |
| `resizable`, `min_size`, `max_size` | ignored (SHELL_ARCHITECTURE §3g: Flatland sizing is parent-authoritative and there is no size-negotiation protocol) |
| `exit_on_close_request` | inert on Camellia — see §4.7 |

`RegisterPreferredGeometry` is still sent afterwards, because it is also what
registers the *restore* size; the annotation is what gets the first frame right.

**Placement** stays WM policy, per §3g — the client sends no coordinates and
`position` is discarded. A spawned window cascades off **the window the user was
in**, which is subtler than it first looks:

- Not off A2's global counter, or a second editor window lands wherever the
  desktop's cascade happens to have reached rather than beside its sibling.
- Not off `parent_view_ref_koid` either, which is what the first build did.
  That field is the caller's **identity** — the FIDL calls it "a live window
  already owned by the caller" — and the runtime has only one koid to offer,
  because `create_window` is called by iced with no idea which window's button
  was pressed. Anchoring on it put every new window beside the *main* one
  however deep in the stack you were, which is exactly what the second FEMU
  pass reported.
- So the **window manager decides**, from something the client cannot know it
  knows: the window the user just clicked a button in is the **focused** one.
  Anchor there when it belongs to the same application, and fall back to the
  stated parent otherwise.
- And read that focus **before inserting the new tile**, because
  `Workspace::insert` sets `focused = Some(new_id)`. Reading it afterwards
  returns the window being created, the "not the new one" guard rejects it, and
  the fallback anchors on the identity window — so a *correct* focus rule still
  cascaded everything off the main window. **Third instance in this codebase of
  one shape** (D2 §10.2's one-frame flash, C5's focus-flip): *a mutator that
  also changes state a later read depends on must not run between the two.*
- Then walk (`floating::cascade_origin`) until the new window neither shares an
  exact origin with an existing one — A2's rule, which catches two spawns from
  the same anchor — **nor completely hides one**. The second half is the part
  A2 never needed: it placed every window at the same default size, so a fixed
  offset always left an edge showing. A *spawned* window carries its caller's
  requested size and is routinely larger than the window it cascades from
  (1229x922 against 864x672 in the observed case), at which point a 30 px
  offset buries that window outright. **Overlap is deliberately still allowed** —
  a cascade is made of overlap, and avoiding it would scatter windows across
  the desktop; what is refused is *total* occlusion, because a window with no
  visible pixel cannot be clicked and reads as one that never opened. The walk
  is bounded and returns its best candidate rather than looping, since on a
  crowded desktop no origin may satisfy the rule and a placed window beats a
  hung compositor.
- And it **wraps within the slack the window actually has**, rather than
  stepping until it saturates. This is the one that took three attempts. A
  spawned window is large — 1229x922 at scale 1.2 — and a 1920x1080 work area
  leaves it about **158 px of vertical slack**, so after two steps every further
  candidate clamps to the same maximum origin and the walk hands back a position
  it has already used. Worse, the clamp that produced it lives in
  `set_floating_size`, which runs *later*, from A3's registration — so the
  collision check could not see what was about to happen to its own answer. A2
  had solved this years earlier with a `%` in `Workspace::insert`; the spawn
  path had to learn it independently. **Standing lesson: a placement rule that
  only steps is a placement rule that piles up at the first boundary it meets.**
- **The step must stay constant, and the first fix for the above broke that.**
  Wrapping x and y independently with `rem_euclid` looked right in a test and
  wrong on a screen: the two slacks differ by about 4x for a large window, so
  the vertical wrapped every few steps while the horizontal kept advancing, and
  the cascade jumped forward and half-way back with a rhythm that depended on
  where the anchor sat. Restarting the run at the work area's **corner** keeps
  every gap exactly one step wherever it began. A briefly-attempted
  column-shifted variant covered more of the desktop and was dropped as more
  machinery than the problem deserved — with the corner restart, the only case
  it improved is a window so large that few distinct origins exist at all.

**Panels are a different question entirely, and have no client input.** An E1
shell surface's size and placement come from `camellia.toml` — `anchor`, `size`,
`margin`, `exclusive_zone` — and the WM sizes its viewport from that. A panel
never asks; asking is what an *applet* does of the panel (§7.3), one level down,
and there the answer is Flatland's ordinary `GetLayout()`.

### 4.7 Closing a window, and what "primary" means

**There is no primary/secondary concept in the window manager.** Every tile is
equal; `toplevel_owner` is a quota ledger consulted only on teardown (§9.1).
"Main window" is entirely a client-side notion: libcosmic's
`Core::main_window_id()`, which is `window::Id::RESERVED`.

**Closing the main window exits the whole process, by default.**
`Settings::exit_on_close` defaults true (`settings.rs:101`) ->
`Core::exit_on_main_window_closed` (`app/mod.rs:72`) -> `cosmic.rs:1249` calls
`iced::exit()` when the closed id is the main window. For a file manager or an
editor that is the wrong behaviour, and **the option already exists**:
`Settings` derives `derive_setters::Setters`, so
`Settings::default().exit_on_close(false)` is a public builder today. An app
that wants to outlive its first window sets it and takes responsibility for
exiting when its last window closes (its own `window::Event::Closed` handler,
plus `iced::exit()` when the map empties).

**Yes, use libcosmic's own close API — with one correction.** The example's
shape is right: `header_bar().on_close(Message::CloseWindow(id))` and
`iced::window::close(id)`. But libcosmic's **default** header-bar close button
does not do that: `Action::Close` calls `Cosmic::close()`, which is hard-coded
to `iced::window::close(main_window_id)` (`cosmic.rs:789, 1081`). A secondary
window built from the default `view_main` template would therefore close the
*main* window from its own close button. Any window that is not the main one
must supply its own `on_close`, exactly as `examples/multi-window` does. Worth
saying in `camellia_applet`'s and the gallery demo's comments, because the
failure is silent and looks like a WM bug.

**And `window::close` currently leaks everything on Fuchsia.** `winit-fuchsia`'s
`Window` has **no `Drop` impl**, and `unregister_window` (`lib.rs:209`) has no
caller in the backend. So today `iced::window::close(id)` removes the window
from iced's manager and emits `window::Event::Closed` while the Flatland
session, the view, the sysmem collection, the softbuffer registration and the
runtime's `WindowRuntime` all stay alive — the WM keeps showing the window,
frozen on its last frame. It has never mattered because closing the only window
calls `iced::exit()` and process teardown collects the channels.

Multi-window makes it matter immediately, so Phase 2 owes a real teardown:
`Window::drop` -> `unregister_window(koid)` + `softbuffer::unregister_view(koid)`
-> a `Message::CloseWindow { koid }` that drops the `WindowRuntime`, which drops
its Flatland proxy and closes the session. The WM then sees the view channel
close and runs A5's existing `ClientDied` path — no new WM code, because
"the client went away" is already how every window dies.

This is the third instance of one pattern in this codebase: **C6's frozen
titlebar** (released a tile without detaching its transform), **B12b's**
discovery that nothing had ever called `ReleaseImage`, and now this. *A resource
whose only teardown path has been process exit has, in effect, no teardown
path* — and it looks completely healthy until something else has to survive it.

### 4.8 How a libcosmic app handles a close, and which half is missing

libcosmic has **three** close paths, and only one of them is broken here.

1. **The CSD header-bar close button.** `header_bar().on_close(..)` in the
   default template sends `crate::Action::Cosmic(Action::Close)`, which calls
   `Application::on_app_exit(&mut self) -> Option<Message>`: return `Some(msg)`
   to intercept — put up a save dialog — or `None` to actually close
   (`cosmic.rs:1081`, `app/mod.rs:421`). **This already works on Camellia
   today**, entirely in-process, because C6 gave the app its own header pixels.
   No platform involvement, nothing to build.
2. **The compositor's close.** On Wayland, `xdg_toplevel.close` -> winit
   `WindowEvent::CloseRequested` -> `iced_winit` (`lib.rs:1369`): if the
   window's `exit_on_close_request` is set it closes; otherwise it delivers
   `window::Event::CloseRequested` and the app decides. **This is the half that
   is dead on Fuchsia** — nothing generates the event.
3. **`Application::on_close_requested(id)`.** Despite the name it is *not* a
   veto: it is called from `Action::SurfaceClosed` (`cosmic.rs:1243`), which is
   driven by `window::Event::Closed` — after the fact. Worth knowing, because
   the name invites exactly the wrong assumption.

**So the client half of the fix is one line of injection**, not a port: the
runtime pumps `WatchCloseRequested` and, when it fires, calls
`winit_fuchsia::inject_window_event(koid, WindowEvent::CloseRequested)`. Every
step after that already exists — the injection API, winit's own variant, iced's
handling, libcosmic's subscription, and the app's decision.

Three consequences worth stating:

- **`Settings::exit_on_close(false)` is the whole opt-in from the app's side.**
  `app/mod.rs:62-72` writes that one flag into *both*
  `window_settings.exit_on_close_request` (so iced asks instead of closing) and
  `Core::exit_on_main_window_closed` (so the process outlives the window).
  An editor sets it once and gets both behaviours it wants. No fork edit.
- **The runtime watches unconditionally.** It cannot see `exit_on_close_request`
  — that is iced-internal state — and it does not need to: an app that left the
  default `true` auto-closes on the injected event, which produces the same
  outcome one channel round trip later. One code path, no flag to plumb, and
  the WM's close now always runs the client's own teardown. The added latency is
  a round trip against D2's 200 ms closing fade, i.e. invisible.
- **This retires §9.3's "no client can intercept a close"**, and it is the piece
  an editor port actually needs. It is small because §4.7's teardown work is
  what it stands on: without a real `Window::drop` there is nothing for the
  client to do *with* a close request.

### 4.9 Running upstream's `examples/multi-window` unmodified

The fork vendors it at `forks/libcosmic/examples/multi-window`, and after
Phase 2 it should run **with no source changes** — `run::<MultiWindow>()`, a
per-window `HashMap`, `window::open`, `view_window(id)`, and an
`event::listen_with` subscription over `window::Event::{Opened, CloseRequested,
Closed}`. Porting it is a new crate directory: `BUILD.gn`, a `.cml` routing
`camellia.window/{WindowSelf, WindowGeometryRegistry}`, Flatland, sysmem,
`fuchsia.fonts.Provider` and the icons directory — the same manifest every
Camellia libcosmic app already has. Its own `Cargo.toml` features
(`wgpu`, `wayland`, `single-instance`) are irrelevant: it builds against the
one GN target (§5.5).

Three things it will and will not show, worth knowing before it is used as
evidence:

- **The odd/even `exit_on_close_request` split works but is not observable.**
  `iced_winit` reads the flag **per window** (`lib.rs:1371`,
  `window.exit_on_close_request`, carried from each `Control::CreateWindow`), so
  after §3.3/§4.8 the even windows auto-close on the window manager's close and
  the odd ones deliver `window::Event::CloseRequested` to the app. But the
  example's subscription maps that straight to `Message::CloseWindow(id)` ->
  `window::close(id)`, so **both end up closed and the two paths look
  identical**. It exercises the plumbing; it does not demonstrate divergent
  behaviour, and it would not on Wayland either. To *see* a refusal you need an
  app that declines — which is the §3.3 acceptance and wants a purpose-built
  fixture (a window that puts up "unsaved changes" and cancels).
- **Its main window will look undecorated.** The example draws `header_bar()`
  only on secondary windows; the main window is bare `window_content`. Our
  runtime declares `CLIENT_SIDE` for every window (§4.5), and that declaration
  is a statement about who paints, not a request — so the window manager
  correctly draws nothing, and the app correctly draws nothing either. The
  window is movable by C6's `csd_drag_band` and closable with `Mod+Q`, but it
  has no visible controls. **That is the right behaviour and a confusing
  screenshot**, so do not read it as a decoration bug. It is also a small
  argument for the fixture setting `show_headerbar` on its main window when we
  port it.
- **`window::Settings::position` and `decorations` are inert** (§4.6's table),
  so windows land where the window manager cascades them, not at
  `Point::default()`.

### 4.10 Cost

Per window: one Flatland session, one `ParentViewportWatcher`, one
`ViewRefFocused`, a mouse and a touch source, three VMOs at the B11 envelope
size, one `SwashCache`-free tiny-skia pixmap path, and one `WindowRuntime`.
At 1920x1080 with the default 256 px envelope blocks that is ~2048x1280x4x3 ≈
**31 MB of image memory per window**, which is the dominant term and is the
same term the WM already pays per client. Fonts are shared (K2 maps the VMOs
read-only, once per process). Idle cost per window is B4/B10's: zero presents,
zero raster, and five parked hanging gets (layout, status, focus, scale, close).

---

## 5. Making single-window and multi-window apps coexist

This is the question the task turns on, and the answer is **yes, in one build,
with no spike and no second toolkit target.**

### 5.1 What `multi-window` actually is

Cargo features are unified across the graph, so there is exactly one
`libcosmic` GN target with one feature set: the flag is graph-wide. That is not
a limitation, because the flag is a *capability* switch on the toolkit, not a
*mode* switch on the app. Verified in the fork:

- **It changes how `cosmic::app::run` boots.** Off: `iced::application(..)`.
  On: `iced::daemon(..)` plus a `window::Action::Open(Id::RESERVED)` task for
  the main window (`src/app/mod.rs:108-124, 141-186`).
- **It changes two signatures that no application implements.**
  `title(&self)` becomes `title(&self, id: window::Id)` and
  `set_window_title(title)` becomes `set_window_title(title, id)` — but both
  live on **`ApplicationExt`** (`src/app/mod.rs:516`), which is
  **blanket-implemented for every `Application`** (`impl<App: Application>
  ApplicationExt for App`, `:570`). The blanket impl reads `Core::title`, a
  `HashMap<window::Id, String>` in both configurations. An application never
  writes either method, so neither signature is part of its API surface.
- **The one `Application` member it adds is defaulted.**
  `view_window(&self, id) -> Element` defaults to `panic!("no view for window
  {id:?}")` (`:491`). A single-window app never reaches it; a multi-window app
  overrides it.
- **It does not change single-window behaviour.** `Settings::exit_on_close`
  defaults true, which sets `Core::exit_on_main_window_closed`
  (`src/app/mod.rs:72`), and `cosmic.rs:1249` exits the process when the main
  window closes. A daemon with one window that exits when that window closes is
  an application.

**So enabling it costs our applications nothing at all — not one line.**
`cosmic::app::run::<App>(settings, flags)` is the identical call in both
configurations. This is verified against upstream's own `examples/multi-window`,
which is vendored in the fork: its `main.rs` is nothing but

```rust
pub fn main() -> cosmic::iced::Result {
    cosmic::app::run::<MultiWindow>(Default::default(), ())
}
```

and its `window.rs` implements no `title` and no `set_window_title` — it keeps
its own `HashMap<window::Id, Window>`, opens windows with
`iced::window::open(window::Settings { .. })`, overrides `view_window(id)`, and
*calls* `self.set_window_title(name, id)` (the blanket method). Neither
`cosmic_hello_app` nor `cosmic_gallery_app` mentions either name today, so both
are untouched; `hello_world_app` is on the `iced_fuchsia` path and is not in
this graph at all.

**That is the shape every Camellia multi-window app should follow**, so an
upstream libcosmic app ports without a Camellia-specific dialect:
`run::<App>()` unchanged, a per-window map in the app, `window::open` to spawn,
`view_window(id)` to draw, and `event::listen_with` on
`window::Event::{Opened, CloseRequested, Closed}` for lifecycle.

An app is multi-window because it calls `iced::window::open` (or
`surface::action::app_window`), and single-window because it does not. Nothing
in the build forces either, and nothing in the build asks either to opt in.

### 5.2 The runtime does not need a mode either

`run_runtime` after §4.1 holds a map that usually has one entry. There is no
"single-window fast path" to preserve and no flag to plumb: the first window
arrives from `ViewProvider.CreateView2` exactly as today, and no second window
ever arrives unless the app asks for one. A single-window app's Inspect tree,
present rate, memory and golden pixels are unchanged (§4.2 is what guarantees
the first of those).

### 5.3 The one asymmetry worth naming

The first window and every later window are the same object built two ways: the
first because a *session* launched us and handed us a view token through
`ViewProvider`, later ones because *we* asked the WM for one. `FuchsiaWindow::
new` already takes only the token, so the constructor is shared; what differs
is who initiates and, per §4.4, when the pumps start. Keep those two facts in
one function with the origin as a parameter, rather than two near-identical
paths — the C6c rule (*when a request path and a UI path drive the same verb,
the request path must call the UI path's function*) applied to construction.

### 5.4 Do we need a spike?

**Not for the feature question** — §5.1 answers it from the source. There are
two genuinely unknown things, and both are cheap to settle *inside* Phase 1
rather than before it:

1. Does a second Flatland session in one process behave under the WM's G4
   injector, keyboard interposer and A7 stacking? Expected yes (the WM cannot
   tell two views from one process apart from two views from two processes, and
   `camellia_play` already runs a second session in-process), but it is a
   five-minute check once a second window exists.
2. Does the synchronous `create_window` round trip actually complete under the
   WM's present pacing? The WM answers `CreateToplevel` from its message loop,
   which on FEMU turns at the ~11 Hz frame signal in the worst case, so a
   ~90 ms stall on the winit thread during window creation is the expected
   figure. That is fine for a user gesture, and it is *measurable* rather than
   speculative.

Both are acceptance items in Phase 1, not a preceding spike.

### 5.5 Why the flag cannot be chosen per app, and why that does not matter

Worth stating plainly, because it is the first question the plan invites.

**In ordinary Rust, features are per-dependency-declaration but additive and
unified.** Two crates in one build graph that depend on `libcosmic` with
different features do not get two `libcosmic`s; Cargo builds **one**, with the
union. Genuinely different feature sets come only from separate compilation
units — separate workspaces, or separate `cargo build` invocations.

**In this tree there is not even that choice.** Camellia is built in-tree with
GN, not Cargo: `third_party/rust_crates/Cargo.toml:182` carries exactly one
`libcosmic` entry, and `cargo-gnaw` turns it into exactly one GN target with one
feature set. Every Camellia app links that target. There is no supported way to
emit two feature variants of one crate version, and attempting it re-enters the
`fx update-rustc-third-party` policy gates for no benefit.

| | Possible in this build? |
|---|---|
| Different libcosmic features per app | **No** — one GN target, one feature set |
| A multi-window app and a single-window app together | **Yes** — behaviourally, not by feature |
| `applet` enabled for some apps | **No, and not for any app** — it does not compile on Fuchsia at all (§6.4) |

That is fine because every feature A8 turns on is a **capability**, inert until
an app calls it. `multi-window` leaves a single-window app behaving identically
(§5.1); `surface-message` and `autosize` add APIs nobody has to use; `about` has
been on since before this task and costs nothing to the apps that ignore it. An
app is multi-window because it calls `window::open`, and single-window because
it does not — a runtime fact, not a build-time one. `applet` is the one feature
that could not be a global switch even if we wanted it, which is exactly why
`camellia_applet` is a separate crate rather than a feature flip.

### 5.6 What `multi-window` costs an app that never uses it

Close to nothing, because it is a **swap, not an addition**: libcosmic `#[cfg]`s
one boot path *or* the other, so an app gets `iced::daemon` **instead of**
`iced::application`, not both. Daemon keeps a `HashMap<window::Id, ..>` where
application keeps one field — and `Core::title` is already a
`HashMap<Id, String>` in both configurations. Expect a few KB of binary and one
hash lookup per window-level operation; nothing on the raster, present or input
hot paths, so none of B4/B10/B16/B17's measured properties can move.

**And it costs an application zero source changes** (§5.1) — the signatures that
change belong to a blanket-implemented extension trait, and the one new
`Application` member is defaulted. That is the number to quote when someone asks
what enabling this costs: nothing in the apps, a few KB in the binary.

**Correction of record.** Earlier drafts of this design, and the conversation
that produced it, twice claimed "two mechanical signature edits per app". That
was wrong: it read `ApplicationExt` as `Application`. The upstream
`examples/multi-window` — vendored at `forks/libcosmic/examples/multi-window` —
is the disproof, and it is worth keeping the pointer here because the mistake is
easy to repeat from the `#[cfg]` blocks alone.

---

## 6. The libcosmic feature audit

| Feature | Verdict | Why |
|---|---|---|
| `about` | **already on, already works** | §6.1 |
| `multi-window` | **enable** | §5 |
| `surface-message` | **enable, with a two-line fork re-gate** | §6.2 |
| `autosize` | **enable** (pulled by `surface-message`'s siblings anyway) | §6.3 |
| `applet` | **never** — reimplement as the `camellia_applet` crate (§6.4) over the `camellia.applet` protocol (§7.5) | §6.4 |
| `applet-token` | **never** — requirement already met by E0 | §6.5 |
| `wayland`, `x11`, `dbus-config`, `single-instance`, `desktop` | stay off | Linux/Wayland only |

### 6.1 `about`

Already in our feature list (`third_party/rust_crates/Cargo.toml:182`:
`features = ["winit", "about"]`), and entirely in-surface: `widget::about()`
builds a column of sections, and `app::context_drawer::about()` wraps it in a
context drawer (`src/widget/about.rs:98`, `src/app/context_drawer.rs:17-24`).
No window, no surface, no capability. **Deliverable is a demo, not a port:** an
About page in `cosmic_gallery_app` with real Camellia metadata, which also
exercises K1's icon path (`link-symbolic` and friends) and C1b's title feed.

One policy decision it forces: `on_url_press` has nowhere to go — Fuchsia has
no URL handler and Camellia's web view is blocked (web_view_app/README.md). v1 copies the
URL to the clipboard once `camellia.clipboard` exists, and until then shows the
URL as selectable text rather than pretending the button works.

### 6.2 `surface-message`

**In one line:** it lets an app open a secondary surface — a second window, a
menu — and hand the toolkit **its own view function** for it, as a closure,
instead of branching inside the app's single `view()` on "which window am I
drawing?".

The feature gates `widget::responsive_menu_bar` and the
`Cosmic::surface_update` dispatch; the half that matters to us is
`surface::Action::Window` / `AppWindow`, which is what a multi-window editor
actually wants — one window per file, each with its own view, without a match
on window id threaded through the whole UI.

**The blocker is incidental and small.** Those two match arms are
`#[cfg(wayland_platform)]` (`src/app/cosmic.rs:321, 358`) but their bodies are
pure iced — they downcast the boxed settings and call `self.get_window(..)`,
which ends in `iced_runtime::window::Action::Open`. Not one Wayland symbol.
Same for their constructors, `surface::action::app_window` and `simple_window`
(`src/surface/action.rs:63, 95`). The fork edit is to re-gate those items on
`feature = "surface-message"` instead of `wayland_platform`, leaving every
genuinely Wayland variant (`Subsurface`, `Popup`, `LayerShell`, their destroy
arms, `corner_radius`) exactly as it is.

**Corrected 2026-09-06, before building it: that is six sites, not four, and
the sixth is the one that matters.** `Cosmic::view(id)` reads `surface_views`
under `#[cfg(all(wayland_platform, target_os = "linux"))]`
(`app/cosmic.rs:747`), so with only the constructors and the dispatch arms
un-gated a window would open and then **ignore the view function it was given**,
falling through to the application's ordinary `view_window(id)`. The full list
is `surface/action.rs:63,95` (the constructors), `app/cosmic.rs:321,359` (the
`AppWindow`/`Window` arms), `app/cosmic.rs:1720` (`get_window`, itself gated,
though its body is pure iced) and `app/cosmic.rs:747` (the view dispatch).

**Which raises the question of whether it is worth it at all.** The feature's
benefit is ergonomic rather than capability: an app can already open any number
of windows with `iced::window::open` and draw them from `view_window(id)`
against its own map, which is exactly what upstream's `examples/multi-window`
does and what Camellia's fixture does. `surface-message` only saves threading
that map through. Six fork edits — every one of them a permanent rebase
conflict on a file libcosmic actively develops — is a lot to pay for that, so
**phase 2b builds close arbitration first and leaves this as a decision.**

### 6.3 `autosize`

**In one line:** a container that measures its content and asks the surface to
shrink-wrap to exactly that size — how a menu ends up as tall as its items
rather than as tall as somebody's guess.

Outside Wayland, `widget::autosize` is a pure measuring container; only its
`RequestResize` handling is `#[cfg(wayland_platform)]`, and that calls
`clipboard.request_logical_window_size` (`src/widget/autosize.rs:172-181`).
So autosize *lays out* correctly on Camellia today and simply never asks anyone
to resize. For applet popups that matters, because a menu's height is its
content's. The Camellia answer is `Popup.Reposition` with a new size, driven
from the applet's own layout — a small `#[cfg(target_os = "fuchsia")]` branch
in the same `update` is the natural place, and it is optional: a v1 applet may
pass an explicit size and skip it. Deferred to Phase 4.

### 6.4 `applet` — why it cannot be ported, and what replaces it

`applet = ["autosize", "winit", "wayland", "tokio", "cosmic-panel-config",
"ron", "multi-window"]`. Four hard blockers, in ascending order of severity:

1. `src/applet/mod.rs` opens with `use crate::cctk::sctk;` and
   `use iced_runtime::platform_specific::wayland::popup::{SctkPopupSettings,
   SctkPositioner};`, and `get_popup_settings` returns an `SctkPopupSettings`
   built from xdg `Anchor`/`Gravity`.
2. `applet_tooltip` is a Wayland **subsurface**.
3. `Context::default()` reads `COSMIC_PANEL_SIZE`, `_ANCHOR`, `_SPACING`,
   `_BACKGROUND`, `_OUTPUT`, `_NAME`, `_PADDING_OVERLAP` from the environment —
   a handshake cosmic-panel performs when it *spawns a process*. We create
   components, not processes.
4. `cosmic-panel-config` is `{ git = "https://github.com/pop-os/cosmic-panel" }`
   — a subcrate of a **GPL-3.0** repository, pulled in only for three enums
   (`PanelAnchor`, `PanelSize`, `CosmicPanelBackground`). Taking it would put a
   GPL dependency in the Camellia graph. Per SHELL_ARCHITECTURE §7 that is
   exactly the line we do not cross.

Meanwhile roughly 80% of `applet::Context` is portable and worth having:
`suggested_size`, `suggested_padding`, `suggested_window_size`,
`window_settings`, `is_horizontal`, `icon_button`, `icon_button_from_handle`,
`text_button`, `button_from_element`, `popup_container`, `autosize_window`,
`theme`, `text`, plus the free functions `menu_button`, `padded_control`,
`menu_control_padding`, `style`. All pure libcosmic/iced.

So: **a new BSD crate `camellia_applet`** — a thin layer *on top of* libcosmic,
not a replacement for it. It links libcosmic, `cosmic-theme` and iced, and an
applet written against it is an ordinary `cosmic::Application`. Its API
**deliberately mirrors `cosmic::applet::Context` name for name**, so applet code
written against COSMIC's own docs and examples ports nearly verbatim and the
GPL cosmic-applets stay usable as *behavioural* references (SHELL_ARCHITECTURE
§7). Only three things get Camellia replacements, because only three touch a
display server: `get_popup_settings` (xdg positioner -> our `Positioner`),
`Context::default()` (`COSMIC_PANEL_*` env vars -> structured config), and
`applet_tooltip` (a Wayland subsurface -> in-surface, or a popup). Everything
else is transcribed Same trade C2 made for libcosmic's control glyphs
and G4.1 made for the cursor atlas — take the *values and the shape* from the
MPL source, write our own code around the parts that touch a display server.
Its API:

```rust
pub struct Context { pub size: Size, pub anchor: PanelAnchor, pub spacing: u32,
                     pub panel_type: PanelType, pub suggested_bounds: Option<Size>, .. }
impl Context {
    pub fn from_config() -> Self;                 // structured config, not env vars
    pub fn suggested_size(&self, symbolic: bool) -> (u16, u16);
    pub fn icon_button<'a, M: Clone + 'static>(&self, name: &'a str) -> Button<'a, M>;
    pub fn popup_container<'a, M: 'static>(&self, content: ..) -> Autosize<..>;
    /// The Camellia replacement for `get_popup_settings`: build the positioner
    /// for a menu hanging off this applet's own bounds.
    pub fn popup_positioner(&self, anchor_rect: RectU, size: SizeU) -> Positioner;
}
pub fn run<App: cosmic::Application>(flags: App::Flags) -> iced::Result;
```

`PanelAnchor`, `PanelSize` and `CosmicPanelBackground` are re-declared in
`camellia_applet` (three enums, ~30 lines) rather than depending on
cosmic-panel-config. `run()` mirrors `applet::run` minus the Wayland bits: the
same `core.window.show_headerbar = false`, `sharp_corners = true`,
`app_type = AppType::Applet` settings, so an applet renders identically.

### 6.5 `applet-token`

`src/applet/token/` spawns a thread running a raw Wayland event loop
(`wayland_handler.rs`) to obtain an **xdg-activation token**, so an applet that
launches an application can hand that app permission to raise itself. On
Camellia the requirement is met and the mechanism is unnecessary: an applet is
a shell component, so it holds the **privileged** `WindowManager` capability
and can simply call `Activate(id)`; and any app can call the advisory
`WindowSelf.ActivateSelf`, which the WM adjudicates with its own focus-stealing
policy (declining into `WindowInfo.attention` rather than obeying). The token
exists to move trust across a socket that has no other identity; ours is
component routing. **Never port this.**

---

## 7. The applet host (F1)

### 7.0 Two executors, and what a "bridge" is for (2026-09-08)

Asked directly while planning phase 4: *is embedding an applet not just a
Flatland view? Why does it need a bridge?* It is, and it does not. Two separate
things had been travelling under one name (**E2a**) and they are worth pulling
apart before the build starts.

**The panel process has two executors, not one.**

| | Runs on | What lives there |
|---|---|---|
| iced world | main thread (the winit loop) + a **1-worker tokio** runtime | `update`, `view`, messages, `Subscription`s, `Task`s |
| Fuchsia world | a worker thread running `fuchsia_async::LocalExecutor` | Flatland, sysmem, **every FIDL proxy** |

`winit_fuchsia_runtime::bootstrap()` creates that worker thread, and the panel's
iced code has never touched Flatland directly. The two cannot be merged: a FIDL
proxy makes progress only when a **fasync** executor polls it, because it
registers a Zircon handle waiter with that executor's port. Poll a FIDL future
on tokio and it never wakes.

So a "bridge" is nothing more than **a channel that lets iced code ask the
worker to do a FIDL thing and hear the answer back as an ordinary `Message`.**
The distinction that makes it small: **tokio can await a channel perfectly
well — it only cannot await a Zircon handle.**

#### The applet host has two paths, and only one of them crosses

**The pixel path needs no bridge at all.** The panel launches the applet, mints
a token pair, calls `CreateViewport`, and positions it -- entirely on the worker
thread, entirely Flatland. This is the same recursion the window manager already
performs for every window and every shell surface, and that **`camellia_play`
already performs today** as a compositor parent nesting the C++ media player.
Isolation is exactly what §7.1 claims: separate component, separate process,
separate Flatland session, and a crashing applet closes only its own.

**The control path crosses once in each direction.** iced's layout is what knows
*where the applet slot is*, and the worker is what can act on it; the worker is
what learns an applet died, and iced is what must stop drawing it. Both
directions already have a mechanism:

- **iced -> worker** is an unbounded channel that exists today; `popup::open`
  makes a *blocking* round trip across it on every menu press. No tokio
  involved, so no async problem to solve.
- **worker -> iced** has two: `winit_fuchsia`'s `EventLoopProxy::wake_up()`,
  already implemented (`event_loop.rs:213`) and already what iced's `Proxy`
  wraps; or a `Subscription` draining an `mpsc` receiver.

E2a is therefore a small public API over machinery that is already there, not a
structural change. The earlier framing of it -- as a prerequisite standing
between phase 4 and the applet host -- overstated it.

#### The options, and why §7.2's choice still stands

**A. The panel hosts applet views** (§7.1's choice). Panel owns the `applets`
collection, nests each view, positions it, and **re-injects pointer events one
hop down**, which needs `fuchsia.ui.pointerinjector.Registry`. The panel owns
its layout *and* its input routing.

**A'. The panel hosts, but the window manager injects directly.** Considered
because it would delete a capability route. **Verified rather than assumed** --
`Snapshot::IsDescendant` (`view_tree/snapshot_types.cc:52-67`) walks the parent
chain to the root, so the injector's rule is **transitive**: an applet view
nested inside the panel *is* a descendant of the window manager's view, and the
window manager could legally target it.

**But the verification argues for A, not A'.** To inject into the right view the
injector's owner must first *decide* which view a press belongs to, and that
means knowing every applet's on-screen rect. Under A' the window manager would
have to track the panel's internal layout continuously -- which is §7.2's
ownership inversion in miniature, bought for one capability line. Under A the
window manager injects into the panel and stops caring; the panel, which already
knows its own layout, routes the rest.

**What the check *is* worth is de-risking A**, and that is not small: it proves
`panel view -> applet view` is a legal context/target pair, so A's re-injection
hop will work. **It also answers an open question about `camellia_play`**, whose
nested player view receives no pointer input today -- recorded as a limitation,
now known to be an *omission* rather than a platform constraint.

**B. The window manager hosts applets and the panel says where.** Rejected in
§7.2 and still rejected: it makes a third-party applet a window-manager concern
permanently, to save one function.

**C. Applets as in-process widgets.** No isolation, no bridge, no Flatland work
-- and not what upstream COSMIC does either, where applets are separate
processes with their own surfaces embedded in the panel.

**Decision: A**, unchanged, with the descendant rule now a verified premise
instead of an assumption.

### 7.1 Topology

`camellia_panel` (an E1 shell surface, launched by the WM into `#shell`) gains
its own `applets` collection and launches each configured applet into it, then
embeds each applet's view as a Flatland **sub-viewport** of its own view. That
is SHELL_ARCHITECTURE §3a's "clean recursion through Flatland viewports; a
crashing applet cannot take down the WM", and it is the E1 pattern one level
down: the panel is to its applets what the WM is to its shell surfaces.

The panel therefore reuses E1's own logic shapes — anchored placement along the
bar, a relaunch policy with backoff, a strut-free layout — and `layout/shell.rs`
is worth reading as the template rather than reinventing the ordering rules.

### 7.2 The two capabilities the panel does not have yet

E1 needed **no** session manifest change, which was its load-bearing win. F1
needs two, and they should be stated plainly rather than discovered during the
build:

1. **`fuchsia.component.Realm`** — to `CreateChild` into its own `applets`
   collection. The WM `use`s this already; it is not offered to `#shell`
   (`camellia_wm/meta/camellia_wm.cml:108-158`).
2. **`fuchsia.ui.pointerinjector.Registry`** — G4 injects with
   `EXCLUSIVE_TARGET`, which delivers to the named target view and nothing
   else, so a view nested inside the panel receives nothing. The panel must
   re-inject one hop further down. This is the exact residue ROADMAP_WM's
   constraints already record for `camellia_play`, now becoming load bearing
   for the first time.

   **Corrected 2026-09-08 (§7.0):** the sentence above used to say G4 injects
   into the WM's *direct* children, and that is wrong about the platform.
   `Snapshot::IsDescendant` is **transitive**
   (`view_tree/snapshot_types.cc:52-67`), so any descendant is a legal target.
   The panel still needs this capability under option A, and the reason is now
   the honest one: whoever injects must first decide *which* view a press
   belongs to, and only the panel knows where its applets are.

Both are additions to `camellia_wm.cml`'s `offer` block to `#shell`, and (2)
additionally needs the session to offer `pointerinjector.Registry` to the WM in
a form that can be re-offered — verify before designing further, per the
E1 §7.4 discipline.

**Alternative considered and rejected:** letting the WM host applet views
directly and having the panel merely tell it where they go. That removes the
re-injection hop but puts the panel's internal layout into the window manager,
inverts E1's ownership rule, and makes a third-party applet a WM concern. The
re-injection hop is one function; the ownership inversion is permanent.

### 7.3 Configuring an applet

An applet needs its `Context` (bar anchor, size class, spacing, panel type)
before its first layout, and it is a dynamic component, so the manifest cannot
carry per-instance values. `fuchsia.component.Realm/CreateChild` takes
`CreateChildArgs.dynamic_offers: vector<fuchsia.component.decl.Offer>`, and
`Offer` has a `config: OfferConfiguration` variant
(`sdk/fidl/fuchsia.component.decl/offer.fidl:22, :410`) — so the modern,
correct mechanism is **structured config routed per-child**. `Context::
from_config()` then reads its own structured config, and there is no handshake
protocol at all. **Verify this end to end before committing** (E1 used
`CreateChildArgs::default()` and set no precedent here); the fallback is a
per-applet `[applet]` block in `camellia.toml` whose values the panel writes
into the applet's viewport size and passes for everything else in a small
panel-served method — which would cost protocol budget and should be avoided.

Size, at least, needs no channel: the panel is parent-authoritative over the
applet's sub-viewport, so the applet learns its rect from
`ParentViewportWatcher.GetLayout()` exactly as every Camellia client does.

### 7.4 An applet's own size in the bar

`autosize_window` is how a COSMIC applet tells the panel how much of the bar it
wants — a clock is as wide as its text, a battery icon is one icon. On Fuchsia
the panel is parent-authoritative over the applet's sub-viewport, so the applet
cannot size itself; it has to ask. That is the first of the two methods on the
applet-host protocol (§7.5), and it is the same shape as `Popup.Reposition`:
measure, then ask, then get a new `GetLayout`.

### 7.5 Applet popups: size, position, and who computes what

**Size — the applet decides, in two steps.** libcosmic's own numbers are in
`applet::Context::popup_container`:
`Limits::NONE.min_width(360).max_width(360).max_height(1000)` — a COSMIC applet
menu is a **fixed 360 px wide** with a content-driven height. Width the applet
knows up front; height it does not, and cannot, until it has laid out — and it
cannot lay out until it has a surface, whose size comes from the positioner.
Wayland breaks that circle with `autosize` -> `RequestResize` ->
`request_logical_window_size`; we break it the same way: **create at a requested
size, then `Popup.Reposition` with the measured height after the first layout.**
One extra frame. This is exactly the gap §6.3 identifies — `autosize` measures
correctly on Fuchsia and has nobody to tell — and `Reposition` is the half that
was missing, which is why it is a method rather than destroy-and-recreate.

**Position — the positioner, in xdg_positioner's vocabulary.** A clock in a top
bar: `anchor_rect` = the clock button's bounds, `anchor: Bottom`,
`gravity: Bottom`, `offset: (0, 4)`, `constraint_adjustment: SLIDE_X | FLIP_Y`.
The window manager computes the anchor point on the rect, hangs the popup off it
by gravity, applies the offset, then constrains: slide left so a right-hand
applet's 360 px menu does not run off the display, flip below->above if it would
overflow. Pure arithmetic, unit-tested off device (§10).

**The coordinate chain, and why the panel is in it.** Three frames of reference:

```
  display                      owned by the WM
    +-- panel's shell surface  placed by the WM from [[shell_surface]] config
          +-- applet viewport  placed by the PANEL, inside its own Flatland session
                +-- the button the menu hangs off, in applet-local coordinates
```

The WM owns the first two and **has no handle on the third**: the applet's view
was created by the panel, so its koid means nothing to the WM. The panel owns
the applet's offset but is not the WM. So the translation has exactly one place
it can happen, and that is the panel:

> **Rule: a popup's parent must be a surface the window manager itself owns.**
> Windows and shell surfaces qualify; an applet view does not, so the panel
> proxies with its own koid as the parent.

That means an **applet-host FIDL**, `camellia.applet`, served by the panel to
its own collection. Two methods, which is the whole protocol:

```fidl
closed protocol AppletHost {
    /// The applet's desired extent in the bar (§7.4). Advisory: the panel
    /// clamps to what the bar can give and answers with a new GetLayout.
    strict RequestSize(struct { width uint32; height uint32; });

    /// Open a menu. `anchor_rect` is in the applet's own coordinates; the
    /// panel adds the applet's offset and forwards to
    /// `WindowSelf.CreatePopup` with its own view as the parent.
    strict CreatePopup(resource struct {
        anchor_rect fuchsia.math.RectU;
        positioner Positioner;   // camellia.window's, minus anchor_rect
        popup server_end:camellia.window.Popup;
    }) -> (resource struct {
        view_creation_token fuchsia.ui.views.ViewCreationToken;
    }) error CreatePopupError;
}
```

`Popup` itself is **not** re-declared: the applet gets `camellia.window`'s own
`Popup` channel, so `Reposition` and `OnDismissed` reach the applet directly and
the panel is out of the path after creation. The panel proxies the *request*,
not the *lifetime*.

**This is a new FIDL library, and that is a real cost.** The guiding principles
budget four (`camellia.window`, `camellia.notifications`, `camellia.clipboard`,
`camellia.theme`), and `camellia.media.playback` already sits outside as the
media exception. **Decision taken: accept it, and recorded in
SHELL_ARCHITECTURE.md §3f, ROADMAP_WM.md's guiding principles and
DEVELOPMENT_RECIPE.md §1** — `camellia.applet` is a
*panel-to-applet* protocol, not a shell-to-compositor one, so it is a different
axis from the four rather than a fifth entry on the same list, and the panel
needs a channel to its applets regardless of popups (§7.3's config, §7.4's
sizing). Do not treat this as licence to mint more: the test it passed is that
the alternative put the panel's internal layout into the window manager.

**Alternatives considered and rejected.**

- *The panel registers each applet's rect with the WM*, so applet koids become
  resolvable and the applet calls `CreatePopup` directly. No new protocol — but
  the panel's internal layout becomes window-manager state, to be kept in sync
  on every applet move, resize, config reload and relaunch. It buys a budget
  line at the price of E1's ownership rule, which is the more expensive of the
  two.
- *The applet anchors to the panel directly*, given the panel's koid and its own
  offset in structured config. No proxy and no protocol — but it forces the WM's
  ownership check to accept a parent the caller does not own, which would let
  **any** application anchor a popup to the panel. Rejected on security, not on
  taste.

---

## 8. Performance impact

- **Popups.** One Flatland session and one three-VMO collection per open popup,
  created on a user gesture and destroyed on dismissal. Placement is pure
  arithmetic (§3, the constraint solver is ~40 lines and unit-testable off
  device). Chrome is C3's existing nine-sliced shadow plus C2's corner mask
  reused with no new texture — a popup allocates **no** new WM-side raster.
  Zero cost when none is open: an empty `popups` map, checked in the same place
  `shell_surfaces` is.
- **A second toplevel** costs what a second application costs the WM, because
  it *is* an ordinary tile: chrome tile, ring, shadow, frame transform. No new
  per-frame work and no new reconciler.
- **Client memory** is §4.10's ~31 MB per window at 1080p, dominated by the B11
  envelope. An app that opens ten windows pays for ten; that is the honest cost
  of real toplevels and the reason `MAX_TOPLEVELS_PER_APP` exists.
- **IPC.** Window creation is one `CreateToplevel` round trip per window, on a
  gesture. Popup creation is one `CreatePopup` round trip — two hops for an
  applet, since the panel proxies (§7.5) — plus one `Reposition` once the menu
  has measured itself. A close is one `WatchCloseRequested` firing, and a window
  that never closes never pays it. Steady state adds nothing: no polling, no
  per-frame IPC, and the parked hanging gets a second window adds (layout,
  status, focus, scale, close) are five channels sitting idle.
- **The refactor must be free.** §4.1's acceptance is byte-identical goldens
  and unmoved B17/B16c/B11 counters on a single-window scenario.

---

## 9. Security & sandboxing

- **`CreatePopup` is unprivileged and scoped by koid**, like every other
  `WindowSelf` method: the caller must name a surface it already owns, and the
  WM resolves that koid against its own tables. A koid it does not own resolves
  to `NOT_A_SURFACE`.
- **A popup cannot phish focus.** It never takes keyboard focus, never appears
  in the window list, and cannot be positioned over an arbitrary point — it is
  anchored to a rectangle inside a surface the caller owns, then constrained to
  the display. It also gets no chrome that could impersonate a window's.
- **Quota.** Popups are capped per caller (a small number — 8 open, chain depth
  4) and dismissed en masse when their parent goes away, so a runaway client
  cannot paper the screen.
- **`CreateToplevel`'s quota is fixed** (§0.3): count against the *application*
  — the root of the spawn chain, resolved through `toplevel_owner` — not
  against the immediate parent koid. Until that lands, the documented limit is
  not a limit.
- **The privilege boundary does not move.** `WindowManager` stays offered only
  into `#shell`; applets inherit it because they are the panel's children
  inside the shell subtree, which is the intended reading of "routed to shell
  components". `WindowSelf` (popups included) stays offered to everyone.
- **`camellia.applet` is served by the panel to its own `applets` collection
  and nowhere else**, so the popup proxy is reachable only by components the
  panel itself launched. The window manager still sees only the panel asking
  about its own surface, which is why the proxy costs no loosening of
  `CreatePopup`'s ownership check — the alternative that would have loosened it
  is rejected in §7.5.
- **F1's two new capabilities** (§7.2) widen the panel's sandbox. Both are
  narrow and both are already held by the WM; the panel is trusted shell code
  in the same sense E1's surfaces are.

### 9.1 What A8 deliberately does not build

The WM has **no parent relation between windows**. `toplevel_owner` is a quota
ledger, consulted only on teardown to return a slot (`wm.rs:6101`); nothing in
stacking, focus, movement, workspace assignment or lifetime reads it. Real
transient/modal dialog windows would need all of that. Per §1, they are not
being built, because libcosmic's own dialogs are in-surface and work today. If
the need appears, `toplevel_owner` is the field to grow into a real relation and
this section is the note that says so.

### 9.2 Known interactions

- **B12a/B12b parking.** A popup is never minimized and never on an inactive
  workspace (it dismisses first), so it needs no parking logic — but the
  detach sweep in `render/parking.rs` must know popups exist, or the "detached
  child named in `RemoveChild` closes the session" hazard reappears.
- **D2/D5 transitions.** A popup **fades in and out**, on D1's engine and D2's
  `Opening`/`Closing` transitions — the same catalog entries a window uses, so
  a menu appears and dismisses with the desktop's motion rather than snapping
  (requested 2026-09-05). Three constraints follow from D2's own findings, and
  none of them is new work: the fade is **opacity only**, no scale, because
  D2's scale drives translation off the transform origin and a popup's origin
  is its anchor, not its centre — an anchored surface that grows from its
  corner reads as sliding; **completion stays keyed on the opacity tick**
  (D2 §8.3), which is the one property a popup animates, so D2b §14.12's
  "signal on a step that actually moves" hazard cannot arise; and a dismissed
  popup is **un-interactive immediately** while its teardown waits for the
  fade, exactly as a closing window is — the WM forgets it in `hover` and the
  router at dismissal, not at release. Durations come from `[animations]`
  unchanged, so D6's `duration_scale = 0.0` makes popups instant and the
  operator's packaged 5.0 makes them inspectable.
  A parent window animating (minimize, workspace swipe) dismisses its popups
  first, which sidesteps the whole question of a popup riding a transform.
- **A14 / C6a drags.** A press that begins a drag also dismisses any open
  popup, before the grab is classified.

### 9.3 Open items to settle during the build

1. **`create_window` failure is a panic** (§4.3). Decide whether to teach
   libcosmic a fallible open, or to accept the panic and make the only
   expected failure unreachable by pre-checking the quota client-side.
2. **Structured config to a dynamic child** (§7.3) — verify before designing
   further.
3. **`pointerinjector.Registry` re-offer** (§7.2) — verify the session can
   route it in a re-offerable form.
4. **Popup theming.** Shadow yes, rounded corners yes, accent ring **no** (C5's
   ring means "this is a focusable window" and a popup is not). Confirm against
   a libcosmic menu rendered in-surface so an applet menu and an app menu look
   the same.
5. ~~**A3.5's saved geometry is keyed by component URL**~~ — **decided in
   phase 2a: only the window the session launched persists.** The collision is
   real and was observed on the first spawn (`ignoring preferred size 1229x922
   ... because saved state exists`): every window of an application shares its
   URL, so N windows contend for one stored rect, whichever closes last wins the
   write, and restoring it would have stomped the parent-relative cascade a
   spawned window was just placed with. A spawned toplevel therefore neither
   saves nor restores, keyed on `toplevel_owner`. Revisit if per-window
   persistence is ever wanted; it needs a discriminator in the key, and an
   app-supplied role string is the likeliest shape.
6. **The close deadline's value.** 5 s is a guess. Too short and a slow
   confirmation dialog gets overridden; too long and a wedged app leaves a
   window that will not go away. Measure a real dialog's first frame on the NUC
   before fixing it, and keep it live-reloadable in `[layout]` meanwhile.
7. **Does a declined close need visible feedback?** If an app cancels and shows
   nothing (a bug, or a dialog on another workspace), the close button appears
   dead. Options: nothing (simplest), `WindowInfo.attention` reused as the
   nudge, or a WM-side "not responding" hint after the first deadline. Decide
   with E3, which is where a user would see it.

---

## 10. Testing

### Pure unit tests (host, no device)

- **Popup placement** (`camellia_wm/src/layout/popup.rs`): the full
  anchor × gravity matrix (81 cases) against hand-computed rects; each
  constraint adjustment in isolation and in the flip→slide→resize order;
  a popup larger than the display; a chain of three resolving to display
  coordinates through a nested parent.
- **Dismissal predicate**: press inside the popup, inside its parent, inside a
  sibling popup of the same chain, outside everything; Escape; parent death;
  workspace switch. Table-driven and total, per C7's lesson — and with the
  *nested* case explicitly present, per C7 §9's.
- **Quota**: the §0.3 chain (window spawns 16, each spawns 16) must be refused
  at the application total, in a test written against the *bug* so it cannot
  regress.
- **Close arbitration** (pure): no watcher -> immediate close; a watcher ->
  request and no teardown; `CancelClose` -> the window survives and a *second*
  gesture closes immediately; deadline expiry -> closes; `CancelClose` for a
  window with no outstanding request -> ignored; the epitaph fires only on an
  application's last window.
- **Runtime**: `WindowRuntime` message handling for two windows, asserting no
  cross-talk — a `BufferReleased` for window A must not touch window B's pool.
  Extend `PresentLoopModel` rather than writing a second model.
- **`camellia_applet`**: `suggested_size`/`suggested_padding`/
  `popup_positioner` against the values transcribed from libcosmic, so a
  divergence from upstream metrics is a test failure and not a visual one.
  Include the 360 px fixed menu width and the 1000 px height cap explicitly —
  they are upstream constants, not ours, and a silent drift from them makes an
  applet menu look foreign beside an app's.
- **Applet coordinate translation** (pure, panel-side): applet-local anchor rect
  + applet offset -> panel-local, for an applet at the left, middle and right of
  a top bar and of a left bar; and the same after the panel relayouts, which is
  the case a stale offset would break.

### On-device (FEMU)

- **Phase 1 acceptance is B8 at `worst = 0`** on all ten crops, plus unmoved
  `presents_total`, `full_frames_total`, `damage_bytes_copied_total`,
  `header_*_rasters_total` on the same scenario. A refactor whose acceptance is
  "nothing changes" is checked by a pixel diff first, not last (C5a §3).
- **Phase 2:** `cosmic_multi_window_app` (§4.10) opens a second window; both are draggable,
  resizable, focusable and closable independently; closing the second leaves
  the first alive; closing the first exits the app; `tiles = 2` and E0's
  snapshot lists two windows with distinct titles. **`chrome_tiles = 0` with two
  windows open** — the counter C6's own QA needed, and the only mechanical check
  that catches §4.5's two-header-bars defect; a visual check cannot, because a
  libcosmic header bar and a WM header bar look deliberately alike (C2 §11).
  Both windows report the desktop scale, not 1.0 (§4.5's second item). The
  second window opens **at its requested size**, not at 640x480 followed by a
  resize (§4.6). Closing it leaves **no** frozen window on screen and drops
  `tiles` to 1 (§4.7) — the check that catches the missing teardown, and one a
  screenshot alone would pass if the window happened to be behind the other.
  A close on a window whose app declines leaves it on screen with its dialog up;
  a close on an app that has wedged still goes away after the deadline, with the
  WARN naming it.
- **Phase 3:** an applet menu opens below its button, is clipped by nothing,
  dismisses on an outside click and on Escape, and re-opens; a submenu chains
  and dismisses with its parent; `Mod+F` on a window still covers the panel and
  a popup over a fullscreen window still shows (the E1 §7.7 attach-order check,
  extended).
- **New B8 goldens:** a two-window scene and an open applet menu. Both are
  settled scenes, which is what B8 pins; the *transitions* are a hand pass at
  `duration_scale = 5.0`, per D2 §10.5.

**The standing FEMU limits apply.** No input can be synthesised here at all, so
every popup interaction is hand-verified with a real mouse, and smoothness is
unjudgeable until H0. Budget the hand pass into the acceptance rather than
discovering it at the end.

---

## 11. Phasing

Each phase leaves a working desktop.

- **Phase 0 — the tokio executor (done 2026-09-05).** Switched iced's
  `executor::Default` from `futures::executor::ThreadPool` to a 1-worker tokio
  runtime. This answers the project's own open **L3** ("Confirm the async
  executor feature", `third_party_patches/README.md`) and unblocks
  `iced::time::every`, which F2's clock and E5's toast timeouts need and which
  does not exist under `thread-pool` — `backend::default::time` is an *empty*
  module there. It also drops ~8 idle threads per app to 1 (`ThreadPool::new()`
  sizes itself `max(1, num_cpus)`).
  **Four things came out of it:**
  **(1) libcosmic's own `tokio` feature is the wrong lever.** It expands to
  `["dep:tokio", "ashpd?/tokio", "iced/tokio", "rfd?/tokio", "zbus?/tokio",
  "cosmic-config/tokio"]` — five of those six are Linux desktop plumbing
  (D-Bus, XDG portals, file dialogs). Enabling it drags `rfd`, `zbus` and
  `ashpd` into cargo's *resolve* graph even though they are never activated (a
  weak `dep?/feature` reference still needs a resolvable manifest), and each
  fails against this tree's stubbed `windows-sys`. It is fixable with three
  `empty/` null forks, but none of it is wanted.
  **(2) `iced/tokio` was a no-op in this fork.** The port had stripped tokio
  out of iced in three places: `iced/Cargo.toml` rewires
  `tokio`/`smol`/`async-std` to `["iced_futures/thread-pool"]`,
  `iced_futures`'s tokio dependency is commented out with no `tokio` feature at
  all, and `iced/runtime/Cargo.toml:35` hard-enables `thread-pool`. So the
  change is a **fork edit**, not a feature flip: restore the dependency and the
  feature in `iced/futures/Cargo.toml`, then select it from the consumer
  manifest with `iced_futures = { version = "0.14", features = ["tokio"] }`.
  `backend::default` prefers tokio over thread-pool, so nothing had to be
  removed.
  **(3) `Runtime::new()` does not work on Fuchsia, and this had to be measured.**
  It is `new_multi_thread().enable_all()`, and `enable_all` builds the
  epoll-backed IO driver whenever tokio's `net` feature is compiled in
  (`builder.rs:377-382`). Feature-gating cannot avoid it — tokio is one GN
  target and other in-tree consumers need `net`, so the features unify. On FEMU
  the app died at start-up with `the futures executor could not be created`.
  The fix is a `cfg(target_os = "fuchsia")` branch in iced's tokio backend
  building `new_multi_thread().worker_threads(1).enable_time()`: the time
  driver is the only one wanted, and it has no epoll dependency.
  **(4) Verified on FEMU, and closed out by the operator's own pass.**
  Mechanically: `cosmic_gallery_app` launches, renders (29 distinct sampled
  colours, libcosmic `#1b1b1b` over the scaled desktop) and **idles at
  `presents_total = 6`, frozen across 10 s untouched**. Then hand-verified,
  which is what the acceptance rests on — B8's goldens pin *settled* scenes and
  an executor swap is exactly the kind of change that would show in the frames
  between (D2 §10.5): `cosmic_gallery_app` and `cosmic_hello_app` both behave
  normally, **B12b's parking still works** (move a window to another workspace
  and its `presents_total` stops), **B10's idle property still holds**
  (`presents_total` freezes when untouched), and the window manager's own
  controls and tiling are unaffected — as they must be, since the WM is a
  separate process that links no toolkit.
  **Animations were the specific regression risk and are structurally immune:**
  they are clocked by `Shell::request_redraw_at` -> `ControlFlow::WaitUntil` ->
  `winit-fuchsia`'s `recv_timeout`, and `window::frames()` is
  `event::listen_raw` fed by `runtime.broadcast()`'s direct `try_send` — no
  executor spawn anywhere on that path.
  **What the executor swap does and does not reach.** The pool only ever ran
  subscription streams and `Task::perform` futures; with our feature set
  libcosmic registers essentially one subscription (`listen_with` over window
  events), the rest being behind `wayland_platform`/`applet`/`single-instance`/
  `xdg_portal`, all off. The single behavioural difference is that a *blocking*
  call inside a subscription now stalls the only worker rather than one of
  `num_cpus`; nothing in our graph blocks, and upstream treats one worker as
  normal (`cosmic::executor::single::Executor` hard-codes `worker_threads(1)`).
  Three hazards were checked and cleared: `block_on` (three call sites; the one
  that is now tokio's runs on the winit main thread, not a worker, so it cannot
  panic), `enter()` (a no-op under `thread-pool`, and under tokio the runtime
  context that `tokio::time` will *require* — `Runtime::track` already wraps
  subscription creation in it), and `time::every` (**nothing calls it today**,
  because it could not compile against an empty module — so tokio adds
  capability without touching one existing call site, which is why the
  regression surface was small).
  **Losing the IO driver costs nothing here:** the only `tokio::net` use is
  `src/process.rs`, gated on libcosmic's `process` feature, which BUILD.gn
  confirms is off. Were something to reach for it, the failure would be a loud
  runtime panic ("there is no reactor running"), not a silent wrong answer.
  Blessed: two files in `forks/libcosmic/iced/futures/` plus a regenerated
  `cargo-toml.patch`. **`a11y` was not attempted** — it needs `accesskit 0.22`
  vendored (not in the tree) and `iced_winit/a11y` pulls `accesskit_winit`,
  whose non-Windows/macOS adapter wants AT-SPI over D-Bus; that is a separate
  task through the OSRB gates, and SHELL_ARCHITECTURE already lists a11y as
  deferred.
- **Phase 1 — the runtime refactor (done 2026-09-05).** `WindowRuntime`, the
  addressed message envelope, a `fasync::Scope` per window, one process-wide
  deadline timer, and the release fence sending straight into the main channel.
  Inspect **ownership** moves into `WindowRuntime`; the published tree is
  unchanged (§4.1). No feature flags changed, no app changes, no WM changes.
  Acceptance met: **nothing changed** — B8 at 10/10 crops (9 bit-exact), the
  Inspect tree identical, 127 unit tests green, and an operator FEMU pass
  covering the dynamic paths the goldens cannot. `lib.rs` 1510 -> 545 lines.
  See §13.
- **Phase 2 — a second toplevel.** Enable `multi-window` and
  `surface-message`; the four-attribute fork re-gate (§6.2); `FuchsiaSpawner`
  and the synchronous round trip; the pump-ordering rule (§4.4); the
  per-window declaration audit (§4.5 — decorations, scale, geometry, title);
  spawn-time sizing through `CreateToplevel` annotations and parent-relative
  cascade (§4.6); **real window teardown** (§4.7); **`WatchCloseRequested` /
  `CancelClose` and the last-window epitaph rule** (§3.3, §4.8); the WM's
  `CreateToplevel` annotation and quota fixes (§0.2, §0.3). **No existing app
  changes** (§5.1); the fixture is upstream's own `examples/multi-window`,
  ported unmodified as `cosmic_multi_window_app` (§4.9). Acceptance: §10
  Phase 2. **This is the phase that answers the multi-window question and can
  ship alone.**
- **Phase 3 — popups.** `camellia.window`'s `Positioner` / `Popup` /
  `CreatePopup`, `layout/popup.rs`, the popup map and its attach order,
  dismissal in the pointer and keyboard paths, shadow, corners, and the D2
  opacity fade in and out (§9.2). No client
  depends on it yet, so it lands behind its own tests — its first real consumer
  is an application context menu that overflows its window, which is reachable
  without the panel.
- **Phase 4 — the applet host and `camellia_applet`.** The panel's `applets`
  collection, sub-viewport embedding, pointer re-injection one hop down, the two
  capabilities `#shell` does not yet hold (§7.2), structured config (§7.3), the
  `camellia.applet` FIDL and its popup proxy (§7.5), the crate itself (§6.4),
  and F2 (clock) as its first consumer and proof. Depends on **E2** existing and
  on Phase 3's popup class.
- **Phase 5 — `about`.** A demo page in `cosmic_gallery_app`. Independent of
  everything above; can land any time.

**Dependency note:** Phases 1–3 depend on nothing unlanded, and each depends on
the one before. Phase 4 depends on Phase 3 and on **E2**, which is the panel.
Phase 5 depends on nothing at all and can land first if a quick win is wanted.

---

## 13. Phase 1 build design (2026-09-05)

The one place the single-window assumption lives (§0.4). Acceptance is that
**nothing changes** — B8's ten crops at `worst = 0` and the B7/B11/B16c/B17
counters unmoved on a single-window scenario — so every decision below is taken
to keep the diff mechanical and the observable behaviour identical.

### 13.1 The addressed envelope

```rust
pub enum RuntimeMessage {
    CreateView(CreateView2Args),        // process-level: the bootstrap view
    Window { koid: u64, msg: Message }, // everything else
}

#[derive(Clone)]
pub struct WindowTx { koid: u64, tx: mpsc::UnboundedSender<RuntimeMessage> }
impl WindowTx { pub fn send(&self, msg: Message); }
```

`WindowTx` is what every pump and callback holds, so a sender **cannot forget
which window it belongs to** — the koid is stamped by the handle rather than by
each call site. The pumps keep taking a `Message`, which is what makes this a
rename rather than a rewiring.

### 13.2 `WindowRuntime`

`winit_fuchsia_runtime/src/window_loop.rs`. Every one of `run_runtime`'s
loop-local variables becomes a field; every `match msg` arm becomes a line of
`handle`; the post-message present/render/arm block becomes `pump`.

| Was (loop-local) | Becomes |
|---|---|
| `window`, `shared_surface`, `compositor` | fields |
| `redraw`, `watchdog`, `visibility`, `pending_frame` | fields |
| `presents_total`, `surface_generation`, `next_content_id_base` | fields |
| `retired_surfaces`, `surface_needs_present`, `pool_starved` | fields |
| `release_flush_pending`, `trim_deadline`, `release_deadline` | fields |
| `window_self`, `last_title` | fields |
| `present_metrics`, `envelope_metrics`, `visibility_metrics` | fields (§13.5) |
| `observe_liveness(...)` free fn, 9 args | `self.observe_liveness()` |
| the `select!` arms | `handle(msg)` / `on_deadline(now)` |
| the trailing present/render/arm block | `pump()` |

### 13.3 Task lifetime: one `fasync::Scope` per window

`Scope::drop` aborts every task in it (`executor/scope.rs:256-267`), so dropping
a `WindowRuntime` cancels its four pumps *and* any outstanding release-fence
watchers. That is what §4.7's teardown needs and what DEVELOPMENT_RECIPE asks
for; the current code detaches, which is a leak the moment a window can close.
`spawn_input_pumps` and the five `spawn_*` helpers in `input.rs` take a
`&fasync::ScopeHandle`; `hand_over_release_fence` takes one too.

### 13.4 One process-wide deadline timer

`WindowRuntime::next_deadline()` returns the earlier of B11's trim and B12b's
release; the loop takes the `min()` across the map and arms **one**
`fasync::Timer`. On fire, every window is offered `on_deadline(now)` and decides
for itself. This preserves the property both features were built around — **no
window armed, no timer at all**, so A10's wake-free idle survives — without a
per-window future to keep alive, and it is simpler than the `FuturesUnordered`
§4.1 first proposed.

### 13.5 Inspect: ownership moves, tree does not

The metrics structs become `WindowRuntime` fields built from an injected
`&Node`, which in Phase 1 is `inspector.root()`. The published tree is therefore
**byte-identical**, which is what makes "nothing changes" literally checkable.
§4.2's per-window nodes plus process aggregates land in Phase 2 — the first
point at which an aggregate has more than one thing to aggregate.

### 13.6 The release fence loses its private channel

Today the fence watcher sends a bare `content_id` down an `mpsc<u64>` whose only
consumer is a `select!` arm that re-sends it as `Message::BufferReleased`. With
N windows a bare id is ambiguous — content ids are per-Flatland-session, so two
windows can mint the same one. Handing `hand_over_release_fence` a `WindowTx`
removes the extra channel *and* the ambiguity. It arrives one loop iteration
earlier than before, which cannot reorder anything (same FIFO either way) and is
strictly less latency.

---

## 14. How tokio works on Fuchsia, and why it replaced the thread pool

Reference for phase 0. Written down because every part of it was a question
worth asking twice, and because the answers decide what we would do differently
if the constraints move.

### 14.1 The mechanism: tokio -> std -> Zircon

**tokio contains no Fuchsia code on the path we use.** Its worker parks on
`crate::loom::sync::{Condvar, Mutex}` (`tokio/src/runtime/park.rs:4`), which in
a non-loom build is plain `std::sync` (`loom/std/mod.rs:63`). The Fuchsia
knowledge lives one layer **below** tokio, in Rust's own standard library, which
has a real Fuchsia port:

```
tokio ParkThread            Condvar + Mutex          (portable tokio)
  -> std::sync::Condvar     futex                    (std/src/sys/sync/futex/mod.rs:9 lists fuchsia)
    -> zx_futex_wait/wake                            (std/src/sys/pal/unix/fuchsia.rs:69-76)
```

Threads come the same way: `std::thread` -> `libc::pthread_create`
(`std/src/sys/thread/unix.rs:103`) over Fuchsia's POSIX layer.

So it is **portable code over a well-maintained std port**, not a Fuchsia
integration — which is the reason it works at all, and why it is a reasonable
thing to depend on. The only `target_os = "fuchsia"` lines inside tokio are in
`net/`, the part we never construct.

Note also what this is *not*: it is not `fuchsia_async`. tokio cannot await a
Zircon handle, a channel, or a FIDL reply — `fuchsia_async` is built on
`zx_port_wait` and handle signals and can. That asymmetry is exactly why §4's
boundary exists: **all FIDL stays on the `fuchsia_async` worker; nothing on
tokio's may touch it.** Here tokio is a compute-and-timer pool and nothing more.

### 14.2 Why `enable_all()` cannot work, one level lower than tokio

> **Corrected 2026-12-21 (DEBT22, `debt22_tokio_io_driver.md` §6).** This
> section describes the pre-F33 tree. F33 builds mio with `os-poll` on
> Fuchsia, so the I/O driver uses mio's `poll(2)` selector, not the stub;
> it failed with `EINVAL` (a wrong `EFD_CLOEXEC` in libc, now backported)
> rather than panicking. The reactor then works and idles, but mio's own
> socket constructors make blocking sockets and a half-closed stream loses
> its reads. Camellia still enables only the time driver.

Two facts, both checked:

- **mio has no Fuchsia backend.** `mio-1.2.1/src/sys/` contains `unix`,
  `wasip1`, `windows` and `shell`; Fuchsia falls to `shell`, whose every entry
  point is `os_required!()` = `panic!("mio must be compiled with os-poll to
  run.")` (`sys/shell/mod.rs:1-5`).
- **Fuchsia has no epoll.** The only `epoll.h` in the tree is in the *Linux*
  sysroot, for host builds.

`Runtime::new()` is `new_multi_thread().enable_all()`, and `enable_all` builds
the IO driver whenever tokio's `net` feature is compiled in
(`builder.rs:377-382`). It therefore reaches mio's stub and dies. It fails at
**runtime rather than compile time** only because the stub type-checks — which
is what made it worth measuring on device instead of reasoning about.

With `enable_time()` alone, `runtime/driver.rs:149-164` takes the other branch:
`IoStack::Disabled(ParkThread)`. The worker's "wait for something" becomes a
condvar wait with a timeout and the time wheel supplies the timeout. No epoll,
no mio, no reactor.

### 14.3 Against the thread pool it replaced

| | `futures::ThreadPool` (before) | tokio, 1 worker (now) |
|---|---|---|
| `iced::time::every` | **absent** — `backend::default::time` is an empty module | **present** |
| OS threads | `max(1, num_cpus)`, spawned eagerly (`thread_pool.rs:194, :280`) — 4 on FEMU, 8 on the NUC | 1 |
| Scheduling | one shared queue | work-stealing, irrelevant at one worker |
| Binary size | smaller | larger |
| Reactor hazard | none | `tokio::net` etc. would panic if ever called |
| A *blocking* subscription | stalls 1 of N | stalls the only worker |

**The decisive row is the first one, and it is a capability rather than a
performance win.** `iced::time::every` does not exist under `thread-pool`, and
F2's clock and E5's toast timeouts both need it. The thread saving is real —
eight idle threads per app on the NUC becomes one — but it is the second
argument, not the first. On the last two rows the thread pool is actually the
safer option, so **if timers were not needed, `thread-pool` would be the right
choice.** Worth stating plainly so the trade is not misremembered later.

### 14.4 What we give up, and why it costs nothing here

> **Note 2026-12-21 (DEBT22).** "`tokio::net` would panic" no longer
> holds; what a port must do to use it is in `debt22_tokio_io_driver.md`
> §6.3. The reasons below still stand.

No IO driver means no `tokio::net`, `tokio::process`, `tokio::signal` or
`AsyncFd`. Three reasons that is free:

1. **libcosmic has no networking at all.** No `reqwest`, `hyper`, `ureq`,
   `isahc` or `curl`; no `TcpStream`; the `image` dependency decodes bytes and
   paths and fetches nothing. Every URL in its source is a doc link. Networking
   is the *application's* business, and on Fuchsia the idiomatic route is
   `fuchsia.net.*` FIDL (or `fdio` sockets) on the `fuchsia_async` executor —
   never `tokio::net`. The one thing our partial tokio cannot do is the one
   thing the toolkit never asks for.
2. **`tokio::fs` was never the answer either.** It is `spawn_blocking` around
   `std::fs` on every platform. Fuchsia's answer for a large file is
   `fuchsia.io/File.GetBackingMemory` + map (§4.6), which is what K2 already
   does for typefaces.
3. **Misuse is a loud panic, not a silent wrong answer** — "there is no reactor
   running", immediately.

**And it is already a compile error in our own code:** no Camellia crate depends
on tokio at all, so `use tokio::net::TcpStream` in any of them is `E0432:
unresolved import`. The only place tokio can be named is one 40-line file in the
fork, `iced/futures/src/backend/native/tokio.rs`, which uses exactly
`runtime::{Runtime, Builder}` and `time::{Instant, interval_at,
MissedTickBehavior}`. The `net` feature cannot be turned off — tokio is one GN
target, feature-unified with in-tree consumers that need it — but the exposure
is that one file, not a codebase.

### 14.5 Alternatives considered

- **An `iced::Executor` over our existing `fuchsia_async` worker.** Genuinely
  attractive: **zero** extra threads rather than one, and fully idiomatic. It
  fails on the thing that motivated the change — `iced::time::every` comes from
  `iced_futures::backend::default::time`, selected by *feature*, not by
  `Executor` — so we would ship a Camellia-specific timer API and any upstream
  app calling `iced::time::every` would break. That is §5.1's "ports without a
  dialect" property, and it is not worth one thread. Revisit only if the thread
  ever matters more than upstream compatibility.
- **Writing our own executor.** No: the least-tested code in the most
  concurrency-sensitive position, to save one thread.
- **Writing our own timers.** No: a timer wheel is easy to write and hard to get
  right (drift, missed-tick policy, cancellation), and using tokio's means the
  upstream API path works unmodified.
- **Porting mio to Fuchsia** (a `zx_port_wait` + `zx_object_wait_async` backend
  behind mio's `Poll`/`Registry`/`event::Source`). Order 1-2k lines, and it hits
  a deeper mismatch: Fuchsia I/O is not fd-based but channels, sockets and VMOs
  over FIDL, so it would buy TCP/UDP through `fdio` and never a FIDL channel. It
  would rebuild, worse, what `fuchsia_async` already does natively.


---

## 16. Phase 2 build design (2026-09-05)

The phase that answers the multi-window question. Split into two landable
steps, because the second is a protocol addition that is independently useful
and independently testable, and because the first alone is a working desktop
with two windows in it.

| | delivers |
|---|---|
| **2a** | **done 2026-09-06** — `multi-window` on; the WM's `CreateToplevel` defects fixed; the spawn round trip; per-window declarations; real teardown; the upstream fixture ported. A second window opens, behaves, and closes (§16.6). |
| **2b** | `WatchCloseRequested` / `CancelClose`; the last-window epitaph rule. **`surface-message` deferred** — §6.2's re-gate turned out to be six fork sites, not four, and the feature is ergonomic rather than a capability. |

`surface-message` is deliberately in 2b: `iced::window::open` needs only
`multi-window`, so 2a can prove the mechanism without it.

### 16.1 What 2a changes, by layer

**Window manager** — the two defects §0.2 and §0.3 found in shipped code:

- `create_toplevel` reads only `camellia:window_state`. It must run the same
  annotation extraction `PresentView` does — title (through
  `sanitize_client_title`, whose doc comment already claims this path),
  `camellia:preferred_width`/`_height`, and `camellia:decorations` — and pass
  them to `create_child_tile` instead of `None`/`Default`.
- The quota is keyed on the *parent* koid, so 16 windows may each spawn 16.
  Count against the **application**: resolve the spawn chain's root through
  `toplevel_owner` and charge that. A test written against the chain, so the
  bug cannot come back.
- Placement: a spawned window cascades **off its parent**, not off the global
  A2 counter, so a second editor window lands beside the first.
  `toplevel_owner` already records the parent, so this is a lookup.

**`winit-fuchsia`** — `create_window` must produce a window synchronously:

```rust
pub struct FuchsiaSpawner {
    /// Called when no pre-registered view is pending. Blocks the winit thread
    /// until the window manager has allocated a toplevel and the runtime has
    /// bound a view to it; returns its koid.
    pub spawn_toplevel:
        Arc<dyn Fn(&WindowAttributes) -> Result<u64, String> + Send + Sync>,
}
```

`create_window` becomes: *claim a pending koid if there is one (the bootstrap
window, unchanged); otherwise call the spawner, then claim.* **The claim path is
untouched**, which is what keeps the bootstrap window's behaviour identical.

`Window` also gains a `Drop` — see 16.3.

**Runtime** — a `RuntimeMessage::SpawnToplevel { attrs, reply }` handled on the
worker thread: `CreateToplevel` -> `FuchsiaWindow::new` -> `fetch_ui_scale` ->
`SetDecorations` -> `WindowRuntime::new` -> `register_window` -> reply. Only
*then* `start_pumps` (§4.4). The winit thread blocks on a `std::sync::mpsc`
reply with a 5 s timeout.

**Deadlock analysis, restated because it is what makes the blocking call safe:**
the runtime thread never blocks on the winit thread. Its only cross-thread waits
are the bootstrap `oneshot` (sent once, before the winit loop exists) and
unbounded channel sends. So a blocking wait in the other direction cannot close
a cycle.

### 16.2 The per-window declaration audit

Every per-window declaration the runtime makes today runs exactly once, on the
bootstrap path, and each is a latent second-window bug (§4.5). The full list,
which 2a must move into the spawn path:

| Declaration | Consequence of missing it on window 2 |
|---|---|
| `SetDecorations` (C6) | **two header bars** — the app's and the WM's |
| `WatchScale` (G1) | lays out at 1.0 on a scaled desktop |
| `RegisterPreferredGeometry` (A3) | no restore size |
| `SetTitle` (C1b) | untitled in chrome and in E0's window list |
| the four pumps (§4.4) | no input, no focus, no resize, no park |
| **the softbuffer present callback + buffer provider** | **immediate panic** inside `create_window` |

**That last row was missing from this table until the first spawn on FEMU found
it** (`no Fuchsia view registered for view_ref_koid 62890`, a panic in
`iced_tiny_skia`'s compositor). It is worth keeping the miss on the record,
because the audit was the whole point of the section and it still came up one
short: the five it listed all degrade a window, so they read as a family, and
the sixth *prevents* one — softbuffer looks the koid up when iced builds the
surface, and an absent entry is fatal rather than shabby. **A list of "things
that must happen per window" assembled by asking what would look wrong will
omit the thing that stops the window existing at all.** The fix is
`register_surface_provider`, shared by the bootstrap and spawn paths for the
same reason `callbacks_for` is.

`chrome_tiles = 0` with two windows open is the counter that proves the first
one; a screenshot cannot, because C2 §11 deliberately made the WM's header bar
look like libcosmic's.

### 16.3 Teardown: the bug 2a must not ship without

`winit-fuchsia`'s `Window` has **no `Drop`** and `unregister_window` has no
caller, so `iced::window::close(id)` today removes the window from iced's
manager and leaves the Flatland session, the view, the sysmem collection, the
softbuffer registration and the `WindowRuntime` all alive — the WM keeps showing
a frozen window. It has never mattered because closing the only window calls
`iced::exit()` and process teardown collects the channels.

The chain 2a adds: `Window::drop` -> `unregister_window(koid)` +
`softbuffer::unregister_view(koid)` -> `RuntimeMessage::CloseWindow { koid }` ->
drop the `WindowRuntime`, which drops its `fasync::Scope` (cancelling its pumps
and fence watchers, phase 1's reason for existing) and its Flatland proxy,
closing the session. The WM then sees the view channel close and runs A5's
existing `ClientDied` path — **no new window-manager code**, because "the client
went away" is already how every window dies.

### 16.4 Testing

Pure unit tests (host, no device):

- **Quota**: the §0.3 chain — one window spawns 16, each of those spawns 16 —
  must be refused at the application total. Written against the bug.
- **Annotation extraction**: title, preferred size and decorations parsed out of
  a `CreateToplevel` annotation vector, including absent and malformed entries.
- **Parent-relative cascade**: a spawned window's origin offset from its
  parent's, and clamped to the work area.
- **Spawn reply plumbing**: a `SpawnToplevel` request whose reply carries a koid
  routes subsequent messages to the new window (extends phase 1's `WindowTx`
  tests).

On device: §10's Phase 2 list, plus the `chrome_tiles = 0` assertion.

---

## 15. Files

```
fidl/camellia.window/window.fidl            Positioner, Popup, CreatePopup
camellia_wm/src/layout/popup.rs             NEW, pure: placement + constraints + dismissal
camellia_wm/src/popup.rs                    NEW: the Flatland/component half
camellia_wm/src/wm.rs                       popups map, CreateToplevel fixes, dismissal hooks
camellia_wm/src/window_service.rs           CreatePopup plumbing
camellia_wm/src/render/hover.rs             popups as HitWindows (no new branch, per E1)
camellia_wm/meta/camellia_wm.cml            F1: Realm + pointerinjector to #shell
winit_fuchsia_runtime/src/window_loop.rs    NEW: WindowRuntime
winit_fuchsia_runtime/src/lib.rs            N-window loop, SpawnToplevel
fidl/camellia.applet/                       NEW: AppletHost (§7.5) -- panel-to-applet,
                                            off the shell-to-compositor budget axis
camellia_panel/                             F1: applets collection, embedding, popup proxy
                                            (the crate itself is E2's)
camellia_applet/                            NEW crate (§6.4)
cosmic_multi_window_app/                    NEW: upstream examples/multi-window, ported
cosmic_gallery_app/                         About page
cosmic_hello_app/                           unchanged
third_party_patches/                        libcosmic: 4 cfg re-gates; Cargo.toml features
```


### 13.7 Results (2026-09-05)

Built, unit-tested and verified. `lib.rs` goes from 1510 lines to 545; the
deleted 971 lines are almost entirely *moved*, not rewritten.

**Acceptance met — nothing changed.** B8's harness passes all four scenarios and
**all ten crops, nine of them bit-exact at `worst = 0`** (the tenth is
`unfocused_titlebar` at 3, its standing AA variance). The published Inspect tree
is the same five nodes at the same paths (`root/{buffer_pool, damage, envelope,
present_pipeline, visibility}`), which is what §13.5 was for. 127 unit tests
pass, including five new ones.

**Closed out by the operator on FEMU the same day**, which is what the
acceptance actually rests on: B8 pins *settled* scenes, and a refactor of every
message path and both timers is exactly the kind of change that would only show
in the frames between (D2 §10.5). Confirmed by hand: `cosmic_gallery_app` — all
widgets — and `cosmic_hello_app` both behave normally with no regression;
**parking still works** (a window on an inactive workspace stops presenting and
comes back live); and `presents_total` still freezes when idle. The two things
no host test could reach are the ones that mattered most — **B11's envelope trim
and B12b's collection release now fire from a single shared timer**, and the
unit tests cover only the arithmetic of choosing its deadline, never that a real
one fires on device.

**Five things worth remembering from the build:**

1. **The regex that moved names onto `self` over-matched module paths** —
   `crate::visibility::VisibilityEffect` became `crate::self.visibility::…`, and
   `present_metrics.surface_needs_present` became
   `present_metrics.self.surface_needs_present`. Both were caught by the
   compiler, but they are the argument for doing a move like this against a
   *type checker* rather than by eye.
2. **The extracted `select!` arms carried one closing brace each**, because an
   arm's body and its terminator look identical in a slice. A brace-depth check
   over the extracted block found it faster than the parser's error did.
3. **`window_self()`'s reconnect helper takes `&mut self`**, so every
   `proxy.foo(self.koid, …)` inside it is E0503. The fix is CLAUDE.md's own
   rule — hoist `let koid = self.koid;` above the borrow.
4. **`Message::CreateView` became unconstructible** once `RuntimeMessage` owned
   the bootstrap payload, and nothing warned: an enum variant that is only ever
   *matched* is dead in a way `dead_code` does not report. Removed.
5. **A `JoinHandle` must be dropped, not detached.** Converting the pumps to
   `scope.spawn_local` means deleting the `.detach()` — keeping it would put the
   task back outside the scope and defeat the whole point.


### 16.5 The corner gap: one cause behind three symptoms *(open)*

Found on the second FEMU pass, and the operator's own diagnosis was right —
"it feels like the CSD decoration is slightly different to normal windows...
it also happens to the main window when fullscreen or snapped". One cause:

**libcosmic never learns its window's state, so it never squares its corners.**
`Action::WindowMaximized` sets `Core::window.sharp_corners`
(`app/cosmic.rs:808`), which `view_main` reads to pick the client's own corner
radius (`app/mod.rs:765`). On Fuchsia that message is **never delivered**: C6c
routes the window manager's answer through `WatchState` -> `inject_window_state`,
which by design emits no `WindowEvent` ("winit has no state-change event, and
the resize that accompanies a real state change already drives a repaint").
The cached flag is read for the maximize/restore *glyph* and nothing else.

So the client draws rounded corners in every state, while the window manager
follows C2 §13 — square only for fullscreen, rounded for maximize and snap.
Fullscreen is therefore a **direct contradiction**: the WM squares its mask,
the client rounds its content, and the desktop shows through the difference.
That is the "grey escaping past the ring, especially the top" in its most
visible form.

Two further notes, both needed before this is fixed rather than patched:

- **The `main_id == id` guard.** Even when the message *is* delivered,
  `cosmic.rs:804-808` applies `sharp_corners` only to the main window, so a
  spawned toplevel could never square its corners. Any fix has to relax that as
  well, which is a fork edit.
- **A radius mismatch is a second, smaller source.** C2 read radius 12 out of
  libcosmic, and G1 scales the window manager's copy (`round(12 * factor)`)
  while the client scales its own; at a fractional factor the two can land a
  pixel apart, which is a thin crescent rather than a corner-sized notch.

**Tracked as C9 -- landed 2026-09-12, see `c9_client_corner_agreement.md`; now in ROADMAP.md.** The honest fix is to tell the client its
state — a `sharp_corners` signal riding C6c's existing `WatchState` plus the
fork edit above — and that is a protocol-shaped change that wants its own
design, not a patch at the end of a build. Recorded so the next person starts
from the cause rather than the symptom. Until then a fullscreen or snapped
client-decorated window shows desktop at its corners.

**And to answer the question this raised directly: yes, a secondary window can
have rounded corners, and already does** — libcosmic draws them itself and
defaults to `sharp_corners: false`. Nothing about being spawned changes that.
What is broken is only the *disagreement* between the two parties in managed
states; in the ordinary floating state both round, and the residual is the
radius mismatch above rather than a missing corner.
### 16.6 Phase 2a close-out (2026-09-06)

**Done.** An application can open, use and close additional toplevel windows.
Verified by the operator on FEMU across five passes: a spawned window appears
beside the window its button was pressed in, at its requested size, with its own
client-drawn header, its own input, its own scale and its own title; it can be
dragged, resized, focused and closed; closing it leaves nothing behind and hands
focus to the most recently used window; closing the main window exits the
application. `chrome_tiles` stays 0 with several windows open, which is the
numeric proof that no window got a second header bar. B8's ten crops still pass
and **no application source changed** — §5.1's claim, held.

**Nine defects, and only one was found by anything other than a human running
it.** Worth listing, because the distribution is the lesson:

| # | Defect | Found by |
|---|---|---|
| 1 | Missing softbuffer registration — the sixth per-window declaration (§16.2) | first spawn: instant panic |
| 2 | Saved geometry collides across an app's windows (§9.3-5) | the same log |
| 3 | Spawned tile never inserted into the model — wrong placement, a spurious park, a failed injector registration and a session freeze, from one omission | operator: minimize then spawn |
| 4 | Focus on close ignored the MRU | operator: "it doesn't follow the z order" |
| 5 | Fixture dragged the *main* window (`drag(None)`) | operator + the WM's own refusal |
| 6 | Upstream's example never wires `.on_drag` | reading the widget |
| 7 | Anchor read *after* insertion took focus | operator: "still spawning off the main window" |
| 8 | Cascade saturated at the clamp, so every window past the third landed identically | operator: "exactly the same position" |
| 9 | The fix for 8 wrapped x and y independently, making the step ragged | operator: "a wider step then half a step back" |

Only #1 announced itself. Everything else needed someone to look at a screen —
and #3 in particular presented as four unrelated symptoms across two sessions
before the single cause surfaced.

**What generalises:**

- **An audit assembled by asking "what would look wrong" misses what stops the
  thing existing.** §16.2's table of per-window declarations listed five, all of
  which *degrade* a window, and omitted the one that *prevents* one.
- **A mutator that also changes state a later read depends on must not run
  between the two.** Third instance (D2 §10.2, C5's focus-flip, now the spawn
  anchor). It is worth suspecting by default now.
- **A window on screen must be in `placements` before anything that walks the
  scene graph runs.** B12a's parking sweep and G4's injector both read it, and a
  tile with a live view and no `Placement` is a contradiction neither is written
  to survive.
- **A placement rule that only steps piles up at the first boundary it meets**,
  and a rule that wraps each axis on its own stops being a cascade. A2 had
  already learned the first half years earlier, in code the spawn path could not
  reuse.
- **Two of the tests written for this were themselves wrong** — one asserted an
  impossibility, one measured exhaustion instead of the property. Both were
  corrected rather than relaxed. A test that fails for the wrong reason is worth
  as little as one that passes for the wrong reason.

**Known and open (closed 2026-09-12 as C9):** **C9** (client corner-state agreement) — a client-decorated
window shows desktop at its corners when fullscreen, diagnosed in §16.5 and on
the roadmap. Nothing else from phase 2a is outstanding.

### 16.7 Phase 2b: how a refusal actually travels

Close arbitration has one non-obvious part, and it is not the protocol.

**winit has no "decline a close" API.** An application declines by *not*
closing — that is the whole of its vocabulary. So `CancelClose` has no natural
call site in the client: iced delivers `window::Event::CloseRequested`, the app
either calls `window::close(id)` or does not, and nothing anywhere says "I
refuse".

The runtime therefore **infers** it. After injecting the request it waits
`CLOSE_ANSWER_GRACE_MS` (33 ms, two frames) and asks
`winit_fuchsia::is_registered(koid)` — the only observable difference between
"about to close" and "refusing" is whether the window still exists a moment
later. If it does, the runtime sends `CancelClose`.

That inference is what keeps the window manager's deadline honest. Without it
the deadline would be the *only* answer, and it would mean "the client is
thinking" as often as "the client is wedged" — at which point force-closing
after it stops being defensible, because it would kill live confirmation
dialogs. With it, a refusal arrives in 33 ms and the 5 s deadline fires only
when a client never answers at all.

**Two things had to change in the fixture before any of it was observable**, and
both are facts about libcosmic rather than about Camellia:

- **`Settings::exit_on_close` defaults to `true`**, and `app/mod.rs:62-72`
  writes that one flag into *both* `window_settings.exit_on_close_request` and
  `Core::exit_on_main_window_closed`. With it set, iced closes a window itself
  the moment it sees `CloseRequested` and **never tells the application** — so
  the window manager can ask all it likes and the answer is always "closing".
  An application that wants to confirm must opt out of both, and then owes the
  process exit itself.
- **A client-decorated window's own header button never reaches the window
  manager at all.** It sends `Action::Cosmic(Action::Close)`, and
  `Cosmic::close()` turns that into `iced::window::close(main_window)`
  in-process. That is correct — the header is the client's pixels and its
  button is the client's business — and libcosmic already has the hook for
  confirming there: `Application::on_app_exit`. **Close arbitration covers the
  *window manager's* close** (`Mod+Q`, a dock's `WindowManager.Close`, an SSD
  close button), which is the case a client cannot otherwise see coming.

The two together are the whole answer to "I clicked close and got no prompt":
the button was the client's, and the app had not opted out of auto-close.

**The last-window epitaph rule** is the other half.
`shutdown_with_epitaph` kills the *component*, so closing one window took every
window that component owned. Before multi-window that could not be wrong;
`application_window_count` now walks `toplevel_owner` and sends the epitaph only
for an application's last window, with windows already in D2's closing
transition excluded so a rapid close of several does not leave the last one
orphaned.

### 16.8 Phase 2b close-out (2026-09-06)

Verified on FEMU: `Mod+Q` on the main window prompts; "Keep it open" keeps it
open (the 33 ms inference sends `CancelClose` and the deadline never fires); the
client's own header X prompts through `on_app_exit`; a secondary window's X
closes it silently, which is right -- only the main window's close is
consequential enough to confirm.

**Two defects came out of that pass, and both are the same shape: a rule that
was implicit in something else until this task separated them.**

**(1) Closing the main window stopped exiting the application.** Opting out of
`exit_on_close` to make a refusal reachable also cleared
`Core::exit_on_main_window_closed`, because libcosmic writes one flag into both.
So the fixture inherited the confirmation and lost the exit, and closing main
left its secondaries running as an application with no main window. The rule now
lives in the fixture's own `WindowClosed` arm -- exit when the closed window is
the main one, **or** when the map empties. Worth stating as guidance for every
future multi-window Camellia app: **`exit_on_close(false)` is not a
confirmation switch, it is an assumption of responsibility**, and the exit rule
is part of what you take on.

**(2) A close deadline fired against windows that were already gone.** The log
showed `did not answer within 5000 ms; closing anyway` for three tiles that had
been torn down seconds earlier. `pending_closes` was cleared on every path that
*answers* a request -- a cancel, a forced close, a decision not to ask -- and on
no path where the window simply stopped existing, which is exactly what happens
when the application exits while a prompt is up. `remove_tile` now drops the
entry, next to the other per-window maps it retires. The staleness check that
was meant to cover this (`asked_at_ns` matching) could not: it distinguishes an
*old* ask from a *current* one, and this ask was current -- its window was not.

**Standing lesson: a timeout keyed on a pending record must be invalidated
wherever the subject of the record dies, not only where the record is
answered.** A generation stamp guards against the wrong answer arriving; it says
nothing about there being no one left to answer.

**Re-verified on FEMU after both fixes (2026-09-06), phase 2b closed.** Four
windows open; two `Mod+Q` presses declined 33 ms apart from the deadline
(`declined the close` twice, the watch re-armed each time); the third confirmed
and the whole application went in 22 ms -- all four Flatland sessions destroyed,
all four `ChildViewWatcher` channels reporting `ClientDied`, `A8: last window
closed` last. **No `did not answer within 5000 ms` line anywhere in the session**,
which is the direct check on the second fix, and the two incidental noises from
the previous pass (iced's `TrySendError { kind: Full }` on the subscription
channel, and one B23b present-liveness violation) did not reproduce. Both had
followed the same rapid open-and-close sequence, so the likeliest reading is
that they were downstream of the stale close asks -- a forced `dismiss` against
a torn-down tile -- rather than independent defects. Left unfixed and unclaimed:
nothing distinguishes "gone" from "not reproduced" in a single session.

One piece of expected noise remains and is not a defect: `WatchFocused` /
`WatchState` `for unknown view_ref_koid ... rejecting`, four times at 100 ms
intervals per spawned window. That is the runtime's focus-pump retry loop
meeting a koid the window manager has not resolved yet -- the same race C1b's
`pending_titles` and C6's `pending_decorations` park for, which these two
hanging gets deliberately do not (E0 rejects rather than parks, because both
answer a question *about* a window). The retry is the parking.


---

## 17. Phase 3 build design (2026-09-06)

Popups: the third view class. §2 gives the model, §3 the wire, §9.2 the
interactions; this section is what gets built, and it opens with the three
premises that had to be checked first because **two of them change the design**
and one would not have compiled.

### 17.1 Three premises, checked before writing anything

**(1) The window manager cannot round a popup's corners, and §2's table was
wrong to say it does.** That row reads "shadow + corners", but a popup's pixels
are the *client's* -- the WM owns no raster inside it, exactly as for a CSD
window. C2's rounding is an alpha mask applied to a tile the WM rasterizes, and
there is no such tile here. This is **C9 in a second place**: the same
disagreement between who rounds and who thinks they rounded that phase 2a found
on client-decorated windows.

So the WM contributes **a shadow and nothing else**, and the shadow's inner
boundary must be cut to *libcosmic's* menu radius rather than C2's window
radius. If the two disagree the result is C6 §10's crescent again -- a
one-pixel arc of desktop between the client's corner and the shadow's -- and
that bug was diagnosed by hue once already. The radius is therefore
**transcribed from libcosmic** (`cosmic::theme` container radius for a menu
surface, the same provenance C2 used for 12 px and 16 px) and named
`popup_corner_radius` in `[chrome]` so a theme change can follow it.

**(2) The client half needs no fork edit at all.** Phase 2 built
`create_window` to **claim a pending koid first** and consult `FuchsiaSpawner`
only when the queue is empty. That ordering was written so the bootstrap window
kept its old path, and it happens to be exactly the seam a popup needs: the
runtime can mint a view by whatever protocol it likes -- `CreatePopup` instead
of `CreateToplevel` -- call `register_window`, and let the application's next
`window::open` claim it. `FuchsiaSpawner` grows no `spawn_popup` arm, winit
learns nothing about positioners, and no fork file is touched.

The application-side shape is therefore two adjacent statements in one `update`
arm:

```rust
Message::ShowMenu { anchor } => {
    winit_fuchsia_runtime::popup::open(parent_koid, positioner)?; // blocking round trip
    window::open(settings).map(...)                               // claims what it registered
}
```

**The known limitation is that the pending queue is untyped and FIFO**, so a
`window::open` that is *not* the one paired with the registration would claim
the popup's koid and get a popup where it asked for a window. The pairing is
adjacency, guaranteed by construction within one `update` arm and by nothing
else. Typing the queue is the fix if this is ever wrong; it is not worth a
lock-and-key mechanism for a hazard that requires two window opens to
interleave inside a single-threaded message handler.

**(3) `fuchsia.math.Vec_` does not exist.** The FIDL type is `Vec`; `Vec_` is
the *Rust binding's* name for it, escaped because `Vec` is taken. §3's snippet
would have failed the FIDL compiler. `RectU` and `SizeU` are as written, and
`camellia.window`'s `BUILD.gn` gains `//sdk/fidl/fuchsia.math` in
`public_deps`.

### 17.2 A popup is a `TileId` everywhere the pointer looks

E1's finding, reused whole: a shell surface is a `HitWindow` with
`WindowMode::Tiled` + `DecorationMode::None`, which is already the encoding of
"the WM owns no pixels in this rect", so `classify_window` can only answer
`Body` and `hover.rs` needs no new branch. A popup is the same, for the same
reason, so it carries a `TileId` derived from its view-ref koid
(`popup::id_for(koid)`) even though it is not a tile and lives in its own map.

That one decision is what makes the pointer work with no new code in three
places: `viewport.rs::hit_windows` (prepend popups), `wm.rs::injection_view_refs`
(add live popups, or **the client receives no pointer events at all** -- G4's
infinite hit region means a surface the router has never heard of gets nothing,
which is precisely the claim E1's design got wrong and its QA corrected), and
`render/injection.rs`, which needs nothing.

### 17.3 Ordering: one function for z and for hits

Popups sit "immediately above their parent, whatever band that is" (§2), and
their parent may be a window, a shell surface, or another popup. That rule is
easy to state and easy to implement twice inconsistently -- the stacking order
in `layout_tiles` and the hit order in `hit_windows` are computed in different
files today.

So phase 3 adds one pure function,
`layout::popup::interleave(order, chains_by_parent)`, which takes E1's existing
`attach_order` output and splices each parent's chain in after it, depth-first.
Both callers consume its result. This is C7's "single hit truth" applied across
view classes: press and hover cannot diverge because they share `hover.rs`, and
now z and hit cannot diverge because they share this.

### 17.4 Placement is pure, and the chain resolves to display coordinates

`camellia_wm/src/layout/popup.rs`, no Flatland, no FIDL:

- `Positioner { anchor_rect, size, anchor, gravity, offset, constraint_adjustment }`
  mirroring the wire type.
- `place(parent_origin, positioner, work_area) -> Rect`: the anchor point from
  `anchor_rect` x `anchor`, the popup's own corner from `gravity`, plus
  `offset`; then constraint adjustment **per axis in the order flip, slide,
  resize**, which is xdg_positioner's own order and the one every toolkit
  expects.
- A chain resolves by composition: a popup's `anchor_rect` is in *its parent
  surface's* coordinates, so the parent's resolved display origin is the
  `parent_origin` passed in. Three deep is three compositions, and the pure
  test walks exactly that.

**The work area, not the display.** A popup is clamped by E1's struts like a
window is, because a menu sliding under the panel is the same defect as a
window doing it. Fullscreen is the exception in the other direction and is
already handled: a popup over a fullscreen window is in the fullscreen
window's own band by §17.3's rule, so it is above it without a special case.

### 17.5 Dismissal: the predicate, and every trigger

Pure `dismiss::should_dismiss(chain, event) -> Option<DismissFrom>`, table-driven
and total over the trigger set, with the **nested** case explicitly present
(C7 §9: a press inside a *submenu* is inside the chain, and a hysteresis-shaped
"is it in the popup rect" test is exactly how that gets missed).

Triggers, and where each is wired:

| Trigger | Site | Note |
|---|---|---|
| Press outside the chain | `wm.rs` press path, before routing | One comparison per press (§3.2) |
| Escape | `keyboard.rs`, beside C6b's grab-mode cancel | Same shape, checked before the hotkey table |
| Parent died | `remove_tile` / `ClientDied` | The A8 phase 2b lesson: invalidate where the subject dies |
| Parent lost focus | `apply_focus_change` | |
| Workspace switch | `layout_tiles`'s workspace path | |
| Parent begins a drag or a transition | `begin_grab`, `start_transition` | §9.2's A14/C6a rule |
| Client dropped the `Popup` channel | its own task | Destroy, not dismiss -- no `OnDismissed` |

The whole chain dismisses together, always: a submenu never outlives its menu.

### 17.6 The fade, and the one thing it must not do

D2's `Opening`/`Closing` transitions, **opacity only** -- no scale. §9.2 gives
the reason and it is worth restating because the obvious implementation is the
wrong one: D2's scale *drives* translation off the transform origin, and a
popup's origin is its anchor rather than its centre, so a scaling popup slides
out of its anchor as it grows. Completion stays keyed on the opacity tick,
which is D2 §8.3's rule and which D2b §14.12's "signal on a step that actually
moves" hazard cannot reach here, because opacity is the only step.

A dismissed popup is **un-interactive immediately** and torn down when the fade
ends -- forgotten by `hover` and the router at dismissal, exactly as a closing
window is. `enforce_transition_caps` already force-completes at 2x duration, so
a stuck fade is a stutter and never a leaked view.

### 17.7 What phase 3 deliberately includes and excludes

**In:** chains (a submenu is a popup whose parent is a popup) and
`Popup.Reposition`. Both are cheap once placement is pure and both are
expensive to retrofit -- a chain-blind popup map has to be rewritten to gain
one, and `Reposition` is what makes phase 4's autosizing menus possible at all.

**Out:** any client-side ergonomics beyond the two-statement shape in §17.1,
and the applet coordinate proxy (§7.5), which is phase 4's and needs the panel.

### 17.8 Files

```
fidl/camellia.window/window.fidl        Positioner, Popup, WindowSelf.CreatePopup
camellia_wm/src/layout/popup.rs         NEW pure: place, interleave, dismissal
camellia_wm/src/popup.rs                NEW Flatland: the popups map, embedding, shadow, fade
camellia_wm/src/{wm,viewport,keyboard}.rs   the wiring seams named above
winit_fuchsia_runtime/src/popup.rs      NEW client API: open()
winit_fuchsia_runtime/src/window_loop.rs    RuntimeMessage::CreatePopup
cosmic_multi_window_app/src/main.rs     a menu button and its popup window
```

### 17.9 The first FEMU pass: `visible_bounds` could never have worked

Clicking **Menu** crashed the application instantly with a write-not-present
page fault and a backtrace 200 frames deep, every frame the same line:
`iced_widget::container::visible_bounds`'s `Operation::traverse`.

It is a **fork bug, not a fixture bug**, and it is unconditional:

```rust
fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<_>)) {
    self.depth += 1;
    self.traverse(operate);   // itself
    self.depth -= 1;
}
```

`operate` is the closure that hands control back to the widget tree --
`Operation`'s own doc says so (`core/src/widget/operation.rs:22-28`) -- and
upstream iced 0.13 calls it from inside `container` as `operate_on_children`.
The fork split `container` and `traverse` into two trait methods and moved the
call site without moving the call, leaving a function that can only recurse in
place. `container` still carries the other half of the evidence: a
`self.depth += 1; // TODO do we need to traverse here?? self.depth -= 1;` that
does nothing at all. Fixed to `operate(self)` and blessed.

**Three things worth keeping from it.**

**(1) A whole public API was dead and nothing said so.** `visible_bounds` is
not obscure -- it is how any iced application measures a widget -- and it
compiles, type-checks and links. Camellia had simply never called it. The
general shape is the one K2b's font stack gave us in a different register:
*the absence of a warning proves nothing about a path nobody has taken.*

**(2) This is the first defect found in the fork's own logic rather than in
its Fuchsia adaptation.** Every previous fork edit has been a port concern --
strip wgpu, stub a Linux dependency, teach a backend about Flatland. This one
is a plain porting slip in upstream code that has nothing to do with Fuchsia,
and it would reproduce on Linux. It is worth expecting more of them as
Camellia reaches further into libcosmic's surface area: phase 4's applets use
`autosize`, which is a much larger piece of the same machinery.

**(3) The fixture's design is what found it.** §17.1 chose to *measure* the
button rather than hard-code an anchor rectangle, on the grounds that a
hard-coded one would prove a popup appears somewhere rather than that it
appears under its button. That decision is the only reason this call was ever
made.

**Residual, not fixed:** the fork's `container` also pops its scrollable stack
*before* descending, where upstream pops after. It is reachable only with
nested scrollables and is a separate question from the crash; recorded here so
the next surprise from `visible_bounds` has somewhere to start.

### 17.10 The three tiers of "popup" in libcosmic, and which one this is

Asked directly during the phase-3 FEMU pass: *is this the standard libcosmic
popup API?* **No.** `winit_fuchsia_runtime::popup::open` is Camellia's, and it
had to be. There are three distinct mechanisms wearing the same word, and only
the middle one is unavailable to us.

**Tier 1 -- in-surface overlays. The standard path, and 99% of what an
application needs.** `cosmic::widget::menu::{bar, root, items}` is what a
COSMIC application puts in its header bar; dropdowns, tooltips, context menus
and `Application::dialog()` are the same machinery. All of them render as
**iced overlays inside the application's single surface** -- no second view, no
koid, no positioner, and the compositor never learns they exist. `pub mod menu`
is ungated in the fork, so this works on Camellia today with no feature change
and no runtime work. This is exactly what SS0's spike concluded, and **A8 was
never about it.**

The gap the question exposed is that phase 3 demonstrated only the exotic path.
The fixture now carries a real `menu::bar` -- in `header_bar().start(..)` on
secondary windows and at the top of the content column on the main one --
beside the Camellia popup button, so the two can be opened side by side. The
visible difference is the point: **the overlay is clipped by its window; the
popup is not.**

**Tier 2 -- `Core::get_popup`. Wayland-only, and not portable.** libcosmic's
applet popups go through `Core::get_popup(SctkPopupSettings)`
(`app/cosmic.rs:1694`), which is `#[cfg(wayland_platform)]` and takes
`SctkPopupSettings`/`SctkPositioner` from
`iced_runtime::platform_specific::wayland::popup`. On Fuchsia this code is not
stubbed or degraded -- it is **absent**, along with the whole
`platform_specific::wayland` surface. Porting it would mean implementing
Wayland's popup surface protocol against Flatland inside iced, which is a
larger fork than everything A8 has done put together, and it would still be
expressing Camellia's compositor through another compositor's vocabulary.

**Tier 3 -- Camellia's popup class, which is what phase 3 built.** It exists
for the case tier 1 cannot serve and tier 2 serves on Wayland: **an applet menu
must escape the panel's 32-pixel strip**, and no overlay can leave the surface
it is drawn in.

It is deliberately shaped like tier 2's *positioner* half -- the same nine
anchors and gravities, the same constraint-adjustment bits, the same
flip-slide-resize order -- because `applet::Context::get_popup_settings`
(`applet/mod.rs:406`) is written in exactly that vocabulary. So phase 4's
`camellia_applet` can offer applet authors a `get_popup_settings` that
transcribes rather than translates, and an applet ported from COSMIC keeps its
anchor arithmetic unchanged. That similarity is the whole reason A8 chose
xdg_positioner's model over inventing one (SS3).

**What this means for "as much of the standard API as possible":** tier 1 is
already complete and is now demonstrated. Tier 3 covers what tier 2 was for.
The one thing that will still not compile on Fuchsia is source that calls
`Core::get_popup` directly -- which is applet source, and applet source is what
phase 4 is for.

### 17.11 "It only appears when I move the mouse" -- two bugs, one symptom

Reported together and genuinely unrelated, which is why the discriminating
question mattered: *does a **keypress** also reveal it?* It did, for both -- so
neither was about the pointer, and both were "a frame that should have been
drawn is drawn only when something else happens to cause one".

**The popup: a Flatland viewport that was never flushed.** `embed_popup`
creates the viewport and returns. **Flatland acts only on `Present()`**, so an
unflushed `CreateViewport` never links, the child's
`ChildViewWatcher.GetViewRef` never resolves, `layout_popups` skips it (no view
ref, nothing to place) and it sits parked at -20000 indefinitely. Any unrelated
input then made the window manager present for its own reasons, the link
established, and the popup appeared -- looking for all the world like a
pointer-driven wake.

Nothing else was going to issue that present. `MessageInternal::is_dirtying`
looks like the answer and is not: it is **B7's metrics frame timeline** and has
no present side effect at all. And unlike `CreateToplevel`, this path does not
lay out -- a popup cannot be placed until its view resolves, which is the very
thing waiting on the present. `embed_popup` now calls `queue_present()`.

**The standard menu bar: a widget that opens without asking for a frame.**
`MenuBar::update`'s left-button-release arm sets `state.open = true` and calls
`shell.capture_event()` -- and never `shell.request_redraw()`. Opening a menu
publishes no application message, so iced's `needs_redraw` stays false
(`iced/winit/src/lib.rs:1434`) and nothing repaints. The `CursorMoved` arm
twenty lines below *does* call `request_redraw`, which is precisely why a mouse
nudge revealed the menu and why it looked like a pointer problem.

**It cannot happen on Wayland**, which is how it survived: there the open path
falls through to `create_popup`, making a real popup surface and forcing a
render. Only the non-Wayland path opens a menu with nothing to draw it. That
makes this the **second** fork defect of the same family as §17.9's
`visible_bounds` -- upstream logic that is correct on the platform it is
exercised on and broken on ours -- and the prediction made there ("expect more
of them as Camellia reaches further into libcosmic's surface area") took one
FEMU pass to come true.

**The rule both share, and it is one Camellia already knew in two other
registers:** *a state change that produces no message must ask for its own
frame.* B16a learned it for the client runtime's redraw ledger; B12b learned
the Flatland half ("Flatland acts only on `Present()`", which is why the buffer
release is flushed with a content-free present). Here it appeared once on each
side of the boundary in a single session.

**Not a bug, and worth stating so it is not chased again:** the popup's fade-in
takes 750 ms on this device, because the packaged `[animations] duration_scale`
is **5.0** (deliberate, so D-epic transitions are watchable) and FEMU delivers
~11 Hz frame signals. A menu that dissolves in over three quarters of a second
reads as sluggish; at `duration_scale = 1.0` it is 150 ms. **Keyboard
navigation inside a popup does not work and is not meant to** -- a popup never
takes keyboard focus (§2), so it receives no key events at all. An applet menu
that wants arrow-key navigation needs the *parent* to keep focus and forward
intent, which is phase 4's problem, not a defect here.

### 17.12 Phase 3 close-out (2026-09-06)

**Verified on FEMU.** A menu opens under the button that spawned it, is not
clipped by its window, dismisses on an outside click and on Escape, and its
items respond to the mouse. libcosmic's own `menu::bar` opens in the same
window beside it. Both paths were broken on the first pass and both work now.

`camellia.window` gained `Positioner`/`Popup`/`CreatePopup`;
`camellia_wm/src/layout/popup.rs` is the pure half (29 tests) and
`camellia_wm/src/popup.rs` the Flatland and FIDL half; the client API is
`winit_fuchsia_runtime::popup`; the fixture carries both mechanisms.

**Five things to remember.**

**(1) The three premises checked before writing anything, two of which changed
the design.** The window manager **cannot round a popup's corners** -- they are
the client's pixels, like a CSD window's -- so it contributes a shadow only,
and that shadow needed a *second* pre-blurred texture cut at libcosmic's menu
radius (`radius_m` = 16) rather than C2's window radius (12), or C6 §10's
crescent reappears at every corner. The **client half needed no fork edit**,
because phase 2 built `create_window` to claim a pending koid *before*
consulting the spawner -- an ordering chosen so the bootstrap window kept its
old path, and exactly the seam a popup needs. And `fuchsia.math.Vec_` **does
not exist**: that is the Rust binding's escaped name, so §3's own FIDL snippet
would not have compiled.

**(2) One ordering function, generic over its element type.** `interleave` is
consumed by the stacking pass (in `TransformId`s) and the hit list (in
`TileId`s), so "immediately above its parent, whatever band that is" is stated
once. C7's single-hit-truth lesson, applied across view classes rather than
within one.

**(3) E1's two structural findings carried over verbatim, and one of them was
load bearing.** A popup is a `HitWindow` with `WindowMode::Tiled` +
`DecorationMode::None`, which is already "the window manager owns no pixels
here", so `hover.rs` needed no new branch. And it **must** be in
`injection_view_refs`: G4's infinite hit region means a surface the router has
never heard of receives *nothing*, not "its own events". That was the claim E1's
design got wrong and its QA corrected; here it would have shipped as a menu
nobody could click.

**(4) Three defects came out of the first device pass and two were mine.** The
popup drew nothing, because the fixture looked its id up in `windows` and
early-returned before reaching the popup branch -- and a popup is deliberately
not in `windows`. A press *inside* a popup dismissed it, because
`focus_and_raise` treated a popup id as a window, so `apply_focus_change` ran
and dismissed every chain not rooted at the popup -- and a popup's root is its
*parent window*. E1 already refuses that call for shell surfaces; the same
refusal, for the same reason and one more. And a popup ran the full window
pumps, so `WatchFocused`/`WatchState` were rejected for a koid that is not a
window and the retry loop re-asked every 100 ms for the life of the menu:
~130 rejected pairs in 13 seconds from one open popup.

**(5) Two fork defects, in code that has nothing to do with Fuchsia.**
`visible_bounds`'s `Operation::traverse` called *itself* unconditionally --
a whole public iced API that could only overflow the stack, in a tree where
nothing had ever called it. `MenuBar::update` opens a menu without asking for
a frame, which cannot bite on Wayland because the open path there creates a
real popup surface. **Both would reproduce on Linux.** Every earlier fork edit
had been a port concern -- strip wgpu, stub a Linux dependency, teach a backend
about Flatland -- and these are the first two that are simply wrong. §17.9
predicted more of them as Camellia reached further into libcosmic's surface
area; it took one FEMU pass. Phase 4's applets use `autosize`, a much larger
piece of the same machinery, so budget for it there.

**The standing lesson (§17.11):** *a state change that produces no message must
ask for its own frame.* It appeared twice in one session, once on each side of
the process boundary -- a widget that opened without `request_redraw`, and a
Flatland viewport created without `Present()`. Camellia already knew this rule
in two other registers (B16a's redraw ledger, B12b's content-free present);
what phase 3 adds is that **it is a boundary rule, not a client rule**.

**Deliberately not done.** `Popup.Reposition` is implemented and unit-tested but
has no consumer yet -- phase 4's autosizing menus are its first. Keyboard
navigation inside a popup does not work **by design**: a popup never takes
focus, so it receives no key events, and an applet menu wanting arrow keys
needs its parent to keep focus and forward intent. No B8 golden was added for
an open menu: it is a settled scene and would pin usefully, but the popup can
only be opened by a real mouse and **no input can be synthesised on this FEMU
at all** -- the same standing blocker that gates B8's snap scenarios and H6.

## 18. Phase 5: `about`, and the fixture's own layout (2026-09-06)

Phase 5 was scoped as "a demo page in `cosmic_gallery_app`". It landed in the
multi-window fixture instead, alongside a layout pass, because that app had
become the place where Camellia's window and menu behaviour is actually looked
at -- and it was ugly enough to get in the way of looking.

**`about` cost one field and two methods**, which is the point of recording it:
an `About` built once in `init`, `context_drawer()` returning
`app::context_drawer::about(&self.about, ..)`, and a `ToggleAbout` message that
calls `set_show_context`. libcosmic renders it. The `about` feature was already
enabled (phase 0), and nothing in the runtime, the window manager or the fork
needed touching -- the context drawer is an in-surface overlay, tier 1 of
§17.10, so it was done the moment the feature was on.

**The layout followed `cosmic-utils/tasks`' idioms**, and two of them are worth
keeping as house style:

* **`header_start()` is where a COSMIC application's menu bar goes**, not a
  hand-rolled `header_bar().start(..)`. The fixture now uses `header_start()`
  for the primary window (whose header is libcosmic's own `view_main`) and
  `.start(..)` only for secondary windows, which draw their own header because
  `view_main` runs for one window. Same widget, same slot, reached two ways --
  and the secondary windows get a **shorter** bar, both because real
  applications vary menus per window and because it makes the two kinds
  distinguishable at a glance.
* **Spacing comes from `theme::spacing()`**, and structure from
  `settings::section` / `settings::item::builder`. The previous layout centred a
  `Length::Fixed(200.)` column, so every window was mostly empty regardless of
  its size; it is now a filling column capped at 760 px with the theme's own
  `space_m`/`space_l` rhythm.

**A process note, because it cost real time.** Splicing this file with a
scripted edit deleted the whole `impl cosmic::Application` block -- the region
between two anchors turned out to span the end of one impl and the start of
another. It was recovered from `git show HEAD:<file>` (a **read**, never a
checkout: this tree's third-party state is uncommitted and `git checkout`
destroys it). The lesson is narrower than "be careful": **an anchor-to-anchor
splice must be checked for what it spans, not just for what it replaces**, and
the cheap verification afterwards is structural -- diff the list of methods and
match arms before and after, which is what caught that nothing else was lost.

### 18.1 About crashed the app, and the cause was not About

Clicking **Help -> About** aborted the process:

```
libcosmic/src/localize.rs:17: Error while loading fallback language:
LanguageNotAvailable("en/libcosmic.ftl", ...)
```

`rust-embed` **only embeds files in release builds.** Without its `debug-embed`
feature the derive puts `#[cfg(not(debug_assertions))]` on the embedded data
and falls back to reading the folder off the filesystem at runtime, relative to
`CARGO_MANIFEST_DIR` (`rust-embed-impl/src/lib.rs:51-56`). Fuchsia builds with
`-Cdebug-assertions=yes` and a component has no such filesystem, so the
fallback language could never load and `LANGUAGE_LOADER`'s `.expect` aborted.

**So this was never an About bug: every `fl!` in libcosmic was a latent
panic**, and About is simply the first widget on Camellia's path to call one.
Nothing before it -- the header bar, the menu bar, every widget in the gallery
-- happens to localize a string. That is the third defect in this session found
only because a *new* code path was walked for the first time (§17.9's
`visible_bounds`, §17.11's `MenuBar`, and now this), and the pattern is worth
stating plainly: **in a fork this size, "it has always worked" means "nothing
has called it", and the two are indistinguishable until something does.**

**The fix embeds the fallback by hand.** `I18nAssets` is a three-method trait
with a defaulted third, so a `cfg(target_os = "fuchsia")` implementation over
`include_bytes!("../i18n/en/libcosmic.ftl")` is smaller than the alternatives;
the `RustEmbed` derive is kept for every other target. The obvious alternative
-- turning on `debug-embed` -- means a new direct dependency in
`//third_party/rust_crates/Cargo.toml` and an `fx update-rustc-third-party`
run, with its license gate and its re-vendoring risk, to buy the same bytes.

**A limitation that comes with it, stated so it is not a surprise:** only the
**English** fallback is embedded. `DesktopLanguageRequester` has nothing to
report on Fuchsia anyway, so the selection step is a no-op and English is what
would have been chosen regardless -- but a future Camellia that wants a
localized desktop needs the whole `i18n/` tree, at which point `debug-embed`
(or a build-time generated asset list) becomes the right answer rather than an
avoidable dependency.

---

## 19. Phase 4a build design: the shell bridge (2026-09-08)

Phase 4 is sliced the way phase 2 was. **4a is E2a**: the control path §7.0
describes, plus the runtime's missing notion of a client that is not a window.
**4b** is the applet collection and nested viewports; **4c** is applet popups.
4a first because everything else needs it and because it is independently
testable — it lights up two placeholders the operator can see.

### 19.1 What it is, in one shape

```
   iced world (main thread + tokio)         Fuchsia world (fasync worker)
   ------------------------------           -----------------------------
   shell::request(Request::..)  ---------->  RuntimeMessage::Shell(..)
                                                   |
                                             FIDL on the worker
                                                   |
   Subscription over shell::events() <-------  ShellEvent
```

Two channels, no new threads, no executor tricks. **Tokio can await a channel
perfectly well; it only cannot await a Zircon handle** — which is why the FIDL
half must sit on the worker and why this is the whole of the problem.

`popup::open` already makes the outbound trip on every menu press, so the
outbound half is a generalisation of a proven path rather than a new one. The
inbound half is new, and is deliberately a `Subscription` rather than
`EventLoopProxy::wake_up()`: both exist, but a subscription hands the app an
ordinary `Message` and needs no `Task` plumbing at the call site.

### 19.2 The re-subscribe hazard, and why the receiver is not moved

The obvious implementation hands the `mpsc::Receiver` to the stream. iced
recreates a `Subscription` whenever its identity changes, and a recreated
subscription would then get an **empty** stream while the events kept flowing
into a receiver nobody holds — an app that works until something unrelated
changes its subscription set, which is the worst failure shape available.

`shell::events()` therefore returns a stream that **borrows** the receiver
through a `Mutex` on each poll rather than owning it. Recreation is then free
and the queue survives. No `await` is held across the lock, so it cannot
deadlock.

### 19.3 `SurfaceRole`: the runtime learns what it is hosting

`bootstrap()` becomes `bootstrap_as(SurfaceRole)`, with `bootstrap()` keeping
its meaning (`SurfaceRole::Window`). A `SurfaceRole::ShellSurface` starts
**pointer, keyboard and layout pumps only** — no focus, no window state, no
close negotiation.

That deletes the panel's launch-time flood (200 rejected FIDL round trips over
10 seconds, filed against E2a from E2's QA) *at its source* rather than by
quieting a log. The rejections were always correct — a shell surface has no
focus and no window state, and E0 rejects rather than parks so no responder
leaks — and the **retry** was the bug, because for a shell surface the koid it
waits on will never resolve.

Phase 3 solved exactly this for popups with `start_popup_pumps`; this is the
same fix with a name, and an applet will be a third caller.

### 19.4 What 4a can serve, and what it deliberately cannot

**Served:**

- `Request::WatchWorkspaces` -> a hanging-get loop on `WindowManager`, already
  offered to `#shell`, answering `ShellEvent::Workspaces`. The panel's
  indicator is its first consumer, and this makes the panel the **first
  `WindowManager` client that is not the probe**.
- `Request::Launch(url)` -> `fuchsia.element.Manager.ProposeElement`. The WM
  already `use`s it; 4a offers it to `#shell`, which is the route **E4's
  launcher is designed around** ("launch via `ProposeElement`") rather than a
  new verb on `camellia.window`. A shell surface is a WM child declared in
  config, so this widens no trust boundary that `WindowManager` had not already
  crossed.

**Not served, and it is one gap not four:** Sleep, Restart, Shut Down and Lock
Screen. Reboot and power-off want
`fuchsia.hardware.power.statecontrol.Admin`, which the session does not hold
and which is not Camellia's to widen on a whim; lock and sleep have no
Camellia-side concept yet at all. They keep logging. The right home is a
session-lifecycle task, not the applet host.

### 19.5 Files

```
winit_fuchsia_runtime/src/shell.rs      NEW  the bridge + SurfaceRole
winit_fuchsia_runtime/src/lib.rs        bootstrap_as, role-aware pumps, wiring
winit_fuchsia_runtime/src/window_loop.rs  RuntimeMessage::Shell
camellia_wm/meta/camellia_wm.cml        offer fuchsia.element.Manager to #shell
camellia_panel/meta/camellia_panel.cml  use it
camellia_panel/src/main.rs              subscribe; indicator; launch
```

### 19.6 Testing

**Pure:** the request/event enums are data, so what is worth testing is the
**stream's re-subscribe behaviour** (§19.2) — drop the stream, make a new one,
and assert a queued event still arrives — and that `SurfaceRole` selects the
right pump set. Both are host tests with no device.

**On device:** the workspace indicator shows `1/4` and follows `Mod+1..4`;
**Apps -> Widget Gallery launches the gallery**; and the launch-time log is
**clean** — no `WatchFocused`/`WatchState` rejections at all, which is the
counter-check that `SurfaceRole` reached the pumps.

### 19.7 The grey box before the content (2026-09-08)

Reported after 4a's FEMU pass: *the shadow and the content outline appear
first, then the content fades in; the outline is a pronounced light-grey box.
Is the fix to fade the shadow too?*

**The shadow was already being faded, and it was not the shadow.**
`SetOpacity`'s own documentation settles the first half:
*"a transform's opacity value is multiplied with that of its parent"*
(`flatland.fidl:670`). The shadow is a child of the popup's root transform, so
it fades with everything else. (What Flatland lacks is *group* opacity, which
is why overlapping children double-darken -- C4 §8 and D3a §15 -- but that is a
different property and the shadow's nine slices do not overlap.)

**What appeared first was the desktop.** A popup was placed and faded in when
its `ViewRef` **resolved**, which happens when the client *binds* its view --
several frames before it has *drawn* into it. So the fade ran around an
**empty viewport**, and what showed through the hole in the shadow ring was
`[theme] background_color`, the mid grey `#808080`. A grey box with a soft
outline, arriving before the content, is exactly that.

The closing half is the same defect reversed: `dismiss_popups` told the client
first and faded second, so the client dropped its view on frame one and the
fade animated an empty rectangle.

**Both fixes are orderings, not new mechanisms:**

- Fade **in** on `ContentHasPresented` rather than on the view ref. The only
  status Flatland reports is that one, so the watcher's first reply *is* the
  first frame -- the loop already ran, it just threw the value away.
- Fade **out** first, tell the client second. It is already un-interactive from
  the moment dismissal starts, so the delay costs nothing.

**Both are deadline-backed** (`CONTENT_DEADLINE_MS`, 400 ms), because *never
shown* is worse than *shown empty*: an invisible popup is still in the hit list
and would eat presses with no explanation.

**And yes, windows had it too** — the operator asked, and the answer is that it
is the identical defect in an older path. `insert_tile_to_model` started D2's
`Opening` transition immediately, and `entry_values` sets opacity 0 there, so a
window's chrome faded up around a bare rectangle for the whole animation. At
the packaged `duration_scale = 5.0` that is a second of it. The open transition
is now **armed** at insert (frame hidden, deadline set) and **started** on the
client's first frame.

**The focus ring needs nothing of its own.** C5's ring hangs off the C5a frame
and is faded by the frame's opacity like the shadow; it looked wrong for the
same reason and is fixed by the same change.

**The generalisation worth keeping: a view resolving and a view having content
are different events, and every piece of Camellia that animates a surface in
had been keyed on the first one.** It is visible on a popup because the window
manager draws nothing inside it, so the gap is bare desktop; on a window the
chrome frames the hole and it reads as a fast flicker instead.

### 19.8 The grey rectangle was the client's first frame, at the wrong size

The fade-on-content fix (§19.7) did not remove the grey box from the system
menu; it **sharpened** it. The operator's second observation is what named it:
*the rectangle is slightly **smaller** than the popup, and the popup fades in
bigger than it.*

`winit-fuchsia`'s `create_window` converts the requested surface size with
`size.to_physical::<u32>(1.0)` (`window.rs:99`) -- **scale 1.0, always** -- and
then *overwrites* the size the runtime had already registered from the window
manager. So on a 1.2 desktop the panel's 360x350 request produced a 360x350
**device** surface inside a 432x420 viewport: 83% of the popup, which is
exactly "slightly smaller".

The sequence was then:

1. The client presents its first frame at 360x350, before iced has drawn the
   menu -- a blank surface.
2. `ContentHasPresented` fires. §19.7 is doing its job and fades in **that**.
3. The layout arrives, the client resizes to 432x420 and draws the menu, which
   appears at full size after the fade.

A grey rectangle, then a larger popup. §19.7 did not cause it -- before that fix
the same blank frame was hidden inside a fade that started even earlier -- but
it did make it the thing you watch.

The panel now asks for the popup in **device pixels**, so the first frame is
the finished menu at the right size and there is no resize round trip to see.

**The underlying `to_physical(1.0)` is wrong, and it is not fixed here, because
there is a second error cancelling it.** A client reports its surface size to
`RegisterPreferredGeometry`, and the window manager treats that number as
**logical** and scales it (720x560 was applied as 864x672 on device). So the
client under-reports by the scale and the window manager multiplies it back:
correcting one alone would double-scale every window's preferred size.
B16c §10 met the same shape -- *an aggregate identity that is two errors
cancelling* -- and the lesson repeats: **the two must be corrected together, in
one task, with a device measurement either side.** Filed as **G1a**; popups are
immune once they ask in device pixels because they never register a preferred
geometry at all.

### 19.9 Why closing an application does not fade

Also asked: closing an app has no fade-out. It does not, and the reason is
structural rather than a missing call.

D2's `Closing` transition fades a window's **chrome and its body together**, and
the body is the client's own pixels in a Flatland viewport. When a libcosmic
application closes it calls `iced::exit()`; the process ends, its Flatland
session is destroyed, and its content is **gone before the fade could show
it**. `ClientDied` then reaches `remove_tile`, which tears the frame down
mid-fade.

Fading anyway would animate the chrome around an empty rectangle -- precisely
the defect §19.7 just removed from the way in. So the current behaviour is the
better of the two available ones, and "make it fade" is not a small change: it
needs the window manager to hold the client's last frame, which Flatland offers
no way to do.

**What is achievable, and is worth doing when a window manager close path
matters:** for a *WM-initiated* close of a client that outlives the request
(`WindowManager.Close` from a dock, a non-cooperating client), the epitaph
could be sent **after** the fade rather than before -- the same reordering
§19.7 applied to popup dismissal. That does nothing for an app that exits
itself, which is every libcosmic app today, so it is recorded rather than
built.

### 19.10 The popup shadow was at full strength, and nothing had ever set it

The operator's third screenshot -- a sliver, cropped tight -- was the one that
settled it, and their **first** instinct had been right all along: *the shadow
outline is very pronounced.* I had talked them out of it (§19.7) by checking
that opacity **propagates** to the shadow, which it does
(`flatland.fidl:670`), and stopping there. Propagation was never the question.
What propagates onto **what** was.

`WindowShadow::new` creates its root transform and **never calls
`SetOpacity`** (`shadow_tile.rs:205-216`), so the transform sits at Flatland's
default **1.0**. A window never notices, because `reconcile_shadows` sets it
from D4's focus level on every layout pass -- `focus::visuals(..).shadow_linear`,
which is **0.49** focused and **0.27** unfocused at the packaged perceptual
0.72/0.55. **A popup has no focus level, so nothing set it**, and its shadow
rendered at more than twice a focused window's.

**Why it looked like a problem with the *fade*.** The root's fade multiplies
both children equally, so the shadow is 2x too dark *relative to the content*
at every point of the animation -- a constant error whose **visibility** is not
constant. Mid-fade the content is translucent and reads light over the mid-grey
desktop (measured at alpha 0.35 and 0.63 in two shots), while the shadow is
over-dark: maximum contrast, and a light rectangle inside a heavy border. Fully
faded, the content is opaque dark and an over-dark ring beside it barely reads.

Two changes, and the second is the one that matters:

1. `embed_popup` sets the popup's shadow to the **focused** value. A popup is
   always the active surface, so that is the honest level, and it makes a
   menu's shadow match a focused window's exactly.
2. **`WindowShadow::new` now starts at `0.0` rather than leaving the default.**
   The strength is the caller's to choose, and Flatland's default meant a
   caller who forgot got a shadow at *twice* the intended strength rather than
   none -- which reads as a styling decision, not a bug, and survived three
   rounds of QA doing exactly that. Zero makes the same omission **absent
   instead of wrong**, which is the failure a reviewer notices. Windows
   overwrite it in the layout pass that follows their insert, so nothing
   changes for them (B8's ten crops still pass).

**The standing lesson is about defaults in a borrowed component.**
`WindowShadow` was written for windows, where one reconciler owns its opacity
every frame. A8 phase 3 reused it for a surface class that has no reconciler,
and inherited an *implicit contract* nobody had written down. **A component
whose correctness depends on a caller setting a property should default to the
harmless value, not the maximal one** -- and A8 phase 3 was the second reuse of
`WindowShadow`, so the contract had already been load-bearing once without
being stated.

**Method note, for the third time this session:** the answer came from decoding
the operator's screenshots and solving for alpha over two known backdrops
(the desktop at 129, a window at 27), not from reading the code -- the code
looked right at every reading, because what was missing was a call that was not
there. **Two composites of one surface over two known backdrops give its alpha
exactly**, and that arithmetic is what separated "the content is fading" from
"the shadow is not".

## 20. Phase 4b build design + results: the applet host (2026-09-08)

The panel launches an applet into its own collection and embeds its view as a
child viewport. **F2's clock is the first one, and it moved *out* of the panel
process to become it** — which is the proof §7.1 asked for rather than a
demonstration built beside it.

### 20.1 §7.2's first capability was never a capability

The design said the panel needs two things it does not have, the first being
`fuchsia.component.Realm` to create children. **It needs no route at all:**
`Realm` is a **framework** capability, so any component may `use` it
`from: "framework"` to manage its own children — which is exactly how
`camellia_wm` already reaches its `#shell` collection
(`camellia_wm.cml:68-72`). The panel's manifest declares the collection and
uses `Realm` from the framework, and the window manager's manifest is
untouched.

What the panel *does* have to do is **offer onward** what its applets need —
sysmem, Flatland, the Allocator, tracing, fonts, icons, `WindowSelf`. Every one
of those is already offered to the panel by the window manager, so the panel
passes on exactly what it holds and nothing more, which keeps E1's privilege
argument intact one level down.

### 20.2 The seam: three requests, and who owns which coordinate space

The panel's iced code cannot touch Flatland — that lives on the fasync worker
(§7.0) — so the applet host is three additions to phase 4a's bridge:

* `Request::EmbedApplet { name, url }` — worker: `CreateChild`,
  `OpenExposedDir`, connect `ViewProvider`, mint a token pair, `CreateViewport`,
  and attach the transform as a **child of the window's root transform**.
  Children composite *above* a transform's own content, so the applet draws
  over the panel's image and the panel's whole job is to leave a hole.
* `Request::PlaceApplet { name, x, y, width, height }` — **device pixels**,
  converted by the panel from a widget measurement it already had to scale.
  Same rule as `popup::open`, opposite side of the line: there the runtime
  converts because an application has no device-pixel measurement to give;
  here the caller converts because it does.
* `ShellEvent::AppletReady` / `AppletGone` — the panel shows a placeholder
  until the view exists, so a failed applet reads as *not running* rather than
  as a gap in the bar.

Two things carried over from earlier phases without argument, because they had
already been paid for: the viewport is **parked at -20000 until placed** (E1's
rule, in its third view class), and every placement **asks for a redraw**,
because Flatland acts only on `Present()` (§17.11, learned when a popup's
viewport never linked).

**Flatland ids come from a disjoint high range** (1,000,000 upward). The
surface pool allocates from 100 and advances by 16 per rebuild
(`window_loop.rs:247`) with no shared allocator to ask, and a collision would
be a silently wrong picture rather than an error.

### 20.3 The panel got quieter, not busier

Moving the clock out removed the panel's `iced::time::every` subscription
entirely — and with it **the standing 1 Hz repaint** E2 §10.1 recorded as
"Camellia's first standing animation", which qualified B10's idle-settles-to-
zero property for the whole desktop.

It has not gone away; it has **moved to a process whose only job is to have
it**. That is a better place for it in three ways: the panel returns to idling
at zero, the cost is now attributable to one component in Inspect, and an
applet that spins is a component you can stop. The desktop-wide claim can be
restated honestly as *the panel idles at zero; an applet costs what it costs.*

### 20.4 Deliberately not in 4b

* **Pointer input to an applet** (§7.2's second capability). A clock does not
  need it, and it wants the re-injection hop designed once with the applet
  popup path, which is **4c**.
* **Applet configuration.** The clock's URL and slot are compiled in. §7.3's
  structured-config-to-a-dynamic-child question is unverified and is worth
  answering on its own rather than under an applet host.
* **More than one applet.** The mechanism is a map keyed by name and takes a
  second entry with no new code; there is simply nothing else to put in the bar
  yet.

### 20.5 Phase 4b close-out (2026-09-08)

**Verified on FEMU.** The clock ticks in the panel's centre slot from its own
component; `F1: applet clock embedded` and `F1: applet clock is up; measuring
its slot` appear in order, followed by `camellia_clock_applet starting`. The
operator then **destroyed the component while the desktop was running**: the
panel fell back to its "clock applet not running" placeholder and nothing else
moved. That is the isolation claim tested rather than asserted -- a crashing
applet closes its own Flatland session, and the panel and the window manager
carry on.

**Three things to remember.**

**(1) The applet host needed no capability from the window manager.** §7.2 said
it needed two; the first, `fuchsia.component.Realm`, is a **framework**
capability that any component may `use` to manage its own children, and the
second (`pointerinjector.Registry`) is not needed until an applet takes input.
So the whole of 4b is: a collection in the panel's manifest, offers onward of
what the panel already holds, and three requests on phase 4a's bridge.

**(2) The clock moved *out*, and that is the proof.** F2 was written as "the
applet host's first consumer"; making the panel's existing clock into that
consumer -- rather than adding a second thing beside it -- is what shows the
recursion works. It also means the panel now has **no** in-process clock to
fall back on, which is why the placeholder exists and why the operator's
destroy test had something to show.

**(3) The panel got quieter.** Moving the clock out took its
`iced::time::every` subscription with it, and with that the standing 1 Hz
repaint E2 §10.1 recorded as qualifying B10's idle-settles-to-zero property
*for the whole desktop*. The cost did not vanish -- it moved to a component
whose only job is to have it, where it is attributable in Inspect and stoppable
by name.

## 21. The open transition could be lost outright (2026-09-09)

Reported from FEMU: *"sometimes app fade in does not work ... I started multi
window app and some other apps, closed them, then started multi window app
through system menu and no fade in at all."* The "sometimes" is exact, and the
condition is in the log the operator attached:

```
RegisterPreferredGeometry: ignoring preferred size 864x672 for tile ...
    because saved state exists
watcher.get_status for id=...: ContentHasPresented
```

### 21.1 Two independent async paths, neither ordering the other

Since §19.7 the open fade is **armed** in `insert_tile_to_model` and **started**
by `on_tile_content_presented`, which the `ChildViewWatcher` pump sends on the
client's first frame. Those reach the WM on different channels. If the frame
arrives *before* the window is in the model, `pending_open.remove` answers
`false` and the signal is dropped -- and `GetStatus` is a hanging get that
reports the transition to `CONTENT_HAS_PRESENTED` **once**, so it never comes
back. The 400 ms deadline is then the only thing left.

### 21.2 What made the race lose, and why only sometimes

The saved-state branch of `RegisterPreferredGeometry` **did not insert the
window at all** -- it only logged. Its sibling branch in `ReceivedClientViewRef`
(the same decision, reached from the other side of the geometry/view-ref race)
inserts the window *and* restores its rect, and a comment at the second site
claims both "carry the same rule"; the bodies did not agree with the comment.
So a window whose geometry came from saved state sat outside the model until
`MaybeInsertDefaultTile`'s 100 ms timeout picked it up -- at its **default**
size, its persisted rect silently ignored -- and 100 ms is comfortably longer
than a warm libcosmic app takes to draw its first frame. Saved state only
exists once an app has been opened and closed at least once, which is exactly
the "started them, closed them, started again" sequence in the report and
exactly why the first launch of a session always faded.

### 21.3 Fix

Both halves, because either alone leaves a sharp edge:

- `content_presented: HashSet<TileId>` records the first frame whether or not
  anyone is waiting; `insert_tile_to_model` starts the transition immediately
  when it is already there. The two arrival orders are now equivalent, which is
  the property that was missing rather than a faster deadline.
- `insert_tile_with_saved_geometry` is the one body both saved-state branches
  call, so the persisted rect is restored on both and neither leaves the window
  in limbo.

**The standing lesson:** an arm and its signal that travel on channels with no
ordering between them must both be *idempotent and order-free*. A guard that
discards a signal because nothing is waiting yet is only correct if the signal
repeats -- and a hanging get on a status with one variant never does.

### 21.4 And a sixth insert path (same day)

The fix above was right and did not cure the report: `cosmic_gallery_app` faded
in, `cosmic_multi_window_app` still appeared instantly. The log separates them
in one line -- the gallery logged *"PresentView: no saved state ... postponing
layout"*, the multi-window app did not, because it had a rect on file.

`PresentView`'s own saved-state branch called **`self.model.insert` directly**.
It was the only way into the layout that did not go through
`insert_tile_to_model`, so it armed nothing, hid nothing, and started no
transition: the window was simply in the layout at full opacity from the frame
it was laid out on. §21.2's `RegisterPreferredGeometry` branch is what put a
*second* window on the list of things that never inserted -- but this one had
been inserting all along, just not through the door where the transition lives.

It is now the third caller of `insert_tile_with_saved_geometry`. The A6 pending
initial state is dropped explicitly there, which is what the old branch achieved
by never consulting it -- a saved rect is the user's own last word and outranks
an app's suggestion.

**The lesson is about the earlier fix, not this bug.** §21.3 reasoned from the
two saved-state branches that *looked* alike and never asked the blunter
question: **who else writes to `self.model`?** One `grep` for `model.insert`
answers it in a second and lists every door into the layout, which is the only
form of "single point of entry" that is worth anything -- a comment claiming to
be one (`insert_tile_to_model`'s said "the four `PresentView` paths all funnel
through it") is not evidence.

## 22. A popup fades out on every exit (2026-09-09)

Reported: the system menu faded **in**, and faded **out** on a click outside --
but choosing an item, or clicking the panel button a second time, made it
vanish on that frame.

### 22.1 Why the client's own close could not fade

Both of the instant exits are the *client* closing the popup: the panel's iced
update closes that window, the runtime tears down its `WindowRuntime`, and the
Flatland session goes with it. Scenic then has nothing to draw for that
viewport. The window manager does eventually hear about it -- the
`ChildViewWatcher` channel closes -- but by then the pixels are already gone,
so `dismiss_popups`' fade would animate the opacity of an empty rectangle with
a drop shadow around it. §17's fade-in note is the same fact read the other
way: *a view that has not drawn has nothing to fade in, and one that has been
dropped has nothing to fade out.*

So the fade is not something the window manager can add on this path. It has to
be given something to fade, which means the **client must not drop the view
until the fade has finished** -- and it cannot know when that is without being
told.

### 22.2 `Popup.Dismiss`

One new one-way method: the client says it is finished, the window manager runs
the same fade it runs for a press outside (`DismissCause::ClientRequest`), and
`OnDismissed` -- already specified as *sent when the fade lands* -- becomes the
signal to take the view down. The protocol grows no new event and no new state
machine; the client-initiated close simply joins the path the window-manager
one already took.

The runtime hides it entirely. `RuntimeMessage::CloseWindow` is the one place a
window is torn down, so a popup's first close there asks for a dismissal and
keeps the view alive, and `OnDismissed` sends the close back to that same
place. An application closes a popup exactly as it closes any window.

**The deferral is self-limiting, which is the part worth keeping.**
`request_dismiss` answers `true` only the first time: a second close of the
same popup always tears it down. So a window manager that never answers, a lost
reply, or a dismissal already in flight from the other direction all end in a
closed window rather than a view stranded on the screen -- the failure mode is
the old instant close, not a leak. `OnDismissed` also drops the proxy
immediately rather than at the stream's end, so a close arriving behind it
cannot ask for a second fade of something already gone.

## 23. And the same for windows (2026-09-09)

`Mod+Q` and the close button had D2's `Closing` fade wired up since 2026-08-26,
and it had never animated anything. Three separate reasons, all the same fact
as §22.1 -- *you cannot fade a surface whose pixels have already left the
scene* -- and each one on its own was enough:

1. **The epitaph was sent when the close was decided.** `dismiss_tile_by_id`
   called `shutdown_with_epitaph` and *then* started the fade, so the component
   was destroyed while the animation ran.
2. **A client that accepts a close destroys its own view.** Every Camellia
   window runs `spawn_close_pump`, so every application is consulted; it
   accepts by closing the window, which drops the view, and the window manager
   learns about it as `ClientDied` -> `remove_tile`, instantly.
3. **The application's process exits.** Closing the last window returns from
   `run_app_on_demand`, which returns from `main`. Even a client that held its
   view would take the whole Flatland session down with it.

### 23.1 The three fixes

**The epitaph is armed, not sent** (`pending_shutdown`, consumed in
`remove_tile`). The window manager's own half needed nothing else: an
application that never watches for closes now fades out completely without
knowing anything happened.

**`WindowSelf.DismissSelf` is `Popup.Dismiss` for windows.** The client says it
is finished -- whether or not it was asked -- and the reply comes when the
window is off the screen. `RuntimeMessage::CloseWindow` is again the one
teardown point, so the deferral is four lines there and no application changed.
It answers any outstanding `WatchCloseRequested`, so the deadline sweep does
not also fire.

The reply is sent from **`remove_tile`**, not from `complete_transition`, and
that is deliberate: `remove_tile` is the one place a window actually goes away,
so a close that skipped the fade, a crash, a forced teardown and the ordinary
path all answer. A client left waiting on a window that died another way would
hold a dead view forever.

**The exit barrier** is the one fork edit (`winit-fuchsia`): one call before
`run_app_on_demand` returns, and a setter for it. The runtime installs a
barrier that waits on a `Condvar` for its outstanding closes, bounded at 2 s.
With no barrier installed the loop returns exactly as upstream's does, so the
edit is inert for anyone else.

### 23.2 What is worth remembering

**A closing animation is a contract between three parties**, and the two epics
that own the pixels are not the one that owns the animation. D2 could write
`start_transition(Closing)` correctly and have it animate nothing for two
weeks, because the client and the component both stop existing on their own
schedule. Every mechanical check passed the whole time -- the transition ran,
completed and cleaned up; only the operator ever saw that the screen was
already empty.

The general form: **an animation on a surface you do not own is not done when
it is started, it is done when everyone who can destroy that surface has agreed
to wait.** For a window that is the client (`DismissSelf`), the component (the
deferred epitaph) and the process (the exit barrier).

## 24. Phase 4c build design: pointer input to an applet (2026-09-09)

4b embedded an applet's view and placed it. It cannot be clicked. This phase is
the re-injection hop §7.2 named and §20.4 deferred.

### 24.1 Why an applet gets nothing today

G4 registers its injectors with `DispatchPolicy::EXCLUSIVE_TARGET`, which
delivers to the named view and to nothing else -- deliberately, because the
window manager holds an infinite hit region and any hit test could resolve back
to it. The panel is a `HitWindow` (E1 §7.4's corrected input claim), so a press
anywhere in the bar is injected into the **panel's** view, including the
rectangle where the applet draws. The applet's own view is a legal target --
`Snapshot::IsDescendant` is transitive (§7.0), so being a grandchild is not the
problem -- but nobody is naming it.

Which is the honest form of the ownership argument §7.2 makes: **whoever
injects must first decide which view a press belongs to, and only the panel
knows where its applets are.** So the panel re-injects, one hop further down,
exactly as the window manager does one hop up.

### 24.2 The seam

The panel's runtime already decodes the mouse stream (`input.rs::MouseDecoder`)
before turning it into winit events. That decoder is the only place that sees
every sample in the panel's own view coordinates, so it is where the fork in
the road goes:

* a sample **outside** every applet rect becomes winit events, as today;
* a sample **inside** one is injected into that applet's view instead, and the
  panel's own toolkit is told the pointer left.

`applet_input.rs` is the pure half -- rects, hit order, the press latch, and
the enter/leave boundary -- and is unit tested off device, in
`render/injection.rs`'s shape and for the same reason: routing is where a
pointer bug hides, and it is arithmetic.

**Registration is eager, not lazy.** The window manager registers a device the
first time a sample routes to a window, because it has an unbounded, churning
window set. A panel has a handful of long-lived applets, so the injector is
registered when the applet's `ViewRef` resolves and dropped when its view
closes. That removes the whole `DeviceLedger` half of G4 from this side.

**Coordinates need no conversion at all.** The injector's viewport is declared
in the panel's own view space (`extents = [[0,0],[w,h]]`,
`viewport_to_context_transform = identity`, `context` = the panel's own
`ViewRef`), and the decoder's samples are already in that space -- it applies
`viewport_to_view` before anything else. Scenic then hands the applet its own
`view_parameters`, so the applet's runtime subtracts the applet's translation
itself, exactly as every Camellia client already does. **Nothing in this phase
multiplies a coordinate**, which is the property to preserve if the placement
ever grows a scale.

**Injects are serialised through one channel per applet.** `Device.Inject` has
a reply and the decoder is synchronous, so each applet's injector owns a task
draining an `mpsc` queue and awaiting one inject at a time. Spawning a task per
sample would let two batches race and deliver a release before its press.

### 24.3 The latch, and the two boundaries

Two things must be true or a press gets lost or duplicated:

1. **A press latches.** Once a button goes down over an applet, every sample
   until the release goes to that applet even if the pointer leaves its rect --
   the WM-side rule (`render/injection.rs`), for the same reason: a drag that
   starts on a widget belongs to that widget.
2. **Entering and leaving are events, not silence.** Entering an applet emits
   `ADD` to it and `PointerLeft` to the panel's own toolkit, so iced drops any
   hover it was showing; leaving emits `REMOVE`, which also clears any buttons
   the applet believes are held (G4's rule, inherited by construction because
   the event builder is the same shape).

### 24.4 What routing is not allowed to do

The panel must not swallow input it cannot deliver. If an applet has no live
injector -- it has not resolved its view yet, the capability is absent, or its
registration failed -- the sample stays with the panel. A placeholder that
cannot be clicked is a cosmetic failure; a bar with a dead rectangle in it that
eats presses is not.

### 24.5 Route

`fuchsia.ui.pointerinjector.Registry` is already routed from the session to the
window manager (`camellia_wm.cml:82`, `camellia_session.cml:249`), so 4c adds
one entry to the WM's existing `offer ... to: ["#shell"]` block and one `use`
in the panel, both `availability: "optional"` -- the capability is privileged,
and the documented degradation (applets are visible but not clickable) is
strictly better than a panel that fails to start.

The applets collection is **not** offered it. An applet does not inject.

### 24.6 The fixture

`camellia_clock_applet` grows a click: the clock switches between the time and
the date. It is deliberately a change in the applet's **own process** with no
new protocol behind it -- if the pixels change, a press crossed two view
boundaries and a component boundary, which is the whole claim of this phase.

### 24.7 Deliberately not in 4c

* **A popup from an applet.** `CreatePopup` resolves its parent koid against
  windows and shell surfaces; an applet's view is neither, so the window
  manager cannot anchor to it. The fix is for the panel to tell the window
  manager *"this view is a surface I host at this rect"*, which is a small map
  and one method -- and a phase of its own (**4d**), because it makes an applet
  view a first-class popup parent and that decision deserves its own design.
* **Touch.** G4 does not interpose touch, so nothing reaches the panel to
  forward.
* **Keyboard.** Focus policy for a shell surface is E4's design, not this one.

### 24.8 Files

* `winit_fuchsia_runtime/src/applet_input.rs` (new, pure): rects, hit order,
  press latch, enter/leave.
* `winit_fuchsia_runtime/src/shell.rs`: the applet's `ViewRef`, its injector,
  the inject queue.
* `winit_fuchsia_runtime/src/input.rs`: the fork in `MouseDecoder::decode`.
* `camellia_wm/meta/camellia_wm.cml`, `camellia_panel/meta/camellia_panel.cml`:
  the route.
* `camellia_clock_applet/src/main.rs`: the fixture's click.

### 24.9 Build results (2026-09-09)

Built, and 9 new pure tests in `applet_input.rs` green as part of
`winit_fuchsia_runtime_tests` (142 cases total), plus one in the clock's own
suite for the time-only format.

Two things came out of the build that the design had not stated.

**(1) The decode order had to be inverted.** `MouseDecoder::decode` used to
inject the move into winit *first* and read the buttons afterwards. Routing
needs both before it can decide anything -- a press latches to whatever the
pointer is over -- so the whole sample is now decoded, then routed, and only
then turned into toolkit events. That is the same shape as the window
manager's own decoder and should have been the design's §24.2.

**(2) A routed sample must clear the decoder's own button mask.** The mask is
an edge detector: without clearing it, a press delivered to an applet would
still be *remembered* as pressed here, and the matching release -- also
delivered to the applet -- would show up as a release the panel never saw a
press for. Buttons belong to whoever got the press, on both sides of the
boundary.

### 24.10 Phase 4c close-out (2026-09-09)

**QA'd on FEMU.** Every step passed on the first pass, which is worth recording
because it is the first phase of this epic that did.

* The clock still ticks from its own component; `F1: pointer injector
  registered for applet clock` appears at bring-up.
* Clicking the clock swaps the date for the time and back, with
  `[applets:clock] F1: clock applet clicked; time_only=...` logged **by the
  applet's own process** -- a press that crossed the window manager, the panel
  and a component boundary.
* The panel's own slots still take their clicks (menu, launches, placeholder).
* **A drag that starts on the panel and crosses the clock does not toggle it**,
  which is the latch rule tested on the device rather than only in
  `applet_input.rs`.
* Destroying the applet mid-session returns the placeholder, and the bar keeps
  taking its own clicks -- 4b's isolation claim re-confirmed with input in the
  picture.

**The one thing the log says that the design did not.** The two injectors in
the chain are registered in the *opposite* order from the one the events
travel:

```
02353.714 F1: pointer injector registered for applet clock      (panel -> clock)
02465.801 G4: mouse device Some(12) announced (3 buttons)
02465.801 Injector : ... Context koid: 1737012 Target koid: 1737827
02465.801 G4: registered pointer injector for id=shell:camellia_panel
```

The applet's injector existed for **two minutes** before the one that feeds it,
because §24.2 made the panel's registration eager while G4's stays lazy -- the
window manager registers a device on the first sample that routes to a window,
and until the mouse moved there was no device to announce. Nothing had to
sequence them: `Registry.Register` validates the context/target relationship at
registration time and the injected stream is resolved per event, so a hop can
be built before the hop above it exists. **A chain of injectors is not a
pipeline that must be assembled in order**, which is what makes eager and lazy
registration a free choice at each hop rather than a coupling between them.

**What 4c leaves for 4d.** An applet still cannot open a popup: `CreatePopup`
resolves its parent koid against windows and shell surfaces, and an applet view
is neither. Everything else the popup machinery needs -- anchor origin,
dismissal chain, z-order, injection -- is keyed off that one lookup, so 4d is a
map from *a view the panel hosts* to *the surface and rect it sits in*, and one
method for the panel to fill it.

### 23.3 The fade made a closing window clickable (2026-09-10)

The operator's first log after §23 carried a Scenic **ERROR** during a close:

```
Inject() called with invalid event stream: double-add, ptr-id: 0,
    stream-event-count: 1, phase: 1
Injector : CloseChannel called with epitaph: -20
```

`close_tile_now` forgets the window's hover and router state immediately --
D2's "a closing window is un-interactive at once, only its teardown waits for
the fade" -- but it stays in the model until `remove_tile`, so it stays in
`hit_windows`. It was therefore still hit-testable for the whole fade, and
`Router::forget` had erased the WM's knowledge that an injection stream was
open on it while the **device** was still registered. The next sample over the
fading window opened a second stream on that device, which is a protocol
violation, and Scenic closed the injector channel.

Two things were wrong and both are fixed:

* **`hit_windows` now skips a closing window.** This is what "un-interactive"
  has always meant and it was only ever half-implemented -- clearing the state
  a hit *produces* rather than preventing the hit. It also stops a press
  raising a window on its way out.
* **`close_tile_now` drops the injector device too.** `Router::forget`
  *returns* the `Remove` that ends the stream, and this call site has no
  pointer sample to send it with, so the honest way to end a stream here is to
  close the channel -- which `remove_tile` already did a fade later.

**Neither was reachable before §23.** Until the fade, a closed window's client
died within a frame or two, so there was no interval in which a window was both
on screen and closing. The graceful close created that interval, and everything
that had quietly assumed it did not exist surfaced at once. It is the same
shape as C6 §11 and D3b's third defect -- **an animation that keeps a surface
alive longer than before does not add a state, it makes an existing one
reachable** -- and, like C5's focus flip, the mechanism was *a mutator that
returns an action a caller must handle, discarded at one of its call sites*.

## 25. Phase 4d build design: a popup opened *by* an applet (2026-09-09)

4b embeds an applet, 4c gives it the mouse. It still cannot open a menu, which
is the reason the popup view class exists at all (§17.10: an applet menu must
escape the panel's 36 px strip).

### 25.1 One lookup is the whole obstacle

`CreatePopup` refuses a parent it cannot resolve, and `surface_for_koid` knows
three things: windows, shell surfaces, and other popups. An applet's view is
none of them -- it belongs to the panel's Flatland session, not the window
manager's -- so an applet asking for a popup gets `NOT_A_SURFACE`.

**Everything else the popup machinery needs is keyed off that one lookup**: the
anchor origin (`surface_origin`), the chain (`popup_tree`), the stacking
(`interleave` puts a popup immediately above its parent), the depth limit, the
dismissal predicate, and the injector. So 4d does not add a mechanism; it
teaches the lookup a fourth answer.

### 25.2 A hosted surface resolves to *its host's id* and *its own origin*

That split is the design. A registered hosted view answers:

* **id: the host's.** The popup joins the *panel's* chain, sits immediately
  above the panel, and dismisses with it. That is correct and not a
  compromise: an applet menu is visually a menu of the bar, a press elsewhere
  in the bar must close it, and the applet has no surface of its own in the
  window manager's tree to sit above.
* **origin: the host's origin plus the hosted rect's.** The anchor rectangle
  in an applet's `Positioner` is in the applet's own coordinates -- it measured
  its own button -- and this is the only place that knows where the applet
  sits inside the panel.

`surface_for_koid` and `surface_origin` therefore merge into one
`resolve_parent -> (TileId, origin)`. Two functions answering two halves of one
question is exactly how they would drift.

**The owner stays the applet.** `toplevel_root` falls through to the caller's
own koid for a hosted view, so the `MAX_POPUPS_PER_APP` budget is charged to
the applet rather than to the panel -- a misbehaving applet cannot exhaust the
panel's allowance, which is the same isolation argument the collection makes.

### 25.3 Who registers, and why it is privileged

The panel: it is the only component that knows an applet's rect, and it
already sets that rect in `place_applet`. Two new methods on
**`WindowManager`** -- E0's privileged surface, offered to `#shell` and nowhere
else -- because "this view is mine and it lives here" is a claim about
*another component's* view, and the privilege boundary for such a claim is
already a component-graph fact (E1 §7.5).

```
RegisterHostedSurface(view_ref_koid, host_view_ref_koid, rect)
UnregisterHostedSurface(view_ref_koid)
```

Registration is idempotent and replaces, so `place_applet` calls it on every
placement and a moved applet needs no separate update path. Unregistering
**dismisses any popup the hosted view owns**: an applet that dies with its menu
open must not leave the menu on the bar.

`layout/hosted.rs` is the pure half -- the map, the replace-on-re-register
rule, origin composition, and the two refusals: **a host must be a surface the
window manager owns**, and **a hosted view may not itself be a host**, which is
what keeps resolution from following a cycle. Both are arithmetic and both are
tested off device.

### 25.4 The applet side needs nothing new

`camellia.window.WindowSelf` is already offered to `#applets` (4b passed on
exactly what the panel holds), and `CreatePopup` lives on it. So an applet
opens a menu with the same two adjacent statements the panel uses -- and gets
its own koid the same way, from the raw window handle. **No routing, no
capability, no runtime change**: the recursion §7.1 claimed extends to popups
without a line of plumbing, which is the claim this phase actually tests.

### 25.5 The fixture

Clicking the clock opens a small popup under it showing the full date. It
replaces 4c's time/date toggle, which has done its job -- and it is a stronger
proof of the same thing, since a popup that appears *below the panel strip* can
only have come from a view the window manager placed.

### 25.6 Deliberately not in 4d

* **A hosted view as a *window*'s child.** The map allows any surface as host,
  so `camellia_play`'s nested media view (A16) can register later, but nothing
  registers one today and the pointer half of A16 is still absent.
* **Nested hosting.** A hosted view may not be a host; two levels is what the
  panel needs and the refusal is what keeps the resolution total.

### 25.7 Files

* `fidl/camellia.window/window.fidl`: two methods on `WindowManager`.
* `camellia_wm/src/layout/hosted.rs` (new, pure) + `popup.rs`'s `resolve_parent`
  + `window_service.rs` + `wm.rs` wiring.
* `winit_fuchsia_runtime/src/shell.rs`: register on place, unregister on gone.
* `camellia_clock_applet/`: the menu.

### 25.8 Phase 4d close-out (2026-09-10)

**QA'd on FEMU**, all of it on the first pass:

```
F1: applet clock is up; measuring its slot
A8: view 48334 is hosted by id=shell:camellia_panel at Rect { x: 823, y: 0, w: 288, h: 43 }
```

The clock opens a popup **below the panel strip**, anchored to its own left
edge rather than the panel's -- which is the hosted-origin composition
measured on the device, since a popup anchored to the host would appear at the
far left of the screen. A press on the desktop dismisses it, a press on the
system-menu button dismisses it and opens the menu (one chain, one press), and
destroying the applet mid-session takes the popup with it and returns the
placeholder.

**The styling was the one thing to fix**, and it is E2 §11 a second time: the
popup came up as white text on nothing. A libcosmic container is transparent
by default and inherits no `on` colour, so the label sat on the desktop rather
than on a popover. It now wears the same surface the panel's system menu does
-- `background.base`, its own `on`, a one-pixel divider border, and
**`radius_m`**, which is the radius `[theme] popup_corner_radius` cuts the
window manager's drop shadow at, so the shadow's inner arc meets the client's
corner rather than leaving C6 §10's crescent.

It is **transcribed rather than shared**, because an applet is a separate
component with no code in common with the panel. The two agree by both copying
libcosmic's `applet::popup_container`, which is what actually defines a COSMIC
popover -- and that is the honest version of the recursion: the panel is to an
applet what the window manager is to the panel, including having to look up
the same styling rules for itself.

**A8 is complete.** Phases 0-5: multi-window, close arbitration, popups, the
bridge, the applet host, pointer input to an applet, an applet's own popup, and
`about`.

### 25.9 One gap, measured from the bar (2026-09-10)

Reported: the clock's popup sits further below the bar than the system menu
does. Asked whether the gap is configurable -- **it is not**, and both values
were already 6. The difference was two bugs of arithmetic, not of policy:

1. **The applet's anchor height was in the wrong unit.** `APPLET_HEIGHT` was
   43, which is the applet's slot in *device* pixels (36 logical at
   `factor = 1.2`); a `Positioner` is logical, so the anchor claimed a
   rectangle 8 device pixels taller than the applet and the popup fell by
   exactly that. The applet now **tracks** its height from
   `window::Event::Resized`, which is the honest source: the panel sizes the
   slot, so the size the applet asked for at start-up is a request, not the
   answer.
2. **The two menus hung from different lines.** The panel anchored its menu to
   the *button's* bounds, which are inset within the strip, while an applet
   anchors to its whole surface -- so even with equal gaps the two sat about
   two logical pixels apart. The panel now anchors to `(button.x, 0,
   button.width, PANEL_HEIGHT)`: the x and the width are still the button's,
   because that is what puts the menu *under* it, but the bottom edge is the
   bar's. An applet's surface bottom already **is** the bar's bottom, so the
   two now hang from one line by construction rather than by matching numbers.

The gap itself moved to `winit_fuchsia_runtime::popup::BAR_MENU_GAP` -- one
value in the crate every shell client already depends on. That is as close to
"the same parameter" as this can get without protocol budget: a shell surface
is a separate component and cannot read `camellia.toml` (E2 §2), so making it
settable needs either structured config per child or a new `camellia.window`
method, for a number nobody has yet wanted to change.

**Worth keeping:** *two clients under one bar will not agree by both using the
same number* -- they agreed only once they measured from the same edge.

## 26. The libcosmic-shaped popup API, and autosizing (2026-09-19, with E4)

§17.10's three tiers said the popup class "is the replacement for
`Core::get_popup`", which is `#[cfg(wayland_platform)]` and absent here. Until
today the replacement was two calls an application had to place *adjacently*
-- `popup::open(parent_koid, positioner)` then `window::open(settings)` --
after fetching its own view-ref koid through `run_with_handle`, which every
caller re-derived (the panel, the dock, the clock, the notifications applet)
with a `Message::Koid`/`MenuReady` round trip of its own. That is not how a
cosmic-applet is written, and it was the last difference between a popup
here and a popup on Wayland. Two things closed it.

### 26.1 `get_popup` / `destroy_popup` (`winit_fuchsia_runtime::popup`)

On Wayland an applet does:

```rust
let id = window::Id::unique();
self.popup = Some(id);
get_popup(self.core.applet.get_popup_settings(main_id, id, None, None, None))
// ... view_window(id) renders it ...
destroy_popup(id)
```

`SctkPopupSettings`/`SctkPositioner` cannot exist on Fuchsia: they carry
sctk's `Anchor`/`Gravity` and the runtime's Wayland action enum, all under
`cfg(wayland_platform)`. So the runtime provides the same *shape* with its
own types:

```rust
let id = window::Id::unique();
self.popup = Some(id);
get_popup(PopupSettings::new(self.core.main_window_id()?, id, positioner))
// ... view_window(id) ...
destroy_popup(id)
```

`get_popup` returns a `Task`: it resolves the parent's koid through iced's
own window handle (the one place an application's `window::Id` meets a
Fuchsia koid), asks the window manager for the popup, and opens the iced
window **under the caller's id** -- `runtime::window::Action::Open(id, ..)`
directly, since `window::open` mints its own. The A8 §17.1 adjacency rule
is now inside one task, so no caller can put anything between the two.
`destroy_popup(id)` is `window::close`, which the runtime already turns into
`Popup.Dismiss`. `Positioner` keeps xdg's nine-value vocabulary; its
`width`/`height` are the size the popup opens at, and `(0, 0)` opens at one
pixel and lets autosize take over -- `SctkPositioner { size: None }`.

The panel's system menu and the dock's context menu and hover label are
written this way now; `Message::Koid` and `MenuReady` are gone, and so is
the panel's page-change `reposition` (§26.2 does it). A port of a
cosmic-applet's popup code is a type rename and the positioner.

What stays different, on purpose: `get_popup_settings` -- libcosmic's
applet context derives anchor/gravity from `COSMIC_PANEL_ANCHOR` and its
size from `COSMIC_PANEL_SIZE`; Camellia's applets measure their own button
and pick the edge themselves (`Positioner::menu_under`, `bar_menu_gap`),
because the panel's geometry is the window manager's, not an env var's.

### 26.2 Autosize, end to end

`widget::autosize` was §6.3's deferred item. The mechanism is upstream's:
the widget measures its content and asks the runtime for a window of that
size; iced's winit runtime drains the request and calls
`Window::request_surface_size`; on Wayland that is an `xdg_popup`
reposition. Three seams were dead here and are closed (E4 §14 has the
detail): the `RequestResize` event is Wayland-only, so `autosize` requests
on every `RedrawRequested` under `cfg(target_os = "fuchsia")` and the
runtime drains on that same redraw (its own drain waits for pending events,
which a redraw does not produce); `winit-fuchsia`'s `request_surface_size`
forwards the logical size through `FuchsiaCallbacks::request_size` instead
of recording it; the runtime turns a popup's request into `Popup.
Reposition` with the popup's last positioner at the new size, ceiled (a
319.3 rounded to 319 was a viewport a third of a pixel short, and the
scrollable inside showed a bar for it). The `autosize` cargo feature is
enabled in the tree, so upstream's own gate is used.

**Two upstream quirks in `autosize` itself, found by the panel's menu
keeping its scrollbar (2026-09-19).** First, `auto_width(false)` replaced
the widget's *whole* limits with the window's, so the autosized axis was
clamped to the window too: a menu taller than the window it opened in
measured as "the window, minus the border", asked for that, and could never
grow -- only shrink. The non-auto axis now takes the window's bounds and
the autosized axis keeps the widget's own. Second, the request reported the
content's size on *every* axis, and content inside libcosmic's window
border is 2 px narrower than the window, so every popup shrank by 2 px once
per open; the Fuchsia request now reports the window's size (`viewport`)
for a non-auto axis.

The rule for content: inside `autosize`, the autosized axis must be
`Shrink` -- a `Fill` there measures as the widget's `max_height`, which is
what E5's card did through a `center_y(Length::Fill)` (it sets the height)
and a `Fill` accent rule, both now fixed sizes. Menus use
`auto_width(false)` to keep the positioner's width and a `max_height` so a
long list scrolls. The arithmetic each popup used to be sized by is now
only its opening size -- E5's `card_height`, the panel's `menu::height`,
the dock's row sum.
