# camellia_audio_applet

F5: the panel's volume. A static child of `camellia_panel` (`audio`, zone
`end`, before the bell), a client of setui's `fuchsia.settings.Audio`.

- The icon shows the level and mute (`audio-volume-{muted,low,medium,high}`).
- The wheel over it steps the volume 5% a notch, as a volume key does.
- A click opens the popup: the level slider (written while dragged, at most
  every 100 ms, and on release), the mute switch, and the output's name
  (`fuchsia.media.AudioDeviceEnumerator`, read-only: no platform API chooses
  the output).

The pure parts are `camellia_volume` (levels, steps, the request, the
icon, `Echo`) and `src/state.rs` (the wheel, the drag rate). Inspect:
`root/audio_applet/{level_percent, muted, popup_open}`.

Design: [documentation/f5_audio_volume_osd.md](../documentation/f5_audio_volume_osd.md).
