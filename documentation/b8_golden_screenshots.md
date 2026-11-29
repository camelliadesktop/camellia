# B8 — Golden screenshot tests

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic B remainder, **B8**. Guards
C1–C7; shares its scenario driver with H6 (perf goldens).

## 1. Goals & Non-Goals

**Goals**

- Mechanical visual regression detection for chrome work: an `ffx`-driven
  harness boots the session on FEMU, stages deterministic scenes, captures
  via `fuchsia.ui.composition.Screenshot` (verified: `Take` /
  `TakeFile`, screenshot.fidl:44/81), and diffs crops against checked-in
  goldens with an explicit tolerance model.
- A one-command update flow, so goldens stay cheap to maintain.

**Non-Goals**

- Not a hermetic CFv2 integration test v1 — it drives a real FEMU via ffx
  from the host (pragmatic; a hermetic UI test realm is a possible v2).
  Not perf measurement (H6). No hardware goldens (FEMU/SwiftShader only —
  deterministic software rendering is precisely what makes goldens viable).

## 2. Architecture

```
host: //src/camellia/testing/golden/golden_test.py  (NEW, python3)
  │  scenarios.toml — each scenario: apps to add (fixed --name order),
  │  keys to inject (ffx session … / input synthesis), settle wait,
  │  crop rects, per-crop tolerance
  ▼
ffx emu (already-running FEMU) ── ffx session launch/add ── stage scene
  ▼
ffx target screenshot --format png   (rides Screenshot.TakeFile)
  ▼
compare: per-pixel ΔE-lite (max channel delta) with
  (a) per-pixel tolerance T (default 3/255 — SwiftShader AA wobble),
  (b) budget: ≤ 0.1% of crop pixels may exceed T,
  (c) hard fail on any delta > 32/255 (structural change)
  ▼
verdict + failure artifacts: actual / golden / heatmap diff PNGs
  goldens: //src/camellia/testing/golden/goldens/<scenario>/<crop>.png
  update: golden_test.py --update <scenario>   (re-captures + overwrites)
```

**Prerequisite (B4 close-out §7.5, 2026-07-26):** scripted staging needs
the in-tree `input` tool fixed — it panics on `swipe`/`tap` (clap 4
short-option collision) and `keyevent` cannot hold modifiers, so drag- or
chord-staged scenes are hand-only until the one-line fix lands (outside
`//src/camellia`; bless per third_party_patches). Key-sequence-only scenes
can proceed with `input text`/`keyevent`.

**Determinism controls (the make-or-break):** fixed emulator config
(`camellia_emu_large.json`), fixed app set with `--name` (stable titles for
C1), saved-state directory cleared before staging (A3.5 would otherwise
restore last-run geometry — the harness `ffx target ssh rm
/data/window_states.json` equivalent, or a scenario config disabling
persistence), animations **off** via TOML (D6 flag — until D-epic lands,
nothing animates anyway), settle by polling the B7 `presents_total` until
frozen (the A10 idle property — *this* is the robust "scene is stable"
signal, not sleeps). **Caveat (A11 finding, 2026-07-26): a focused
`text_input` presents forever at caret-blink rate, so presents-freeze
settling only works when no text field holds focus.** Staging rule: no
scenario may end its setup with a text field focused (blur or focus a
non-text window before capture); any future text-field golden must instead
use a fixed-count settle *and* a crop that excludes the blinking caret
(or capture at a deterministic blink phase — decide when such a golden is
first needed).

## 3. Design decisions

1. **Crops, not full frames** — goldens target the thing under test (a
   corner, a titlebar, a shadow band); wallpaper/clock-free by construction,
   immune to unrelated churn.
2. **Tolerance model over exact match** — SwiftShader is deterministic per
   version but AA changes with toolchain updates; the 3-tier model (§2)
   separates "AA wobble" from "you broke it".
3. **Idle-freeze settling** reuses A10/B7 invariants instead of timing
   guesses — scenarios are as fast as the session, and a hung scene fails
   loudly (timeout) rather than capturing garbage.
4. **Inaugural golden set:** C0 opacity ramps, C1 titlebar (ASCII + CJK +
   ellipsis), C2 corner crops, C3 shadow-over-overlap, C5 ring
   focused/unfocused, C6 CSD/SSD pair — each C-task's QA section already
   names its crop; this harness is where they land.

