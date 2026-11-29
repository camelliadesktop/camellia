# SEC3: Epic E and F review fixes

Status: **done** (2026-11-26; close-out in §11). From the senior review of E6 to F9
(2026-11-26): findings 3-11 fixed, 1-2 explained in Settings, 12, 13 and 15
accepted, 14 recorded in P0d.

## 1. Decisions (operator, 2026-11-26)

| # | Finding | Decision |
|---|---|---|
| 1 | A revoked or uninstalled app's applet runs on | Accepted: logging in again ends it. Said in Settings. |
| 2 | A grant does not bring a refused applet back | Accepted: logging in again shows it. Said in Settings. |
| 3 | The app host's destroy-by-name race | Fix (§2) |
| 4 | An unbounded shell-surface margin overflows | Fix (§3) |
| 5 | A shell surface may move itself anywhere | Fix: any edge; never fill or centre by request (§3) |
| 6 | Installed applets' popups unbounded | Fix: at most a third of the display each way, never sticky (§4) |
| 7 | Screen on/off requests race | Fix (§5) |
| 8 | Every `Launcher` holder may embed applets | Fix: `camellia.apps.AppletHost`, the panel's alone (§6) |
| 9 | Installed applets can push the bar's own off | Fix: a third of the bar, the rest behind a `<<` button (§7) |
| 10 | Settings' applet edits race their echo | Fix (§8) |
| 11 | The screen's waking key never cleared on CANCEL | Fix (§5) |
| 12 | The power button stays IGNORE if the daemon dies | Accepted |
| 13 | The audio applet's `AudioDeviceEnumerator` is wide | Accepted |
| 14 | Test tools in the base image | Recorded in P0d (release image) |
| 15 | Wi-Fi control is machine-wide | Accepted |

## 2. The app host's applets (3)

`applets::start` destroys `#applets:<id>` by name before creating it, and
`hold` destroys it by name when its run ends. A second `EmbedApplet` for the
same id (a panel relaunched quickly) could have its new child destroyed by
the old `hold`. Now:

- The app host keeps one **generation per id**. `hold` destroys the child
  only if its generation is still the current one; a newer embedding has
  taken the name.
- Any failure after `CreateChild` destroys the child it made, rather than
  leaving a started applet with no view until the next attempt.

## 3. Shell surface properties (4, 5)

- **Margin**: refused (`INVALID`) above a quarter of the display along the
  surface's axis, the zone's own ceiling. The strut and placement sums
  saturate, so no configured value can overflow either.
- **Anchor**: any of the four edges; `fill` and `center` only if it is the
  surface's configured anchor (going back to it). Not a grant.
- **The zone is checked against the anchor in force after the request**,
  not only when the zone is in it: a move to another edge re-checks the
  existing zone against that edge's ceiling.

## 4. Installed applets' popups (6)

`WindowManager.RegisterHostedSurface` gains `installed bool`: the panel says
whether the hosted view is an installed app's applet (F8). A popup whose
owner is such a view, or whose chain starts at one, is:

- **at most a third of the display** in each direction (the positioner's
  size is clamped before placement), and
- **never sticky**: a press elsewhere dismisses it, as any menu.

First-party applets are unchanged (the notification toasts are sticky
popups).

## 5. Screen power (7, 11)

- **One connection, last request wins**: `DisplayPower` requests go through
  one task in order; a request superseded before it was sent is dropped.
  The off-then-on race can no longer leave the display dark.
- **The waking key's latch** is cleared by `CANCEL` (and its `CANCEL` is
  swallowed: the client never saw the press); a `SYNC` for it is swallowed
  too. CLAUDE.md's rule on lossy edge events.

## 6. `camellia.apps.AppletHost` (8)

`EmbedApplet` leaves `Launcher` for a protocol of its own,
`camellia.apps.AppletHost` (same method, same `AppletController`, same
errors), served by the app host. It is routed app host -> session -> WM, and
**the WM offers it to the panel's child alone**, by a dynamic offer when it
creates the shell surface named `camellia_panel` (`#shell` allows dynamic
offers; nothing else in it gets one). The dock, the launcher, the Store,
the files service and the supervisor keep `Launcher` and lose the applet
verb.

## 7. The bar's overflow (9)

Installed applets together take **at most a third of the bar's width**.
In bar order (start, centre, the unplaced ones, end), each installed applet
that fits is shown; the rest **overflow**. With any overflow, a `<<` button
(two of `go-previous-symbolic`'s chevrons, 28 px, counted in the third) leads the right group.

- A click opens a popup under it holding the overflowed applets in a row,
  each at its slot width. They are **started when the popup opens and
  stopped when it closes**: a view is created once, so an applet cannot move
  between the bar and the popup without starting again. Each start has the
  usual 10 s deadline; a failure shows the slot empty until the next open.
- Built-in applets never overflow.
- Inspect: `root/applets/overflow` (how many), each applet's
  `overflowed` (0/1).
- The runtime embeds an applet into a given window (the popup), not only
  the main one, and places it in the window it was embedded in.

## 8. Settings (1, 2, 10)

- **The applets section** says: "An app's applet you turn off, or whose
  permission you remove, stays until you next log in; one you allow appears
  then. Installed applets share a third of the bar; the rest are behind the
  << button."
- **Settings > Apps**, under "Show an applet in the panel": "Takes effect
  when you next log in."
- **Edits are applied locally at once**: the page keeps the placement it
  last wrote and edits that until the configuration reports it back (or the
  write fails), so two quick clicks never undo each other.

## 9. P0d (14)

ROADMAP_WM.md's P0d entry records that the release image drops
`camellia_power_ctl`, `camellia_shell_stub` and the other test tools from
base (`base_packages.gni`).

## 10. Tests

- Unit: the generation rule (app host); margin, anchor and zone re-checks
  (`layout/shell.rs`); the popup clamp and the sticky rule; the power
  request queue's last-wins; the swallow's CANCEL and SYNC; the overflow
  split (panel, pure); the Settings placement kept until echoed.
- T3 (repository): `applet_overflow` -- three wide test applets and one
  narrow exceed a third of the bar; the last overflows; the `<<` popup
  starts it (ready), closing it stops it.
- Existing F8 scenarios on `AppletHost`; `applets_page` unchanged.

## 11. Close-out (2026-11-26)

As designed, plus:
1. **The `<<` icon** is drawn: the icon set has no double chevron, so it is
   two of `go-previous-symbolic`'s chevrons, overlapped, symbolic (the
   theme colours it).
2. **`applet_overflow` has no golden**: the bar's shade varies with what
   earlier scenarios left beneath it (F6's finding); it asserts the panel's
   Inspect (`overflow`, each applet's `overflowed` and `ready`).
3. **`applets_page` re-recorded**: the section's new notice moved its rows.
4. **A harness trap, not a regression**: a repository scenario leaves the
   Store holding the test catalogue until the emulator restarts, so a base
   run after one on the same boot fails `store_offline` (it shows apps,
   not "Nothing to show yet"). `run_all.py` runs the base stages first, so
   one run is unaffected; restart FEMU before rerunning the base suite.

Tests: run_all 63/63 unit packages; the base goldens green but for the two
above (store_offline from the trap, applets_page re-recorded), both then
green three times on a fresh boot; the repository stage 4/4
(`applet_overflow` included).
