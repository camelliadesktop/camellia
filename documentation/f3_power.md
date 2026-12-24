# F3: power -- the battery (or mains), the power button, the screen off

Status: **implemented** (2026-11-25; decisions in §8, close-out in §9);
the power button and the display's own off are verified on the NUC (H0a). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic F, F3. Builds on F0 (applets),
F7 (`Session.Shutdown` and its confirmation), U5 (the greeter, the curtain).

## 1. Goals and non-goals

**Goals**

1. **A power applet** in the panel: a battery's level and charging on a
   machine with one; **a mains icon on a machine without** (the NUC), with
   a popup either way.
2. **No fake battery on real machines.** Every x64 board in this tree
   carries Fuchsia's fake battery driver, which reports a battery charging
   at 98.7% (seen on FEMU; the NUC is the same board). It is removed from
   the board (§3).
3. **The power button asks.** A press opens the Shut Down / Restart
   confirmation (F7's), as on a desktop, instead of powering off at once.
4. **The screen turns off when idle**: a per-account "turn the screen off
   after N minutes", beside the lock timer; any input turns it back on.

**Non-goals**

- Sleep / suspend: the x64 board has no suspend support in this tree
  (no `suspending_token` feature); no "Sleep" item until it does.
- Brightness: desktop monitors expose none to Fuchsia (no DDC/CI); a
  laptop backlight is setui's `Display`, with a laptop (later).
- Power profiles, CPU boost, thermal: no user-facing use.
- A Settings page (settings-ctl until the Settings work).

## 2. Fuchsia's power interfaces (what is relevant)

| Interface | Served by | Camellia's use |
|---|---|---|
| `fuchsia.power.battery.BatteryManager` | battery_manager (core) | the applet: `GetBatteryInfo` and `Watch` (`BatteryInfoWatcher`): status (`OK` / `NOT_PRESENT` / ...), charge status, charge source (`AC_ADAPTER` / `USB` / ...), level, time remaining |
| `fuchsia.power.battery.test.BatterySimulator` | battery_manager, to `toolbox` only | the scenarios: a simulated battery (§7) |
| `fuchsia.power.button.Monitor` | critical-services (bootstrap) | the button: `SetAction(IGNORE)`, `OnButtonEvent(PRESS)` |
| `fuchsia.ui.display.singleton.DisplayPower` | Scenic | the screen off: `SetPowerMode(OFF / ON)` |
| `fuchsia.power.profile.Watcher`, `fuchsia.power.cpu.*`, the activity governor | -- | none (non-goals) |

All but the simulator are offered to the session by `session_manager`.

**The power button's action is machine-wide and sticky**: critical-services
keeps one `action_` for every client, defaulting to `SHUTDOWN`, and a
client that set `IGNORE` and died leaves it there. Every client receives
every `OnButtonEvent`. The button is read from HID (GenericDesktop
`SystemPowerDown`; on x64 the ACPI power button), so `wm-ctl`'s virtual
devices cannot press it.

## 3. The fake battery

`boards/x64/BUILD.bazel` lists `fuchsia::fake_battery` in
`_COMMON_PROVIDED_FEATURES`; assembly then includes the
`fake_battery_driver` bundle for any standard product, and the driver
binds on every x64 machine -- FEMU and the NUC included -- next to the real
`acpi-battery`. Camellia removes the feature (a blessed board change,
`third_party_patches/x64-board-no-fake-battery.patch`). Effects:

- The NUC and FEMU report no battery: the applet shows mains.
- A laptop's ACPI battery is the only battery.
- Scenarios get a battery from battery_manager's simulator (§7), not from a
  fake driver.

When Camellia has its own board, the same choice is made there.

## 4. The applet

`camellia_power_applet` (new; the panel's static child `power`, width 48,
default zone `end`: `end: ["audio", "network", "power", "notifications"]`).

### 4.1 The state (pure, `src/power.rs`)

From a `BatteryInfo`:

| `status` | Shown |
|---|---|
| `OK` with a level | **Battery**: level, charging (`CHARGING` or `FULL` with a charge source other than `NONE`), time remaining (to empty when discharging, to full when charging) |
| `NOT_PRESENT`, `NOT_AVAILABLE`, `UNKNOWN`, or no answer | **Mains** -- the machine is running, so it has power |

### 4.2 The icon

- **Mains**: `plugged-into-power-symbolic` (bundled; a plug --
  `ac-adapter-symbolic` is a battery with a bolt, which reads as charging).
- **Battery**: drawn by the applet -- cosmic-icons has no level icons: a
  rounded outline with a terminal nub, filled in proportion to the level;
  the fill is the accent colour while charging, red at 10% or below,
  otherwise the text colour. Composite-friendly: a few containers, redrawn
  only when the level or state changes.

### 4.3 The popup

```
 Mains:    [plug]  On mains power
           No battery

 Battery:  [battery]  54%
           Full in 1 h 20 min                    (or: 3 h 05 min left / Fully charged)
           Power source: AC adapter               (or: Battery)
```

Inspect `root/power_applet`: `state` (`mains` / `battery`), `level_percent`,
`charging`.

## 5. The power button

**The accounts daemon holds it.** It is the session's power authority (the
only `statecontrol.Admin` holder, F7) and always runs.