## 4. API & Protocol design

No new FIDL. `Screenshot` reachability: the protocol is offered in the
session realm (verified in `camellia_session.cml`'s parent-offer block —
`fuchsia.ui.composition.Screenshot`); `ffx target screenshot` consumes the
platform path, so no Camellia manifest change is expected — verify on first
run, and if ffx requires the display-compositor route only, fall back to a
tiny host-driven capture component (decision recorded then).

## 5. Performance / 6. Security

Host-side tooling; zero product-code impact. Security: none (test-only; no
new capabilities in shipped manifests).

## 7. Automated testing instructions

The harness *is* test infrastructure; it self-tests at two levels:

1. **Comparator unit tests (host, pure python — run in repo CI/pre-commit):**
   synthetic image pairs exercising each tolerance tier (pass at T, fail on
   budget breach, hard-fail tier), crop-out-of-bounds errors, and heatmap
   generation. `python3 -m pytest testing/golden/`.
2. **Self-check scenario:** `scenario: blank_session` (session, no apps) —
   run twice back-to-back must pass against itself (determinism smoke); run
   with a deliberately-perturbed TOML accent must fail (sensitivity smoke).
   Both wired as `golden_test.py --self-check`.

Operator flow:

```bash
# FEMU running (README.md section 6):
python3 src/camellia/testing/golden/golden_test.py           # run all
python3 src/camellia/testing/golden/golden_test.py ring_focus  # one scenario
python3 src/camellia/testing/golden/golden_test.py --update ring_focus
```

**Acceptance (ROADMAP_WM.md B8):** harness + comparator tests green;
self-check passes; the inaugural golden set (§3.4) captured and a seeded
visual regression (e.g. ring color change without --update) is caught.

**Met 2026-08-26** — see §9. Final state: 26 host tests green in 15 ms;
`--self-check` passes both halves; 4 scenarios / 10 crops all reproduce at
`worst=0` under `--reset`; and the harness caught four real defects on the way
(§9.3, §9.6, §9.7, §9.8, §9.9, §9.13a) plus four of its own (§9.4, §9.5, §9.10,
§9.11).

---

# 8. Build design (2026-08-26)

The design above was written 2026-08-20, before C2/C3/C5/C5a/C6 landed. Epic C
is now complete, which changes B8's job from "guard work in progress" to "pin a
desktop that is finished and about to be modified by Epic D". Five things were
verified on the host and the device before writing code, and three of them
changed the design.

## 8.1 The host has no image or test libraries (changed the design)

`python3` on this checkout's PATH is the vendored
`Python 3.11.3+chromium.29`. It has **no `PIL`** and **no `pytest`** — both
`import` cleanly fail. The original §7 assumed both.

Adding them is the wrong fix: this harness must run wherever the checkout runs,
and a test tool that needs a `pip install` before it can tell you whether your
compositor regressed will not be run. So B8 is **pure standard library**:

- `zlib` (stdlib) is all a PNG codec needs for the one format in play.
- `unittest` (stdlib) replaces pytest for §7.1's comparator tests.
- `tomllib` (stdlib since 3.11) parses `scenarios.toml`.

A stdlib RGBA8 decoder was spiked against a real capture first and matched
ImageMagick's pixel values exactly at three sampled points, so the codec is a
known quantity rather than a hope. Full-frame decode is ~550 ms, which is far
below the ~2.5 s each `ffx` round trip costs.

**ImageMagick is deliberately not used** even though this host happens to have
it. It is a distro package, not part of the checkout, and a golden harness that
silently depends on the operator's `/usr/bin` is exactly the kind of
non-reproducibility goldens exist to eliminate.

## 8.2 Capture raw, store PNG (changed the design)

`ffx target screenshot` takes `--format {bgra,rgba,png}`. Verified:

- `--format bgra` writes **8294400 bytes = 1920 x 1080 x 4 exactly** — tight,
  no stride padding — in byte order B, G, R, A, with alpha 255 throughout.
- `--format png` (the default) writes a **valid PNG stream of ~32 KB that is
  then padded out to 8294400 bytes** — the same raw-buffer size. It decodes
  correctly and ImageMagick reads it, but the file is ~256x larger than its
  contents.

