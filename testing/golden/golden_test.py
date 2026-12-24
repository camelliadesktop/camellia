#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""B8 -- golden screenshot tests for Camellia's window chrome.

Stages deterministic scenes on a running FEMU, captures the framebuffer, and
diffs crops against checked-in goldens under an explicit tolerance model.

    python3 testing/golden/golden_test.py                 # run every scenario
    python3 testing/golden/golden_test.py floating_ssd    # run one
    python3 testing/golden/golden_test.py --update floating_ssd
    python3 testing/golden/golden_test.py --probe floating_ssd
    python3 testing/golden/golden_test.py --self-check
    python3 testing/golden/golden_test.py --list

`--probe` stages a scene and writes the whole frame out without comparing
anything: that is how crop rectangles get chosen in the first place, and how you
look at a scene the harness thinks is wrong.

Design: documentation/b8_golden_screenshots.md.
"""

import argparse
import os
import re
import shutil
import sys
import time
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import compare
import device
import pngio
import repository
import waits

HERE = os.path.dirname(os.path.abspath(__file__))
GOLDENS = os.path.join(HERE, "goldens")
FAILURES = os.path.join(HERE, "failures")
SCENARIOS = os.path.join(HERE, "scenarios.toml")
# G3: a fragment the settings provider layers over its compiled-in defaults,
# so the goldens pin the shipped defaults by construction.
HARNESS_OVERRIDES = os.path.join(HERE, "config", "golden.ron")
# G5: the theme store the goldens were captured under (cosmic-dark), now that
# the packaged default is Camellia's own palette.
HARNESS_THEME = os.path.join(HERE, "config", "golden_theme.ron")
OVERRIDES_FILE = "config.ron"
# G3 1b: the theme store. The harness removes it for a run, so goldens pin the
# provider's default theme (cosmic-dark) rather than whatever the operator
# last selected, and puts it back afterwards.
THEME_FILE = "theme.ron"

# The framebuffer this harness expects, i.e. camellia_emu_large.json (README
# section 2). Crops are absolute, so a different emulator window size does not
# produce subtly-wrong goldens -- it produces an immediate, explained failure.
EXPECTED_SIZE = (1920, 1080)

# The crop `--self-check` uses for both halves. It sits where the first cascade
# position puts a window, so launching one app is guaranteed to change it --
# which is what makes the sensitivity half a *real* end-to-end probe rather
# than a re-test of the comparator.
SELF_CHECK_RECT = (400, 300, 200, 150)
SELF_CHECK_APP = "fuchsia-pkg://camelliadesktop.org/hello_world_app_pkg#meta/hello_world_app.cm"

# U6: what a `launch` step can start, by app id.
LAUNCH_URLS = {
    "org.camelliadesktop.CosmicHello": "fuchsia-pkg://camelliadesktop.org/cosmic_hello_app_pkg#meta/cosmic_hello_app.cm",
    "org.camelliadesktop.HelloWorld": SELF_CHECK_APP,
    # G3a: the Text Editor, launched after a mode switch.
    "org.camelliadesktop.Calculator": "fuchsia-pkg://camelliadesktop.org/camellia_calculator#meta/camellia_calculator.cm",
    "org.camelliadesktop.Files": "fuchsia-pkg://camelliadesktop.org/camellia_files#meta/camellia_files.cm",
    "org.camelliadesktop.Edit": "fuchsia-pkg://camelliadesktop.org/camellia_edit#meta/camellia_edit.cm",
}


# C12: design units per device pixel for anchored coordinates (`at`). 1.0
# for the base suite, where an anchored coordinate is exactly what it was;
# a matrix variant sets its scale.
UNIT_SCALE = 1.0

# C12: the scale-matrix definitions (variants and scenes).
MATRIX = os.path.join(HERE, "matrix.toml")

CORNERS = (
    "top-left",
    "top",
    "top-right",
    "bottom-left",
    "bottom",
    "bottom-right",
    "center",
)


def scaled(v):
    """A design-unit length in device pixels at `UNIT_SCALE`, rounded half
    away from zero as G1's `UiScale::px` rounds."""
    p = abs(v) * UNIT_SCALE
    n = int(p + 0.5)
    return n if v >= 0 else -n


def corner_point(rect, corner):
    """The point named by `corner` on `rect = (x, y, w, h)`."""
    x, y, w, h = rect
    if corner not in CORNERS:
        raise ScenarioError(
            f"unknown corner {corner!r} (one of {', '.join(CORNERS)})"
        )
    px = {
        "top-left": x,
        "bottom-left": x,
        "top": x + w // 2,
        "bottom": x + w // 2,
        "center": x + w // 2,
        "top-right": x + w,
        "bottom-right": x + w,
    }[corner]
    py = {
        "top-left": y,
        "top": y,
        "top-right": y,
        "center": y + h // 2,
        "bottom-left": y + h,
        "bottom": y + h,
        "bottom-right": y + h,
    }[corner]
    return px, py


def anchor_point(at, corner, marks):
    """C12: the origin of an anchored coordinate -- a marked window's (or, with
    `at = "display"`, the display's) `corner`, read live."""
    if at == "display":
        rect = (0, 0) + tuple(waits.DISPLAY)
    else:
        rect = waits.mark_rect(at, marks)
    return corner_point(rect, corner or "top-left")


class ScenarioError(Exception):
    """A scenario could not be staged, or the device is not in a fit state."""


def load_scenarios():
    with open(SCENARIOS, "rb") as handle:
        return tomllib.load(handle)["scenario"]


# What a matrix scene inherits from its base scenario: how the scene is
# staged. Its marks, steps, crops and teardown are its own.
_INHERITED = (
    "apps",
    "config",
    "notify",
    "wm",
    "wm_clear",
    "expect",
    "stable_regions_only",
)


def load_matrix(scenarios=None):
    """C12: `(variants, scenes)` from `matrix.toml`.

    A variant is `(name, scale, overrides_text, theme_text)`, one per theme x
    scale. Its override fragment is the base harness's with the variant's
    `scale.factor`; its theme store selects the Camellia pair and the mode,
    with no extension, so each mode's packaged desktop and shadow apply.
    A scene is a base scenario's staging plus its own anchored crops.
    """
    scenarios = scenarios if scenarios is not None else load_scenarios()
    with open(MATRIX, "rb") as handle:
        doc = tomllib.load(handle)
    with open(HARNESS_OVERRIDES, "r", encoding="utf-8") as handle:
        base_overrides = handle.read()
    if "factor: 1.0" not in base_overrides:
        raise ScenarioError("golden.ron no longer pins `scale: (factor: 1.0)`")
    variants = []
    for theme in doc["theme"]:
        for scale in doc["scales"]:
            name = f"{theme['name']}-{scale}"
            overrides = base_overrides.replace(
                "factor: 1.0", f"factor: {scale}"
            )
            prefer_dark = "true" if theme["prefer_dark"] else "false"
            theme_text = f'(dark: "{theme["dark"]}", light: "{theme["light"]}", prefer_dark: {prefer_dark})'
            variants.append((name, scale, overrides, theme_text))
    scenes = {}
    for name, scene in doc["scene"].items():
        base = scenarios.get(scene["base"])
        if base is None:
            raise ScenarioError(
                f"matrix scene {name!r}: no base scenario {scene['base']!r}"
            )
        merged = {k: base[k] for k in _INHERITED if k in base}
        merged.update({k: v for k, v in scene.items() if k != "base"})
        merged.setdefault(
            "description", f"{scene['base']} at the variant's scale and theme"
        )
        scenes[name] = merged
    return variants, scenes


