# camellia_settings

The settings provider: the one place Camellia's configuration and theme live,
served to every consumer over `camellia.settings` by hanging get.

It is a small session component with no UI. The window manager reads its
configuration from it, every libcosmic application reads its theme from it,
the panel and applets restyle from it, and the Settings application writes to
it. Nothing else holds configuration state.

## What it serves

`fidl/camellia.settings/settings.fidl` defines four protocols.

| Protocol | Who gets it | What it does |
|---|---|---|
| `Config` | the window manager | `Watch()` -- the effective configuration document, as RON. Hanging get: the first call answers immediately, later calls block until the document changes. |
| `ConfigManager` | the Settings application (via the window manager's `privileged` collection), `settings-ctl` | `Set(fragment)` deep-merges a RON fragment over the stored overrides; `Reset()` drops every override. |
| `Theme` | the window manager, every application, the panel and applets | `Watch()` -- the active theme: the built `cosmic_theme::Theme` as RON (for libcosmic), a typed `Chrome` table (for the window manager's decorations), the effective `ThemeBuilder`, and the selected theme names. |
| `ThemeManager` | the Settings application, `settings-ctl` | List themes; select a dark and a light theme; switch mode; customise the selected builder per mode; import a `ThemeBuilder` file; set the shadow, the desktop colour and the bar-menu gap. |

### Configuration

The configuration is one RON document. `data/defaults.ron` is compiled in and
is the complete set of defaults; a user's changes are stored as a separate
overrides document and **merged over** the defaults at every read, struct by
struct. A key nobody set is therefore always the packaged default, and a new
packaged default reaches a device that already has settings.

Sequences (`shell_surface`, `apps`, `dock.favorites`) and the `keybindings`
map are replaced whole rather than merged.

The keys, by section: `mod_key`; `scale` (factor, content mode -- read at
session start only; the packaged factor is 1.35); `layout` (tiling gaps, live resize, detach hidden
windows); `theme` (chrome metrics and the colours the theme half overlays);
`animations` (packaged `duration_scale` 2.0, slowed for FEMU's ~11 Hz frame
signal); `input` (pointer feel, and `layouts`: the installed keyboard
layouts in cycle order, `["us", "gr"]` packaged -- `Mod+Shift+Space`
cycles, the last choice is remembered by the window manager); `background` (the wallpaper and its fit --
read by the `camellia_bg` shell surface, not the window manager; the packaged
default is `camellia-dark`, one of the two Camellia wallpapers);
`shell_surface` (the panel, the wallpaper layer, and any other shell surface
the window manager launches); `workspaces`;
`dock` (E3: `enabled`, `position` bottom/left/right, `autohide`
never/always/dodge, `icon_size`, `margin`, `radius`, `opacity`, colours; the window
manager synthesises the dock's shell surface from this section, so it has
no `shell_surface` entry); `launcher` (E4: `enabled`, `width`, `height`,
`radius`, colours -- synthesised the same way, as a centred toggleable
overlay surface); `panel` (`opacity`, the bar's WM-painted background over
the wallpaper); `keybindings`, `tiling_keybindings`, and
`floating_keybindings` (directional focus and swap use arrow keys in tiling
mode; floating mode uses `Mod+Left`/`Mod+Right` for snap; shared bindings hold
`Mod+1..9` / `Mod+Shift+1..9` for workspaces).

### The app library (E4)

A second document, `data/apps.ron`, served as `camellia.settings.Library`
(unprivileged, hanging get) with `LibraryManager` (privileged) exactly
like the configuration: compiled-in defaults under per-user overrides in
`/data/library.ron`, fragments merged, lists replaced whole. It is the one
list of applications the desktop can start -- `id` (reverse-DNS
`org.camelliadesktop.<Name>`, what the window manager reports as a window's
`app_id`), `name`, `icon` (a bundled icon name), `url` (a component URL, or a
`camellia:` verb such as `camellia:settings` or `camellia:store`), `keywords`,
`hidden` -- and the `favorites` the dock shows. The schema is
`camellia_apps::Library`.
`settings-ctl library set '(favorites: ["org.camelliadesktop.Files"])'` edits it.

### Theme

The theme model is COSMIC's: a **dark** selection and a **light** selection,
and a **mode** that says which is active. A selection names a
`cosmic_theme::ThemeBuilder` -- one of the two bundled files in
`data/themes/`, `camellia-dark` and `camellia-light` (the defaults, C11:
macOS's untinted neutrals with Curvy's greens as the accent, pill controls,
10 px corners, a 1 px focus ring), libcosmic's own `cosmic-dark` /
`cosmic-light`, or an imported file. Nothing else is bundled (the operator's
choice, 2026-10-25). The provider builds the active theme
once, here, and publishes the result; consumers never build.

Each mode can carry **customisations** over its selected builder: accent,
application and container backgrounds, text tint, window hint, corner radii,
spacing, gaps, ring width. They accumulate one field at a time, are cleared
when a different theme is selected for that mode, and are what the Settings
application's Appearance page writes.

The `Chrome` table is derived from the built theme for the window manager:
accent, focused and muted ring colours, ring width, header colours, desktop
colour, window and popup radii, tiling gaps, the hover chip, plus Camellia's
own extensions that cosmic-theme has no word for -- the drop shadow, the
desktop colour and the gap between a bar and its menus.

## Storage

Everything persists under the component's `/data`:

- `config.ron` -- the overrides document.
- `theme.ron` -- the two selections, the mode, the extensions, each mode's
  customisations, and imported builders verbatim.

Delete both to return to the packaged defaults, or use `ConfigManager.Reset`
and `ThemeManager.ResetCustomizations`.

## Changing settings

From the desktop: the Settings application (`camellia_settings_app`), opened
from the panel's system menu.

From the host: `settings-ctl` (see `camellia_settings_ctl/README.md`), for
example

```sh
settings-ctl theme select-dark cosmic-dark  # ids, not the names Settings shows
settings-ctl config set '(workspaces: (count: 6))'
```

## Source

- `src/main.rs` -- the component: serves the four protocols, tracks each
  connection's last-seen generation for the hanging gets, persists.
- `src/store.rs` -- the configuration store: defaults, overrides, the deep
  merge and the RON emitter.
- `src/theme.rs` -- the theme model: selections, mode, bundled and imported
  builders, per-mode `BuilderPatch` customisations, the `Chrome` derivation.
- `data/defaults.ron`, `data/themes/*.ron`.

## Tests

```sh
fx test camellia_settings_tests
```
