#!/usr/bin/env bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
#
# Propagate a LICENCE into fork subcrate directories that ship none.
#
# Usage: propagate-fork-licenses.sh <forks-dir> <fork-name> [fork-name ...]
#
# The fork list is REQUIRED. //third_party/rust_crates/forks also holds
# Fuchsia's own forks, and some of them (zstd-sys) are declared
# `uses_fuchsia_license = true`, which cargo-gnaw rejects outright if the
# directory also contains a licence file: "has license files but is set with
# uses_fuchsia_license = true". Walking every fork put a LICENSE in zstd-sys
# and broke `fx update-rustc-third-party` on 2026-09-20. Only Camellia's own
# forks may ever be written to.
#
# The text copied is the **nearest enclosing licence inside the fork itself** --
# libcosmic/LICENSE (MPL-2.0) for libcosmic's own subcrates, iced/LICENSE (MIT,
# Hector Ramon and the Iced contributors) for everything under iced/. It is
# emphatically NOT $FUCHSIA_DIR/LICENSE: until 2026-09-20 this step stamped
# Fuchsia's BSD notice, "Copyright 2019 The Fuchsia Authors", onto 103
# third-party subcrate directories, restating the terms of code we neither
# wrote nor own. A fork subcrate is licensed by its own project, never by us.
#
# This script is the single authority for those files, which is why the fork
# patches in patches/ deliberately do not carry them (see README.md,
# "Regenerating the fork patches").

set -euo pipefail

FORKS_DIR="${1:?usage: propagate-fork-licenses.sh <forks-dir> <fork-name> [fork-name ...]}"
shift
if [[ $# -eq 0 ]]; then
  echo "propagate-fork-licenses.sh: refusing to walk every fork; name Camellia's own" >&2
  exit 1
fi

python3 - "$FORKS_DIR" "$@" <<'PY'
import os, shutil, sys

LICENSE_NAMES = ('LICENSE', 'LICENCE', 'license', 'COPYING', 'COPYRIGHT')

forks_dir = sys.argv[1]
only = set(sys.argv[2:])


def nearest_license(start, stop):
    """First licence file at or above 'start', bounded by 'stop'."""
    d = start
    while True:
        for n in sorted(os.listdir(d)):
            if n.startswith(('LICENSE', 'LICENCE')) and os.path.isfile(os.path.join(d, n)):
                return os.path.join(d, n)
        if os.path.samefile(d, stop):
            return None
        d = os.path.dirname(d)


for fork in sorted(only):
    root = os.path.join(forks_dir, fork)
    if not os.path.isdir(root):
        continue
    for cur, dirs, files in os.walk(root):
        dirs[:] = [x for x in dirs if x not in ('.git', 'target')]
        if 'Cargo.toml' not in files:
            continue
        if any(n.startswith(LICENSE_NAMES) for n in files):
            continue
        src = nearest_license(os.path.dirname(cur), root)
        if src is None:
            print('WARNING: no licence to propagate for ' + cur, file=sys.stderr)
            continue
        shutil.copy(src, os.path.join(cur, 'LICENSE'))
PY