class Session:
    """Owns the device state the harness borrows, and gives it back.

    The harness installs its own override store into the settings provider so
    that goldens pin the shipped defaults (plus three deltas) rather than
    whatever the operator last tuned, and clears saved window geometry so
    placement comes from A2's cascade rather than the last run. Both are
    restored on the way out, including after a failure -- an operator whose
    theme silently reverted because a golden run crashed would rightly never
    run this again.
    """

    def __init__(self, reset=False, overrides_text=None, theme_text=None):
        # C12: the stores to install. The base suite's pins by default; a
        # matrix variant passes its own (and switches with `switch`).
        if overrides_text is None:
            with open(HARNESS_OVERRIDES, "r", encoding="utf-8") as handle:
                overrides_text = handle.read()
        if theme_text is None:
            with open(HARNESS_THEME, "r", encoding="utf-8") as handle:
                theme_text = handle.read()
        self.overrides_text = overrides_text
        self.theme_text = theme_text
        self.marks = {}
        self.saved_config = None
        self.saved_theme = None
        self.staged = []
        self.posted = []
        self.config_overridden = False
        self.reset = reset

    def __enter__(self):
        # U4: apps run only in a logged-in user's layer.
        device.ensure_logged_in()
        tiles = self._tiles()
        if tiles and self.reset:
            destroyed = device.destroy_stray_elements()
            device.settle()
            tiles = self._tiles()
            print(f"reset: destroyed {len(destroyed)} element(s)")
        if tiles:
            raise ScenarioError(
                f"the session already has {tiles} window(s) open. Golden "
                "scenarios stage from an empty desktop -- close them, or "
                "re-run with --reset to destroy every element in the session."
            )
        self.saved_config = device.read_wm_file(
            OVERRIDES_FILE, device.SETTINGS_DATA_DIR
        )
        self.saved_theme = device.read_wm_file(
            THEME_FILE, device.SETTINGS_DATA_DIR
        )
        try:
            self._borrow_device()
        except BaseException:
            # `__exit__` does NOT run when `__enter__` raises, so anything that
            # fails after the config is installed would leave the operator's
            # desktop running the harness's theme. An earlier crash in here did
            # exactly that, and the next run's "not authoritative" warning was
            # the only clue.
            self._give_device_back()
            raise
        return self

    def _borrow_device(self):
        device.push_wm_file(
            OVERRIDES_FILE, self.overrides_text, device.SETTINGS_DATA_DIR
        )
        device.push_wm_file(
            THEME_FILE, self.theme_text, device.SETTINGS_DATA_DIR
        )
        # U6: and the harness account starts from them: none of its own
        # settings, theme or window positions from an earlier run.
        device.fresh_user_state(relog=not self.reset)

        # Writing the store is not the same as the provider serving it: the
        # provider reads its store at start, and the WM took its scale at
        # bring-up (startup-only, G1). So the harness's deltas become live on
        # a restart, and the only honest thing to do otherwise is say so.
        if self.reset:
            device.session_restart()
        elif not self._running_config_is_packaged():
            print(
                "  WARNING: the settings provider had overrides when this run "
                "started, so the running WM is not on the packaged defaults "
                "and will not pick up the harness's store without a restart. "
                "Goldens from this run are not authoritative -- re-run with "
                "--reset."
            )
        device.settle()

    def _running_config_is_packaged(self):
        """Whether the WM booted on the shipped defaults.

        G3: true when the provider had no override store (or an empty one)
        when the run began and (G5) the theme store is the harness's own pin.
        The harness's own deltas (scale 1.0, motion off, no panel, cosmic-dark)
        are what the goldens were captured under, so a store that matches them
        counts too.
        """
        strip = lambda text: "".join(
            line.split("//")[0].strip() for line in text.splitlines()
        ).replace(" ", "")
        # G5: the theme must be the harness's own pin -- the packaged default
        # (no store) is now camellia-dark, which the goldens do not know.
        with open(HARNESS_THEME, "r", encoding="utf-8") as handle:
            theme_ours = strip(handle.read())
        if self.saved_theme is None or strip(self.saved_theme) != theme_ours:
            return False
        if self.saved_config is None:
            return True
        with open(HARNESS_OVERRIDES, "r", encoding="utf-8") as handle:
            ours = handle.read()
        return strip(self.saved_config) in ("", "()", strip(ours))

    def switch(self, overrides_text, theme_text):
        """C12: install another variant's stores and restart the session so
        they are live -- the scale is startup-only (G1). The operator's
        stores still come back once, on exit."""
        self.overrides_text = overrides_text
        self.theme_text = theme_text
        device.push_wm_file(
            OVERRIDES_FILE, overrides_text, device.SETTINGS_DATA_DIR
        )
        device.push_wm_file(THEME_FILE, theme_text, device.SETTINGS_DATA_DIR)
        # U6: nothing of the harness account's own may shadow the variant.
        device.fresh_user_state(relog=False)
        device.session_restart()
        device.settle()

    def __exit__(self, *exc):
        self.clear()
        self._give_device_back()
        return False

    def _give_device_back(self):
        """Put back everything `_borrow_device` took. Safe to call twice."""
        # Restore the operator's config, or remove ours if they had none, so
        # the desktop they come back to is the one they left.
        if self.saved_config is not None:
            device.push_wm_file(
                OVERRIDES_FILE, self.saved_config, device.SETTINGS_DATA_DIR
            )
        else:
            device.remove_wm_file(OVERRIDES_FILE, device.SETTINGS_DATA_DIR)
        if self.saved_theme is not None:
            device.push_wm_file(
                THEME_FILE, self.saved_theme, device.SETTINGS_DATA_DIR
            )
        else:
            device.remove_wm_file(THEME_FILE, device.SETTINGS_DATA_DIR)
        device.remove_window_states()
        # Symmetry: if we restarted to make our config live, restart again so
        # theirs is live too. Writing the file back is not enough -- that is the
        # whole point of 9.9 -- and leaving the operator's WM running the
        # harness's theme would be a nasty surprise.
        if self.reset:
            device.session_restart()

    @staticmethod
    def _tiles():
        return device.window_counts().get("tiles", 0)

    def stage(self, scenario):
        """Launch a scenario's apps, in order, and wait for the scene to stop.

        Launch order is the only staging lever available: the in-tree `input`
        tool cannot hold a modifier (B4 close-out section 7.5), so chord-driven
        states -- snap, maximize, workspace switch -- are not scriptable yet.
        The last app launched holds focus, which is what `focus_pair` relies on.
        """
        # U5: the previous scenario may have ended locked (`lock_screen`) or
        # logged out; every scenario starts in the harness's session.
        device.ensure_logged_in()
        # E5: a scenario may need more than the base config pins -- the
        # `toast` scenario needs the panel, whose applet renders the toasts.
        # Applied live through `settings-ctl` and undone in `clear` by
        # re-applying the base fragment, so the next scenario sees the base.
        if scenario.get("config"):
            device.settings_set(scenario["config"])
            self.config_overridden = True
            device.settle()
        for app in scenario.get("apps", []):
            device.session_add(app["url"], app["name"])
            self.staged.append(app["name"])
            # Wait for the window to *exist* before waiting for it to be still.
            # `settle` alone would return during the launch, while the WM has
            # nothing yet to present.
            try:
                device.wait_for_tiles(len(self.staged))
            except device.DeviceError as exc:
                raise ScenarioError(f"staging {app['name']}: {exc}") from exc
            device.settle()
        device.settle()
        # E5: post notifications through `notify-ctl`. Order does not matter
        # against the panel's launch: the daemon holds a notification until
        # the applet shows it (`MarkShown` starts the timer), so a post that
        # lands before the applet is up simply appears when it arrives, and
        # the region-stable capture waits for the card.
        for args in scenario.get("notify", []):
            self.posted.append(device.notify(args))
        if self.posted:
            device.settle()
        # E4: window-manager verbs no input can send -- showing the launcher
        # is the first. Undone by `wm_clear` in `clear`.
        for command in scenario.get("wm", []):
            device.wm_ctl(command)
        if scenario.get("wm"):
            device.settle()
        self.wm_clear = list(scenario.get("wm_clear", []))
        # T3: scripted steps -- input, and waits on what the WM did with it.
        self.teardown = list(scenario.get("teardown", []))
        steps = list(scenario.get("steps", [])) * scenario.get(
            "repeat_steps", 1
        )
        self.marks = {}
        self.used_input = bool(steps)
        for index, step in enumerate(steps, 1):
            try:
                run_step(step, self.marks)
            except device.DeviceError as exc:
                raise ScenarioError(f"step {index} {step}: {exc}") from exc
        self._check_expected_counters(scenario)

    @staticmethod
    def _check_expected_counters(scenario):
        """Assert a scenario's Inspect counters, alongside its pixels.

        Goldens answer "does it look right"; counters answer "is it the
        structure we think". C6 is the case that argues for having both: it
        shipped a frozen title tile that *looked* plausible and would have been
        caught instantly by `chrome_tiles`.
        """
        expected = scenario.get("expect")
        if not expected:
            return
        actual = dict(device.window_counts())
        actual.update(device.render_counts())
        wrong = {
            key: (value, actual.get(key))
            for key, value in expected.items()
            if actual.get(key) != value
        }
        if wrong:
            detail = ", ".join(
                f"{k}: expected {want}, got {got}"
                for k, (want, got) in wrong.items()
            )
            raise ScenarioError(f"counter mismatch after staging -- {detail}")

    def clear(self):
        # T3: undo WM state a scenario's steps changed that outlives its
        # windows (tiling mode, the active workspace). Best effort: a failed
        # teardown step must not hide the scenario's own result.
        for step in getattr(self, "teardown", []):
            try:
                run_step(step, getattr(self, "marks", {}))
            except device.DeviceError as exc:
                print(f"  WARNING: teardown step {step} failed: {exc}")
        self.teardown = []
        # T3: park the pointer. The cursor is hidden from boot until the first
        # mouse sample and then stays wherever the last scenario left it, so
        # without this a later scenario's golden includes an arrow (it did:
        # run 2 of `--repeat` caught one over `floating_csd`'s header). At the
        # bottom-right corner the hotspot is the last pixel and the arrow is
        # drawn off-screen; no crop covers that corner.
        if getattr(self, "used_input", False):
            try:
                run_step({"move": list(waits.DISPLAY)}, {})
            except device.DeviceError as exc:
                print(f"  WARNING: could not park the pointer: {exc}")
            self.used_input = False
        # E4: undo the verbs before anything else goes.
        for command in getattr(self, "wm_clear", []):
            device.wm_ctl(command)
        self.wm_clear = []
        # E5: take the notifications down first -- a toast is a popup of the
        # panel's applet, and the panel goes with the config below.
        self.posted += getattr(self, "marks", {}).pop(_NOTIFIED, [])
        for posted in self.posted:
            device.notify_ctl(f"dismiss {posted}")
        if self.posted:
            device.notify_ctl("clear")
            self.posted = []
        for name in reversed(self.staged):
            device.session_remove(name)
        self.staged = []
        if self.config_overridden:
            device.settings_set(self.overrides_text)
            self.config_overridden = False
        # Same reasoning as `stage`: wait for the windows to be *gone*, not for
        # the WM to be quiet. A leaked window fails the next scenario's staging
        # check for a reason that has nothing to do with that scenario.
        try:
            device.wait_for_tiles(0)
            device.settle()
        except device.DeviceError:
            pass
        # T3: forget where this scenario's windows were. A3 restores an app's
        # last rect by URL, so a scenario that drags a window decides where
        # every later scenario's window of the same app opens -- and with
        # `--repeat`, where run 2's B8 goldens open. Removed after the windows
        # are gone and the scene has settled, so the WM's debounced write
        # (window_store::QUIET, 1 s) has landed and cannot bring it back; the
        # store re-reads a file someone else changed (A19).
        device.remove_window_states()


