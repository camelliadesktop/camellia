# camellia_volume

The system volume as Camellia presents it, shared by the panel's audio
applet (`camellia_audio_applet`) and the volume keys' on-screen display
(`camellia_osd`).

setui (`fuchsia.settings.Audio`) owns the volume, and keeps a level and mute
**per stream**. A desktop shows **one**: Camellia writes the same level and
mute to every stream in one `Set2`, and reads the `MEDIA` stream's as *the*
level.

## API

- **`lib.rs`** (pure): `Volume` and `of(settings)`; `step(volume, ±1)` (onto
  the 5% marks, clamped to 0-100%; a step up unmutes, a step down keeps a
  mute); `request`,
  the `Set2` for a volume; `icon`, `percent` and `lit` (the OSD's lit
  segments); `Echo`, which tells setui's echo of our own write from a change
  made elsewhere; `output_name`, the output device's name.
- **`client.rs`**: the connections. Watch setui's volume, write it, watch the
  output's name. Plain futures that each caller runs on its own executor (for
  a libcosmic app, the runtime's worker, `shell::run_on_worker`).

Setting the volume needs `Audio` in setui's interface list; Camellia's
assembly override provides it (`session/config/setui_interfaces.json`).

## Tests

`fx test camellia_volume_tests`. On the device: the golden scenarios
`volume_keys` and `audio_applet`.

## Design

[documentation/f5_audio_volume_osd.md](../documentation/f5_audio_volume_osd.md)
