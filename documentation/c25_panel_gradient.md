# C25 — A panel with no edge

**Status: done.** Replaces the flat strip the
window manager painted behind the panel (C14, C20) with a shade drawn into the
wallpaper, matched to macOS.

## 1. What was wrong

The panel is transparent, and the window manager painted the header colour
behind it, opaque enough for its text to read: 0.84 over the default wallpaper.
The bar was a visible strip that ended in a line across the picture.

## 2. What macOS does (measured)

A macOS capture of Camellia's own default wallpaper, divided by the same
wallpaper unshaded. How much of its luminance a pixel keeps at the top of the
screen:

| Luminance of the wallpaper | up to 0.2 | 0.25 | 0.3-0.45 | 0.45-0.7 |
|---|---|---|---|---|
| Kept | all | 0.80 | 0.55 | 0.49 |

So it is not a dark layer but a **soft limit on brightness**: about a fifth of
what is over 0.18 stays, and nothing under it changes. 0.18 is where white text
stops reading at 4.5:1. The effect is whole for the upper half of the bar, half
gone at 1.6 bar heights and gone at 2.6.

One picture in dark mode; macOS's light mode was not measured.

## 3. Decisions

Operator: the gradient replaces the strip, with no choice of style; it affects
light colours only; its strength is a setting whose default is macOS's.

- **The wallpaper layer draws it** (`camellia_bg/src/shade.rs`). Flatland blends
  by a layer's own alpha only, so nothing drawn over the wallpaper can depend on
  how light it is. `camellia_bg` has the pixels, already works off the UI
  thread, and already watches the configuration and the mode. No cost per
  frame, and no window is tinted.
- **One number.** `panel.opacity`, shown as a percentage: 0 is off, 50% (the
  default) is macOS's shade, and 100% is for accessibility: Camellia's own text
  colours read at 7:1 (WCAG AAA) over any wallpaper, in either mode. Above 50%
  the limit moves to where that holds (0.05 dark, 0.7 light, at the top), and the dark fade
  lengthens to 4.5 bar heights, so it stays gentle. The limit suits every wallpaper by itself, so
  "auto" is gone, with the calculation behind it: the measured `panel_strip` of
  each wallpaper, `Chrome.panel_auto_opacity`, and the window manager's own copy.
  A saved `"auto"` is dropped as the settings load.
- **Light mode is the mirror image, and subtler**: its text is dark, so pixels
  darker than 0.175, where black text stops reading at 4.5:1, are lifted toward
  it, at half the strength. The fade is a straight line in the
  encoded value from the top of the display to 4 bar heights, a quarter less
  with each, with no flat part behind the bar, which looked like a pale block.
  Most light wallpapers have few such pixels and
  hardly change. Ours, not measured.
- **The bar's height** is the panel's `shell_surface` size times the scale. A
  panel elsewhere than along the top, or none, has no shade.
- **The empty workspaces' numbers** in the panel go from 45% to 75% of the
  text colour, or they vanish where the strip used to be.
- **No wallpaper**: no shade; the text sits on the desktop colour.

Consequence: at the default, text no longer always reaches 4.5:1 over a bright
wallpaper; a stronger setting does.

## 4. Tests

- `camellia_bg` unit tests: the measured ratios, colours that must not change,
  no edge, a strength that only ever grows, 7:1 at full strength, a `fit` picture below the bar.
- `camellia_wallpapers`: the setting read from the shipped configuration;
  `camellia_settings`: a saved `"auto"` dropped.
- T3 `panel_shade`, `panel_shade_off`.
