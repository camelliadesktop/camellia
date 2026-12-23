#!/usr/bin/env python3
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
"""Formats Camellia's own sources in Fuchsia's style (STYLE.md).

`fx format-code` formats only files `fuchsia.git` tracks, and `src/camellia`
is its own repository, so this runs the same formatters with the same
configuration over Camellia's tracked files:

  Rust     rustfmt with $FUCHSIA_DIR/rustfmt.toml
  C/C++    clang-format with $FUCHSIA_DIR/.clang-format
  GN       gn format
  CML      cmc format (a host tool from the build directory)
  Python   Fuchsia's python_format.py: autoflake, isort and black with
           $FUCHSIA_DIR/pyproject.toml

Never touched: the forks and everything else under third_party_patches/
(they keep their upstream style), vendored third-party code, and generated
files (their generators own their format).

Usage:
  tools/format.py            format every file in place
  tools/format.py --check    list the files that are not formatted; exit 1 if any
  tools/format.py FILE...    only these files (paths relative to src/camellia)
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
CAMELLIA_DIR = os.path.dirname(HERE)
FUCHSIA_DIR = os.path.abspath(os.path.join(CAMELLIA_DIR, "..", ".."))
PLATFORM = "linux-x64"

# Not Camellia's to format.
EXCLUDED_PREFIXES = (
    "third_party_patches/",  # forks, patches, compat shims, submodules
    "camellia-media-player/third_party/",  # vendored libyuv
)

# Written by a generator, which owns their format. A generated Rust file is
# also kept out of rustfmt by `#[rustfmt::skip]` on its `mod` declaration,
# because rustfmt formats a file's child modules.
GENERATED = frozenset(
    {
        "render/BUILD.gn",  # tools/gen_render_variants.py
        "camellia_edit/cosmic_edit_sources.gni",
        "camellia_files/cosmic_files_sources.gni",
        "camellia_icons/icon_sources.gni",
        "camellia_wm/src/layout_data/generated.rs",
        "camellia_layouts/src/names.rs",
    }
)

KINDS = {
    ".rs": "rust",
    ".c": "cpp",
    ".cc": "cpp",
    ".cpp": "cpp",
    ".h": "cpp",
    ".gn": "gn",
    ".gni": "gn",
    ".cml": "cml",
    ".py": "python",
}


def select(paths):
    """{kind: [path]} for the paths this tool formats, in order. Pure."""
    out = {}
    for path in paths:
        if path.startswith(EXCLUDED_PREFIXES) or path in GENERATED:
            continue
        kind = KINDS.get(os.path.splitext(path)[1])
        if kind:
            out.setdefault(kind, []).append(path)
    return out


def tracked():
    """The files a commit of the whole tree would hold: new ones too, and not
    one that is deleted (rustfmt stops at a missing file)."""
    out = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=CAMELLIA_DIR,
        check=True,
        capture_output=True,
    ).stdout
    paths = [p for p in out.decode().split("\0") if p]
    return [p for p in paths if os.path.isfile(os.path.join(CAMELLIA_DIR, p))]


def _build_dir():
    with open(
        os.path.join(FUCHSIA_DIR, ".fx-build-dir"), encoding="utf-8"
    ) as f:
        return os.path.join(FUCHSIA_DIR, f.read().strip())


def _prebuilt(*parts):
    return os.path.join(FUCHSIA_DIR, "prebuilt", "third_party", *parts)


def _abs(paths):
    return [os.path.join(CAMELLIA_DIR, p) for p in paths]


def _batches(items, size=200):
    for i in range(0, len(items), size):
        yield items[i : i + size]


def rust(paths, check):
    cmd = [
        _prebuilt("rust", PLATFORM, "bin", "rustfmt"),
        "--edition",
        "2024",
        "--config-path",
        os.path.join(FUCHSIA_DIR, "rustfmt.toml"),
    ]
    bad = set()
    for batch in _batches(paths):
        if check:
            res = subprocess.run(
                cmd + ["--check", "-l"] + _abs(batch),
                capture_output=True,
                text=True,
            )
            if res.returncode not in (0, 1):
                raise SystemExit(f"rustfmt failed:\n{res.stderr}")
            bad.update(
                os.path.relpath(l, CAMELLIA_DIR)
                for l in res.stdout.split()
                if l
            )
        else:
            subprocess.run(cmd + _abs(batch), check=True)
    return bad


def cpp(paths, check):
    cmd = [
        _prebuilt("clang", PLATFORM, "bin", "clang-format"),
        "-style=file",
        "-fallback-style=Google",
        "-sort-includes",
    ]
    bad = set()
    for path in paths:
        if check:
            res = subprocess.run(
                cmd + ["--dry-run", "--Werror", _abs([path])[0]],
                capture_output=True,
            )
            if res.returncode != 0:
                bad.add(path)
        else:
            subprocess.run(cmd + ["-i", _abs([path])[0]], check=True)
    return bad


def gn(paths, check):
    exe = _prebuilt("gn", PLATFORM, "gn")
    bad = set()
    for path in paths:
        if check:
            # --dry-run: 0 formatted, 2 would change, else an error.
            res = subprocess.run(
                [exe, "format", "--dry-run", _abs([path])[0]],
                capture_output=True,
                text=True,
            )
            if res.returncode == 2:
                bad.add(path)
            elif res.returncode != 0:
                raise SystemExit(f"gn format failed on {path}:\n{res.stderr}")
        else:
            subprocess.run(
                [exe, "format", _abs([path])[0]],
                check=True,
                capture_output=True,
            )
    return bad


def cml(paths, check):
    exe = os.path.join(_build_dir(), "host_x64", "cmc")
    if not os.path.exists(exe):
        raise SystemExit(
            f"{exe} is missing: run `fx build` first (cmc is a host tool)"
        )
    bad = set()
    for path in paths:
        full = _abs([path])[0]
        res = subprocess.run(
            [exe, "format", full], capture_output=True, text=True
        )
        if res.returncode != 0:
            raise SystemExit(f"cmc format failed on {path}:\n{res.stderr}")
        with open(full, encoding="utf-8") as f:
            original = f.read()
        if res.stdout != original:
            bad.add(path)
            if not check:
                with open(full, "w", encoding="utf-8") as f:
                    f.write(res.stdout)
    return bad


def python(paths, check):
    py = _prebuilt("python3", PLATFORM, "bin", "python3")
    with tempfile.TemporaryDirectory() as tmp:
        output = os.path.join(tmp, "formatted.json")
        subprocess.run(
            [
                py,
                os.path.join(
                    FUCHSIA_DIR, "scripts", "shac", "python_format.py"
                ),
                "--python",
                py,
                "--autoflake",
                os.path.join(
                    FUCHSIA_DIR, "third_party", "pylibs", "autoflake", "main.py"
                ),
                "--isort",
                os.path.join(
                    FUCHSIA_DIR, "third_party", "pylibs", "isort", "main.py"
                ),
                "--black",
                _prebuilt("black", PLATFORM, "black"),
                "--pyproject-toml",
                os.path.join(FUCHSIA_DIR, "pyproject.toml"),
                "--output",
                output,
            ]
            # Relative paths only: it copies them into a scratch directory.
            + [os.path.relpath(p, FUCHSIA_DIR) for p in _abs(paths)],
            check=True,
            cwd=FUCHSIA_DIR,
        )
        with open(output, encoding="utf-8") as f:
            changed = json.load(f)
    bad = set()
    for path, formatted in changed.items():
        full = path if os.path.isabs(path) else os.path.join(FUCHSIA_DIR, path)
        bad.add(os.path.relpath(full, CAMELLIA_DIR))
        if not check:
            with open(full, "w", encoding="utf-8") as f:
                f.write(formatted)
    return bad


FORMATTERS = {"rust": rust, "cpp": cpp, "gn": gn, "cml": cml, "python": python}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--check", action="store_true", help="report, do not change"
    )
    parser.add_argument(
        "files", nargs="*", help="paths relative to src/camellia"
    )
    args = parser.parse_args(argv)

    selected = select(args.files or tracked())
    bad = set()
    for kind, paths in selected.items():
        bad |= FORMATTERS[kind](paths, args.check)
    total = sum(len(p) for p in selected.values())
    if args.check:
        for path in sorted(bad):
            print(f"not formatted: {path}")
        print(f"{total - len(bad)}/{total} files formatted")
        return 1 if bad else 0
    print(f"formatted {total} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
