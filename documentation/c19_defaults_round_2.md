# C19-C23 — Defaults round 2

**Status: DONE — built, tested and checked on FEMU 2026-10-29 (close-out at the end).** Epic C backlog
([ROADMAP_WM.md](../ROADMAP_WM.md)). This round's tasks are small, so one doc
carries all five, a section each.

## C19 — Stronger chrome defaults

**Decisions (operator, 2026-10-29):**
- Shadows at **0.80 focused / 0.55 unfocused** in both modes. Blur and
  offset are unchanged, 40 / 12.
- A **2 px focus ring** in both Camellia themes (`active_hint` 2). The
  gutter it fills widens with it (`floating_border` 2): the overlay already
  sets both from `Chrome.ring_width`, so the ring never covers app pixels.
- The operator's `defaults.ron` edits become the defaults: the SSD title
  bar 47 -> **43**, and `grab_margin` 4 -> **7**.
- libcosmic's CSD header stays 47. C10's `G-bar` rule (SSD bar = CSD bar)
  takes a deliberate ratchet entry.

**Where:**
- `ModeExtension::default_for`;
- the two theme files;
- `defaults.ron`'s fallback (shadow opacities, `ring_width`,
  `floating_border`);
- the WM's serde mirrors (`default_*`, `DEFAULT_GRAB_MARGIN`);
- the tests that pinned the old values.

## C20 — The panel's legibility opacity becomes the setting

**Decision:** like the wallpaper hint. On Auto the slider shows the
calculated value. Moving it pins the user's value across wallpaper and
mode changes, even below the 4.5:1 floor, and an Auto button returns to
the calculation.

**Design:**
- **`panel.opacity`** is `"auto"`, the packaged default, or a number.
  `ConfigManager.Set` merges fragments and cannot delete a key, so Auto has
  to be a value a fragment can write.
- **The calculation moves to where both readers can see it.** C14's
  `needed_alpha` and the WCAG luminance move into `camellia_wallpapers`,
  shared by the WM and the provider.
  - The provider already resolves each mode's wallpaper (C16). It now also
    reads its `panel_strip` and publishes **`Chrome.panel_auto_opacity`**:
    the alpha the header colour needs behind the header text, over the
    strip, or over the desktop colour with no wallpaper layer.
  - The WM paints Auto at that value, rounded up. It falls back to its own
    `panel_floor`, the same function, when no provider has published.
  - A pinned number is painted as is.
- **Settings:** a new row kind, `AutoF32`.
  - On Auto it reads "Auto NN%" at the published value.
  - Dragging the slider pins a number.
  - The Auto button writes `"auto"` back.
- **Test:** the C14 scenarios move to `"auto"`, and the new T3 scenario
  `panel_opacity_pinned` shows a pin of 0 honoured where Auto raises the
  backdrop.

## C21 — Rounded display corners

**Decision:** 12 design px, black in both modes, on the desktop only. A
fullscreen window covers the corners square.

**Design:**
- Flatland has no rounded clip, so the corners are **covered**. One
  `128 x 128` atlas holds C2's quadrant mask, inverted and mirrored four
  ways: black outside the arc, clear inside, the same antialiased curve as
  a window's corner.
- Four images sample its quadrants and sit in the display's corners. Their
  root has no hit region, so input passes through.
- The root is the last `top`-band entry in `attach_order` (the band sort is
  stable): above the panel and every window, below a fullscreen window and
  the `overlay` band. The cursor is above everything.
- Cost: one 64 KB buffer, and a raster only when the radius changes.
- `display.corner_radius` (design px, scaled by G1, 0 = square) is a Settings
  row: Appearance > Desktop > Display corners.
- **Tests:** unit tests on the atlas (the exact complement of C2's mask, the
  four mirrors, the placements, the clamp), and a golden crop of the
  display's corners.

## C22 — The dock's hover label is a popup like the others

