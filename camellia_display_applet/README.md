# camellia_display_applet

F10: how the desktop looks and arranges windows. A static child of
`camellia_panel` (`display`, zone `end`), shown by default.

A click opens the popup: Light, Dark or Auto; tile windows (what `Mod+Space`
does); keep the screen on (no idle lock and no screen-off, until logout or until
the applet stops).

It holds no state: the mode comes from `camellia.settings.Theme` and changes by
`ModeManager`, the switches are `camellia.window.DesktopControl`'s. Inspect:
`root/display_applet/{mode, tiling, keep_screen_on, popup_open}`.

Design: [documentation/f10_display_applet.md](../documentation/f10_display_applet.md).