# T3: the scenario step vocabulary (design doc t2_t3_waits_and_scenarios.md
# section 3). Each step is a one-key table; input steps wait, through
# `waits.run_input`, until the WM has handled them, so no step sleeps.
def _offset(kind, value, origin):
    """`value` with every coordinate pair moved by `origin` (an `at` step),
    in design units scaled by `UNIT_SCALE` (C12; the identity at 1.0). A
    drag's optional step count and delay are not coordinates."""
    if origin is None or kind not in (
        "click",
        "rclick",
        "dclick",
        "move",
        "drag",
    ):
        return value
    ox, oy = origin
    coords = 4 if kind == "drag" else 2
    out = list(value)
    for i in range(0, coords, 2):
        # Clamped to the display, as the cursor is: an offset far past an edge
        # is how a step says "to the edge" without knowing where the window is.
        out[i] = min(max(scaled(out[i]) + ox, 0), waits.DISPLAY[0])
        out[i + 1] = min(max(scaled(out[i + 1]) + oy, 0), waits.DISPLAY[1])
    return out


def _input_script(kind, value):
    """The `wm-ctl input` script for an input step, or None."""
    if kind == "input":
        return value
    if kind == "chord":
        return f"chord {value}"
    if kind == "key":
        return f"key {value}"
    if kind == "type":
        return f"type {value}"
    if kind in ("click", "dclick"):
        # A click on a client must be followed by a frame before the pointer
        # leaves it (T1 design doc section 7.3); the step ends with the
        # pointer still on the target, so the next step is that frame.
        if not value:
            return kind
        return f"{kind} " + " ".join(str(v) for v in value)
    if kind == "drag":
        return "drag " + " ".join(str(v) for v in value)
    if kind == "move":
        return f"move {value[0]} {value[1]}"
    if kind == "rclick":
        return f"click right {value[0]} {value[1]}"
    return None


def parse_cat(value):
    """S3.6: `"cat <path> <text>"` as (path, text); the text keeps its spaces."""
    parts = value.split(" ", 2)
    if len(parts) != 3 or not parts[1] or not parts[2]:
        raise ScenarioError(
            f"`cat` takes a path and the text it must read, got {value!r}"
        )
    return parts[1], parts[2]


def parse_count(value):
    """S6a: `"count <folder> <n>"` as (folder, n)."""
    parts = value.split(" ")
    if len(parts) != 3 or not parts[1] or not parts[2].isdigit():
        raise ScenarioError(
            f"`count` takes a folder and a number, got {value!r}"
        )
    return parts[1], int(parts[2])


