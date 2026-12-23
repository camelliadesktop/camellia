# wm-ctl

A host-driven `camellia.window.WindowManager` client, `settings-ctl`'s
shape: not a component, a binary run inside a shell surface's namespace,
where the privileged protocol is routed.

```sh
ffx component explore core/session-manager/session:session/camellia_wm/shell:dock \
  -l namespace --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
  -c 'wm-ctl toggle launcher'
```

Verbs: `show|hide|toggle <surface>`, `settings` (U7: open the Settings application), `store` (P5: open the Store), `monitor` (M1: open the System Monitor), `windows`, `activate|minimize|close
<id>`, `workspace <n>`. It exists because no input can be synthesised on
FEMU: the verbs a button or a chord would send are sent from here instead.
B8's `launcher` scenario uses it (from the launcher's own namespace).

## `wm-ctl input` -- a scripted keyboard and mouse (T1)

Drives a virtual keyboard and mouse through
`fuchsia.ui.test.input.Registry`, which `core/ui/input-helper` exposes on
images built with `platform.ui.with_synthetic_device_support` (T0; set in
`//local:camellia_standalone`, eng/userdebug only). Run it from **`core/ui`
with the default explore layout** (not `-l namespace`), so the protocol is
at `/exposed`:

```sh
ffx component explore core/ui \
  --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
  -c "wm-ctl input 'click 400 300; chord Mod+Shift+F'"
```

One run is one device lifetime: a script can hold `Mod` across a drag
(`down Mod; drag 500 400 900 400; up Mod`), and anything still held at the
end is released. Steps are separated by `;`:

| Step | Meaning |
|---|---|
| `key K`, `down K`, `up K` | press+release, press, release |
| `chord A+B+K` | press in order, release in reverse |
| `type TEXT` | US ASCII text entry (no `;`) |
| `home`, `move X Y`, `rmove DX DY` | cursor; `move` is absolute physical pixels and homes first |
| `press [B]`, `release [B]`, `click [B] [X Y]`, `dclick [X Y]` | buttons `left` (default), `right`, `middle` |
| `drag X0 Y0 X1 Y1 [N] [MS]` | left drag in N moves (12) MS apart (16) |
| `scroll V [H]` | wheel detents |
| `wait MS` | sleep (a stopgap until T2's deterministic waits) |
| `media volume_up` / `volume_down` | press a volume key on a synthetic media-buttons device (F5; what the OSD listens to) |

`Mod` is `LEFTALT` unless `--mod KEY` says otherwise; `-v` prints each
report. Relative motion is applied 1:1 and the cursor is clamped to the
display, so positions are exact after homing; check one with
`ffx inspect show core/session-manager/session\:session/camellia_wm:root/input`
(`mouse_x`, `mouse_y`, `mouse_buttons`). Design: `documentation/t0_t1_scripted_input.md`.

**Waiting on the result (T2).** After sending everything, `wm-ctl input`
prints what the WM should show once it has handled the run, e.g.
`expect mouse=400,300 buttons=0x0 keys=6` (`mouse=-`: no mouse report;
`?`: moved without homing). `testing/golden/waits.py::run_input` waits for
exactly that -- pointer, buttons, `keys_processed_total` -- plus no running
transition, so a host script never sleeps. Name the target (`ffx -t
fuchsia-emulator ...`): without it every `ffx` call waits out a 2 s discovery
timeout. Design: `documentation/t2_t3_waits_and_scenarios.md`.

**Leave a frame after a click on an app before moving off it** (`click X Y;
wait 100; move ...`): iced judges a batch of events against one cursor state,
so a release and a leave in the same frame lose the click (design doc §7.3).
