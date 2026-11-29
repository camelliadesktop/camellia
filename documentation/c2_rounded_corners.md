# C2 — Rounded window corners

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C2**. Depends: B3 (done).
Feeds C3 (shadow follows the radius), C5 (ring follows the radius).

## 1. Goals & Non-Goals

**Goals**

- Crisp, anti-aliased rounded corners at 1× and HiDPI on every window, with
  the platform constraint verified and designed around: Flatland
  `SetClipBoundary` is **rectangle-only** — there is no compositor rounded
  clip, so rounding must come from alpha in the pixels themselves.
- Radius is one theme/TOML value (`corner_radius`, default = cosmic-theme's
  radius) shared by chrome, ring (C5), shadow (C3), and cooperating apps.

**Non-Goals**

- No per-pixel *clipping of arbitrary client content* by the WM — impossible
  without shader access (Epic W). The design splits ownership instead (§2).
  No elliptical/asymmetric radii.

## 2. Architecture — who rounds what

```
┌───────────────────────────────────────────────┐
│  top corners  → WM title tile (SSD windows)   │  title tile raster draws its
│ ┌────── title tile (WM, tiny-skia AA) ──────┐ │  own rounded top-left/right:
│ ├───────────────────────────────────────────┤ │  PathBuilder arc, AA on,
│ │                                           │ │  transparent outside → SrcOver
│ │        client body (viewport)             │ │  composite = rounded (free)
│ │                                           │ │
│ └──⌐ bottom corners: two strategies ¬───────┘ │
└───────────────────────────────────────────────┘
 (a) Cooperating (libcosmic/CSD) apps round their OWN bottom corners:
     libcosmic already themes a corner radius and renders alpha outside it —
     the WM just has to composite client alpha. Verify + enable: the client
     image must be SrcOver-blended (SetImageBlendingFunction on the runtime's
     Flatland image — confirm the runtime sets it; add if absent) and the
     C6 `camellia:decorations` handshake tells the WM the app self-rounds.
 (b) Non-cooperating (SSD) apps: bottom corners stay square in v1.
     Recorded as an accepted limitation: no correct compositor-side rounding
     exists over arbitrary overlap without punch-through compositing —
     do NOT ship background-colored "inverse corner" overlays (wrong the
     moment windows overlap). Revisit only with Epic W.
```

Corner geometry is generated once per (radius, scale) as a small alpha
quadrant mask and mirrored into the title-tile raster and the C5 ring tile —
one authoring point (`render/corners.rs`), consumed by both.

## 3. Design decisions

1. **Pixels, not clips** — forced by the platform; makes AA quality our own
   (tiny-skia path AA, C0 premultiply rules apply).
2. **CSD-first bottom rounding** matches the CSD-first chrome philosophy
   (SHELL_ARCHITECTURE §3c) and costs the WM nothing; the SSD square-bottom
   limitation is explicit and inspectable (C6 state).
3. **Radius scales with HiDPI** (`radius × device_pixel_ratio`, re-rastered
   on scale change — G1 hook), never bitmap-scaled.
4. **Maximized/fullscreen/snapped-flush edges have radius 0** on the flush
   sides (Win11 behavior) — the state comes from A6; the mask generator takes
   a per-corner enable.

## 4. API & Protocol design

No FIDL. Reuses the C6 `camellia:decorations` annotation (that design owns
it). TOML: `[theme] corner_radius = <px>` (A4 live-reload → `Restyled`
redraw).

## 5. Performance Impact Assessment

- Masks generated once per (radius, scale) — cached, few KB. Corner drawing
  is part of the existing tile raster; no new per-frame work, no new
  surfaces, no allocations at steady state.

## 6. Security Threat Model & Sandboxing

None — no capabilities, no client input beyond the C6 annotation (a bool-ish
enum, parse-validated).

## 7. Automated testing instructions

Unit (`--test-filter corners`):

1. Mask generator: alpha is 1 inside, 0 outside, monotonic across the arc;
   corner disable yields a square quadrant; radius 0 = all-opaque.
