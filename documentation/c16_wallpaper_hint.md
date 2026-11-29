# C16 — Calculated wallpaper hint

**Status: DONE — built, tested and accepted by the operator 2026-10-25 (§8).** Epic C, phase B
([ROADMAP_WM.md](../ROADMAP_WM.md)).

## 1. Goal

Surfaces carry a faint cast of the wallpaper's colour, as macOS's "desktop
tinting" does, so apps harmonise with the desktop. It costs nothing per
frame: one re-derivation when the wallpaper, the mode or the setting
changes. It ends with the operator's A/B verdict on whether phase C (C15,
wallpaper-through surfaces) is needed at all.

## 2. Decisions (operator, 2026-10-25)

1. **Hue only.** The cast moves a surface's colour in OKLab toward the
   wallpaper's hue (`a`, `b`) and **keeps its lightness**, so text contrast
   cannot change and C10's lint stays exact. A macOS-style alpha overlay was
   measured and rejected: in linear light 6% of a bright wallpaper lifts
   `#1E1E1E` to as much as `#474545`, and 3% is invisible in light mode.
2. **Subtle.** The surface's `(a, b)` moves by `k × hint's (a, b)`, with
   **k = 0.03 in dark** and **0.04 in light**. Dark began at 0.075, half the
   first draft; after the A/B the operator took it down to 0.03. C18 took
   light to 0.03 as well.
3. **On by default.** Per mode, the operator can turn it off, override the
   colour, or change the strength.

## 3. The calculated hint

Per bundled wallpaper, `camellia_bg`'s decode test measures it from the
packaged file, as C14's panel strip is:
1. crop the image with `zoom` to 16:9;
2. reduce it to 96x54 with the layer's triangle filter;
3. take the **chroma-weighted mean in OKLab**: each cell's `a`, `b` and `L`
   weighted by its chroma `√(a² + b²)`, so a mostly black wallpaper still
   yields the colour of what is in it.

The test fails, printing the values, if `index.ron`'s `hint` (an sRGB hex)
disagrees. Measured candidates: Curvy dark `#b33635`, Drool `#78aee7`,
Phytoplankton `#036a6c`, Tubes `#180906`.

## 4. Applying it

**Where.** `camellia_settings` serves both the configuration and the theme.
Whenever the effective configuration changes, it reads the
`background` section and whether a wallpaper layer is configured (a `fill`
shell surface in the `background` layer). It looks each mode's wallpaper up
in the index, which is compiled in through `camellia_wallpapers`, and hands
`Themes` the two calculated hints. A change bumps the theme generation.

There is **no hint without a wallpaper layer**, so the golden harness (no
shell surfaces) and C12's matrix stay hint-free by construction.

**How.** `Themes::active()` builds the effective builder once, then tints its
`background`, `primary` and `secondary` bases:
`(L, a + k·h_a, b + k·h_b)`, where `h` is the override colour if set,
else the calculated hint. It writes the results back as the builder's
container colours and builds again, so everything derived from them
follows: components, dividers, the WM's header and ring colours. Apps,
panel, dock, launcher, popups and Settings all re-theme once. The desktop
colour is the extension's own and stays untinted.

**State.** `ModeExtension` gains `hint: Hint { enabled, strength,
colour: Option<Color> }`, defaulting to on, k per mode, and no override.
Stores without it load with the default.

## 5. FIDL and clients

