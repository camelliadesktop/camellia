# camellia_clock_applet

The panel's clock (F2, A20a, N4): an ordinary libcosmic application in its own
component. It is a static child of the panel, which embeds its view in the
bar's clock slot. The applet has no idea it is inside a panel: it serves
`ViewProvider` and draws.

## What it does

- **The bar** shows local time in one of six styles. Right click steps to the
  next and wraps (shown for Wednesday 30 September 2026, 14:23, in British
  English):

  | | |
  |---|---|
  | 1 (default) | `Wednesday 30 September 14:23` |
  | 2 | `Wed 30 Sept 14:23` |
  | 3 | `30 September 2026` |
  | 4 | `2026-09-30 14:23`, the same in every language |
  | 5 | `Wednesday 14:23` |
  | 6 | `14:23` |

  The words, their order and the 12- or 24-hour clock are not the applet's:
  they come from the first language and from Settings > Date & Time, through
  `camellia_l10n::format`.
- **Left click** opens a calendar popup: today's date, the year's progress,
  and a month grid with ISO week numbers, the other months' days dimmed, the
  weekend slightly dimmed and today boxed. `<` and `>` move a month at a time;
  each opening starts on the current month. The first language decides the
  week's first day and which days are the weekend. Clicking a day does
  nothing. A click elsewhere or Escape closes it -- that is the window
  manager's, for any popup.
- **The style** is kept in the logged-in account's `clock.prefs`
  (`state/system/clock/` on its volume, U6; `style=<index>`) and survives
  restarts. A file from before N4 (`format=<index>`) maps to the nearest
  style. A missing or odd file means the default; with nobody logged in the
  choice lasts the session.

## Time

- **Local time.** The time zone is the machine's, set in Settings > Date &
  Time or with `settings-ctl intl set-time-zone Europe/London`. It reaches the
  applet from `fuchsia.intl.PropertyProvider`, and the offset, daylight saving
  included, from the zone files in `camellia_zoneinfo`. Without a profile the
  clock shows English and UTC.
- **When it redraws.** `camellia_l10n::format::follow_time`, on the runtime's
  fasync worker, ticks at each minute boundary, when the system clock is
  corrected (`ZX_CLOCK_UPDATED`), and when the zone or the 24-hour setting
  changes. At rest the applet presents about once a minute.

## Routing

`winit_fuchsia_runtime/meta/intl.shard.cml` brings
`fuchsia.intl.PropertyProvider` and the zone files, as in every app.
`camellia.accounts.UserState.clock` travels session -> `camellia_wm` ->
`#shell` -> panel -> `#clock`, the panel's static child (F0), and to no other
applet. Everything else (Flatland, sysmem, `WindowSelf` for popups, the
theme, fonts, icons) is the drawing set every applet gets.

## Source

- `src/clock.rs` -- pure: the six styles, the month grid and ISO weeks, year
  progress, the preferences file.
- `src/time_source.rs` -- `follow_time` on the worker, and the `Subscription`
  that carries its ticks.
- `src/main.rs` -- the application: the bar, the right-click cycle, the
  calendar popup, persistence.

Design: `../documentation/a20a_clock_applet.md`, and
`../documentation/g8_n0_intl_design.md` §8.1 and §25 for the styles and formats.

## Tests

```sh
fx test camellia_clock_applet_tests
```
