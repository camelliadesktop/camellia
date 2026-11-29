// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_DEMUX_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_DEMUX_H_

#include <memory>

#include "src/camellia/camellia-media-player/demux/demux.h"
#include "src/camellia/camellia-media-player/demux/reader_cache.h"

namespace media_player {

class FfmpegDemux : public Demux {
 public:
  static std::shared_ptr<Demux> Create(std::shared_ptr<ReaderCache> reader_cache);

  ~FfmpegDemux() override {}
};

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_DEMUX_H_
