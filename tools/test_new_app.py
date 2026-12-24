#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""T-APP: camellia_template_example is what new_app.py makes today.

The example builds and runs with everything else, so a template, an upstream
pin or a runtime change that breaks new applications is seen. After a change
to the templates or the pin, make it again:

    rm -r src/camellia/camellia_template_example
    python3 src/camellia/tools/test_new_app.py --remake
"""

import os
import sys
import tempfile
import unittest

import new_app

EXAMPLE = "camellia_template_example"
ARGS = [
    "org.camelliadesktop.test.Template",
    "Template Example",
    "--package",
    EXAMPLE,
    "--applet",
]


def contents(folder):
    out = {}
    for root, _, files in os.walk(folder):
        for name in files:
            path = os.path.join(root, name)
            with open(path, encoding="utf-8") as f:
                out[os.path.relpath(path, folder)] = f.read()
    return out


class NewAppTest(unittest.TestCase):
    def test_the_example_is_what_the_generator_makes(self):
        with tempfile.TemporaryDirectory() as made:
            new_app.main(ARGS + ["--out", made])
            want = contents(made)
        have = contents(os.path.join(new_app.CAMELLIA, EXAMPLE))
        self.assertEqual(sorted(have), sorted(want))
        for path, text in want.items():
            self.assertEqual(have[path], text, f"{path}: see this file's head")

    def test_an_app_without_an_applet_mentions_none(self):
        files = new_app.generate(
            "org.camelliadesktop.App",
            "App",
            "An app",
            "app",
            False,
            "MIT",
            "https://a.b",
        )
        self.assertFalse([p for p in files if "applet" in p])
        self.assertNotIn("applet", files["app.ron"] + files["BUILD.gn"])

    def test_names(self):
        for app_id, package in (
            ("org.camelliadesktop.Weather", "weather"),
            ("org.camelliadesktop.MyWeather", "my_weather"),
            ("org.camelliadesktop.my-weather", "my_weather"),
        ):
            self.assertEqual(new_app.package_name(app_id), package)

    def test_what_would_not_build_is_refused(self):
        for bad in (
            ["Weather", "Weather"],
            ["org.camelliadesktop.App", 'A "name"'],
            ["org.camelliadesktop.App", "Costs $root_build_dir"],
            ["org.camelliadesktop.App", "Two\rlines"],
            ["org.camelliadesktop.Caf\u00e9", "Caf\u00e9"],
        ):
            with self.assertRaises(SystemExit):
                new_app.main(bad + ["--out", "/nonexistent"])


if __name__ == "__main__":
    if "--remake" in sys.argv:
        sys.exit(new_app.main(ARGS))
    unittest.main()
