# T0 + T1 — Synthetic input in the product, and `wm-ctl input`

Tasks: [ROADMAP.md](../ROADMAP.md) Epic T (complete), **T0** (put synthetic input
devices in the product) and **T1** (a scripted keyboard and mouse). Written
2026-10-22, before any code, per [DEVELOPMENT_RECIPE.md](../DEVELOPMENT_RECIPE.md).

## 0. Platform facts, verified in source first

Each of these was read in the tree on 2026-10-22. Two of them change the
roadmap's plan.

1. **The switch exists and is eng/userdebug only.**
   `platform.ui.with_synthetic_device_support`
   (`src/lib/assembly/config_schema/src/platform_settings/ui_config.rs:92-94`)
   makes assembly pick the bundle
   `ui_package_eng_userdebug_with_synthetic_device_support` instead of
   `ui_package_eng` (`src/lib/assembly/platform_configuration/src/subsystems/ui.rs:52-76`).
   On a `user` build the flag is ignored: that branch always takes
   `ui_package_user_and_userdebug`.
2. **The bundle is the normal `ui` realm plus one child.**
   `src/ui/meta/ui_with_synthetic_device_support.cml` `include`s `ui.cml`
   unchanged, adds `input-helper`, offers it scene_manager's
   `fuchsia.input.injection.InputDeviceRegistry`, and **exposes**
   `fuchsia.ui.test.input.Registry` from `core/ui`. Nothing else in the UI
   stack changes.
3. **Nothing routes `Registry` past `core/ui`, and we do not need it to.**
   `ffx component explore`'s default layout (`NestAllInstanceDirs`,
   `src/sys/tools/debug-dash-launcher/src/launch/component.rs:62-67`) mounts
   the explored instance's **exposed** directory at `/exposed`. A tool run
   with `ffx component explore core/ui --tools ...` therefore reaches
   `/exposed/fuchsia.ui.test.input.Registry` directly. **This replaces T1's
   "route `Registry` to wm-ctl"**, and it is the better design on security
   grounds as well (§4): no session component, shell surface included, can
   ever synthesise input.
4. **Relative mouse motion is 1:1 and the cursor is clamped, so absolute
   positioning is open-loop.** `input-helper` declares `movement_x/y` as
   unitless counts in [-1000, 1000]
   (`src/ui/testing/input_helper/src/input_device_registry.rs:153-160`);
   `mouse_binding.rs:474-478` forwards the counts unscaled;
   `mouse_injector_handler.rs:385-402` adds them to one **global**
   `current_position` (not per device) and clamps it to
   `[0, display_size]`. There is no acceleration anywhere on the path. So
   "home" is a run of `(-1000, -1000)` reports that pins the cursor at
   `(0, 0)`, and after that the position is known exactly. **T1's planned
   closed loop (read `last_mouse_sample`, correct, repeat) is unnecessary.**
   The WM's `last_mouse_sample` stays the *check*, not the control.
5. **The clamp is inclusive, which is E3's `y = 1080`.** `Position::clamp`
   to `display_size` lets the cursor reach `x = width`, `y = height`, one
   past the last pixel. E3 §12.6 measured it; this is the line that does it.
   A script can therefore address the bottom-right edge, and a `move` past
   the display is silently clamped.
6. **A held modifier is a property of the report, not of timing.**
   `Keyboard.SimulateKeyEvent` (`text.fidl:40-42`, API level 32+) takes the
   **set of keys currently down**; the pipeline diffs consecutive reports
   into press and release events. A report that keeps `LEFT_ALT` in the set
   *is* a held Alt for as long as we like, which FEMU's host keyboard could
   never give us (C6a §12: press and release 0.345 ms apart).
7. **A device lives as long as its channel.** `input-helper` serves each
   `Mouse`/`Keyboard` on a task that ends when the client closes it, and the
   pipeline then drops the device. A press left down when the tool exits is
   not guaranteed to be released, so **the tool releases everything it holds
   before exiting**, on success and on error.
8. **Registering waits for the pipeline.** `register_keyboard` /
   `register_mouse` reply only after input pipeline has opened the device's
   report reader (`input_helper/src/lib.rs:199-237`), so the first event
   after registration is never dropped. The cost is one round trip per
   device per run; devices are registered lazily, only if the script needs
   them.

