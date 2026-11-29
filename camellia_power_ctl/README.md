# power-ctl

A simulated battery, for the tests and for QA on machines without one. It
drives battery_manager's `fuchsia.power.battery.test.BatterySimulator`, so the
panel's power applet shows whatever battery you describe.

The simulator is offered to `toolbox` only, so the tool runs there:

```sh
ffx component explore toolbox -l namespace \
  --tools fuchsia-pkg://fuchsia.com/camellia_power_ctl -c "power-ctl battery 54 discharging 185"
```

| Command | Effect |
|---|---|
| `power-ctl battery <percent> <charging\|discharging\|full> [minutes]` | simulate a battery; minutes is the time to full when charging, the time left otherwise |
| `power-ctl real` | stop simulating: the real battery, or none |
| `power-ctl get` | print what battery_manager reports |

The x64 board's built-in fake battery is removed
(`third_party_patches/x64-board-no-fake-battery.patch`), so FEMU and the NUC
report no battery unless this tool simulates one.

## Tests

`fx test camellia_power_ctl_tests`. The golden scenarios `power_battery` and
`power_charging` use it.

## Design

[documentation/f3_power.md](../documentation/f3_power.md) §3.
