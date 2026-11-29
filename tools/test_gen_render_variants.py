# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

"""W3a: //src/camellia/render/BUILD.gn is what the generator makes of the
current //third_party/rust_crates/BUILD.gn, and the copies differ from their
gnaw targets only where the generator means them to."""

import os
import re
import subprocess
import sys
import unittest

sys.path.insert(0, os.path.dirname(__file__))
import gen_render_variants as gen  # noqa: E402


class GenRenderVariantsTest(unittest.TestCase):
    def test_render_build_is_current(self):
        result = subprocess.run(
            [
                sys.executable,
                os.path.join(
                    os.path.dirname(__file__), "gen_render_variants.py"
                ),
                "--check",
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def generated(self):
        with open(gen.RUST_CRATES) as f:
            return gen.generate(f.read())

    def block(self, text, name):
        m = re.search(r'rustc_library\("%s"\) \{\n(.*?)\n\}' % name, text, re.S)
        self.assertIsNotNone(m, name)
        return m.group(1)

    def test_gpu_renderer_has_wgpu_and_no_tiny_skia(self):
        b = self.block(self.generated(), "iced_renderer_gpu")
        self.assertIn('feature=\\"wgpu-bare\\"', b)
        self.assertNotIn('feature=\\"tiny-skia\\"', b)
        self.assertNotIn("iced_tiny_skia", b.split("rustflags")[0])
        self.assertIn("//third_party/rust_crates:iced_wgpu", b)

    def test_cpu_gpu_renderer_has_both(self):
        b = self.block(self.generated(), "iced_renderer_cpu_gpu")
        self.assertIn('feature=\\"wgpu-bare\\"', b)
        self.assertIn('feature=\\"tiny-skia\\"', b)

    def test_copies_depend_on_each_other_not_on_the_cpu_targets(self):
        text = self.generated()
        for variant in ("gpu", "cpu_gpu"):
            b = self.block(text, f"libcosmic_{variant}")
            for crate in ("iced_renderer", "iced_widget", "iced"):
                self.assertIn(f'":{crate}_{variant}"', b)
                self.assertNotRegex(b, r"rust_crates:%s-v" % crate)

    def test_each_copy_has_its_own_metadata(self):
        text = self.generated()
        metas = re.findall(r'"-Cmetadata=([^"]+)"', text)
        self.assertEqual(
            len(metas), len(set(metas)), "two copies share -Cmetadata"
        )
        self.assertTrue(all(m.endswith(("gpu", "cpu_gpu")) for m in metas))

    def test_the_gpu_only_list_names_real_targets(self):
        gni = os.path.join(os.path.dirname(gen.OUTPUT), "render_backend.gni")
        with open(gni) as f:
            text = f.read()

        def listed(name):
            rest = text[text.index(f"{name} = [") :]
            return rest[: rest.index("]")]

        block = listed("camellia_gpu_only_targets") + listed(
            "camellia_cpu_stack_targets"
        )
        labels = re.findall(r'"//third_party/rust_crates:([^"]+)"', block)
        self.assertTrue(labels)
        with open(gen.RUST_CRATES) as f:
            rust_crates = f.read()
        for name in labels:
            self.assertIn(
                f'rustc_library("{name}")',
                rust_crates,
                f"{name} is gone: update the list",
            )


if __name__ == "__main__":
    unittest.main()