2. Symmetry: the four mirrored corners are pixel-exact mirrors.
3. Scale: mask at 2× equals an independently generated radius×2 mask (no
   bitmap scaling snuck in).
4. State integration: maximized/snapped-left window requests rounding only on
   its non-flush corners (pure fn over A6 state — table-driven test).

On-FEMU QA / B8: golden crops of a floating window's four corners at 1×
(and 2× once G1 lands) over a contrasting wallpaper — AA smooth, no halo
(premultiply correctness), no dark fringe; a maximized window shows square
top corners. Verify runtime SrcOver: a libcosmic app's rounded bottom
corners show wallpaper through, not black.

---

# 8. Build design (2026-08-24) — corners **and** the libcosmic window controls

C2's scope grew by one deliberate item before implementation: alongside the
rounded corners, the SSD titlebar gets **libcosmic's three window controls**
(minimize / maximize-restore / close) with libcosmic's icon shapes, so a
Camellia-decorated window and a libcosmic CSD window read as the same desktop.
The two live in one task because they are the same raster: the title tile is
opened once and both land in it.

## 8.1 Where the numbers come from

Read out of the vendored libcosmic fork rather than invented, so CSD and SSD
agree by construction:

| Value | libcosmic source | Camellia default |
|---|---|---|
| Window corner radius | `theme/style/iced.rs:485` — `radius_s().map(\|x\| if x < 4.0 { x } else { x + 4.0 })`, and `radius_s = 8.0` | `corner_radius = 12` |
| Control icon size | `widget/header_bar.rs:465` — `icon_size(16)` | `control_icon_size = 16` (see §10) |
| Control button padding | `header_bar.rs` — `.padding(8)` | hit box = icon + `2 * close_button_inset` |
| Control glyphs | `camellia_icons/icons/window-{minimize,maximize,restore,close}-symbolic.svg` | transcribed, see 8.3 |
| Control order | `header_bar.rs::window_controls` — minimize, maximize, close (left to right) | same |

## 8.2 `render/corners.rs` — the mask (pure)

