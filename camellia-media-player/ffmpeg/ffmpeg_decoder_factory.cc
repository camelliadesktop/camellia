// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/ffmpeg/ffmpeg_decoder_factory.h"

#include <lib/syslog/cpp/macros.h>

#include "src/camellia/camellia-media-player/ffmpeg/av_codec_context.h"
#include "src/camellia/camellia-media-player/ffmpeg/ffmpeg_audio_decoder.h"
#include "src/camellia/camellia-media-player/ffmpeg/ffmpeg_video_decoder.h"
#include "src/camellia/camellia-media-player/ffmpeg/frame_converter.h"
#include "src/camellia/camellia-media-player/graph/types/video_stream_type.h"

extern "C" {
#include "libavutil/pixdesc.h"
}

namespace media_player {

// static
std::unique_ptr<DecoderFactory> FfmpegDecoderFactory::Create(ServiceProvider* service_provider) {
  return std::make_unique<FfmpegDecoderFactory>();
}

FfmpegDecoderFactory::FfmpegDecoderFactory() {}

FfmpegDecoderFactory::~FfmpegDecoderFactory() {}

void FfmpegDecoderFactory::CreateDecoder(const StreamType& stream_type,
                                         fit::function<void(std::shared_ptr<Processor>)> callback) {
  FX_DCHECK(callback);

  // Refuse a video stream whose decoded frames could not be converted for display. Failing here,
  // rather than on the first frame, makes the player report
  // PROBLEM_VIDEO_ENCODING_NOT_SUPPORTED and carry on with the audio.
  if (stream_type.medium() == StreamType::Medium::kVideo &&
      stream_type.video()->pixel_format() == VideoStreamType::PixelFormat::kOther) {
    FX_LOGS(WARNING) << "Video stream decodes to a pixel format this player cannot display";
    callback(nullptr);
    return;
  }

  AvCodecContextPtr av_codec_context(AvCodecContext::Create(stream_type));
  if (!av_codec_context) {
    FX_LOGS(ERROR) << "couldn't create codec context";
    callback(nullptr);
    return;
  }

  const AVCodec* ffmpeg_decoder = avcodec_find_decoder(av_codec_context->codec_id);
  if (ffmpeg_decoder == nullptr) {
    // Couldn't find a decoder.
    callback(nullptr);
    return;
  }

  int r = avcodec_open2(av_codec_context.get(), ffmpeg_decoder, nullptr);
  if (r < 0) {
    FX_LOGS(ERROR) << "couldn't open the decoder " << r;
    callback(nullptr);
    return;
  }

  if (av_codec_context->codec_type == AVMEDIA_TYPE_VIDEO &&
      av_codec_context->pix_fmt != AV_PIX_FMT_NONE && !CanConvert(av_codec_context->pix_fmt)) {
    FX_LOGS(WARNING) << "Video decoder output format "
                     << av_get_pix_fmt_name(av_codec_context->pix_fmt) << " cannot be displayed";
    callback(nullptr);
    return;
  }

  switch (av_codec_context->codec_type) {
    case AVMEDIA_TYPE_AUDIO:
      callback(FfmpegAudioDecoder::Create(std::move(av_codec_context)));
      break;
    case AVMEDIA_TYPE_VIDEO:
      callback(FfmpegVideoDecoder::Create(std::move(av_codec_context)));
      break;
    default:
      FX_LOGS(ERROR) << "unsupported codec type " << av_codec_context->codec_type;
      callback(nullptr);
      break;
  }
}

}  // namespace media_player