The label wore the dock pill's style: `dock.opacity` (transparent by
default) and a divider border. Over a light desktop that read as a grey
outline round nothing. It now uses the same `popup_surface` as the dock's
own menu: the theme surface, its divider, `radius_m`, under C17's
`popup.opacity`. Pinned by the matrix's `dock` crops.

## C23 — Multi-window apps' corners

**Measured on FEMU first (light mode, 1.35):**
- `cosmic_hello`'s four corners are clean.
- The multi-window fixture's main window showed a light fringe outside the
  ring's arc at **both bottom corners**; its top corners were clean.

**Cause: the app's own style, not the API.**
- The window path is the same for main and secondary windows; `decorations:
  false` only routes a secondary window around the fork's wrapper, and its
  `WindowBackground` rounds at the window radius anyway.
- The fixture (Camellia's A8 code, not upstream's) wrapped each window's
  whole body in `cosmic::style::Container::Background`. That style rounds at
  `radius_s` (6, so 8 device px at 1.35), which is tighter than the window's
  `radius_s + 4` (10, so 14 px). Its corners therefore stick out past the
  WM's arc.
- On Wayland the compositor clips the window to its radius; Flatland cannot
  clip a client, so they showed. The top corners are under the header,
  which is rounded at the window radius.

**Fix:** drop the redundant full-window `Background` from both window
kinds. libcosmic's `view_main` (main) and the `WindowBackground` (secondary)
already paint the window background at the window radius.

**C9's lesson, again:** an opaque surface a client paints at a window's
edge is a corner the compositor would have clipped. A real app doing the
same would show it too. If one appears, the general fix is a Fuchsia rule in
the fork for full-window containers; it is not made pre-emptively, because
`Background` is also every in-window card's style.

## Warnings (operator, 2026-10-29: "fix ALL warnings")

Clippy runs only on the targets a build rebuilds, so a full sweep was run
(`fx clippy '//src/camellia/**'`). It found eight:
- `or_fun_call` in `camellia_settings` and `camellia_settings_app`;
- `large_futures` in `camellia_wm/src/main.rs`, now `Box::pin`;
- `unused_mut` and `format_in_format_args` in `camellia_notifications_ctl`;
- two test-only functions in `camellia_wm_ctl` flagged as dead code, now
  `#[cfg(test)]`.

All are fixed; the build and the sweep are now warning-free.

## Close-out (2026-10-29)

**Evidence:**
- **Unit:** every package green after the defaults moved. Changes:
  - updated pins: the shadow, ring, title bar and CSD-band tests;
  - C10's spec sheet regenerated;
  - a `G-bar` ratchet entry;
  - new tests for the display-corner atlas and placements, the `AutoF32`
    row's packaged default, and `panel.opacity`'s `"auto"`.
  - Adding the corners root first closed the Flatland session, because the
    band pass re-attaches every band entry and `RemoveChild` of a
    non-child is a `BadOperation`. The e2e suite caught it. The root is now
    attached at bring-up.
- **C19 knock-on:** the CSD move band follows the side bands it must equal,
  `floating_border + grab_margin` = 2 + 7 = **9** (was 8).
- **T3:**
  - the two C14 panel scenarios pass on `"auto"`;
  - the new `panel_opacity_pinned` passes (a pin of 0 honoured where Auto
    raises the backdrop);
  - the new `multi_window_corners` pins the main window's bottom corners.
    Its text field is blurred first, because its caret never settles.
- **Goldens, every change inspected before re-blessing:**
  - base suite: 13 crops, for the 43 px SSD bar, C22's opaque label and
    C24's Medium text (not re-run since C24);
  - matrix: 74 crops (the 2 px ring, the 0.80/0.55 shadows, the bar, the
    label, Medium text). The one uniform-looking change, `dark-2.0/dock`, is
    identical inside the pill at zero offset; the window above's thicker ring
    reaches its top edge.
  - 12 new display-corner crops.
- **FEMU, light and dark:**
  - the multi-window corners are clean;
  - the display corners are black and rounded, over the panel;
  - the dock label is the opaque light card in light mode.
