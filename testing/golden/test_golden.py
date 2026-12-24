#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host-side tests for the B8 codec and comparator. No device needed.

    python3 testing/golden/test_golden.py

`unittest`, not pytest: this checkout's python has neither pytest nor PIL, and a
test tool that needs a `pip install` first will not be run (design doc section
8.1). These run in well under a second, which is the point -- the comparator has
to be trustworthy *before* the first capture, or a green golden run means
nothing.
"""

import os
import sys
import tempfile
import tomllib
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import compare
import pngio

HERE = os.path.dirname(os.path.abspath(__file__))


def solid(width, height, rgba):
    return width, height, bytes(rgba) * (width * height)


class PngCodecTest(unittest.TestCase):
    def test_round_trips_every_byte_value(self):
        # 256 distinct pixels covering the whole channel range, so a truncation
        # or a signedness slip anywhere in the filter path shows up.
        pixels = bytes(range(256)) * 4
        image = (16, 16, pixels)
        self.assertEqual(pngio.decode(pngio.encode(*image)), image)

    def test_encoding_is_deterministic(self):
        # `--update` must rewrite a byte-identical file when nothing changed,
        # or every golden refresh churns the repository.
        image = solid(8, 8, b"\x12\x34\x56\xff")
        self.assertEqual(pngio.encode(*image), pngio.encode(*image))

    def test_decode_stops_at_iend(self):
        # The rule ffx forces on us: `--format png` pads the file out to the
        # raw buffer size, so trailing bytes after IEND are normal and must be
        # ignored rather than parsed.
        image = solid(4, 4, b"\x01\x02\x03\xff")
        self.assertEqual(
            pngio.decode(pngio.encode(*image) + b"\x00" * 4096), image
        )

    def test_rejects_unsupported_variants(self):
        with self.assertRaises(pngio.PngError):
            pngio.decode(b"not a png at all")
        with self.assertRaises(pngio.PngError):
            # Right magic, no IHDR.
            pngio.decode(pngio.MAGIC)

    def test_encode_rejects_a_wrong_sized_buffer(self):
        with self.assertRaises(pngio.PngError):
            pngio.encode(4, 4, b"\x00" * 10)

    def test_from_bgra_swaps_only_red_and_blue(self):
        # One pixel per channel, so a swap in the wrong direction cannot pass.
        # This is C0 decision 7's problem in a different costume, and greys are
        # invariant under it -- which is exactly why it hides.
        bgra = bytes(
            [0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255, 64, 64, 64, 255]
        )
        self.assertEqual(
            pngio.from_bgra(4, 1, bgra),
            bytes(
                [
                    255,
                    0,
                    0,
                    255,
                    0,
                    0,
                    255,
                    255,
                    0,
                    255,
                    0,
                    255,
                    64,
                    64,
                    64,
                    255,
                ]
            ),
        )

    def test_from_bgra_rejects_a_padded_buffer(self):
        with self.assertRaises(pngio.PngError):
            pngio.from_bgra(4, 1, b"\x00" * 20)


class CropTest(unittest.TestCase):
    def setUp(self):
        # A 4x3 image whose every pixel is identifiable by its red channel.
        self.image = (4, 3, bytes(b for i in range(12) for b in (i, 0, 0, 255)))

    def test_extracts_the_right_rectangle(self):
        w, h, pixels = pngio.crop(*self.image, 1, 1, 2, 2)
        self.assertEqual((w, h), (2, 2))
        self.assertEqual(
            [pixels[i] for i in range(0, len(pixels), 4)], [5, 6, 9, 10]
        )

    def test_whole_image_crop_is_the_identity(self):
        self.assertEqual(pngio.crop(*self.image, 0, 0, 4, 3), self.image)

    def test_out_of_bounds_is_an_error_not_a_clamp(self):
        # Silently clamping would produce a smaller crop that then fails the
        # comparator as a size mismatch, one step removed from the real cause.
        for rect in [(3, 0, 2, 1), (0, 2, 1, 2), (-1, 0, 2, 1), (0, 0, 5, 3)]:
            with self.assertRaises(pngio.PngError):
                pngio.crop(*self.image, *rect)

    def test_empty_crop_is_an_error(self):
        with self.assertRaises(pngio.PngError):
            pngio.crop(*self.image, 0, 0, 0, 2)


class ToleranceTest(unittest.TestCase):
    """One test per tier, plus the boundaries between them."""

    def test_identical_images_pass_with_zero_worst(self):
        image = solid(40, 40, b"\x80\x80\x80\xff")
        result = compare.compare(image, image)
        self.assertTrue(result.passed)
        self.assertEqual(
            (result.worst, result.over, result.hard_count), (0, 0, 0)
        )

    def test_sub_tolerance_noise_everywhere_passes(self):
        # The AA-wobble case the tolerance exists for: every pixel differs, but
        # only by 3, so nothing is over-tolerance and the budget is untouched.
        golden = solid(40, 40, b"\x80\x80\x80\xff")
        actual = solid(40, 40, b"\x83\x80\x80\xff")
        result = compare.compare(golden, actual)
        self.assertTrue(result.passed)
        self.assertEqual(result.worst, 3)
        self.assertEqual(result.over, 0)

    def test_tolerance_is_exclusive_at_the_boundary(self):
        golden = solid(40, 40, b"\x80\x80\x80\xff")
        self.assertEqual(
            compare.compare(golden, solid(40, 40, b"\x83\x80\x80\xff")).over, 0
        )
        self.assertEqual(
            compare.compare(golden, solid(40, 40, b"\x84\x80\x80\xff")).over,
            1600,
        )

    def test_budget_absorbs_a_few_pixels_but_not_many(self):
        # 100x100 = 10000 px, budget 1% = 100 allowed.
        golden = solid(100, 100, b"\x80\x80\x80\xff")
        for changed, expected in ((100, True), (101, False)):
            pixels = bytearray(golden[2])
            for i in range(changed):
                pixels[i * 4] = 0x90  # delta 16: over tolerance, under hard
            result = compare.compare(
                golden, (100, 100, bytes(pixels)), budget=0.01
            )
            self.assertEqual(
                result.passed, expected, f"{changed} changed pixels"
            )
            self.assertEqual(result.over, changed)
            self.assertEqual(result.hard_count, 0)

    def test_one_hard_pixel_fails_regardless_of_budget(self):
        # The tier that catches a recoloured ring or a swapped channel: a delta
        # this large is never antialiasing, so no budget may absorb it.
        golden = solid(100, 100, b"\x80\x80\x80\xff")
        pixels = bytearray(golden[2])
        pixels[0] = 0xFF  # delta 127
        result = compare.compare(golden, (100, 100, bytes(pixels)), budget=1.0)
        self.assertFalse(result.passed)
        self.assertEqual(result.hard_count, 1)
        self.assertIn("hard limit", result.reason())

    def test_alpha_only_change_is_caught(self):
        # A screenshot is opaque everywhere; a non-255 alpha means something
        # leaked, and an RGB-only metric would call it identical.
        golden = solid(20, 20, b"\x80\x80\x80\xff")
        actual = solid(20, 20, b"\x80\x80\x80\x00")
        self.assertFalse(compare.compare(golden, actual).passed)

    def test_channel_swap_is_caught(self):
        # Luminance-preserving by construction. A perceptual metric could wave
        # this through; the max-channel metric cannot. C1 shipped this bug.
        golden = solid(20, 20, b"\xcb\xa6\xf7\xff")
        actual = solid(20, 20, b"\xf7\xa6\xcb\xff")
        self.assertFalse(compare.compare(golden, actual).passed)

    def test_worst_position_is_reported(self):
        golden = solid(10, 10, b"\x00\x00\x00\xff")
        pixels = bytearray(golden[2])
        pixels[(3 * 10 + 7) * 4 + 1] = 0xFF
        result = compare.compare(golden, (10, 10, bytes(pixels)))
        self.assertEqual(result.worst_at, (7, 3))
        self.assertEqual(result.worst, 255)

    def test_size_mismatch_is_its_own_error(self):
        with self.assertRaises(compare.SizeMismatch):
            compare.compare(
                solid(10, 10, b"\x00\x00\x00\xff"),
                solid(10, 11, b"\x00\x00\x00\xff"),
            )


class HeatmapTest(unittest.TestCase):
    def test_marks_each_tier_distinctly_and_keeps_context(self):
        golden = solid(3, 1, b"\x80\x80\x80\xff")
        pixels = bytearray(golden[2])
        pixels[4] = 0x90  # px 1: delta 16 -> over tolerance
        pixels[8] = 0xFF  # px 2: delta 127 -> hard
        w, h, out = compare.heatmap(golden, (3, 1, bytes(pixels)))
        self.assertEqual((w, h), (3, 1))
        self.assertEqual(
            out[4:8], b"\xff\xb0\x00\xff", "over-tolerance should be amber"
        )
        self.assertEqual(
            out[8:12], b"\xff\x00\xff\xff", "hard failure should be magenta"
        )
        # Unchanged pixels keep a dimmed grey of the golden, so a reader can see
        # where in the chrome they are.
        self.assertEqual(out[0:3], bytes([out[0]] * 3))
        self.assertEqual(out[3], 255)
        self.assertLess(out[0], 0x80)


class ScenarioFileTest(unittest.TestCase):
    """The config is data, so a typo here is a runtime failure -- check it."""

    def setUp(self):
        with open(os.path.join(HERE, "scenarios.toml"), "rb") as handle:
            self.scenarios = tomllib.load(handle)["scenario"]

    def test_every_scenario_is_well_formed(self):
        for name, scenario in self.scenarios.items():
            with self.subTest(scenario=name):
                self.assertIn("description", scenario)
                # T3: a behavioural scenario's steps are its test, so it may
                # have no crops -- but it must test *something*.
                self.assertTrue(
                    scenario.get("crop") or scenario.get("steps"),
                    "needs at least one crop or step",
                )
                names = [c["name"] for c in scenario.get("crop", [])]
                self.assertEqual(
                    len(names), len(set(names)), "duplicate crop names"
                )
                for app in scenario.get("apps", []):
                    self.assertTrue(app["url"].startswith("fuchsia-pkg://"))
                    self.assertTrue(app["name"])
                for spec in scenario.get("crop", []):
                    x, y, w, h = spec["rect"]
                    if spec.get("at"):
                        # Relative to a marked window: an offset, so only the
                        # size can be checked here.
                        self.assertGreater(w, 0)
                        self.assertGreater(h, 0)
                        continue
                    self.assertGreaterEqual(x, 0)
                    self.assertGreaterEqual(y, 0)
                    self.assertLessEqual(x + w, 1920)
                    self.assertLessEqual(y + h, 1080)

    def test_app_names_are_unique_within_a_scenario(self):
        # `ffx session remove` takes a name, so a duplicate would leak a window
        # into the next scenario and fail it for the wrong reason.
        for name, scenario in self.scenarios.items():
            names = [a["name"] for a in scenario.get("apps", [])]
            self.assertEqual(
                len(names), len(set(names)), f"{name} has duplicate app names"
            )

    def test_expected_counters_are_sane(self):
        """A scenario's counter expectations must match its app list.

        A stale `tiles` after editing `apps` would fail every run for a reason
        that has nothing to do with rendering.
        """
        for name, scenario in self.scenarios.items():
            expect = scenario.get("expect")
            if not expect:
                continue
            with self.subTest(scenario=name):
                self.assertEqual(expect["tiles"], len(scenario.get("apps", [])))
                self.assertLessEqual(
                    expect.get("chrome_tiles", 0), expect["tiles"]
                )

    def test_self_check_rect_is_inside_the_frame(self):
        """The probe crop has to land on screen, or both halves are vacuous."""
        import golden_test

        x, y, w, h = golden_test.SELF_CHECK_RECT
        self.assertGreaterEqual(x, 0)
        self.assertGreaterEqual(y, 0)
        self.assertLessEqual(x + w, golden_test.EXPECTED_SIZE[0])
        self.assertLessEqual(y + h, golden_test.EXPECTED_SIZE[1])

    def test_harness_overrides_disable_animations_and_pin_scale(self):
        # A tween in flight at capture time is a flaky golden. D6 is exactly
        # this flag, so the harness gets D-epic determinism for free. G3 made
        # the harness config a RON fragment; stdlib has no RON parser, so this
        # reads the three deltas back by text and holds them to the goldens'
        # capture conditions.
        with open(os.path.join(HERE, "config", "golden.ron"), "r") as handle:
            body = (
                "".join(
                    line.split("//")[0] for line in handle.read().splitlines()
                )
                .replace(" ", "")
                .replace("\n", "")
            )
        self.assertIn("animations:(duration_scale:0.0)", body)
        self.assertIn("scale:(factor:1.0)", body)
        self.assertIn("shell_surface:[]", body)


CAMELLIA = os.path.normpath(os.path.join(HERE, "..", ".."))


def image_app_ids():
    """DEBT21: the app id of every application the image ships, from the
    `app.ron` of each package in `base_packages.gni`'s
    `camellia_cache_packages`. A GPU build's metadata is `gpu_app.ron`
    (W5): those run in the opt-in `gpu` stage, so they are returned apart."""
    import re

    with open(os.path.join(CAMELLIA, "base_packages.gni")) as handle:
        gni = handle.read()
    block = re.search(r"camellia_cache_packages = \[(.*?)\]", gni, re.S)
    labels = re.findall(r'"//src/camellia/([^":]+)', block.group(1))
    cpu, gpu = set(), set()
    for directory in sorted(set(labels)):
        for name in sorted(os.listdir(os.path.join(CAMELLIA, directory))):
            if not name.endswith("app.ron"):
                continue
            with open(os.path.join(CAMELLIA, directory, name)) as handle:
                found = re.search(r'^\s*id:\s*"([^"]+)"', handle.read(), re.M)
            if found:
                (gpu if name.startswith("gpu_") else cpu).add(found.group(1))
    return cpu, gpu


class EndingLaunchesTest(unittest.TestCase):
    """H7 §9: what the last teardown launched, read from the log."""

    def test_only_the_last_teardown_counts(self):
        import device

        end = "[wm] U4: Session.WatchState ended (PeerClosed)"
        start = "[wm] CamelliaWM starting"
        launch = "[wm] E1: launching shell surface dock"
        held = "[wm] H7: the session may be ending; not launching dock"
        self.assertEqual(
            device.ending_launches([end, launch, start, launch, end, held]), []
        )
        self.assertEqual(
            device.ending_launches([end, launch, start, launch]), [launch]
        )
        with self.assertRaises(device.DeviceError):
            device.ending_launches([start, launch])


class IdleCpuCoverageTest(unittest.TestCase):
    """DEBT21: every app the image ships is held by `apps_idle_cpu`, so a new
    app cannot skip the idle-CPU check (DEBT19's spin went unnoticed because
    nothing measured it). Add the app to the scenario's `apps` (or launch it
    in its steps) and give it an `at_most` step."""

    def setUp(self):
        with open(os.path.join(HERE, "scenarios.toml"), "rb") as handle:
            self.scenario = tomllib.load(handle)["scenario"]["apps_idle_cpu"]

    def held(self):
        out = set()
        for step in self.scenario["steps"]:
            value = step.get("value") or {}
            path = value.get("path", "")
            if "at_most" in value and path.startswith("ui/apps/"):
                out.add(path[len("ui/apps/") :].split("/")[0])
        return out

    def test_the_image_has_apps(self):
        cpu, gpu = image_app_ids()
        # A parse that finds nothing would make the next test vacuous.
        self.assertIn("org.camelliadesktop.Files", cpu)
        self.assertIn("org.camelliadesktop.BrowserGpu", gpu)
        self.assertFalse(cpu & gpu)

    def test_every_image_app_is_held(self):
        cpu, _ = image_app_ids()
        missing = sorted(cpu - self.held())
        self.assertEqual(
            missing,
            [],
            "apps in the image with no idle-CPU check in apps_idle_cpu",
        )

    def test_no_gpu_build_is_held(self):
        # The GPU builds draw on SwiftShader, which can take the emulator
        # down when a Vulkan client tears down (W5): never in the base run.
        _, gpu = image_app_ids()
        self.assertEqual(sorted(gpu & self.held()), [])


class WaitsTest(unittest.TestCase):
    """T2/T3: the pure halves of `waits.py` and the step runner -- no device."""

    def setUp(self):
        import waits  # imports device, which runs nothing at import

        self.waits = waits

    def test_matches_text_contains_and_excludes(self):
        m = self.waits.matches_text
        window = 'Body(TileId("08hfdyxjuxt9xrhy"))'
        surface = 'Body(TileId("shell:camellia_shell_stub_osd"))'
        self.assertTrue(m(window, "Body(", "shell:"))
        self.assertFalse(m(surface, "Body(", "shell:"))
        self.assertTrue(m(surface, "Body("))
        self.assertFalse(m(None, "Body("))
        self.assertTrue(m("", ""))

    def test_at_most(self):
        a = self.waits.at_most
        self.assertTrue(a(0, 20))
        self.assertTrue(a(20, 20))
        self.assertTrue(a(1.5, 20))
        self.assertFalse(a(21, 20))
        self.assertFalse(a(None, 20))
        self.assertFalse(a("3", 20))
        self.assertFalse(a(True, 20))

    def test_parse_expect(self):
        out = "0\tKeys([LeftAlt])\nexpect mouse=400,300 buttons=0x2 keys=6\n"
        self.assertEqual(
            self.waits.parse_expect(out),
            {"mouse": True, "pointer": (400, 300), "buttons": 2, "keys": 6},
        )
        none = self.waits.parse_expect("expect mouse=- buttons=0x0 keys=2")
        self.assertEqual((none["mouse"], none["pointer"]), (False, None))
        self.assertIsNone(
            self.waits.parse_expect("expect mouse=? buttons=0x0 keys=0")[
                "pointer"
            ]
        )

    def test_expect_pointer_is_clamped_like_the_cursor(self):
        # The cursor stops at the display edge, inclusive (T1 section 0.5).
        e = self.waits.parse_expect("expect mouse=5000,1200 buttons=0x0 keys=0")
        self.assertEqual(e["pointer"], (1920, 1080))

    def test_no_expect_line_is_an_error(self):
        with self.assertRaises(Exception):
            self.waits.parse_expect("Error: something")

    def test_match_window_fields(self):
        f = {
            "app_id": "a",
            "state": "normal",
            "focused": 1,
            "x": 10,
            "y": 20,
            "w": 30,
            "h": 40,
        }
        m = self.waits.match_window
        self.assertTrue(
            m(f, {"app": "a", "focused": True, "rect": [10, 20, 30, 40]})
        )
        self.assertFalse(m(f, {"focused": False}))
        self.assertTrue(m(f, {"near": [12, 18, 30, 40, 2]}))
        self.assertFalse(m(f, {"near": [13, 20, 30, 40, 2]}))

    def test_marks_are_by_id_and_relative(self):
        marks = {"w": {"id": 3, "rect": (50, 50, 400, 400)}}
        moved = {"x": 550, "y": 350, "w": 400, "h": 400}
        m = self.waits.match_window
        self.assertTrue(
            m(
                moved,
                {"mark": "w", "moved": [500, 300], "resized": [0, 0]},
                marks,
                3,
            )
        )
        self.assertFalse(
            m(moved, {"mark": "w", "moved": [500, 300]}, marks, 4),
            "another window",
        )
        self.assertTrue(
            m(moved, {"mark": "w", "moved_near": [490, 310, 10]}, marks, 3)
        )
        self.assertFalse(
            m(moved, {"mark": "w", "moved_near": [480, 300, 10]}, marks, 3)
        )
        with self.assertRaises(Exception):
            m(moved, {"moved": [0, 0]}, marks, 3)  # `moved` needs a mark

    def test_input_steps_become_scripts(self):
        import golden_test as g

        self.assertEqual(g._input_script("chord", "Mod+Up"), "chord Mod+Up")
        self.assertEqual(g._input_script("click", [1, 2]), "click 1 2")
        self.assertEqual(g._input_script("rclick", [1, 2]), "click right 1 2")
        self.assertEqual(
            g._input_script("drag", [1, 2, 3, 4, 30, 33]), "drag 1 2 3 4 30 33"
        )
        self.assertIsNone(g._input_script("window", {}))

    def test_at_offsets_coordinates_and_clamps_to_the_display(self):
        import golden_test as g

        self.assertEqual(
            g._offset("drag", [200, 5, 700, 305, 30, 33], (50, 50)),
            [250, 55, 750, 355, 30, 33],
        )
        # Far past an edge is how a step says "to the edge".
        self.assertEqual(
            g._offset("drag", [200, 5, -10000, 400], (50, 50)),
            [250, 55, 0, 450],
        )
        self.assertEqual(g._offset("move", [5000, 5000], (0, 0)), [1920, 1080])
        self.assertEqual(g._offset("chord", "Mod+Up", (10, 10)), "Mod+Up")

    def test_every_scenario_step_is_known(self):
        """A typo in a step kind fails here, not twenty minutes into a run."""
        import golden_test as g

        known = g.INPUT_KINDS | set(g.STEPS)
        for name, sc in g.load_scenarios().items():
            for step in sc.get("steps", []) + sc.get("teardown", []):
                kinds = set(step) - {"at", "corner", "hold"}
                self.assertEqual(len(kinds), 1, f"{name}: {step}")
                self.assertLessEqual(kinds, known, f"{name}: {step}")

    def test_every_accounts_value_is_known(self):
        """DEBT4: the same for the `accounts` step's values."""
        import golden_test as g

        for name, sc in g.load_scenarios().items():
            for step in sc.get("steps", []) + sc.get("teardown", []):
                if "accounts" in step:
                    self.assertIsNotNone(
                        g.accounts_handler(step["accounts"]), f"{name}: {step}"
                    )

    def test_accounts_values_dispatch(self):
        import golden_test as g

        self.assertIs(g.accounts_handler("rm a/b"), g._accounts_rm)
        self.assertIs(g.accounts_handler("cat a/b some text"), g._accounts_cat)
        self.assertIs(
            g.accounts_handler("count state/trash/files 2"), g._accounts_count
        )
        self.assertIs(g.accounts_handler("logout-force"), g._accounts_logout)
        self.assertIsNone(g.accounts_handler("rm"))
        self.assertIsNone(g.accounts_handler("logoutt"))
        self.assertIsNone(g.accounts_handler("nope x"))

    def test_input_kinds_are_scripts_and_the_rest_are_handled(self):
        import golden_test as g

        self.assertFalse(g.INPUT_KINDS & set(g.STEPS))
        samples = {
            "input": "key A",
            "chord": "Mod+Up",
            "key": "Enter",
            "type": "abc",
            "click": [1, 2],
            "dclick": [1, 2],
            "rclick": [1, 2],
            "move": [1, 2],
            "drag": [1, 2, 3, 4],
        }
        self.assertEqual(set(samples), g.INPUT_KINDS)
        for kind, value in samples.items():
            self.assertIsNotNone(g._input_script(kind, value), kind)
        for kind in g.STEPS:
            self.assertIsNone(g._input_script(kind, "x"), kind)

    def test_notifications_step_checks_what_is_and_is_not_up(self):
        from unittest import mock

        import golden_test as g

        active = "1 active (newest first):\n  #3    [critical] Store: Disk full"
        with mock.patch.object(
            g.device, "notify_ctl", return_value=active
        ) as ctl:
            g._step_notifications({"contains": "Disk full"}, {})
            ctl.assert_called_with("active")
            g._step_notifications({"lacks": "Disk almost full"}, {})
            with self.assertRaises(g.ScenarioError):
                g._step_notifications({"contains": "Disk almost full"}, {})
            with self.assertRaises(g.ScenarioError):
                g._step_notifications({"lacks": "Disk full"}, {})
            g._step_notifications({"run": "clear"}, {})
            ctl.assert_called_with("clear")

    def test_value_step_takes_one_comparator(self):
        from unittest import mock

        import golden_test as g

        with mock.patch.object(g.waits, "wait_at_most") as at_most:
            g._step_value({"path": "ui/x", "at_most": 20}, {})
            at_most.assert_called_with("ui/x", 20, moniker=None)
            # G8c: a platform component, by its whole moniker.
            step = {"path": "x", "at_most": 1, "platform": "core/timekeeper"}
            g._step_value(step, {})
            at_most.assert_called_with("x", 1, moniker="core/timekeeper")
            with self.assertRaises(g.ScenarioError):
                g._step_value({**step, "component": "camellia_store"}, {})
        for bad in (
            {"path": "ui/x"},
            {"path": "ui/x", "equals": 1, "at_most": 2},
            {"path": "ui/x", "contains": "a", "equals": 1},
        ):
            with self.assertRaises(g.ScenarioError):
                g._step_value(bad, {})

    def test_cat_takes_a_path_and_text_with_spaces(self):
        import golden_test as g

        self.assertEqual(
            g.parse_cat("cat files/a.txt hello there"),
            ("files/a.txt", "hello there"),
        )
        # S6a: `count <folder> <n>`.
        self.assertEqual(
            g.parse_count("count state/trash/files 2"), ("state/trash/files", 2)
        )
        for bad in (
            "count state/trash/files",
            "count state/trash/files two",
            "count  2",
        ):
            with self.assertRaises(g.ScenarioError):
                g.parse_count(bad)
        for bad in ("cat files/a.txt", "cat  hello", "cat"):
            with self.assertRaises(g.ScenarioError):
                g.parse_cat(bad)

    def test_hold_wraps_the_step(self):
        import golden_test as g

        self.assertEqual(
            g._step_script("drag", [1, 2, 3, 4], "Mod"),
            "down Mod; drag 1 2 3 4; up Mod",
        )
        self.assertEqual(
            g._step_script("click", [5, 6], "Mod+Shift"),
            "down Mod; down Shift; click 5 6; up Shift; up Mod",
        )
        self.assertEqual(g._step_script("chord", "Mod+Up"), "chord Mod+Up")
        with self.assertRaises(g.ScenarioError):
            g._step_script("window", {"app": "x"}, "Mod")

    def test_lookup_all_matches_a_wildcard_segment(self):
        import waits

        tree = {
            "windows": {
                "11": {"damage": {"copied": 0}},
                "12": {"damage": {"copied": 4}},
            }
        }
        self.assertEqual(
            sorted(waits.lookup_all(tree, "windows/*/damage/copied")), [0, 4]
        )
        self.assertEqual(
            waits.lookup_all(tree, "windows/11/damage/copied"), [0]
        )
        self.assertEqual(waits.lookup_all(tree, "windows/*/nothing"), [])

    def test_merge_roots_reads_every_tree_of_a_moniker(self):
        # BR1: the browser's tree and Chromium's, filed under one moniker in
        # either order; the first tree wins a clash.
        browser = {
            "payload": {"root": {"browser": {"title": "t"}, "input": {}}}
        }
        chromium = {"payload": {"root": {"version": 1, "input": {"x": 1}}}}
        for entries in ([browser, chromium], [chromium, browser]):
            got = self.waits.merge_roots(entries)
            self.assertEqual(got["browser"], {"title": "t"})
            self.assertEqual(got["version"], 1)
        self.assertEqual(
            self.waits.merge_roots([browser, chromium])["input"], {}
        )
        self.assertEqual(self.waits.merge_roots([{"payload": None}]), {})
        with self.assertRaises(IndexError):
            self.waits.merge_roots([])


