# C10 — Theme spec sheet and theme lint

**Status: DONE — built and tested 2026-10-24 (§10).** Epic C, phase A, first task
([ROADMAP_WM.md](../ROADMAP_WM.md)). It measures; it changes no look. The
only shipped change is the WM's fallback colours (§5).

## 1. What it is, in plain words

- **A spec sheet:** every number that shapes a window's chrome, as the WM
  draws it and as libcosmic draws the same thing in a client-decorated
  window, at each supported scale; plus each bundled theme's derived
  colours, radii and contrasts, and the Camellia pair beside the macOS
  reference neutrals.
- **A lint:** a unit test that holds every bundled theme to a short list of
  rules, so C11's retune (and any later theme) cannot quietly break
  readability or SSD/CSD agreement.

Both are a test and a document. **No runtime cost.**

## 2. Goals and non-goals

Goals: one authoritative statement of chrome geometry and colour; mechanical
checks for what was tuned by eye; a ratchet that records today's known
failures and only lets the list shrink.

Non-goals: fixing what the lint finds -- each known failure names the task
that owns it (C11, C13, C14). Exception: the WM's fallback colours (§5), by
the operator's decision.

## 3. Facts the lint is built on (verified in source)

1. **G1 rounding.** The WM converts every design-unit metric to device
   pixels once, independently, with `UiScale::px`: round to nearest, a
   non-zero value never below 1, identity at 1.0
   (`camellia_wm/src/render/scale.rs`, `config.rs::scale_config_in_place`).
   `ring_width` and `floating_border` take the same helper, so they cannot
   round apart. Every WM metric is therefore a whole pixel by construction.
