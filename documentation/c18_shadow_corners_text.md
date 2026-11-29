# C18 — Shadows, corners and text

**Status: DONE — built, tested and checked on FEMU 2026-10-25 (§5).** Epic C
follow-up from the operator's use of the C11-C16 look.

## 1. What the operator saw, and what it is (verified on FEMU)

1. **A white dot in a libcosmic window's bottom corners** with a stronger
   shadow (light mode, focused 0.7). It is a **shadow geometry bug**, present
   since C3. The shadow is drawn `offset_y` lower than its window (8 design
   px, 11 at 1.35), but the bottom corner slices were as tall as the top ones
   (`outset + max(radius, offset)`). So the window's rounded bottom corner
   began `offset_y` rows above its corner slice. That strip, inside the
   window's bounding box and outside its arc, had no slice at all, and bare
   wallpaper showed through. Measured: `#B7B3B0` in the wedge against
   `#A8A4A1` of shadow beside it.
2. **A black dot in SSD windows' bottom corners** (non-libcosmic apps such as
   Camellia Play and hello_world). The app draws its content square, the WM's
   ring rounds the corner, and Flatland cannot clip a client's pixels to a
   curve, so the content shows past the arc.
3. **Shadows not macOS-like**, especially in light mode.
4. **An edge in the bottom shadow where it meets each corner** (operator,
   after the first C18 build), with the bottom reading darker than the
   sides. The **edge** is a second slicing bug, also from C3: a corner slice
   reached only `max(radius, offset)` past the window's edge, but the blur
   is `margin` wide. So the corner's innermost column, below the window, was
   still in the blur's falloff from the side edge, lighter than the converged
   column the bottom band stretches. At 1.35 that is 16 px in against a 54 px
   blur, and the step showed wherever band met corner. It was worst at the
   bottom, where the offset makes the ink strongest; the corner-to-side seams
   stepped too, more faintly. A bottom somewhat **heavier** than the sides is
   the 12 px offset itself, as on macOS; the edge is the bug.
5. **Text "too grey".** It was never set to 85%. cosmic-theme always puts text
   70 lightness steps from its surface: dark `#eeeeee` (about 93% white),
   light `#202020` (about 87% black). On `#ECECEC` that is the darkest the
   rule allows.

## 2. Decisions (operator, 2026-10-25)

- **The white dot and the edge:** fix the slices.
- **SSD bottom corners: square.** For server-decorated windows the ring is
  square at the bottom; the top stays rounded and libcosmic windows keep all
  four rounded.
- **Shadows**, both modes 40 px blur, 12 px down:
  - light: 0.65 focused, 0.40 unfocused;
  - dark: 0.75 focused, 0.50 unfocused.
- **Text:** light mode 90% black, a macOS `labelColor` 0.90; dark unchanged.
- **Hint:** 3% in both modes (light was 4%).

## 3. Design

- **Bottom corner slices** (`render/nine_slice.rs`): for a shadow patch
  (`edge_reaches_inward == false`) the bottom corner slices are
  `corner + offset_y` tall, clamped. That matches the extra `offset_y` the
  bottom edge band already takes, and the texture holds those rows: they
  are its own bottom-left/right corner regions, which reach the caster's
  shifted arc. The coverage test changes with it, and a new test composes
  the slices over the texture and requires shadow ink everywhere outside a
  window's arc in its bottom corners.
- **Converged corners** (`NineSlice::shadow`): a shadow's corner reaches
  `radius + margin` inward (`offset_y` stays a floor). Its inner column and
  row then see a straight edge across the blur's whole support, so they equal
  the texel the band repeats, and every seam is continuous. The reach is free
  inside the window, where the texture is transparent under the caster
  (C3 §12.2). The texture grows to `2 x corner + 1 + 2 x margin`: 169 px for
  the harness's 24/12 and 641 px (1.6 MB) for the cap.
- **Square SSD bottoms:** `corners::rounding_for` gains the decoration mode.
  A `Server`-decorated window has `bl = br = false`, so the ring's bottom
  corner bands are square. The shadow needs nothing: the opaque square
  content covers what is under it.
