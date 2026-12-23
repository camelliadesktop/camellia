#!/usr/bin/env bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
#
# Proves that every change Camellia made outside //src/camellia is blessed
# here, so that a jiri sync (which overwrites the Fuchsia tree) loses nothing.
# Read-only. Run it before a sync and before blessing a commit:
#
#   src/camellia/third_party_patches/check-blessed.sh
#
# It checks that
#   1. every *.patch is applied to the live tree (reverses cleanly);
#   2. every tracked file modified outside //src/camellia is in a patch,
#      except what `fx update-rustc-third-party` regenerates;
#   3. every untracked file outside //src/camellia is in a patch, or in a
#      blessed directory checked below;
#   4. //local's files equal their blessed copies;
#   5. each deployed fork, compat/ and empty/ directory equals its blessed
#      copy (cosmic_files and cosmic_edit are built in place);
#   6. sync-submodules.sh --verify-only: each fork's submodule plus patch
#      equals the blessed fork;
#   7. every *.patch here is in the root README's section 4 loop, which a
#      fresh checkout applies (and the loop names no patch that is gone).
# Exits non-zero, naming each difference, if anything is not blessed.

set -uo pipefail
export LC_ALL=C

TP="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FUCHSIA_DIR="$(cd "$TP/../../.." && pwd)"
cd "$FUCHSIA_DIR"
# Paths as they are: git quotes non-ASCII ones by default.
git() { command git -c core.quotePath=false "$@"; }
failed=0
fail() {
  echo "NOT BLESSED: $*"
  failed=1
}

# What `fx update-rustc-third-party` writes (never hand-patched).
REGENERATED='^third_party/rust_crates/(vendor/|(ask2patch|forks)/.*/BUILD\.bazel$|BUILD\.gn$|Cargo\.lock$)|^build/bazel/update-rustc-third-party/crate_annotations\.bzl$'
# Blessed as whole directories (step 5), not as patches.
BLESSED_DIRS='^third_party/rust_crates/(vendor|forks|compat|empty)/'

# 1.
for patch in "$TP"/*.patch; do
  patch -p1 -R --dry-run -s -f <"$patch" >/dev/null 2>&1 ||
    fail "$(basename "$patch") is not applied to the live tree"
done

# 2. and 3.
named="$(cat "$TP"/*.patch | sed -n 's|^+++ b/\([^\t]*\).*|\1|p' | sort -u)"
while read -r file; do
  [[ -n "$file" ]] && fail "$file is modified and in no patch"
done < <(git diff HEAD --name-only -- . ':!src/camellia' | sort -u |
  grep -vE "$REGENERATED" | comm -23 - <(echo "$named"))
while read -r file; do
  [[ -n "$file" ]] && fail "$file is untracked and in no patch"
done < <(git ls-files --others --exclude-standard -- . ':!src/camellia' |
  sort -u | grep -vE "$BLESSED_DIRS" | comm -23 - <(echo "$named"))

# 4.
cmp -s local/BUILD.gn "$TP/local-BUILD.gn" ||
  fail "local/BUILD.gn differs from local-BUILD.gn"
cmp -s local/camellia_emu_large.json "$TP/local-camellia_emu_large.json" ||
  fail "local/camellia_emu_large.json differs from local-camellia_emu_large.json"

# 5. The exclusions are sync-submodules.sh's.
same_tree() {
  diff -rq -x .git -x target -x .github -x BUILD.bazel -x Cargo.lock "$1" "$2" >/dev/null 2>&1
}
for fork in "$TP"/forks/*/; do
  name="$(basename "$fork")"
  [[ "$name" == cosmic_files || "$name" == cosmic_edit ]] && continue
  same_tree "third_party/rust_crates/forks/$name" "$fork" ||
    fail "third_party/rust_crates/forks/$name differs from forks/$name"
done
for kind in compat empty; do
  for dir in "$TP/$kind"/*/; do
    name="$(basename "$dir")"
    same_tree "third_party/rust_crates/$kind/$name" "$dir" ||
      fail "third_party/rust_crates/$kind/$name differs from $kind/$name"
  done
done

# 6.
"$TP/sync-submodules.sh" --verify-only >/dev/null 2>&1 ||
  fail "sync-submodules.sh --verify-only (run it for the details)"

# 7. The loop is the `for p in ... ; do` in README.md section 4.
readme_loop="$(sed -n '/^for p in /,/; do$/p' "$TP/../README.md" |
  sed 's/^for p in //; s/; do$//; s/\\$//' | tr -s ' \n' '\n' | sed '/^$/d' | sort)"
blessed_patches="$(for p in "$TP"/*.patch; do basename "$p" .patch; done | sort)"
while read -r p; do
  [[ -n "$p" ]] && fail "$p.patch is not in README.md section 4's patch loop"
done < <(comm -23 <(echo "$blessed_patches") <(echo "$readme_loop"))
while read -r p; do
  [[ -n "$p" ]] && fail "README.md section 4's patch loop names $p, which has no patch"
done < <(comm -13 <(echo "$blessed_patches") <(echo "$readme_loop"))

if [[ $failed -eq 0 ]]; then
  echo "check-blessed: every change outside //src/camellia is blessed"
fi
exit $failed
