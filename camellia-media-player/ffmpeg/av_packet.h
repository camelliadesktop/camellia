// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_AV_PACKET_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_AV_PACKET_H_

#include <memory>

extern "C" {
#include "libavcodec/avcodec.h"
#include "libavformat/avformat.h"
}

namespace media_player {
namespace ffmpeg {

struct AVPacketDeleter {
  inline void operator()(AVPacket* ptr) const { av_packet_free(&ptr); }
};

using AvPacketPtr = ::std::unique_ptr<AVPacket, AVPacketDeleter>;

struct AvPacket {
  static AvPacketPtr Create() { return AvPacketPtr(av_packet_alloc()); }
};

}  // namespace ffmpeg
}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_AV_PACKET_H_
