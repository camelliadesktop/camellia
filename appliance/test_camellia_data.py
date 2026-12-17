#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host tests for the appliance's camellia-data service (H0d B3)."""

import os
import sys
import unittest

sys.path.insert(
    0,
    os.path.join(
        os.path.dirname(os.path.abspath(__file__)),
        "mkosi",
        "mkosi.extra",
        "usr",
        "lib",
        "camellia",
    ),
)

import camellia_data as cd  # noqa: E402

GIB = 1 << 30


class PlanTest(unittest.TestCase):
    def test_a_live_disk_is_kept_whatever_the_space(self):
        self.assertEqual(cd.plan(True, 0, GIB), "keep")
        self.assertEqual(cd.plan(True, 100 * GIB, GIB), "keep")

    def test_first_boot_copies_when_there_is_room(self):
        self.assertEqual(cd.plan(False, 20 * GIB, GIB), "copy")
        self.assertEqual(cd.plan(False, 2 * GIB, GIB), "copy")

    def test_a_stick_no_larger_than_the_image_is_too_small(self):
        # The image's own 256 MB partition, never grown.
        self.assertEqual(cd.plan(False, 240 << 20, 756 << 20), "too-small")
        # Room for the copy but not for the guest's first writes.
        self.assertEqual(cd.plan(False, GIB + (800 << 20), GIB), "too-small")

    def test_try_camellia_makes_no_live_disk(self):
        self.assertEqual(cd.plan(False, 20 * GIB, GIB, trying=True), "try")
        self.assertEqual(cd.plan(True, 20 * GIB, GIB, trying=True), "keep")

    def test_sizes_are_shown_in_gb(self):
        self.assertEqual(cd.gib(int(1.5 * GIB)), "1.5 GB")


class ProgressTest(unittest.TestCase):
    """B7: the first boot's copy takes minutes on a slow stick."""

    GB = 1 << 30

    def test_the_start_shows_no_estimate(self):
        self.assertEqual(
            cd.progress_line(0, self.GB, 0),
            "first boot: preparing Camellia, 0%",
        )

    def test_minutes_left_from_the_rate_so_far(self):
        # A quarter in 60 s: three quarters take about 3 min more.
        self.assertEqual(
            cd.progress_line(self.GB // 4, self.GB, 60),
            "first boot: preparing Camellia, 25% (about 3 min left)",
        )

    def test_seconds_left_near_the_end(self):
        self.assertEqual(
            cd.progress_line(900, 1000, 270),
            "first boot: preparing Camellia, 90% (about 30 s left)",
        )

    def test_the_end_shows_no_estimate(self):
        self.assertEqual(
            cd.progress_line(self.GB, self.GB, 270),
            "first boot: preparing Camellia, 100%",
        )


if __name__ == "__main__":
    unittest.main()
