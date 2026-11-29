#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""Host tests for format.py's file selection: what it formats, and what it
must never touch."""

import unittest

import format as fmt


class SelectTest(unittest.TestCase):
    def test_kinds_by_extension(self):
        got = fmt.select(
            [
                "camellia_wm/src/main.rs",
                "camellia-media-player/main.cc",
                "camellia-media-player/player_impl.h",
                "camellia_wm/BUILD.gn",
                "base_packages.gni",
                "camellia_wm/meta/camellia_wm.cml",
                "testing/run_all.py",
            ]
        )
        self.assertEqual(got["rust"], ["camellia_wm/src/main.rs"])
        self.assertEqual(
            got["cpp"],
            [
                "camellia-media-player/main.cc",
                "camellia-media-player/player_impl.h",
            ],
        )
        self.assertEqual(
            got["gn"], ["camellia_wm/BUILD.gn", "base_packages.gni"]
        )
        self.assertEqual(got["cml"], ["camellia_wm/meta/camellia_wm.cml"])
        self.assertEqual(got["python"], ["testing/run_all.py"])

    def test_forks_and_patches_are_never_formatted(self):
        self.assertEqual(
            fmt.select(
                [
                    "third_party_patches/forks/libcosmic/src/core.rs",
                    "third_party_patches/forks/cosmic_files/src/app.rs",
                    "third_party_patches/gen_camellia_icons.py",
                    "third_party_patches/local-BUILD.gn",
                ]
            ),
            {},
        )

    def test_vendored_code_is_never_formatted(self):
        self.assertEqual(
            fmt.select(
                ["camellia-media-player/third_party/libyuv/source/row_gcc.cc"]
            ),
            {},
        )

    def test_generated_files_are_left_to_their_generators(self):
        self.assertEqual(fmt.select(sorted(fmt.GENERATED)), {})

    def test_other_files_are_ignored(self):
        self.assertEqual(
            fmt.select(["README.md", "camellia_icons/icons/a.svg", "app.ron"]),
            {},
        )


if __name__ == "__main__":
    unittest.main()