So: **capture raw BGRA, store goldens as PNG.** Raw capture skips a decompress,
skips ffx's PNG encoder entirely (one fewer thing whose output can shift under a
toolchain roll), and avoids the padding quirk. Goldens stay PNG because they are
checked in and must be reviewable in a diff.

The padding is worth stating as a rule for anyone else reading these files:
**a PNG decoder here must stop at `IEND` and must never infer length from the
file size.**

## 8.3 Determinism comes from the WM's on-device data directory

The original §2 hand-waved this as "the `ffx target ssh rm
/data/window_states.json` equivalent". Two findings make it concrete:

- **`ffx component storage` cannot reach it.** `ffx component show camellia_wm`
  reports `Instance ID: None`, and every `ffx component storage` subcommand
  requires an instance ID.
- **`ffx target ssh` can.** The WM's `/data` is backed by
  `/data/persistent/session-manager:0/children/session:session:0/children/camellia_wm:0/data`
  on the device, and read, write and delete there were all confirmed from the
  host.

That is a bigger lever than clearing saved geometry, and the design now leans on
it deliberately: the harness **installs its own `camellia.toml`** for the
duration of a run and restores the operator's afterwards. Because the WM
live-reloads its config (A4), this needs no restart, and it means a golden pins
exact colours, radii and metrics rather than inheriting whatever the operator
last tuned. It is also the mechanism for §7.2's sensitivity self-check: perturb
one accent value, and the run must fail.

The harness owns two files in that directory, `camellia.toml` and
`window_states.json`, and touches nothing else.

## 8.4 Settling, confirmed

`ffx --machine json inspect show
'core/session-manager/session:session/camellia_wm:root/present_pipeline:presents_total'`
returns the counter as JSON in ~2.2 s. Idle really does freeze it (observed at a
steady 7 across polls on a live three-window desktop), so §2's idle-freeze
settle is sound, with §2's caveat intact: no scenario may end its staging with a
text field focused.

## 8.5 What C2-C6 added to the inaugural golden set

§3.4's list was written against tasks that had not landed. As built it is:

| scenario | what it pins | why it is a golden and not a unit test |
|---|---|---|
| `blank_session` | desktop `background_color`, C0 decision 8 | the sRGB-vs-linear bug rendered `#808080` at 188 and only a pixel read caught it |
| `floating_ssd` | C2 corners + controls, C1 bold title, C5 focused ring, C3 shadow over the grey desktop | four tasks meeting in one 
 tile; the C5a shadow-over-titlebar defect lived here |
| `floating_csd` | C6 suppression, the C6 §10 flush-corner fix | the "count the control groups" check that C6's QA missed -- as a counter, see §9.12 and §9.13a |
| `snap_left` | C2's per-corner rule (square left, round right) | pure geometry, invisible to every counter |
| `focus_pair` | C2 §11 focused vs unfocused header colours, C5 ring colour | C4 was decided by looking at exactly this |

Each is a crop, not a frame (§3.1 unchanged).

## 8.6 Layout

```
testing/golden/
  golden_test.py    CLI: run / --update / --self-check / --list
  device.py         ffx wrappers: screenshot, ssh, session add/remove, inspect
  pngio.py          stdlib PNG read/write, RGBA8, stops at IEND
  compare.py        the three-tier tolerance model + heatmap
  scenarios.toml    scene definitions and crop rects
  config/           the camellia.toml the harness installs
  test_golden.py    stdlib unittest, host-only, no device needed
  goldens/<scenario>/<crop>.png
```

`test_golden.py` runs with no device attached, which is what lets the comparator
be trusted before the first capture is taken.

---

# 9. Close-out (2026-08-26)

Built, host-tested, and QA'd on FEMU the same day. Acceptance met, with two
findings that changed the design after first contact and one WM defect.

## 9.1 What landed


```
testing/golden/
  golden_test.py    CLI: run / --update / --probe / --self-check / --list / --reset
  device.py         ffx wrappers: screenshot, ssh, session, inspect, settle
  pngio.py          stdlib PNG codec, RGBA8, stops at IEND
  compare.py        three-tier tolerance model + heatmap
  scenarios.toml    4 scenarios, 10 crops, 2 counter assertions
  config/golden.toml
  test_golden.py    26 host-only unit tests, no device, ~15 ms
  goldens/          10 PNGs, 40 KB total
```

