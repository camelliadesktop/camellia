# C6 — CSD detection & SSD suppression

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C6**.

## 1. Goals & Non-Goals

**Goals**

- Apps that draw their own headerbars (libcosmic CSD) get **no WM title
  tile** (no double decoration); undecorated apps get the full SSD chrome.
  The C5 ring and C3 shadow stay for everyone (signature + input band +
  depth are WM concerns regardless of decorations).
- Explicit, declared detection — no pixel/behavior heuristics.

**Non-Goals**

- No mid-life decoration *negotiation* (initial annotation only in v1; a
  dynamic toggle rides E0's self-request surface later — the FIDL slot is
  reserved there, not built here). No partial CSD (either full title tile or
  none).

## 2. Architecture

```
app (winit_fuchsia_runtime)                      camellia_wm
  cosmic apps draw headerbars           annotations already parsed at
  → runtime publishes                   wm.rs ~350 (verified) →
    camellia:decorations = "csd"        DecorationMode { Ssd, Csd } stored
    as an element annotation            per tile (default Ssd)
    (same channel as                        │
    camellia:preferred_* — exists)          ▼
                                        layout: viewport_rect_for() skips the
                                        title inset for Csd (full-height
                                        body); chrome_tile: no title tile
                                        allocated; hit regions: title-bar
                                        strip regions replaced by a thin
                                        top ring band (C5) so drag-move
                                        stays possible via the ring
```

**Where the "drag a CSD window" gesture lives:** with no title tile, the
WM-owned pixels are the C5 ring band — drag-to-move binds to the top ring
band for CSD windows (slightly taller grab margin there, TOML-tunable).
Cooperating apps additionally get body-drag/raise later via E0
`ActivateSelf`; C6 does not depend on it.

## 3. Design decisions

1. **Declared, not detected:** the runtime knows it is libcosmic (it *is*
   the toolkit bootstrap) — it declares `csd`. Foreign apps that never
   declare stay SSD. False-CSD (declares but draws nothing) is the app's own
   bug, not the WM's to detect.
2. **Layout, not hiding:** a CSD window's viewport gets the title-strip
   space back (`viewport_rect_for`, mode-aware — verified seam) instead of a
   hidden-but-reserved strip; pixels are never wasted.
3. **State restore interaction:** `DecorationMode` affects layout height, so
   it participates in the A3.5 saved-geometry path the same way the title
   inset does today — saved rects are outer frame rects, mode-independent.

## 4. API & Protocol design

One new annotation key in the existing `camellia` namespace:
`camellia:decorations ∈ {"csd","ssd"}` (absent = ssd). Runtime publishes it
alongside `camellia:preferred_*` (~10-line change). No FIDL, budget intact;
E0 later mirrors it as live state.

## 5. Performance / 6. Security

Performance: CSD windows are strictly cheaper (no title tile allocation, no
title raster — the ~645 KB/window strip is skipped). Security: annotation is
parse-validated to the two-value enum; an app lying about `csd` only affects
its own decoration, no privilege involved.

## 7. Automated testing instructions

Unit (`--test-filter decorations`):

1. Annotation parse: "csd"/"ssd"/absent/garbage → Csd/Ssd/Ssd/Ssd.
2. Layout: `viewport_rect_for` for Csd returns the full outer rect (minus
   ring); Ssd returns today's title-inset rect (regression-pins existing
   behavior).
3. Chrome diff: toggling a window's mode classifies `Restyled` +
   resize-class (title tile appears/disappears cleanly).
4. Hit regions: Csd windows have no title-strip region but do have the
   taller top ring band; Ssd unchanged.

On-FEMU QA: `cosmic_hello_app` with the runtime change → opens with its
COSMIC headerbar and no WM title bar, ring present, drag by ring works,
`Mod+Q`/states/workspaces all behave; an app without the annotation
(`hello_world_app` before its runtime picks this up) still gets SSD. B8
golden: CSD vs SSD window pair.

---

# 8. Build design (2026-08-25)

## 8.1 §2's signal does not exist, and C1b already proved it

§2 has the runtime publish `camellia:decorations` "as an element annotation
(same channel as `camellia:preferred_*` — exists)". Both halves of that are
wrong, and the second one is why:

- `camellia:preferred_*` is **not** an annotation. Preferred geometry is a FIDL
  call, `camellia.window/WindowGeometryRegistry.RegisterPreferredGeometry`.
