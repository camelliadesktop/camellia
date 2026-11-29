# E3 — `camellia_dock`: the dock

**Status:** built, unit-tested and given a first FEMU pass 2026-09-19 (§12);
the pointer interactions await the operator's hand QA (§12.4).

The dock is Camellia's third shell client after the panel (E2) and the
wallpaper layer (G5): a content-sized, centred pill on the bottom, left or
right edge holding a launcher button, the favourite applications and every
running one, with indicators, a hover label, a context menu, and a window
manager-driven auto-hide that slides it away when a window needs the space.
No magnification: this is not a macOS clone, it is a dock native to Camellia
and Fuchsia that happens to be nicer than macOS's.

The roadmap's E3 entry said *"same binary as E2 in dock mode"*. **That is
reversed here, on the operator's decision:** `camellia_dock` is its own
component. The panel is slot-based and the dock is item-based, they share no
layout, and E1's promise — a shell surface is a config line plus a libcosmic
application — is precisely what makes a second binary cheap. The one thing
they would have shared, the FIDL-to-iced bridge, is already runtime API
(`winit_fuchsia_runtime::shell`, E2a).

---

## 0. What was verified first

Each of these is a fact the design leans on, read out of the tree rather than
assumed:

1. **A shell surface is already a `TileId`** (`shell.rs::ShellSurface::id`,
   derived from the child name), so D1's `AnimId { tile, kind }` can key a
   tween on it and `build_frame` can move it. Auto-hide needs no new
   animation machinery — only a branch in `build_frame` that applies a
   `TranslateX/Y` tick to a shell surface's transform instead of a window
   frame.
2. **A shell surface's position is one transform** (`ShellSurface::
   transform_id`, viewport as its only child, `layout_shell_surfaces` sets
   the translation once per geometry change). Hiding is one `SetTranslation`
   per animated frame: "composite, don't repaint" holds.
3. **Shell surfaces are hit targets over their whole rect**
   (`shell_hit_windows`, prepended for the bands above windows). A full-width
   transparent strip would eat every click beside a centred pill. This is why
   the pill must be content-sized *in the window manager*, not drawn small
   inside a big surface.
4. **`place_all` is full-edge** (`anchored_rect`: a `bottom` surface spans the
   display's width). Centring a shorter surface is a new case in that pure
   function, not a new mechanism.
5. **`camellia.settings.Config` is unprivileged** and its own doc comment
   anticipates "a shell component that reads a settings section of its own,
   such as the dock's app list". `camellia_bg` is the precedent
   (`start_config_pump`). The dock is a libcosmic app, so its pump runs on the
   runtime's fasync worker via `shell::run_on_worker`, the shape the
   notifications applet's `client.rs` already uses for its own FIDL.
6. **E0 has the verbs**: `WatchWindows` (id, title, app_id, state, workspace,
   focused, attention, stacking order bottom-to-top), `Activate` ("what a dock
   click means", switches workspace), `Minimize`, `Close`. `app_id` is the
   component URL's resource leaf. **`WatchWindows` is not bridged** in
   `shell.rs::Request` yet (only `WatchWorkspaces`/`WatchLayout`); that is a
   small runtime addition.
7. **Popups from a shell surface work** (E2's system menu, E5's toasts). A
   shell surface can parent a popup and a popup's parent must be a surface the
   WM owns — the dock is one. The hover label and the context menu are popups.
8. **`dock: (contents: [...])` already exists** in `defaults.ron` and
   `wm.rs::DockConfig`, reserved and never read. It is replaced, not extended.
9. **The panel's `menu.rs` has a hard-coded `APPS` list.** The app registry
   this task introduces is what E4 and that menu should read; converting the
   menu is a one-line follow-on, recorded in §11.
10. **Fullscreen sits above the `top` band** (`attach_order`). A dock in `top`
    cannot reveal over a fullscreen window. Decided in §7: it does not try.

---

## 1. Goals & Non-Goals

### Goals

- A new component, `camellia_dock`, an ordinary libcosmic application that is
  a shell surface — launched by the WM into `#shell`, no new capability class.
- **Position** bottom, left or right; **content-sized** and centred along its
  edge; a translucent pill with a faint border at the theme's radius; a
  configurable gap from the screen edge.
- **Items**, in order: a launcher button (placeholder until E4), the
  favourites from config, a separator, then every running application that is
  not a favourite. Windows from **all workspaces** count.
- **Indicators**: a dot per window under a running application (capped),
  brighter for the focused one, pulsing for one requesting attention.
- **Pointer only**: left click launches / activates / cycles; right click or
  long-press opens a context menu (activate per window, minimize all, close
  all; pin/unpin greyed until favourites become writable). Middle click does
  nothing. Hover shows a name label above the item — no chip, no glow.
- **Motion**: slide in/out on hide/reveal (WM, D1); neighbours slide apart on
  add/remove (in-surface); a breathing pulse on a launching icon until its
  first window appears; a press-down scale on click. All bounded, all settling
  to zero presents when done.
- **Auto-hide implemented by the window manager**, three policies: `never`
  (reserves a strut), `always` (hidden until the pointer presses the edge),
  `dodge` (default: hidden only while a window overlaps it). No strut in the
  last two.
- Every knob under one `dock` section of `camellia.settings.Config`, which is
  the single authority for the dock's position; the WM synthesises the shell
  surface from it. An `apps` registry in the same config, shared with E4.

### Non-Goals

- **Magnification.** Not now, not later.
- **Keyboard activation** of dock items, a "toggle dock" chord, or keyboard
  navigation inside the dock. Pointer only, by decision.
- **Writable favourites** (pin/unpin, drag-to-reorder). v1 favourites are
  edited in the Settings application. The menu rows exist but are disabled;
  A6's write path is a follow-on (§11).
- A trash item, a files item, or any fixed last item. The files application
  will be an application like any other.
