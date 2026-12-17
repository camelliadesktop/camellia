#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""Builds and runs test_aemu_host_layer.c with the host's gcc (H0d §4.4)."""

import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
FUCHSIA_DIR = os.path.abspath(os.path.join(HERE, "..", "..", "..", ".."))
VULKAN_HEADERS = os.path.join(
    FUCHSIA_DIR, "third_party", "Vulkan-Headers", "src", "include"
)


class MemoryRewriteTest(unittest.TestCase):
    @unittest.skipIf(shutil.which("gcc") is None, "no gcc on this host")
    def test_memory_rewrite(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = os.path.join(tmp, "test_aemu_host_layer")
            # The layer's own flags (build_appliance.layer_build_command).
            subprocess.run(
                [
                    "gcc",
                    "-std=c11",
                    "-D_GNU_SOURCE",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-Wno-unused-function",
                    "-I",
                    VULKAN_HEADERS,
                    "-o",
                    binary,
                    os.path.join(HERE, "test_aemu_host_layer.c"),
                    "-lpthread",
                ],
                check=True,
            )
            result = subprocess.run(
                [binary], capture_output=True, text=True, check=False
            )
            self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
