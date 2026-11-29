// Copyright 2018 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_FIDL_DECODER_FACTORY_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_FIDL_DECODER_FACTORY_H_

#include <fuchsia/media/cpp/fidl.h>
#include <fuchsia/mediacodec/cpp/fidl.h>

#include <memory>

#include "src/camellia/camellia-media-player/process/processor.h"

namespace media_player {

// Factory for fidl decoders.
class FidlDecoderFactory : public DecoderFactory {
 public:
  // Creates a fidl decoder factory.
  static std::unique_ptr<DecoderFactory> Create(ServiceProvider* service_provider);

  FidlDecoderFactory(ServiceProvider* service_provider);

  ~FidlDecoderFactory() override;

  void CreateDecoder(const StreamType& stream_type,
                     fit::function<void(std::shared_ptr<Processor>)> callback) override;

 private:
  ServiceProvider* service_provider_;
  fuchsia::mediacodec::CodecFactoryPtr codec_factory_;
};

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_FIDL_DECODER_FACTORY_H_
