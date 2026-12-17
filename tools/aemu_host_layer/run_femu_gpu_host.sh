#!/usr/bin/env bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

# Starts FEMU on the host GPU (`--gpu host`) with VK_LAYER_CAMELLIA_aemu_host
# loaded into AEMU: H0d experiment E1
# (documentation/h0d_appliance_live_image.md §4.4).
#
# Builds the layer into $FUCHSIA_DIR/out/camellia_aemu_host_layer/ (outside
# the Fuchsia build; host gcc and the tree's Vulkan-Headers), then runs
# `ffx emu start`, which passes this environment through to AEMU.
#
# Usage: run_femu_gpu_host.sh [options] [-- extra ffx emu start args]
#   --keep-wc          leave write-combined memory types alone (A/B control)
#   --keep-protected   leave protectedMemory alone (Scenic crash-loops on Mesa >= 26)
#   --log-formats      log each distinct format query AEMU makes, with the host's
#                      answer, to AEMU's log (diagnostic; H0d §9.3)
#   --no-layer         do not load the layer at all
#   --no-kvm           run without KVM (--accel none): experiment E2, very slow
#   --headless         no emulator window
#   --no-audio         keep ffx's QEMU_AUDIO_DRV=none (default here: pa, the host's
#                      PulseAudio or PipeWire server, with a 1024-sample buffer;
#                      H0d §6; set QEMU_PA_SAMPLES to override)
#   --no-hidpi         do not pass --hidpi-scaling true (the default here: without
#                      it the window on a HiDPI host is larger than the screen)
#   --icd <json>       Vulkan driver manifest (default: the host's Intel ANV)
#   --device <json>    virtual device spec (default: //local/camellia_emu_large.json)
#   --build-only       build the layer and stop

set -euo pipefail

: "${FUCHSIA_DIR:?set FUCHSIA_DIR to the Fuchsia checkout}"

SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT_DIR="$FUCHSIA_DIR/out/camellia_aemu_host_layer"
LIB="$OUT_DIR/libVkLayer_camellia_aemu_host.so"
MANIFEST="$OUT_DIR/VkLayer_camellia_aemu_host.json"
DEVICE_SPEC="$FUCHSIA_DIR/local/camellia_emu_large.json"
ICD="/usr/share/vulkan/icd.d/intel_icd.json"

use_layer=1
hidpi=1
audio=1
build_only=0
ffx_args=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --keep-wc) export CAMELLIA_LAYER_KEEP_WC=1 ;;
    --keep-protected) export CAMELLIA_LAYER_KEEP_PROTECTED=1 ;;
    --log-formats) export CAMELLIA_LAYER_LOG_FORMATS=1 ;;
    --no-layer) use_layer=0 ;;
    --no-kvm) ffx_args+=(--accel none) ;;
    --headless) ffx_args+=(--headless) ;;
    --no-hidpi) hidpi=0 ;;
    --no-audio) audio=0 ;;
    --icd) ICD="$2"; shift ;;
    --device) DEVICE_SPEC="$2"; shift ;;
    --build-only) build_only=1 ;;
    --) shift; ffx_args+=("$@"); break ;;
    -h|--help) sed -n '/^# Usage/,/^$/p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done

# --- Build the layer ----------------------------------------------------------

mkdir -p "$OUT_DIR"
if [[ ! -f "$LIB" || "$SRC_DIR/aemu_host_layer.c" -nt "$LIB" ]]; then
  echo "building $LIB"
  gcc -shared -fPIC -O2 -g -std=c11 -D_GNU_SOURCE \
    -Wall -Wextra -Werror -fvisibility=hidden \
    -I "$FUCHSIA_DIR/third_party/Vulkan-Headers/src/include" \
    -o "$LIB" "$SRC_DIR/aemu_host_layer.c" -lpthread
fi
cat > "$MANIFEST" <<EOF
{
  "file_format_version": "1.0.0",
  "layer": {
    "name": "VK_LAYER_CAMELLIA_aemu_host",
    "type": "INSTANCE",
    "library_path": "$LIB",
    "api_version": "1.3.0",
    "implementation_version": "1",
    "description": "Camellia H0d: hide write-combined memory and protectedMemory from AEMU"
  }
}
EOF
[[ $build_only -eq 1 ]] && { echo "built $LIB"; exit 0; }

# --- Launch -------------------------------------------------------------------

[[ -f "$ICD" ]] || { echo "no Vulkan driver manifest at $ICD (use --icd)" >&2; exit 1; }
if [[ -n "$(ffx emu list 2>/dev/null)" ]]; then
  echo "an emulator is already running (ffx emu list); stop it first: ffx emu stop" >&2
  exit 1
fi

export QT_QPA_PLATFORM=xcb
# ffx sets QEMU_AUDIO_DRV=none only when it is unset; pa reaches PipeWire too.
if [[ $audio -eq 1 ]]; then
  export QEMU_AUDIO_DRV=pa
  # QEMU's default (4096 samples, 93 ms) puts audio about 100 ms behind the
  # picture and drops out under load; 1024 halves the lag with no dropouts,
  # and 512 drops more than half the sound (H0d §6, step 3).
  export QEMU_PA_SAMPLES="${QEMU_PA_SAMPLES:-1024}"
fi
export VK_ICD_FILENAMES="$ICD"   # AEMU's bundled loader ignores VK_LOADER_DRIVERS_SELECT
if [[ $use_layer -eq 1 ]]; then
  export VK_LAYER_PATH="$OUT_DIR"
  export VK_INSTANCE_LAYERS=VK_LAYER_CAMELLIA_aemu_host
fi

echo "env: VK_ICD_FILENAMES=$VK_ICD_FILENAMES VK_INSTANCE_LAYERS=${VK_INSTANCE_LAYERS:-} \
CAMELLIA_LAYER_KEEP_WC=${CAMELLIA_LAYER_KEEP_WC:-0} \
CAMELLIA_LAYER_KEEP_PROTECTED=${CAMELLIA_LAYER_KEEP_PROTECTED:-0} \
CAMELLIA_LAYER_LOG_FORMATS=${CAMELLIA_LAYER_LOG_FORMATS:-0} \
QEMU_AUDIO_DRV=${QEMU_AUDIO_DRV:-none} QEMU_PA_SAMPLES=${QEMU_PA_SAMPLES:-}"
# AEMU holds a file per GPU buffer and sync object, and a desktop terminal's
# soft limit (1024) runs out under the GPU browser: gfxstream then fails
# DMA_BUF_IOCTL_EXPORT_SYNC_FILE with EMFILE and the window dies while the
# guest runs on. AEMU inherits this shell's limit.
ulimit -n "$(ulimit -Hn)"
echo "open files: $(ulimit -n)"
[[ $hidpi -eq 1 ]] && ffx_args=(--hidpi-scaling true "${ffx_args[@]}")
ffx emu start --device "$DEVICE_SPEC" --gpu host "${ffx_args[@]}"

# --- Report what AEMU did -------------------------------------------------------

LOG="$(ffx config get log.dir | tr -d '"')/emulator-fuchsia-emulator.log"
echo
echo "=== $LOG"
grep -aiE "camellia-aemu-layer|Found physical GPU|VulkanAllocateHostMemory|SwiftShader|audio driver|pulse" "$LOG" \
  | head -40 || true
if [[ $use_layer -eq 1 ]] && ! grep -aq "camellia-aemu-layer\] loaded" "$LOG"; then
  echo "WARNING: the layer did not report loading; AEMU may not have seen the environment." >&2
fi
