#!/usr/bin/env bash
# Drop a LICENSE file into every vendored Rust crate dir that the upstream
# tarball ships without one. Run from $FUCHSIA_DIR after each
# `fx update-rustc-third-party` so the next pass clears the license gate.
#
# The license check (scripts/rust/check_rust_licenses.py) accepts any file
# whose name starts with `LICENSE`, `LICENCE`, or `license`. Each entry below
# copies the canonical text for one of the disjuncts in the crate's declared
# license string (Cargo.toml `license = ...`). For dual-licensed crates we
# pick the more permissive one (MIT > Apache-2.0).
#
# NEVER overwrite a licence a crate already ships. This script only ever
# *adds* a missing file. Replacing an upstream LICENSE restates a third
# party's terms in our words -- and it has happened: before 2026-09-20 the
# `siphasher-*` / `term_grid-*` / `unic-*` / `valuable-*` entries below were
# clobbering real upstream texts, in the `unic-*` case replacing an
# Apache-2.0 licence with MIT. Every copy here is guarded by has_license().

set -euo pipefail

VENDOR_DIR="${FUCHSIA_DIR:-$PWD}/third_party/rust_crates/vendor"
LIC_DIR="${FUCHSIA_DIR:-$PWD}/src/camellia/third_party_patches/vendor-licenses"

if [[ ! -d "$VENDOR_DIR" ]]; then
  echo "vendor dir not found: $VENDOR_DIR" >&2
  exit 1
fi

# True when the directory already carries a licence of its own, under any of
# the spellings upstream crates use. Such a directory is never written to.
has_license() {
  local d="$1"
  compgen -G "$d/LICENSE*" > /dev/null && return 0
  compgen -G "$d/LICENCE*" > /dev/null && return 0
  compgen -G "$d/license*" > /dev/null && return 0
  compgen -G "$d/COPYING*" > /dev/null && return 0
  compgen -G "$d/COPYRIGHT*" > /dev/null && return 0
  return 1
}

drop() {
  local pattern="$1"
  local license="$2"
  local src="$LIC_DIR/$license.LICENSE"
  if [[ ! -f "$src" ]]; then
    echo "missing canonical license $src" >&2
    exit 1
  fi
  for d in "$VENDOR_DIR"/$pattern; do
    if [[ -d "$d" ]] && ! has_license "$d"; then
      cp "$src" "$d/LICENSE"
    fi
  done
}

# iced family (existing).
for d in "$VENDOR_DIR"/iced_*-*/; do
  if [[ -d "$d" ]] && ! has_license "$d"; then
    cp "$LIC_DIR/iced.LICENSE" "$d/LICENSE"
  fi
done

# accesskit family — MIT OR Apache-2.0 (winit subcrate is Apache-only).
drop accesskit-0.22.0                  MIT
drop accesskit_atspi_common-0.15.0     MIT
drop accesskit_consumer-0.32.0         MIT
drop accesskit_macos-0.23.0            MIT
drop accesskit_unix-0.18.0             MIT
drop accesskit_windows-0.30.0          MIT
drop accesskit_winit-0.30.0            Apache-2.0

# apply — license file is `License.md` (capital L misses the checker prefix).
drop apply-0.3.0                       MIT

# objc family — MIT.
drop block-0.1.6                       MIT
drop block2-0.5.1                      MIT
drop malloc_buf-0.0.6                  MIT
drop objc-foundation-0.1.1             MIT
drop objc-sys-0.3.5                    MIT
drop objc_id-0.1.1                     MIT

# objc2 family — MIT.
drop objc2-0.5.2                       MIT
drop objc2-0.5.3                       MIT
drop objc2-0.6.5                       MIT
drop objc2-foundation-0.3.2            MIT
drop objc2-app-kit-0.2.2               MIT
drop objc2-core-data-0.2.2             MIT
drop objc2-core-image-0.2.2            MIT
drop objc2-encode-4.1.0                MIT
drop objc2-foundation-0.2.2            MIT
drop objc2-metal-0.2.2                 MIT
drop objc2-quartz-core-0.2.2           MIT

# clipboard-win — BSL-1.0.
drop clipboard-win-5.4.0               BSL-1.0
drop clipboard-win-5.4.1               BSL-1.0

# i18n — Apache-2.0 OR MIT.
drop fluent-langneg-0.13.1             MIT
drop intl_pluralrules-7.0.2            MIT

drop "hexf-parse-*"                  CC0-1.0
drop "lyon-*"                        MIT
drop "lyon_algorithms-*"             MIT
drop "lyon_geom-*"                   MIT
drop "lyon_path-*"                   MIT
drop "lyon_tessellation-*"           MIT
drop "profiling-*"                   MIT
# W0b (Epic W, wgpu 28): MIT OR Apache-2.0, except spirv (Apache-2.0 only).
drop "gpu-descriptor-*"              MIT
drop "gpu-descriptor-types-*"        MIT
drop "spirv-*"                       Apache-2.0
drop "svg_fmt-*"                     MIT
drop "r-efi-*"                       MIT
drop "svg_fmt-*"                     MIT
drop "taffy-*"                       MIT
drop "blake2b_simd-*"                MIT
drop "defmt-parser-*"                MIT
drop "harfrust-*"                    MIT
drop "security-framework-sys-*"        MIT

# bytecode-alliance wasm/wit family — Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT.
drop wasip3-0.4.0-wasi-0.3.0-rc-2026-01-06   MIT
drop wasm-encoder-0.244.0              MIT
drop wasm-metadata-0.244.0             MIT
drop wasmparser-0.244.0                MIT
drop wit-component-0.244.0             MIT
drop wit-parser-0.244.0                MIT

# zune image codecs — MIT OR Apache-2.0 OR Zlib.
drop zune-core-0.4.12                  MIT
drop zune-jpeg-0.4.21                  MIT

# compio family (S3.1, cosmic-files' file operations) — MIT; the crates.io
# tarballs ship no licence file, the repo's is MIT.
drop "compio-*"                        MIT
drop "synchrony-*"                     MIT

# cosmic-text's `vi` (S3.6, cosmic-edit) — MIT OR Apache-2.0; the tarball
# ships no licence file.
drop "cosmic_undo_2-*"                 MIT

drop "siphasher-*"                     MIT
drop "term_grid-*"                     MIT
drop "unic-*"                          MIT
drop "valuable-*"                      MIT

# Fork subcrates that ship no licence get their own project's, never ours.
# propagate-fork-licenses.sh is the single authority; see its header.
bash "$(dirname "${BASH_SOURCE[0]}")/propagate-fork-licenses.sh" \
  "${FUCHSIA_DIR:-$PWD}/third_party/rust_crates/forks" \
  raw-window-handle softbuffer softbuffer_cosmic winit_cosmic \
  libcosmic window_clipboard_cosmic atomicwrites_cosmic

echo "vendor licenses applied"
