# A20a — The clock applet: formats, a calendar, local time, a minute tick

Status: **done 2026-09-27** -- unit tests + two FEMU passes (§5-§6). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) A20, first item (the clock ticked every
second, forever), widened by request into a redesign of the applet.

N4 replaced §1.1's formats with six in the desktop's language, and the week
start toggle with the region's: g8_n0_intl_design.md §8.1 and §25.

## 1. What changes

| | before | after |
|---|---|---|
| Bar text | `Sunday 6 Sep 21:27:01`, UTC | one of ten formats, **local time**, no seconds |
| Right click | nothing | next format, persisted |
| Left click | a small date/time popup | a month **calendar** popup |
| Tick | `time::every(1 s)`: 60 presents a minute, forever | once per **minute boundary** |

### 1.1 Formats (right click cycles, then wraps)

Shown for Wednesday 30 September 2026, 14:23:

1. `Wednesday 30 September 14:23` (default)
2. `Wednesday 30 September 2:23pm`
3. `Wed 30 Sep 14:23`
4. `Wed 30 Sep 2:23pm`
5. `30 September 2026`
6. `2026-09-30 14:23`
7. `Wednesday 14:23`
8. `Wednesday 2:23pm`
9. `14:23`
10. `2:23pm`

The 24-hour time is zero-padded (`09:05`); the 12-hour one is not
(`9:05am`), with `12:xxam` after midnight and `12:xxpm` after noon. The day of
the month is never padded.

### 1.2 The calendar popup (left click)

Modelled on the reference screenshot:

- **Header:** a calendar icon and today's date, `September 27`.
- **Year progress:** the year, a bar, and the percentage of the year gone
  (day of year / days in year, rounded).
- **Grid:** a week-number column (ISO 8601), seven weekday headers, and six
  rows, so every month fits and the popup never changes height. Days outside
  the shown month are dimmed; weekends are slightly dimmed; **today** is boxed
  when its month is shown. Clicking a day does nothing.
- **Navigation:** `<` and `>` either side of `SEPTEMBER 2026` move a month at a
  time. Opening the popup always starts at the current month.
- **Toggle:** "Week starts on Monday" at the bottom, **on by default**; off
  starts weeks on Sunday. Persisted.
- **Closing:** a click elsewhere or Escape. Both are already the window
  manager's for any non-sticky popup (A8 phase 3); the applet does nothing.

The week number of a row is the ISO week of the row's Monday -- for a
Sunday-first row that is its second cell -- which matches the reference
(week 36 is the row starting Sunday 30 August 2026).

## 2. Design

### 2.1 Local time

`fuchsia.intl.PropertyProvider.GetProfile` names the zone (`time_zones[0]`, an
IANA id) and `fuchsia.intl.TimeZones.GetTimeZoneInfo(zone, now)` returns
`total_offset_at_time`, including DST. The platform owns the tz database, so
the applet needs none. Both are served by `core/intl` and already offered into
the session collection by `session_manager`; the route inside Camellia is new
(§2.4). Without either, the applet shows UTC and says so once in the log -- the
old behaviour, now a fallback.

### 2.2 One time source, on the worker

All FIDL runs on the runtime's fasync worker (`run_on_worker`, E2a's rule), and
so does the clock itself. One loop:

1. read the profile's zone;
2. at each **minute boundary** (a `fasync::Timer` to the next whole minute of
   UTC -- every zone's offset is a whole number of minutes, so a UTC minute
   boundary is a local one), ask `GetTimeZoneInfo` for the offset *now* and
   send `(utc_seconds, offset_seconds)` to iced;
3. on `PropertyProvider.OnChange` (the user changed the zone), re-read the zone
   and send a fresh sample immediately.

Asking for the offset each minute rather than caching it is what makes a DST
change land on the minute it happens, at the cost of one local FIDL call a
minute. Nothing else wakes the applet: at rest it is **one timer per minute**,
and the bar repaints once a minute.

### 2.3 Pure model (`clock.rs`)

