# camellia_clock_applet

The panel's clock (ROADMAP F2, redesigned by A20a): an ordinary libcosmic
application in its own component. The panel launches it into its `applets`
collection and embeds its view in the bar's clock slot. The applet has no idea
it is inside a panel: it serves `ViewProvider` and draws.

## What it does

- **The bar** shows local time in one of ten formats. Right click steps to the
  next and wraps (shown for Wednesday 30 September 2026, 14:23):

  | | |
  |---|---|
  | 1 (default) | `Wednesday 30 September 14:23` |
  | 2 | `Wednesday 30 September 2:23pm` |
  | 3 | `Wed 30 Sep 14:23` |
  | 4 | `Wed 30 Sep 2:23pm` |
  | 5 | `30 September 2026` |
  | 6 | `2026-09-30 14:23` |
  | 7 | `Wednesday 14:23` |
  | 8 | `Wednesday 2:23pm` |
  | 9 | `14:23` |
  | 10 | `2:23pm` |

- **Left click** opens a calendar popup: today's date, the year's progress,
  and a month grid with ISO week numbers, the other months' days dimmed, the
  weekend slightly dimmed and today boxed. `<` and `>` move a month at a time;
  each opening starts on the current month. A "Week starts on Monday" toggle
  (on by default) sits at the bottom. Clicking a day does nothing. A click
  elsewhere or Escape closes it -- that is the window manager's, for any
  popup.
- **Preferences:** the format and the week start are kept in the
  logged-in account's `clock.prefs` (`state/system/clock/` on its volume,
  U6; `format=<index>`, `week_start=monday|sunday`) and survive restarts.
  A missing or odd file means the defaults; with nobody logged in they last
  the session.

## Time

- **Local time** comes from `fuchsia.intl`: the zone from
  `PropertyProvider` (set it with `ffx config set setui true` once, then
  `ffx setui intl -z Europe/London`), and the offset at the current moment,
  daylight saving included, from `TimeZones.GetTimeZoneInfo`. The platform
  owns the tz database. Without either protocol the clock shows UTC and logs
  it once.
- **One wakeup a minute.** A single loop on the runtime's fasync worker sleeps
  to just past each minute boundary, asks for the offset, and sends one sample
  to iced; a zone change sends one immediately. At rest the applet presents
  about once a minute.
- **On workbench this needs a platform patch.** Upstream the default intl
  variant neither serves nor offers `TimeZones` to sessions;
  `third_party_patches/intl-timezones.patch` fixes both. It changes the core
  realm, so it reaches a device only with a system update, not a session
  restart.

## Routing

`fuchsia.intl.PropertyProvider`, `fuchsia.intl.TimeZones` and
`camellia.accounts.UserState.clock` travel session -> `camellia_wm` ->
`#shell` -> panel -> `#clock`, the panel's static child (F0), and to no other
applet. Everything else (Flatland, sysmem, `WindowSelf` for popups, the
theme, fonts, icons) is the drawing set every applet gets.

## Source

- `src/clock.rs` -- pure: civil dates (closed form), the ten formats, the
  month grid and ISO weeks, year progress, the preferences file.
- `src/time_source.rs` -- the minute loop on the worker, and the
  `Subscription` that carries its samples.
- `src/main.rs` -- the application: the bar, the right-click cycle, the
  calendar popup, persistence.

Design: `../documentation/a20a_clock_applet.md`.

## Tests

```sh
fx test camellia_clock_applet_tests
```