- **Text:** `ModeExtension.text: Option<f32>`, a label alpha. When set, each
  container's `on` (background, primary, secondary) becomes black (light
  mode) or white (dark mode) at that alpha over the container's base. It is
  applied once to the built theme in the provider, through its RON form
  (cosmic-theme keeps those fields crate-private), so apps and the WM's title
  text agree. Defaults: light `Some(0.90)`, dark `None`.
- **Shadow capacity:** the shadow buffer's cap, `MAX_SHADOW_MARGIN` (48
  device px), already clamped a 32 px shadow at 2.0. It rises to 96, so 40
  design px is honoured up to 2.4; the buffer grows to about 0.8 MB per
  texture.
- **Fallbacks:** `defaults.ron`'s fallback shadow and the WM's serde
  mirrors follow camellia-dark, and C10's lint holds them there.

## 4. Tests

- **Unit:** the slice coverage including the taller bottom corners; ink
  outside the arc in every bottom corner; **the composed shadow continuous
  across every seam** (within a level, at four geometries; it fails on C3's
  reach with a 6 -> 9 step even at the harness's small shadow); no ink inside
  the window except near the corners, now checked on composed ink; SSD rounding; the text alpha
  (`#1a1a1a` on `#ECECEC`); the new defaults.
- **Goldens:**
  - the base suite pins its own shadow (24/4/0.72/0.55, offset 4); the
    taller bottom corners change its bottom-corner crops on purpose (an SSD
    window's square bottom, the shadow in the corner);
  - C12's matrix takes the new shadows and text, and the SSD bottoms;
  - every change is inspected before it is re-blessed.
- `run_all.py` with the matrix.

## 5. Close-out (2026-10-25)

**Built:**
- **`render/nine_slice.rs`:**
  - a shadow's bottom corners are `corner + offset_y` tall, so the strip
    outside a window's bottom arc has shadow;
  - a shadow's corner reaches `radius + margin` inward, so every seam lies
    where the blur has converged.
- **`render/shadow.rs`:** `MAX_SHADOW_MARGIN` 48 -> 96.
- **`render/corners.rs`:** `ring_rounding_for`. An SSD window's ring is
  square at the bottom.
- **Provider (`theme.rs`):**
  - `ModeExtension.text` (light `0.90`, dark `None`), applied in `active()`
    through the theme's RON text;
  - new shadow defaults, light 40/12/0.65/0.40 and dark 40/12/0.75/0.50;
  - `hint_strength` 0.03 in both modes.
- **Fallbacks:** the shadow keys in `defaults.ron`, the WM's `default_shadow_*`
  serde mirrors and the `settings-ctl` hint fallback follow. C10's spec
  sheet regenerated (`shadow_margin` 40).

**The shadows are the Camellia themes' own.** cosmic-theme has no shadow
values, so the packaged per-mode extension (`ModeExtension::default_for`)
carries them for camellia-dark and camellia-light (and the COSMIC pair). A
store with an explicit `shadow` for a mode keeps it.

**Evidence:**
- **Unit:** `camellia_wm_tests`, `camellia_settings_tests` and
  `camellia_settings_app_tests` green. New tests:
  - ink outside every bottom arc at four geometries;
  - the composed shadow continuous across every seam. It fails on C3's
    reach, a 6 -> 9 step at the harness's 24/12 shadow;
  - no ink inside the window except near the corners, now checked on
    composed ink;
  - the SSD ring rounding;
  - light text `#181818` over `#ECECEC` and `#1a1a1a` over `#FFFFFF`, dark
    `#eeeeee` unchanged;
  - the new defaults.
- **Base goldens:** 31 scenarios pass. One crop re-blessed on purpose:
  `floating_ssd/corner_bottom_right`, now a square bottom corner.
- **Matrix:** 36 crops in 25 scene-variants changed. All of them are the new
  shadows, the light text or the SSD bottoms, inspected in old/new/diff
  sheets, then re-blessed from that run's actuals. The operator waived the
  three-run repeat.
- **FEMU, light mode at 1.35:** the SSD window's bottom is square. Under the
  bottom corners the shadow is smooth, with no strip and no step. The WM
  applies 54 device px (40 design) at 0.75 focused in dark.

**Operator state:** the interrupted repeat run lost the harness's saved
stores. The theme store was rewritten as
`(dark: "camellia-dark", light: "camellia-light", prefer_dark: true)`, with
no extension (packaged shadows apply) and no override fragment.