- closed-form civil <-> day-number conversion (Hinnant's algorithm), replacing
  the year-by-year loop;
- the ten formats and their cycle;
- the month grid for a `(year, month, week_start)`: 42 cells with day, month
  membership and weekday, plus six ISO week numbers;
- ISO week, day of year, year progress;
- the preferences file: `format=<index>` and `week_start=monday|sunday` lines,
  parsed forgivingly (an unknown or missing line keeps the default).

### 2.4 Routing and storage

- `camellia_session.cml`: offer `fuchsia.intl.PropertyProvider` and
  `fuchsia.intl.TimeZones` from the parent to `#camellia_wm`.
- `camellia_wm.cml`: offer both, and the `data` storage, to `#shell`.
- `camellia_panel.cml`: offer the same three to `#applets`.
- `camellia_clock_applet.cml`: use both protocols (optional) and `data` at
  `/data`.
- **Both collections gain `persistent_storage: true`.** A dynamic child's
  storage is otherwise deleted when the child is destroyed, which for an
  applet is every panel restart. Storage is keyed by moniker
  (`.../shell:<panel>/applets:clock`), which is stable, and no other shell
  surface or applet uses storage, so the flag costs them nothing.

The preferences are written with write-then-rename on the UI thread. It is a
few bytes on a click, not a hot path.

## 3. Tests

`clock.rs`: every format against the operator's examples; 12-hour edge cases
(midnight, noon, 1pm, 11pm); the cycle wraps; the grid for September 2026 in
both week starts (first cell, today's cell, the week numbers 36-41, six rows);
a month starting on the week's first day still has leading days from the month
before; ISO week at year boundaries; year progress; civil round trip across
leap years; the preferences round trip and forgiving parse.

## 4. FEMU acceptance

1. The bar shows `Sunday 27 September 14:23`-style local time. If the device
   is on UTC, set a zone (`ffx config set setui true` once, then
   `ffx setui intl -z Europe/London`) and the clock follows within a second.
2. Right click cycles the ten formats in order and wraps; the choice survives
   `ffx session restart`.
3. Left click opens the calendar on the current month with today boxed;
   `<` / `>` move months; the toggle moves Sunday / Monday first and survives a
   restart; a click elsewhere or Escape closes it; clicking a day does nothing.
4. `ffx inspect show camellia_clock_applet`: `presents_total` grows by about
   one a minute at rest, not sixty.

## 5. First FEMU pass (2026-09-27)

Formats, persistence, the calendar and the minute tick all worked. Two
findings:

- **Summer time did not apply.** With the zone set to `Europe/London` the
  clock showed GMT during BST. The log said why: the zone was read
  (`clock: time zone Europe/London`) but every `GetTimeZoneInfo` failed with
  `NOT_FOUND`, because **the default intl variant never offers
  `fuchsia.intl.TimeZones` to `session-manager`** -- `core/intl` serves it,
  and `session_manager` offers it on into `#session`, but the link between
  them exists only in `intl_small_timezones.core_shard.cml`, which workbench
  does not assemble. So the fallback (UTC) ran, and in September UTC *is*
  London's winter time, which made it look like a DST bug rather than a
  routing one. **Fixed out of tree** with the missing `offer` in
  `//src/intl/intl_services/meta/intl.core_shard.cml`, blessed as
  `third_party_patches/intl-timezones.patch`. Chosen over linking ICU and
  shipping ~10 MB of its data inside the applet. Because it changes the core
  realm, it reaches the device only with a system update (`fx ota`), not a
  session restart.
- **...and the offer alone was not enough.** After a rebuilt image the route
  was complete -- `ffx component capability fuchsia.intl.TimeZones` listed
  every hop down to `applets:clock`, and `ffx component route` resolved it to
  `core/intl` with success -- yet the call still closed `NOT_FOUND`. The
  refusal came from the source: the default `intl_services` binary's
  `main.cc` calls `serve_intl_profile_provider`, which registers
  **`PropertyProvider` only**, although `intl.cml` declares and exposes
  `TimeZones` too. `run.cc` already has `serve_fuchsia_intl_services`, which
  registers both from the same library, so the second half of the fix is one
  line in `main.cc` (same patch). **A route that resolves proves the
  capability is declared along the path, not that its source serves it** --
  `ffx component route` checks manifests, and only a call reaches the
  program.
- **The panel's "clock applet not running" placeholder** flashed on every
  launch while the applet started. The slot is now empty until the applet's
  view arrives (and stays empty if it never does).

## 6. Close-out (2026-09-27)

- **Build:** clean, 0 clippy warnings; `camellia_clock_applet_tests` 15/15
  (13 in `clock.rs`, 2 in `time_source.rs`); `fx test //src/camellia` 23/23.
- **FEMU (operator), second pass:** with `Europe/London` set the bar shows
  BST, with no offset warning in the log; the panel shows nothing while the
  applet starts. First pass (unchanged since): all ten formats cycle and wrap
  and survive a session restart; the calendar opens on today's month with
  today boxed, navigates by month, honours the week-start toggle (persisted)
  and closes on a click elsewhere or Escape; the applet presents about once a
  minute at rest.
- **Out-of-tree changes:** `//src/intl/intl_services/meta/intl.core_shard.cml`
  and `//src/intl/intl_services/main.cc`, blessed as
  `third_party_patches/intl-timezones.patch` (removed since: N4's zone files
  replaced `TimeZones`). They change the **core realm**,
  so they reach a device only with a system update (`fx ota`, or restarting
  FEMU on the new image), never with `ffx session restart`.