def _listing(folder):
    """The names in a folder on the account's volume; none if it is absent."""
    try:
        return [
            l for l in device.accounts_ctl(f"ls {folder}").splitlines() if l
        ]
    except device.DeviceError as e:
        if "No such file or directory" in str(e):
            return []
        raise


def _step_script(kind, value, hold=None):
    """An input step's `wm-ctl input` script, with `hold` keys (`"Mod"`,
    `"Mod+Shift"`) held around it -- T7, for C6a's Mod+drag. One script,
    because the tool releases everything it holds when it exits (T1)."""
    script = _input_script(kind, value)
    if hold is None:
        return script
    if script is None:
        raise ScenarioError(f"`hold` needs an input step, not `{kind}`")
    keys = hold.split("+")
    return "; ".join(
        [f"down {k}" for k in keys]
        + [script]
        + [f"up {k}" for k in reversed(keys)]
    )


# -- The step handlers (DEBT4). Each takes the step's value and the scenario's
# marks; the step kind's table, `STEPS`, is the vocabulary. Input steps
# (`INPUT_KINDS`) become a `wm-ctl input` script instead (`_step_script`).

INPUT_KINDS = frozenset(
    {
        "input",
        "chord",
        "key",
        "type",
        "click",
        "rclick",
        "dclick",
        "move",
        "drag",
    }
)


def _step_window(value, marks):
    """`{ window = { app = "...", state = "maximized", ... } }`, or with a
    `count` (default 1) of windows that must match."""
    want = dict(value)
    count = want.pop("count", 1)
    waits.wait_window(want, count=count, marks=marks)


def _step_mark(value, marks):
    """`{ mark = { as = "w", app = "...", ... } }`: name the one matching
    window and record its rect, for `at`, `moved` and `resized`."""
    want = dict(value)
    name = want.pop("as")
    waits.mark_window(want, marks, name)


def _step_windows(value, marks):
    """`{ windows = <n> }`: the WM's tile count."""
    waits.wait_value("windows/tiles", value)


def _step_value(value, marks):
    """`{ value = { path = "render/chips_lit", equals = 1 } }`, or
    `contains = "Control("` for a string (E6: `excludes` too). T7:
    `of = "<app name>"` reads that element's tree instead of the WM's, and a
    `*` path segment matches every child (`windows/*/damage/...`). K9:
    `shell = "<child>"` reads a shell surface's tree (`camellia_bg`). U8:
    `component = "<session child>"` reads a system component's tree
    (`camellia_accounts`, `camellia_settings`, ...). G8c:
    `platform = "<moniker>"` reads a platform component's
    (`core/timekeeper`). DEBT19: `at_most = <n>`
    waits until a number is no greater than `n`."""
    if sum(k in value for k in ("of", "shell", "component", "platform")) > 1:
        raise ScenarioError(
            "a `value` step reads one of `of`, `shell`, `component`, `platform`"
        )
    moniker = (
        waits.element_moniker(value["of"])
        if "of" in value
        else waits.shell_moniker(value["shell"])
        if "shell" in value
        else f"{device.SESSION_MONIKER}/{value['component']}"
        if "component" in value
        else value.get("platform")
    )
    if sum(k in value for k in ("equals", "contains", "at_most")) != 1:
        raise ScenarioError(
            "a `value` step has one of `equals`, `contains`, `at_most`"
        )
    if "contains" in value:
        waits.wait_contains(
            value["path"],
            value["contains"],
            excludes=value.get("excludes"),
            moniker=moniker,
        )
    elif "at_most" in value:
        waits.wait_at_most(value["path"], value["at_most"], moniker=moniker)
    else:
        waits.wait_value(value["path"], value["equals"], moniker=moniker)


def _step_activate(value, marks):
    """S6d: `{ activate = "<app id>" }` focuses that app's window through
    `wm-ctl activate`, so a chord that follows (`Mod+Left`) lands on it
    whatever the launch order left focused."""
    for window_id, _ in waits.find_windows(waits.wm_tree(), {"app": value}):
        device.wm_ctl(f"activate {window_id}")
    waits.wait_window({"app": value, "focused": True})


def _step_close(value, marks):
    """`{ close = "<app id>" }` closes every window of an app through
    `wm-ctl close`, e.g. one a scenario launched from the dock or the
    launcher, which `ffx session remove` cannot name."""
    for window_id, _ in waits.find_windows(waits.wm_tree(), {"app": value}):
        device.wm_ctl(f"close {window_id}")
    waits.wait_window({"app": value}, count=0)


def _step_remove(value, marks):
    """W4: `{ remove = "<app id>" }` destroys the app's element (named by its
    id, whichever way it was launched), for an app whose windows decline
    `close` (the multi-window fixture confirms one), so the next scenario
    launches it afresh rather than bringing it forward."""
    device.session_remove(value)
    waits.wait_window({"app": value}, count=0)


def _step_still(value, marks):
    """`{ still = true }`: wait until the frame stops changing."""
    waits.wait_still()


def _step_pause(value, marks):
    """`{ pause = 35 }`: wait that many seconds. Only for what nothing
    signals: a polling file watcher's next pass (Files on Fuchsia polls
    every 30 s). Anything with a signal waits on it instead."""
    time.sleep(float(value))


def _step_wm(value, marks):
    """`{ wm = "<wm-ctl command>" }`, then wait for the frame to settle."""
    device.wm_ctl(value)
    waits.wait_still()


def _step_settings(value, marks):
    """U6: `{ settings = { set = "<RON>" } }` through settings-ctl (as the
    logged-in account), `refused = true` when the service must say no;
    `{ settings = { show = "<text>" } }` waits until the effective
    configuration contains it. S4: `{ settings = { cli = "assoc clear
    text/plain" } }` runs one settings-ctl command (a default app, for
    teardown)."""
    if "cli" in value:
        device.settings_cli(value["cli"])
    elif "set" in value:
        try:
            device.settings_set(value["set"])
            refused = False
        except device.DeviceError:
            refused = True
        if refused != value.get("refused", False):
            raise ScenarioError(
                f"settings-ctl config set {value['set']!r} was "
                f"{'refused' if refused else 'accepted'}"
            )
    else:
        _until(
            lambda: value["show"] in device.settings_show(),
            f"the configuration never showed {value['show']!r}",
        )


def _step_launch(value, marks):
    """U6: `{ launch = "<app id>" }` starts an app mid-scenario, by the URL a
    scenario's `apps` gave it (or the app library's)."""
    device.session_add(LAUNCH_URLS[value], value)


def _step_theme(value, marks):
    """C13: `{ theme = "mode light" }` runs `settings-ctl theme mode light`.
    The effect is waited on by the steps after it (`value`). G9: `{now+1}`
    becomes the time (UTC, HH:MM) that many minutes from now, at least 15 s
    away."""
    if "{now" in value:
        late = time.time() % 60 - 45
        if late > 0:
            time.sleep(15)
        now = time.time()
        value = re.sub(
            r"\{now([+-]\d+)\}",
            lambda m: time.strftime("%H:%M", time.gmtime(now + 60 * int(m[1]))),
            value,
        )
    device.settings_theme(value)