One authoring point, per §2. The unit of currency is a **quadrant alpha mask**:
`radius x radius` bytes of coverage for the top-left corner, mirrored for the
other three by the consumer. Coverage is the standard analytic approximation,
`clamp(radius + 0.5 - distance_from_arc_centre, 0, 1)` sampled at pixel
centres — monotonic by construction (which is what §7's test asserts), and
cheap enough to regenerate on a scale change instead of bitmap-scaling it
(decision 3).

`apply_rounding(pixmap, rect, &mask, rounding)` multiplies the mask into the
alpha of an already-drawn region. Because tiny-skia pixmaps are
**premultiplied**, all four channels are scaled, not just alpha — the C0
premultiply rule, stated once here so no consumer re-derives it.

**Per-corner enable (decision 4).** `CornerRounding { tl, tr, bl, br }`, derived
by the pure `rounding_for(state, mode)`. The rule is: *a corner is square when
**both** of its adjacent edges are flush against a screen/work-area boundary.*

- `Maximized` / `Fullscreen` — all four edges flush -> all four corners square.
- `Snapped(Left, _)` — left, top and bottom flush -> TL and BL square, TR and
  BR rounded. This is the shape every desktop draws for a half-snap, and it
  falls out of the rule rather than being special-cased.
- `Normal`, and every tiled window that is not at a work-area edge -> all four
  rounded.

Only TL/TR are consumed in this task (the WM owns no bottom pixels yet, §2);
BL/BR are computed now because C5's ring tile and C6's CSD handshake are the
consumers and the rule must not be re-derived there.

## 8.3 `render/control_icons.rs` — the glyphs (pure geometry)

**Decision: transcribe, do not rasterize SVG.** The obvious alternative is to
add `resvg` as a direct `//third_party/rust_crates` dep and load
`/icons/window-*-symbolic.svg` at bring-up. Rejected for the same reason G4.1
rejected a baked cursor atlas (`g4_wm_cursor.md` §7.5): the WM already links
tiny-skia, the four glyphs are two primitives each, and the WM's dependency
floor ("cosmic-text only — never a widget toolkit", K2b) is worth more than the
last half-pixel of fidelity. The path data is transcribed **from** the vendored
cosmic-icons SVGs, so these are libcosmic's icons, drawn a different way:

- **minimize** (`M4 10V12H12V10H4Z`) — one 8x2 bar at y=10, in a 16x16 box.
- **close** — two round-capped strokes, width 2, `(5,5)->(11,11)` and
  `(11,5)->(5,11)`. (The SVG expresses the same thing as an outlined path;
  stroking is the same silhouette and stays crisp at any size.)
- **maximize** — two corner arrowheads pointing *out*: filled triangles
  `(4,12),(8,12),(4,8)` and `(12,4),(8,4),(12,8)`, each with a round-capped
  tail of width ~1.34 running from the hypotenuse midpoint 1.86 units toward
  the centre.
- **restore** — the same two shapes reflected: triangles meeting at the centre
  `(8,8),(4,8),(8,12)` and `(8,8),(12,8),(8,4)`, tails pointing *out* to the
  corners.

All coordinates are in the SVG's 16-unit box and scaled by `size / 16.0`, so
HiDPI (G1) is a transform, not a second asset. Colour is the theme's
`title_text` (symbolic icons follow the foreground), routed through
`render::color::to_ts_color` — C0 decision 7, the trap B6's QA found in the
grayscale blit and the one this task is most exposed to.

**Layout is pure and separately tested.** `control_layout(strip, metrics)`
returns the three hit/draw boxes right-to-left from the strip's right edge
(close outermost, matching libcosmic), each `close_button_size` square with
`close_button_inset` padding and `control_spacing` between; it returns fewer
(or no) controls when the strip is too narrow, which is what keeps a 120 px
window from drawing controls over its own title.

## 8.4 Hit truth — one table, three buttons

`HoverTarget::Close` becomes `HoverTarget::Control(TileId, WindowControl)`.
Everything downstream is a total match, so adding the two buttons is a
compile-error-driven edit rather than a search:

- `hover::classify_window` tests the three boxes before the title strip (they
  are nested inside it — the C7 §9 hysteresis carve-out already handles nested
  regions, and now exercises three of them instead of one);
- `cursor_shape` -> `Hand` for all three;
- `HighlightOp::SetCloseGlow` becomes `SetControlGlow { id, control, on }`
  (C5 has not consumed the old variant yet, so this costs nothing);
- `viewport::ChromeHit::CloseButton` becomes `ChromeHit::Control(...)`;
- `render::injection::route_for` routes all three to the WM.

Actions reuse the existing verbs: close -> `dismiss_tile_by_id`, minimize ->
`minimize_tile` (E0's, which already shares the keyboard path's
`minimize_stack` bookkeeping), maximize -> a new `maximize_tile` that is
`action_maximize` without the "must be focused" precondition.

## 8.5 The D7 move residual — why a pure move now rasters nothing

ROADMAP_WM C2 carries D7's measured residual: a pure move re-rasterized ~3.17
MB of chrome. The cause is not the per-window tiles (B5's `chrome_diff`
already classifies a move as `Moved` and never rasters it) — it is the
**shared full-screen surface**. `chrome.rs::redraw` still built its damage
snapshot from `chrome_rects_of(...)`: the title strip and border bands of every
window. Those rects have not been *painted* into that surface since B3 moved
chrome into per-window tiles; the surface hosts only the A6 snap preview. So a
move damaged, and memcpy'd, several MB of pixels that were transparent before
and transparent after.

The fix is to make the snapshot tell the truth: the shared surface's damage is
the snap preview and nothing else. The full-pixmap clear goes the same way —
it only ever needs to clear the *previous* preview rect. A pure move then
performs zero chrome raster and copies zero bytes on both surfaces, which is
C2's second acceptance clause.

## 8.6 Files

New: `src/render/corners.rs`, `src/render/control_icons.rs`.
Changed: `render/hover.rs`, `render/injection.rs`, `render/mod.rs`,
`chrome_tile.rs`, `chrome.rs`, `viewport.rs`, `wm.rs`, `camellia.toml`,
`BUILD.gn`.
No FIDL, no manifest, no capability, no out-of-tree change (§4, §6 unchanged).

## 8.7 Config

```toml
[theme]
corner_radius = 12     # C2. 0 disables rounding entirely.
control_spacing = 8    # px between the three window controls
```

(The titlebar metrics were retuned to libcosmic's later the same week — §10 is
the current source of truth for them.)

Both live-reloadable through A4; a change sets `wm::chrome_restyle_pending`,
the flag B6's QA added, which is the only path that re-rasters every titlebar
for a reason neither geometry nor text can see.

---

# 9. Close-out (2026-08-24) — built, unit-tested, QA'd on FEMU

Landed as designed. `fx test camellia_wm_tests`: **327 passed, 0 failed** (15 new: 6 `corners_*`,
7 `control_icons_*`, and 2 new `hover` cases; one pre-existing `hover` case
was corrected, see 9.3).

## 9.1 What shipped

- `render/corners.rs` — the quadrant alpha mask, `scaled_radius`, the
  `rounding_for(state, mode)` flush-edge policy, and `apply_rounding`.
- `render/control_icons.rs` — the four transcribed cosmic-icons glyphs, the
  pure right-aligned layout, `controls_reserved_width`, and `control_at`.
- `HoverTarget::Close` -> `HoverTarget::Control(TileId, WindowControl)` through
  `hover.rs`, `injection.rs`, `viewport.rs` and `wm.rs`; `HighlightOp::
  SetCloseGlow` -> `SetControlGlow` (C5 picks this up unchanged).
- `chrome_tile.rs` gained `TileDraw` — the nine-argument `redraw` became one
  struct — and now paints rounded top corners plus the three controls.
- `wm.rs` gained `maximize_tile` (the click-target twin of `action_maximize`),
  `[theme] corner_radius` / `control_spacing`, and a shared `corner_mask`
  regenerated once per theme reload.

## 9.2 FEMU verification (2026-08-24)

1. **Corners.** A floating window's top-left/top-right are cleanly
   anti-aliased with the wallpaper showing through — no halo, no dark fringe,
   so the premultiplied `apply_rounding` is right (screenshot crops at 700%).
2. **Maximize squares the flush corners.** After `maximize`, both top corners
   are square and the maximize control has swapped to the restore glyph.
   `rounding_for` and `icon_for` agree with each other on screen.
3. **CSD/SSD consistency — the point of the exercise.** `cosmic_hello_app`
   shows Camellia's SSD titlebar directly above its own libcosmic CSD header
   bar, and the two rows of glyphs are visually indistinguishable. (That the
   window is double-decorated at all is C6's job, not this one — but it made
   the comparison free.)
4. **The D7 move residual is closed, measured.** Inspect after a run with 15
   chrome redraws and 11 layout passes:
   `chrome_bytes_written_total = 58060800`, `chrome_full_repaints_total = 7`.
   58060800 is exactly `7 x 1920 x 1080 x 4` — i.e. **every one of the eight
   non-full redraws copied zero bytes**. Four further layout passes driven
   afterwards moved neither counter. Before C2 each of those would have copied
   ~3.17 MB. The seven full repaints are the initial buffer fills plus one per
   live config reload (`mark_full_damage`), which is the intended path.

## 9.3 Things worth remembering

1. **The shared surface had been lying about its damage since B3.** It stopped
   painting per-window chrome when the title tiles landed, but kept building
   its damage snapshot from `chrome_rects_of(...)` — title strips and border
   bands — so every move memcpy'd megabytes of pixels that were transparent
   before and after. This is what D7 measured as "chrome re-rasterizes on a
   pure move"; the fix was to delete the lie, not to optimize the copy.
2. **Hysteresis and a three-button row.** C7 §9's carve-out (a *nested* region
   must beat the hysteresis band) was written and tested against one nested
   region. With three adjacent ones, the first version of
   `nested_close_button_beats_hysteresis` failed for a new reason: it stepped
   "6 px left of close" expecting the title bar, and 6 px left of close is now
   the maximize button. The carve-out itself was fine — the *test's* model of
   the strip was stale. Both the fixed case and a new
   `sliding_across_the_control_row_transitions_at_every_button` are in.