- **Multi-display.** Single display, like everything else in Camellia today.
- Auto-hide for the **panel**. The mechanism is generic (a spec-level flag)
  and the panel could use it, but it ships `never` and is not exercised.
- Reveal over a **fullscreen** window (§7.4).
- Blur behind the pill. There is no backdrop-read primitive (E2 §2).

---

## 2. Architecture & topology

Three parties, two of which exist:

```
camellia_settings ──Config.Watch──▶ camellia_wm ──Config.Watch (same doc)
        │                              │   ▲
        │                              │   │ WindowSelf.SetShellSize (new)
        │                              │   │ WindowSelf.CreatePopup  (hover label, menu)
        │                              │   │ WindowManager.WatchWindows / Activate /
        │                              │   │   Minimize / Close
        │                              ▼   │
        │                        #shell collection
        │                        ┌──────────────────┐
        └────Config.Watch───────▶│  camellia_dock   │──ProposeElement──▶ element_manager
              (dock, apps)       │  (libcosmic app) │
                                 └──────────────────┘
```

**The window manager owns:** where the dock is (anchor + centring from the
client's reported size), whether it is shown (the auto-hide state machine,
fed by its own pointer stream and its own window rects), the slide animation
(D1 on the surface's transform), the strut (only under `never`), and the
pill's z-band (`top`).

**The dock owns:** what is in it (registry ∪ running windows), how it looks
(pill, border, icons, indicators, label, in-surface motion), and every click's
meaning (which E0 verb, which URL to launch).

**Neither knows the other's internals.** The dock never learns it is hidden —
a hidden dock is a dock translated off-screen; it keeps rendering nothing new
because nothing changed. The WM never learns what an item is — it moves one
rectangle.

### 2.1 Dataflow, by event

| Event | Path |
|---|---|
| Config changes (`dock`, `apps`) | provider → WM (synthesises the surface spec; `Reconfigure` on position/margin/autohide) **and** → dock (re-derives items, re-lays-out, re-reports its size) |
| A window opens/closes/focuses | WM snapshot → `WatchWindows` → runtime worker → `ShellEvent::Windows` → dock `update` → indicators, running-set, launch pulse ends |
| Dock content length changes | dock measures → `SetShellSize` → WM `layout_shell_surfaces` re-centres; hit rect follows |
| Pointer moves | WM `handle_mouse_sample` → `autohide::observe_pointer` (pure) → maybe start a slide; samples inside the dock's rect are re-injected to it as today |
| Layout pass | WM `layout_tiles` → `autohide::observe_windows(rects)` → under `dodge`, maybe start a slide |
| Left click on an item | dock `click_policy` (pure) → `Request::Launch` or `WindowManager.Activate(id)` |
| Right click / long-press | dock → `popup::open` (WM popup, parent = the dock) → menu rows → `Activate`/`Minimize`/`Close` per row |
| Hover ≥ 300 ms | dock → `popup::open` label popup anchored above the item; closed on leave |

### 2.2 Why auto-hide is the window manager's

Decided (A1), and the reasons are structural, not taste:

- **G4 made the WM the pointer authority.** A hidden dock has no pixels on
  screen, so only the WM can see the pointer press against the edge. A dock
  that kept a 1 px strip alive to feel for the pointer would need a
  size-changing surface and a resize round trip per reveal.
- **E1 made the WM the surface's positioner.** Hide = translate the surface's
  root transform off-screen along its anchored axis. One call per frame, zero
  IPC to the client, zero raster anywhere. This is the recipe's "composite,
  don't repaint" rule.
- **D1 lives in the WM.** The slide is a `TranslateX`/`TranslateY` tween on
  the surface's `TileId`, retargetable mid-flight (a reveal that turns back
  into a hide half way is one `retarget`), honouring `animations.enabled` and
  `duration_scale` for free.
- **`dodge` needs window rects.** The WM has them; the dock would need a
  geometry feed that E0 deliberately does not expose.
- It is **E6-shaped**: "strut updates must dynamically recalculate the work
  area" is exactly what `never` ↔ `dodge` does live.

### 2.3 Why the pill is content-sized in the WM

Decided (A3). §0.3 is the constraint: a surface's hit rect is its whole rect.
So the surface *is* the pill: the dock reports its wanted size and the WM
centres a surface of that size along the anchored edge. Clicks either side
reach the windows beneath, and the WM's hover/cursor logic needs no new
branch (a shell surface is already a `Body`-only `HitWindow`).

Before the first `SetShellSize` the surface stays parked at (-20000, -20000)
where every shell surface starts — so there is no full-width flash of an
empty pill on launch.

---

## 3. Protocol design (`camellia.window`, within the four-protocol budget)

One new method on the existing unprivileged `WindowSelf`:

```fidl
/// E3: a shell surface's preferred size, in device pixels. The window
/// manager centres a surface that reports one along its anchored edge and
/// gives it that depth; a surface that never reports keeps E1's full-edge
/// rect and its configured `size`. Re-sending replaces. Ignored, with a
/// warning, for a koid that is not a shell surface -- a window's size is
/// its own business and a popup's is its positioner's.
strict SetShellSize(struct {
    view_ref_koid uint64;
    size fuchsia.math.SizeU;
});
```

Device pixels on the wire, converted by the runtime from the logical size the
application measured — the same rule `PlaceApplet` and `popup::Positioner`
follow (G1: the WM works in device pixels; a client measures in logical).

Nothing else is new on the wire. `WatchWindows`, `Activate`, `Minimize`,
`Close`, `CreatePopup`, `Config.Watch` and `fuchsia.element.Manager` all
exist. **No dock-to-WM "I am hidden/shown" traffic**: hidden is a WM-internal
fact (§2.2).

Why not the `WindowGeometryRegistry`? It stores a *window's* preferred
geometry keyed by component URL for A3's placement, and E2 deliberately kept
it away from shell surfaces. A shell surface's size is a live, content-driven
value on an existing channel, not a persisted preference.

