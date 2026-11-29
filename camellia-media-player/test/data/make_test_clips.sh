#!/bin/bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
#
# Regenerates the pixel-format test clips used by mediaplayer_tests.cc. Each is ten frames of
# ffmpeg's synthetic testsrc2 pattern at 128x72, with no audio, so they carry no third-party
# content. Needs a host ffmpeg with libx264, libx265 and libvpx. Regenerating changes the frame
# hashes, so the goldens in mediaplayer_tests.cc must be refreshed with
# FakeFlatland::DumpExpectations().
set -euo pipefail
cd "$(dirname "$0")"

src=(-f lavfi -i "testsrc2=size=128x72:rate=30" -frames:v 10 -an -fflags +bitexact -y)

# Supported: each exercises one planar YUV layout the player converts.
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libx264 -profile:v high10 \
  -pix_fmt yuv420p10le -flags +bitexact h264_high10_yuv420p10.mp4
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libx264 -profile:v high422 \
  -pix_fmt yuv422p -flags +bitexact h264_high422_yuv422p.mp4
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libvpx-vp9 -profile:v 1 \
  -pix_fmt yuv444p vp9_profile1_yuv444p.webm
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libvpx-vp9 -profile:v 2 \
  -pix_fmt yuv420p10le vp9_profile2_yuv420p10.webm
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libvpx-vp9 -profile:v 3 \
  -pix_fmt yuv444p12le vp9_profile3_yuv444p12.webm

# Unsupported: the player must report a problem rather than crash.
# RGB H.264 (High 4:4:4 Predictive) decodes to planar RGB (GBRP), which the player does not
# convert. (x264 quietly encodes a "gray" request as yuvj420p, so greyscale is no use here.)
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libx264rgb -pix_fmt bgr24 \
  -flags +bitexact h264_rgb.mp4
# HEVC has no decoder in the player's ffmpeg build.
ffmpeg -hide_banner -loglevel error "${src[@]}" -c:v libx265 -pix_fmt yuv420p \
  -x265-params log-level=error hevc_yuv420p.mp4
