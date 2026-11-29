# G3a: the theme feed is the only one

Status: **done** (2026-11-08). Follows G3
(documentation/g3_settings_and_theming.md).

## 1. The bug

With the session in the light mode, a freshly launched Text Editor drew
dark, with a cyan accent, while the panel and Files were light. Camellia's
themes have a green accent (`#4fbf97`); dark with cyan is COSMIC's stock
dark (`cosmic_theme::Theme::dark_default`). Reproduced on FEMU: the editor's
log shows it received the served theme (`G3: theme "camellia-light" ...
light`), and it still drew COSMIC's dark.

## 2. Causes

1. **cosmic-config's theme feeds are live on Fuchsia** (the cause).
   libcosmic subscribes to cosmic-config for the toolkit config, the theme
   and the theme mode. G3 left them in place as dead, and they were, until
   S3.1 and S3.6 gave Files and the Text Editor `XDG_CONFIG_HOME=/data/config`.
   Now `Config::new` succeeds in the app's own `/data`, and each subscription
   sends what it finds on start. In an empty `/data` that is the defaults: the
   mode is dark, and the theme is COSMIC's stock dark.
   `SystemThemeModeChange` and then `SystemThemeChange` put them over the
   served theme. The toolkit feed similarly resets the fonts the runtime
   wrote into `COSMIC_TK` (K4c). Whether an app is hit depends on timing
   (Files came up light in the same test), so this is a race, not a
   per-app setting.
2. **A late first theme was lost** (latent; found reading the code). The
   runtime waits 3 s for the first `Theme.Watch`. On a timeout it dropped
   that call and sent a second. The provider then either answered the
   dropped call (nobody listening) and held the second until the next change,
   or refused it as a second pending call. Even a late theme that arrived would
   not have been applied: the fallback was `Theme::dark()`, which is not a
   *system* theme, and libcosmic applies a system theme change only over a
   system theme.
3. **The editor's syntax theme does not follow a live switch.** cosmic-edit
   picks "COSMIC Dark" or "COSMIC Light" again only on its own cosmic-config
   mode subscription, which nothing writes here. After a live switch, the
   text area kept the previous mode's colours (the gutter and the current
   line's highlight).

## 3. Design

- **One feed.** libcosmic (`app/cosmic.rs`) skips the three cosmic-config
  subscriptions while `theme::fuchsia::is_active()`, that is, whenever the
  runtime has installed the Camellia source. Without a source (an app with no
  `camellia.settings.Theme` route) they stay as upstream has them.
- **The first `Watch` is kept to its answer** (`winit_fuchsia_runtime`
  `theme::start_with`): on a timeout the pump awaits that same call before
  sending the next. There is only ever one pending call.
- **The fallback is a system theme.** `theme::fuchsia::system_or_pending()`
  answers `system_dark`/`system_light`/`system_preference` with COSMIC's
  stock dark, typed as a system theme, while a source is installed and has
  not yet answered. It draws exactly what `Theme::dark()` drew, and the
  served theme replaces it when it comes.
- **cosmic-edit** implements `Application::system_theme_update` on Fuchsia as
  `update_config()`: the tabs choose their syntax theme again, and the app
  theme is set again from the (new) system theme.

Nothing changes outside the libcosmic fork, the runtime and the cosmic-edit
fork; no FIDL.

## 4. Tests

- Unit (`winit_fuchsia_runtime_tests`):
  `theme::a_late_first_theme_still_arrives_and_replaces_the_fallback`. The
  provider answers the first call after the bound. The fallback is a dark
  system theme, the late answer is delivered, and the next `Watch` is sent
  only after it.
- T3 `edit_light_on_launch`: light mode, then launch the editor. The crop
  (menu, tab, the first line's gutter and highlight) is light.
- T3 `edit_follows_a_mode_switch`: the editor running in dark, then a switch
  to light. Same crop, light.

## 5. Close-out (2026-11-08)

- Reproduced on FEMU before the fix: the editor drew in COSMIC's dark with
  its cyan accent, though its log showed camellia-light received. After the
  fix: a cold launch in the light mode draws camellia-light (green accent),
  and a live switch to dark restyles both the chrome and the syntax colours.
- **A second bug, fixed by the same change.** The `CosmicTk` feed reset the
  toolkit fonts as well. Files, the Text Editor and the file picker (the apps
  with `XDG_CONFIG_HOME`) drew their interface in libcosmic's Open Sans, not
  Camellia's IBM Plex Sans Medium (C24/K6). Their 22 goldens had pinned that.
  Every diff was reviewed side by side: the glyphs change, and the layout and
  content do not. They were re-captured.
- Results: unit tests 49/49 packages (`winit_fuchsia_runtime_tests`
  includes the new case); the two new scenarios twice with zero difference;
  `sync-submodules.sh --verify-only` OK for libcosmic and cosmic_edit.
- Full golden suite after re-capture: GREEN, 76 scenarios.
- Not done: a run proving the new unit test fails against the old runtime.
  By construction, the old code dropped the first call, so the test's wait for
  the late answer would time out.