- ViewSpec annotations are supplied by whoever calls
  `GraphicalPresenter.PresentView` — `element_manager` — not by the element.
  **C1b hit exactly this wall**: "an element cannot change its own launch-time
  annotation" is the sentence that made `WindowSelf.SetTitle` necessary.

So an app cannot declare its own decorations by annotation, and the runtime is
precisely the thing that needs to. C6 therefore has **two** channels, with the
same shape and precedence C1b established for titles:

| channel | who sets it | when |
|---|---|---|
| `camellia:decorations` annotation | the **launcher**, in the ViewSpec | at `PresentView`, before anything is allocated |
| `WindowSelf.SetDecorations` | the **app**, about itself | any time; parked until its `ViewRef` resolves |

The app's own declaration wins, because it is the only party that knows whether
it actually draws a headerbar. The annotation stays worth having: it is how a
launcher or dock declares a *foreign* app it knows to be CSD, and when it is
present the title tile is never allocated at all.

## 8.2 FIDL

One method and one enum on the existing `camellia.window`, no new protocol:

```fidl
type DecorationMode = strict enum {
    SERVER_SIDE = 1;   // the window manager draws the titlebar
    CLIENT_SIDE = 2;   // the application draws its own
};

// in WindowSelf:
strict SetDecorations(struct {
    view_ref_koid uint64;
    decorations DecorationMode;
});
```

One-way and unacknowledged like `SetTitle`, and parked the same way: a
declaration that arrives before the `ViewRef` resolves is held in
`pending_decorations`, not dropped. C1b's on-device experience was that this
race **fires on the first run**, so parking is not defensive coding.

## 8.3 Mid-life changes: a non-goal that the signal forces

§1 lists "no mid-life decoration negotiation" as a non-goal, and the
implementation honours the spirit of it — there is no negotiation, no protocol
round trip, and no way for the WM to ask. But the *self*-declaration path
necessarily arrives after `PresentView`, so applying a mode change to a live
window is not optional. It is about fifteen lines: release the window's chrome
tile if it has one, and re-layout.

Handling it is strictly cheaper than not handling it, because the alternative
is an ordering constraint between two asynchronous channels that would have to
hold on every future client. In practice nothing is ever seen in the wrong
mode: the runtime declares while the window is still waiting for its `ViewRef`
to resolve, which is before it enters the model and therefore before it is laid
out or presented.

## 8.4 Layout and input — one number each

**Layout.** `viewport_rect_for` and `viewport_local_offset` take the decoration
mode and drop the title inset for CSD, so the client gets the strip's pixels
back rather than a hidden-but-reserved strip (§3 decision 2). `Placement` is
produced by the pure layout engine and stays decoration-free; the WM looks the
mode up per tile.

**Input.** With no title tile there is no Title target and no controls, which
would leave a CSD window with **no way to be moved** — a libcosmic app's own
headerbar drag goes to `winit`'s `drag_window()`, which our runtime does not
implement. So the top band becomes the move affordance:

```
move_band(Ssd) = title_bar_height     // unchanged
move_band(Csd) = csd_drag_band        // new [theme] value, default 10
```

`classify_window` uses `move_band` wherever it used `title_bar_height`, and
offers controls only for SSD. The result is the same rule in both modes — **top
is move, sides and bottom are resize** — rather than a CSD special case. The
default 10 matches C7's `grab_band` (`floating_border` 6 + `grab_margin` 4), so
a CSD window's top band is exactly as deep as its side bands, and takes 4 px of
client beyond the ring for the same reason C7's margin does.

## 8.5 What stays

The **ring (C5) and shadow (C3) are unchanged for everyone** — the signature
visual, the input band and depth are WM concerns regardless of who draws the
titlebar. So is the title *feed*: `client_title` keeps flowing and E0's
snapshot keeps reporting it, because a dock or switcher needs a CSD window's
name as much as any other's (the note ROADMAP_WM C6 records).

## 8.6 Files

FIDL: `fidl/camellia.window/window.fidl` (+1 method, +1 enum).
New: `camellia_wm/src/render/decorations.rs` (pure: the enum, the annotation
parse, the two metric helpers).
Changed: `render/hover.rs` (a `HitWindow` struct so a hit list carries the
mode), `viewport.rs`, `wm.rs`, `window_service.rs`, `self_requests.rs`,
`camellia.toml`, `BUILD.gn`; `winit_fuchsia_runtime/src/lib.rs` declares
`CLIENT_SIDE` once at bring-up.

`iced_fuchsia` apps are deliberately left alone: they draw no headerbar, so
`hello_world_app` staying SSD is both correct and the mixed-mode QA case.

