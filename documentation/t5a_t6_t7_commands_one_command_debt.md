# T5a + T6 + T7 — Puppet commands, one command for all of it, and the hand-verify debt

Tasks: [ROADMAP.md](../ROADMAP.md) Epic T (complete), **T5a** (the puppet takes
commands), **T6** (one command runs every test) and **T7** (unblock H6 and
retire the hand-verify debt). Builds on T0-T5
([t4_t5_hermetic_e2e.md](t4_t5_hermetic_e2e.md),
[t2_t3_waits_and_scenarios.md](t2_t3_waits_and_scenarios.md)). Written
2026-10-23.

## 0. Facts that shaped it

1. **The puppet cannot serve a protocol, but it can ask for one.**
   `winit_fuchsia_runtime::bootstrap` takes the component's outgoing
   directory to serve `ViewProvider`, and offers no hook to add a service.
   So the command channel runs the other way: the puppet is a **client** of
   a test-side `camellia.test.puppet.Controller` and pulls its next command
   with a hanging get, on the runtime's fasync worker (G6's
   `run_on_worker`), feeding iced through a `Subscription` -- the Settings
   app's `client.rs` pattern. No runtime change.
2. **The WM already reports titles to the shell.** E0's
   `WindowManager.WatchWindows` carries each window's sanitised title, so a
   retitle (C1b) can be asserted exactly, not inferred from a pixel. The test
   realm exposes the WM's `WindowManager` to the test.
3. **A popup's press has a window id.** iced tags every event with the
   `window::Id` it arrived on, so the puppet can count presses per surface
   (main window vs popup) and a case can assert where a press went.
4. **A realm's configuration is the test's to choose.** T4's local settings
   provider makes a non-1.0 scale a one-line override, so G1's "pointer hit
   accuracy at scale", which needed synthesised input at a scale, becomes a
   hermetic case.
5. **The stale-build trap has a mechanical check.** `ffx component show`
   reports the merkle root of the package a running component was resolved
   from, and the build writes the merkle of every package it built
   (`package_manifest.json`). If they differ, the device is not running
   this tree.

## 1. Goals and non-goals

**Goals**
- **T5a:** puppet commands -- set the title, set the window state, open and
  close a popup -- and the cases they unlock: a popup press does not leak to
  the window under it (E5 §3), and a retitle reaches the WM's title,
  CJK and emoji included (C1/C1b).
- **T6:** `testing/run_all.py`: build check, unit + e2e (`fx test
  //src/camellia`), goldens + scenarios (`golden_test.py --reset`), one
  summary, non-zero exit on failure.
- **T7:** every "Open verification gaps" item and every "hand-verified" item
  in ROADMAP.md is converted to an automated check or kept with a written
  reason (section 4). H6's design loses its input blocker.

