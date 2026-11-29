// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FRAME_CONVERTER_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FRAME_CONVERTER_H_

#include <cstdint>
#include <vector>

extern "C" {
#include "libavutil/frame.h"
#include "libavutil/pixfmt.h"
}

namespace media_player {

// The image formats the video decoder hands downstream.
enum class ConvertedFormat {
  kNv12,      // 8-bit 4:2:0, Y plane then interleaved UV plane at the same stride.
  kB8G8R8A8,  // 8-bit RGB, B, G, R, A in memory.
};

// Whether |ConvertFrame| accepts frames in |format|: planar YUV at 8, 10 or 12 bits per sample
// (little-endian), with 4:2:0, 4:2:2 or 4:4:4 chroma. This covers what the decoders in the
// player's ffmpeg build produce for 8-bit, High 10 / High 4:2:2 H.264 and VP9 profiles 0-3.
bool CanConvert(AVPixelFormat format);

// Converts |frame| into |out|, an image of |width| x |height| at |bytes_per_row|.
//
// Everything becomes 8-bit: 10- and 12-bit samples are scaled down, so a high-bit-depth stream
// plays with 8-bit precision. For NV12, 4:2:2 and 4:4:4 chroma is filtered down to 4:2:0. For
// B8G8R8A8, the YUV->RGB matrix follows the frame's color space and range (BT.601, BT.709 or
// BT.2020). No tone mapping is done, so HDR (PQ/HLG) content looks flat.
//
// |scratch| holds intermediate planes for conversions that need two passes; it is reused across
// calls. Returns false if |CanConvert(frame.format)| is false or a conversion fails.
bool ConvertFrame(const AVFrame& frame, ConvertedFormat format, uint32_t bytes_per_row,
                  uint32_t width, uint32_t height, uint8_t* out, std::vector<uint8_t>* scratch);

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FRAME_CONVERTER_H_