## 8.7 Config

```toml
[theme]
csd_drag_band = 10   # depth of a CSD window's top move band
```

## 8.8 Testing

Unit (`--test-filter decorations`), following §7:

1. Annotation parse: `"csd"` / `"ssd"` / absent / garbage / case and whitespace
   variants -> Csd / Ssd / Ssd / Ssd.
2. Layout: `viewport_rect_for` for Csd returns the rect without the title
   inset; Ssd is byte-identical to today (a regression pin on existing
   behaviour, run over the same spread of rects the C5a identity test uses).
3. Hit classification: a Csd window has no Title strip and no controls, its top
   `csd_drag_band` classifies as move, and its side/bottom bands are unchanged;
   an Ssd window classifies exactly as before.
4. Precedence: app declaration beats annotation; absent beats nothing.

On-FEMU: `cosmic_hello_app` opens with its own headerbar and **no** WM
titlebar, ring and shadow present, drag by the top band moves it; the same
session's `hello_world_app` still gets full SSD chrome.

---

# 9. Close-out (2026-08-25) — built, unit-tested, QA'd on FEMU

Landed. `fx test camellia_wm_tests`: **349 passed, 0 failed** (5 new: 3
`decorations_*` in `render/decorations.rs`, 2 in `render/hover.rs`).

## 9.1 What shipped

- `camellia.window`: `WindowSelf.SetDecorations` + a `DecorationMode` enum.
- `render/decorations.rs` — the WM's own enum, the annotation parse, and the
  two numbers that follow from the answer (`title_strip_height`, `move_band`).
- `render/hover.rs` — `HitWindow`, so a hit list carries the decoration mode;
  `title_bar_rect` and the new `move_band_rect` split apart.
- `wm.rs` — `extract_decorations`, `pending_decorations`, `handle_set_decorations`,
  `apply_decorations`, `decorations_of`; no title tile allocated for a window
  the launcher declared CSD.
- `winit_fuchsia_runtime` declares `CLIENT_SIDE` once at bring-up.

## 9.2 FEMU verification (2026-08-25, re-run after the §9.3 fix)

1. **One header row per CSD window, in floating and in tiling.** Measured by
   control-glyph ink rather than by eye: `cosmic_hello_app`'s tiled strip has
   exactly three glyphs, at the right end of its *current* tile; the
   `hello_world_app` tile beside it has a WM titlebar with title text and three
   glyphs at the right end of its own.
2. **The parking race fired on the first run**, exactly as C1b's did:
   ```
   [cosmic_hello_app] C6: declared client-side decorations for koid 14866622
   [camellia_wm] SetDecorations: view_ref_koid 14866622 not resolved yet; holding Csd
   [camellia_wm] SetDecorations: id=tp0blpkzqjoiel0z is now Csd
   ```
   Held, then applied on resolve — before the window entered the model.
3. **The counter proves the suppression**: `tiles = 3`, `chrome_tiles = 1`.
   Two libcosmic apps, one iced app, one title tile between them; the ~645 KB
   strip is genuinely not allocated for the CSD pair (§5).
4. **Mixed mode works**, floating and tiled: `hello_world_app` (iced, no
   headerbar, no declaration) keeps full SSD chrome throughout.
5. **Every state transition behaves with a CSD window in the mix** — maximize,
   restore, snap-left, restore, minimize, restore-last — with `chrome_tiles`
   pinned throughout and rings/shadows tracking correctly.

## 9.3 The defect this shipped with, and the false-positive QA that missed it

**Reported by the operator within minutes:** open a few windows, switch to
tiling, and every libcosmic app has a titlebar again, overlapping its own
headerbar.

The cause: `apply_decorations` released the window's chrome tile but **did not
detach its transform from the C5a frame first**. Flatland's
`ReleaseTransform` only marks a transform for destruction *once it is no longer
referenced* — a released transform that is still a child keeps rendering its
last content forever. So every CSD window kept a **frozen** titlebar: rastered
at whatever width the window had during the few hundred milliseconds between
`Appeared` and the declaration arriving, and immune to every subsequent
relayout and restyle because nothing owned it any more.

It was invisible while the window stayed that width — the frozen strip sat
exactly over the app's own headerbar, which is why the first QA pass read as a
clean single row — and appeared the moment tiling resized the window, because
the frozen strip stayed 416 px wide inside a 956 px tile. Measuring the control
ink made it unambiguous: two groups of three glyphs in one strip, one ending at
x 389 (a 416 px tile) and one at x 933 (the 956 px client area).

