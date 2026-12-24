# F10 — Display applet

**Status: complete, but for night light (§3).** An icon in the panel whose popup changes how the desktop
looks and arranges windows. Every control applies at once.

## 1. Decisions

Operator: Light, Dark or Auto (G9); tile windows, on or off; keep the screen
on, off again at logout; night light only if it can be shown to work. No links
to Settings, no display scale, no brightness, no separate tiling applet.

Proposed here:

- **On by default**, first in the right group, so the applets that were there
  keep their places; `defaults.ron`'s `panel.applets.end`. An account that has
  arranged its own applets keeps its arrangement, without this one.
- **"Keep the screen on" lasts as long as the applet**: the window manager drops
  it when the connection that asked closes, so turning the applet off, or its
  crash, never leaves the screen on with no switch to show it.
- **The window manager owns the last two switches**, because it owns what they
  change, behind a protocol of their own, `camellia.window.DesktopControl`:
  `Watch` (a hanging get: tiling, keep the screen on), `SetTiling` and
  `SetKeepScreenOn`. The roadmap put them on `WindowManager`; no applet has
  that, and it would let this one close and move every window. `SetTiling`
  calls what `Mod+Space` calls, so the shortcut and the applet cannot disagree.
- **Keep the screen on is state, not a setting**: held in memory, cleared when
  the account changes. It holds back the idle lock and the screen-off together,
  for an active session only: a locked one's screen still goes off. Turning it
  off starts the idle time afresh, or the screen would lock at once.
- **The mode gets its own small protocol.** `ThemeManager` also imports and edits
  themes, which an applet has no use for, so `SetMode` and `SetAutoMode` move
  from it to `camellia.settings.ModeManager`, routed to Settings and this applet.
- "Auto" resumes the schedule chosen in Settings.

## 2. The applet

`camellia_display_applet`, a static child of the panel ("display"), modelled on
the volume applet. Its popup: a row of three choices for the mode, then the
switches. Eleven languages.

## 3. Night light: left out

Scenic's `fuchsia.ui.display.color.Converter` takes a colour matrix, and
Scenic's renderer applies it only to the picture it sends to the display. A
screenshot is taken before that, so it is byte-for-byte the same with the
colours inverted, and nothing on the emulator can say whether the display
changed. It waits for someone looking at a screen, best the NUC's. The platform's
own colour inversion uses the same path, so this is the whole test:

    ffx setui accessibility set --color-inversion true

If the desktop inverts, night light is a warm matrix on G9's schedule.

## 4. Clicks at the edge of a shell surface

libcosmic gives every window resize edges 8 px wide, and Camellia's shell
surfaces had them too: a click there was taken as the start of a resize, which
the window manager refuses. That was 16 of this applet's 28 px, and the top 8 px
of the whole panel. Every shell surface now starts with
`Settings::resizable(Some(0.0))`; a new one must too (the applet template does).

## 5. Tests

- Unit: when the screen is kept on (`curtain.rs`); the catalogue and the
  Settings page hold the applet, on by default.
- T3 `display_applet`: the applet tiles two windows and restores their places;
  `Mod+Space` shows in the applet; it switches the mode. Its popup is a golden.
- T3 `keep_screen_on`: the switch outlasts the screen-off time, and is off again
  after a logout.
- T3 `panel_screen_edge`: a click four pixels from the top of the screen opens
  the panel's menu.
