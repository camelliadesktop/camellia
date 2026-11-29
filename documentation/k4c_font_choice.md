# K4c — Font choice and the starred list

**Status: DONE — QA'd on FEMU 2026-10-23** (§7; the Settings page verified after the B12a fix, §8). Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic
K, **K4c**. Builds on [k4b_lazy_font_library.md](k4b_lazy_font_library.md):
every client already has every face registered, so a choice is only a
*name*, and nothing has to be fetched when it changes.

## 1. Goals & Non-Goals

**Goals**

- **One setting for the interface font and one for the monospace font**
  (family and weight), chosen in Settings and applied **live** in two places:
  - the WM's chrome text (SSD titles);
  - every running libcosmic application (its widgets and its CSD header).

  Both read the same value, so SSD and CSD text cannot diverge once one is
  set (C2 §11).
- **A starred list:** the families a font picker shows first. It is a user
  setting. Empty means "the font server's own order", which is already
  starred-first from the catalog (K4a).
- **A Fonts page in the Settings application.** It has the interface and
  monospace choices, each family previewed in its own face, starred families
  first, then everything; and a star toggle per family.

**Non-goals**

- **No new default.** An unset choice keeps each side's current face: the WM
  draws Roboto, libcosmic draws its embedded Open Sans. K6 picks the default
  after K5's measurement, and setting one here would move every golden for a
  decision K5 has not made.
- No per-application font choice.
- No font size setting: size belongs to density, and libcosmic's text sizes
  are the theme's.
- No user-installed fonts (K4d).
- iced-only clients (`hello_world_app`) are not covered: iced has no
  toolkit-wide font setting to write.

## 2. Model and protocol

The choice lives in the **theme state** of `camellia_settings`, next to the
shadow, the desktop colour and the menu gap. Those are typed extras the
provider already persists and publishes. It does **not** live in the config
document, which the provider deliberately never interprets, and which is
routed only to the WM and the shell, whereas `Theme` reaches everything that
draws.

```fidl
type FontChoice = struct { family string:128; weight uint16; };
type Fonts = table {
    1: interface FontChoice;   // absent: the toolkit's own default
    2: monospace FontChoice;   // absent: the toolkit's own default
    3: starred vector<string:128>:64;  // empty: the font server's order
};
ThemeSnapshot  9: fonts Fonts;
ThemeManager   SetFonts(struct { fonts Fonts; }) -> ();   // replaces all three
```

`SetFonts` replaces the whole table. The Settings page always writes all
three fields, so there is no merge to get wrong.

## 3. Consumers

- **WM.** `ThemeClient` carries `fonts` beside `chrome`. `reapply_config`,
  which already bumps the text-cache style generation and re-rasters every
  titlebar on any theme change, first points cosmic-text's `SansSerif` at the
  chosen family (`ChromeFonts::set_ui_family`), falling back to Roboto.
  Titles stay bold: they are libcosmic's `heading`, whatever the family.
- **libcosmic apps (`winit_fuchsia_runtime::theme`).**
  - Each decoded snapshot writes `cosmic::config::COSMIC_TK.interface_font`
    and `monospace_font`. Those are libcosmic's own toolkit settings, which
    cosmic-config feeds on Linux and which are dead on Fuchsia, like the
    theme was before G3.
  - The bootstrap fetch happens before `Settings::default()`, so the first
    frame is already in the chosen face.
  - A later change arrives with the theme snapshot that carries it. The
    snapshot goes through `Action::CamelliaTheme`, which restyles and re-runs
    `view()`. libcosmic's text widgets read `crate::font::default()` (that is,
    `COSMIC_TK`) on every `view()`, so they follow live.
  - **No fork edit.** An absent choice writes libcosmic's own defaults back,
    so clearing a choice restores Open Sans live.
  - **Known gap:** bare iced widgets with no explicit font use the
    renderer's start-up default (`iced/tiny_skia` `Renderer::default_font`),
    so they follow on relaunch.
