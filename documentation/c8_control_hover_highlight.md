# C8 -- Window-control hover highlight (SSD windows)

**Status:** DONE -- built, unit-tested and QA'd on FEMU 2026-09-12 (§6). Depends on C7 (the `HighlightOp` stream, the
hysteresis and the nested-region rule), C2 (`control_layout`), C5a (the frame
transform), G4 (the WM owns the pointer stream) and G3 (the theme provider).
All done.

## 0. Facts (verified in source)

1. **What libcosmic draws.** A header-bar window control is
   `widget::button::icon(..).padding(8).class(theme::Button::HeaderBar)` over
   a 16 px icon (`widget/header_bar.rs:449-458`): a **32 px button**. Its
   style (`theme/style/button.rs`) is the `Icon` family: background
   `icon_button.base` when idle, `icon_button.hover` when hovered,
   `icon_button.pressed` when pressed; corner radius `radius_xl`
   (`appearance`, line 49 -- the default nobody overrides for `HeaderBar`),
   which is `160` in every bundled theme, so the chip is a **circle**. The
   icon's colour does **not** change on hover (`hovered` keeps
   `accent_text_color` for a selected/focused header).
2. **What those colours are.** `icon_button` is
   `Component::component(transparent, accent, .., button_hovered_overlay,
   button_pressed_overlay, ..)` (`cosmic-theme/src/model/theme.rs:1480`);
   with a transparent base, `hover` **is** the overlay
   (`derivation.rs:195-199`), which the builder derives as
   `control_steps[5].with_alpha(0.2)` (`theme.rs:1177`). So on cosmic-dark the
   chip is a light neutral grey at 20% alpha over the `#1b1b1b` header; on a
   light theme a dark one. It is a **derived, per-theme, translucent** colour,
   not a constant, and the WM must read it from the theme like every other
   chrome value since G3.
3. **What the WM already has.** C7's `HoverTracker` emits
   `HighlightOp::SetControlGlow { id, control, on }` on every enter/leave of a
   control box, with hysteresis and grab pinning, and `wm.rs:3189` drops the
   stream into a trace log. `control_layout(strip, metrics)` is the one list
   drawing, hit-testing and the title's reserved width consume (C2 §8), and a
   narrow window sheds controls from it. `WindowRing` (C5) and `WindowShadow`
   (C3) are the two existing "shared texture + per-window transforms on the
   frame" surfaces, and `RingTexture::raster` re-draws in place on a theme
   reload.
4. **Flatland cannot draw a circle.** `SetSolidFill` is a rectangle. A rounded
   chip is an image, so the chip is a texture -- one for the desktop, like the
   ring -- and per-window transforms sampling it.
5. **The WM's controls act on press** (`wm.rs:3056`), not on release as
   libcosmic's do. A pressed look would therefore be visible for zero frames
   on close and minimize (the window starts fading on the same event) and for
   one layout on maximize. That is a behaviour C2 chose and QA'd; C8 does not
   reopen it.

## 1. Goals and non-goals

**Goal:** hovering an SSD window's minimize / maximize / close button shows
the same chip libcosmic shows on a CSD header bar beside it -- same size,
same shape, same colour, from the same theme -- and leaving removes it. No
raster on the hover path.

**Non-goals:** a pressed state (fact 5); an animated fade (one `SetOpacity`;
D-epic territory if wanted later); the ring edge glow and title glow (withdrawn,
C7 §10); a B8 golden (pointer input cannot be synthesised on this FEMU --
hand-verified like every hover feature before it).

## 2. Design

### 2.1 Theme: two new `Chrome` fields

`camellia.settings/Chrome` gains

```
15: control_hover Color;   // Theme.icon_button.hover -- RGBA, alpha is real
16: control_radius uint32; // radius_xl[0]; the WM clamps to size / 2
```