2. **libcosmic's header** (`forks/libcosmic/src/widget/header_bar.rs`):
   height `32 + top + bottom` padding -- `[7, 7, 8, 7]` normally (47),
   `[8, 8, 8, 8]` maximized (48), `[3, 7, 4, 7]` / `[4, 8, 4, 8]` compact;
   each control a 16 px icon in a `padding(8)` button (32); controls
   `space_xxs` apart (the theme's spacing); the title `text::heading`.
   The client draws these in logical units scaled by iced, so at a
   fractional scale its edges are fractional.
3. **The WM's header** (`render/control_icons.rs::control_layout`): the
   close button's right edge is `ring_width + close_button_inset` in from the
   frame; buttons `close_button_size` wide, `control_spacing` apart, all from
   the configuration (`defaults.ron` `theme:`), not the theme.
4. **Where both are measured from.** A CSD window's body is inset by
   `floating_border` (= `ring_width`), and libcosmic's own padding is inside
   it; an SSD bar's controls are inset by `ring_width + close_button_inset`.
   So both sit `ring + 7` from the frame edge at scale 1.
5. **Corners.** The WM rounds `round(r * s)`; libcosmic draws `r * s`
   anti-aliased (C9 §4). Under half a pixel, inside a ring of at least 1 px.
6. **Unfocused title colour** is libcosmic's rule: `background.component.on`
   at 50% over `background.base` (`theme.rs::chrome_from`). It is the WM's
   `ring_muted` and unfocused title and glyph colour.
7. **The extension is global until C13**: `desktop_bg` and the shadow are one
   value for both modes.

## 4. The rules

Scales: **1.0, 1.25, 1.35, 1.5, 2.0.** Themes: every bundled builder plus
libcosmic's own `cosmic-dark` / `cosmic-light`, each with the default
extension.

**Geometry (per scale):**
- G-px: every WM metric is a whole device pixel and non-zero if its design
  value is (a guard on fact 1).
- G-ring: `ring_width == floating_border` after scaling.
- G-arc: `|round(r*s) - r*s| < ring_width(s)` for the window and popup radius
  (the client's arc lies inside the ring band).
- G-bar: SSD bar height vs libcosmic's header, normal and maximized: within
  1 px.
- G-controls: for each of the three controls, its left and right edges
  measured from the frame, WM vs libcosmic: within 1 px. Uses the theme's
  `space_xxs` for the client and `control_spacing` for the WM.
- G-glyph: control glyph size, WM vs libcosmic: within 1 px.

**Colour (per theme; WCAG 2 relative-luminance contrast):**
- C-title: focused title text on the header, **at least 4.5:1**.
- C-title-unfocused: unfocused title and glyphs on the header, **at least
  3:1** -- an unfocused window is an inactive component (WCAG exempts those
  from 4.5:1), but it stays legible (operator, 2026-10-24).
- C-glyph: focused control glyphs (the accent) on the header, at least 3:1
  (an icon, WCAG 1.4.11).
- C-hover: title text on the hover chip composited over the header, at
  least 4.5:1.
- C-ring: the focused ring against the header and against the desktop, at
  least 3:1 (a focus indicator against what is next to it).
- C-ring-delta: focused vs unfocused ring, **OKLab distance at least 0.10**
  (about five just-noticeable differences). Luminance contrast is the wrong
  measure here: a blue and a grey can share a luminance and still differ
  plainly.

**Fallback:** the WM's compiled-in `theme:` colours in `defaults.ron` (used
only when no settings provider answers) equal `camellia-dark`'s derived
`Chrome`.

## 5. Decisions (operator, 2026-10-24)

1. **Ratchet, not red.** Known failures are listed in the lint, each with a
   reason and the task that fixes it. The test fails on a failure not on the
   list, *and* on a listed failure that now passes, so the list only
   shrinks.
2. **Unfocused title floor 3:1** (§4).
3. **Fallback colours updated in C10.** The colour keys of `defaults.ron`'s
   `theme:` block take camellia-dark's derived values. No metric, scale or
   animation value is touched. The fallback's *metrics* (`ring_width` 4,
   `corner_radius` 12 against the theme's 3 and 8) go on the ratchet list,
   owned by C11.
4. **Header parity is linted now, fixed in C11**, which makes the SSD
   metrics follow the theme.

## 6. Where it lives

- `camellia_settings/src/lint.rs` (test-only): the rules, the libcosmic
  constants (each with its source line), the spec-sheet generator, the
  ratchet list. The settings provider is the one component with both the
  theme builders and the derivation (`theme::chrome_from`) and the packaged
  configuration.
- The G1 rule is restated there (one line). The WM's own test reads this
  document's metric table and checks `UiScale::px` against every cell, so
  the two crates are held to the same artifact and cannot drift.
- **The spec sheet below is generated by the lint** and checked against this
  file: a change to a theme, a metric or a rule that moves a number fails
  the test until the section is regenerated (the test prints the new text).

## 7. Performance and security

Test-only code and a document; nothing ships except the fallback colours,
which apply only when the settings provider is absent. No capability or
routing change.

## 8. Tests

`fx test camellia_settings_tests` (lint, spec-sheet agreement, fallback),
`fx test camellia_wm_tests` (the WM's rounding against the spec sheet, and
its fallback-config tests with the new colours). The lint is the scripted
test for this task; there is nothing to stage on a device.

## 9. Spec sheet

Generated by `camellia_settings/src/lint.rs`; do not edit by hand.

<!-- spec:begin -->
### 9.1 Metrics, device pixels (camellia-dark)

Cells are `WM / libcosmic`. WM values are G1-rounded design units; libcosmic's are its
logical values times the scale. A `-` means the other side has no such value.

| Metric | Design | libcosmic | 1x | 1.25x | 1.35x | 1.5x | 2x |
|---|---|---|---|---|---|---|---|
| title_bar_height | 43 | header 32+7+8 | 43 / 47 | 54 / 58.75 | 58 / 63.45 | 65 / 70.5 | 86 / 94 |
| close_button_size | 32 | icon 16 + padding 8x2 | 32 / 32 | 40 / 40 | 43 / 43.2 | 48 / 48 | 64 / 64 |
| control_icon_size | 16 | icon_size(16) | 16 / 16 | 20 / 20 | 22 / 21.6 | 24 / 24 | 32 / 32 |
| close_button_inset | 7 | header padding right | 7 / 7 | 9 / 8.75 | 9 / 9.45 | 11 / 10.5 | 14 / 14 |
| control_spacing | 8 | theme space_xxs | 8 / 8 | 10 / 10 | 11 / 10.8 | 12 / 12 | 16 / 16 |
| title_padding | 7 | - | 7 | 9 | 9 | 11 | 14 |
| csd_drag_band | 9 | - | 9 | 11 | 12 | 14 | 18 |
| grab_margin | 7 | - | 7 | 9 | 9 | 11 | 14 |
| ring_width = floating_border | 2 | theme active_hint | 2 | 3 | 3 | 3 | 4 |
| corner_radius (window) | 10 | radius_s + 4 | 10 / 10 | 13 / 12.5 | 14 / 13.5 | 15 / 15 | 20 / 20 |
| popup_corner_radius | 10 | radius_m | 10 / 10 | 13 / 12.5 | 14 / 13.5 | 15 / 15 | 20 / 20 |
| shadow_margin | 40 | - | 40 | 50 | 54 | 60 | 80 |
| title_font_px (not rounded) | 14.0 | text::heading | 14 / 14 | 17.5 / 17.5 | 18.9 / 18.9 | 21 / 21 | 28 / 28 |
| close button, px from right edge | - | computed | 9-41 / 9-41 | 12-52 / 11.75-51.75 | 12-55 / 12.45-55.65 | 14-62 / 13.5-61.5 | 18-82 / 18-82 |
| maximize button, px from right edge | - | computed | 49-81 / 49-81 | 62-102 / 61.75-101.75 | 66-109 / 66.45-109.65 | 74-122 / 73.5-121.5 | 98-162 / 98-162 |
| minimize button, px from right edge | - | computed | 89-121 / 89-121 | 112-152 / 111.75-151.75 | 120-163 / 120.45-163.65 | 134-182 / 133.5-181.5 | 178-242 / 178-242 |

### 9.2 Every bundled theme

Contrast is WCAG 2 (minimums: title and hover 4.5, unfocused 3, glyph and ring 3);
ring delta is the OKLab distance between the focused and unfocused ring (minimum 0.10).
Desktop is the mode's default extension colour (C13, C11): `#161616` dark, `#c8c6c3` light.
Popup is C17's worst case: text on a popup at the packaged opacity (0.92) over black or white (minimum 4.5).

| Theme | Mode | Header | Text | Radius w/p | Ring | Gap | Title | Unfocused | Glyph | Hover | Ring/header | Ring/desktop | Ring delta | Popup |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| cosmic-dark | dark | `#1b1b1b` | `#e7e7e7` | 12/16 | 3 | 8 | 13.98 | 3.36 | 9.53 | 11.75 | 9.53 | 10.01 | 0.425 | 6.20 |
| cosmic-light | light | `#d7d7d7` | `#121212` | 12/16 | 3 | 8 | 13.03 | 2.78 | 6.20 | 10.28 | 6.20 | 5.23 | 0.362 | 5.57 |
| camellia-dark | dark | `#1e1e1e` | `#eeeeee` | 10/10 | 2 | 8 | 14.38 | 3.48 | 7.33 | 12.08 | 7.33 | 7.96 | 0.350 | 6.46 |
| camellia-light | light | `#ffffff` | `#2c2c2c` | 10/10 | 2 | 8 | 13.97 | 3.32 | 7.26 | 10.57 | 4.03 | 2.36 | 0.314 | 6.86 |

### 9.3 The Camellia pair against the macOS reference

macOS text is `labelColor`, white or black at 0.85 over the window background.

| Surface | camellia-dark | macOS dark | camellia-light | macOS light |
|---|---|---|---|---|
| window background (`background.base`) | `#1e1e1e` | `#1e1e1e` | `#ffffff` | `#ececec` |
| container (`primary.base`) | `#262626` | `#262626` | `#ececec` | `#ffffff` |
| text (`background.on`) | `#eeeeee` | `#dddddd` | `#2c2c2c` | `#232323` |

### 9.4 Known failures (the ratchet)

| Theme | Rule | Why, and who fixes it |
|---|---|---|
| (all themes) | G-bar | Deliberate (C19, operator 2026-10-29): the WM's SSD bar is 43, which read better than libcosmic's 47; libcosmic's own CSD header stays 47 |
| camellia-light | C-ring-desktop | Deliberate (C11): the desktop colour is a fallback under the default wallpaper; no mid-tone ring reaches 3:1 against both a near-white header and C13's grey, and the shadow darkens the desktop beside the ring |
| cosmic-light | C-hint-unfocused | Deliberate: the same upstream unfocused title (2.78:1 untinted), which a hint at full strength moves by under 0.03 |
| cosmic-light | C-title-unfocused | Deliberate: libcosmic's stock palette (2.78:1), shipped unmodified as the upstream reference; Camellia does not retune it |
<!-- spec:end -->

## 10. Close-out (2026-10-24)

**Built:**
- `camellia_settings/src/lint.rs`: the rules, the libcosmic constants with
  their sources, the spec-sheet generator and the ratchet (9 known
  failures).
- Three tests in `camellia_settings_tests`: the lint, the spec sheet
  against §9, and a pin of the G1 rule. The WM gains
  `px_matches_every_cell_of_the_c10_spec_sheet` (65 cells).
- The WM's fallback colours, in `defaults.ron` and the matching serde
  defaults in `config.rs`, are now camellia-dark's.
- The WM test that pinned the old fallback, "cosmic-dark moves only the
  ring", is restated as `camellia_dark_overlaid_on_the_defaults_moves_no_colour`.

**What the lint found** (§9.4 is the full list):
- **Geometry holds at every scale in the normal state.** SSD and CSD agree
  within 1 px on bar height, button edges and glyphs at 1.0-2.0 for every
  theme but Newspaper.
- **Maximized windows disagree.** libcosmic's header grows to 48 px and its
  right inset to 8; the SSD bar keeps 47 and 7. That is 2 px off at 1.35
  and 2.0. Owner: C11.
- **Newspaper's spacing** (`space_xxs` 4) moves its CSD controls; the WM's
  `control_spacing` is a fixed 8. Same class as above: the SSD metrics must
  follow the theme. Owner: C11.
- **camellia-light's focused ring** is 2.30:1 against its header. Owner: C11.
- **Two light themes fail against the desktop colour** only because there
  is one desktop colour for both modes. Owner: C13.
- **cosmic-light's unfocused title** is 2.78:1: libcosmic's own palette,
  kept unmodified on purpose.
- **The WM's fallback metrics** (ring 4, radius 12, chip radius 160) still
  predate camellia-dark's. The colours were aligned in this task. Owner: C11.

**Evidence:**
- `fx test camellia_settings_tests camellia_wm_tests` green.
- Negative control: setting the fallback `title_text_color` back to its old
  `#e7e7e7` failed the lint with `camellia-dark F-colour: title_text_color
  #e7e7e7 vs #d5d8d8`; reverted.
- `run_all.py` GREEN on FEMU: build check, 29/29 unit packages, 27 scenarios.

**Method notes:**
- Contrast is computed from each theme as the provider derives it, not
  from screenshots. The values match those read off a running provider
  (`settings-ctl theme show`, all 11 themes) during the design.
- `cosmic-dark` / `cosmic-light` are linted too, as the upstream
  reference.

