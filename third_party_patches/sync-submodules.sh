#!/usr/bin/env bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
#
# Restore Camellia's forks into the live Fuchsia tree, and prove the two
# independent records of each fork still agree.
#
# There are two records of every fork edit:
#   forks/<name>/       the blessed copy -- the SOURCE OF TRUTH, deployed below
#   submodules/<name>/  pristine upstream, plus patches/<name>.patch as a delta
#
# Step 2 verifies the second against the first; step 3 deploys the first.
#
# Deploying from `forks/` (not `submodules/`) is deliberate and was a bug fix
# on 2026-09-20. Step 3 used to copy the *submodule* over the live tree while
# step 2 patched only four of the seven forks, so every run silently deployed
# pristine upstream for `raw-window-handle`, `softbuffer` and
# `atomicwrites_cosmic` -- destroying ~940 lines including the whole of
# `raw-window-handle/src/fuchsia.rs` and `softbuffer/src/backends/fuchsia.rs`,
# i.e. the entire iced-0.14 render path. It exited 0 while doing it. This is
# the same shape as the `-p1 ... || true` bug fixed on 2026-08-30: a recovery
# tool that quietly deploys upstream over Camellia's work.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CAMELLIA_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
FUCHSIA_DIR="$(cd "$CAMELLIA_DIR/../.." && pwd)"

# All seven forks. Only the four in PATCHED have a submodule+patch record; the
# other three are blessed-copy-only, which is why step 2 cannot verify them and
# step 3 must never source from `submodules/`.
#
# cosmic_files (S3.1) and cosmic_edit (S3.6) are in PATCHED but not in ALL_FORKS: it is GPL and built
# by GN from //src/camellia, so its blessed copy *is* the live copy and there
# is nothing to deploy (s3_file_chooser.md section 5.1). The compio forks
# (S3.1), cosmic-text and cosmic-syntax-theme (S3.6), recently-used-xbel (S6b)
# cryoglyph (W0b) and polling (DEBT19) are blessed-copy-only and deployed like
# raw-window-handle.
# recently-used-xbel was missing from this list until 2026-11-26, so a sync
# after a jiri reset would have left the stock crate in place.
ALL_FORKS=(raw-window-handle softbuffer softbuffer_cosmic winit_cosmic
           libcosmic window_clipboard_cosmic atomicwrites_cosmic
           compio-driver-0.11.4 compio-runtime-0.11.0 cosmic-text-0.19.0
           cosmic-syntax-theme cryoglyph recently-used-xbel-1.2.0 polling-3.11.0)
PATCHED=("winit_cosmic:winit-fuchsia"
         "softbuffer_cosmic:softbuffer-cosmic-fuchsia"
         "window_clipboard_cosmic:window-clipboard-fuchsia"
         "libcosmic:libcosmic-fuchsia"
         "cosmic_files:cosmic-files-fuchsia"
         "cosmic_edit:cosmic-edit-fuchsia")

# Must match the exclusions used to generate the patches (README.md,
# "Regenerating the fork patches") and the deploy copy below.
EXCLUDES=(--exclude '.git' --exclude 'target' --exclude '.github'
          --exclude 'BUILD.bazel' --exclude 'Cargo.lock')

VERIFY_ONLY=0
FRESH_LOCK=0
for arg in "$@"; do
    case "$arg" in
        --verify-only) VERIFY_ONLY=1 ;;
        # On a Fuchsia uptake: keep the new release's Cargo.lock and let
        # Camellia's crates resolve against it, then re-bless the result.
        --fresh-lock) FRESH_LOCK=1 ;;
        *) echo "usage: $0 [--verify-only] [--fresh-lock]" >&2; exit 2 ;;
    esac
done

echo "=== 1. Updating git submodules (the pristine upstream baseline) ==="
(cd "$CAMELLIA_DIR" && git submodule update --init)
(cd "$SCRIPT_DIR/submodules/libcosmic" && git submodule update --init --recursive)

echo "=== 2. Verifying patches/ still reproduces forks/ ==="
# Round-trip each patch in a scratch copy: pristine upstream + patch must equal
# the blessed fork, byte for byte, with no prompt and no fuzz. The submodules
# themselves are never modified.
#
# -p5, not -p1: patch paths are
# `src/camellia/third_party_patches/{submodules,forks}/<name>/...`, generated
# from $FUCHSIA_DIR, so five components come off.
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
drift=0
for entry in "${PATCHED[@]}"; do
    name="${entry%%:*}"; patch_file="$SCRIPT_DIR/patches/${entry##*:}.patch"
    if [[ ! -f "$patch_file" ]]; then
        echo "ERROR: missing patch $patch_file" >&2
        exit 1
    fi
    rsync -a "${EXCLUDES[@]}" "$SCRIPT_DIR/submodules/$name/" "$WORK/$name/"
    if ! patch --batch --forward -d "$WORK/$name" -p5 < "$patch_file" > "$WORK/$name.log" 2>&1; then
        echo "ERROR: $(basename "$patch_file") does not apply cleanly:" >&2
        cat "$WORK/$name.log" >&2
        exit 1
    fi
    # The patches carry no licence files; propagate-fork-licenses.sh owns
    # those, so run it before comparing (see README.md).
    bash "$SCRIPT_DIR/propagate-fork-licenses.sh" "$WORK" "$name"
    if diff -rq "${EXCLUDES[@]}" "$WORK/$name" "$SCRIPT_DIR/forks/$name" > "$WORK/$name.diff"; then
        echo "  OK    $name"
    else
        echo "  DRIFT $name -- patch and blessed copy disagree:" >&2
        head -20 "$WORK/$name.diff" >&2
        drift=1
    fi
