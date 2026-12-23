# camellia_settings_app

The Settings application: a COSMIC-style libcosmic app for changing
Camellia's theme and configuration from the desktop.

Open it from the panel's system menu (**System Settings**). The window manager
launches it and presents it as an ordinary window; opening it again raises the
window that is already there.

## Pages

A navigation bar on the left, sections of rows on the right. Every change is
applied as it is made unless the row says otherwise.

**Appearance**
- Mode and theme: Light / Dark preview cards, per-mode dark and light theme
  selectors (both shown whichever mode is active).
- Colours: accent swatches from the theme's palette, and colour pickers for a
  custom accent, application and container backgrounds, interface text tint,
  and window hint (each with **Auto** to return to the theme's derivation).
- Interface: corner style (Round / Slightly round / Square), interface density
  (Compact / Standard / Spacious), tiling gaps, focus ring width, and
  **Reset to theme**.
- Shadows: size, offset, strength when focused and unfocused, and colour.

**Wallpaper & Desktop**
- Wallpaper: a "None" chip in the desktop colour and split Light/Dark preview
  cards for each bundled wallpaper (Camellia Strips dark/light default first),
  plus fit mode (zoom / fit / stretch) and solid desktop colour.
- Desktop: number of workspaces, live resize, detach hidden windows, and
  animations (on/off and speed).

**Dock & Panel** -- dock position cards (bottom / left / right), auto-hide,
size and appearance, plus panel height, gap, and applet ordering.

**Display** -- desktop scale presets and how non-scaling clients are shown.

**Fonts** (K4c / K4d) -- interface and monospace font selectors, live preview
card, star-sorted font browser, and installed user fonts with live removal.

**Input** -- grab mode (`Mod+G`) and double-click speed.

**Keyboard** -- modifier key, ordered keyboard layouts (`Mod+Shift+Space`
cycles), and the 5-group per-mode shortcut editor (*Tiling mode*, *Floating
mode*, *Window management*, *Workspaces* with generic `1–9` workspace rows,
and *System & launcher*). Chords are composed from modifier toggles and a key;
duplicate conflicts within active modes are flagged.

**Region & Language** (G8b) -- the account's languages in order (the first
also sets the formats), and the login screen's language (administrators).

**Date & Time** (G8b) -- the time zone (administrators) and the 24-hour clock.
Languages and zones are picked in a searchable drawer (`src/chooser.rs`).

Every page is translated (`i18n/`, `camellia_l10n/README.md`).

**Accounts** -- user accounts, passphrases, recovery keys, and admin actions.

**Apps** -- installed applications, default file-type associations, and
permissions.

## How it works

- Configuration changes are `ConfigManager.Set` fragments naming one key
  (or, for the keyboard page, the whole `keybindings` map). Theme changes go
  through `ThemeManager`: selection, mode, per-mode builder customisations,
  shadow, desktop colour, menu gap.
- The pages watch `Config` and `Theme`, so a change made elsewhere (for
  instance with `settings-ctl`) shows immediately.
- FIDL runs on the runtime's `fuchsia_async` worker; the app hands it a job
  and receives the answer over a channel (`client.rs`).
- Privilege is routing: the window manager launches this app into its own
  `privileged` collection, the only place `ConfigManager` and `ThemeManager`
  are offered. No application launched any other way can reach them.

## Source

- `src/main.rs` -- the application: state, messages, the navigation model,
  the colour pickers and the context drawer.
- `src/pages.rs` + `src/*_page.rs` -- the nine settings pages (appearance,
  wallpaper & desktop, dock & panel, display, fonts, input, keyboard, accounts,
  apps) and shared row helpers (`page_common.rs`).
- `src/schema.rs` -- every configuration key the pages expose: type, range,
  unit, page and section. A unit test checks it against the provider's
  `defaults.ron` in both directions, so a new key cannot go missing from the
  UI unnoticed; keys kept out of the UI on purpose are listed there too.
- `src/keybindings.rs` -- the keyboard model: actions, groups, slots, chord
  parsing and composition, the fragment written back.
- `src/theme_edit.rs` -- the theme model: palette swatches, colour fields,
  the corner-style and density presets, the customisation fragments.
- `src/client.rs` -- the FIDL bridge and the watch subscriptions.

## Tests

```sh
fx test camellia_settings_app_tests
```
