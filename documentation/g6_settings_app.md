# G6 -- `camellia_settings_app`: the Settings application

**Status:** DONE -- built, unit-tested and QA'd on FEMU 2026-09-13 (§8). Depends on G3 (the `camellia.settings`
provider and both managers), E0 (`WindowManager`), E1/E2 (the panel and its
system menu), A8 (popups, so the system menu can have a button), C9 (a
libcosmic window rounds itself). All done.

## 0. Facts (verified in source)

1. **The provider already has the whole write surface, bar one thing.**
   `ConfigManager.Set(fragment)` deep-merges a RON fragment over the stored
   overrides and `Reset()` drops them; `ThemeManager` lists, selects (per
   mode), sets the mode, imports a `ThemeBuilder`, and sets the three
   Camellia extensions (shadow, bar-menu gap, desktop colour)
   (`fidl/camellia.settings/settings.fidl:52-72, 170-215`). What it cannot do
   is change **one field** of the active builder -- accent, backgrounds, corner
   style, density, gaps, window hint -- which is what cosmic-settings'
   Appearance page is mostly made of.
2. **cosmic-theme already has the presets cosmic-settings offers.**
   `Roundness { Round, SlightlyRound, Square } <-> CornerRadii`
   (`cosmic-theme/src/model/corner.rs:34-70`) and `Density <-> Spacing`
   (`spacing.rs:58`); the accent swatches are the palette's own
   `accent_blue/indigo/purple/pink/red/orange/yellow/green/warm_grey`
   (`cosmic_palette.rs`). A builder field is `Option<Srgb>` for accent,
   `bg_color`, `primary_container_bg`, `text_tint`, `window_hint`; `gaps`,
   `active_hint` are plain (`theme.rs:848-907`). So "customise" is a RON
   fragment over the builder, exactly the shape `ConfigManager.Set` already
   merges over `defaults.ron` (`camellia_settings/src/store.rs`).
3. **Privilege is routing.** The managers are offered to `#camellia_wm` and
   `#camellia_settings_ctl` only (`camellia_session.cml:167-194`); every app
   launched through `element_manager` lives in one `#elements` collection, so
   offering the managers there would hand them to every app. The WM already
   owns a collection with its own offer set -- `#shell` (E1) -- and already
   launches a child into it, calls its `ViewProvider.CreateView2` with a token
   pair it mints, and embeds the view (`camellia_wm/src/shell.rs:220-290`).
   `create_toplevel` (`wm.rs:5217`) is the other half: given a
   `viewport_creation_token` it makes an ordinary **window** (`create_child_tile`
   + model insert + placement). A WM-launched window is those two halves
   joined.
4. **The panel already has the button.** `menu::Action::SystemSettings` is a
   row in the system menu's root page (`camellia_panel/src/menu.rs:95`), and the
   panel holds the privileged `camellia.window.WindowManager` (E1: offered to
   `#shell`). It has nowhere to send the press.
5. **libcosmic has the widgets.** `nav_bar` (the left category list, the
   `Core` nav model `cosmic::app` drives for free), `settings::section` /
   `settings::item` (cosmic-settings' rows), `color_picker`, `dropdown`,
   `toggler`, `slider`, `spin_button`, `text_input`, `segmented_button`.
   `nav_bar` needs the `multi-window`-agnostic `Core::nav_bar_active` path,
   which the gallery already exercises.
6. **Recording a chord is unsafe.** The WM's interposer consumes every `Mod`
   chord before any client sees it (A11/C6a §14): pressing `Mod+Q` to record
   it closes the settings window. A binding editor must compose a chord, not
   capture one.
7. **Some config keys are startup-only** -- `scale.factor` / `content_mode`
   (G1 §13) -- and `shell_surface` entries relaunch on change (E1). The app
   must say so beside the control rather than pretend they are live.

## 1. Goals and non-goals

**Goals.** A privileged, COSMIC-styled Settings application, launched from
the panel's system menu, with a nav bar of categories and cosmic-settings'
page shapes. Every key of `defaults.ron` is reachable. Appearance offers what
cosmic-settings' Appearance offers where the provider can honour it: mode,
accent (palette swatches + custom), application and container backgrounds,
interface text tint, window hint, corner style, density, plus the bundled
theme list per mode and Camellia's extensions (shadow, desktop colour,
bar-menu gap). Import is present and **greyed out** (no file picker on
Fuchsia yet -- fact 5 of `LIBCOSMIC_APPS_PLAN.md` Step 5).