Everything is standard library, as section 8.1 required. The whole golden set is
40 KB, which matters more than it sounds: goldens only stay useful while people
are willing to review them in a diff.

## 9.2 The determinism result was better than the model assumed


On the first verification run, **9 of 10 crops came back `worst=0`** -- not
"within tolerance", bit-identical, across a full teardown and restage. After the
settling fix in section 9.3, **all 10 do**. The tolerance
model is still right to exist (a toolchain roll will move antialiasing, and the
model is what stops that from being a fire drill), but on a fixed build the
FEMU/SwiftShader path reproduces exactly. That is worth knowing, because it
means **any** non-zero `worst` on an unchanged build is a real signal, not noise
to be tuned away.

## 9.3 The finding: an idle counter does not mean an idle screen


The tenth crop failed, and the failure was more valuable than the nine passes.

`floating_csd/header` differed by 84 pixels with a worst delta of 113,
concentrated at 73-94% across the crop and 8 rows tall -- libcosmic's own window
controls. The golden had them at `#63D0DF` (`accent_blue`, the **focused**
colour) and the replay had them at `#6E6E6E` (**unfocused**).

The cause is the settle signal. Section 8.4 verified that `presents_total`
freezes when the desktop is idle and concluded that made it a sound "scene is
stable" signal. It does not: `presents_total` is the **WM's** counter, and a
client repainting its own content presents on **its own** Flatland session. The
WM never presents, so its counter sits frozen while the screen is still
changing. The CSD app had been told it was focused (E0 `WatchFocused`) and had
not yet redrawn its header.

The fix is to stop asking a proxy and ask the screen: `screenshot_stable`
captures repeatedly until **three consecutive frames are byte-identical**
(two, at first -- see below). It
needs no per-client instrumentation, works for any client including foreign
ones, and is self-validating in a way no counter can be. `settle` is kept as a
cheap first gate -- it lets the WM finish before we start paying ~2.7 s per
screenshot -- but it is no longer what makes a capture safe.

Two things generalise from this:

- **A11's caveat was narrower than the real rule.** The design worried about a
  blinking caret as a special case of "presents never freeze". The actual rule
  is the opposite shape: presents freezing does not mean the compositing is
  done. Anything with its own render loop -- a caret, a spinner, a video, an
  app reacting to focus -- is invisible to the WM's counters.
- **This is the class of bug goldens are for.** It is a race that produces a
  correct-looking screenshot every time you look at one by hand. It took two
  captures of the same scene, compared mechanically, to see it at all.

It also earned the tolerance model its keep: 84 differing pixels out of 22,848
is 0.37%, which a naive percentage threshold set anywhere reasonable would have
absorbed. The hard tier caught it because a delta of 113 is never antialiasing.

## 9.4 Two identical frames were not enough


`screenshot_stable` started at two consecutive identical captures, and that
produced one `floating_csd` failure which **did not reproduce** on a plain
re-run -- the probe put the window exactly where the golden expects it. A flake,
not a change.

The cause is the same asymmetry as 9.3, one level down: a libcosmic client can
take seconds to reach its first paint, and the WM is idle throughout, so two
captures a couple of seconds apart can both catch the *same* intermediate scene
and agree on it. Agreement between two samples of a slow transient is not
stability.

Raised to three consecutive matches. That is a widening, not a proof, and the
docstring says so: **nothing on the system publishes "this client has finished
its first paint"**, so a harness outside the client can only watch pixels and
choose how long a transient has to survive. If a future scene turns out to need
more, the knob is `required`, and the honest fix would be a client-side signal.

## 9.5 "Settle" cannot tell finished from not-started


Adding the `--reset` restart reproduced section 9.3's mistake in a new place,
which is worth recording because the shape is so easy to miss twice.

`session_restart` waited until the WM's Inspect tree answered, then called
`settle`. Both succeeded, and `blank_session` failed with **76,800 pixels past
the hard limit, worst delta 255** -- every pixel of the crop. The actual pixel
was `(0, 0, 0, 0)`: a completely unpainted screen.