derived in `camellia_settings/src/theme.rs::chrome_from` beside the others.
The WM overlays them onto `[theme] control_hover_color` (an **8-digit**
`#rrggbbaa`; `parse_hex_color` learns the alpha form) and
`[theme] control_radius` (scaled by G1 like every length). **`handle_glow_opacity`
is deleted**: it was C7's placeholder for a separate opacity knob, and
libcosmic has no such knob -- the overlay's alpha *is* the opacity, and adding a
second multiplier is exactly the double-authority D2 §8.1 warns about.

### 2.2 Surface: one chip texture, three transforms per window

`render/chip.rs` (pure): `ChipStyle { size, radius, colour }` and
`draw_chip(pix, style)` -- a `size`-square rounded rect at
`min(radius, size / 2, MAX_CORNER_RADIUS)`, premultiplied through the same
`shape_alpha` + blit the ring uses, so the chip's curve is C2's mask. Plus
`chip_slots(cell_w, metrics, decorations) -> ControlRow`: the frame-local
control boxes, which is `control_layout(title_bar_rect(local_cell, ..), ..)`
-- **the same list**, so a shed button has no chip by construction.

`chip_tile.rs` (Flatland): `ChipTexture` -- one `MAX_CHIP_PX`-square buffer
allocated at bring-up, drawn at the current style and **re-drawn in place on a
theme reload** (the ring's pattern); `WindowChips` -- one root transform
carrying visibility, with one child transform + image per
`WindowControl::ALL`, each sampling the texture's top-left `size x size` and
carrying opacity `0` or `1`. A chip is *lit* by one `SetOpacity`.

**Z-order:** attached to the C5a frame **after the chrome tile and before the
ring** (`attach_window_surfaces`), so the chip composites over the header's
pixels and under the ring. That is the one deliberate deviation from libcosmic,
and it is forced: the icon glyph is baked into the header tile (D3a), and a
Flatland surface cannot go *between* two pixels of one image. The chip
therefore also tints the glyph by its alpha -- 20% of a neutral grey over
`#63d0df` moves it to roughly `#70d3e0`, a shift the eye reads as the same
"lit" state libcosmic shows. The alternative -- re-rastering the tile on
hover -- is the ~180 KB-per-enter cost the roadmap rejects.

### 2.3 Placement and gating

Chips are placed wherever the header is placed, and from the same width:

- `reconcile_chrome_tiles` (every layout pass): after `tile.set_geometry(w)`,
  `chips.place(chip_slots(w, ..))`, and `chips.set_visible(chrome_owned)` --
  the exact flag that hides the title tile for fullscreen, so a fullscreen
  window can never show a chip on a hidden header.
- `apply_window_geometry` (D3b, per animated frame): the same call at the
  interpolated width, so a chip tracks its button through a maximize.

Chips exist only for windows that have a title tile (`has_title_tile`); a CSD
window has none and libcosmic lights its own.

### 2.4 The consumer

`wm.rs:3189` becomes the real consumer: `SetControlGlow { id, control, on }`
-> `chips[id].set_lit(control, on)`. The withdrawn `SetEdgeGlow` /
`SetTitleGlow` variants and their `push_glow` arms and tests are removed
(C7 §10.2 said "by C8"). A window that closes under a lit chip needs nothing:
the chip fades with its frame and is released with it.

### 2.5 Inspect

`root/render/chips_lit` (gauge, 0 or 1 in practice -- one pointer) and
`control_highlights_total` (counter). Acceptance reads
`header_*_rasters_total`, `chrome_bytes_written_total` and
`chrome_redraws_total` across a hover sweep: **all unmoved**.

## 3. Costs

Per window: 4 transforms + 3 images (the ring has 19 + 16). One 96x96 buffer
for the desktop (36 KB). Per hover transition: one `SetOpacity`, one present.
Theme reload: one 32x32 raster into the shared buffer.

## 4. Tests

- `chip.rs`: alpha 0 at the corners and 255 at the centre for a circle;
  the chip's colour alpha scales the whole plane; radius clamps to `size/2`;
  `chip_slots` equals `hover::control_rect` for every control at every width
  (the sliced-header test's shape, C2 §8.3) and is empty for CSD and for a
  strip too narrow to carry a button.
- `hover.rs`: `highlight_ops` now emits only control ops; the existing
  nested-region and hysteresis tests unchanged.
- WM config: an 8-digit hex parses with alpha, a 6-digit one stays opaque.
- Settings: `chrome_from` carries `icon_button.hover` and `radius_xl`.

## 5. Manual QA (FEMU, real mouse)

1. Launch `cosmic_hello_app` (SSD). Hover each of minimize, maximize, close:
   a circular chip appears behind that glyph and only that one; leaving
   removes it; sliding along the row hands the chip from one to the next
   with no frame where two are lit.
2. Compare against a CSD header (`cosmic_gallery_app`) side by side: same
   size, same shape, same brightness.
3. Narrow the SSD window until minimize sheds: no chip lights where it was.
4. Maximize by clicking the chip'd button; hover the (moved) buttons again
   after the animation.
5. `Mod+F`: no chip anywhere on a fullscreen window; `Mod+F` again restores.
6. Switch to Newspaper (light): chip is a dark overlay; back to Rose-Pine.
7. Inspect: `chrome_bytes_written_total` and all `header_*_rasters_total`
   unchanged across a sweep; `chips_lit` follows the pointer.

## 6. Close-out (2026-09-12, QA'd on FEMU by the operator)

**Acceptance met.** Each SSD control lights its own chip and only its own;
leaving un-lights it; a CSD header beside it (the gallery) shows the same
chip -- "SSD controls match the hover of CSD window"; `Mod+F` shows none;
switching light/dark and to Newspaper recolours the chip through the theme
provider with no restart; B8's ten crops still `worst=0`. Verified on
`cosmic_hello_app` and `camellia_play` (both SSD).

**What shipped:** `Chrome.control_hover` / `control_radius` (FIDL + provider,
derived from `icon_button.hover` and `radius_xl`); `[theme]
control_hover_color` (`#rrggbbaa`) and `control_radius` in the WM config,
replacing C7's `handle_glow_opacity`; `render/chip.rs` (pure: the chip's
raster over the ring's `shape_alpha`, `chip_slots` over `control_layout`,
7 tests) and `chip_tile.rs` (Flatland: one shared 96x96 texture, per window
one root + three image transforms on the C5a frame between the header tile
and the ring); the C7 stream consumed at its old trace-log site; the two
withdrawn `HighlightOp` variants deleted. Inspect: `render/chips_lit`,
`render/control_highlights_total`.

**Two changes from the operator's pass, both to design decisions rather than
defects:**

1. **The cursor stays an arrow over a control.** C7's table mapped
   `Control -> Hand`; with a chip lighting under the pointer the hand read as
   a web link, and libcosmic keeps the arrow over its own header buttons.
   The chip *is* the affordance now.
2. **A tiled SSD window is inset like a floating one.** Not a C8 defect but
   found by looking at corners with fresh eyes: a tiled SSD window's viewport
   filled its cell, and C5 draws the ring *inward* over whatever is there, so
   each bottom corner showed the client's pixels in the notch outside the
   ring's arc -- C6 §10's bleed the other way round, hidden until now by
   `camellia_play`'s bright content in tiling mode. `viewport_rect_for` and
   its C5a twin `viewport_local_offset` now inset both modes by
   `floating_inset(d)` (still 0 for CSD and fullscreen); the C5a test that
   pins the two against each other is what caught the twin drifting. On the
   record: the notch's deepest point is `r(1 - 1/sqrt 2)` = 3.5 px at radius
   12, so the 4 px ring covers it with nothing to spare; a theme with a much
   larger window radius at the same ring width would need the notch masked
   rather than covered.

**Deliberately not done:** a pressed state (the WM's controls act on press,
§0 fact 5); a fade on light-up (one `SetOpacity`, D-epic if wanted); a B8
hover golden (no pointer can be synthesised on this FEMU). One test
expectation was loosened, not the code: the circle's rim midpoint is 253,
not 255, because the arc's tangent pixel is anti-aliased.

**Epic C is complete.**
