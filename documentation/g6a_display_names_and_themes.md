# G6a — Display names in Settings; Cupertino and Goblin themes

Status: **design + build 2026-09-27; FEMU pass pending.** Extends G6
(`g6_settings_app.md`) and G3's bundled themes.

## 1. Display names

The Settings app showed stored values verbatim: theme dropdowns listed
`camellia-dark`, and enum rows listed `bottom`, `dodge`, `zoom`, `LEFTALT`.
The stored values stay exactly as they are (they are the configuration's
vocabulary, and `settings-ctl` and every reader use them); only what is
**shown** changes.

- `labels.rs` (pure): `theme_label(name)` and `option_label(value)`. Each has
  a table of the names Camellia ships, where a brand or a word needs more than
  capitalisation (`COSMIC Dark`, `Rosé Pine`, `Left Super`,
  `Stretched by the compositor`), and a fallback that title-cases the words of
  any other name (`my-theme` -> `My Theme`), so an imported theme or a future
  option still reads as words.
- The theme dropdowns and every `Kind::Enum` row map their options through
  it; selection is still by index, so what is written is unchanged.

## 2. New bundled themes

Four more `ThemeBuilder` documents over the stock cosmic palettes, in
`camellia_settings/data/themes/`, with round corners (cosmic's default) and
libcosmic's standard spacing, gaps and ring:

| Theme | App surface | Container | Accent | After |
|---|---|---|---|---|
| Cupertino Dark | `#1e1e1e` | `#2c2c2e` | `#0a84ff` | macOS's dark system palette |
| Cupertino Light | `#f5f5f7` | `#ffffff` | `#007aff` | macOS's light system palette |
| Goblin Dark | `#222226` | `#2e2e32` | `#3584e4` | GNOME's Adwaita dark |
| Goblin Light | `#fafafb` | `#ebebed` | `#3584e4` | GNOME's Adwaita light |

The neutral and text tints are colourless, as both platforms' greys are.
They are palettes *after* those systems, named for Camellia; nothing of
either platform is included.

## 3. Tests

`labels.rs`: every bundled theme and every enum option in the schema has a
label that is not its raw value; the fallback title-cases hyphenated and
underscored names. The provider's bundled-theme test counts eleven themes,
and every bundled builder builds.

## 4. FEMU acceptance

1. Settings > Appearance: both theme dropdowns show `Camellia Dark`,
   `COSMIC Dark`, `Cupertino Dark`, `Goblin Dark`, ... Selecting one applies
   it.
2. Dock & Panel: Position shows `Bottom / Left / Right`, Auto-hide
   `Never / Always / Dodge windows`; Appearance: Wallpaper fit
   `Zoom / Fit / Stretch`; Keyboard: Modifier key `Left Alt` ...; Display:
   `Crisp (1:1)` / `Stretched by the compositor`. Choosing one still works.
3. Each new theme applies: Cupertino and Goblin, light and dark.