The dismiss path never hit this because it releases the whole **frame**, which
takes the subtree with it. C6 is the only place a surface is released while its
parent survives, and it is now the only place that detaches first. (Audited the
others: `release_tile_resources`, and the shadow/ring/tile releases in
`remove_tile`, all run with the frame being released in the same breath.)

### The QA that missed it, and why it was not just unlucky

The first pass concluded "the surviving row is the app's own" from a test that
**could not have failed**: set `close_button_color` to bright green in the live
config, and see whose close glyph changes. `hello_world_app`'s turned green,
`cosmic_hello_app`'s did not, so the latter was called app-drawn.

But a *frozen* tile never re-rasters either. The test cannot distinguish "these
pixels belong to the app" from "these pixels are ours and stale" — which is
precisely the bug that was present. It produced the right-looking answer for
the wrong reason.

The lesson is not "don't perturb a theme value"; that is still a good technique
for asking whose pixels these are. It is that **a negative result from a
re-raster probe only means "not freshly rastered"**, and the two hypotheses it
fails to separate are exactly the ones that matter when suppression is the
feature. The check that would have caught it needed no cleverness: *count the
control groups in the strip*. There were two.

## 9.4 Things worth remembering

1. **§2's signal did not exist**, and C1b had already proved it. See §8.1: an
   element cannot set its own launch-time annotation, so the runtime could
   never have published `camellia:decorations`. The annotation survives as the
   *launcher's* channel; the app's own declaration is FIDL.
2. **"No mid-life negotiation" and "apply a mid-life change" are different
   things.** §1's non-goal is intact — there is no round trip and no way for
   the WM to ask — but a self-declaration necessarily arrives after
   `PresentView`, so `apply_decorations` handles a live change in about fifteen
   lines. Refusing to would have imposed an ordering constraint between two
   asynchronous channels on every future client.
3. **A CSD window must keep a WM-owned move band**, because a client cannot
   move itself: libcosmic's header-bar drag reaches `winit`'s `drag_window()`,
   which the Fuchsia runtime does not implement. `move_band` makes the rule the
   same in both modes — top is move, sides and bottom are resize — rather than
   CSD being a special case.
4. **Releasing a Flatland transform does not remove it from the scene** — see
   §9.3. Detach from the parent first, always, unless the parent is going away
   in the same breath.
5. **Csd -> Ssd on a live window is not supported** and logs a warning. It
   would need a title tile allocated back, which is async; nothing does it
   today (the runtime declares `CLIENT_SIDE` once, a launcher declares before
   the window exists).
6. **Unrecognised annotation values fall back to SSD, never CSD.** Guessing CSD
   on a typo would strip a foreign app of its only titlebar and leave a window
   that cannot be moved or closed.

## 9.5 Not verified on device

**Dragging a CSD window by its top band.** The classification is unit-tested
both ways (`decorations_csd_window_has_no_titlebar_but_stays_movable`), and it
resolves through the same `Grab::begin_move` path a title-bar drag has used
since A1 — but the drag itself needs a mouse, the standing B8 prerequisite that
C2, C3, C5, C5a, C7 and G4 all recorded.

## 9.6 Left for the tasks that own them

- **E0 mirroring** (§4): `WindowInfo` could report a window's decoration mode
  so a shell can render an accurate window list. Not needed by anything today.
- **C4** is the last open Epic C task.

---

# 10. A client-decorated window fills its whole cell (2026-08-26)

Operator report: a grey crescent inside the accent ring at a CSD window's top
corners, once the desktop was mid grey and the client blend was fixed.

**Cause: two rounded corners drawn about two different origins.** C6 §8.4 gives
a CSD window `title_strip_height = 0`, so its viewport's *top* is the cell top —
but `viewport_rect_for`'s floating branch still inset it by `floating_border` on
the left, right and bottom. libcosmic rounds its window's corners about **its
own** origin; the WM rounds the ring about the **cell** origin. While those
differed by 4 px the two arcs did not nest, and the ring's inner arc bulged past
the client's, leaving a one-pixel crescent of desktop visible between them.
Measured: neutral greys (77, 63, 42) between the ring and the client where a
ring-over-client blend would have carried a purple tint.

**Fix:** `ChromeConfig::floating_inset` — `floating_border` for SSD, **zero for
CSD**. An SSD client sits *inside* the gutter the ring fills; a client-decorated
one fills the whole cell and the ring is drawn *over* its outer edge. That was
already true along its top edge, where C6 leaves no title strip; this makes the
other three sides agree.

