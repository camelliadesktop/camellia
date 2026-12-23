#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""Host tests for check_catalogues.py, and the check itself over Camellia's
catalogues (so `run_all.py`'s host stage runs it)."""

import os
import re
import tempfile
import unittest

import check_catalogues as cc

GOOD = """\
# A comment
hello = Hello, { $name }
    and welcome
field =
    .label = Name
items =
    { $count ->
        [one] { $count } item
       *[other] { $count } items
    }
brace = a { "{" } is literal
"""


class ParseTest(unittest.TestCase):
    def test_messages_and_their_arguments(self):
        self.assertEqual(
            cc.parse(GOOD),
            {
                "hello": {"name"},
                "field": set(),
                "field.label": set(),
                "items": {"count"},
                "brace": set(),
            },
        )

    def test_what_fluent_would_drop_is_an_error(self):
        for text, why in [
            ("hello world", "not a message"),
            ("a = 1\na = 2", "twice"),
            ("a = { $b", "unbalanced"),
            ("a = b }", "unbalanced"),
            ("a =", "no value"),
            ("a = 1\n\tb", "tab"),
            ("a = { $n ->\n  [one] x\n }", "default"),
            ("a = 1\nunindented text", "not a message"),
        ]:
            with self.subTest(text), self.assertRaisesRegex(cc.Error, why):
                cc.parse(text)


class CheckTest(unittest.TestCase):
    def catalogue(self, listed=("en", "el"), **languages):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        folder = os.path.join(root.name, "app")
        for language, text in languages.items():
            os.makedirs(os.path.join(folder, "i18n", language))
            path = os.path.join(folder, "i18n", language, "app.ftl")
            with open(path, "w", encoding="utf-8") as handle:
                handle.write(text)
        with open(os.path.join(folder, "BUILD.gn"), "w") as handle:
            handle.write("".join(f'"i18n/{x}/app.ftl"\n' for x in listed))
        for name in ("i18n.toml", "Cargo.toml"):
            open(os.path.join(folder, name), "w").close()
        return root.name

    def test_missing_translations_are_reported_not_failed(self):
        root = self.catalogue(en="a = A\nb = B", el="a = Α")
        problems, coverage = cc.report(root)
        self.assertEqual(problems, [])
        self.assertIn("app el 1/2 (missing b)", coverage)
        self.assertIn("app fr not translated", coverage)

    def test_a_stray_file_is_named_not_a_crash(self):
        root = self.catalogue(en="a = A", el="a = Α")
        open(os.path.join(root, "app", "i18n", "README.md"), "w").close()
        self.assertEqual(
            cc.report(root)[0], ["app/i18n/README.md: not a language folder"]
        )

    def test_a_translation_may_not_add_ids_or_arguments(self):
        root = self.catalogue(en="a = A { $x }", el="a = { $y }\nc = Γ")
        problems, _ = cc.report(root)
        self.assertEqual(len(problems), 2)
        self.assertIn("$y", problems[0])
        self.assertIn("c: not in the English", problems[1])

    def test_build_gn_lists_every_file(self):
        root = self.catalogue(listed=("en",), en="a = A", el="a = Α")
        self.assertIn("BUILD.gn", cc.report(root)[0][0])

    def test_english_is_required(self):
        self.assertIn("English", cc.report(self.catalogue(el="a = Α"))[0][0])


class CamelliaTest(unittest.TestCase):
    def test_every_catalogue_is_sound(self):
        problems, coverage = cc.report()
        print("\n".join(coverage))
        self.assertTrue(cc.catalogues())
        self.assertEqual(problems, [])

    def test_settings_offers_every_language_the_toolkit_has(self):
        table = os.path.join(
            cc.CAMELLIA, "camellia_settings_app", "src", "languages.rs"
        )
        with open(table, encoding="utf-8") as handle:
            offered = set(
                re.findall(r'^    \("([\w-]+)", "', handle.read(), re.M)
            )
        toolkit = set(
            os.listdir(
                os.path.join(
                    cc.CAMELLIA, "third_party_patches/forks/libcosmic/i18n"
                )
            )
        )
        # Offered as their regions (en, pt) or another spelling (sr-Cyrl).
        self.assertEqual(toolkit - offered, {"en", "pt", "sr-Cyrl"})


if __name__ == "__main__":
    unittest.main()