def _step_crash(value, marks):
    """H7: `{ crash = "camellia_wm.cm" }` kills the process, as a crash
    would, then waits until the supervisor has the window manager back (its
    Inspect tree reads again); the steps after it check the rest."""
    device.ssh(f"killall {value}")
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    time.sleep(1.0)
    while True:
        try:
            waits.wm_tree()
            break
        except device.DeviceError:
            if time.monotonic() > deadline:
                raise ScenarioError(
                    f"the window manager did not come back after killing {value}"
                )
            time.sleep(0.5)


def _step_crash_greeter(value, marks):
    """U5 fix 2: `{ crash_greeter = true }` kills the greeter behind the lock
    screen and waits until the WM has put the curtain's fill over everything
    (`curtain/fill_on_top_total` moves). Keys typed in between are the next
    steps' business."""
    before = waits.lookup(waits.wm_tree(), "curtain/fill_on_top_total") or 0
    device.ssh("killall camellia_greeter.cm")
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    while (
        waits.lookup(waits.wm_tree(), "curtain/fill_on_top_total") or 0
    ) <= before:
        if time.monotonic() > deadline:
            raise ScenarioError("the curtain's fill never went over everything")
        time.sleep(0.2)


def _step_accounts(value, marks):
    """`{ accounts = "<value>" }`: an exact value in `ACCOUNTS`, or a command
    with an argument in `ACCOUNTS_PREFIXED` (`"rm <path>"`)."""
    handler = accounts_handler(value)
    if handler is None:
        raise ScenarioError(f"unknown `accounts` value {value!r}")
    handler(value)


def _step_files(value, marks):
    """S2: `{ files = "put Notes/a.txt hello" }` runs `files-ctl`;
    `{ files = { run = "cat Notes/a.txt", contains = "x" } }` runs it until
    its output contains `x` (an app saves on its own schedule); `equals`
    compares the whole output, stripped."""
    if isinstance(value, str):
        device.files_ctl(value)
        return
    if "equals" in value:
        want = value["equals"]
        ok = lambda out: out.strip() == want
    else:
        want = value["contains"]
        ok = lambda out: want in out
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    while True:
        out = device.files_ctl(value["run"])
        if ok(out):
            return
        if time.monotonic() > deadline:
            raise ScenarioError(
                f"files-ctl {value['run']}: wanted {want!r}, got {out!r}"
            )
        time.sleep(0.5)


def _step_power(value, marks):
    """F3: `{ power = "battery 54 discharging 185" }` simulates a battery
    through battery_manager's simulator; `{ power = "real" }` stops."""
    device.power_ctl(value)


def _step_sees(value, marks):
    """P7: `{ sees = { app = "<id>", path = "/media/Videos", exists = true } }`
    checks a folder in an app's namespace: granted, or absent."""
    got = device.element_sees(value["app"], value["path"])
    if got != value["exists"]:
        raise ScenarioError(
            f"{value['app']} {'sees' if got else 'does not see'} {value['path']}"
        )


def _step_store(value, marks):
    """P6: `{ store = { run = "check-updates", contains = "Unavailable" } }`
    runs `store-ctl` once and checks its output (a refusal included)."""
    out = device.store_ctl(value["run"])
    if value.get("contains", "") not in out:
        raise ScenarioError(
            f"store-ctl {value['run']}: wanted {value['contains']!r}, got {out!r}"
        )


def _step_notifications(value, marks):
    """M1: `{ notifications = { contains = "Disk full", lacks = "..." } }`
    runs `notify-ctl <run>` (default `active`: what is up now, from any
    sender) and checks its output; `run = "clear"` empties the history."""
    run = value.get("run", "active")
    out = device.notify_ctl(run)
    if value.get("contains", "") not in out:
        raise ScenarioError(
            f"notify-ctl {run}: wanted {value['contains']!r}, got {out!r}"
        )
    lacks = value.get("lacks")
    if lacks and lacks in out:
        raise ScenarioError(f"notify-ctl {run}: {lacks!r} is there: {out!r}")


def _step_notify(value, marks):
    """`{ notify = '<notify-ctl notify args>' }`: post a notification in the
    middle of a scenario (the scenario-level `notify` posts before the
    steps), then wait for the frame to settle. Taken down with the
    scenario's own (`_NOTIFIED` in `marks`)."""
    marks.setdefault(_NOTIFIED, []).append(device.notify(value))
    waits.wait_still()


# The key in a scenario's `marks` under which `notify` steps keep the ids
# they posted, for the teardown. Not a window name (marks are `as = ...`).
_NOTIFIED = " notified"


STEPS = {
    "notify": _step_notify,
    "window": _step_window,
    "mark": _step_mark,
    "windows": _step_windows,
    "value": _step_value,
    "activate": _step_activate,
    "close": _step_close,
    "remove": _step_remove,
    "still": _step_still,
    "pause": _step_pause,
    "wm": _step_wm,
    "settings": _step_settings,
    "launch": _step_launch,
    "theme": _step_theme,
    "crash": _step_crash,
    "crash_greeter": _step_crash_greeter,
    "accounts": _step_accounts,
    "files": _step_files,
    "power": _step_power,
    "sees": _step_sees,
    "store": _step_store,
    "notifications": _step_notifications,
}


def _until(done, message, interval=0.5):
    """Poll `done()` until it is true, or fail with `message` at the
    harness's timeout."""
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    while not done():
        if time.monotonic() > deadline:
            raise ScenarioError(message)
        time.sleep(interval)


# -- The `accounts` step's values (DEBT4). Exact values in `ACCOUNTS`,
# commands with an argument in `ACCOUNTS_PREFIXED`; each handler takes the
# whole value.


def _accounts_rm(value):
    """S3.1: `"rm <path>"` removes a file or an empty folder on the account's
    volume (relative to its root), so a scenario that makes one starts from
    the same state every run."""
    out = device.accounts_ctl(value)
    if not out.startswith(("removed", "absent")):
        raise ScenarioError(f"accounts-ctl {value}: {out.strip()}")


def _accounts_put(value):
    """S3.2: `"put <path> <text>"` stages a file there (folders made);
    DEBT20: `"replace <path> <text>"` writes it beside and renames it over,
    as an editor saves."""
    out = device.accounts_ctl(value)
    if not out.startswith("wrote"):
        raise ScenarioError(f"accounts-ctl {value}: {out.strip()}")


def _accounts_cat(value):
    """S3.6: `"cat <path> <text>"` waits until that file reads exactly
    <text> (an app saved it), as `put` writes it."""
    path, text = parse_cat(value)
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    while True:
        try:
            out = device.accounts_ctl(f"cat {path}")
        except device.DeviceError as e:
            out = f"<{e}>"
        if out == text:
            return
        if time.monotonic() > deadline:
            raise ScenarioError(f"{path} reads {out!r}, not {text!r}")
        time.sleep(0.5)


def _accounts_gone(value):
    """S6a: `"gone <path>"` waits until nothing is at that path (moved to the
    Trash)."""
    path = value[5:]
    folder, _, name = path.rpartition("/")
    _until(lambda: name not in _listing(folder), f"{path} is still there")


def _accounts_count(value):
    """S6a: `"count <folder> <n>"` waits until the folder holds n entries
    (`count state/trash/files 2`)."""
    folder, n = parse_count(value)
    _until(
        lambda: len(_listing(folder)) == n,
        f"{folder} never held {n} entries",
    )


