// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_VIDEO_DECODER_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_VIDEO_DECODER_H_

#include <lib/sync/completion.h>

#include <atomic>

#include "lib/media/cpp/timeline_rate.h"
#include "src/camellia/camellia-media-player/ffmpeg/decode_buffer_pool.h"
#include "src/camellia/camellia-media-player/ffmpeg/ffmpeg_decoder_base.h"
#include "src/camellia/camellia-media-player/graph/types/video_stream_type.h"

namespace media_player {

// Processor implementation employing and ffmpeg video decoder.
//
// ffmpeg decodes into private buffers (|DecodeBufferPool|) in the stream's own planar YUV layout
// (see |CanConvert|) and keeps them as references for later frames; each output frame is converted
// out of place into a sysmem buffer shared with the renderer. The output format is NV12 if the
// consumer can use it, which needs no RGB conversion, and B8G8R8A8 otherwise: the decoder asks
// sysmem for NV12 alone, and if that allocation fails (e.g. goldfish Vulkan on FEMU cannot sample
// NV12) it reconfigures once with B8G8R8A8. Sysmem cannot express the preference itself: with
// LINEAR images there is no format cost for either on x64, and its tie-breaker picks the lower
// enum, B8G8R8A8.
class FfmpegVideoDecoder : public FfmpegDecoderBase {
 public:
  static std::shared_ptr<Processor> Create(AvCodecContextPtr av_codec_context);

  FfmpegVideoDecoder(AvCodecContextPtr av_codec_context);

  ~FfmpegVideoDecoder() override;

  // Node implementation.
  void ConfigureConnectors() override;

  void OnOutputConnectionReady(size_t output_index) override;

  void OnOutputSysmemAllocationFailed(size_t output_index) override;

  std::unique_ptr<StreamType> output_stream_type() const override;

 protected:
  // FfmpegDecoderBase overrides.
  void OnNewInputPacket(const PacketPtr& packet) override;

  int BuildAVFrame(const AVCodecContext& av_codec_context, AVFrame* av_frame) override;

  PacketPtr CreateOutputPacket(const AVFrame& av_frame,
                               fbl::RefPtr<PayloadBuffer> payload_buffer) override;

  const char* label() const override;

 private:
  using PixelFormat = VideoStreamType::PixelFormat;

  // Frame buffers must be aligned on 32-byte boundaries to enable SIMD
  // operations.
  static const int kFrameBufferAlign = 32;

  // Output buffers: enough for the renderer's three plus one being filled, with slack.
  static constexpr uint32_t kOutputMaxPayloadCount = 6;

  // Row stride of an output image of |width| pixels before sysmem has had its say.
  static uint32_t DefaultBytesPerRow(PixelFormat format, uint32_t width);

  // Size of an output image of |height| rows at |bytes_per_row|.
  static size_t OutputBufferSize(PixelFormat format, uint32_t bytes_per_row, uint32_t height);

  // Indicates whether the decoder has a non-zero coded size.
  bool has_size() const { return aligned_width_ != 0 && aligned_height_ != 0; }

  // Updates |aligned_width_| and |aligned_height_| based on |av_codec_context|. Returns true if
  // those values change, false if not.
  bool UpdateSize(const AVCodecContext& av_codec_context);

  // Calls |ConfigureOutputToUseLocalMemory| for |output_pixel_format_| at the current size.
  void ConfigureOutput();

  // The row stride of output images: sysmem's, once the output is ready.
  uint32_t output_bytes_per_row() const;

  std::shared_ptr<DecodeBufferPool> decode_buffers_ = DecodeBufferPool::Create();

  // Intermediate planes for two-pass conversions (|ConvertFrame|). Worker thread only.
  std::vector<uint8_t> conversion_scratch_;

  // Changed on the graph thread, only while the worker waits for the output to become ready.
  std::atomic<PixelFormat> output_pixel_format_{PixelFormat::kNv12};
  // Stride of the allocated output images, or 0 before the output is first ready.
  std::atomic<uint32_t> output_bytes_per_row_{0};
  std::atomic<size_t> configured_output_buffer_size_{0};

  uint32_t aligned_width_ = 0;
  uint32_t aligned_height_ = 0;

  // What the last revised stream type said, so a change of format, stride or size is announced
  // on the next packet. Worker thread only.
  PixelFormat announced_format_ = PixelFormat::kUnknown;
  uint32_t announced_bytes_per_row_ = 0;
  uint32_t announced_width_ = 0;
  uint32_t announced_height_ = 0;

  sync_completion completion_;
  std::atomic<bool> output_connection_ready_{false};
};

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_FFMPEG_VIDEO_DECODER_H_
