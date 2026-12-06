# G4b — App cursor shapes, GNOME cursor art, hide while typing, wider resize edges

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic G, **G4b** — the app-requested
cursor shape that [g4_wm_cursor.md](g4_wm_cursor.md) left a slot for (§1
non-goals, §8.6). Depends: G4, G4a, C7, S6d. Follow-on: **G4c** (an app
that stops responding; its own design).

## 1. Goals and non-goals

**Goals**

- **An app chooses the cursor over its own content**, the Wayland
  `cursor-shape-v1` model: the app names a shape, the WM draws it from its own
  theme. Over a text field the pointer is the I-beam; over a link, the hand.
- **Every shape Wayland names**: all 36 of `wp_cursor_shape_device_v1.shape`
  (version 2), with Wayland's own numbering, plus **hidden** (Wayland's
  `wl_pointer.set_cursor(null)`, CSS `cursor: none`). CSS has the same 34
  shape keywords as Wayland version 1; version 2 adds `dnd_ask` and
  `all_resize`, and CSS's remaining keywords are `auto` (an app-side choice)
  and `none` (hidden). So this set is complete for both.
- **GNOME's Adwaita cursors**, as vector art: the WM draws them from SVG at the
  display scale and the chosen size, with Adwaita's own colours (no theming),
  and the animated `wait` / `progress` spinners.
- **The WM shows the drag-and-drop cursor** during an S6d drag: `copy`,
  `move` or `no_drop` from the target's answer.