- At start it calls `Monitor.SetAction(IGNORE)`, and listens for
  `OnButtonEvent(PRESS)`.
- A press is published on **`camellia.accounts.Session.WatchPowerButton`**
  (new, a hanging get of a press counter; `Session` already reaches the
  panel and the greeter). The protocol budget is unchanged: `accounts` is
  an off-axis service.
- **The panel**, while the session is active (logged in, not locked), opens
  its system menu on F7's Shut Down confirmation page (Restart is one row
  away on the same menu).
- **The greeter**, while the curtain is up (logged out or locked), shows
  a Shut Down confirmation in its power band ("Shut down now?", Cancel /
  Shut Down; Escape cancels). Its own Restart / Shut Down buttons (F7)
  still act at once.
- Each acts on the session state the press is published with, so exactly
  one of them answers.
- On `Lifecycle.Stop` the daemon sets `SHUTDOWN` back. If it dies instead,
  the action stays `IGNORE` until the session restarts it (it is a static
  child, restarted with the session); a long press, which PC firmware
  turns into a forced power-off, always works.

### 5.1 F3b: the power key (2026-12-13)

On x64 the platform's button never fires: Fuchsia deleted the ACPI power
button driver (`63c2b21a594`, December 2023), so critical-services has no
HID `SystemPowerDown` device and `Monitor` never sends a press (H0d
§7.2, decision 11). A keyboard's power key does arrive, as `fuchsia.input.Key.POWER`
through the input pipeline to the window manager's `input3` interposer:
the virtio keyboard maps the Linux power key to it, which is how the H0d
appliance hands the host's power key to Camellia (QMP `input-send-event`
with the qcode `help`, which AEMU delivers as the Linux power key; H0d
§7.3), and a USB keyboard's power key may too.

- **`camellia.accounts.PowerKey.Pressed()`**, served by the accounts
  daemon and routed to the window manager alone: one more press, counted
  and published on `Session.WatchPowerButton` exactly as a platform press
  is. The daemon stays the one place a press becomes a question; the
  panel, the greeter and the locked rule (nobody answers) are unchanged.
  A protocol of its own, not a `Session` method, so the components that
  hold `Session` (panel, greeter, store) cannot press it.
- **The window manager** sends `Pressed` on the key's press, whatever the
  curtain, and swallows both edges (`Handled`): no app sees the power key.
  A press that wakes the screen only wakes it (§6's rule: the waking key
  reaches nothing). Without the protocol (a test realm) the key is still
  swallowed, and the miss logged.
