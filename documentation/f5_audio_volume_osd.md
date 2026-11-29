# F5: volume -- setui owns it, an applet sets it, the keys show it

Status: **implemented** (2026-11-25; decisions in §8, close-out in §9);
FEMU QA pending (§9.4). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) Epic F, F5. Builds on F0 (applets as static
children), E6 (the on-screen display's surface) and SEC1/SEC2.

## 1. Goals and non-goals

**Goals**

1. **One system volume and mute**, machine-wide, that survives a reboot.
2. **An audio applet** in the panel: an icon for the level and mute; a
   popup with a slider, a mute switch, and the current output's name.
3. **Volume keys** change it by 5% a press, and an **on-screen display**
   (OSD) shows the new level for a moment -- on keys only (the applet's
   popup already shows the level while it is dragged).
4. The **platform's own settings service** owns the value; Camellia is its
   client.

**Non-goals**

- **Choosing the output device.** Neither `audio_core` nor setui can: the
  default output is `audio_core`'s policy (the most recently plugged). The
  popup names it, read-only. Recorded as open until a platform API exists.
- **A speaker mute key, and keyboard-page volume keys** (§2.5): FEMU cannot
  press them; what the NUC's keyboard sends decides the path (H0a).
- Per-app volume (each app's own stream gain is the app's).
- Earcons (a sound on each change); the Settings page (with the applet
  arranging page, after F5's pieces).

## 2. How audio works on Fuchsia, and what Camellia adds

- **`audio_core`** mixes every stream. Each is tagged with a render usage
  (`BACKGROUND`, `MEDIA`, `INTERRUPTION`, `SYSTEM_AGENT`, `COMMUNICATION`,
  `ACCESSIBILITY`) with a volume and mute per usage, and plays to the
  default output. It persists nothing.
- **setui** (`setui_service`, `fuchsia.settings.*`) is the platform's owner
  of user-facing settings. Its **Audio** setting is a user volume and mute
  per stream type, persisted, re-applied at boot (its `Restore` agent), and
  pushed into `audio_core`'s per-usage controls. Every Standard-level
  product runs setui; a product chooses which settings it serves with an
  `interface_configuration.json`. Workbench supplies none, so it serves
  setui's defaults -- Accessibility, Intl, Privacy, Setup -- and **not**
  Audio (`fuchsia.settings.Audio` answers `NOT_FOUND` today).
- **Volume keys** reach the system as **media buttons**
  (`fuchsia.ui.policy.DeviceListenerRegistry`, offered to the session): an
  event carries `volume` -1 / +1 (and mic mute, pause, ...; no speaker
  mute). setui does not act on them for volume: the product's UI does.

### 2.1 Enabling setui's Audio

`//local:camellia_standalone` (the assembly override every Camellia build
already uses) gains

```gn
platform = {
  setui = {
    interface = "//src/camellia/session/config/setui_interfaces.json"
  }
  ...
}
```

with the file listing setui's four defaults **plus Audio**:
`Accessibility`, `Intl`, `Privacy`, `Setup`, `Audio`. Agents stay setui's
defaults (`Restore` and its Inspect agents). Blessed per
`third_party_patches/README.md` (`local-BUILD.gn`). When Camellia gets its
own product definition, the same setting moves there; for a production
desktop the set grows with its UI -- `Display` with a laptop backlight,
`Intl` if G8 writes through to it.

### 2.2 One level for all usages

A desktop shows one volume. Camellia writes the same level and mute to
**every** stream type in one `Audio.Set`, and reads the `MEDIA` stream's as
*the* level. A stream another client set differently is pulled back in
line by the next change (nothing else writes them on this product).

### 2.3 The pieces

```
setui_service (core)  <-- fuchsia.settings.Audio --+-- camellia_audio_applet (panel's static child "audio")
      |                                             |      watch; set from the slider / mute switch
      v                                             +-- camellia_osd (shell surface, E6)
audio_core (per-usage volume)                              watch; set from volume keys; shows itself
                                   input pipeline -- DeviceListenerRegistry --> camellia_osd
```

- **`camellia_osd`** (new; a libcosmic app, a shell surface): registers a
  media-buttons listener, and on `volume` ±1 sets the level ±5% (clamped,
  unmuting on an increase), then shows itself (E6
  `SetShellProperties(visible: true)`) and hides itself after the last key
  (§2.4). It ignores the event replayed on registration (the listener
  protocol sends the last event to a new listener). Its entry in the
  packaged `shell_surface` list: `anchor: "center"` (the display's centre;
  its size is the card's, `SetShellSize`), `layer: "overlay"`, starts
  hidden, `pointer: "none"`, `show_fade_ms: 0`, `hide_fade_ms: 150` --
  above a fullscreen video, never taking a click; the entry's own values
  are its grants (E6 §2.1), so it needs no `grants`. Behind the curtain the keys still work and the OSD
  is under the curtain's fill (E6 §2.4).
- **`camellia_audio_applet`** (new; libcosmic; a static child of the panel,
  F0's catalogue entry `audio`, default zone `end` before the bell): the
  icon (`audio-volume-{muted,low,medium,high}-symbolic` by level), a click
  opens the popup -- the slider (0-100%, writes on release and throttled
  while dragging), the mute switch, the output's name (`fuchsia.media.
  AudioDeviceEnumerator.GetDevices`, the one flagged default; "No output"
  when there is none). A scroll over the icon steps ±5%.
- **No new Camellia protocol.** Both are clients of `fuchsia.settings.Audio`.
  The budget is untouched.

### 2.4 The look (operator, 2026-11-25)

The classic Mac OS X volume overlay: a **semi-transparent rounded card in
the centre of the display** -- both axes -- holding a large speaker glyph
(muted / low / medium / high, the theme's symbolic set) above a **segmented
level bar** (16 segments, the level's share lit). Dark card at the theme's
popup translucency, light glyph and segments, `radius_l` corners; about 200
by 200 logical pixels, its size reported with `SetShellSize`.

**It appears at once, holds for 1 s after the last key, then fades out as
a notification does** (150 ms; operator, corrected 2026-11-25 -- "1 s" was
the hold, not the fade). A key shows it at full opacity with no fade-in;
another key during the hold or the fade brings it back at once. The fade is the window
manager's, a tween of the surface's opacity -- composite, not repaint (the
card does not redraw per frame). E6 hides a surface with a fixed 120 ms
fade; F5 adds two optional entry fields, **`show_fade_ms`** and
**`hide_fade_ms`** (default 120, today's), which the WM reads for a
surface's show and hide, so the OSD's entry asks for 0 and 150 (the WM's default tween, a
notification's). The OSD asks to hide 1 s after the last key (`visible: false`); the fade is
the WM's.

### 2.5 Keys the media-button path does not carry

A PC keyboard sends volume up/down as HID consumer controls, which the input
pipeline turns into media buttons (above); its **mute** key is a consumer
control the pipeline does not map. Some keyboards send keyboard-page
`VOLUME_UP` / `VOLUME_DOWN` / `MUTE` (`fuchsia.input.Key`) instead, which
reach the window manager's input3 interposer as keys. Neither can be
pressed on FEMU. H0a records what the NUC's keyboard sends; the follow-up
is then either a WM hotkey action forwarding to the OSD or nothing.

## 3. Pure logic

`camellia_volume` (shared by the OSD and the applet): the level from a `fuchsia.settings.AudioSettings`
(`MEDIA`'s, else none); the next level for a key (±0.05, clamped to [0, 1],
rounded to the step so repeated presses land on 5% marks; an increase from
muted unmutes); the `Audio.Set` request for a level and mute across every
stream type; the icon for a level; `Echo` (§9.2). Unit-tested. Its
`client` module holds the connections both use: `watch`, `write` and
`watch_output`.

## 4. Routing

| Capability | From | To | Change |
|---|---|---|---|
| `fuchsia.settings.Audio` | parent (session_manager) | `#camellia_wm` -> `#shell` -> panel -> `#audio` | **new** offers; the OSD and the panel's `audio` child use it |
| `fuchsia.ui.policy.DeviceListenerRegistry` | parent | `#camellia_wm` -> `#shell` | **new**; the OSD uses it |
| `fuchsia.media.AudioDeviceEnumerator` | parent | ... -> panel -> `#audio` | **new** to the panel's `audio` child alone |

Every shell surface is offered the first two (a collection offer), as F7's
`Session` was: the list is the machine's (SEC1). The applet's are its own
(F0).

## 5. Performance

Hanging gets on setui's Audio (a change per key press or slider release);
the OSD presents only while shown; hidden, it is parked (E6) and idle.

## 6. Security

- Only the shell's trusted surfaces and the panel's `audio` applet can set
  the volume; apps cannot (setui is not offered to `#elements`).
- Media buttons are low-sensitivity (no key text); offered to `#shell`.
- The OSD takes no keys and no clicks (keyboard `none`, pointer `none`).

## 7. Tests

- **Unit**: `camellia_volume` (level from settings, key steps and clamping,
  unmute on increase, one request for all streams, icons); the applet's and
  OSD's view-free state.
- **Scripted (T3)**, with a volume key injected through `wm-ctl input`
  (`media volume_up` / `volume_down`): `wm-ctl` already drives its
  synthetic keyboard and mouse through `fuchsia.ui.test.input.Registry`,
  which also registers a media-buttons device (`RegisterMediaButtonsDevice`,
  `SimulateButtonPress`) -- one more device for it:
  - `volume_keys`: a key raises the level 5% (setui's value, read through
    `settings-ctl` or Inspect), the OSD shows itself (WM Inspect
    `shell/camellia_osd/shown`) and hides again; a golden crop of the OSD.
  - `audio_applet`: the icon's popup opens; clicking mute mutes (setui) and
    the icon changes (a golden crop); the OSD does **not** show.
- **FEMU QA**: the level survives a reboot (setui's `Restore`); the camellia
  media player's sound follows the slider.

## 8. Decisions (operator, 2026-11-25)

1. **setui owns the volume**: enabled on workbench through Camellia's own
   assembly override (§2.1).
2. **The output picker waits** for a platform API; the output is shown
   read-only.
3. **Keys live in the OSD**: one component -- keys, the change, the
   display. A key pressed during the shell's relaunch at login/logout (about
   a second) is lost.
4. **The OSD shows on keys only**; **5%** a press.
5. **The look**: the Mac OS X overlay -- centred, a semi-transparent card
   with a speaker glyph and a segmented bar; instant on, held 1 s after the last key, a
   notification's 150 ms fade out
   (§2.4).

## 9. Close-out (2026-11-25)

### 9.1 What landed

As designed, with the pieces below.

- **setui's Audio** through `//local`'s `platform.setui.interface`
  (`session/config/setui_interfaces.json`). Assembly's developer overrides
  turn only the paths they list into files, and `platform.setui` was not
  listed, so assembly could not find the file. Fixed by
  `third_party_patches/assembly-setui-paths.patch`. Checked:
  `ffx setui audio` answers with every stream at 0.5.
- **`camellia_volume`**: the pure logic (§3), `Echo`, and `client`:
  - `watch`: setui's volume, as it changes.
  - `write`: one connection, writes in order, and only the newest queued
    value is sent.
  - `watch_output`: the output's name, now and after each device change
    (gain changes ignored).
- **`camellia_osd`**: the card of §2.4. It holds no grants: its entry's own
  values are the overlay layer and pointer `none`. Inspect `root/osd`:
  `shown`, `shows_total`, `level_percent`, `keys_total`.
- **The WM**: `show_fade_ms` and `hide_fade_ms` on any `shell_surface`
  entry. Each is optional, defaulting to 120 ms (`DEFAULT_FADE_MS`, the
  launcher's), and is part of the entry's geometry key.
- **`camellia_audio_applet`**: the panel's static child `audio`, in zone
  `end` before the bell, offered `fuchsia.settings.Audio` and
  `AudioDeviceEnumerator` alone (the panel's test holds this). The wheel
  steps 5% a notch (a touchpad, 40 px a step); a click opens the popup.
  The slider writes at most every 100 ms while dragged, and on release.
  Inspect `root/audio_applet`: `level_percent`, `muted`, `popup_open`.
- **`wm-ctl input 'media volume_up|volume_down'`**: a synthetic
  media-buttons device.
- **Runtime**: the panel passes the wheel on to its applets. The sample
  carries the wheel fields, and each applet's injector declares a scroll
  range: Scenic drops a sample's wheel unless its injector declared one
  (`mouse_injector.cc`).

### 9.2 Found

1. **Writes on separate connections can arrive reversed.** The first cut
   opened a connection per `Set2`, so two quick keys could reach setui in
   either order and the level stuck at the earlier one. Fixed: `client::write`,
   one connection per app, in order.
2. **An echo of an older write pulled the display back**, and the next key
   then stepped from the stale level. Fixed: `Echo` takes only the report
   that matches the pending write. If none comes (a refusal), it settles to
   setui's latest report after the hold (OSD) or 1 s (applet). Unit-tested.
3. **libcosmic's iced `mouse_area` published `on_scroll` twice per wheel
   event**: one `match` arm, then upstream's own block. The bug is
   upstream's (the pristine submodule has it). Fixed in the fork and
   blessed (`third_party_patches/README.md`, patch regenerated).
4. **The panel dropped the wheel on its way to an applet** (§9.1, Runtime).
5. **Open: every wheel event reaches the window manager twice on FEMU**
   (two `MouseSource` events, same timestamp), so every app scrolls double.
   It is older than F5. Each hop sends once:
   - wm-ctl (one `SimulateMouseEvent`);
   - `input_helper` (one report);
   - the pipeline's `mouse_binding` (one wheel event) and
     `mouse_injector_handler` (one inject);
   - Scenic's `MouseSystem` and `MouseSourceBase` (one push).

   Moves are not doubled. Not located; check with a real mouse on the NUC
   (H0a) before chasing it further. `audio_applet` therefore asserts the
   wheel at the clamped ends, not a notch count.
6. A burst of twenty volume keys once lost one press (21 counted); single
   presses never have. The scenario counts the single press.
7. FEMU has no audio output: the popup reads "No output", which is
   correct.

### 9.3 Tests

- Unit:
  - `camellia_volume`: levels, steps, the request, icons, `output_name`,
    `Echo`;
  - the applet's `state.rs`: wheel steps, touchpad remainder, drag rate,
    key-mark steps;
  - wm-ctl's `media` parsing;
  - the WM's fade fields;
  - the panel's catalogue, manifest and offers.
- T3 `volume_keys`:
  - one press shows the OSD once (`shows_total`) in the overlay layer, and
    it hides again;
  - twenty-four down (paced) is 0%, and one up is 5% and unmuted;
  - the applet, a second setui client, agrees.
- T3 `audio_applet`:
  - the wheel to both ends (0%, then 100% and unmuted);
  - the popup's switch mutes and unmutes;
  - the OSD never shows;
  - a golden of the popup (the bar icon's state is Inspect: the translucent
    bar's shade beneath it varies).
- The OSD's card is a transition (it fades), so it has no golden (CLAUDE.md:
  goldens pin settled scenes).

### 9.4 FEMU QA (operator)

- The card's look, centred, and its fade. With the packaged
  `duration_scale` 2.0 the 150 ms fade takes 300 ms on FEMU; the 1 s hold
  (`camellia_osd` `HOLD`) is not scaled.
- The level survives a reboot (setui's `Restore`).
- The applet's slider and switch by hand.