`presents_total` starts at **0** after a restart. `settle` waits for three
consecutive equal reads, and three consecutive reads of zero are indistinguish-
able from an idle desktop that has finished its work. The harness therefore
declared the scene stable before the WM had drawn anything, and
`screenshot_stable` agreed, because an unpainted screen is extremely stable.

The fix is to wait for `presents_total >= 1` -- the WM's *first* present -- before
treating the session as up. The general rule, which now applies twice in this
document: **a quiescence check needs a liveness precondition.** "Nothing is
changing" only means "done" if something has started.

The diagnosis was immediate from the run itself: only `blank_session` failed,
and it is the scenario that runs first, right after the restart. Every later
scenario passed at `worst=0`, because launching a window forces the WM to
present.

The same run then hit the **third** instance in `stage`: `session_add` returned,
`settle` returned immediately (the WM has nothing to present while an element is
still starting), and the window-count check read 0 and aborted the scenario.
Fixed the same way -- `wait_for_tiles` waits for the count to reach its target
before `settle` is asked anything -- and `clear` got the mirror treatment,
because a leaked window fails the *next* scenario's staging for a reason that
has nothing to do with that scenario.

Three occurrences of one mistake in one afternoon is a design smell, so it is
worth stating flatly: **`settle` answers "has the WM stopped", which is only
useful once you already know the thing you are waiting for has started.** Every
caller needs its own liveness precondition -- a present count, a window count,
or two identical frames -- and `settle` is never the whole answer.

Note also that all three were caught *by the harness itself*, in its own output,
with the failing crop naming the scenario. That is the argument for building the
self-check and the staging assertions before trusting the first golden.

## 9.6 The WM defect found before the first golden


While clearing the desktop between scenarios, the harness reported `tiles = 2`
after both element components had been destroyed. A screenshot showed why:
**full chrome for a client that no longer existed** -- titlebar, live title
text, all three controls, focused accent ring and drop shadow, with only the
client content area gone.

`ChildViewWatcher.GetStatus` is a hanging get that fires only on change
(`flatland.fidl:180-188`; `ChildViewStatus` has exactly one variant, so after
the first fire it never changes again). `wm::watch_tile` awaited it **once**,
logged the status, and let the task end -- so `ClientDied` could only fire if
the client died in the narrow window before its first status arrived. Anything
later left a ghost.

Pumping `GetStatus` in a loop fixes it: the second call parks until the channel
closes, and the error *is* the death signal.

**Verified on device via `ffx component destroy`** -- `tiles` goes 1 -> 0, where
before the fix two destroys left `tiles = 2` with full chrome on screen. The
first attempt at this verification was invalid and is worth reading about in
section 9.7: it used `ffx session remove`, which takes a cooperative dismiss
path that never had the bug, and it ran against a stale binary besides.

Recorded as an amendment to **A5** (window-lifecycle robustness) in ROADMAP.md,
because A5's acceptance -- "no orphaned viewports" -- is exactly what was
violated. A5's tests were rapid launch/close loops, which is the case the
single `await` happens to handle; it is the *slow* case that broke.

## 9.7 The build was not on the device (and neither were the first two fixes)


The `--reset` restart kept failing with "the WM never presented", so the
empty-desktop fix in section 9.8 was written, built with
`fx build //src/camellia`, and had **no effect**. Nor did a session restart, a
session launch with an explicit URL, or a full `ffx target reboot`.

Bisected by changing the text of `main.rs`'s existing
`CamelliaWM starting (build: ...)` log line and grepping `ffx log`: the old
string kept coming back. **`fx build //src/camellia` builds the packages but
does not republish the package repository** -- the `publish` action lives in
`//build/images/updates`. `fx serve` was running and healthy throughout; there
is no error and no warning, and the only symptom is that your change appears to
do nothing. `fx build //src/camellia //build/images/updates` is sufficient and
was verified as the minimal pair.

