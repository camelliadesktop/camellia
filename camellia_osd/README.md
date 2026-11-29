# camellia_osd

The on-screen display for the volume keys: a semi-transparent rounded card
in the middle of the screen with a speaker glyph and a segmented bar, in the
style of the classic Mac OS X overlay.

## What it does

It is hidden until a volume key is pressed. Then it:

1. steps setui's volume by 5% (`camellia_volume::step`), up or down;
2. shows itself at once (`WindowSelf.SetShellProperties { visible: true }`);
3. hides itself 1 s after the last key; the window manager fades it out over
   the shell-surface entry's `hide_fade_ms` (150 ms).

It reads the volume keys from `fuchsia.ui.policy.DeviceListenerRegistry`
(the media buttons) and the volume from `fuchsia.settings.Audio`.

## As a shell surface

It is an ordinary libcosmic app run by the window manager in `#shell`. Its
shell-surface entry places it centred on the display in the `overlay` layer,
above fullscreen windows. It takes no pointer input and no keys, so it holds
no grants to change its own properties beyond showing and hiding.

The panel's audio applet is the other client of the same volume; both share
`camellia_volume`.

## Tests

`fx test camellia_osd_tests`. On the device: the golden scenario
`volume_keys` (each press shows the display and steps the volume, and the
display hides itself again).

## Design

[documentation/f5_audio_volume_osd.md](../documentation/f5_audio_volume_osd.md)