3. **`apply_rounding`'s fit guard is per enabled corner, not a flat `2r`.** The
   only caller in this task rounds a 28 px title strip's *top* corners with a
   12 px radius; a `w >= 2r && h >= 2r` guard silently refuses that and ships
   square corners with every test still green. The budget counts the enabled
   rows and columns instead.
4. **The packaged palette was restyled, and it was hiding something.**
   `camellia.toml` still carried colours that had been hand-tuned against the
   pre-C1 swapped renderer and then byte-swapped by C1 to *preserve their
   appearance* — a navy title bar whose close glyph, once C2 gave it a glyph
   instead of a solid square, rendered dark green. They are now authored as
   what they should look like (neutral COSMIC-style header, destructive accent
   on close only). **An existing `/data/camellia.toml` keeps the old values**;
   delete it to pick the new ones up.
5. **Clicking the buttons is not scriptable, so it was verified by hand.**
   `ffx`'s `input` tool injects only touch and modifier-less keys, and G4
   deliberately does not interpose touch, so the WM cannot be handed a
   synthetic mouse press — the same limitation C7 and G4 recorded, and a second
   consumer of B8's prerequisite in-tree `input`-tool fix. All three controls
   were **confirmed working with a real mouse on FEMU (2026-08-24)**. The hit
   path is also covered by unit tests end to end (`classify` -> `chrome_hit`),
   and each arm calls a verb that already had a tested caller
   (`dismiss_tile_by_id`, `minimize_tile`, the new `maximize_tile` beside
   `action_maximize`).

