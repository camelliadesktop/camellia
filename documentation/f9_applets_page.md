# F9: the applets page

Status: **done** (2026-11-26; close-out in §5). Roadmap: Epic F follow-up ("a
Settings page for arranging the applets", ROADMAP_WM.md).

## 1. What it is

A section of Settings > Dock & Panel, **Panel applets**: every applet the
panel can show, grouped as the bar is (Left, Centre, Right), each with a
switch and, while on, move up / move down. It edits the account's
`panel.applets` (F0), which the panel applies live.

- **Rows**: the panel's own applets (clock, volume, network, battery,
  notifications) and every installed app's declared applet (F8; named by
  the app). An applet that is off is listed at the foot of its group: a
  built-in one in its default group, an installed one on the right.
- **On** puts a built-in applet at the end of its group (on the right,
  before the bell); an installed one goes back where a new applet goes,
  first on the right, before the keyboard layout.
- **Order** moves within a group only. The bell is always last and cannot
  move, and nothing moves past it.
- **Reset this page** puts the packaged layout back and turns every
  installed applet on again.

No new group choice (moving an applet to another group) and no drag: quick
by request; `settings-ctl` still reaches any layout.

## 2. One new key: `panel.applets.off`

F8 shows an installed applet that no group names, so turning one off needs
saying: `off` lists installed applets turned off, and the panel leaves them
out of `leading`. A built-in applet is off by being in no group, as before.
Nothing else reads `off`.

An installed applet that has never been moved is in `leading` (first in the
right group, before the keyboard layout). A move that involves it writes
the whole right group into `end`, after the keyboard layout; a move between
two applets already in `end` leaves `leading` as it is.

## 3. Pieces

- Panel: `applets.rs` `Section.off`, honoured by `parse`.
- Settings: `panel_applets.rs` (pure: `Placement::read`, `rows`, `toggle`,
  `shift`, `fragment`; its names held to the panel's catalogue by a test),
  `pages.rs` `applets_section`, messages `AppletOn` / `AppletShift`, the
  page reset.
- `defaults.ron`: `off: []`.

## 4. Tests

- Unit (panel): `off` keeps an installed applet unplaced.
- Unit (Settings): the catalogue match; the packaged defaults' rows; on and
  off for built-in and installed applets, read back from the written
  fragment; moves, the bell pinned, `leading` kept or placed; unknown and
  repeated names dropped.
- T3 `applets_page`: open Settings > Dock & Panel, switch the network
  applet off (the panel stops it: `applets/network/shown` 0), on again, and
  move it up one, back to the packaged order (the panel's `applets/layout`).

## 5. Close-out (2026-11-26)

As designed, plus:
1. **An arrow that cannot act is left out** (a gap keeps the column): a
   disabled libcosmic icon button looks like an enabled one. The lone clock
   and the bell show none.
2. **The golden harness runs without the panel** unless a scenario's
   `config` adds it (as `workspace_indicator` does); without it, a write
   lands while no panel exists to read it.
3. The harness's `value` step now takes `contains` with `shell`, `of` or
   `component` (another component's tree), not only the WM's.

Tests: unit as in §4; T3 `applets_page` (three runs, then the full suite:
63/63 packages, 101 scenarios, green).
