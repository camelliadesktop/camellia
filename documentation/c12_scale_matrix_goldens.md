# C12 — Scale-matrix goldens

**Status: DONE — built and accepted on FEMU 2026-10-25 (§5).** Epic C, phase A, the last task.

## 1. Goal

Pin the shipped look, camellia-dark and camellia-light, at the scales a
desktop actually runs at, so a regression at a fractional scale cannot hide
behind the base suite. The base suite pins **cosmic-dark at 1.0 over a mid
grey**, which keeps measuring the renderer: corners, text, shadows, rings.

**Decisions (operator, 2026-10-25):**
- **Variants:** camellia-dark and camellia-light at **1.0, 1.35 and 2.0**,
  six in all.
- **Scenes:** chrome and shell.
  - an SSD window: corners, controls, title;
  - a CSD window: corner, header;
  - a focused/unfocused pair: the 1 px ring, the hairline, the unfocused
    title;
  - a hovered control: the pill chip;
  - a toast, the launcher, the dock.
- **Backdrop:** each mode's packaged desktop colour and shadow (`#161616` /
  `#c8c6c3`), no wallpaper, so C16's hint is off by construction.
- **Opt-in:** `run_all.py --only matrix`, about 8-10 minutes with a session
  restart per variant, so the default run stays short. Run it before
  committing anything that touches chrome, themes or scale.

**Acceptance:** `worst=0` in every crop across three consecutive runs.

## 2. Why the base scenarios cannot simply be re-run

Every B8 crop is an absolute framebuffer rect at 1.0. At 1.35 or 2.0 every
window, bar and popup lands elsewhere, and is a different size. Choosing
`6 × crops` rects by hand would be fragile and unreviewable.

## 3. Design

**Scale-aware anchors (harness).** A crop's or a step's `at` names either a
marked window or `"display"`, plus a `corner`:
- `top-left` (default), `top`, `top-right`;
- `bottom-left`, `bottom`, `bottom-right`;
- `center`.

Coordinates relative to an anchor are **design units**, multiplied by the
run's scale (rounded) and added to the anchor point, read live from the WM.
Absolute crops are untouched, and at scale 1.0 a relative one is exactly as
before, so the base suite cannot change. One scene definition serves every
variant because every WM metric is itself `round(design × scale)` (G1).

**`matrix.toml`:**
- **variants:** a name, the dark/light builder pair and mode, and a scale;
- **scenes:** each names a base scenario (`base = "floating_ssd"`) for its
  apps, config, notifications and WM verbs, and gives its own marks, steps
  and anchored crops.

Goldens live in `goldens/matrix/<variant>/<scene>/<crop>.png`, failures in
`failures/matrix/<variant>/<scene>/`.

**One borrow, a restart per variant.** `golden_test.py --matrix` borrows the
device once, as the base suite does. Per variant it writes that variant's
override fragment and theme store, restarts the session (the scale is
startup-only, G1) and runs the scenes. The operator's stores come back once,
at the end.
- **The override fragment** is the base harness's (motion off, no shell
  surfaces, no dock) with the variant's `scale.factor`.
- **The theme store** is `(dark: "camellia-dark", light: "camellia-light",
  prefer_dark: ...)`. Its extension is absent, so each mode's packaged desktop
  and shadow apply.

**run_all.** A `matrix` stage, not in the default set:
`run_all.py --only matrix`, or with other stages.

## 4. Tests

- `test_golden.py` (host): anchor arithmetic at 1.0 is the identity, scaled
  offsets round as G1 does, every corner name resolves, `matrix.toml` parses,
  and every scene's base exists.
- The matrix itself: `golden_test.py --matrix --reset --repeat 3`.

## 5. Close-out (2026-10-25)

**Built:**
- **`golden_test.py`:**
  - `UNIT_SCALE`, `scaled` (G1's half-away rounding) and `corner_point` /
    `anchor_point`, used by `_crop_rect` and the step offset;
  - the `corner` step key, and `waits.mark_rect`;
  - `Session` takes its stores as text and gains `switch` (install a
    variant's stores, then restart the session);
  - `load_matrix`, `run_matrix` and `--matrix` / `--variant`; `probe`
    writes into variant subdirectories.
- **`matrix.toml`:** two themes × three scales, seven scenes, 14 anchored
  crops.
- **`run_all.py`:** an opt-in `matrix` stage.
- **`test_golden.py`:** six host tests (identity at 1.0, half-away
  rounding, every corner, absolute crops never scale, the dock crop at 1.0
  equal to the base suite's, the matrix loads with every crop anchored);
  42 host tests in all.

**Choosing crops:**
- At 1.0 the anchored launcher and dock crops land exactly on the base
  suite's absolute rects (712, 272 / 770, 976), the arithmetic's own check.
- The probes at dark 2.0 and light 1.35 were inspected by eye. Each crop
  frames its subject: the 1 px ring, the hairline, the controls, the pill
  chip, the CSD header, the toast, the launcher field and the dock.
- The launcher's field is split around its forever-blinking caret, as in
  the base scenario.

**Acceptance:**
- 84 goldens captured in 10.5 minutes.
- Then `--matrix --repeat 3`: 42 scene-variants × 3 runs, **252 crop
  comparisons, every one `worst=0`**.
- `run_all.py` (default stages) still GREEN: build check, 29/29 unit
  packages, 30 scenarios. The anchoring is the identity at 1.0, so the base
  suite is unaffected.