- Not done: the NUC's case button (firmware reports it through ACPI, which
  F33 does not read); a long press of a real button stays the firmware's
  forced power-off.

Tests: a realm case in `camellia_accounts_tests` (a `PowerKey` press is
published with the session's state, alongside the platform's), a WM
unit test of the key's classification, and the golden scenario
`power_key` (wm-ctl types `key Power`; `parse_key` learned `power`).

Close-out (2026-12-13): `the_power_key_is_a_power_button_press`,
`power_key_press_is_counted_and_every_edge_swallowed` and `power_key`
pass. On FEMU with a window, QMP `input-send-event` number 245 (AEMU's
numbering of the power key; its qcode `power` arrives as an empty report)
opens the panel's "Shut down now?" while logged in (the WM: "F3b: the
power key, counted as a power button press"; the daemon: "press 2 while
Some(Active)") and the greeter's while logged out. Headless, QMP keys
reach no virtio keyboard.

## 6. The screen off

**The window manager** holds the idle timer already (`lock.idle_minutes`,
U5), so it runs this one too.

- `power.screen_off_minutes` (per account, like the lock's; `0` = never),
  packaged default **10** (the lock's is 5).
- When the timer fires: `DisplayPower.SetPowerMode(OFF)`.
- **Any key or pointer input** turns it back on (`ON`). The waking input is
  swallowed, so a blind click lands nowhere.
- **If the display cannot** (`NOT_SUPPORTED`, or no `DisplayPower`): the WM
  covers the screen with its own opaque black fill instead (the curtain's
  fill, above everything). That saves no power, but the behaviour is the
  same, and it is what FEMU will exercise. Logged once, as which branch
  was taken.
- Behind the curtain the same rule applies (the lock screen goes dark too).
- A fullscreen video does not hold the screen on in F3. An "inhibit" (the
  media player asking) is a follow-up.

The NUC's Intel display driver is to be checked for `OFF` support (H0a).

## 7. Tests

- **Unit**:
  - the applet's state from `BatteryInfo`, the icon choice, the
    time-remaining text;
  - the daemon's button handling: the action set at start and restored on
    stop, a press published with the session state;
  - the WM's screen-off state machine: timer, off, wake on input,
    swallowed waking input, the fallback;
  - the panel's catalogue / offers.
- **T3**:
  - `power_mains` (FEMU without the fake battery): the icon is mains, and
    the popup says so (a golden).
  - `power_battery`: a `power-ctl` tool (new, run in `toolbox`, the only
    place the simulator reaches) sets a simulated battery (54%, discharging,
    then charging), and the icon and popup follow (goldens). Its teardown
    reconnects the real (absent) battery.
  - `screen_off`: `screen_off_minutes = 1`; after the minute the WM reports
    the screen off (Inspect: which branch); a key wakes it and is swallowed.
- **The power button**: a hermetic e2e case with a fake `Monitor`. A press
  reaches `WatchPowerButton` with the session state, and the action is
  `IGNORE` while the daemon runs. On FEMU by hand: the emulator console's
  power-button event, if it reaches critical-services (to be checked); on
  the NUC (H0a), the real button.

## 8. Decisions (operator)

1. (2026-11-25) The fake battery is **removed from the x64 board**; a
   machine without a battery shows a **mains icon with a popup**; F3 also
   takes **the power button asking** and **the screen off when idle**.
2. The screen turns off after **10 minutes** by default (the lock is at 5),
   and **the waking input is swallowed**.

## 9. Close-out (2026-11-25)

### 9.1 What landed

- **The board**: `fuchsia::fake_battery` removed from the x64 board
  (`third_party_patches/x64-board-no-fake-battery.patch`). FEMU now
  reports no battery (no `fake-battery` driver; `batteryutil` finds none).
- **`camellia_power_applet`**: the panel's static child `power`, between
  the network and the bell, offered `BatteryManager` alone.
  - `src/power.rs` is the pure state, built from `BatteryInfo`.
  - The battery glyph is drawn: an outline and a nub, filled to the level.
  - Mains is shown with `plugged-into-power-symbolic`.
  - Inspect `root/power_applet`: `state`, `level_percent`, `charging`,
    `popup_open`.
- **`power-ctl`** (new) drives battery_manager's simulator from the
  `toolbox` (moniker `toolbox`, not `core/toolbox`). The harness's new
  `power` step runs it.
- **The power button**:
  - The accounts daemon's `power_button.rs` takes critical-services'
    button (`IGNORE`) and puts `SHUTDOWN` back on `Lifecycle.Stop`.
  - It publishes each press on `Session.WatchPowerButton` with the
    session state.
  - The panel (`src/power_button.rs`) opens its menu on the Shut Down
    confirmation while the session is active.
  - The greeter asks "Shut down now?" in its power band while logged out.
  - While locked, nobody answers.
- **The screen off**:
  - The WM's `screen_power.rs` runs `power.screen_off_minutes`, packaged
    as 10, on the lock's idle tick.
  - When it fires, the WM attaches a black fill as the root's last child
    and asks `DisplayPower` to switch off.
  - Any input wakes it: a waking key and its release are swallowed, and so
    is a waking click until its buttons are up.
  - Inspect `root/screen`: `off`, `offs_total`, `display`.
  - The Settings app gains the row (the schema test holds every default
    key to a row).

### 9.2 Found

1. **The fake battery bound on every x64 machine** (§3): on FEMU it reported
   a battery charging at 98.7%.
2. **FEMU's display cannot switch off**: `SetPowerMode` answers
   `NOT_SUPPORTED` for both `OFF` and `ON`, so the fill is the screen off
   there. The NUC's Intel driver is to be checked (H0a).
3. **The simulator reaches the root's `toolbox` component** (through
   core's `toolbox` dictionary), not a `core/toolbox`.
4. `ac-adapter-symbolic` in cosmic-icons draws a battery with a bolt; the
   plug reads as mains.
5. `volume_keys` (F5) lost its first key once in a full run. The scenario
   waited for the OSD's Inspect tree, not its key listener, which
   registers a moment later. The OSD now publishes `listening` and the
   scenario waits for it. The losses that remained were the test tool's:
   `wm-ctl` closed its media-buttons device 2-4 ms after the press, before
   it was read. It now waits, as it did for its keyboard and mouse.

### 9.3 Tests

- Unit:
  - the applet's state from `BatteryInfo`, its lines and durations;
  - `power-ctl`'s parsing;
  - the panel's `answers` (only new presses while active) and its
    catalogue and offers;
  - the WM's `off_due` and `Swallow`.
- Realm (`camellia_accounts_tests`): `the_power_button_asks_and_says_who_answers`
  -- a fake `Monitor` sees `IGNORE`, and presses come back with
  `LOGGED_OUT`, `ACTIVE`, `LOCKED`; a press never powers off by itself.
- T3:
  - `power_mains` (popup golden);
  - `power_battery` (54%, discharging, 3 h 05 min; popup golden);
  - `power_charging` (80%, charging);
  - `screen_off` (a minute's idle turns it off; a key wakes it).
- The bar's own glyph and icons are not cropped: the translucent bar's
  shade beneath them varies (F5 §9.3).

### 9.4 Remaining

- The power button by hand: on FEMU through the emulator console's power
  event if it reaches critical-services, and on the NUC (H0a). H0d §7.2
  (2026-12-13): it cannot on x64. Fuchsia deleted the ACPI power button
  driver (`63c2b21a594`, December 2023), so critical-services has no
  `SystemPowerDown` device there; a power key reaches Camellia only as
  `fuchsia.input.Key.POWER` from a keyboard, which the WM must hand to the
  accounts daemon. The NUC's own button is then still unhandled unless its
  firmware reports it as a key.
- The display's own off on the NUC.
- An inhibit: a fullscreen video holding the screen on.