Why not a generic E6 registration now? Because this is its first half. E6 is
"layer/anchor/zone registered dynamically"; `SetShellSize` is the one property
a shell surface *must* own because only it can measure it. Layer, anchor and
zone stay policy (config) in v1, exactly as E1 designed.

---

## 4. Configuration

`camellia_settings/data/defaults.ron`; the `dock.contents` list is deleted.

```ron
    // E3/E4: the application registry. `element.Manager` launches but cannot
    // enumerate, and Fuchsia has no `.desktop` analogue, so this is the one
    // list of what a user can start. `icon` is a name from the bundled icon
    // set (K1). A running window whose app_id (the URL's resource leaf)
    // matches an entry wears its name and icon; one that matches nothing
    // wears its title and a generic icon.
    apps: [
        (name: "Gallery",  icon: "applications-graphics", url: "fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm"),
        (name: "Hello",    icon: "utilities-terminal",    url: "fuchsia-pkg://fuchsia.com/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm"),
        (name: "Counter",  icon: "accessories-calculator", url: "fuchsia-pkg://fuchsia.com/hello_world_app_pkg#meta/hello_world_app.cm"),
        (name: "Play",     icon: "multimedia-player",     url: "fuchsia-pkg://fuchsia.com/camellia_play_pkg#meta/camellia_play.cm"),
    ],

    // E3: the dock. The single authority for its position: the window
    // manager synthesises the dock's shell surface from this section, so
    // there is no `shell_surface` entry for it and no second key to drift.
    dock: (
        // "bottom", "left" or "right". Changing it re-places the surface
        // without relaunching (E1's Reconfigure); the move is a snap.
        position: "bottom",
        // "never": always shown, reserves a strut of its depth + margin.
        // "always": hidden until the pointer presses the screen edge.
        // "dodge": shown unless a window on the active workspace overlaps it.
        // `always` and `dodge` reserve nothing.
        autohide: "dodge",
        // Logical pixels; the icon's ink. The pill's depth is derived.
        icon_size: 48,
        // Gap between the screen edge and the pill, logical pixels.
        margin: 12,
        // Favourites, in order, by URL into `apps`. A URL not in `apps`
        // is skipped with a warning.
        favorites: [
            "fuchsia-pkg://fuchsia.com/cosmic_gallery_app_pkg#meta/cosmic_gallery_app.cm",
            "fuchsia-pkg://fuchsia.com/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm",
        ],
    ),
```

Timings (`reveal_delay_ms` 150, `hide_delay_ms` 400, `reveal_edge_px` 2,
hover-label delay 300 ms, long-press 500 ms) are constants in v1, listed here
so they are on the record; promoting one to config is a one-line change and
none has earned a key yet.

**Two readers, one key.** The WM reads `dock.position`, `autohide`, `margin`
(to synthesise the spec) and never `icon_size` or `favorites`; the dock reads
`icon_size`, `favorites`, `apps` and `position` (to lay out horizontally or
vertically) and never `autohide` or `margin`. The synthesised spec:

```
ShellSurfaceSpec {
    url: DOCK_URL, name: "dock",
    anchor: position, layer: "top",
    size: 0 (replaced by the client's SetShellSize),
    exclusive_zone: if autohide == never { None /* = size */ } else { Some(0) },
    margin, background: "" (the dock paints its own pill),
}
```

with a new spec field `autohide: Autohide` (default `Never`), so the
mechanism is per-surface even though only the dock sets it.

`scale.factor` (G1) applies as everywhere: the dock's `icon_size` is logical
and the runtime's `scale_factor()` scales it; `margin` is multiplied once in
`apply_config` with every other config metric.

---

## 5. The window manager half

### 5.1 `layout/shell.rs` — centring

`ShellSurfaceSpec` gains `autohide`. `anchored_rect` gains an optional
`extent: Option<Rect-size>`: when present the surface is `size.depth` deep
and `min(size.length, edge_available)` long, centred on the edge *within the
span the first pass left* (top/bottom own the corners; a left/right dock is
centred in what remains under the panel). The strut arithmetic
(`reserve`) is untouched: depth comes from the reported size when there is
one, and `exclusive_zone: Some(0)` already means "reserve nothing".

Property test: for every anchor, extent and display, the centred rect is
inside the display, inside the first-pass span, and symmetric to the pixel
(or off by one on an odd remainder, on the same side every time).

### 5.2 `layout/autohide.rs` — the state machine (pure)

```
enum Policy { Never, Always, Dodge }
enum Visible { Shown, Hidden }

struct Autohide {
    policy, anchor,
    dock: Rect,               // the placed (shown) rect
    reveal_edge_px: i32,
    reveal_delay, hide_delay: ms,
    // observations
    pointer_at_edge_since: Option<ms>,
    pointer_inside: bool,
    popup_open: bool,         // the dock has a live popup (menu, label)
    overlapped: bool,         // dodge: some window covers the dock rect
    left_at: Option<ms>,      // when the last reason to stay shown ended
    state: Visible,
}

impl Autohide {
    fn observe_pointer(&mut self, x, y, now) -> Option<Visible>;
    fn observe_windows(&mut self, rects: impl Iterator<Item = Rect>, now) -> Option<Visible>;
    fn observe_popups(&mut self, open: bool, now) -> Option<Visible>;
    fn tick(&mut self, now) -> Option<Visible>;   // timers only
    fn hidden_offset(&self, depth_plus_margin) -> (i32, i32);
}
```

Rules, in priority order:

1. `Never`: always `Shown`. Nothing else is evaluated.
2. **Stay reasons** (any one keeps it `Shown`, and resets `left_at`): the
   pointer is inside the dock rect; the dock has a popup open (menu or label);
   under `Dodge`, nothing overlaps.