def _accounts_empty_trash(value):
    """S6a: `"empty-trash"` removes whatever a scenario left in the Trash,
    behind the files service's back (the harness's own cleanup; scenarios
    trash files only, so every entry is a file)."""
    for folder in ("state/trash/files", "state/trash/info"):
        for name in _listing(folder):
            out = device.accounts_ctl(f"rm {folder}/{name}")
            if not out.startswith(("removed", "absent")):
                raise ScenarioError(
                    f"accounts-ctl rm {folder}/{name}: {out.strip()}"
                )


def _accounts_second_listed(value):
    """DEBT8: `"second-exists"` / `"second-absent"` wait for the second
    account to be in the daemon's list, or gone from it."""
    want = value == "second-exists"
    _until(
        lambda: (device.SECOND_ACCOUNT in device.accounts_ctl("list")) == want,
        f"{device.SECOND_ACCOUNT} never became {value[7:]}",
    )


def _accounts_second_active(value):
    """U7: `"second-active"` waits until the second account is the one
    logged in."""
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    while True:
        state = device.accounts_ctl("state").strip()
        names = {
            a[0]: a[2]
            for a in (
                l.split(maxsplit=2)
                for l in device.accounts_ctl("list").splitlines()
            )
            if len(a) == 3
        }
        if (
            state.startswith("active")
            and names.get(state.split()[-1]) == device.SECOND_ACCOUNT
        ):
            return
        if time.monotonic() > deadline:
            raise ScenarioError(
                f"{device.SECOND_ACCOUNT} never logged in; the session is {state!r}"
            )
        time.sleep(0.5)


def _accounts_state(value):
    """U5: `"locked"`, `"active"` and `"logged-out"` wait for that session
    state (the greeter acts asynchronously)."""
    deadline = time.monotonic() + waits.DEFAULT_TIMEOUT
    while not (state := device.accounts_ctl("state").strip()).startswith(value):
        if time.monotonic() > deadline:
            raise ScenarioError(
                f"expected the session {value}, it is {state!r}"
            )
        time.sleep(0.5)


def _accounts_logout_declined(value):
    """U4: `"logout-declined"` expects an app to decline the logout and the
    user layer to stay."""
    try:
        out = device.accounts_ctl("logout")
    except device.DeviceError as e:
        out = str(e)
    if "declined to close" not in out:
        raise ScenarioError(
            f"expected an app to decline the logout, got: {out.strip()}"
        )
    if (
        device.USER_LAYER_MONIKER
        not in device._ffx(["component", "list"]).stdout
    ):
        raise ScenarioError("a declined logout destroyed the user layer")


def _accounts_logout(value):
    """U4: `"logout"` logs out through accounts-ctl (apps are asked to close
    first) and checks the user layer is gone and the window manager did not
    restart (its present count, which a restart resets, never goes back);
    `"logout-force"` closes apps that decline."""
    before = device.presents_total()
    out = device.accounts_ctl(
        "logout --force" if value == "logout-force" else "logout"
    )
    if "logged out" not in out:
        raise ScenarioError(f"accounts-ctl logout: {out.strip()}")
    listing = device._ffx(["component", "list"]).stdout
    if device.USER_LAYER_MONIKER in listing:
        raise ScenarioError("the user layer survived logout")
    if device.presents_total() < before:
        raise ScenarioError("the window manager restarted during logout")


def _accounts_session_restart(value):
    """H7 §9: the whole session restarts, launching nothing on its way out."""
    device.session_restart()
    launched = device.launches_while_ending()
    if launched:
        raise ScenarioError(f"launched while the session ended: {launched}")


ACCOUNTS = {
    # U4: the harness's account logs in again.
    "login": lambda value: device.ensure_logged_in(),
    "logout": _accounts_logout,
    "logout-force": _accounts_logout,
    "logout-declined": _accounts_logout_declined,
    "locked": _accounts_state,
    "active": _accounts_state,
    "logged-out": _accounts_state,
    # U6: a second (standard) account, created and logged in; the harness's
    # own again; the second removed.
    "second": lambda value: device.switch_to_second_account(),
    "harness": lambda value: device.switch_to_harness_account(),
    "remove-second": lambda value: device.remove_second_account(),
    # U7: the second account added with a temporary passphrase only.
    "add-second": lambda value: device.add_second_account(),
    "second-active": _accounts_second_active,
    "second-exists": _accounts_second_listed,
    "second-absent": _accounts_second_listed,
    "empty-trash": _accounts_empty_trash,
    "session-restart": _accounts_session_restart,
}

ACCOUNTS_PREFIXED = {
    "rm": _accounts_rm,
    "put": _accounts_put,
    # DEBT20: as `put`, but written beside the file and renamed over it.
    "replace": _accounts_put,
    "cat": _accounts_cat,
    "gone": _accounts_gone,
    "count": _accounts_count,
}


def accounts_handler(value):
    """The handler for an `accounts` step's value, or None."""
    if value in ACCOUNTS:
        return ACCOUNTS[value]
    command, sep, _ = value.partition(" ")
    return ACCOUNTS_PREFIXED.get(command) if sep else None


def run_step(step, marks):
    step = dict(step)
    at = step.pop("at", None)
    corner = step.pop("corner", None)
    hold = step.pop("hold", None)
    if len(step) != 1:
        raise ScenarioError(
            f"a step is a table with one key (plus `at`, `corner`, `hold`), got {step}"
        )
    ((kind, value),) = step.items()
    if at is not None:
        # Coordinates relative to a marked window's (or the display's)
        # current corner, top-left unless C12's `corner` says otherwise.
        value = _offset(kind, value, anchor_point(at, corner, marks))
    script = _step_script(kind, value, hold)
    if script is not None:
        waits.run_input(script)
        return
    handler = STEPS.get(kind)
    if handler is None:
        raise ScenarioError(f"unknown step kind `{kind}`")
    handler(value, marks)


def capture(directory, regions=None):
    """Capture a *stable* framebuffer as an RGBA8 image.

    Stability is established by the pixels themselves, not by a counter -- see
    `device.screenshot_stable` for why the WM's present count is not enough.
    `regions` narrows the stability check to the scenario's crops (E5: a
    panel's clock keeps the whole frame from ever being still).
    """
    width, height = EXPECTED_SIZE
    try:
        raw = device.screenshot_stable(directory, regions=regions)
    except device.DeviceError as exc:
        # The last frame says what was moving.
        frame = getattr(exc, "frame", b"")
        if len(frame) == width * height * 4:
            name = f"{os.path.basename(directory)}.unsettled.png"
            os.makedirs(FAILURES, exist_ok=True)
            pngio.write(
                os.path.join(FAILURES, name),
                width,
                height,
                pngio.from_bgra(width, height, frame),
            )
        raise
    if len(raw) != width * height * 4:
        raise ScenarioError(
            f"captured {len(raw)} bytes, expected {width * height * 4} for a "
            f"{width}x{height} frame. Start the emulator with "
            "local/camellia_emu_large.json (README section 2)."
        )
    return width, height, pngio.from_bgra(width, height, raw)


def _crop_rect(spec, marks):
    """A crop's absolute rect. T3: `at = "<mark>"` makes `rect` relative to a
    marked window's current top-left, so a golden follows the window. C12:
    `at = "display"` and `corner` choose another anchor, and a relative rect
    is in design units scaled by `UNIT_SCALE` (the identity at 1.0)."""
    x, y, w, h = spec["rect"]
    if spec.get("at"):
        ox, oy = anchor_point(spec["at"], spec.get("corner"), marks)
        x, y, w, h = ox + scaled(x), oy + scaled(y), scaled(w), scaled(h)
    return (x, y, w, h)


