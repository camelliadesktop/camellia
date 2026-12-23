#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""N2: check Camellia's translation catalogues (camellia_l10n/README.md).

    python3 src/camellia/tools/check_catalogues.py

A catalogue is a folder with an `i18n.toml` and `i18n/<language>/<crate>.ftl`
files. Fails when a file does not parse, a translation has an id or an
argument its English file lacks, or the crate's BUILD.gn does not list a
file. A string with no translation is not a failure: it shows in English, and
the coverage is reported. Ids used in code are checked by `fl!` when it
compiles.

It reads the part of Fluent's syntax the catalogues use (messages, attributes,
arguments, selectors, references, comments) and refuses the rest, such as a
tab or an unindented continuation line. The forks have their upstream's
catalogues and are not checked.
"""

import os
import re
import sys

CAMELLIA = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SKIPPED = {"third_party_patches", "third_party", ".git", "node_modules"}
FALLBACK = "en"
# What Camellia's own text is translated into: the ten languages most spoken
# in the European Union besides English (g8_n0_intl_design.md §7.3).
LANGUAGES = ("de", "el", "es", "fr", "it", "nl", "pl", "pt", "ro", "sv")
# The l10n crate's own tests' catalogue is not text a user sees.
TEST_CATALOGUES = {"camellia_l10n"}

_ENTRY = re.compile(r"(-?[a-zA-Z][\w-]*) *=(.*)", re.ASCII)
_ATTRIBUTE = re.compile(r"\s+\.([a-zA-Z][\w-]*) *=(.*)", re.ASCII)
_ARGUMENT = re.compile(r"\$([a-zA-Z][\w-]*)", re.ASCII)
_LITERAL = re.compile(r'"(?:[^"\\\n]|\\.)*"')


class Error(Exception):
    pass


def parse(text):
    """{id: set of argument names} of an .ftl file; `id.attribute` for an
    attribute. Raises Error, naming the line, on anything it cannot read."""
    values = {}
    current = None
    for number, line in enumerate(text.splitlines(), 1):
        if "\t" in line:
            raise Error(f"line {number}: a tab (Fluent indents with spaces)")
        if not line.strip() or re.match(r"#{1,3}( |$)", line):
            continue
        entry = _ENTRY.fullmatch(line)
        attribute = _ATTRIBUTE.fullmatch(line)
        if entry:
            current, value = entry.groups()
            message = current
        elif attribute and current and _balanced(values[current]):
            current, value = f"{message}.{attribute.group(1)}", attribute[2]
        elif line[0] in " }" and current:
            values[current].append(line)
            continue
        else:
            raise Error(f"line {number}: not a message: {line.strip()!r}")
        if current in values:
            raise Error(f"line {number}: {current} is defined twice")
        values[current] = [value]
    messages = {}
    for name, lines in values.items():
        body = "\n".join(lines)
        if not _balanced(lines):
            raise Error(f"{name}: unbalanced braces")
        has_attributes = any(n.startswith(name + ".") for n in values)
        if not body.strip() and not has_attributes:
            raise Error(f"{name}: no value")
        if "->" in body and not re.search(r"^\s*\*\[", body, re.M):
            raise Error(f"{name}: a selector without a default (*[...])")
        messages[name] = set(_ARGUMENT.findall(_LITERAL.sub("", body)))
    return messages


def _balanced(lines):
    depth = 0
    for char in _LITERAL.sub("", "\n".join(lines)):
        depth += {"{": 1, "}": -1}.get(char, 0)
        if depth < 0:
            return False
    return depth == 0


def compare(english, other):
    """What is wrong with a translation, as messages."""
    problems = []
    for name, arguments in sorted(other.items()):
        if name not in english:
            problems.append(f"{name}: not in the English file")
            continue
        for extra in sorted(arguments - english[name]):
            problems.append(f"{name}: ${extra} is not in the English text")
    return problems


def check(folder):
    """(problems, {language: translated ids}, English ids) of a catalogue."""
    problems, languages = [], {}
    crate = os.path.basename(folder)
    root = os.path.join(folder, "i18n")
    with open(os.path.join(folder, "BUILD.gn"), encoding="utf-8") as handle:
        build = handle.read()
    if not os.path.isfile(os.path.join(folder, "Cargo.toml")):
        problems.append(f"{crate}: no Cargo.toml (the macros read one)")
    for language in sorted(os.listdir(root)):
        if not os.path.isdir(os.path.join(root, language)):
            problems.append(f"{crate}/i18n/{language}: not a language folder")
            continue
        for name in sorted(os.listdir(os.path.join(root, language))):
            path = f"i18n/{language}/{name}"
            if f'"{path}"' not in build:
                problems.append(f"{crate}/{path}: not in BUILD.gn's inputs")
            if name != f"{crate}.ftl":
                problems.append(f"{crate}/{path}: expected {crate}.ftl")
                continue
            with open(os.path.join(folder, path), encoding="utf-8") as handle:
                try:
                    languages[language] = parse(handle.read())
                except Error as error:
                    problems.append(f"{crate}/{path}: {error}")
    english = languages.pop(FALLBACK, None)
    if english is None:
        problems.append(f"{crate}: no readable English catalogue")
        return problems, {}, set()
    for language, messages in languages.items():
        problems += [
            f"{crate}/i18n/{language}: {p}" for p in compare(english, messages)
        ]
    translated = {k: set(v) & set(english) for k, v in languages.items()}
    return problems, translated, set(english)


def catalogues(root=CAMELLIA):
    found = []
    for folder, subfolders, files in os.walk(root):
        subfolders[:] = [s for s in subfolders if s not in SKIPPED]
        if "i18n.toml" in files:
            found.append(folder)
    return sorted(found)


def report(root=CAMELLIA):
    """(problems, coverage lines) over every catalogue."""
    problems, lines = [], []
    for folder in catalogues(root):
        found, languages, english = check(folder)
        problems += found
        crate = os.path.basename(folder)
        for language in LANGUAGES:
            if crate not in TEST_CATALOGUES and language not in languages:
                lines.append(f"{crate} {language} not translated")
        for language, ids in sorted(languages.items()):
            missing = sorted(english - ids)
            line = f"{crate} {language} {len(ids)}/{len(english)}"
            lines.append(
                line + (f" (missing {', '.join(missing)})" if missing else "")
            )
    return problems, lines


def main():
    problems, lines = report()
    print("\n".join(lines))
    for problem in problems:
        print(f"ERROR: {problem}")
    print(f"{len(catalogues())} catalogue(s), {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
