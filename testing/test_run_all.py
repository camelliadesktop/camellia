#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Host-only tests for run_all.py's parsing (no device).

    python3 src/camellia/testing/test_run_all.py
"""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import run_all  # noqa: E402


class ParseFxTest(unittest.TestCase):
    def test_all_passed(self):
        out = "...\nPASSED: fuchsia-pkg://fuchsia.com/a#meta/a.cm\nRAN: 25 | PASSED: 25 | FAILED: 0 | SKIPPED: 0\n"
        self.assertEqual(
            run_all.parse_fx_test(out), (True, "25/25 packages passed")
        )

    def test_a_failure_is_named(self):
        out = (
            "\x1b[1m\x1b[31mFAILED: fuchsia-pkg://fuchsia.com/x#meta/x_tests.cm\x1b[0m\n"
            "RAN: 3 | PASSED: 2 | FAILED: 1 | SKIPPED: 0\n"
        )
        ok, detail = run_all.parse_fx_test(out)
        self.assertFalse(ok)
        self.assertIn("2/3", detail)
        self.assertIn("meta/x_tests.cm", detail)

    def test_no_summary_is_a_failure(self):
        ok, detail = run_all.parse_fx_test("ERROR: Failed to build.\n")
        self.assertFalse(ok)
        self.assertIn("no summary", detail)

    def test_nothing_ran_is_a_failure(self):
        self.assertFalse(
            run_all.parse_fx_test(
                "RAN: 0 | PASSED: 0 | FAILED: 0 | SKIPPED: 0"
            )[0]
        )


class ParseUnittest(unittest.TestCase):
    def test_ok(self):
        out = "....\n------\nRan 44 tests in 0.2s\n\nOK\n"
        self.assertEqual(run_all.parse_unittest(out), (True, "44 test(s)"))

    def test_failures(self):
        out = "..F\n------\nRan 3 tests in 0.1s\n\nFAILED (failures=1)\n"
        self.assertEqual(
            run_all.parse_unittest(out), (False, "3 test(s), failures=1")
        )

    def test_no_summary_is_a_failure(self):
        self.assertFalse(
            run_all.parse_unittest("ImportError: no module named x\n")[0]
        )

    def test_nothing_ran_is_a_failure(self):
        self.assertFalse(
            run_all.parse_unittest("Ran 0 tests in 0.0s\n\nOK\n")[0]
        )


class ParseGolden(unittest.TestCase):
    def test_passed(self):
        self.assertEqual(
            run_all.parse_golden("x\nPASSED: 21 scenario(s)\n"),
            (True, "21 scenario(s)"),
        )

    def test_passed_with_repeat(self):
        self.assertEqual(
            run_all.parse_golden("PASSED: 21 scenario(s) x 3 runs\n"),
            (True, "21 scenario(s) x 3 runs"),
        )

    def test_failed_names(self):
        ok, detail = run_all.parse_golden(
            "FAILED: [2/3] dock, toast\nArtifacts in ...\n"
        )
        self.assertFalse(ok)
        self.assertIn("[2/3] dock, toast", detail)

    def test_not_authoritative_fails_even_when_green(self):
        out = (
            "  WARNING: ... Goldens from this run are not authoritative -- re-run with --reset.\n"
            "PASSED: 21 scenario(s)\n"
        )
        self.assertFalse(run_all.parse_golden(out)[0])


class Merkle(unittest.TestCase):
    def test_component_show(self):
        root = "a1" * 32
        self.assertEqual(
            run_all.parse_merkle(f"   Merkle root:  {root}\n"), root
        )
        self.assertIsNone(run_all.parse_merkle("Error: no such component"))

    def test_manifest(self):
        manifest = {
            "blobs": [
                {"path": "bin/x", "merkle": "0" * 64},
                {"path": "meta/", "merkle": "f" * 64},
            ]
        }
        self.assertEqual(run_all.manifest_merkle(manifest), "f" * 64)
        self.assertIsNone(run_all.manifest_merkle({"blobs": []}))


if __name__ == "__main__":
    unittest.main()