**This invalidated an earlier claim in this document and had to be re-done.**
Section 9.4 originally recorded the ghost fix as "verified on device -- `tiles`
goes 0 -> 1 -> 0". That measurement ran against the *stale* binary, and it
passed for a reason that had nothing to do with the fix: it used
`ffx session remove`, which reaches `element_manager` -> `ViewController::Dismiss`
-> `DismissClient` -> `remove_tile`, a path that never had the bug. The ghost
only appears via `ffx component destroy`, which kills the client without any
cooperative dismiss. Re-verified properly against the real build: `destroy`
takes `tiles` 1 -> 0, where before the fix two destroys left `tiles = 2` and
full chrome on screen.

The lesson is not "check your build" -- everyone knows that. It is that **a
passing verification is only evidence if it exercises the path the bug was on.**
The first check passed, on the buggy binary, because it tested the wrong door.

## 9.8 The empty desktop rendered nothing at all


With the build finally reaching the device, the `--reset` failure turned out to
be a real WM defect rather than a harness one, and a user-visible one.

`DesktopBackground` is created at **1x1** in `CamelliaWm::new` and only ever
sized inside `layout_tiles`. Nothing called `layout_tiles` at bring-up: every
call site is an event -- a window launch, a keypress, a config reload. So a
freshly started session presented **nothing**: `presents_total` sat at 0
indefinitely and the framebuffer read `(0, 0, 0, 0)` -- not the configured
`background_color`, not even black, simply unpainted. Inspect corroborated it
with `workspaces: 0`, which is also only populated by that first layout.

Anyone logging into Camellia with no windows open saw an unpainted screen. It
survived C0's desktop-background work and every QA pass since, because the first
thing a human does on an empty desktop is launch something -- and the launch
fixes it.

Fixed by laying out and presenting once in `main.rs` immediately after
`CamelliaWm::new`. Verified: `presents_total = 1`, `workspaces = 4`, and the
whole framebuffer reads `(129, 129, 129, 255)` -- `#808080` through C0 decision
8's sRGB-to-linear round trip, exactly as `blank_session`'s golden expects.

**B8 found this the only way it could be found: by being the first thing that
ever looked at an empty desktop straight after start.**

## 9.9 Live config reload is keyboard-gated (WM finding, not fixed here)


The sensitivity half of `--self-check` was specified in section 7.2 as "perturb
a theme colour, require a failure", and section 8.3 leaned on the same
mechanism: the harness installs its own `camellia.toml` and relies on A4's live
reload to apply it. **Live reload does not fire on an idle desktop.**

`wm::check_reload_config` -- which stats `/data/camellia.toml` and reloads on an
mtime change -- has exactly one call site: `keyboard.rs::process_key_event`. The
config is polled only when a key is pressed. Measured directly: pushing a
perturbed config and screenshotting produced a *byte-identical* frame, and the
self-check reported `worst=0 -> FAIL, missed`.

This is not the harness's bug, and the WM README's unqualified "live-reload TOML
config" is misleading -- it reloads on the next keypress. It has gone unnoticed
because every previous QA pass reloaded a config while a human was at the
keyboard, which is precisely when it works.

**Not fixed here, on purpose.** The obvious fix -- poll the config on a timer --
runs against B4's hard-won property that an idle WM does *zero* work and
presents at 0/s, which matters on the NUC and VIM3. Choosing between a periodic
stat, a `fuchsia.io` file-change signal, and leaving it keyboard-gated with
honest documentation is a real design decision and deserves its own task rather
than being made as a side effect of a test harness. Recorded in ROADMAP_WM.md
and qualified in `camellia_wm/README.md`.

**The knock-on for B8** is that section 8.3's determinism claim was weaker than
written: pushing the config guarantees the *file* is the shipped default, not
that the running WM has loaded it. Goldens are captured against whatever config
the WM booted with.

The inaugural goldens are nonetheless valid, and this was checked rather than
assumed -- the config the WM had booted with is **byte-identical** to the
packaged `camellia_wm/camellia.toml`, so they do pin the shipped defaults. But
"valid by luck" is not a property to build on, so the harness now closes the gap
two ways:

- `Session` compares the config the WM booted with against the packaged file and
  **prints a warning** when they differ, saying the run is not authoritative.
- `--reset` calls `ffx session restart` after installing the config, which is the
  only way to make the WM re-read it -- and restarts again on the way out, so
  the operator's config is live again rather than merely back on disk.

