# G9 — Automatic light and dark

**Status: done.** The mode is Light, Dark or Auto, per account. Auto is
light by day and dark by night.

## 1. Decisions

Operator: a third option on the Settings page; sunrise to sunset, or the user's
own two times; it switches at once, even while the desktop is in use; the
choice stays until the user changes it (Light or Dark leaves Auto, and Auto
stays Auto).

Proposed here:

- **`camellia_settings` owns it**, as it owns the mode. Apps, chrome and the
  per-mode wallpaper already follow a mode change live, so nothing else changes.
- **No location service and no network.** The sun's times come from the
  coordinates of the time zone's city (tzdata's `zone.tab`, public domain). In a
  wide zone they are off by up to an hour or so; the user's own times are the
  answer to that.
- **Fallback, 07:00 to 19:00 local**, where there are no coordinates (UTC, a zone
  tzdata has no city for). **Polar day is light and polar night is dark.**
- **Until the machine knows the time** (the kernel's `CLOCK_STARTED`) the last mode
  stays. A clock the network then corrects is followed at once.
- **Choosing Light or Dark keeps the schedule** for the next time Auto is chosen.

## 2. Where it lives

- `theme.ron` gains `auto` and `schedule` (the user's own two times or the sun's).
  `prefer_dark` stays what is shown now. A file without them is not automatic.
- `ThemeManager.SetMode` ends Auto; `SetAutoMode` begins it, with a new schedule
  or the last one. `ThemeSnapshot` carries both, so every client agrees.
- `sun.rs`: is the sun up, at a place and a moment (NOAA's equations, good to a
  minute or two); and the next moment an answer changes, which serves the user's
  own times as well, daylight saving included.
- `auto_mode.rs`: the mode for a moment, applied before a new account's theme is
  published, so a login never shows the mode of the last logout; and one task that
  sleeps to the next change, woken early by the clock, the account, the
  schedule or the time zone. The machine's theme follows its own schedule, so
  the login screen can be automatic too (`settings-ctl`, logged out).
- `data/zone_places.tsv`: each zone's city, generated from tzdata's `zone.tab` by
  `tools/gen_zone_places.py`. An older zone name finds its city through ICU.

## 3. Settings

A third card, Auto, drawn half light and half dark. With it chosen, "Change at":
sunrise and sunset, or times you choose, in half hours (`settings-ctl theme mode
auto 07:10 19:45` takes any minute). The same time twice is always dark.

## 4. Tests

- `camellia_settings_tests`: sunrise and sunset for four cities, both hemispheres,
  to 3 minutes (London's June and Sydney's December confirmed against published
  times); polar day and night; every zone in the table
  known to ICU; a zone with no city; daylight saving; times across midnight.
- T3 `auto_mode`: the change at the user's own time, by the provider's own timer;
  a change of time zone; a chosen mode staying; Auto resuming its times.
- `auto_mode_page`: a picture of the Settings rows.