## 9.4 Left for the tasks that own them

- **Bottom corners** stay square on SSD windows (§2b, unchanged and accepted).
  `rounding_for` already returns `bl`/`br`; C5's ring tile is the first thing
  with pixels down there to apply them to.
- **Hover feedback on the controls** is still cursor-shape only. C7 computes
  the `SetControlGlow` stream, C2 renamed it to cover three buttons, and C5
  renders it.
- **HiDPI** goes through `scaled_radius(radius, scale)`, called with `1.0`
  today; G1 supplies the real ratio and the icon geometry needs nothing.

---

# 10. Titlebar metric retune (2026-08-25)

A visual pass over the control row, driven by "make the bar a bit taller, the
icons a bit bigger to match CSD, and leave padding between the accent ring and
the title/close button" — and then, once the first attempt still did not look
like a CSD row, by "can the WM just match libcosmic?".

## 10.1 The measurement that framed it

Measured ink extents off a FEMU screenshot of `cosmic_hello_app`, which shows
Camellia's SSD titlebar directly above its own libcosmic CSD header bar:

| glyph | SSD (ours, before) | CSD (libcosmic) |
|---|---|---|
| close `X` | **8 x 8 px** | **8 x 8 px** |
| minimize bar | 8 x 2 px | 8 x 2 px |

**They were already identical** — same vendored SVG, same 16 px box, same
8 px of ink. What made CSD *look* bigger is the air around it: libcosmic puts
that glyph in a **32 px button** inside a **47 px bar** (`32 + padding`, from
`header_bar.rs`), with `space_xxs` = **8 px** between controls and 7-8 px of
outer padding. Ours sat in a 16 px box in a 28 px bar with 2 px between
controls.

So "bigger to match CSD" could not be met by matching CSD's glyph size — it
already was matched. It is met by growing the glyph past CSD's and adopting
CSD's spacing.