- **Settings app.**
  - Lists families with `fuchsia.fonts.experimental.Provider.ListTypefaces`,
    which it already holds since K4b.
  - Grouping: starred first (the setting's list if non-empty, else the
    server's order), then the rest alphabetically.
  - Each row: the family name drawn in that family, a star button, and
    interface/monospace radio selectors. The monospace list shows
    monospaced families first.
  - Writes with `ThemeManager.SetFonts`.
- **`settings-ctl`:** `theme fonts show`,
  `theme fonts interface <family>|default [weight]`,
  `theme fonts mono <family>|default [weight]` and
  `theme fonts star <family>...`, for QA and recovery.

## 4. Performance

A change costs one theme publish. The WM re-shapes each visible title once
(B6's style-generation bump). An app re-runs `view()` and re-shapes its text
with the new family, whose faces are already registered (K4b), so the only
new cost is mapping the family's file on first use.

## 5. Security

`SetFonts` is on `ThemeManager`, which is privileged and routed to Settings
only. The family is a name: an unknown one simply does not match, and
cosmic-text falls back.

## 6. Testing

- **Provider unit tests:** `Fonts` round-trips through the persisted state;
  `SetFonts` bumps the generation; an old `theme.ron` without `fonts` loads.
- **WM unit test:** `set_ui_family` changes what `Family::SansSerif` resolves
  to, and `None` restores Roboto.
- **Runtime unit test:** the `Fonts`-to-`FontConfig` mapping (absent gives
  libcosmic's defaults; weight mapping).
- **Settings app unit tests:** family grouping and order (starred first,
  then alphabetical, monospace first in the mono list) and the star toggle.
- **FEMU QA (the acceptance):**
  1. With an SSD window and a CSD window on screen, run
     `settings-ctl theme fonts interface "Noto Sans"`.
  2. Measure the ink of the SSD title crop and the CSD header crop before and
     after: both must change, and must change back on `default`.
  3. `run_all.py` stays GREEN with no golden moved, because the default is
     unset.

## 7. Close-out (2026-10-23)

**Shipped.**
- **FIDL:** `camellia.settings` gains `FontChoice` / `Fonts`,
  `ThemeSnapshot.fonts` and `ThemeManager.SetFonts`.
- **Provider:** `Extension.fonts` in the persisted theme state, with
  `serde(default)`, so a pre-K4c `theme.ron` loads.
- **CLI:** `settings-ctl theme fonts show|interface|mono|star`.
- **WM:** `ChromeFonts::set_ui_family`, applied in `reapply_config` before the
  style bump.
- **Runtime:** `winit_fuchsia_runtime::theme` writes `COSMIC_TK`'s
  `interface_font` / `monospace_font` from every snapshot.
- **Settings app:** a Fonts page (`fonts.rs` pure model, `pages.rs`
  `fonts_page`).
- No fork edit, as designed.

**Tests.**
- 13 new unit tests:
  - provider: 2;
  - WM: 1;
  - runtime: 2;
  - Settings model: 5;
  - plus the existing suites.
- `run_all.py` GREEN: build, 28/28 packages, 26/26 golden scenarios, **no
  golden moved**, because the default is unset.

**Acceptance, measured on FEMU** (`settings-ctl theme fonts interface "Noto
Sans"`, then `default`; one window at a time, unobstructed):

| Surface | Bright-ink pixels, default -> Noto Sans | Reset |
|---|---|---|
| SSD title, drawn by `camellia_wm` | 157 -> 164 (luminance +7%); Roboto Bold -> Noto Sans Bold by eye | byte-identical to the default frame |
| CSD app (`cosmic_hello_app`) body | 2244 -> 2413 (+4%) | byte-identical |
| Panel (clock, menu, applet) | changed in the same pass | byte-identical |

The change appears on the next frame with no relaunch. The reset is exact,
which proves an absent choice restores each toolkit's own default rather
than a near-miss. `hello_world_app`'s iced body did not change, as designed:
iced has no toolkit font setting.

**Not verified on device: the Settings page.** The Settings window does not
present on this FEMU build. The app starts, connects, publishes its title,
then never presents a first frame, so the WM never resolves its view and
rejects `WatchFocused` / `WatchState` until the app gives up after 10 s.
- **It is not K4c:** the K4b sources of the app fail identically (bisected by
  restoring them on the same image).
- The operator confirms it is an unrelated Settings bug, and it is recorded
  as one.
- The page's logic is unit-tested (ordering, stars, mono-first); its pixels
  are owed to that fix.

## 8. The Settings page on device (after the B12a fix, 2026-10-23)

The Settings window not presenting was a WM defect: B12a detached a window
awaiting its first layout (`b12a_parked_window_detach.md` §11). With that
fixed, the Fonts page renders on FEMU:
- the two choosers;
- "All fonts" in the server's order (starred-first from the catalog);
- every row's sample drawn in its own face: Roboto Mono, Cousine and Cutive
  Mono visibly fixed-pitch, Tinos serif, Alegreya Sans SC in small caps.

Clicking Noto Sans' star wrote `starred: ["Noto Sans"]` to the provider
(`settings-ctl theme fonts show`), and the page regrouped into "Starred" then
"Other fonts" in alphabetical order.

**The star shows its state (fixed the same day).** It first looked the same
starred or not: the icon set has one filled star, and
`button::icon(..).selected(true)` does not visibly change it. It is now
tinted: the accent when starred, measured `#f8acbc`, and dimmed otherwise,
measured `#666767`. One gotcha: an SVG tint **ignores alpha**. A 35%-alpha
text colour drew at full strength (`#d5d8d8`), so the dim is an opaque blend
of the text colour toward `primary_container_color`, which follows the theme
in both modes.
