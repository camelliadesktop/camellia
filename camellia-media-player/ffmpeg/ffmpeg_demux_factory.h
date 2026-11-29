// Copyright 2018 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_DEMUX_FACTORY_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_DEMUX_FACTORY_H_

#include "src/camellia/camellia-media-player/demux/demux.h"
#include "src/camellia/camellia-media-player/demux/reader_cache.h"
#include "src/camellia/camellia-media-player/graph/service_provider.h"

namespace media_player {

class FfmpegDemuxFactory : public DemuxFactory {
 public:
  // Creates an ffmpeg demux factory.
  static std::unique_ptr<DemuxFactory> Create(ServiceProvider* service_provider);

  FfmpegDemuxFactory();

  ~FfmpegDemuxFactory() override;

  // Creates a |Demux| object for a given reader.
  Result CreateDemux(std::shared_ptr<ReaderCache> reader_cache,
                     std::shared_ptr<Demux>* demux_out) override;
};

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_DEMUX_FACTORY_H_