**Non-goals**
- **Building H6.** T7 *unblocks* H6 (its drive phase is now T3's steps);
  recording perf baselines and the teeth checks remain H6's own task.
- Opening a second toplevel by command (A8's multi-window path): nothing in
  this batch needs it; the command union is `flexible`, so it can be added
  without breaking a client.

## 2. T5a: puppet commands

`fidl/camellia.test.puppet` (test-only):

```fidl
type State = strict enum { NORMAL = 1; MAXIMIZED = 2; MINIMIZED = 3; FULLSCREEN = 4; };
type Popup = struct {
    x uint32; y uint32;            // anchor, in the main window's logical px
    width uint32; height uint32;
    close_on_press bool;           // destroy the popup on its first press
};
type Command = flexible union {
    1: set_title string:512;
    2: set_state State;
    3: open_popup Popup;
    4: close_popup struct {};
};
@discoverable closed protocol Controller {
    strict Next() -> (struct { command Command; });   // hanging get
};
```

The puppet connects at start-up on the worker and loops on `Next`, pushing
each command into iced. It applies it with libcosmic's own calls --
`set_window_title`, `window::maximize` / `minimize` / `set_mode`,
`popup::get_popup` / `destroy_popup` -- the paths a real app takes, and
records the result under `root/puppet`:

| Property | Meaning |
|---|---|
| `commands_done_total` | commands applied (a case waits on it) |
| `popup_open` | 0/1 |
| `popup_presses_total`, `popup_releases_total` | button events on the popup surface |
| `presses_total`, `releases_total` | **main window only** from now on |

The test side is a local component serving one `Controller` per puppet
under `<name>.camellia.test.puppet.Controller`, renamed on the route, fed by
a channel the case writes to (`Desktop::command(name, Command)`). A puppet in
a realm whose case sends no commands simply never gets an answer.

**Cases**

| Case | Drives | Asserts |
|---|---|---|
| `a_popup_press_stays_in_the_popup` | open a popup inside `a`'s body, `close_on_press`; press on it, release | popup got 1 press; main window got no press and **no release** (E5 §3: the latch is re-pointed at the WM when the popup goes mid-press) |
| `a_retitle_reaches_the_wm` | `set_title` three times: Latin, CJK + emoji, Latin | `WatchWindows` reports each title exactly (the puppet draws its own header, so there is no WM raster to count) |
| `client_state_requests_are_honoured` | `set_state` MAXIMIZED, NORMAL, MINIMIZED | the WM's `windows/by_id/<id>/state` follows (C6c's request path) |
| `pointer_hits_at_scale` | realm at scale 1.5; move to two device points 150 px apart in `a` | the puppet's pointer moved exactly 100 logical px; each absolute position within 4 px (G1) |
| `typing_follows_focus_changes` | two puppets; five clicks alternating focus; type `q` | only the last-focused puppet got `q` (A15) |

## 3. T6: `testing/run_all.py`

```text
python3 testing/run_all.py [--skip-build-check] [--only unit,golden]

1. target       resolve the one device (or $FUCHSIA_NODENAME)
2. build check  merkle of camellia_wm on the device == the out dir's
                (fails fast with "run fx build and restart the emulator")
3. unit + e2e   fx test //src/camellia            -> RAN/PASSED/FAILED counts
4. golden       golden_test.py --reset            -> PASSED / FAILED: names
5. summary      one table; exit 1 if any stage failed or was not run
```

It drives the existing tools as subprocesses and parses their summary lines;
it adds no test logic of its own. The B8 config check is already the
harness's (`--reset` installs it and warns when it is not authoritative), so
`run_all` treats that warning as a failure. Pure stdlib, like the harness.

## 4. T7: the hand-verify debt

Each item is converted (C) or kept (K) with its reason.

| Item | Where | Verdict |
|---|---|---|
| Input synthesis | gaps | resolved by T0/T1 (already recorded) |
| FEMU never reports a held modifier | gaps | **C**: the virtual keyboard holds keys (T1). T3 `mod_drag` scenario: hold `LeftAlt`, drag a window by its body, it moves (C6a's floor). The NUC question (does a real keyboard report held modifiers?) stays with H0a. |
| Smoothness | gaps | **K**: FEMU's ~11 Hz frame signal is not an input problem; H0. |
| C1 CJK/emoji titles, C1b changing title | gaps | **C** for the data path: `a_retitle_reaches_the_wm` (e2e, exact title, CJK + emoji). **K** for the glyphs in WM-drawn chrome: `ffx session add --name` is a component child name (ASCII only), so no product client can put an arbitrary title into SSD chrome (section 7.2). |
| E3 pointer paths, `dodge` / `always` | gaps | **C**: T3 dock_click/label/menu, plus `dock_dodge` (hidden under a maximized window) and `dock_edge_reveal` (revealed by an edge press). |
| A15 typing after focus changes, held modifier across a change | ROADMAP.md 491 | **C**: T4 `a_key_reaches_only_the_focused_app`, `a_held_shift_follows_focus`, plus `typing_follows_focus_changes` (several clicks, then typing). |
| B16a rapid `=`/`+` lands on the final value, no mouse nudge | 1164 | **C**: T3 `rapid_keys`: type `=====` into `cosmic_hello_app`, golden of the counter after a still screen -- a lost redraw shows a stale number. |
| B10.1 unaligned widths at scale 1.2 | 1232 | **C** at scale 1.0: T3 `unaligned_resize` resizes a window to a width that is not a multiple of 16 and asserts the app's `damage/damage_bytes_copied_total` stays 0 (zero-copy held). Scale 1.2 is startup-only, so it stays a G1 question, not a B10.1 one. |
| B33 snap preview as a filled rect | 1693 | **K**: `wm-ctl input` releases everything it holds when it exits (T1, by design), so a held drag cannot outlive one step and no mid-drag frame can be captured. Unit tests cover the preview. |
| D2 transitions at `duration_scale = 5` | 3081 | **K**: the bugs it found were in the frames *between* states; capturing frame sequences at ~11 Hz is the T2 non-goal, and the look of motion is H0's. The end states are covered by `window_states`. |
| G1 cursor/pointer accuracy at scale | 3769 | **C**: T4 `pointer_hits_at_scale`. "Reads correctly and behaves like a desktop" stays a hand judgement (K). |
| G5 Settings wallpaper chooser | 3798 | **K**: a scripted click needs the Settings app's widget rects, which it does not publish; revisit if it grows Inspect for its pages. |

H6's design doc §5 prerequisite (the broken in-tree `input` tool) is
replaced by T1-T3: the drive phase is a T3 step list, waits are T2's.

## 5. Security

`camellia.test.puppet` is test-only (built under `//src/camellia:tests`, used
only inside a test realm). Exposing `WindowManager` to the *test* is inside
the test realm. No product routing change.

## 6. Tests

The cases above; `test_golden.py` keeps covering the harness. `run_all.py`
gets host unit tests for its summary parsing. Since S3.6 both run as
`run_all`'s first stage, `host` (by default; no device): until then no
runner ran them, and `test_every_scenario_step_is_known` had been failing
unseen since H7.

## 7. Results

FEMU, 2026-10-23.

### 7.1 Runs

- **T6 acceptance:** `python3 src/camellia/testing/run_all.py` from a clean
  FEMU boot after a full `fx build`: **GREEN** -- build check (the running WM's
  merkle equals the build's), `fx test //src/camellia` **25/25** packages,
  golden + scenarios **26/26** at `worst=0` on every crop, ~6 minutes in all.
  Target auto-detected (no `FUCHSIA_NODENAME`).
- **T5a:** `camellia_e2e_tests` (12 cases) **20/20** runs
  (`fx test camellia_e2e_tests --count 20`) after the fix in 7.2.1.
- **T7:** the five new scenarios (`mod_drag`, `rapid_keys`,
  `unaligned_resize`, `dock_dodge`, `dock_edge_reveal`) and the five new e2e
  cases pass in the runs above. Host tests: harness 36, `run_all` 10.

### 7.2 Findings

1. **A defect: libcosmic could eat the first click on a popup.** The fork's
   iced gives every undecorated window an 8 px CSD resize border whatever
   `resizable` says, and classifies a press against the surface size it last
   saw. A popup's first pointer events can arrive while that size is still
   stale, so a press in the middle of a fresh popup was classified as its
   bottom-right edge and became `drag_resize_window` -- a `StartResize` the WM
   refuses (a popup is not a window) -- and never reached the application.
   About one run in eight. Real menus and toasts had the same exposure.
   Fixed in the fork (a non-resizable window gets no border; a zero border
   installs no handler) and in the runtime (`get_popup` opens popups
   non-resizable), blessed with a regenerated `libcosmic-fuchsia.patch`
   (round-trip verified). 20/20 since.
2. **The puppet is CSD.** A libcosmic app draws its own header, so the WM
   rasters no title for it and its content starts at the window's top-left.
   The first versions of the retitle and scale cases assumed SSD; the retitle
   case now asserts what E0 reports, and the CJK *glyphs* in WM chrome stay a
   kept item (section 4).
3. **A popup is countable from creation, hittable later.** `popups_open`
   counts a popup when it is created; it becomes a pointer target only once
   its view resolves and the WM places it. The popup case hovers until the
   popup itself reports the pointer before pressing.
4. **`fx test` with no device starts its own emulator** from the current
   build ("No active device detected. Starting a headless emulator"), runs,
   and shuts it down -- so the e2e suite was also proven on a fresh boot. The
   session's own emulator stopped once during the batch (about 09:35, its log
   ends in a clean render-thread shutdown, cause unknown) and `fx test`'s
   publish then failed until `fx build //build/images/updates` rebuilt the
   emptied `amber-files` repository.
5. **`ffx component show` hangs against a dying emulator.** It answered in
   0.26 s on a healthy one, so `run_all` bounds every device call with a
   timeout.
