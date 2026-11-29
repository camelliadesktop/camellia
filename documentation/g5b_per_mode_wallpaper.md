# G5b — A wallpaper per mode

Status: **design + build 2026-09-27; FEMU pass pending.** Extends G5
(`g5_k3_wallpaper.md`).

## 1. What

The dark and light modes each get their own wallpaper, chosen separately in
Settings; toggling the mode switches the wallpaper with the theme. The
defaults are the matching pair: `camellia-dark` in dark mode,
`camellia-light` in light mode.

## 2. Design

- **Configuration.** `background.wallpaper` is replaced by
  `background.wallpaper_dark` and `background.wallpaper_light` (a name from
  the index, or `""` for the solid desktop colour). `scaling` stays one
  setting for both modes. A leftover `wallpaper` in a saved override is
  ignored: nothing in the stack rejects an unknown key, and honouring it
  would let a stale value shadow the new per-mode choices forever.
- **The mode comes from the theme, not the configuration.** `camellia_bg`
  adds a second hanging get, `camellia.settings.Theme.Watch`, and reads
  `chrome.is_dark` -- the same bit every libcosmic client restyles by, so the
  wallpaper and the theme cannot disagree about which mode is active. `Theme`
  is already offered to `#shell` (G3); only `camellia_bg`'s manifest `use`
  is new. No protocol changes.
- **The picture is rebuilt when the chosen name changes.** The layer
  resolves `wallpaper_for(is_dark)` from the config, and rebuilds only when
  that name, the scaling or the view size changes. So a theme change within
  the same mode (a new accent, say) costs nothing, and a mode change whose
  two choices are the same wallpaper costs nothing either.
- **No flash at start-up.** Until the first theme snapshot arrives the mode
  is unknown and nothing is drawn, so a light session never shows the dark
  wallpaper for a frame. If `Theme` is unrouted the mode falls back to dark,
  with one warning.
- **Settings.** The Wallpaper section shows two choosers, "Dark mode" and
  "Light mode", each the existing thumbnail row with its own selection
  writing its own key. Both reset with the Appearance page.

## 3. Tests

- `camellia_wallpapers`: the section reads both keys; `wallpaper_for`
  picks by mode; an empty choice is the solid colour; a document with only
  the old `wallpaper` key yields no wallpaper rather than an error.
- The settings app's bijection test covers both keys, and the page-reset test
  pins both defaults.

## 4. FEMU acceptance

1. Dark mode shows `camellia-dark`; switch to light in Settings: the
   wallpaper becomes `camellia-light` together with the theme.
2. In Settings > Appearance > Wallpaper choose a different light-mode
   wallpaper: it changes only while in light mode; dark mode keeps its own.
3. Restart the session in light mode: the light wallpaper shows from the
   first frame, with no dark flash.