It is not tidiness. With one origin the ring's outer arc **is** the client's
arc, so the 4 px band always lands on opaque pixels and no crescent can appear
at any radius or ring width. The WM already takes the outer few pixels of a CSD
client for its resize bands (§8.4), so overlapping there is the established
arrangement, not a new one.

Verified on device: the transition inside the ring is now a single
purple-tinted antialiasing pixel — `(159,130,193)`, `(85,71,103)` — where it was
neutral grey before, and the ring meets the client content directly along the
straight edges.

---

# 11. Fullscreen means no chrome at all (2026-08-29, by request)

Operator report, after C2 §13's corner change: a fullscreen window still showed
the WM's header and controls, **and** a grey band down its left, right and
bottom edges.

## 11.1 The grey band was the desktop, and the ring gating is what exposed it

The band was not a ring. It was **the desktop**, `background_color` `#808080`,
seen through a gutter nobody painted.

A floating SSD window's viewport is inset by `floating_border` on its left,
right and bottom (`ChromeConfig::floating_inset`) — the gutter C5 was written to
fill by drawing its ring *inward*. C5 also gates the ring off for a fullscreen
window, correctly and deliberately: fullscreen shows no chrome. But **the
reservation stayed behind**. The ring stopped painting the gutter; nothing
stopped the gutter existing.

That is the finding worth keeping: **gating a surface off is not the same as
removing what it was covering.** Each surface had gated itself correctly and the
composition was still wrong, which is why the fix is one derived answer rather
than another per-surface gate.

## 11.2 `DecorationMode::None`

`decorations::effective(declared, state)` returns a **third** decoration mode for
a fullscreen window: `None`, meaning *the WM draws nothing, reserves nothing, and
claims no input band*.

| | Ssd | Csd | **None** |
|---|---|---|---|
| `title_strip_height` | `title_bar_height` | 0 | **0** |
| `move_band` | `title_bar_height` | `csd_drag_band` | **0** |
| `floating_inset` | `floating_border` | 0 | **0** |
| resize bands | yes | yes | **no** |
| title tile | allocated | none | **hidden, not released** |

A third variant rather than a boolean because every consumer already matches on
`DecorationMode` exhaustively, so the compiler made each one state its answer —
the same property C2 §13's rounding table has, and the reason this was a small
change rather than a hunt for call sites.

Four things worth remembering:

1. **`resize_edge_at` needed an explicit guard.** Every other predicate falls out
   of a zero-height title strip on its own, but that function measures *inward
   from the edges*, so a zero move band left the **whole rect** eligible. The
   bottom strip of a fullscreen video would have resized the window instead of
   reaching the app — a worse bug than the one being fixed, and invisible until
   someone dragged there.
2. **`move_band` is 0, not `csd_drag_band`.** A fullscreen window has nowhere to
   be moved to, and a band would silently eat the top pixels of a player's input.
3. **The title tile is hidden, not released.** `has_title_tile` stays keyed on
   the **declared** mode, because it drives allocation: releasing on entry to
   fullscreen would make *leaving* fullscreen an async re-allocation, which §9
   already records as unsupported on the live path. `set_opacity(0)` on the tile
   root — one Flatland call, and D3a's slicing means it costs no raster either
   way.
4. **The two questions are now genuinely different**, and the code says so:
   `decorations_of` answers *what did this window declare* (lifecycle);
   `effective_decorations_of` answers *what governs its geometry and input*.
   Mixing them up in either direction is a bug, so they have different names and
   different doc comments rather than one function with a flag.

## 11.3 What follows for free

C5's ring and C3's shadow needed no change — they were already gated on
`WindowState::Fullscreen` and were already doing the right thing. C2 §13's corner
rule likewise keeps fullscreen square, which is now the *only* square state and
for the matching reason: a fullscreen window owns the display, so neither a
rounded corner nor a gutter may show anything behind it.

## 11.4 To verify on device

`Mod+F` on an SSD window: **no header, no controls, no grey edges** — client
content to all four screen edges. Clicking and dragging anywhere in it reaches
the app, including the top strip and the very edges. `Mod+F` again: header,
controls, gutter and ring all return, and the window is movable and resizable
exactly as before.

## 11.5 Close-out (2026-08-29) — QA'd on FEMU

Verified by the operator on device: `Mod+F` gives client content to all four
screen edges — no header, no controls, no grey gutter — and input reaches the
app everywhere in it, including the top strip and the edges. Leaving fullscreen
restores the header, the controls, the gutter and the ring, and the window is
movable and resizable exactly as before.