9. **A reply is not a read receipt** *(found on device)*. `Simulate*`
   replies once the report is queued on an unbounded channel
   (`input_helper/src/input_device.rs:82`), not once the pipeline has read
   it, and closing the device can drop what is still queued. On FEMU the
   last report of a run was lost often enough to fail the drag check. The
   tool therefore holds its devices open for `TEARDOWN_GRACE` (250 ms) after
   the last report. There is no receipt to wait on; T2's WM counter is the
   real fix.
10. **Button identifiers mean nothing; their order does** *(found on
    device)*. `fuchsia.ui.pointer.MouseDeviceInfo.buttons` is "button
    identifiers issued by the device, in priority order". A HID mouse issues
    `1, 2, 3`; `input-helper` issues `0, 1, 2`
    (`MouseButton::First.into_primitive()`). The WM and both client runtimes
    hard-coded `1` = primary, so the virtual left press arrived as button 0,
    which no WM path treats as primary: **no title-bar drag started at all**,
    and a virtual right click would have reached apps as *left* (winit's
    `try_from_u8(1)`). See §7.2 for the fix.

**Note (T2, 2026-10-23):** `root/input/last_mouse_sample` named below was
replaced by integer `mouse_x`, `mouse_y`, `mouse_buttons`, written once a
sample is handled (`t2_t3_waits_and_scenarios.md` section 2). The T1 text is
kept as written.

## 1. Goals and non-goals

**Goals**

- **T0:** FEMU (and the NUC on eng) boots with `core/ui/input-helper`, by one
  setting in `//local:camellia_standalone`, blessed.
- **T1:** `wm-ctl input <script>` drives a virtual keyboard and mouse:
  `key`, `down`/`up`, `chord Mod+Shift+L`, `type`, `home`, `move`, `rmove`,
  `press`/`release`, `click`, `dclick`, `drag`, `scroll`, and `wait`.
- One process runs a **whole script**, so a gesture that spans steps (hold
  `Mod`, drag, release) is one device lifetime.
- The parser and the lowering to device reports are **pure** and unit-tested
  on the host-independent test runner.

**Non-goals**

- Deterministic waits (T2). `wait <ms>` exists as a stopgap and is documented
  as such; T2 replaces it with "the WM consumed sample N".
- Scenario steps in the B8 harness (T3) and hermetic `fx test` e2e (T4).
- Touch. G4 deliberately does not interpose touch, so there is nothing of
  ours to test through it yet.
- Reading the WM's configured `mod_key`. The tool has no settings
  capability in `core/ui`'s namespace; `Mod` means `LEFTALT` (the packaged
  default) and `--mod KEY` overrides it.

## 2. Architecture

```
host                       device
----                       ------
ffx component explore core/ui --tools fuchsia-pkg://fuchsia.com/camellia_wm_ctl \
    -c "wm-ctl input 'chord Mod+Up'"
        |
        v
  wm-ctl (dash tool, core/ui's dirs nested)
    script.rs  parse -> Steps -> lower -> Actions      (pure)
    input.rs   Actions -> /exposed/fuchsia.ui.test.input.Registry
                 RegisterKeyboard / RegisterMouse (lazily)
                 Keyboard.SimulateKeyEvent{pressed_keys}
                 Keyboard.SimulateUsAsciiTextEntry
                 Mouse.SimulateMouseEvent{buttons, movement, scroll}
        |
        v
  core/ui/input-helper -> InputDeviceRegistry -> scene_manager's input pipeline
        |                                             |
        | keys: input3 -> focused view (camellia_wm, the interposer)
        | mouse: pointerinjector -> camellia_wm's infinite hit region (G4)
        v
  camellia_wm handles it exactly as a physical device
```

The WindowManager verbs (`windows`, `activate`, ...) keep their own explore
target (a shell surface, `-l namespace`). Input uses `core/ui` with the
default layout. Two targets for two privileges is deliberate (§4).