## 10.2 The model was wrong, not just the numbers

The first pass grew the glyph (16 -> 20 px box) and the bar (28 -> 36) and it
still did not read like a CSD row. The reason is structural: **libcosmic has two
sizes where we had one.** Its control is a 32 px *button* (`.padding(8)`)
containing a 16 px *icon*. Ours used `close_button_size` as both the hit box and
the glyph box, so growing the click target grew the ink with it — which is
exactly why the row could never match.

`control_icon_size` now separates them, and every remaining number is
libcosmic's own, read from `widget/header_bar.rs` and then checked on screen:

| value | before | after | libcosmic's source |
|---|---|---|---|
| `title_bar_height` | 28 | **47** | `32 + padding[0](7) + padding[2](8)` |
| `close_button_size` (button) | 16 | **32** | `16 px icon + .padding(8)` |
| `control_icon_size` (glyph) | *(none)* | **16** | `icon_size(16)` |
| `close_button_inset` | 6 | **7** | `padding[1]` |
| `title_padding` | *(none)* | **7** | `padding[3]` |
| `control_spacing` | 2 | **8** | `space_xxs` |

Two semantic changes go with them, and both are what make the result hold up
rather than being a set of numbers that happen to line up today:

1. **The insets are measured from inside the accent ring**, not from the raw
   strip edge: the controls start at `ring_width + close_button_inset` and the
   title text at `ring_width + title_padding`. The ring is the SSD analogue of
   a CSD window's content edge, so this is what makes "7 px of padding" mean
   the same thing in both.
2. **The control row is vertically centred** in the strip rather than inset
   from the top. `title_bar_height` is live-reloadable, so a top inset silently
   mis-places the row the moment the bar height moves; centring cannot.

### Verified on device, both rows on the same window

`cosmic_hello_app` shows our SSD titlebar directly above its own CSD header
bar, so the two can be measured against each other in one screenshot:

| | ours (SSD) | libcosmic (CSD) |
|---|---|---|
| glyph ink | 8 x 8 | 8 x 8 |
| button pitch | 40 | 40 |
| glyph ink x | 337 / 377 / 417 | 336 / 376 / 417 |
| bar height | 47 | 47 |
| row centring | centred | centred |

Within a pixel on every axis. The title text starts at
`window_x + ring(6) + title_padding(7)`, and the close button stops
`ring(6) + 7` short of the strip's edge.

## 10.3 Known limitation this surfaced

A window's title tile is allocated once at insert, `display_width x
title_bar_height`. **Raising `title_bar_height` through a live config reload
therefore clips the strip to the height it was allocated with** until the
window is recreated — the packaged default applies cleanly at bring-up, so this
only bites live tuning. It predates this change (the tile has been allocated
once since B3) and is left alone deliberately; the fix is a reallocation on
restyle, which belongs with G1's scale-change path, where the same problem
arrives for the same reason.

---

# 11. Header styling matched to libcosmic (2026-08-25)

§10 matched the *metrics*. This matches the **typography and colour**, so an
SSD titlebar and a CSD header bar are the same object rendered twice.

## 11.1 The values, and where they came from

Measured off a CSD header bar **rendered by libcosmic itself** on FEMU, rather
than re-derived from `cosmic-theme`'s palette RON. Reading the renderer's own
output avoids re-implementing a derivation chain
(`palette -> Container -> component -> blend`) and getting it subtly wrong:

| role | measured | what it is in cosmic-theme |
|---|---|---|
| header background | `#1B1B1B` | `background.base` (`gray_1`) |
| title text, focused | `#E7E7E7` | `background.on` |
| control glyphs, focused | `#63D0DF` | `accent_blue` — the palette's own default accent |
| title **and** glyphs, unfocused | `#6E6E6E` | `component.on` blended halfway into the base |

The rule is `theme/style/iced.rs`'s `Container::HeaderBar`: **one background,
contents recoloured by focus.** Typography is `widget::text::heading` —
**14 px, bold**.

