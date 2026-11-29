# C14 — Shell surfaces follow the theme (and the panel stays readable)

**Status: DONE — built, tested and QA'd on FEMU 2026-10-25 (§7).** Epic C, phase A, after C13
([c13_per_mode_extension.md](c13_per_mode_extension.md)).

## 1. What is actually wrong (verified)

The roadmap entry assumed the panel's backdrop was a fixed `#1b1b1b`. With a
settings provider running it is not: `config.rs::overlay_theme` already
repaints every non-empty `shell_surface` backdrop with the theme's header
colour. Two real problems remain:

1. **The panel is transparent, so its text sits on the wallpaper.**
   `panel.opacity` is packaged as `0.0` (G5 §12: a transparent, macOS-style
   bar), and the panel's text and icons are the mode's text colour. They read
   only when the top of the wallpaper happens to suit the mode. K9's QA showed
   Fold light's dark-blue top under light mode's dark text.
2. **With no provider**, the backdrop is the literal `#1b1b1b` in
   `defaults.ron`.

Audit of the rest of the shell:
- **Dock:** fill `""` means the theme's surface, at its own `dock.opacity`.
- **Launcher:** background and border `""` mean the theme's.
- **Popups:** libcosmic, themed.

None of these needs a change: they already follow the theme.

## 2. Goals and non-goals

**Goals:**
- The panel's text reads at **4.5:1** over any bundled wallpaper or desktop
  colour, in either mode.
- The bar stays fully transparent wherever it already reads.
- No hex colour left in the shipped `shell_surface` entries.

**Non-goals:**
- Adapting the text colour itself, as macOS does. That was considered and
  rejected for now: the panel and every applet would need the signal.
- The dock (icons, not text, and its labels are themed popups).
- Arbitrary user images (only the bundled set is measured).

## 3. Decisions (operator, 2026-10-25)

1. **Adaptive backdrop.** The WM fades the panel's header-coloured backdrop
   in just far enough for the text to reach 4.5:1 over the strip of
   wallpaper beneath it, and leaves it at the configured opacity (0) where
   the text already reads. At runtime it is WM-only, and costs nothing per
   frame.
2. **`background: "theme"`** names the header colour: the theme's when a
   provider answers, the fallback's (camellia-dark's, since C10) when not.
   `""` keeps meaning "paint nothing" (the wallpaper layer).

## 4. Design

**The measurement (offline, one owner).** For each bundled wallpaper,
`camellia_bg`'s `panel_strip` takes the image as decoded and:
1. crops it with `zoom` to 16:9 (FEMU and the NUC are both 16:9);
2. takes the top 5% of that crop, which covers the panel (36 design px at
   scale 1.35 is 4.5% of 1080);
3. reduces the strip to 64x4 cells with the same triangle filter the layer
   uses, so a cell is a local average and a stray pixel does not count;
4. records the **darkest and brightest relative luminance** (linear) of
   those cells.

The two numbers live in `index.ron` as `panel_strip: Some((min, max))`. The
`camellia_bg_tests` decode test recomputes them from every packaged file and
fails, printing the right values, if the index disagrees. So the numbers are
measured by the shipped decoder and cannot go stale.

**The arithmetic (WM, pure).** Flatland blends in linear light (C0), so a
backdrop `B` at alpha `a` over a cell of luminance `L` has luminance exactly
`a·L_B + (1−a)·L`. Text of luminance `L_T` must reach 4.5:1 against every
cell. Blending moves every cell toward the backdrop, so the hardest cell is
the end of the strip's range farthest from it: `max` under a dark backdrop,
`min` under a light one. Requiring every cell to clear the floor on the
backdrop's side of the text is sufficient whatever lies between the ends.
`render::panel_backdrop::needed_alpha` solves for the smallest `a` in closed
form, clamped to [0, 1]. (The first draft picked "the cell closest to the
text"; working the cases through showed that is the wrong end once blending
moves the cells.) The panel's effective opacity is
`max(panel.opacity, needed_alpha)`.

**Inputs, all already in the WM:**
- **Text:** `title_text_color`, which is the theme's `background.on`, the
  panel's text colour.
- **Backdrop:** the resolved `shell_surface` background, i.e. the header
  colour.
- **Strip:** the active mode's wallpaper, read from the configuration's
  `background` section (`camellia_wallpapers::parse_background` over the
  same document) and looked up in the index, which is compiled into the WM
  through `camellia_wallpapers`. No route, no file read.
- **No wallpaper layer configured, or an empty or unknown name:** the
  desktop colour, as a one-value range.

The answer is recomputed on every config or theme change (`reapply_config`)
and applied where the panel's backdrop is already painted.

**Observability.** WM Inspect `theme/panel_backdrop_alpha` (the applied
value) and `theme/panel_backdrop_raised` (1 when the readability floor is
above `panel.opacity`).

## 5. Tests

- **`camellia_wm_tests`:**
  - `needed_alpha`: text already readable gives 0; text inside the range
    gives an exact solution; an unreachable 4.5 gives 1.0. A property test
    checks the solved alpha really reaches 4.5:1 against both ends.
  - the `"theme"` backdrop resolves with and without a theme.
- **`camellia_bg_tests`:** the index's `panel_strip` matches every packaged
  file.
- **T3 `panel_readable`:** the panel and the wallpaper layer up, under the
  harness's dark theme. A bright-topped wallpaper raises the backdrop
  (`theme/panel_backdrop_raised` = 1); camellia-dark's leaves it
  transparent (0).
- `run_all.py` green.

## 6. Performance and security

- One closed-form solve per config or theme change.
- The index is compiled in (about 4 KB).
- No new capability or route. The WM still never reads a wallpaper file.

## 7. Close-out (2026-10-25)

**Built:**
- `render/panel_backdrop.rs` (pure, with a property test);
- `config::panel_floor` and `config::shell_backdrop`, with the `"theme"`
  keyword now the packaged and code default for a shell backdrop;
- `panel_strip` in `camellia_wallpapers::Entry`, the compiled-in index
  (`camellia_wallpapers::INDEX`) and `camellia_bg::panel_strip`;
- WM Inspect `theme/panel_backdrop_alpha` and `theme/panel_backdrop_raised`;
- T3 scenarios `panel_readable_raised` (Drool light under the dark theme)
  and `panel_readable_clear` (Camellia dark).

**The measured strips** (`index.ron`) show why one opacity cannot suit
every wallpaper:
- camellia-dark's top is 0-0.0003 and camellia-light's 0.82-0.84;
- Blendpills runs 0.09-0.76, Fold dark 0-0.56, Pixel Pusher light 0.007-0.69.

**Evidence:**
- `camellia_wm_tests`, `camellia_bg_tests` (every packaged file's strip
  matches the index), `camellia_wallpapers_tests` and
  `camellia_settings_tests` green.
- Both scenarios pass twice in a row.
- `run_all.py` GREEN: build check, 29/29 unit packages, 30 scenarios.
- **FEMU, the K9 case** (light mode over Fold light): the floor is 0.27.
  Linear blending makes that read as a light frosted bar, and the dark text
  is clear. Over Camellia dark the bar stays fully transparent (0).
  Operator settings restored afterwards.

**Adding a wallpaper:** run `fx test camellia_bg_tests`. It fails with the
new entry's measured `panel_strip`, which goes into `index.ron`.