3. **Reveal**: the pointer is within `reveal_edge_px` of the anchored screen
   edge, inside the dock's span along that edge (± its depth, so a corner
   approach still counts), for `reveal_delay` continuous ms → `Shown`. The
   delay is what stops a drag to the bottom-edge snap zone from revealing it.
4. **Hide**: no stay reason for `hide_delay` ms → `Hidden`. The delay is what
   stops a window drag passing over the dock from flickering it.
5. A returned `Some(v)` is a *transition*; the caller starts the slide. Equal
   state returns `None`, so a pointer sample costs a few comparisons and no
   allocation.

`Dodge`'s overlap test uses the **model rects** of every non-minimized window
on the active workspace, evaluated once per layout pass — not per pointer
sample, and not per animated frame (a window sliding in D5 does not toggle
the dock; the layout after the slide does). A maximized window overlaps by
construction, so under `dodge` a maximized window hides the dock, which is
the whole point of `dodge` reserving no strut.

Unit tests are timestamp-driven (the `store.rs`/D1 shape): reveal needs the
full delay; a pointer that leaves the edge at delay-1 does not reveal; hide
after leave respects the delay; popup-open pins; dodge toggles on overlap and
not on a minimized window; `Never` ignores everything; and the D2-style
retarget case, reveal-then-immediately-hide, produces two transitions and no
stuck state.

### 5.3 `wm.rs` / `shell.rs` — wiring

- **Position** = `applied_rect` (from `layout_shell_surfaces`) **+ anim
  offset**, the C5a/D2 "layout and animation are separated, not sequenced"
  rule: `layout_shell_surfaces` may run mid-slide (a config edit, a resize)
  and must not stomp the tween. `ShellSurface` gains `anim_offset: (i32,
  i32)`; one `set_translation` emission point sums both.
- **`build_frame`** applies `TranslateX/Y` ticks whose `AnimId.tile` is a
  shell surface's id to that offset. Completion (the tween's `done`) under
  `Hidden` leaves the surface at its hidden offset; nothing is detached or
  released — a hidden dock is still live (its client, its strut-less rect,
  its `WatchWindows`), it is just off-screen.
- **Hit rect follows the visual rect**: `shell_hit_windows` uses
  `applied_rect + anim_offset`, so a half-hidden dock is clickable where it is
  drawn and an off-screen one is never hit. This is C7's rule (hit truth =
  visual truth) applied to a second class.
- **`handle_mouse_sample`** calls `observe_pointer` before routing; a
  transition starts `animate_property(dock_id, TranslateY, from, to, style)`
  with `from` read from the live offset (retarget semantics are D1's).
- **`layout_tiles`** calls `observe_windows` after placements are final
  (D4's `sync_focus_levels` position: watch the model from inside the layout,
  never per verb).
- **Popup open/close** for a popup whose parent is the dock calls
  `observe_popups`. The popup machinery already knows every popup's parent.
- **Strut**: under `never` the synthesised spec's zone is its depth, so
  `effective_struts` needs nothing new; flipping the policy live is a
  `Reconfigure` and the next layout re-derives the work area (E1 §8's
  `reapply_managed_geometry` already handles a work-area change for maximized
  windows).
- **Popup placement while sliding**: a popup anchored to the dock is placed
  from the dock's *shown* origin; a popup being open pins the dock shown
  (§5.2 rule 2), so the two never disagree.

### 5.4 Fullscreen

A fullscreen window is above the `top` band and the dock is in it. Under
`dodge` the fullscreen window overlaps, so the dock hides; the edge reveal is
**suppressed** while the focused window is fullscreen (one predicate in
`observe_pointer`'s caller), because revealing would slide it in *under* the
video. Under `never`, fullscreen already covers struts (E1). This is
consistent with E1's "a video with a bar across it is simply wrong", and it
is the one place the dock is deliberately less eager than macOS.

---

## 6. The dock half (`camellia_dock`)

An ordinary libcosmic application with `cosmic::applet::run`'s flag block set
(E2 §9's trap: no header bar, no content container, no border padding),
launched into `#shell` by the synthesised spec.

### 6.1 Model (`model.rs`, pure)

```
struct AppEntry { name, icon, url }                 // from `apps`
struct Item {
    kind: Launcher | App(AppEntry) | Foreign { app_id, title } ,
    pinned: bool,
    windows: Vec<WindowRef { id, title, workspace, focused, attention, minimized }>,
    launching_since: Option<Instant>,
}
struct Model { items: Vec<Item>, separator_after: Option<usize> }

fn derive(registry, favorites, windows: &[WindowInfo], prev: &Model, now) -> Model
fn click(item) -> ClickAction  // Launch(url) | Activate(id) | Nothing
fn menu(item) -> Vec<MenuRow>
```

`derive` is total and order-stable: launcher first; favourites in config
order, present whether running or not; then running non-favourites in
**first-seen** order (carried over from `prev`, so a window opening does not
reshuffle the tail); the separator only when both halves are non-empty
(the launcher needs no separator, by decision). A window's `app_id` is
matched to an `AppEntry` by the URL's resource leaf (`WindowInfo.app_id`'s
documented definition), so one `cosmic_gallery_app.cm` with three windows is
one item with three dots.

`click`: not running → `Launch` and mark `launching_since`; running and
**no window focused** → `Activate` the topmost (the snapshot is stacking
order, so the last of its windows in the list); running and **one of its
windows focused** → `Activate` the next window after the focused one in the
item's list, wrapping — which is "do nothing" when it has exactly one window
(a single-window focused app does not minimize on click, by decision).

`launching_since` clears when a window with that app_id appears, or after
10 s (a launch that fails or an app that opens no window must not pulse
forever). The pulse is the only in-surface animation with an external end
condition.

`menu`: one row per window (title, or "Window N" for an empty title) →
`Activate`; then **Minimize all** → `Minimize` each; **Close all** →
`Close` each; **Pin** / **Unpin**, present and disabled with a tooltip until
A6 lands, so the menu's final shape is visible from day one. No "New window":
not asked for, and a favourite's icon already launches.

### 6.2 View

- **Orientation** from `dock.position`: a `row` for bottom, a `column` for
  left/right.
- **Pill**: a `container` with the theme's `background.base` at 0.85 alpha,
  a 1 px border in the theme's divider colour, radius from the theme (the
  build phase reads `radius_l` vs `radius_xl` out of `cosmic_theme` and
  picks the one that gives a fully round end at this depth, as cosmic-panel's
  "round" style does; recorded as an open item in §10). Depth =
  `icon_size + 2 * padding` with `padding = spacing.space_xs`. The dock paints
  this itself because a WM filled rect cannot be rounded (E2 §7.1) — so the
  surface's `background` is `""` and the client's pixels are the pill,
  composited `SrcOver` (C2 §12) over the wallpaper.
- **Item**: the icon (`cosmic::widget::icon::from_name(icon).size(icon_size)`,
  from the routed `/icons` dir, K1) in a `mouse_area` giving press, release,
  right-press, enter, leave. **No hover chip** (decision D3). Beneath (or
  beside, for a vertical dock) a row of up to three 4 px dots: the theme's
  accent for the focused app's dot, the `on_background` colour at reduced
  alpha for the rest; an `attention` window's dot animates its alpha.
- **Separator**: a 1 px line in the divider colour, `spacing.space_xs` from
  each neighbour.
- **Hover label**: after 300 ms over an item, `popup::open` with a
  `Positioner` anchored `TOP` of the item's rect (or `RIGHT`/`LEFT` for a
  side dock), gravity away from the edge, holding the name in a small pill;
  closed on leave or press. A popup rather than an in-surface tooltip because
  the surface is exactly the pill and a label above it would be clipped.