## 11.2 Centring, the way libcosmic does it

`header_bar.rs`'s layout centres the title on the **whole bar**
(`ideal_x = (width - natural_width) / 2`) and then clamps it into the slot
between the start region and the controls. So a short title is optically
centred, and a long one slides left out of the buttons' way rather than being
centred into them. `chrome_tile::centred_title_x` reproduces that, with three
unit tests for the short, long and no-room cases.

One detail deliberately *not* copied: libcosmic centres on the **un-ellipsized**
width, commented in its source as preventing "center jitter as text
ellipsizes". That jitter is a consequence of re-laying-out every frame; Camellia
rasters a titlebar only when something about it changes, so centring on the
fitted width is stable. Middle-ellipsis (C1's choice, over libcosmic's
end-ellipsis) is also kept — a window title is usually "document — application",
and the middle is the part you can afford to lose.

## 11.3 What this cost: focus is no longer raster-free

**This changes a B5 acceptance, deliberately, and it is the only interesting
trade in the task.** Focus used to be a pure `SetOpacity` on the chrome tile.
Colouring the title and glyphs by focus makes focus a *pixel* change, so
`reconcile_chrome_tiles` now carries a `rendered_focus` companion check — the
same shape C1 uses for retitling — and a focus change re-rasters exactly the
two tiles involved.

- **Cost:** ~360 KB of memcpy per focus change (one
  `display_width x title_bar_height` strip), plus three glyph fills and a
  cached-shape title blit. B6's cache means no reshaping.
- **The alternative** is C5's two-co-located-tiles trick: raster-free, but
  ~645 KB of standing buffer per window. Paying transiently on a user-initiated
  event beats paying permanently per window.
- **Move and hide are untouched** and remain raster-free. `chrome_diff` is
  unchanged and still correct: a focus change genuinely is `OpacityOnly` as far
  as *geometry* goes.

**The B5 opacity dim is gone with it.** Keeping both would have double-dimmed,
and worse: a `#1B1B1B` header at 0.82 over an empty desktop composites
*lighter* than the focused one, which reads exactly backwards. That was visible
on the first FEMU pass. Colour carries focus now; the tile stays opaque.

## 11.4 Ring

`ring_width` and `floating_border` both 6 -> **4**. They must move together —
the ring fills the gutter the border reserves, so thinning one alone leaves a
transparent gap between the ring and the client. `csd_drag_band` follows to 8
to stay equal to `grab_band` (`floating_border + grab_margin`).

## 11.5 Verified on FEMU

Focused SSD window, measured: header `(27,27,27)`, title `(231,231,231)`,
control glyphs `(99,208,223)` — all three exactly on target. Unfocused: title
and glyphs both muted grey. Ring measured 4 px. Title bold and centred, sliding
left when long.

---

# 12. The client SrcOver verification, finally done (2026-08-26)

§2a listed one thing to check and never checked it:

