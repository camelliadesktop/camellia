# T2 + T3 — Deterministic waits, and scripted scenarios in the B8 harness

Tasks: [ROADMAP.md](../ROADMAP.md) Epic T (complete), **T2** (deterministic waits,
no sleeps) and **T3** (a scenario DSL in the B8 harness, and the scenarios B8
recorded as impossible). Builds on T0/T1
([t0_t1_scripted_input.md](t0_t1_scripted_input.md)). Written 2026-10-23.

## 0. Facts that shaped it

1. **Counting samples is fragile; waiting on handled facts is not.** The
   roadmap's T2 said "wait for the WM to consume sample N". On FEMU 9 mouse
   reports produced 19 WM samples (the pipeline emits more than one event per
   report), so a sample count is not something a test can predict. What a test
   *can* predict is the end state: where the pointer is, which buttons are
   down, how many key events were sent, what each window looks like.
2. **The tool already knows the end state.** `wm-ctl input`'s `Lowerer` tracks
   the pointer after homing and every key report it emits, so it can say what
   the WM should show once the script is handled. The host waits for exactly
   that, and never re-implements the script grammar.
3. **`type` has an exact count too.** `input-helper` turns text into a sequence
   of reports (`derive_key_sequence`, `src/ui/testing/input_helper/src/lib.rs`):
   one per character, an extra release report when Shift changes or a key
   repeats, a final empty one. The WM's `input3` events are the differences
   between consecutive reports, which can be two at once (release one key,
   press the next). `script.rs::text_key_events` ports the rule.
4. **Every `ffx` call paid a 2 s discovery timeout.** With no default target,
   `ffx` discovers "the one connected target" on every call and waits out
   `discovery.timeout` (2000 ms) first: an Inspect read cost 2.2 s and an
   `explore` 2.5 s. Naming the target (`-t`) makes them **0.22 s and 0.48 s**.
   This was true of every B8 run since B8; it took a 7 s scripted step to make
   it visible.
5. **Placement is not stable across scenarios.** Within one harness run, the
   second scenario's window came up at `80,80`, not A2's first cascade slot
   `50,50` (cascade and A3's remembered geometry carry over), and a BSP split
   put the same two windows in opposite cells on two runs. Absolute coordinates
   would also break on the NUC's 4K panel. So scenarios refer to **windows**,
   not pixels (section 3.2).
6. **A client-decorated header drag must be paced like a hand.** C6a's
   `WindowSelf.StartMove` is granted only while the press is held. The client
   decides it is a drag only after it sees motion, then asks; a 12-sample
   burst over ~200 ms is over before a FEMU client asks, so nothing moves. At
   30 moves 33 ms apart it moves, by the motion after the grant (the client
   keeps what it saw first): 285-290 px of 300. That is correct WM behaviour,
   and the scenario is written for it.

## 1. Goals and non-goals

**Goals**
- **T2:** the WM publishes, once each event is handled, the facts a test waits
  on; the host waits on them with no fixed sleeps; a 50-step scenario passes
  20/20.
- **T3:** scenario steps in `scenarios.toml` (input, waits, assertions), and
  scenarios for the gaps B8 recorded as impossible, each with a golden or an
  Inspect assertion, three consecutive passes.

**Non-goals**
- **Frame-sequence capture of transitions.** T2's roadmap entry also says
  "visual transition tests run at real scales and capture frame sequences".
  `transitions_active` is the wait for it, but capturing and judging a
  sequence at FEMU's ~11 Hz frame signal is an H0/H6 question (smoothness is
  not an input problem, T7). Not built.
- A hermetic `fx test` runner (T4), the puppet client (T5), one command for
  all of it (T6).

## 2. T2: what the WM publishes

All under the WM's existing Inspect root. **Write-only and written on change**;
see section 4 for cost.

| Path | Type | Written |
|---|---|---|
| `input/mouse_x`, `mouse_y` | int | by the dispatcher **after** a mouse sample's handler returns |
| `input/mouse_buttons` | uint | same; the canonical mask (bit N = button N, 1 = primary, T1) |
| `input/mouse_samples_total` | uint | same (moved from mid-handler) |
| `input/hover_target` | string | only when the target changes |
| `input/keys_processed_total` | uint | after each key event's handler returns, success or not |
| `render/transitions_active` | uint | after each message: D2 transitions in flight |
| `render/popups_open` | uint | after each message: A8 popups (menus, dock labels, toasts) |
| `windows/by_id/<id>/` | node | at the end of each `layout_tiles` (section 2.1) |

`input/last_mouse_sample` (the `"x,y buttons=0x.."` string) is **gone**: it
was `format!`ed on every sample, an allocation on the input hot path against
DEVELOPMENT_RECIPE's own rule, and written half-way through the handler, so
seeing it did not mean the sample had been acted on.

### 2.1 `windows/by_id/<id>`

