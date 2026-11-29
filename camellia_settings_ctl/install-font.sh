#!/usr/bin/env bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
#
# K4d: install a font file from the host into the running Camellia session.
#
#   install-font.sh path/to/Font-Regular.ttf
#
# Until the platform has a file picker (Epic S) there is no way to hand a file
# to the Settings application, so this pushes the file into `settings-ctl`'s
# own /data over `ffx target ssh` (the golden harness's route into a
# component's storage) and runs `settings-ctl fonts install` there, which
# sends it to camellia_font_server through the privileged
# `camellia.fonts.Manager`. The server validates it; a refusal is printed.
# The pushed copy is deleted afterwards either way.
set -euo pipefail

if [[ $# -ne 1 || ! -f "$1" ]]; then
  echo "usage: $0 <font file (.ttf, .otf or .ttc)>" >&2
  exit 2
fi
file="$1"
name="$(basename "$file")"
moniker="core/session-manager/session:session/camellia_settings_ctl"
data="/data/persistent/session-manager:0/children/session:session:0/children/camellia_settings_ctl:0/data"

ffx component resolve "$moniker" >/dev/null
ffx target ssh "mkdir -p '$data' && cat > '$data/$name'" < "$file"
trap 'ffx target ssh "rm -f \"$data/$name\"" >/dev/null 2>&1 || true' EXIT
ffx component explore "$moniker" -l namespace \
  --tools fuchsia-pkg://fuchsia.com/camellia_settings_ctl \
  -c "settings-ctl fonts install /data/$name"