**Non-goals.** Export; an auto (time-of-day) mode; icon-theme and font
selection (K2 §4a: per-app font choice is its own task); a file picker;
wallpaper (G5); editing the dock's contents beyond a URL list; a Displays
page beyond G1's two keys. Cosmic-settings' many other pages (network, sound,
users...) have no platform behind them here and are not stubbed.

## 2. Architecture

```
panel: System Settings ──WindowManager.OpenSettings()──> camellia_wm
                                                              │ create_child(#privileged)
                                                              │ ViewProvider.CreateView2(view token)
                                                              │ create_child_tile(viewport token)   -> an ordinary CSD window
                                                              v
                                              camellia_settings_app  (libcosmic, nav_bar + pages)
                                                 │ ConfigManager.Set / Reset        (Desktop, Input, Display, Keyboard, most of Appearance)
                                                 │ ThemeManager.Select*/SetMode/    (Appearance)
                                                 │   Customize/ResetCustomizations/SetShadow/SetDesktopBackground/SetBarMenuGap
                                                 │ Config.Watch / Theme.Watch       (the pages show live state; another writer is reflected)
                                                 v
                                              camellia_settings (provider)  ──hanging gets──>  WM, panel, every libcosmic client
```

### 2.1 Launch: a WM-owned privileged collection

`camellia_wm.cml` gains a second collection, `privileged`, offered the same
set as `#shell` **plus** `camellia.settings.ConfigManager` and
`ThemeManager` (the session routes them to `#camellia_wm` for this purpose;
the WM itself never calls them). `WindowManager` gains

```fidl
/// Open the Settings application, or activate it if it is already open.
/// Privileged: only a shell component can ask.
strict OpenSettings() -> () error OpenSettingsError;   // LAUNCH_FAILED
```

`wm.rs::open_settings`: if a settings tile exists, `focus_tile_by_id`
(raise + focus, un-minimise); else `create_child` in `#privileged` from the
packaged URL, connect `ViewProvider`, mint a `ViewCreationTokenPair`, call
`CreateView2` with the view half (the `shell.rs` sequence) and hand the
viewport half to `create_child_tile` with a `Settings` title and default
decorations; the app declares CSD through `WindowSelf.SetDecorations` as every
libcosmic window does. The tile is tracked in `settings_tile: Option<TileId>`
and cleared when the tile is dismissed; the child is destroyed when its window
closes, so the app is a plain process that exits on close.

**Not chosen:** a static session child that presents itself (no in-desktop
launch, and the runtime has no self-present path); offering the managers to
`#elements` (no boundary). A generic `LaunchPrivileged(url)` was considered
and rejected: the set of privileged apps is a build-time fact and one verb
per app is what keeps "who may hold the managers" readable in one `.cml`.

### 2.2 Theme customisation: per-mode builder overrides

The one provider addition. `ThemeManager` gains

```fidl
/// Merge a `ThemeBuilder` RON fragment over the selected builder for `mode`
/// (dark or light): every key present replaces the builder's, keys absent
/// are left alone. Persisted; selecting a different theme for that mode
/// clears it (cosmic-settings' behaviour). Rebuilt and published like a
/// selection.
strict Customize(resource struct { prefer_dark bool; fragment fuchsia.mem.Buffer; })
    -> () error CustomizeError;          // INVALID (not RON / does not build)
strict ResetCustomizations(struct { prefer_dark bool; }) -> ();
```