And the sensitivity probe changed accordingly: it now launches a window and
requires the crop to change, which uses only levers the harness actually has and
exercises more of the pipeline (capture, crop placement *and* comparison) than a
recolour would.

## 9.10 The self-check's own sensitivity was too small to work


Section 7.2 specifies the sensitivity half of `--self-check` as "perturb a theme
colour, require a failure". The first implementation moved the desktop from
`#808080` to `#828080` -- a delta of **2**, against a tolerance of **3**. It
could never have been caught, and `--self-check` would have reported
"sensitivity missed" forever, sending whoever ran it hunting a comparator bug
that was not there.

Caught by running the comparator over the real golden with that exact
perturbation applied, before ever running the check on device. The perturbation
is now `#b08080` (delta 48, clear of the hard tier at 32), both ends are module
constants, and two host tests pin them: one asserts the delta exceeds
`DEFAULT_HARD`, the other asserts the "from" string still matches
`config/golden.toml`.

The general shape is worth keeping: **a test whose job is to fail needs its own
test.** A self-check that cannot fail and a self-check that always fails are
equally useless, and only the second one is loud about it.

## 9.11 `__exit__` does not run when `__enter__` raises


Trivial python, easy to forget, and it bit: several intermediate crashes landed
*inside* `Session.__enter__`, after the harness config had been installed. A
context manager's `__exit__` only runs if `__enter__` returned, so the
operator's `camellia.toml` was never restored and the desktop kept running the
harness's theme.

It was caught by the harness's own "not authoritative" warning firing on the
next run -- the check added in §9.9 noticed a config that was not the packaged
default, correctly, for a reason that had nothing to do with the operator.

`__enter__` now wraps everything after reading the operator's config in a
`try` / `except BaseException` that gives the device back and re-raises, and the
restore is a named idempotent method rather than inline in `__exit__`. The rule
worth carrying: **a context manager that acquires more than one thing must
unwind its own partial acquisition** -- `__exit__` will not do it.

## 9.12 Counters beside pixels


`scenarios.toml` entries may carry an `[expect]` table of Inspect counters,
checked after staging. Two are set:

| scenario | expectation |
|---|---|
| `floating_ssd` | `tiles = 1`, `chrome_tiles = 1` |
| `floating_csd` | `tiles = 1`, `chrome_tiles = 0` |

This is C6's lesson written down as a number. C6 shipped a defect where a
suppressed title tile was released without being detached from its C5a frame,
leaving a **frozen** titlebar that rendered its last raster forever -- and the
probe used at the time (recolour the theme, see whose glyphs change) could not
detect it, because a frozen tile does not re-raster either. `chrome_tiles = 0`
catches it directly, and the close-out named exactly that check as the one that
would have worked.

Goldens answer "does it look right". Counters answer "is the structure what we
think it is". C6 is the argument for having both: it *looked* right.

## 9.13 Corrections to section 8


- **`ffx session` does have `remove`, `restart`, `launch` and `show`.**
  `ffx session --help` lists only `add`, which sent me down a detour through
  `ffx component destroy` on the `elements:` collection. The subcommands exist
  and work; the help output is a subtool-discovery quirk. `--reset` keeps the
  `component destroy` path, because elements launched without `--name` get a
  random one that `ffx session remove` cannot address.
- **`ffx target screenshot --format png` and `--format bgra` agree exactly.**
  Decoding the PNG and channel-swapping the raw buffer produced byte-identical
  8 MB results, so section 8.2's choice of raw is a pure optimisation rather
  than a correctness fix.
- **An app's `--name` becomes its window title**, so titles are harness-
  controlled and C1's text is pinned deterministically without any extra
  machinery. `floating_ssd`'s title crop reads "ssd".

## 9.13a The one golden that would not settle -- and why it was a real bug

`floating_csd/header` failed intermittently, always with the same signature: 84
pixels, worst delta 113, at libcosmic's own window-control glyphs -- `#63D0DF`
(focused) in the golden, `#6E6E6E` (unfocused) in the replay. Section 9.3's fix
(compare frames, not counters) did not stop it, and neither did section 9.4's
(three consecutive matches instead of two).

Treating it as a capture race a third time would have been the wrong move, so it
was measured instead: launch the window, then sample that pixel every ~2.8 s.

