# B8 + T3 — golden screenshots and scripted scenarios

Mechanical regression cover for Camellia's window manager and shell. Stages
deterministic scenes on a running FEMU, optionally drives them with a scripted
keyboard and mouse (T1's `wm-ctl input`) and waits on what the WM did (T2),
then asserts the WM's Inspect state and/or diffs crops against checked-in
goldens.

Design and the reasoning behind every decision here:
[documentation/b8_golden_screenshots.md](../../documentation/b8_golden_screenshots.md).

## Running

Needs FEMU up (README section 6) and an **empty
desktop** — the harness refuses to stage on top of open windows rather than
closing someone's work.

```bash
cd $FUCHSIA_DIR/src/camellia

python3 testing/golden/test_golden.py           # host-only, no device, <1s
python3 testing/golden/golden_test.py           # every scenario
python3 testing/golden/golden_test.py focus_pair
python3 testing/golden/golden_test.py --list
python3 testing/golden/golden_test.py --self-check
python3 testing/golden/golden_test.py --reset --repeat 3 tiling_swap   # N runs in a row
```

Use `--reset` for an authoritative run (see below); the T3 scenarios assume
the harness config (scale 1.0, motion off, no shell surfaces).

Run `test_golden.py` first. It checks the codec and the comparator with no
device involved, and a green golden run means nothing if the comparator is
broken.

## The scale matrix (C12)

```bash
python3 testing/golden/golden_test.py --matrix                       # all 6 variants x 7 scenes
python3 testing/golden/golden_test.py --matrix --variant light-1.35 ssd --probe
python3 testing/golden/golden_test.py --matrix --repeat 3            # the acceptance
python3 testing/run_all.py --only matrix                             # as a run_all stage (opt-in)
```

`matrix.toml` runs a small set of scenes (an SSD and a CSD window, a focus
pair, a hovered control, a toast, the launcher, the dock) under the shipped
Camellia themes at 1.0, 1.35 and 2.0. Each variant is a session restart,
because the scale is startup-only, so the whole matrix takes about 10
minutes. A scene borrows its staging from a base scenario and has its own
crops, which are **anchored**:
- `at` names a marked window or `"display"`;
- `corner` names a point on it;
- `rect` is in design units scaled by the variant's scale.

One definition therefore serves every scale. Goldens live under
`goldens/matrix/<variant>/<scene>/`. The same `at` / `corner` / scaled
coordinates work in the base suite's steps and crops, where the scale is
1.0 and nothing changes. Run the matrix before committing anything that
touches chrome, themes or scale.

## Comparing two renderers (`golden_of`)

A crop with `golden_of = "<scenario>"` is compared with that scenario's golden
of the same name instead of one of its own, and is never written by
`--update`. W3a uses it to hold the Gallery's tiny-skia rendering
(`gallery_cpu_gpu`) to its wgpu rendering (`gallery_gpu`): the two
rasterisers may differ in antialiasing, within the crop's `tolerance` /
`budget`, but not in colour or layout.

## Apps that decline a close (`remove`)

`{ close = "<app id>" }` asks each window to close and waits for none to be
left; an app that confirms a close (the multi-window fixture) declines and
stays running, and the next launch only brings it forward. `{ remove = "<app
id>" }` destroys its element instead (named by its id, however it was
launched). W4's `gpu_windows*` scenarios tear down this way.

## When a golden fails

Artifacts land in `failures/<scenario>/<crop>.{golden,actual,diff}.png`. The
diff is a heatmap, not a subtraction: unchanged pixels are the golden in dimmed
grey so you can see where in the chrome you are, over-tolerance pixels are
amber, and hard failures are magenta.

If the change was intended:

```bash
python3 testing/golden/golden_test.py --update focus_pair
```

Commit the regenerated PNGs **in the same commit as the change that caused
them**. A golden updated on its own is indistinguishable from a regression
someone waved through.

## Adding a scenario

1. Add it to `scenarios.toml` with `rect = [0, 0, 0, 0]` placeholders.
2. `golden_test.py --probe <name>` stages the scene and writes the full frame
   plus each chosen crop to `failures/`.
3. Read the rectangles off that frame, fill them in, `--probe` again to check.
4. `--update <name>` to capture, then run once more to confirm it passes.

Scenes are staged by launch order (the last app launched holds focus, and an
app's `--name` becomes its window title, which is how titles stay
deterministic), then driven by `steps` (T3):

```toml
steps = [
  { mark = { as = "w", app = "org.camelliadesktop.CosmicHello" } }, # name a window
  { drag = [200, 5, 700, 305], at = "w" },                          # relative to it
  { window = { mark = "w", moved = [500, 300] } },                   # wait for the result
  { chord = "Mod+Shift+F" },
  { window = { mark = "w", state = "maximized", rect = [0, 0, 1920, 1080] } },
]
teardown = [{ chord = "Mod+Shift+F" }]
```

Input steps (`chord`, `key`, `type`, `click`, `rclick`, `dclick`, `move`,
`drag`, `input`) wait until the WM has handled them; assertion steps
(`window`, `windows`, `value`, `still`) wait for a condition and fail on
timeout; `wm`, `close` and `mark` round it out, and `notify` posts a
notification mid-scenario (the scenario-level `notify` posts before the steps). **Write coordinates relative
to a marked window** -- placement carries over between scenarios and the BSP
tree's choice of cell is its own. A scenario with steps and no crops takes no
screenshot. Full vocabulary: the comment at the T3 section of
`scenarios.toml` and `documentation/t2_t3_waits_and_scenarios.md`. A click
on an app must be followed by a frame before the pointer leaves it (T1 design
doc 7.3).

Three more scenario keys arrived with E5's `toast` scenario, the first golden
of a popup:

- `config = "<RON fragment>"` -- applied live through `settings-ctl` before
  the apps and undone (by re-applying `config/golden.ron`) after. The base
  config pins **no shell surface**, so a scene that needs the panel says so
  here rather than changing the base every other scenario was captured under.
- `notify = ["<notify-ctl notify args>", ...]` -- posted after the apps
  settle, dismissed and cleared at teardown. Order against the panel's
  launch does not matter: the daemon holds a notification until the applet
  shows it (`MarkShown` starts its timer), so an early post simply appears
  when the applet arrives.
- `stable_regions_only = true` -- judge frame stability on the scenario's
  crops rather than the whole frame. A panel's clock changes a digit every
  second, so with one up a whole frame is never identical three times
  running, while the crops are perfectly still.

## `--reset`, and when a run is authoritative

`--reset` does two extra things: it destroys every element in the session
(reaching windows launched without a `--name`, which `ffx session remove`
cannot), and it **restarts the session** after installing the harness config.

The restart is not housekeeping. Since G3 the WM's configuration comes from the
settings provider (`camellia_settings`) by hanging get, and the harness works
by writing that provider's **override store** — but the provider reads its
store at start, and the WM takes its scale at bring-up (startup-only, G1). So
a restart is what makes the harness's deltas live. Without `--reset`, goldens
are captured against whatever the provider was serving when the run began; the
harness checks that its store was empty (or already the harness's own) and
warns otherwise.

So: **a plain run is fine for day-to-day work; use `--reset` when the result has
to be authoritative** (before capturing goldens, or when a failure is
surprising). It restarts again on the way out, so your own config is live, not
just back on disk.

## What the harness touches, and gives back

For the duration of a run it installs `config/golden.ron` as the settings
provider's override store (`config.ron` in `camellia_settings`'s `/data`, over
`ffx target ssh`) and clears the WM's `window_states.json`, so goldens pin the
shipped defaults and A2's cascade placement rather than whatever you last
tuned. Both are restored on the way out, including after a failure.

`config/golden.ron` is a **fragment**, not a copy: three deltas (scale 1.0,
motion off, no shell surface) that the provider layers over its compiled-in
`defaults.ron`. A change to a packaged default is therefore a golden failure by
construction, and this file never needs re-copying — **change the default,
re-run with `--update` in the same commit.**