**Where `Registry` is looked up.** `/svc/fuchsia.ui.test.input.Registry`
first, if a future routing puts it in a namespace, then
`/exposed/fuchsia.ui.test.input.Registry`. A missing protocol produces an
error that names T0 and the explore target, because the failure otherwise
reads as a FIDL `PEER_CLOSED` and says nothing.

### 2.1 Script language

Steps are separated by `;` or newlines; words by whitespace; key names are
case-insensitive.

| Step | Meaning |
|---|---|
| `key K` | press and release `K` |
| `down K` / `up K` | press / release and keep the rest of the held set |
| `chord A+B+K` | press `A`, `B`, `K` in order, release in reverse; keys already held by `down` stay held |
| `type TEXT` | `SimulateUsAsciiTextEntry` (rest of the step; one pair of quotes stripped; cannot contain `;`) |
| `home` | pin the cursor at `(0, 0)` |
| `move X Y` | absolute, physical pixels; homes first if this run has not |
| `rmove DX DY` | relative |
| `press [B]` / `release [B]` | `left` (default), `right`, `middle` |
| `click [B] [X Y]` | optional move, then press + release |
| `dclick [X Y]` | two left clicks, back to back |
| `drag X0 Y0 X1 Y1 [N] [MS]` | move, press left, N equal moves (default 12) MS apart (default 16), release |
| `scroll V [H]` | wheel detents |
| `wait MS` | sleep (T1 stopgap, removed by T2) |

`Mod` resolves to `--mod` (default `LEFTALT`); `Shift`, `Ctrl`, `Alt`,
`Meta`/`Super` resolve to the left-hand keys. A drag paces its moves because
the WM's D7 resampler and C6a's grab logic are written for a pointer that
moves over time, and a 12-sample burst in one frame is a case no human
produces; `0` ms is allowed for tests that want the burst.

### 2.2 Lowering

`Lowerer` holds the ordered set of held keys, the pressed buttons and the
pointer position (`None` until homed). Every `Step` lowers to a list of
`Action`s, each of which is exactly one FIDL call:

- `Keys(Vec<Key>)` — a full held-set report.
- `Text(String)`.
- `Mouse { buttons, dx, dy, scroll_v, scroll_h }` — a full report; a move
  further than 1000 counts on either axis is split into reports of at most
  1000.
- `Wait(ms)`.

`finish()` appends the releases (§0.7). The executor keeps the last report
it sent per device and on any error sends an empty report to each device it
registered before returning the error.

## 3. Performance

Not on any hot path: a host tool. Each run costs one `ffx component explore`
launch (~1 s, dominated by ffx) and one registration round trip per device.
That launch cost is why a script runs many steps in one process; T3 will
batch a scenario's input into as few runs as its assertions allow.

## 4. Security

- **Eng/userdebug only, by construction** (§0.1): assembly ignores the flag
  on `user`, so a shipped image has no `input-helper`.
- **No session component can synthesise input.** The roadmap's plan routed
  `Registry` into the session for `wm-ctl` to `use` from a shell surface's
  namespace; that would have handed it to every member of `#shell` (the
  panel, the dock, the launcher, applet hosts). Reaching it through
  `core/ui`'s exposed directory needs `ffx` and `RealmQuery`, i.e. a
  developer at the host, which is exactly the population that should have
  it. No `.cml` in `//src/camellia` changes.
- `wm-ctl` remains a tool binary, not a component, and holds only what the
  explored instance exposes.

## 5. Out-of-tree changes

One: `//local/BUILD.gn`'s `camellia_standalone` gains

```gn
platform = {
  ui = {
    with_synthetic_device_support = true
  }
}
```

blessed to `third_party_patches/local-BUILD.gn`. The `camellia_web_view`
override does not get it (it is a separate, blocked experiment).

## 6. Tests

- **Unit (`camellia_wm_ctl_tests`, in `//src/camellia:tests`):** parsing of
  every step, key aliases and `Mod`, errors with the step number; chord
  report sequences, including a chord under a held `down`; `move` homing once
  per run and chunking at 1000; `drag` interpolation ending exactly on the
  target with the button held throughout; `finish()` releasing keys and
  buttons; `type` keeping its spaces.