- `ThemeSnapshot` gains `hint`, a table of the active mode's `enabled`,
  `strength`, `colour` (the override, absent for automatic) and
  `calculated` (the wallpaper's hint, absent with no wallpaper).
- `ThemeManager.SetHint { prefer_dark, enabled, strength, colour }`, where
  an absent colour means automatic.
- **Settings** (Appearance, "Wallpaper hint"): a toggle, a strength slider
  (0-30%), and a colour button with an Auto reset.
- **`settings-ctl`:** `theme hint on|off [dark|light]`,
  `theme hint-strength <0..0.3> [mode]`, `theme hint-colour <#hex>|auto [mode]`.

## 6. Tests

- **`camellia_settings_tests`:**
  - the tint keeps OKLab lightness and moves the hue by `k`;
  - no wallpaper layer means no hint;
  - toggle, override and strength each change the derived theme, and a
    hint change bumps the generation;
  - an old store loads with the default hint.
- **The C10 lint:** every theme at the *maximum* strength (0.3) with every
  bundled wallpaper's hint still passes the contrast rules.
- **`camellia_bg_tests`:** the index's `hint` matches every packaged file.
- **T3 `wallpaper_hint`:** a wallpaper layer and a blue wallpaper under the
  harness's dark theme; the WM's applied header colour (Inspect
  `theme/header`) takes the cast, and `settings-ctl theme hint off` returns
  it to the untinted header.
- `run_all.py` green, and the matrix (no wallpaper layer) unchanged.

## 7. Performance and security

- One extra theme build per derivation, once per change.
- The index is compiled in (about 5 KB).
- No routing change; `SetHint` stays in the privileged `ThemeManager`.

## 8. Close-out (2026-10-25)

**Built as designed:**
- **Measurement:** `camellia_bg::wallpaper_hint` and the index's `hint`,
  measured for all 18 wallpapers.
- **Provider:** `theme::{Hint, tint, wallpaper_hints, to_oklab,
  from_oklab}`; `Themes` keeps the calculated hints, set by the provider
  from the configuration at start and on every `Set` and `Reset`, and
  applies them in `active()`.
- **FIDL:** `ThemeSnapshot.hint` and `ThemeManager.SetHint`.
- **Settings:** an Appearance section, "Wallpaper hint" (toggle, strength
  0-30%, a colour picker whose reset is Auto).
- **`settings-ctl`:** `theme hint ...`.
- **WM:** Inspect `theme/header`.

**Evidence:**
- `camellia_settings_tests` green, with new tests: the tint keeps OKLab
  lightness and moves the hue by `k`; hints come only with a wallpaper
  layer; the toggle, the override and a zero strength each behave; an old
  store loads the default.
- **C10's lint:** every theme with every bundled hint at the maximum 0.3
  passes. One new deliberate entry: `cosmic-light C-hint-unfocused`
  (2.78-2.81), the same upstream unfocused title already on the ratchet at
  2.78 untinted.
- **`camellia_bg_tests`:** every packaged file's hint matches the index.
- **T3 `wallpaper_hint`:** under the harness's cosmic-dark over Drool, the
  WM's header goes `#1b1b1b` → `#191b1f` (at the first 7.5%; `#1a1b1c` at
  the final 3%), and `hint off` restores it.
- **`run_all.py`:** with the matrix, build, unit (29/29) and matrix (42,
  unchanged: no wallpaper layer, no hint) passed. One base scenario,
  `dock_click`, timed out waiting for a launch once and passed three
  times in a row on re-run, a launch-timing flake unrelated to C16. The
  default suite then ran GREEN: 31 scenarios.

**A/B on the packaged defaults (FEMU, the gallery over Curvy):**

| Mode | Hint on | Hint off |
|---|---|---|
| Dark | `#241c1b`, a warm red-brown cast | `#1e1e1e` |
| Light | `#efebeb`, a faint warm cast | `#ececec` |

Text is unchanged in both.

**Verdict (operator, 2026-10-25): the tint is adequate**, so phase C (C15a,
C15) is not needed. Dark mode should be subtler still, **3%** rather than
7.5%; light stays at 4%. At 3%, Curvy dark's header is `#201d1d` (was
`#241c1b`). The pinned scenario value moved with it.


After the change to 3%: `camellia_settings_tests` and
`camellia_settings_app_tests` green, `wallpaper_hint` passes three runs in a
row at `#1a1b1c`, and `run_all.py` is GREEN (build check, 29/29 unit
packages, 31 scenarios).