done
if [[ $drift -ne 0 ]]; then
    echo >&2
    echo "The blessed forks/ and the patches/ have diverged. forks/ is the" >&2
    echo "source of truth; regenerate the patches (README.md, 'Regenerating" >&2
    echo "the fork patches') rather than editing them by hand." >&2
    exit 1
fi
echo "  (raw-window-handle, softbuffer, atomicwrites_cosmic, the compio forks, cosmic-text,"
echo "   cosmic-syntax-theme, cryoglyph, recently-used-xbel and polling carry no patch --"
echo "   blessed copy only; nothing to verify)"

if [[ $VERIFY_ONLY -eq 1 ]]; then
    echo "=== --verify-only: stopping before deploy ==="
    exit 0
fi

echo "=== 3. Deploying forks/ to third_party/rust_crates/forks/ ==="
for f in "${ALL_FORKS[@]}"; do
    echo "Deploying fork: $f"
    rm -rf "$FUCHSIA_DIR/third_party/rust_crates/forks/$f"
    mkdir -p "$FUCHSIA_DIR/third_party/rust_crates/forks/$f"
    rsync -a "${EXCLUDES[@]}" \
        "$SCRIPT_DIR/forks/$f/" \
        "$FUCHSIA_DIR/third_party/rust_crates/forks/$f/"
done

echo "=== 4. Restoring build-script compat shims ==="
for shim in libcosmic/bundled_icons.rs palette/named.rs \
            cosmic-client-toolkit/Cargo.toml cosmic-client-toolkit/src/lib.rs \
            cosmic-syntax-theme/cosmic_dark.tmTheme \
            cosmic-syntax-theme/cosmic_light.tmTheme \
            cosmic-syntax-theme/README.md; do
    dst="$FUCHSIA_DIR/third_party/rust_crates/compat/$shim"
    mkdir -p "$(dirname "$dst")"
    cp "$SCRIPT_DIR/compat/$shim" "$dst"
done

echo "=== 4b. Restoring Camellia's empty crate stubs (S3.1) ==="
for stub in windows-0.62.1 windows-core-0.61.2; do
    rm -rf "$FUCHSIA_DIR/third_party/rust_crates/empty/$stub"
    mkdir -p "$FUCHSIA_DIR/third_party/rust_crates/empty/$stub"
    rsync -a --exclude 'BUILD.bazel' "$SCRIPT_DIR/empty/$stub/" \
        "$FUCHSIA_DIR/third_party/rust_crates/empty/$stub/"
done

echo "=== 4c. Installing the blessed Cargo.lock ==="
# The tested lock (the release's crates plus Camellia's, at the versions the
# suite passed with), so vendoring reproduces it instead of resolving
# Camellia's crates to whatever is newest today.
if [[ $FRESH_LOCK -eq 1 ]]; then
    echo "  --fresh-lock: keeping the tree's own Cargo.lock"
else
    cp "$SCRIPT_DIR/rust-crates-Cargo.lock" \
       "$FUCHSIA_DIR/third_party/rust_crates/Cargo.lock"
fi

echo "=== 5. Applying licence fixes and re-vendoring ==="
cd "$FUCHSIA_DIR"
# --no-min-publish-age: cargo-gnaw's 14-day bake check runs a
# `cargo update --dry-run` that fails on the release's own lock entries
# (F33: clap_lex, notify-types), whatever Camellia adds.
#
# The licence files can only be dropped into crates that are already
# vendored, and on a fresh tree Camellia's crates are vendored by this very
# command, whose licence gate then fails. So: licence what is there, vendor
# (tolerating the gate), licence again, and vendor once more for real.
bash "$SCRIPT_DIR/apply-vendor-licenses.sh"
if ! ./scripts/fx update-rustc-third-party --no-min-publish-age; then
    echo "  (first pass failed -- expected on a fresh tree; licensing the"
    echo "   newly vendored crates and running again)"
    bash "$SCRIPT_DIR/apply-vendor-licenses.sh"
    ./scripts/fx update-rustc-third-party --no-min-publish-age
fi

echo "=== Sync completed successfully ==="