`<id>` is E0's `WindowInfo.id` (what `wm-ctl windows` prints). Fields:
`app_id` (set once), `state` (`normal|minimized|maximized|fullscreen|snapped`),
`focused`, `workspace`, `visible` (placed by the last layout pass), and
`x, y, w, h` (the outer rect, title bar included, of the last pass that placed
it; a minimized window keeps its last rect). `window_inspect.rs` holds the
nodes and writes each property only when it changed; a window that goes takes
its node with it. Driven from `layout_tiles` because every change to these
facts runs through it (D4 made focus a layout input; A6 state changes and
workspace switches lay out). The app id is built only for a window the mirror
has not seen, so a pass with no new window copies no strings.

### 2.2 `wm-ctl input` says what to wait for

After every report has been sent, `wm-ctl input` prints one line:

```
expect mouse=400,300 buttons=0x0 keys=6
```

`mouse` is `-` when the run sent no mouse report and `?` when it moved without
homing (position unknown). `keys` counts key events exactly (section 0.3).
`waits.run_input` reads `keys_processed_total` before the run, runs it, and
waits until the counter has advanced by `keys`, the pointer is at `mouse`
(clamped to the display, inclusive) with `buttons`, and
`transitions_active == 0`.

### 2.3 `waits.py`

Every wait polls the WM's Inspect tree (one `ffx inspect` call, which is the
only pacing) until a condition holds, and on timeout raises naming the
condition and the last value seen: `wait_until`, `wait_window`, `wait_value`,
`wait_contains`, `wait_still`, `mark_window`, `run_input`. No `time.sleep`.

`device.py` names the target on every call (section 0.4): `$FUCHSIA_NODENAME`,
else the single connected target, else an error.

## 3. T3: scenario steps

### 3.1 Vocabulary

Steps run after staging. Each is a one-key table, optionally with `at`.

- **Input**, each waiting via `run_input`: `chord`, `key`, `type`, `click`,
  `rclick`, `dclick`, `move`, `drag = [x0, y0, x1, y1, moves?, ms?]`, and
  `input` (a raw `wm-ctl input` script).
- **Assertions**, each a wait that fails on timeout: `window` (a window
  matching `app`, `state`, `focused`, `workspace`, `visible`, `rect`, `near`;
  `count` = how many), `windows` (the window count), `value` (an Inspect
  value: `equals` or `contains`), `still`.
- **Other**: `wm` (a WindowManager verb), `close` (close an app's windows by
  app id, for windows a scenario launched from the dock or launcher, which
  `ffx session remove` cannot name), `mark` (section 3.2).
- **Scenario keys**: `steps`, `teardown` (undoes WM state that outlives the
  windows, such as tiling mode or the active workspace; best effort),
  `repeat_steps`. A scenario with no crops takes no screenshot.
  `--repeat N` runs the selection N times in a row.

### 3.2 Windows, not pixels

`mark = { as = "w", <window match> }` names the one matching window and
records its id and rect. Then:
- `at = "w"` on an input step offsets its coordinates by that window's
  **current** top-left; offsets past the display clamp to its edge, which is
  how "drag to the left edge" is written;
- `window = { mark = "w", moved = [dx, dy], resized = [dw, dh] }`, or
  `moved_near = [dx, dy, tol]`, checks against the recorded rect;
- a crop with `at = "w"` follows the window.

Absolute rects remain for what really is absolute: maximized, snapped and
fullscreen geometry, and tiling cells. Tiling scenarios mark the cells
(`mark = { as = "left", rect = [0, 0, 956, 1080] }`) instead of assuming
which window the BSP tree put where.

### 3.3 Scenarios added

| Scenario | Covers | Checked by |
|---|---|---|
| `window_states` | A6: maximize, snap left/right, restore, fullscreen, minimize, restore-last (19 steps) | Inspect |
| `maximized_ssd` | a chord-only state on screen: controls + rounded corner at the display edge | golden |
| `drag_move` | move by the WM drag band, and back | Inspect |
| `drag_snap` | A6 drag-to-edge snaps; `Mod+Down` restores the size | Inspect |
| `edge_resize` | resize from the right edge, and back | Inspect |
| `csd_header_drag` | C6a: drag by libcosmic's own header (`StartMove`) | Inspect (`moved_near`) |
| `tiling_swap` | A14 swap by header drag, D2e swap by chord | Inspect (marked cells) |
| `workspaces` | D5: switch, carry a window, come back | Inspect |
| `control_hover` | C8: hover lights the close chip | golden + `chips_lit` |
| `launcher_keyboard` | E4: `Mod+Enter`, type a filter, `Enter` launches | Inspect |
| `dock_click` | E3: a favourite click launches it | Inspect |
| `dock_label` | E3: hover opens the label | golden + `popups_open` |
| `dock_menu` | E3: right-click opens the menu; Escape closes it | golden + `popups_open` |
| `t2_fifty_steps` | T2's acceptance: a 10-step cycle x5 | Inspect |