> the client image must be SrcOver-blended (`SetImageBlendingFunction` on the
> runtime's Flatland image — **confirm the runtime sets it; add if absent**)

It did not. Both client runtimes set `BlendMode::Src`
(`winit_fuchsia_runtime/src/surface.rs`, `iced_fuchsia/src/surface.rs`), and
`Src` **replaces** the destination — so a fully transparent client pixel writes
`(0, 0, 0, 0)` into the framebuffer and displays as **black**, rather than
letting what is behind it show through.

**Why it took until now to see.** Nothing depended on client transparency until
C6: an SSD window's top corners are covered by the WM's own title tile and its
bottom corners are square by §2b, so an SSD client has no transparent pixels at
all. C6 gave libcosmic apps their own rounded corners, which *are* transparent
— and the artifact was still invisible, because the desktop was also black. It
became obvious the moment the desktop turned mid grey: a black square outside
the accent ring at each corner of every CSD window.

Two latent conditions and a third change to reveal them. That is the same
pattern this epic keeps producing, and the reason ROADMAP_WM now says to expect
it.

**Fixed** by setting `BlendMode::SrcOver` in both runtimes. For genuinely opaque
content the two modes are identical — alpha 255 makes SrcOver degenerate to Src
— so this costs only the blend, and correctness is not a thing a client runtime
should trade for it: the toolkit decides what it paints, and it is now free to
paint transparency. Verified on device: the corner outside the ring reads the
desktop grey with C3's shadow falling across it, where it read `(26,26,26)`
before, and the iced path shows no regression.

---

# 13. Rounded corners survive maximize and snap (2026-08-29, by request)

Operator request, after D3a's QA: **keep the round corners when a window is
maximized, and when it is snapped left or right.**

## 13.1 What changed

`rounding_for`'s rule was §8.2's: *a corner is square when **both** of its
adjacent edges are flush against a screen or work-area boundary.* That squared a
maximized window entirely and left a left half-snap with two rounded right-hand
corners — a rule this doc was rather pleased with, because the snap shape fell
out of it rather than being special-cased.

It is still a coherent rule. It is not the wanted one. **Maximizing and snapping
are still windowing**, and a window that stops looking like a window when you
snap it reads as a *different object* rather than the same one moved. The visual
grammar the rest of Epic C establishes — the ring, the shadow, the header — says
"this is a window" continuously, and the corners were the one element that
stopped saying it.

So the flush test now applies to **fullscreen alone**:

| state | before | after |
|---|---|---|
| Normal, Tiled | all four round | unchanged |
| **Maximized** | all four square | **all four round** |
| **Snapped** (any edge) | two round, two square | **all four round** |
| Fullscreen | all four square | unchanged |

## 13.2 Why fullscreen keeps its square corners, and it is not the same rule

Fullscreen looks like the case the change should sweep away with the others, and
it is the one case that must not be. The reason is different in kind: a
fullscreen window is **claiming the whole display**, so a rounded corner is not
a stylistic reading of adjacency — it is four notches of desktop showing through
what is meant to be an unbroken image. Video is the obvious casualty.

That is worth stating because the two rules now look alike and are not. "Flush
against a boundary" is about *layout*; "owns the display" is about *content*.
Only the second survives, and it happens to be expressible with the same
predicate.

## 13.3 What it cost: nothing, and that is C2's design working

No call site changed. `rounding_for` is the single authoring point §8.2 made it,
so the new answer reaches all three consumers by itself:

- the **header caps** (D3a's left and right pieces) re-raster with round
  corners, because D3a's `rendered_caps` already watches the rounding for
  exactly this kind of change;
- the **C5 ring** picks its rounded band per corner, since each of the eight
  slices is its own image (C5 §9.3.3) and the square and round bands are baked
  at the same layout — so the destinations do not move and nothing re-rasters;
- the **C3 shadow** follows the same per-corner reach.

One test moved and one was decoupled. `corners_only_fullscreen_squares_its_corners`
is the table, still exhaustive over `WindowState` so a new state cannot be added
without deciding this. And `ring.rs`'s band-selection test now writes its mixed
`CornerRounding` out as a literal instead of deriving it from `rounding_for` —
**that test is about the band *mapping*, which must work for any mix, and
deriving the mix from the policy made a policy change look like a ring
regression.** Worth remembering wherever a test reaches for a policy function to
build its input.

## 13.4 To verify on device

Maximize a window: all four corners round, with the desktop visible through the
arcs at the screen edge. `Mod+Left` / `Mod+Right`: the same, on both sides —
this is the visible change, since the snapped edge's two corners used to be
square. `Mod+F`: still square. Everything else unchanged.

## 13.5 Close-out (2026-08-29) — QA'd on FEMU

Verified by the operator on device: maximize rounds all four corners, `Mod+Left`
and `Mod+Right` round all four on both sides, and `Mod+F` stays square. No call
site changed and nothing else moved — D3a's `rendered_caps` picked the change up
by itself, which is the property C2's single-authoring-point design was for.
