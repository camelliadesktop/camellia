#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host tests for the appliance's network prompt (H0d B5)."""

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

import camellia_network as cn  # noqa: E402

LAPTOP = (
    "wifi:disconnected\nethernet:unavailable\nloopback:connected (externally)\n"
)


class DevicesTest(unittest.TestCase):
    def test_nmcli_terse_lines(self):
        self.assertEqual(
            cn.parse_devices(LAPTOP),
            [
                ("wifi", "disconnected"),
                ("ethernet", "unavailable"),
                ("loopback", "connected (externally)"),
            ],
        )
        self.assertEqual(cn.parse_devices(""), [])


class PlanTest(unittest.TestCase):
    def test_online_needs_nothing(self):
        self.assertEqual(cn.plan(True, cn.parse_devices(LAPTOP)), "online")

    def test_offline_with_a_card_asks(self):
        self.assertEqual(cn.plan(False, cn.parse_devices(LAPTOP)), "ask")
        self.assertEqual(cn.plan(False, [("ethernet", "unavailable")]), "ask")

    def test_offline_with_no_card_starts_anyway(self):
        self.assertEqual(
            cn.plan(False, [("loopback", "connected (externally)")]),
            "no-device",
        )
        self.assertEqual(cn.plan(False, []), "no-device")


if __name__ == "__main__":
    unittest.main()