## 4. Performance

Production cost of section 2 per event:
- a mouse sample: three integer writes and one increment into the Inspect
  VMO, **replacing** a `format!` allocation and a string write; the hover
  string is now written only on change (it was written every sample);
- a key event: one increment;
- per message: two gauge writes;
- per layout pass: one walk of the window model, one small `Vec`, and per
  window a comparison and only the properties that changed (a drag writes two
  integers per frame for the one window moving). New windows create one node.

Inspect writes are atomic writes into a shared VMO: no IPC, no syscall on the
WM's side, and reading costs the reader. Kept in release builds: they double
as production diagnostics, like the rest of the tree.

## 5. Security

No capability, protocol or routing change. Inspect is readable by anything
with `ArchiveAccessor` (developer tools), which already sees the WM's tree;
the new fields add window app ids and rects, which E0's `WatchWindows`
already gives the shell. No titles are published.

## 6. Tests

- **WM unit (`camellia_wm_tests`):** `window_inspect.rs` asserts the published
  tree with `diagnostics_assertions` (nodes appear, update, keep their app id,
  keep the last rect when unplaced, disappear with the window).
- **wm-ctl unit (`camellia_wm_ctl_tests`):** the `expect` line, canonical
  masks, and `text_key_events` against hand-worked `input-helper` sequences
  (`ab`, `aa`, `A`, `Ab`, `!`).
- **Host (`test_golden.py`, 34 tests, no device):** `parse_expect` and its
  clamp, window matching with marks / `moved` / `moved_near`, step-to-script
  translation, `at` offsets and clamping, and that every step kind in
  `scenarios.toml` is known.
- **Device:** section 7.

## 7. Results

FEMU (`camellia_emu_large`, 1920x1080, swiftshader), 2026-10-23.

### 7.1 Runs

- **T2:** `t2_fifty_steps` (50 steps, no sleeps) **20/20** (`--repeat 20`).
- **T3:** the whole set -- B8's seven scenarios and the fourteen T3 ones,
  `t2_fifty_steps` included (21 in `scenarios.toml`) -- **passed three
  consecutive runs** (`--reset --repeat 3`: `PASSED: 21 scenario(s) x 3
  runs`). Every crop at `worst=0` except the launcher's `field_left` at
  `worst=1` in runs 2-3 (inside tolerance).
- **Unit:** `fx test //src/camellia` 24/24 packages; host harness 34/34.

Getting to three clean runs took two harness fixes (7.2, items 5-6). The
first acceptance attempt passed run 1 and failed runs 2-3, which is what
`--repeat` is for: a single pass cannot see state one scenario leaves for
the next.

### 7.2 Findings

1. **`ffx` discovery timeout** (section 0.4): naming the target cut a
   scripted step from ~7 s to ~0.9 s. Every B8 run before this paid it.
2. **The speed-up broke B8's stability check.** It counted *N identical
   captures in a row*; at 0.2 s a capture, three identical frames happen
   inside a still-running animation or between a caret's blinks. Stability is
   now **time-based**: the frame (or the scenario's regions) must hold for
   5 s. `dock` and `launcher` also set `stable_regions_only`, and the
   launcher's `top` crop was split around the text caret (`field_left`,
   `field_right`, `rows`), so the blink is never inside a compared region.
3. **A CSD header drag must be paced** (section 0.6): 30 moves 33 ms apart.
4. **iced batches one frame's events against one cursor state**: a click
   and a leave in the same frame loses the click. A scenario authoring rule
   (hold the pointer still over a target for a frame), not a defect.
5. **Remembered geometry leaked between scenarios.** A3 restores an app's
   last rect by URL, and the harness cleared `window_states.json` only per
   session. Within one run B8's scenarios come first and never saw it; in
   run 2 every window opened where run 1's drags left it (`y = 680`), so
   drag targets clamped at the display edge and six goldens moved. `clear`
   now removes the file after each scenario, once its windows are gone and
   the store's 1 s debounced write has landed.
6. **The cursor leaked between scenarios.** It is hidden from boot until the
   first mouse sample, then stays where the last scenario left it -- over
   `floating_csd`'s header in run 2. `clear` now parks it at the
   bottom-right corner (hotspot on the last pixel, arrow off-screen, no crop
   there) after any scenario with steps. B8's goldens were captured with no
   cursor and still are.

### 7.3 Restore after drag-to-snap (decided: intended)

Dragging a floating window by its band to the left edge snaps it. The first
`Mod+Down` then **restores** it to `normal` with its pre-snap **size**, at the
position the drag left it (by the left edge), not where the drag started: A6
restores the last floating rect, and the drag moved that rect before the snap.
A second `Mod+Down` minimizes, as on any normal window. Reviewed and accepted
as the intended behaviour; `drag_snap` pins the state and the size and does
not assert the position.

### 7.4 Not done

Frame-sequence capture of transitions (section 1, non-goals).