def _crop_regions(scenario, marks=None):
    """The scenario's crop rects, for the region-stable capture; none for a
    scenario with no chosen rects (a probe of a new scene)."""
    regions = [
        _crop_rect(spec, marks or {}) for spec in scenario.get("crop", [])
    ]
    regions = [r for r in regions if r[2] > 0 and r[3] > 0]
    return regions if scenario.get("stable_regions_only") else None


def run_scenario(
    name, scenario, update=False, scratch="/tmp", marks=None, golden_root=None
):
    """Stage, capture and compare one scenario. Returns (passed, [messages]).
    C12: `golden_root` (default `goldens/`) is where its crops live; a matrix
    variant uses `goldens/matrix/<variant>/`, and `name` its path below."""
    if not scenario.get("crop"):
        # T3: a behavioural scenario -- its steps and `expect` are the test,
        # and there is nothing to capture.
        steps = len(scenario.get("steps", [])) * scenario.get("repeat_steps", 1)
        return True, [f"    ok ({steps} step(s), no crops)"]
    marks = marks or {}
    frame = capture(
        os.path.join(scratch, "b8", name), _crop_regions(scenario, marks)
    )
    golden_dir = os.path.join(golden_root or GOLDENS, name)
    os.makedirs(golden_dir, exist_ok=True)
    ok, messages = True, []
    for spec in scenario.get("crop", []):
        label = spec["name"]
        x, y, w, h = _crop_rect(spec, marks)
        actual = pngio.crop(*frame, x, y, w, h)
        # W3a: `golden_of = "<scenario>"` compares against another scenario's
        # golden of the same name (one renderer against another): never
        # written by this scenario, and it must exist.
        other = spec.get("golden_of")
        if other is not None:
            path = os.path.join(golden_root or GOLDENS, other, f"{label}.png")
            if not os.path.exists(path):
                ok = False
                messages.append(
                    f"    {label}: FAIL no golden {other}/{label}.png to compare with"
                )
                continue
        else:
            path = os.path.join(golden_dir, f"{label}.png")
        if other is None and (update or not os.path.exists(path)):
            pngio.write(path, *actual)
            messages.append(
                f"    {label}: {'updated' if update else 'created'} ({w}x{h})"
            )
            continue
        golden = pngio.read(path)
        try:
            result = compare.compare(
                golden,
                actual,
                tolerance=spec.get("tolerance", compare.DEFAULT_TOLERANCE),
                budget=spec.get("budget", compare.DEFAULT_BUDGET),
                hard=spec.get("hard", compare.DEFAULT_HARD),
            )
        except compare.SizeMismatch as exc:
            ok = False
            messages.append(f"    {label}: FAIL {exc}")
            continue
        if result.passed:
            messages.append(f"    {label}: ok  {result.summary()}")
        else:
            ok = False
            messages.append(f"    {label}: FAIL {result.reason()}")
            messages.append(
                f"      {_write_failure(name, label, golden, actual)}"
            )
    return ok, messages


def _write_failure(scenario, label, golden, actual):
    """Write golden / actual / heatmap for a human, and say where they went."""
    out = os.path.join(FAILURES, scenario)
    os.makedirs(out, exist_ok=True)
    pngio.write(os.path.join(out, f"{label}.golden.png"), *golden)
    pngio.write(os.path.join(out, f"{label}.actual.png"), *actual)
    pngio.write(
        os.path.join(out, f"{label}.diff.png"), *compare.heatmap(golden, actual)
    )
    return f"artifacts: {os.path.join(out, label)}.{{golden,actual,diff}}.png"


def probe(name, scenario, scratch="/tmp", marks=None):
    """Stage a scene and dump the whole frame, for choosing crop rectangles."""
    # A probe of a scene that can never be whole-frame still (a panel up)
    # takes one capture rather than waiting for a stability that will not
    # come; choosing rects is a human step anyway.
    if scenario.get("stable_regions_only") and not _crop_regions(
        scenario, marks
    ):
        raw = device.screenshot(os.path.join(scratch, "b8", name))
        width, height = EXPECTED_SIZE
        frame = (width, height, pngio.from_bgra(width, height, raw))
    else:
        frame = capture(
            os.path.join(scratch, "b8", name), _crop_regions(scenario, marks)
        )
    path = os.path.join(FAILURES, f"{name}.frame.png")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    pngio.write(path, *frame)
    print(f"  wrote {path} ({frame[0]}x{frame[1]})")
    for spec in scenario.get("crop", []):
        x, y, w, h = _crop_rect(spec, marks or {})
        if w <= 0 or h <= 0:
            # A placeholder rect, waiting for someone to read it off this
            # frame. Probing is how you fill it in, so it must not be an error.
            print(f"  {spec['name']}: rect not chosen yet")
            continue
        crop_path = os.path.join(FAILURES, f"{name}.{spec['name']}.png")
        pngio.write(crop_path, *pngio.crop(*frame, x, y, w, h))
        print(f"  wrote {crop_path} ({w}x{h}+{x}+{y})")


def self_check(session, scratch="/tmp"):
    """Prove the harness can both agree with itself and notice a change.

    A golden suite that cannot fail is worse than none, because it reports green
    forever. So both halves are necessary: capture the empty desktop twice and
    require a pass (determinism), then **put a window on screen** and require a
    failure (sensitivity).

    The sensitivity probe is a scene change rather than a theme change, and that
    is a deliberate second choice. Perturbing `camellia.toml` would have been
    the more direct probe, but the WM polls its config only from
    `process_key_event` -- live reload is keyboard-gated -- and injecting a key
    is not available here at all (`fuchsia.input.injection.InputDeviceRegistry`
    is unreachable from the device shell, and the `input-tools` package does not
    resolve). A window is a change the harness can make with the levers it
    actually has, and it exercises strictly more of the pipeline: capture, crop
    placement, and comparison all have to be right for it to fail.
    """
    x, y, w, h = SELF_CHECK_RECT

    print("self-check: determinism (same scene twice must agree)")
    first = pngio.crop(
        *capture(os.path.join(scratch, "b8", "selfcheck1")), x, y, w, h
    )
    second = pngio.crop(
        *capture(os.path.join(scratch, "b8", "selfcheck2")), x, y, w, h
    )
    result = compare.compare(first, second)
    print(f"  {result.summary()} -> {'ok' if result.passed else 'FAIL'}")
    if not result.passed:
        print(f"  {result.reason()}")
        return False

    print("self-check: sensitivity (a window on screen must be caught)")
    device.session_add(SELF_CHECK_APP, "selfcheck")
    session.staged.append("selfcheck")
    device.settle()
    third = pngio.crop(
        *capture(os.path.join(scratch, "b8", "selfcheck3")), x, y, w, h
    )
    result = compare.compare(first, third)
    caught = not result.passed
    print(
        f"  {result.summary()} -> {'ok, caught' if caught else 'FAIL, missed'}"
    )
    if not caught:
        print(
            "  The crop did not change when a window was launched. Either the "
            "capture is not reflecting the device, or SELF_CHECK_RECT no longer "
            "sits where the first cascade position puts a window."
        )
    return caught