```
  t+  2.9s  glyph = #6E6E6E     t+ 16.9s  glyph = #6E6E6E
  t+  5.7s  glyph = #6E6E6E     t+ 19.7s  glyph = #6E6E6E
  t+  8.5s  glyph = #6E6E6E     t+ 22.5s  glyph = #6E6E6E
  ...                           t+ 25.3s  glyph = #6E6E6E
```

**Not slow -- stuck.** The window has focus (accent ring, `tiles = 1`, sole
window) and the client believes it does not, permanently. Filed as **E0a**.

The first diagnosis blamed the WM -- `focused_koid()` answering `None` while the
`ViewRef` is unresolved, plus `publish_focus` only waking watchers on change.
**That was wrong**, and instrumenting the accept path is what showed it:

```
E0A-PROBE: accepted WatchFocused koid=4164669 answer=true
           focused_koid=Some(4164669) model_focused=Some(TileId("varoffgwa1l6tcpo"))
```

The WM answers **true**. The loss is downstream, in the client. Launching a
second window and closing it again turns the first one accent, which proves the
whole path (winit `Focused` -> iced -> libcosmic `focus_chain` -> header) works
for a *change* -- so only the **first** delivery is lost, to an injected event
addressed to a `WindowId` the winit loop has not created yet. The WM never
re-sends, because focus never changes.

Replaying the cached focus from `Window::new` was tried and reverted: right
idea, fixed one launch in three, because the cache is often still `false` at
`create_window` time. The roadmap entry carries the likely real fix.

**No amount of settling can fix a bistable value**, which is the lesson: every
previous "flake" in this document turned out to be a missing liveness
precondition, and pattern-matching to that a third time would have buried a real
defect under a longer sleep. The distinguishing question is cheap -- *does it
converge if I wait?* -- and it takes one measurement to answer.

The crop is now narrowed to the focus-invariant left of the strip, C6's
structural claim moved to the deterministic `chrome_tiles = 0` counter
(§9.12), and the roadmap entry says to widen it back once E0a is fixed. A golden
suite must pin what is deterministic; anything else is a coin flip that will be
silenced with `--update` by whoever is unlucky enough to hit it.

## 9.14 What is not covered, and why


Snap, maximize, workspace-switch and drag scenes are still absent. They need a
`Mod`+key chord or a drag, and the in-tree `input` tool cannot hold a modifier
and panics on `swipe`/`tap` (B4 close-out section 7.5). This was already B8's
stated prerequisite and remains the single thing gating the next tranche of
scenarios -- the same one-line out-of-tree fix that gates H6.

C2's per-corner rounding rule is therefore covered by unit tests
(`corners::rounding_for`) and the hand-verified device check in C2's close-out,
not by a golden. It should get one the day that fix lands.

## 9.15 Standing rules this leaves behind


1. **Run `test_golden.py` before trusting a golden run.** A green suite means
   nothing if the comparator is broken, and it costs 10 ms.
2. **A golden updated on its own is indistinguishable from a regression waved
   through.** Regenerated PNGs belong in the same commit as the change that
   caused them.
3. **`config/golden.toml` is a copy of the packaged config.** Change a packaged
   default on purpose, re-copy, `--update`, same commit.
4. **Never settle on someone else's idle counter.** Compare frames.


## 9.16 E0a closed: the CSD header crop is whole again (2026-09-13)

§9.13a narrowed `floating_csd/header_left` to the focus-invariant left of the
strip because a CSD window came up believing it was unfocused one launch in
three (E0a). A8 phase 1 (2026-09-05) fixed that as a side effect of the
per-window runtime restructure: a window's pumps -- including the focus pump
whose early `WindowEvent::Focused` was being addressed to a `WindowId` winit
had not created yet -- now start only after the winit thread has registered
the window, for the bootstrap window, spawned toplevels and popups alike.

E0a's acceptance was ten consecutive focused launches. The crop is now
`header`, `[56, 62, 384, 32]`, the whole strip with libcosmic's control row
in it, captured on one launch (`--update floating_csd`, after `--reset`) and
replayed on nine more fresh launches of the scenario; every replay matched at
`worst=0`, controls in the focused accent. The `corner_top_left` golden was
byte-identical before and after, which is the check that the re-capture
changed nothing but the crop.