and `ThemeSnapshot` gains `5: builder fuchsia.mem.Buffer` -- the **effective**
builder RON for the active mode (selected + overrides), so the app can show
the current accent, backgrounds and corner style without deriving them back
out of the built `Theme`, and `6: customized bool`. The store keeps
`customize_dark.ron` / `customize_light.ron` beside `theme.ron`;
`theme.rs::State` gains the two fragments and `builder_for(mode)` merges via
`store::deep_merge` (the same function the config half uses -- a `ron::Value`
struct merge), then `build()`s. A fragment that does not build is refused
(`INVALID`) and nothing changes, which is the same validation `Import` does.

Corner style and density are written as their whole `corner_radii` /
`spacing` structs from `Roundness::into()` / `Density::into()`, so the
provider needs no knowledge of presets and the app can read the preset back
by the reverse `From` impls cosmic-theme ships.

### 2.3 The application

`camellia_settings_app/` (`org.camelliadesktop.Settings`), an ordinary
`cosmic::app::Application` with a `nav_bar` model; `Settings` in the header;
`exit_on_close(true)`. Pages, in nav order, each a `settings::section` list in
cosmic-settings' idiom (label left, control right, description under):

- **Appearance** -- Mode & colours (Dark / Light segmented; the per-mode theme
  dropdown from `ListThemes`; accent swatches from the effective builder's
  palette + a `color_picker` for custom; application background,
  container background, interface text, window hint each as Auto/Custom
  toggle + colour); Style (corner style Round / Slightly round / Square;
  density Compact / Standard / Spacious; gaps outer/inner; active hint width);
  Window chrome (title bar height, control sizes/insets, floating border,
  grab margin, hover hysteresis, title font size -- the `[theme]` metric
  keys); Shadows (margin, offset, focused/unfocused opacity, colour);
  Desktop background colour; Bar-menu gap; Animations (enabled, duration
  scale); Theme file: **Import** (disabled, tooltip "File import is not
  available yet") and **Reset customisations** per mode.
- **Desktop** -- Workspaces count; layout (tiling gaps live in Appearance
  since they are theme values; here `live_resize`, `detach_parked`); Panel
  (the `shell_surface` list: anchor, size, exclusive zone, margin; add/remove
  a surface by URL); Dock contents (URL list).
- **Input** -- Mod key (dropdown of the WM's known names); pointer resampling
  on/off, resample offset, max extrapolation; mod-drag on/off, resize button;
  double-click time and slop, drag slop.
- **Display** -- scale factor (slider 1.0-3.0 in 0.05 steps), content mode
  (none / flatland); both labelled "applies at next session start".
- **Keyboard** -- the structured binding editor: one row per binding with
  modifier toggles (Mod, Shift, Ctrl, Alt), a key dropdown (letters, digits,
  arrows, Space, Tab, Enter, Escape, F1-F12), an action dropdown over the
  WM's action list with a parameter field for `workspace:N`,
  `move_to_workspace:N` and `launch:URL`; add / remove rows; a duplicate chord
  is flagged inline and refused on apply. Applying writes the **whole**
  `keybindings` map (it is a `MAP_PATHS` entry, replaced not merged) --
  fact 6 is why there is no "press a key" button.

**Write model.** Config pages write through `ConfigManager.Set` with a
minimal fragment per control on change (a toggle is one round trip), so the
desktop follows the control live where the WM reloads live; Keyboard and the
list editors (panel, dock) have an explicit Apply, because a half-edited row
is not a state anyone wants published. Every page also `Watch`es, so a change
made by `settings-ctl` or another writer is reflected. Theme pages call the
manager verbs directly. **Reset to defaults** on each page issues a fragment
of that page's keys at their `defaults.ron` values (a page-scoped reset;
`ConfigManager.Reset` is global and lives under Appearance > Theme file as
"Reset everything", with a confirmation dialog).

**Executor boundary.** FIDL runs on the runtime's fasync worker, iced on
tokio (E2a's rule): the app talks to the managers through a small
`settings_client` module -- `Task::perform` over a `oneshot` per call, and a
`Subscription` over an `mpsc` for the two watchers -- the shape
`winit_fuchsia_runtime::theme` and the panel's workspace watcher already use.

**Validation.** The typed shape of every key is `camellia_wm::AppConfig`; the
app does not depend on the WM crate (it would drag Flatland in). It carries
its own `schema.rs`: key path, type, range, unit, "live / restart" flag, and
the page it belongs to -- one table the pages render from, tested against the
packaged `defaults.ron` (every key in the file has a schema row and vice
versa), so a new WM key fails a unit test rather than silently missing from
the UI.

### 2.4 The panel

`Action::SystemSettings` -> `WindowManager.OpenSettings()` on the fasync
worker, then dismiss the menu (the same path as launching an app). One arm.

## 3. Security

The app is the only child of `#privileged`; the managers reach nothing else.
`OpenSettings` is on `WindowManager`, offered to `#shell` and `#privileged`
only. `Customize` validates by building; `Set` validates by parsing; neither
can put the provider into a state it cannot serve (G3 §2.1's invariant).

## 4. Performance

Nothing on a hot path. A control change is one FIDL round trip and one
provider republish; the WM's `reapply_config` and every client's restyle are
G3's existing costs. The app is a standing window like any other and idles at
0 presents/s (no animation on any page).

## 5. Build plan

1. FIDL: `WindowManager.OpenSettings`, `ThemeManager.Customize` /
   `ResetCustomizations`, `ThemeSnapshot.builder` / `customized`.
2. Provider: per-mode override fragments, merge + build + validate, persist;
   `settings-ctl theme customize <dark|light> <file>` / `reset-custom` for the
   command line; tests.
3. WM: `#privileged` collection + `.cml` offers, `open_settings`, the settings
   tile bookkeeping; session `.cml` routes the managers to `#camellia_wm`.
4. Panel: the one arm.
5. App: skeleton (nav bar, five pages, `settings_client`, `schema.rs` +
   its defaults test), then Appearance, Keyboard, Desktop, Input, Display.
6. Docs: `LIBCOSMIC_APPS_PLAN.md` gains the app; ROADMAP_WM G6; README.

## 6. Tests

- Provider: a fragment merges over the selected builder and builds; an
  invalid one is refused and leaves the state; selecting another theme clears
  the override; the snapshot's `builder` is the merged one; `customized`
  flips.
- App `schema.rs`: bijection with `defaults.ron`; each row's range accepts the
  default; the keybinding composer round-trips every chord in the packaged
  map; duplicate chords are detected; page-reset fragments parse.
- WM: `open_settings` twice yields one tile (unit-testable through the
  existing fake-Flatland test harness's model layer); B8 unchanged.

## 7. Manual QA (FEMU)

1. Panel > System Settings opens the app as a CSD window; pressing it again
   raises the same window. Close it; reopen.
2. Appearance: switch Dark/Light; pick a theme per mode; click an accent
   swatch -- the ring, header glyphs and every libcosmic app recolour live;
   pick a custom accent; toggle window hint; Round / Slightly round / Square
   changes the WM's corners and every client's; density changes the app's own
   spacing; reset customisations returns to the bundled theme.
3. Shadows / desktop colour / bar gap: live.
4. Keyboard: change `Mod+Q` to `Mod+W`, apply, verify; duplicate refused.
5. Desktop: workspaces 4 -> 6; panel size 36 -> 40 (relaunches); dock URL.
6. Input: double-click time; Display: scale (restart note shown).
7. `settings-ctl config show` reflects every change; Import is disabled.

## 8. Close-out (2026-09-13, QA'd on FEMU by the operator)

**Acceptance met.** The panel's System Settings opens the app as a 900x900
CSD window and raises it when already open; every change lands live
(accent, theme, mode, corner style, density, shadows, desktop colour, menu
gap, workspaces, animations, double-click speed, a rebound chord) and
`settings-ctl` reflects it; a page reset and the confirmed reset-all work;
Import is disabled. All four suites green: 40 new unit tests in the app
(schema bijection with `defaults.ron`, the keybinding round-trip of the
packaged map, the slot catalogue, theme fragments, page resets) and the
provider's patch tests.

**What shipped, against the design.**

- §2.1 exactly: `#privileged`, `WindowManager.OpenSettings`,
  `camellia_wm/src/privileged.rs` (E1's launch joined to A8's
  `create_child_tile`), the panel's one arm.
- §2.2 as a **typed** patch rather than a `ron::Value` merge:
  `theme.rs::BuilderPatch`, one optional field per customisable builder
  field with a present / `None` / `Some` deserializer, accumulating across
  calls; `ThemeSnapshot` also gained `dark_name` / `light_name` so both
  selections show whichever mode is active.
- A generic FIDL bridge for iced apps, `winit_fuchsia_runtime::shell::
  run_on_worker` (a `Send` closure builds the non-`Send` future on the
  worker; only the `oneshot` answer crosses), which is E2a's rule made
  reusable and what any future settings-like client will use.

**The operator's pass reshaped the pages, on purpose (2026-09-13):**

1. **Opinionated, not exhaustive.** Desktop folded into Appearance
   (workspaces, live resize, detach hidden windows); the panel and dock
   list editors removed (configuration, not settings, for now); the chrome
   metrics, the pointer feel and the D7 resampler tuning **hidden** -- they
   are sensible defaults measured or tuned once, and a slider for
   `resample_offset_us` is a trap, not a setting. The schema keeps them in a
   `HIDDEN` list so the bijection test still accounts for every key and
   `settings-ctl config set` still reaches them.
2. **Input is three rows**: modifier key moved to Keyboard, grab mode
   described as it works (Mod+G, left drag moves, right drag resizes),
   double-click speed as a three-stop slider (Faster / Standard / Slower).
3. **Keyboard is a fixed catalogue, not a list editor.** Every action is a
   labelled slot -- the two workspace actions once per workspace -- in two
   groups (Workspace navigation, Window manager shortcuts), and only the
   chord is edited under its label. No action dropdown, no add or remove; an
   unbound slot offers Bind. The `launch:` action left the editor and the
   `Mod+Enter` hello-world binding left `defaults.ron`. Nav order is
   Appearance > Display > Input > Keyboard.
4. Dark mode is a toggle; "Automatic" placeholders; `display-symbolic` for
   the Display icon (the first name was not in the packaged set and rendered
   as nothing -- an icon name is not checked anywhere).

**Two things found in the pass worth keeping:**

- **A capability a client never needed is not routed to it** (G1 §13's
  lesson, met again): the app's 900x900 request was silently a 640x480
  window because neither its manifest nor `#privileged` carried
  `WindowGeometryRegistry`. The fallback size is legitimate, so nothing
  warned.
- `float_literal_f32_fallback` is a warning today and a hard error in a
  future toolchain; `0.01_f32` on every slider step.

**Colour picker (same day, after the pass):** every colour row now opens
libcosmic's own `ColorPickerModel` / `ColorPicker` in the **context
drawer**, cosmic-settings' arrangement -- one model per colour
(`PickerKey`, seven of them), the swatch `picker_button` in the row, the
drawer's builder routed through `Message::ActivePicker` because it takes a
plain `fn` and cannot capture which picker is open. Apply commits
(`Customize` / `SetShadow` / `SetDesktopBackground`), Cancel discards, the
picker's reset is labelled per colour (Automatic / Black / Follow theme).
One thing to remember: **the widget sends `ActionFinished` on every
mouse-up in the gradient and its model treats that as apply-and-close**, so
the first version closed the drawer on the first click; the app swallows
that event and lets only the Apply button commit. Models are re-seeded from
each published snapshot unless mid-edit, so a `settings-ctl` change shows on
the swatch.

**Deliberately not done:** Import (no file picker); auto mode; a B8
scenario (the app is a mouse-driven window).