def run_matrix(args):
    """C12: every matrix scene in every variant -- one device borrow, a
    session restart per variant (the scale is startup-only)."""
    global UNIT_SCALE
    variants, scenes = load_matrix()
    if args.variant:
        unknown = [
            v for v in args.variant if v not in {name for name, *_ in variants}
        ]
        if unknown:
            raise SystemExit(f"unknown variant(s): {', '.join(unknown)}")
        variants = [v for v in variants if v[0] in args.variant]
    wanted = args.scenarios or list(scenes)
    unknown = [name for name in wanted if name not in scenes]
    if unknown:
        raise SystemExit(f"unknown matrix scene(s): {', '.join(unknown)}")
    if args.list:
        for name, scale, _, _ in variants:
            print(f"variant {name} (scale {scale})")
        for name, scene in scenes.items():
            print(
                f"scene {name:16} {len(scene.get('crop', []))} crop(s)  {scene['description']}"
            )
        return 0
    if os.path.isdir(FAILURES):
        shutil.rmtree(FAILURES)

    failed = []
    first = variants[0]
    with Session(
        reset=True, overrides_text=first[2], theme_text=first[3]
    ) as session:
        for run in range(1, args.repeat + 1):
            for index, (vname, scale, overrides, theme_text) in enumerate(
                variants
            ):
                if run > 1 or index > 0:
                    session.switch(overrides, theme_text)
                UNIT_SCALE = scale
                for name in wanted:
                    scene = scenes[name]
                    path = f"matrix/{vname}/{name}"
                    tag = f"[{run}/{args.repeat}] " if args.repeat > 1 else ""
                    print(f"{tag}{path}: {scene['description']}")
                    try:
                        session.stage(scene)
                        if args.probe:
                            probe(path, scene, args.scratch, session.marks)
                        else:
                            ok, messages = run_scenario(
                                path,
                                scene,
                                args.update,
                                args.scratch,
                                session.marks,
                            )
                            print("\n".join(messages))
                            if not ok:
                                failed.append(f"{tag}{path}")
                    except (ScenarioError, device.DeviceError) as exc:
                        print(f"    FAIL {exc}")
                        failed.append(f"{tag}{path}")
                    finally:
                        session.clear()
        UNIT_SCALE = 1.0
    if args.probe:
        return 0
    print()
    count = len(wanted) * len(variants)
    if failed:
        print(f"FAILED: {', '.join(failed)}")
        print(
            f"Artifacts in {FAILURES}. If the change is intended, re-run with --update."
        )
        return 1
    print(
        f"PASSED: {count} scenario(s)"
        + (f" x {args.repeat} runs" if args.repeat > 1 else "")
    )
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument(
        "scenarios", nargs="*", help="scenarios to run (default: all)"
    )
    parser.add_argument(
        "--update", action="store_true", help="overwrite goldens"
    )
    parser.add_argument(
        "--probe", action="store_true", help="dump frames, do not compare"
    )
    parser.add_argument(
        "--self-check", action="store_true", help="determinism + sensitivity"
    )
    parser.add_argument(
        "--list", action="store_true", help="list scenarios and exit"
    )
    parser.add_argument(
        "--reset",
        action="store_true",
        help="destroy every element in the session first",
    )
    parser.add_argument(
        "--scratch", default="/tmp", help="scratch directory for captures"
    )
    parser.add_argument(
        "--repeat",
        type=int,
        default=1,
        help="run the selection N times in a row (T2/T3 acceptance)",
    )
    parser.add_argument(
        "--gpu",
        action="store_true",
        help="run only the scenarios marked `gpu = true` (W5; opt-in)",
    )
    parser.add_argument(
        "--repository",
        action="store_true",
        help="run only the scenarios marked `repository = true`, which install "
        "from a throwaway test repository this sets up (F8; opt-in)",
    )
    parser.add_argument(
        "--matrix",
        action="store_true",
        help="C12: run matrix.toml's scenes in every theme x scale variant "
        "(positional names then select scenes; implies --reset)",
    )
    parser.add_argument(
        "--variant",
        action="append",
        default=[],
        help="with --matrix, only this variant (repeatable), e.g. dark-1.35",
    )
    args = parser.parse_args(argv)
    if args.matrix:
        return run_matrix(args)

    all_scenarios = load_scenarios()
    if args.list:
        for name, scenario in all_scenarios.items():
            crops = len(scenario.get("crop", []))
            apps = len(scenario.get("apps", []))
            print(
                f"{name:16} {apps} app(s), {crops} crop(s)  {scenario.get('description','')}"
            )
        return 0

    # W5: scenarios marked `gpu = true` draw on FEMU's software Vulkan
    # (SwiftShader through gfxstream), whose host side can abort the whole
    # emulator when a Vulkan client tears down; they run only when asked
    # for by name or with `--gpu` (run_all's opt-in `gpu` stage).
    # F8: scenarios marked `repository = true` install from the Store, so
    # they need a served repository (`repository.py`); opt-in the same way.
    if args.scenarios:
        wanted = args.scenarios
    elif args.gpu:
        wanted = [n for n, sc in all_scenarios.items() if sc.get("gpu")]
    elif args.repository:
        wanted = [n for n, sc in all_scenarios.items() if sc.get("repository")]
    else:
        wanted = [
            n
            for n, sc in all_scenarios.items()
            if not sc.get("gpu") and not sc.get("repository")
        ]
    unknown = [name for name in wanted if name not in all_scenarios]
    if unknown:
        parser.error(f"unknown scenario(s): {', '.join(unknown)}")
    if any(all_scenarios[n].get("repository") for n in wanted):
        try:
            repository.ensure()
            repository.IN_USE = True
        except (repository.RepositoryError, OSError) as e:
            print(f"FAILED: the test repository: {e}")
            return 1

    if os.path.isdir(FAILURES):
        shutil.rmtree(FAILURES)

    failed = []
    with Session(reset=args.reset) as session:
        if args.self_check:
            ok = self_check(session, args.scratch)
            session.clear()
            print("\nself-check:", "PASS" if ok else "FAIL")
            return 0 if ok else 1
        for run in range(1, args.repeat + 1):
            for name in wanted:
                scenario = all_scenarios[name]
                tag = f"[{run}/{args.repeat}] " if args.repeat > 1 else ""
                print(f"{tag}{name}: {scenario.get('description','')}")
                try:
                    session.stage(scenario)
                    if args.probe:
                        probe(name, scenario, args.scratch, session.marks)
                    else:
                        ok, messages = run_scenario(
                            name,
                            scenario,
                            args.update,
                            args.scratch,
                            session.marks,
                        )
                        print("\n".join(messages))
                        if not ok:
                            failed.append(f"{tag}{name}")
                except (ScenarioError, device.DeviceError) as exc:
                    # T3: a failed step or capture fails its scenario, not the
                    # whole run.
                    print(f"    FAIL {exc}")
                    failed.append(f"{tag}{name}")
                finally:
                    session.clear()

    if args.probe:
        return 0
    print()
    if failed:
        print(f"FAILED: {', '.join(failed)}")
        print(
            f"Artifacts in {FAILURES}. If the change is intended, re-run with --update."
        )
        return 1
    print(
        f"PASSED: {len(wanted)} scenario(s)"
        + (f" x {args.repeat} runs" if args.repeat > 1 else "")
    )
    return 0


if __name__ == "__main__":
    try:
        code = main()
    finally:
        # F8: the test repository is not left behind for the default run,
        # whose scenarios expect no repository.
        if repository.IN_USE:
            repository.release()
    sys.exit(code)