- **Hide the pointer while typing**, on by default, a setting.
- **Pointer size**: Small, Regular (the default, Adwaita's 24), Large,
  Extra large, each multiplied by the display scale; a setting that applies
  live.
- **About** gets an introduction, a thank-you, and a pointer to `NOTICE`
  (same commit, §10).
- **Wider resize edges, and the top edge**: a floating window resizes from a
  band that reaches **outside** its visible edge (into the shadow) as well as
  inside, with generous corners, and from its **top edge and top corners**,
  which today only move it (§11).

**Non-goals**

- **Custom cursor images** from apps (Wayland's `set_cursor` with a surface,
  CSS `url()`). Never: shapes only.
- **Launch feedback** (an "app starting" cursor). Declined.
- **A hung app's spinner.** G4c, its own design (ROADMAP_WM.md): it needs a
  ping, which the WM cannot do without new `WindowSelf` methods and runtime
  threading work.
- **Cursor shapes inside web pages.** `fuchsia.web` has no cursor API in F33
  (`br_backlog.md` item 10); the browser keeps the arrow over the page.
- **Touch** (no cursor) and **multi-display** (G2).

## 2. What exists today

- The WM composites the cursor at the top of the overlay band (G4), moved on
  the presentation clock (G4a). One atlas image, rasterized once from
  hand-drawn tiny-skia polygons (`render/cursor_shapes.rs`, 8 shapes, "inspired
  by Adwaita", not traced and not attributed); a shape change is one
  `SetImageSampleRegion` (`cursor.rs`).
- The WM picks the shape from its own hit test only
  (`render/hover.rs::cursor_shape`): resize arrows on the ring edges, four
  arrows while moving, the arrow everywhere else, including over every app
  (`HoverTarget::Body`).
- The app side already knows the answer. iced computes a
  `mouse::Interaction` per frame (a `text_input` answers `Text`, a button
  `Pointer`), and `iced_winit` calls `window.set_cursor(CursorIcon)` when it
  changes (`libcosmic/iced/winit/src/window.rs:293`). The Fuchsia winit
  backend drops it: `fn set_cursor(&self, _: Cursor) {}` and an empty
  `set_cursor_visible` (`forks/winit_cosmic/winit-fuchsia/src/window.rs:351`,
  `:364`). That is the one missing link.

## 3. The artwork: GNOME's own SVG source

No tracing is needed. GNOME's cursors are already vector art:

- **Source**: `adwaita-icon-theme-legacy` (the cursors moved there from
  `adwaita-icon-theme`, whose README now points to it),
  `src/cursors/adwaita.svg`. It is one Inkscape sheet (1800 x 400) of 571
  paths, no embedded bitmaps. A `slices` layer names one 24 x 24 rect per
  cursor (`default`, `text`, `pointer`, `nwse-resize`, ...), and
  `wait_0001..0060` / `progress_0001..0060` for the spinners. Shadows are
  `feGaussianBlur` filters. Pinned at commit
  `700a078648fca62ba2452c50429ff89723457235` (2026-09-21).
- **Coverage**: the sheet has 34 of the 36 Wayland shapes. GNOME's own build
  aliases the other two: `move` is the arrow (`default`) and `dnd_ask` is
  `context-menu`. (The sheet's `X_cursor` is an X11 legacy name; not used.)
- **Hotspots**: GNOME's build derives each hotspot from a marker layer of the
  sheet. The repository also commits the built cursors
  (`AdwaitaLegacy/cursors/`, Xcursor files); the generator reads each
  hotspot from there at the 24 px size (for example `default` (3, 1), `text`
  (11, 12), `wait` (11, 11)), so the hotspots are GNOME's, not ours.
- **Animation**: 60 frames per spinner at 16 ms (one turn per 960 ms), as
  GNOME ships it.
- **Licence**: the repository's COPYING: "either the GNU LGPL v3 or Creative
  Commons Attribution-Share Alike 3.0 United States License. When attributing
  the artwork, using 'GNOME Project' is enough. Please link to
  http://www.gnome.org where available." Camellia takes **CC BY-SA 3.0**, as
  for the GNOME wallpapers (K9): the share-alike binds the SVGs, never
  Camellia's code.

### 3.1 The generator

`third_party_patches/gen_camellia_cursors.py` (offline, like
`gen_camellia_wallpapers.sh`; Python standard library only):

1. Clones `adwaita-icon-theme-legacy` at the pinned commit (blobless,
   sparse) into a temporary directory.
2. For each needed slice, writes one standalone SVG: the sheet's `defs`
   (gradients, blur filters), the `cursors` and `shadows` layers, and a
   `viewBox` set to the slice rect. Layers labelled `-no-export`, `slices`
   and the spinner-frame scaffolding are dropped. Each file starts with an
   XML comment: source, commit, "Cursor artwork: GNOME Project,
   https://www.gnome.org, CC BY-SA 3.0".
3. Writes `hotspots.txt`: one line per file, `name x y`, in the slice's
   24-unit coordinates.
4. Copies `COPYING` as `LICENSE-adwaita-icon-theme` and the CC BY-SA 3.0
   text.

Output, checked in: `camellia_wm/cursors/` (34 shape SVGs, 118 spinner-frame
SVGs, `hotspots.txt`, the licence files, a `README.md` saying what it is and
how to regenerate it). Packaged as WM resource data
(`/pkg/data/cursors/`), read once at bring-up.

### 3.2 Rendering

`resvg` / `usvg` 0.45.1 are already vendored (`//third_party/rust_crates:resvg`)
and draw with tiny-skia 0.11.4, the version Camellia pins. No new crate.

- The WM parses every SVG once at bring-up (`usvg::Tree`), and keeps the
  trees.
- **The atlas** becomes a 2-D grid of cells (today's is one row, which cannot
  hold 152 cells): 34 shapes plus 59 extra frames per spinner. Cell edge =
  `round(size_units * scale)` plus a margin for the shadow, where
  `size_units` is the pointer size (§6) and `scale` is `scale.factor`.
- **One rebuild at a time, the newest size winning** (`Rebuilds`, pure and
  unit-tested): a size that arrives while one draws waits for it; a drawn atlas
  no longer wanted is released; a failure forgets the request so asking again
  retries. Rebuilds run in the WM's job scope (DEBT14), never detached.
- **Raster runs off the WM's loop**, on a worker thread, because 152 blurred
  SVGs are not the 1.3 ms of G4's 8 polygons. At bring-up the cursor is
  hidden until the first pointer sample anyway; on a size change the old
  atlas stays on screen until the new one is ready, then the image is
  swapped in one present. The raster time is logged and in Inspect.
- Memory: at Regular and the packaged 1.35 scale, cells are about 40 px:
  a 13 x 12 grid, about 1 MB. The worst case (Extra large at scale 2.0, about
  110 px cells) is about 7 MB, held once.
- The hand-drawn polygons in `render/cursor_shapes.rs` go; the file keeps the
  pure layout half (grid, slices, hotspots), still unit-tested.

## 4. Protocol

One method and two types on `camellia.window.WindowSelf`, the existing
shell-to-compositor protocol (the four-protocol budget holds):

```fidl
/// G4b: a cursor shape. Names and values are Wayland's
/// `wp_cursor_shape_device_v1.shape` (cursor-shape-v1, version 2), which
/// are CSS's `cursor` keywords.
type CursorShape = flexible enum : uint32 {
    DEFAULT = 1;       CONTEXT_MENU = 2;  HELP = 3;          POINTER = 4;
    PROGRESS = 5;      WAIT = 6;          CELL = 7;          CROSSHAIR = 8;
    TEXT = 9;          VERTICAL_TEXT = 10; ALIAS = 11;       COPY = 12;
    MOVE = 13;         NO_DROP = 14;      NOT_ALLOWED = 15;  GRAB = 16;
    GRABBING = 17;     E_RESIZE = 18;     N_RESIZE = 19;     NE_RESIZE = 20;
    NW_RESIZE = 21;    S_RESIZE = 22;     SE_RESIZE = 23;    SW_RESIZE = 24;
    W_RESIZE = 25;     EW_RESIZE = 26;    NS_RESIZE = 27;    NESW_RESIZE = 28;
    NWSE_RESIZE = 29;  COL_RESIZE = 30;   ROW_RESIZE = 31;   ALL_SCROLL = 32;
    ZOOM_IN = 33;      ZOOM_OUT = 34;     DND_ASK = 35;      ALL_RESIZE = 36;
};

type Cursor = flexible union {
    1: shape CursorShape;
    /// No cursor while the pointer is over the caller's view.
    2: hidden struct {};
};

// In WindowSelf:

/// G4b: the cursor to show while the pointer is over the caller's view
/// (or a press that began there is held). One-way and unacknowledged, like
/// `SetTitle`, and held the same way if it arrives before the caller's
/// `ViewRef` has resolved. The value is kept until the view sends another
/// or goes away; it is not reset when the pointer leaves. The window
/// manager's own interactions win over it: its window chrome, a move or
/// resize, and a drag-and-drop. An unknown shape shows `DEFAULT`.
strict SetCursor(resource struct {
    view_ref fuchsia.ui.views.ViewRef;
    cursor Cursor;
});
```

Why the value is kept and not reset on leave (unlike Wayland, which clears on
`wl_pointer.enter`): iced sends only when its interaction *changes*. If the WM
reset a window to the arrow on leave, re-entering over the same text field
would never bring the I-beam back, because iced still believes it set it. X11
keeps the cursor as a property of the window for the same reason. A value
that is stale on re-entry is corrected on the next motion event, because iced
recomputes the interaction on every move.

Why no serial: Wayland's serial stops a client setting the cursor after the
pointer has left it. Here the value is stored per view and applied only while
that view is the pointer's target, so a late message cannot affect anyone
else.

## 5. The window manager

### 5.1 Which view's cursor

The WM keeps `cursor_requests: HashMap<koid, Cursor>`, one entry per view that
has called `SetCursor` (cleared when the view goes away; parked in
`view_registry` until its `ViewRef` resolves, as `SetTitle` is). For a pointer
over a `HoverTarget::Body(tile)`, the view whose request counts is:

1. the **hosted view** (an applet in the panel) whose registered rect
   contains the pointer (`popups.hosted`, A8), else
2. the tile's own view (a window, a popup, a shell surface).

While a press is latched (G4 §7.3), the latched tile's view counts wherever
the pointer goes, so a text selection dragged out of its window keeps the
I-beam, as on every other desktop.

A view that never calls `SetCursor` gets `DEFAULT`: Chromium's page,
carnelian apps and the old iced-0.14 path are unchanged.

### 5.1a Shell surfaces: the panel and the dock show the arrow

Found in QA (2026-12-06): the panel, the dock and every applet are libcosmic
apps, so their toolkit asks for the hand over each button and for resize
arrows at the window's own edges (iced gives every undecorated window an
8 px resize border). Over a bar neither belongs. One rule decides it, in the
WM, per shell surface: its entry's `cursor`, `"arrow"` (the default, for
every shell surface: panel, dock, launcher, greeter, wallpaper, the volume
overlay) or `"app"` (for a surface that genuinely needs its app's shapes).
The launcher and the greeter default to the arrow too: they are as
non-resizable as the bars, and the I-beam in their text fields gets through
anyway. An edit to `cursor` is a live reconfiguration (it is in the spec's
reconfiguration key).

`"arrow"` (`CursorPolicy::Arrow`) lets only the I-beam through, so a text
field in an applet's menu (a Wi-Fi password) still shows it; the hand,
resize arrows, a spinner and `hidden` all become the arrow. It covers what
the surface hosts (applets) and opens: a popup takes the policy of the
surface its chain hangs off, so an applet's menu behaves like the panel.
Windows honour every request. No app changes; the toolkit's requests are
still sent, the WM decides what they mean on a bar. Pinned by
`hover::tests::the_arrow_policy_keeps_only_text`,
`shell::tests::cursor_policy_is_the_arrow_unless_asked` and two steps of the
`workspace_indicator` scenario (over an applet button, at the panel's edge).

### 5.2 Precedence

One pure function in `render/hover.rs` replaces `cursor_shape`:

```
cursor_for(target, grab, drag, request, typing) -> CursorOut { shape, visible }
```

From the top, the first that applies wins:

| # | When | Shape |
|---|---|---|
| 1 | hidden by typing (§7) | (shape kept, `visible = false`) |
| 2 | an S6d drag is under way | `copy` if the target takes a copy, `move` if a move, `no_drop` if it refuses or there is no target |
| 3 | a WM move / swap drag | `default`: the plain arrow, as GNOME does (Adwaita's `move` is the arrow) |
| 4 | a WM resize | the edge's resize shape (`ew_resize`, `ns_resize`, `nwse_resize`, `nesw_resize`) |
| 5 | WM chrome (ring edge, title, controls) | as today (C7, C8) |
| 6 | an app's content | its request (§5.1); `hidden` hides |
| 7 | the desktop, or no request | `default` |

The WM's own shapes become names from the same enum (`ResizeH` becomes
`EwResize`, and so on), so there is one vocabulary. Moving a window no longer
shows the four arrows: GNOME keeps the plain arrow, and so does Camellia.

Hidden by an app (row 6) applies only over that app's content: an app cannot
hide the cursor over anything else, and the WM's chrome, grabs and drags
always show one.

### 5.3 The spinner

When the shape is `wait` or `progress`, the WM asks for frames and
`build_frame` picks the frame from the presentation time
(`(t / 16 ms) mod 60`), one `SetImageSampleRegion` per present. It is a
declared redraw source, like a running tween: it stops when the shape
changes, so an idle desktop still presents nothing. It is paused while the
screen is off (F3) and resumes on wake. Whenever a view goes away (closed,
minimized, parked) or the curtain moves, the cursor is decided afresh, so no
view's cursor -- a spinner, `hidden` -- outlives it, and a lock never shows
the user's app cursor over the greeter. The NUC presents at
60 Hz and shows every frame; FEMU (about 11 Hz) skips frames, which is
correct.

## 6. Pointer size

`input.pointer_size`: `small | regular | large | extra_large`, default
`regular`. Logical sizes (Adwaita's design size is 24):

| Setting | Logical size | At the packaged scale 1.35 |
|---|---|---|
| Small | 20 | 27 px |
| Regular | 24 | 32 px |
| Large | 32 | 43 px |
| Extra large | 48 | 65 px |

A per-account setting (not a machine key: it is personal and an
accessibility choice). It applies live: a change re-rasterizes the atlas off
the loop (§3.2). The greeter uses the machine layer's value, as for every
setting.

## 7. Hide while typing

`input.hide_pointer_while_typing: bool`, default `true`, per account.

- **Hides** on a key **press** that the WM forwards to a client
  (`keyboard.rs::process_key_event`, the forwarding branch): not a key the WM
  consumes as a hotkey, not a modifier alone, not a key repeat after the
  cursor is already hidden, and not during a WM grab or a drag.
- **Shows** on any pointer motion, button or scroll (precision touchpad
  scroll included).
- Cleared when the curtain goes up or down, and when `Mod+G` arms the grab
  mode, whose open hand is its only sign.
- Hover, routing and injection carry on unchanged while hidden; only the
  cursor's opacity changes (one `SetOpacity`).
- Off, nothing changes.

macOS and Windows behave this way; on Windows it is the "Hide pointer while
typing" mouse setting.

## 8. The runtime and the winit fork

- **winit-fuchsia** (`forks/winit_cosmic/winit-fuchsia`): a new callback in
  its callbacks struct, beside C6a's `start_move`:
  `set_cursor: Arc<dyn Fn(WindowId, Option<CursorIcon>) + Send + Sync>`
  (`None` = hidden). `set_cursor(Cursor::Icon(i))` calls it with `Some(i)`;
  `Cursor::Custom` is ignored silently (the window keeps the shape it had); `set_cursor_visible(false)`
  calls it with `None`, and `true` re-sends the last icon. Blessed per
  `third_party_patches/README.md`.
- **winit_fuchsia_runtime**: wires the callback to
  `WindowSelf.SetCursor` for that window's `ViewRef`, through `wm_link` (never
  a fresh connect; H7), deduplicated per window. The `CursorIcon` -> FIDL
  mapping is a total table (`CursorIcon` and the FIDL enum are both the CSS
  set), unit-tested.
- iced already maps its `mouse::Interaction` to `CursorIcon`; nothing changes
  in libcosmic.

## 9. Settings

- `camellia_settings/data/defaults.ron`, `input` section: the two new keys
  (`pointer_size: "regular"`, `hide_pointer_while_typing: true`). New keys
  only; no existing value changes.
- `camellia_wm/src/config.rs`: both fields, with serde defaults, applied live
  through the existing config hanging get.
- Settings app, Input page (`input_page.rs`, `schema.rs`): a toggle "Hide
  pointer while typing" and a drop-down "Pointer size" showing Small,
  Regular, Large and Extra large.
- `settings-ctl config set input.pointer_size large` reaches both, as for
  every key.

## 10. About and NOTICE

- **NOTICE**: a section "GNOME Adwaita cursors -- bundled (G4b)": source
  repository and commit, "Cursor artwork: GNOME Project,
  https://www.gnome.org", licence CC BY-SA 3.0 with the paths of the licence
  texts, laid out like the gnome-backgrounds section. The GNOME credit
  appears only there and in the cursor files themselves.
- **About** (`camellia_about`, same commit): an introduction adapted from the
  README's opening (what Camellia is, what the desktop gives); an "Open
  source" section saying that Camellia relies on many open-source projects,
  whose licences and credits are listed in the NOTICE file
  (`github.com/camelliadesktop/camellia/blob/main/NOTICE`; NOTICE is not
  packaged on the device), and thanking all the contributors and
  open-source projects that make it a reality.
- `third_party_patches/README.md`: a "no tree change" row for
  `gen_camellia_cursors.py`; the winit-fuchsia change in the fork's row.

## 11. Resize edges: wider tolerances and the top edge

### 11.1 Today

`render/hover.rs::resize_edge_at`: a floating window resizes from a band
`floating_border + grab_margin` deep (2 + 7 = 9 design units with the
packaged `floating_border: 2`, about 12 px at 1.35), measured **inward** from
its edge only. The **top edge is excluded**,
because the move band owns that strip (the title bar for SSD, C6's band for
CSD), and the top corners exist only as squares on the side bands *below* the
title bar. C7 kept the band inward-only because outward would collide with
C3's shadow region: before G4 the WM received the pointer only over hit
regions it published, so the shadow area belonged to whatever lay beneath.
Since G4 the WM owns an infinite hit region and classifies every pixel
itself, so the band can reach outside the window.

### 11.2 What changes

macOS and GNOME both put the resize area mostly **outside** the visible edge,
in the shadow, and keep only a few units inside, so a scrollbar against the
window's edge stays usable; corners reach further. Camellia does the same.
For a floating window the WM owns chrome on (not fullscreen, not tiled, as
today):

| Zone | Outside the edge | Inside the edge |
|---|---|---|
| Left, right, bottom | `grab_outset` = **8** | `floating_border + grab_margin` = 2 + **3** = **5** (packaged `grab_margin` lowered from 7) |
| **Top** (new) | `grab_outset` = **8** | `grab_top_inset` = **4**; below it the title bar (or C6's 9-unit CSD band) moves the window |
| **Corners** (all four; the top two are new) | an L along both edges, **19** (`corner_reach`) from the visible corner, at the depths above | |

All in design units, multiplied by `scale.factor` like every metric
(`scale_config_in_place`), and clamped to `MAX_BAND_METRIC` (64) first: they
are user-writable, and a huge value must not overflow the geometry. At the
packaged 1.35 scale:

- a side or the bottom edge is about **18 px** wide (11 outside, 7 inside),
  where it was 12 px, all inside;
- the top edge is about **16 px** (11 outside, 5 inside), where it was 0;
- each corner arm is about **26 px** along the edge from the visible corner,
  plus the 11 px outside.

Why these work together:

- The window corner radius is 10 (C2), so a 19-unit reach covers the whole
  curve and 9 units of straight edge beyond it. Because the L follows the
  edges and reaches outside, clicking on the curve itself always resizes.
- The window controls start 7 units below the top (`close_button_inset`),
  below the 4-unit top band, and are tested first anyway: the top-right
  corner never takes the close button.
- A client-decorated window keeps C6's 9-unit move band, of which the top 4
  now resize; it moves from the 5 below, and from its own headerbar
  (`StartMove`, C6a). Hysteresis never grows the top band's inside depth,
  so those 5 units stay the move band whichever way the pointer arrives.
- Thin inside means a scrollbar flush with the window's edge keeps all but
  its outer 5 units (the choice of 2026-12-06, after 11 inside was judged too
  deep for scrollbars).

Rules that keep it safe:

- **Corners beat edges; window controls beat everything** (as today).
- **Upper windows win**: windows are tested top to bottom with their
  outward-grown rect, so a window's outside band takes clicks over the window
  below it (as on GNOME), and a lower window's band never takes clicks over an
  upper window's content. Shell surfaces (panel, dock) stay above windows in
  the hit order, so a band never reaches under the panel.
- **A press in any band is the WM's** and is never injected into an app (G4
  §8.2's invariant).
- Outward bands apply to SSD and CSD alike; for a CSD window they are
  better than inward ones, because they take no client pixels.
- A window against a display edge simply has no outside band there.

### 11.3 Code

All pure, in `render/hover.rs`:

- `resize_edge_at` takes points outside the cell and handles the top edge and
  the L-shaped corners.
- `classify_window` tests the outward-grown rect before `rect_contains(cell)`,
  so a point in the shadow area classifies as `RingEdge`.
- `edge_band_rect` returns the new rects for hysteresis. A corner's region is
  the arm the pointer is in, not the L's bounding box, so leaving a corner for
  the close button is not delayed by hysteresis (G4 §8.4's lesson).
- `config.rs`: `grab_outset`, `grab_top_inset` and `corner_reach` with serde
  defaults;
  `defaults.ron`: the three new keys; `settings-ctl` only, like `grab_margin`
  (in `schema.rs`'s list of keys with no UI row).
- Cursor shapes: top and bottom `ns_resize`, sides `ew_resize`, corners
  `nwse_resize` / `nesw_resize`, as today.

## 12. Performance

- **IPC**: one one-way `SetCursor` per change of interaction, which iced
  already deduplicates (moving across a text field and off it: two
  messages). No message per motion event.
- **WM per pointer sample**: one hash lookup and the precedence match; no
  allocation. A shape change is one `SetImageSampleRegion` plus the hotspot
  re-translation, as today.
- **Raster**: once at bring-up and once per size change, off the WM loop;
  zero per frame.
- **Spinner**: one `SetImageSampleRegion` per present while shown; nothing
  otherwise.
- **Hide while typing**: one `SetOpacity` per hide and per show.

## 13. Security

- No new capability, no new route: `WindowSelf` already reaches every app.
- Scoped by `ViewRef` (SEC2): a view sets only its own cursor, applied only
  while the pointer is over it or a press that began on it is held.
- An app cannot change or hide the cursor over the WM's chrome, during a WM
  grab or a drag, or over another app.
- What an app *can* do: show a misleading shape over its own content (a
  `wait` that never ends), as on every desktop. A permanent spinner costs at
  most one image-region change per frame while the pointer is over that
  window.
- A flood of `SetCursor` is a flood of one-way messages that each overwrite
  one record; the shape is applied at the next pointer sample or present,
  never per message.
- `SetCursor` for a view the WM does not know yet is held on the view's
  registry record, like a title, but it **never evicts** another view's
  record: while the unresolved pool (64) is full it is dropped, so a client
  minting `ViewRef`s cannot push a launching window's title or decorations
  out. A view that has a record always updates.
- Hostile SVG input is not a concern: the SVGs are generated, checked in and
  packaged read-only; nothing parses SVG from an app.

## 14. Test plan

**Unit, `camellia_wm`** (`--test-filter cursor`):

1. Precedence table: every row of §5.2 against the others, including an app's
   `hidden` under a WM grab (shown) and a drag over a hidden-cursor app
   (shown, `no_drop`).
2. Which view counts: hosted rect beats its host; the latch keeps the pressed
   view's cursor outside it; an unset view gives `default`; a value survives
   leave and re-entry.
3. Hide while typing: press hides; hotkey, modifier alone and grab do not;
   motion, button and scroll show; off is inert.
4. Spinner frame from presentation time; the redraw source stops when the
   shape changes.
5. Atlas grid: 152 disjoint cells; every hotspot inside its cell, at every
   size and at scales 1.0 / 1.35 / 2.0.
6. Art: every shape and frame parses and rasterizes with ink, and the
   hotspot lies on or next to ink (ink measurement, not "it loaded").
7. The FIDL <-> WM enum mapping is total; the two aliases resolve.

**Unit, runtime**: the `CursorIcon` -> FIDL table is total; dedup per window;
`set_cursor_visible(false)` then `true` re-sends the icon.

**Inspect**: `root/input/cursor/{shape, visible, source, hidden_by_typing,
size, atlas_raster_ms}`, where `source` is `wm`, `app`, `drag` or `default`.

**T4 end-to-end cases** (`camellia_e2e_tests/src/cursor.rs`, the real WM
and a puppet in a hermetic test UI stack). The puppet asks for a cursor the
way an app does: `camellia.test.puppet` `Command.set_cursor` puts an iced
`mouse_area` with that interaction over its window, so iced, winit-fuchsia
and the runtime's `SetCursor` are all on the path. The WM's
`input/cursor/{shape, source, visible, hidden_by_typing}` is the evidence.

- `an_app_sets_the_cursor_over_its_content`: `text` over the body
  (`source = app`), the arrow beside the window (`source = default`), and the
  I-beam again on return, although the pointer left (§4).
- `an_app_hides_the_cursor_over_its_content_only`: `hidden`, then visible on
  the desktop.
- `the_spinner_animates_only_while_shown`: `wait` keeps presents coming; after
  `default`, presents stop.
- `typing_hides_the_cursor_until_the_mouse_moves`: a key hides it
  (`hidden_by_typing = 1`), one pixel of motion shows it.

Resize edges (§11), unit tests in `render/hover.rs`:

8. Every edge and corner at the outer limit, the inner limit and one pixel
   beyond each, at scales 1.0 / 1.35 / 2.0.
9. Top edge: the top `grab_top_inset` units resize, one pixel below moves (SSD and CSD); the
   top corners resize; controls win inside the top-right corner.
10. Overlap: an upper window's outside band beats a lower window's body; a
    lower window's band never beats an upper window's body; a shell surface
    beats any band.
11. Fullscreen, maximized and tiled windows have no bands; a window against
    the display edge has none outside it.
12. Hysteresis: from the top-right corner onto the close button changes the
    target within one pixel.

T4 case `a_window_resizes_from_its_wider_edges`: drag from 3 px outside the
right edge (the width grows, the left stays), from 3 px above the top edge
(the height grows upward, the bottom stays), and from the move band below the
top band (the window moves, its size unchanged).

Not automated: the pointer-size change and the drag cursors (`copy`,
`no_drop`) are checked by hand on FEMU (`settings-ctl`, a Files drag); the
drag rule itself is in the unit precedence table.

Run the matrix (`--only matrix`) before committing: the cursor is drawn at
scale, and the bands are scaled metrics.

**FEMU QA**: resizing from outside every edge and corner and from the top
edge, moving by the title bar unchanged; the I-beam over the Text Editor and Settings' text fields, the
hand over links and buttons that ask for it, resize shapes on the window edges
unchanged, hide while typing in the Text Editor, each size, the drag cursors
from Files. Spinner smoothness waits for the NUC (H0).

## 15. Open questions

- None blocking. A shape GNOME's sheet lacks in a later release would show
  `default` (§4); the generator fails loudly if a pinned slice disappears.

## 16. Close-out — DONE, verified on FEMU 2026-12-06

### 16.1 What landed

| Piece | Where |
|---|---|
| GNOME's cursors, cut from the sheet and verified against it (152 SVGs, hotspots, licences) | `third_party_patches/gen_camellia_cursors.py`, `camellia_wm/cursors/` |
| `WindowSelf.SetCursor`, `CursorShape` (Wayland's 36), `Cursor` (shape or hidden) | `fidl/camellia.window/window.fidl` |
| The cursor decision (`cursor_for`), resize bands, shell `CursorPolicy` (pure) | `camellia_wm/src/render/hover.rs` |
| Atlas layout, hotspots, SVG raster, `Rebuilds` (pure) | `camellia_wm/src/render/cursor_shapes.rs` |
| Atlas image, rebuilds in the job scope, spinner frames | `camellia_wm/src/cursor.rs`, `present.rs` |
| Per-view requests (never evicting), the view under the pointer, typing hide | `view_registry.rs`, `pointer_input.rs`, `keyboard.rs` |
| Shell surface `cursor` (`"arrow"` default, `"app"`) | `layout/shell.rs`, `shell.rs` |
| `set_cursor` / `set_cursor_visible` forwarded | `forks/winit_cosmic/winit-fuchsia` (blessed, `winit-fuchsia.patch` regenerated) |
| Dedup and `SetCursor` over `wm_link` | `winit_fuchsia_runtime/src/cursor.rs`, `window_loop.rs` |
| Settings: Pointer size, Hide pointer while typing | `camellia_settings/data/defaults.ron`, `camellia_settings_app` |
| `resvg` promoted to a direct dependency | `cargo-toml.patch`, `rust-crates-Cargo.lock` |
| About: introduction, thank-you, NOTICE link; NOTICE: GNOME cursors | `camellia_about`, `NOTICE` |
| Puppet `set_cursor`, e2e cursor cases, e2e `drag` | `camellia_test_puppet`, `camellia_e2e_tests/src/cursor.rs` |

### 16.2 Measured

- Bring-up: the 152-cell atlas is drawn from SVG in **47 ms** on FEMU (24 px
  cells at scale 1.0), off the WM's loop.
- The generator's check: every file matches the same area of GNOME's sheet
  rendered whole, worst normalised RMSE **0.0012**.
- Tests: WM unit tests (all), runtime unit tests, six e2e cursor cases
  (`camellia_e2e_tests/src/cursor.rs`), the golden suite and the C12 matrix.

### 16.3 Found on the way

- **A string setting deserialised as an enum rejects the whole document.**
  `pointer_size` was a serde enum in the WM and a string in `defaults.ron`
  (the Settings app writes strings), so the WM rejected the packaged
  configuration and ran on its compiled-in defaults -- scale 1.0 on FEMU was
  the visible symptom. Now a string parsed with a fallback, and the test that
  holds `defaults.ron` to the code covers every G4b key.
- **Hysteresis by region needs every nested target to start inside it.**
  Trimming the title's region below the top band cut through the window
  controls' top rows, and `Title` held over the buttons (golden
  `control_hover`, G4 §8.4's bug by another door). Entering a control or a
  band is now never delayed; hysteresis applies on leaving.
- **A scenario's input encodes the geometry it was written against.** Seven
  WM-band drags pressed at y = 5, which the new top band now resizes; a
  `drag` step takes two absolute points, so moving the start shortened every
  drag until the end moved too.
- **Review findings, all fixed:** a view's cursor (a spinner) outliving the
  view and the curtain; the spinner presenting while the screen was off; a
  detached rebuild task (DEBT14), a size stuck after a failed rebuild and
  unbounded parallel rebuilds; integer overflow from user-writable band
  metrics; an applet falling back to the panel's cursor; `SetCursor`
  evicting other views' parked facts; precision scroll not unhiding; the
  fork patch not regenerated; `cursor` missing from the shell reconfigure
  key.
- **The toolkit's requests do not all belong.** libcosmic asks for the hand
  over every button and iced for resize arrows at every undecorated window's
  edge; on shell surfaces neither fits, hence `CursorPolicy` (§5.1a).
- **Inside the window, resize bands compete with scrollbars.** 11 units
  inside was judged too deep; the bands are now mostly outside (8) and thin
  inside (5), as on macOS and GNOME.

### 16.4 Follow-ons

- **G4c** -- a window that stops responding (ROADMAP_WM.md): ping on
  `WindowSelf`, the spinner over a hung window, perhaps a force-quit dialog.
- Not automated: the pointer-size change on screen and the drag cursors are
  hand-checked; the rebuild ordering and the drag rule are unit-tested.