- **Device (T0 acceptance):** after a fresh boot,
  `ffx component show core/ui/input-helper` resolves; a `wm-ctl input` run
  moves `root/input/mouse_samples_total` and sets
  `root/input/last_mouse_sample` to the commanded point (closing the loop
  once, by hand, in place of a throwaway probe), and a key reaches the
  focused app.
- **Device (T1 acceptance):** `chord Mod+Up` maximizes the focused window
  (`wm-ctl windows` shows `MAXIMIZED`) and `drag` moves a window, ten times in
  a row each.

## 7. Results (2026-10-22, FEMU, `workbench_eng.x64`)

### 7.1 Acceptance

- **T0:** the assembled image carries the
  `ui_package_eng_userdebug_with_synthetic_device_support` bundle;
  `ffx component show core/ui/input-helper` lists it (unresolved until first
  use, as designed). A `wm-ctl input 'move 400 300'` run moved
  `root/input/mouse_samples_total` 0 -> 19 and set `last_mouse_sample =
  400,300` exactly, so open-loop positioning (§0.4) holds.
- **T1:** `chord Mod+Up` **10/10** (alternating `MAXIMIZED`/`NORMAL` read back
  with `wm-ctl windows`); `drag 300 106 900 406` and back, by a CSD window's
  drag band, **10/10** (`hover_target` is the window's `Title` at the
  destination and not at the origin, with 10 `Begin move grab` in the log);
  five one-click runs on cosmic_hello_app's `+`, each re-entering at the
  pixel the last one left from, **5/5** (counter 3 -> 8). Canonical buttons
  read on device: left `0x2`, right `0x4`, middle `0x8`.
- Unit tests: `camellia_wm_ctl_tests` (new, 15 cases), plus
  `camellia_wm_tests` and `winit_fuchsia_runtime_tests`, all pass.

### 7.2 Defects found by the first scripted input

1. **WM: a button's identifier was read as its role** (§0.10). Fixed once, at
   decode: `pointer.rs::canonical_button` maps every raw identifier to its
   1-based position in that device's priority list (per device, since FEMU's
   mouse and a virtual one are live together), and the `MouseDeviceInfo` the
   G4 interposer mirrors into each injector `Config` now declares the
   canonical `1..=n`. So every WM consumer (the press-to-grab path, C6a's
   `move_button`/`resize_button`) **and every client the WM re-injects into**
   sees HID numbering whatever produced the event. No client runtime changed
   for it. A HID mouse is unchanged by construction (pinned by a test).
2. **Client runtime: a pointer that re-entered at the pixel it left from was
   never re-announced.** `winit_fuchsia_runtime/src/input.rs` sends
   `PointerMoved` only on a position *change*, and kept the last position
   across an `EXITED`, so after `PointerLeft` the toolkit never learned the
   pointer was back. It now forgets the position on leave. Latent since E3
   added `PointerLeft`; a hand practically never hits it, a script every run.
3. **Tool: the last report of a run could be lost** (§0.9). Fixed with the
   teardown grace.

### 7.3 One authoring rule, not a defect

A click followed **in the same frame** by moving out of the window is lost
by iced: it runs a batch of events against one cursor state, so the release
is judged with the cursor already gone (`PointerLeft`). No hand releases and
leaves a window within one ~90 ms FEMU frame; a script does unless told not
to. Mis-diagnosed for one round as "the first click of each run is lost",
because the experiment that showed it ended every run with `move 700 700`.
**Rule:** leave a frame (`wait 100` today, T2's processed-sample wait later)
between a click on a client and moving off it. Clicks on WM chrome are
unaffected, since the WM handles each sample as it arrives.

### 7.4 What T2 inherits

- `wait` and `TEARDOWN_GRACE` are the only timing in the tool, and both
  exist because there is no "the WM consumed sample N" signal. That is T2.
- Each run costs ~1.2-2 s, almost all `ffx component explore` start-up, so
  T3 should batch a scenario's input into as few runs as its assertions
  allow.
- WindowInfo has no geometry, so the drag check went through `hover_target`.
  `assert_windows` in T3 will want the rect (E0's snapshot or Inspect).
