# camellia_power_applet

F3: the panel's battery, or mains. A static child of `camellia_panel`
(`power`, zone `end`, after the network).

- With a battery: a drawn glyph (cosmic-icons has no level icons), filled
  in proportion to the level; the accent colour while charging, red at 10%
  or below. The popup: the level, charging or time left, the power source.
- Without one (a desktop, the NUC): the mains plug (`ac-adapter-symbolic`);
  the popup says "On mains power".

One client of `fuchsia.power.battery.BatteryManager`. The x64 board's fake
battery is removed (`third_party_patches/x64-board-no-fake-battery.patch`),
so a desktop reports none; scenarios simulate one with `power-ctl`.

Pure logic: `src/power.rs`. Inspect:
`root/power_applet/{state, level_percent, charging, popup_open}`.

Design: [documentation/f3_power.md](../documentation/f3_power.md).