class MatrixTest(unittest.TestCase):
    """C12: anchored coordinates and the scale matrix, host-only."""

    def setUp(self):
        import golden_test as g

        self.g = g
        self.saved = g.UNIT_SCALE

    def tearDown(self):
        self.g.UNIT_SCALE = self.saved

    def test_scaling_is_the_identity_at_one(self):
        g = self.g
        g.UNIT_SCALE = 1.0
        for v in (-404, -12, 0, 7, 47, 1124):
            self.assertEqual(g.scaled(v), v)

    def test_scaling_rounds_half_away_from_zero_like_g1(self):
        g = self.g
        g.UNIT_SCALE = 1.35
        self.assertEqual(g.scaled(47), 63)  # 63.45
        self.assertEqual(g.scaled(-12), -16)  # -16.2
        g.UNIT_SCALE = 1.5
        self.assertEqual(g.scaled(1), 2)  # 1.5 rounds away, as UiScale::px
        self.assertEqual(g.scaled(-1), -2)

    def test_every_corner_resolves(self):
        g = self.g
        rect = (10, 20, 100, 50)
        want = {
            "top-left": (10, 20),
            "top": (60, 20),
            "top-right": (110, 20),
            "bottom-left": (10, 70),
            "bottom": (60, 70),
            "bottom-right": (110, 70),
            "center": (60, 45),
        }
        self.assertEqual(set(want), set(g.CORNERS))
        for corner, point in want.items():
            self.assertEqual(g.corner_point(rect, corner), point, corner)
        with self.assertRaises(g.ScenarioError):
            g.corner_point(rect, "middle")

    def test_an_absolute_crop_never_scales(self):
        g = self.g
        g.UNIT_SCALE = 2.0
        self.assertEqual(g._crop_rect({"rect": [1, 2, 3, 4]}, {}), (1, 2, 3, 4))

    def test_a_display_anchored_crop_scales_about_its_anchor(self):
        g = self.g
        g.UNIT_SCALE = 2.0
        spec = {
            "at": "display",
            "corner": "bottom",
            "rect": [-190, -104, 380, 104],
        }
        self.assertEqual(
            g._crop_rect(spec, {}), (960 - 380, 1080 - 208, 760, 208)
        )
        g.UNIT_SCALE = 1.0
        self.assertEqual(
            g._crop_rect(spec, {}), (770, 976, 380, 104), "the base dock crop"
        )

    def test_the_matrix_loads_every_variant_and_scene(self):
        g = self.g
        variants, scenes = g.load_matrix()
        names = [v[0] for v in variants]
        self.assertEqual(
            names,
            [
                "dark-1.0",
                "dark-1.35",
                "dark-2.0",
                "light-1.0",
                "light-1.35",
                "light-2.0",
            ],
        )
        for name, scale, overrides, theme in variants:
            self.assertIn(f"factor: {scale}", overrides, name)
            self.assertIn('dark: "camellia-dark"', theme)
            self.assertIn(
                "prefer_dark: false"
                if name.startswith("light")
                else "prefer_dark: true",
                theme,
            )
        for name, scene in scenes.items():
            self.assertTrue(scene.get("crop"), f"{name} has no crops")
            for crop in scene["crop"]:
                # Every matrix crop is anchored, or it could not follow the scale.
                self.assertIn(
                    "at", crop, f"{name}/{crop['name']} is not anchored"
                )
                if "corner" in crop:
                    self.assertIn(crop["corner"], g.CORNERS)


class UnsettledFrame(unittest.TestCase):
    """A scene that never settles leaves its last frame to look at."""

    def test_the_last_frame_is_kept(self):
        import golden_test

        width, height = golden_test.EXPECTED_SIZE
        error = golden_test.device.DeviceError("never stabilised")
        error.frame = bytes(width * height * 4)
        with tempfile.TemporaryDirectory() as out, mock.patch.object(
            golden_test, "FAILURES", out
        ), mock.patch.object(
            golden_test.device, "screenshot_stable", side_effect=error
        ):
            with self.assertRaises(golden_test.device.DeviceError):
                golden_test.capture("/scratch/scene")
            kept = golden_test.pngio.read(
                os.path.join(out, "scene.unsettled.png")
            )
        self.assertEqual(kept[:2], (width, height))


if __name__ == "__main__":
    unittest.main(verbosity=2)