- **Context menu**: right-press or a press held 500 ms →
  `popup::open` anchored to the item, the rows from `model::menu`; styling
  transcribed from libcosmic's `applet::popup_container` as the clock applet
  did (a separate component shares no code).

### 6.3 In-surface motion

`lilt` is already a direct third-party dep (D1). The dock runs a
`iced::time::every(16 ms)` subscription **only while any tween is in
flight** (`Subscription::none()` otherwise), so an idle dock issues no
presents — the panel's §10.1 clock cost is exactly the trap to avoid here.

| Motion | Tween | Trigger / end |
|---|---|---|
| Press-down | item scale 1.0 → 0.9 → 1.0, ~120 ms out-quad | press / release |
| Launch pulse | item scale 1.0 ↔ 1.08 sine, 1.2 s period | `launching_since` set / cleared |
| Add / remove | the item's allotted length 0 → full (or full → 0), 200 ms out-cubic; neighbours follow because layout is the sum | `derive` diff against `prev` |

A removed item stays in the view at shrinking length until its tween is done,
then leaves the model. The model diff is the same "layout and animation are
separated" rule as the WM's: the model is right immediately, the picture
catches up.

`SetShellSize` is sent whenever the *target* length changes, not per animated
frame: the WM centres the surface at its final size once and the in-surface
tween plays inside it. That means a growing pill briefly has empty ends and a
shrinking one is briefly clipped by a surface that has already shrunk — the
build phase decides which of the two orders (send-then-animate for growth,
animate-then-send for shrink) reads best; §10.

### 6.4 The bridge

Runtime additions in `winit_fuchsia_runtime::shell`:

- `Request::WatchWindows` and `ShellEvent::Windows(Vec<WindowSummary>)` — a
  plain-data mirror of `WindowInfo` (no FIDL types cross to tokio, E2a's
  rule).
- `Request::Activate(u64)`, `Request::Minimize(u64)`, `Request::CloseWindow(u64)`.
- `shell::set_shell_size(logical_w, logical_h)` → converts by the scale
  factor → `WindowSelf.SetShellSize` on the worker.
- The dock's `Config.Watch` pump: `run_on_worker` with the `camellia_bg`
  loop, RON-parsed **in the dock** into its own `DockSettings { position,
  icon_size, favorites, apps }` (a serde struct that ignores every other
  key, as the provider's contract allows).

Whether E2a already gives a shell surface the "not a window" pump set (E2
§10.2's 200-rejected-round-trips issue) is checked in the build phase; if it
still starts the window pumps, that fix belongs here because the dock is the
second client to pay it.

---

## 7. Decisions taken (2026-09-19, by the operator)

1. Auto-hide is the window manager's (A1); `dodge` is the default (A2).
2. Content-sized, centred pill; the WM centres it from a client-reported size
   (A3). The protocol addition is `WindowSelf.SetShellSize`.
3. The `dock` section is the single authority for position; the WM
   synthesises the shell surface (A4). No `shell_surface` entry for the dock.
4. The app registry is `apps` in `Config`, shared with E4 (A5).
5. Favourites are config-only in v1 (A6); Pin/Unpin rows are present but
   disabled.
6. Click: focused → cycle its windows (a single window: do nothing); not
   focused → activate topmost; not running → launch. Right click and
   long-press open the window list / context menu. Middle click does nothing
   (D1, D2).
7. No hover chip or glow; a name label above the item, as macOS (D3).
8. Indicators on; windows from all workspaces; `Activate` switches (D4).
9. Motion: slide in/out (WM), neighbours slide on add/remove, launch
   breathing pulse, press-down scale (D5).
10. Translucent pill, faint border at the theme radius, depth from icon size
    + padding, a separator between favourites and unpinned running apps, a
    launcher placeholder first with no separator, no trash / fixed last item
    (D6).
11. Pointer only — no keyboard activation, no toggle chord (D7).
12. A position change snaps; the surface is re-placed, not relaunched (D8).
13. Testing per §9 (T1).
14. *Assumed, not asked:* the dock lives in the `top` band and does not
    reveal over a fullscreen window (§5.4); the roadmap's "same binary as E2"
    is reversed; timings are constants.

---

## 8. Performance & security

**Performance.**
- Idle: zero presents from the dock (subscription only while animating) and
  zero from the WM (a hidden or shown dock at rest is a transform nobody
  touches). A hover label or menu is one popup, released on close.
- Per pointer sample under `always`/`dodge`: `observe_pointer` is integer
  comparisons on a cached `Rect`, no allocation, no IPC. Under `never` it is
  one branch.
- Per layout pass under `dodge`: one overlap scan over the active workspace's
  placements, already in hand.
- Per slide frame: one `SetTranslation` on one transform, inside the existing
  D1 `build_frame` tick; no raster.
- `WatchWindows` churn: one snapshot per WM change (focus, open, close,
  title); the dock re-derives the model (allocates once per snapshot, not per
  frame) and re-renders once. A title change re-renders the dock for nothing
  visible unless a label popup is open — acceptable; if it measures, the
  bridge can filter on the fields the dock reads.
- Icons: `icon::from_name` reads SVGs once and caches per the recipe's IO
  rule (the runtime's existing icon cache; verified in build).
- Memory: one 48-icon-tall strip of client buffers at the pill's size (three
  buffers, B10), not a full-width strip: at 1920 wide that is roughly a
  tenth of what a full-edge surface would allocate.

**Security / sandbox (`camellia_dock.cml`).** `use`: Flatland, sysmem
allocators, `fuchsia.fonts.Provider` (optional), `camellia.window.WindowSelf`,
`camellia.window.WindowManager` (already offered to `#shell` — the privilege
is the collection), `camellia.settings.Config` and `Theme` (unprivileged
watches), `fuchsia.element.Manager` (launch), the `/icons` directory (K1).
**Not** `ConfigManager` (favourites are read-only), **not**
`pointerinjector.Registry` (the dock hosts no views), **not**
`fuchsia.component.Realm` (no children). Every one of these is already offered
to `#shell` by E2/G5/E5, so — as with the panel — no `camellia_session.cml`
change is expected; verified in build. The privileged part of what a dock does
(enumerate every title, move focus arbitrarily) is `WindowManager`, and the
boundary stays what E0 made it: component routing.

---

## 9. Testing

- **Pure, host-runnable** (`fx test camellia_wm_tests`, `camellia_dock_tests`):
  `layout/shell.rs` centring + property test; `layout/autohide.rs` timers,
  policies, pin reasons, retarget; `model.rs` derive order/stability,
  matching by resource leaf, click policy over every (running, focused,
  window-count) combination, menu rows, launch pulse expiry; the config
  synthesis (`dock` section → `ShellSurfaceSpec`) including the `never` ↔
  strut relationship.
- **Packaged-config test** (the G5 shape): `defaults.ron` parses, every
  favourite is in `apps`, every `icon` name exists in the packaged icon set
  (G6 §8's "an absent icon renders as nothing, unchecked" is exactly the trap).
- **B8 golden `dock` scenario**: harness config with `autohide: never`, two
  apps running, one favourite not running — pins the pill, border, icons,
  separator and dots on a settled scene. A second crop of the same scene with
  `autohide: dodge` and the gallery `Activate`d **maximized** via
  `RequestState` from the harness (E0 verbs, no input needed — what the
  roadmap noted E3 "routes around") pins the hidden state as *absence* of
  the pill and an unchanged work area.
- **Hand QA on FEMU at `duration_scale`** (the D-epic rule: every mechanical
  check here is about states, the slide is about the frames between): reveal
  by edge press, hide on leave, dodge on maximize/restore/drag, popup pins the
  dock, position switch, launch pulse to first window, cycle on click,
  long-press, and the fullscreen suppression. Inspect: `root/render/
  presents_total` frozen with the dock idle; a new gauge
  `root/shell/dock_visible`.

---

## 10. Open items for the build phase

1. `radius_l` vs `radius_xl` for the pill (§6.2) — read from `cosmic_theme`,
   choose by looking.
2. Send-then-animate or animate-then-send for `SetShellSize` on add/remove
   (§6.3).
3. Whether E2a already spares a shell surface the window pump set (§6.4).
4. Whether `WindowInfo` needs a per-window "minimized" fast path for the menu
   (it is `state == MINIMIZED`; nothing new expected).
5. The launcher placeholder's action: log only, until E4 gives it
   `Request::OpenLauncher`.

---

## 11. Follow-ons this creates

- **A6 v2 — writable favourites**: a write path for pin/unpin/reorder
  (offer `ConfigManager` to the dock, or a dock-owned `/data/dock.ron` that
  `Config` seeds). The menu rows are already in place.
- **E4** reads `apps`; the panel's `menu.rs` `APPS` list should read it too
  (one function).
- **Panel auto-hide** is one config key away once the spec field exists;
  unexercised in v1.
- **E6** inherits `SetShellSize` as its first dynamic shell property.

---

## 12. Build and first FEMU pass (2026-09-19)

Built the same day as the design, in the order §0 suggested: the two pure WM
modules, the FIDL method, the WM wiring, the runtime bridge, then the crate.
Everything in §1's goals is in the tree; what follows is what changed on the
way and what the device said.

### 12.1 Deviations from the design, and why

1. **`dock.enabled`** was added (default `true`). The B8 harness's base
   config pins a desktop with no shell surface, and since the dock is
   *synthesised* rather than listed under `shell_surface`, `shell_surface: []`
   could no longer switch it off. One key, one reason.
2. **The in-surface tweens are hand-rolled, not `lilt`** (`motion.rs`, ~60
   lines): three properties, no retargeting subtleties, and lilt's
   "a tween to where you already are is a no-op" guard has cost the WM three
   bugs. Easings are `OutQuad`/`OutCubic` only; the pulse is a phase-locked
   sine over `launching_since`, not a tween at all.
3. **Pill radius is `radius_xl`** (open item §10.1): 160 in a round theme --
   fully round ends at any depth -- and 8 in a square one, which is exactly
   cosmic-panel's "round" dock rule. Verified by looking (§12.3).
4. **`SetShellSize` is sent when the model changes** (open item §10.2,
   send-then-animate): the surface is re-centred at its final size at once
   and the slot tween plays inside it. A shrinking pill is briefly clipped
   by a surface that has already shrunk; on FEMU's ~11 Hz frame signal a
   200 ms slide is two or three frames either way, so the alternative could
   not be judged here and this one is the simpler invariant (the WM always
   holds the resting size). Revisit on the NUC (H0) if the clip shows.
5. **E2a already spared a shell surface the window pumps** (open item
   §10.3): `bootstrap_as(SurfaceRole::ShellSurface)` exists and the dock
   uses it. No runtime change needed there.
6. **The runtime bridge gained four requests and one event**
   (`WatchWindows`, `Activate`, `Minimize`, `CloseWindow`, `SetShellSize`;
   `ShellEvent::Windows(Vec<WindowSummary>)`, plain data so no FIDL type
   crosses to tokio), plus `shell::set_shell_size(logical_w, logical_h)`,
   which converts by `ui_scale()` once, in the runtime, so the dock never
   multiplies a coordinate -- `PlaceApplet`'s rule.
7. **The WM's `Reconfigure` path for a policy or anchor change** retires any
   in-flight slide, re-evaluates the machine, snaps the offset and re-arms
   the timer. The first version re-evaluated and discarded the transition,
   which left `root/render/dock_visible` stale after a live `autohide` edit
   (found on device, §12.3); the gauge is now written from every snap and
   every transition, so it cannot be stale by construction.
8. **The machine starts `Hidden` under a hiding policy** and is shown by the
   first layout's overlap answer (or an edge press), rather than starting
   shown and sliding out from under a window that was already there. It
   also refuses to transition before it has been placed, so an unplaced
   surface holds no timer.

### 12.2 What is verified mechanically

- **WM:** 25 new pure tests -- `layout/autohide.rs` (17: the two delays,
  the widened edge zone, the popup pin, `dodge` on overlap and not on a
  minimized window, fullscreen suppression, reveal-then-leave, a live policy
  switch, per-anchor hidden offsets, side-edge presses, strict overlap) and
  `layout/shell.rs` (9: centring per anchor, the odd-remainder rule, the
  span clamp, a property test over every anchor and length, `with_reported`,
  `place_all` with lengths, `Autohide` parsing, a hiding surface reserving
  nothing, an autohide edit being a `Reconfigure`). The packaged-config test
  now also holds every favourite to the registry and every registry icon to
  K1's generated icon list, so a typo in `defaults.ron` fails on the host.
- **Dock:** 17 pure tests -- `model.rs` (order, first-seen tail stability,
  duplicate and unregistered favourites, the whole click table, the launch
  pulse's two ends, menu rows), `settings.rs` (the slice parses and ignores
  the rest, defaults, clamps), `motion.rs` (tweens, easings, press/release,
  the pulse's bounds and period, arriving/leaving).
- **B8:** a new `dock` scenario (per-scenario config enables the dock under
  `never`; a running favourite and an unpinned running app) pins the pill,
  border, launcher, three favourites, separator and both dot colours in one
  380x104 crop. **All six scenarios, eleven crops, `worst=0`** -- the ten
  pre-existing goldens are byte-identical with the dock present in the build
  and disabled in the harness config, which is where a strut or z-order
  regression would have shown.

### 12.3 The first FEMU pass

- **The koid race fired on the first launch**, exactly as C1b's titles and
  C6's decorations did: `SetShellSize from koid ... before its view
  resolved; holding`, then `applying the size dock reported before its view
  resolved` 100 ms later. `pending_shell_sizes` is why the pill is on screen.
- **`dodge` behaves:** the dock came up `Hidden -> Shown` on an empty
  desktop; launching the gallery (a large window) hid it; a live switch to
  `never` reserved a 121 px strut and moved the window up; switching back
  to `dodge` left it shown, correctly, because the window no longer
  overlapped. `dock_visible` was stale across that switch -- fixed (§12.1.7).
- **The tail and the indicators:** launching `cosmic_multi_window_app`
  (unpinned) grew the pill from 370 to 477 device px with a separator and a
  fifth item; the running gallery wore a grey dot and the focused app an
  accent one.
- **All three positions**, switched live: bottom, left (centred in the span
  under the panel, dots on the edge side) and right. Each is a
  `Reconfigure`, no relaunch, and the move is a snap.
- **Idle:** the dock's `presents_total` was frozen at 20 across ten seconds
  with nothing moving. The frame subscription exists only while a tween, a
  press, a pending label or a pulse is live.
- **The B8 gotcha, not a dock one:** a run without `--reset` after
  `settings-ctl` edits failed to stabilise `blank_session` -- the harness's
  documented stale-override case, where the live config still had the
  packaged panel and its clock. `--reset` is the answer it prints.

### 12.4 What needs a hand (the D-epic rule)

No input can be synthesised on this FEMU, so every pointer path is verified
by unit test and by reading, not on device: the hover label (300 ms, above
the item, closes on leave), click-to-launch with the pulse, click-to-activate
and cycle, the press-down dip, long-press and right-click opening the menu
with its rows, `Minimize all` / `Close all`, the edge-press reveal under
`always` and `dodge`, hide after leaving, and a popup pinning the dock shown.
Watch `root/render/dock_visible` and the `E3:` log lines while doing it; run
at the packaged `duration_scale` 2.0 first, then 5.0 for the slides.

### 12.5 The operator's first hand pass (2026-09-19)

Everything in §12.4 worked -- hover label, click, cycle, menu, the press dip,
the launch pulse -- except one thing, and three visual notes came with it.

- **The dock could not be brought back under `dodge`.** A large window hid
  it; the pointer at the bottom of the screen did nothing; resizing the
  window (so it no longer overlapped) brought it back. §5.2's reveal zone
  was *the pill's own span*, widened by its depth: a rule that is correct,
  invisible, and unguessable when the pill is not on screen to show where
  its span is. **The reveal zone is now the whole anchored edge**, which is
  also macOS's rule. Standing lesson: a hidden thing's reveal gesture cannot
  depend on where the hidden thing *was*.
- **Rounded rectangle, not a pill; transparent; configurable.** `radius_xl`
  read as too round. The `dock` section gained `radius` (logical px, 20),
  `background` (`#rrggbb`/`#rrggbbaa`, empty = fully transparent, the
  default) and `border` (same forms, empty = the theme's divider colour).
  The window manager carries the three keys for the schema only; the dock
  reads them. The Settings application's Appearance page gained a **Dock**
  section (enabled, position, auto-hide, icon size, edge gap, radius); the
  two colours are `HIDDEN` (no hex editor yet) and `dock.favorites`/`apps`
  are `STRUCTURED`.
- **The icons sat above the pill's centre line**, because the dot band was
  stacked *under* the icon. The band is now the pill's padding across the
  edge on **both** sides (`DOT_ROW` 10), so the icon is centred and the dots
  live in the band nearest the screen edge.
- **The `dock` golden needs recapturing** for the new look (`--reset
  --update dock`); the other ten crops are unaffected. Note for the harness:
  an *interrupted* run leaves its override stores installed (the provider's
  `config.ron` and `theme.ron`), and the next session restart comes up at
  scale 1.0 with no dock and no panel -- remove the two files (or run the
  harness to completion) to get the packaged desktop back.

### 12.6 Second and third hand passes, and the close-out (2026-09-19)

Three more defects, each found by the operator with a mouse and diagnosed
from the WM's own logs and Inspect -- the D-epic pattern exactly.

- **The label re-opened forever and pinned the dock shown.** After a hover
  label opened, the dock never learned the pointer had left: the runtime's
  mouse decoder ignored the stream's `EXITED` status (the WM's farewell
  `Remove` is the *only* leave signal a client gets), and iced's
  `mouse_area` returns early on `CursorLeft` without firing `on_exit`. So
  `hover` stayed set, every close re-opened the label from it, and -- since
  an open popup pins the dock shown -- `dodge` could never hide it. Fixed at
  both ends: `MouseViewStatus::Exited -> WindowEvent::PointerLeft` in
  `winit_fuchsia_runtime/src/input.rs` (every libcosmic client now gets a
  real leave), and the dock listens for `CursorLeft` at the window level,
  makes the label one-shot per enter, and closes it on leave.
- **The pointer at the bottom did nothing, and labels appeared over no
  dock.** `root/input/last_mouse_sample` answered it: FEMU reports the
  pointer at **`y = 1080`** on a 1080-row display, one past the last row.
  Two half-open checks went wrong at once -- the edge band (`y < 1080`)
  never saw a press, and the hidden dock's rect *starts* at 1080, so the
  sample hit it and the WM routed the pointer into an invisible dock, whose
  labels then pinned it "shown" while its pixels stayed off screen (the
  "slid out and back down" from the first pass). Fixed: `observe_pointer`
  clamps the sample into the display before the edge test (a sample on or
  past the edge is a press on it), and `shell_hit_windows` skips a surface
  with no pixel on the display. `root/input/{last_mouse_sample,
  hover_target, mouse_samples_total}` stay, because "the pointer is here and
  nothing happens" is a report this desktop will get again.
- **Menus taller than their rows.** The dock's menu counted each 1 px
  divider as a 32 px row; the panel's was a hard-coded 350. Content-measured
  autosizing is not available -- `Popup.Reposition` exists (E5), but the
  only measurement primitive misbehaves inside a `scrollable` in the fork
  (A8 SS17.9) -- so both use E5's arithmetic: fixed row heights, height
  summed from the row list (`menu::height`, pure and tested), and the panel
  now `reposition`s its menu when a page change alters the height -- the
  first `Reposition` used for a *resize*.

Also on the operator's request: the hover label wears the pill's own fill
and border; the `dock` golden was recaptured for the transparent
rounded-rectangle look.

### 12.7 A wedged desktop, found while playing (2026-09-19)

Not a dock bug, but found in the dock's QA and worth its place here. The
desktop went unresponsive after a workspace switch: still painted, answering
nothing (`text_manager: Key listener timeout` for the WM's own ViewRef,
`mouse_samples_total` frozen). The Scenic line just before it:
`InjectorRegistry::Register: |config.target| must be a descendant of
|config.context|`.

The sequence: D5 swipes a window back onto the active workspace, B12a
re-attaches its frame in the layout, and the next mouse sample -- already
over that window, which is in `placements` and so in the hit list -- routes
into it and registers an injector **before Scenic has applied the present
that re-attaches it**. Scenic rejects the config. And the way it rejects it
is the bug: it closes the *device* channel with an epitaph and **never calls
the `Register` callback** (`pointerinjector_registry.cc:122-127`), so G4's
`registry.register(..).await` inside `handle_mouse_sample` never returns and
the whole message loop parks on it. Latent since B12a made a detached target
reachable; it needs the pointer to be resting on the entering window during
the swipe.

Fixed in `injector.rs::register_device`: the reply is raced against the
device channel closing and a 2 s deadline. A rejected registration is now
the ordinary failure path (the ledger entry is undone, the sample dropped,
the next sample retries once the attach has landed). **Standing rule: never
await a FIDL reply alone when the server's documented rejection is to close
a *different* channel** -- race it against that channel.
