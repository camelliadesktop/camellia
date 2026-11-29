// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/ffmpeg/ffmpeg_video_decoder.h"

#include <fidl/fuchsia.sysmem2/cpp/fidl.h>
#include <fidl/fuchsia.sysmem2/cpp/hlcpp_conversion.h>
#include <lib/fidl/cpp/hlcpp_conversion.h>
#include <lib/image-format/image_format.h>
#include <lib/sync/completion.h>
#include <lib/syslog/cpp/macros.h>

#include <algorithm>

#include "lib/media/cpp/timeline_rate.h"
#include "src/camellia/camellia-media-player/ffmpeg/ffmpeg_formatting.h"
#include "src/camellia/camellia-media-player/ffmpeg/frame_converter.h"
#include "src/camellia/camellia-media-player/fidl/fidl_type_conversions.h"
extern "C" {
#include "libavutil/imgutils.h"
}

namespace media_player {

// static
std::shared_ptr<Processor> FfmpegVideoDecoder::Create(AvCodecContextPtr av_codec_context) {
  return std::make_shared<FfmpegVideoDecoder>(std::move(av_codec_context));
}

FfmpegVideoDecoder::FfmpegVideoDecoder(AvCodecContextPtr av_codec_context)
    : FfmpegDecoderBase(std::move(av_codec_context)) {
  FX_DCHECK(context());

  // Turn on multi-proc decoding by allowing the decoder to use three threads
  // (the calling thread and the two specified here). FF_THREAD_FRAME means
  // that threads are assigned an entire frame.
  // TODO(dalesat): Consider using FF_THREAD_SLICE.
  context()->thread_count = 2;
  context()->thread_type = FF_THREAD_FRAME;

  UpdateSize(*context());
}

FfmpegVideoDecoder::~FfmpegVideoDecoder() {}

void FfmpegVideoDecoder::ConfigureConnectors() {
  // TODO(dalesat): Make sure these numbers are adequate.
  // The demux allocates local memory itself, so we don't have to say much
  // here.
  ConfigureInputToUseLocalMemory(0,   // max_aggregate_payload_size
                                 2);  // max_payload_count

  if (has_size()) {
    ConfigureOutput();
  } else {
    ConfigureOutputDeferred();
  }
}

// static
uint32_t FfmpegVideoDecoder::DefaultBytesPerRow(PixelFormat format, uint32_t width) {
  return format == PixelFormat::kArgb ? width * 4 : width;
}

// static
size_t FfmpegVideoDecoder::OutputBufferSize(PixelFormat format, uint32_t bytes_per_row,
                                            uint32_t height) {
  size_t luma = static_cast<size_t>(bytes_per_row) * height;
  // NV12's interleaved UV plane follows the Y plane at the same stride, half as tall.
  return format == PixelFormat::kArgb ? luma : luma + luma / 2;
}

uint32_t FfmpegVideoDecoder::output_bytes_per_row() const {
  uint32_t bytes_per_row = output_bytes_per_row_;
  return bytes_per_row != 0 ? bytes_per_row
                            : DefaultBytesPerRow(output_pixel_format_, aligned_width_);
}

void FfmpegVideoDecoder::ConfigureOutput() {
  // A new allocation has a stride of its own; until it is ready, ask for the default.
  output_bytes_per_row_ = 0;
  auto type = output_stream_type();
  const VideoStreamType& video = *type->video();

  auto constraints = std::make_shared<fuchsia::sysmem2::ImageFormatConstraints>(
      fidl::To<fuchsia::sysmem2::ImageFormatConstraints>(video));

  size_t buffer_size = OutputBufferSize(
      video.pixel_format(), DefaultBytesPerRow(video.pixel_format(), video.coded_width()),
      video.coded_height());
  configured_output_buffer_size_ = buffer_size;

  // Sysmem sizes the buffers for the stride it picks, which may exceed |buffer_size|.
  ConfigureOutputToUseLocalMemory(0,  // max_aggregate_payload_size
                                  kOutputMaxPayloadCount, buffer_size, ZX_VM_PERM_WRITE,
                                  std::move(constraints));
}

std::unique_ptr<StreamType> FfmpegVideoDecoder::output_stream_type() const {
  const PixelFormat format = output_pixel_format_;

  uint32_t visible_width = 0;
  uint32_t visible_height = 0;
  uint32_t coded_width = aligned_width_;
  uint32_t coded_height = aligned_height_;
  uint32_t aspect_width = 1;
  uint32_t aspect_height = 1;
  VideoStreamType::ColorSpace color_space = VideoStreamType::ColorSpace::kUnknown;

  auto base_type = FfmpegDecoderBase::output_stream_type();
  if (base_type && base_type->video()) {
    visible_width = base_type->video()->width();
    visible_height = base_type->video()->height();
    aspect_width = base_type->video()->pixel_aspect_ratio_width();
    aspect_height = base_type->video()->pixel_aspect_ratio_height();
    color_space = base_type->video()->color_space();
    if (coded_width == 0) {
      coded_width = base_type->video()->coded_width();
    }
    if (coded_height == 0) {
      coded_height = base_type->video()->coded_height();
    }
  }

  if (coded_width == 0)
    coded_width = visible_width;
  if (coded_height == 0)
    coded_height = visible_height;

  return VideoStreamType::Create(
      nullptr, StreamType::kVideoEncodingUncompressed, nullptr, format,
      format == PixelFormat::kArgb ? VideoStreamType::ColorSpace::kUnknown : color_space,
      visible_width, visible_height, coded_width, coded_height, aspect_width, aspect_height,
      output_bytes_per_row());
}

void FfmpegVideoDecoder::OnOutputConnectionReady(size_t output_index) {
  FX_DCHECK(output_index == 0);

  // Every consumer of the buffers derives the stride from the allocated constraints this way,
  // so the producer must too. It exceeds the default when the consumer needs aligned rows.
  uint32_t bytes_per_row = DefaultBytesPerRow(output_pixel_format_, aligned_width_);
  if (auto constraints = OutputSysmemImageFormatConstraints(output_index)) {
    auto natural = fidl::HLCPPToNatural(std::move(*constraints));
    auto minimum = ImageFormatMinimumRowBytesChecked(natural, aligned_width_);
    if (minimum.IsValid()) {
      bytes_per_row = std::max<uint32_t>(bytes_per_row, minimum.ValueOrDie());
    } else {
      FX_LOGS(ERROR) << "Allocated image constraints do not admit width " << aligned_width_;
    }
  }
  output_bytes_per_row_ = bytes_per_row;

  output_connection_ready_ = true;
  sync_completion_signal(&completion_);
}

void FfmpegVideoDecoder::OnOutputSysmemAllocationFailed(size_t output_index) {
  FX_DCHECK(output_index == 0);

  if (output_pixel_format_ == PixelFormat::kArgb) {
    Node::OnOutputSysmemAllocationFailed(output_index);
    return;
  }

  // The worker is blocked waiting for the output, so it sees the new format when it wakes.
  FX_LOGS(INFO) << "Consumer cannot use NV12 video buffers; falling back to B8G8R8A8 with "
                   "software color conversion";
  output_pixel_format_ = PixelFormat::kArgb;
  ConfigureOutput();
}

void FfmpegVideoDecoder::OnNewInputPacket(const PacketPtr& packet) {
  FX_DCHECK(context());
  FX_DCHECK(packet->pts() != Packet::kNoPts);

  if (pts_rate() == media::TimelineRate::Zero) {
    set_pts_rate(packet->pts_rate());
  } else {
    packet->SetPtsRate(pts_rate());
  }

  // We put the pts here so it can be recovered later in CreateOutputPacket.
  // Ffmpeg deals with the frame ordering issues.
  context()->reordered_opaque = packet->pts();
}

int FfmpegVideoDecoder::BuildAVFrame(const AVCodecContext& av_codec_context, AVFrame* av_frame) {
  FX_DCHECK(av_frame);

  UpdateSize(av_codec_context);

  VideoStreamType::Extent visible_size(av_codec_context.width, av_codec_context.height);
  const int result = av_image_check_size(visible_size.width(), visible_size.height(), 0, NULL);
  if (result < 0) {
    return result;
  }

  // FFmpeg has specific requirements on the allocation size of the frame.  The
  // following logic replicates FFmpeg's allocation strategy to ensure buffers
  // are not overread / overwritten.  See ff_init_buffer_info() for details.

  // When lowres is non-zero, dimensions should be divided by 2^(lowres), but
  // since we don't use this, just FX_DCHECK that it's zero.
  FX_DCHECK(av_codec_context.lowres == 0);
  VideoStreamType::Extent coded_size(
      std::max(visible_size.width(), static_cast<uint32_t>(av_codec_context.coded_width)),
      std::max(visible_size.height(), static_cast<uint32_t>(av_codec_context.coded_height)));

  const PixelFormat format = output_pixel_format_;
  size_t output_size =
      OutputBufferSize(format, DefaultBytesPerRow(format, aligned_width_), aligned_height_);
  if (has_size() && configured_output_buffer_size_ < output_size) {
    configured_output_buffer_size_ = output_size;

    // We need to configure the output, but that has to happen on the graph
    // thread. Do that and block until the output connection is ready.
    output_connection_ready_ = false;
    PostTask([this]() { ConfigureOutput(); });

    sync_completion_wait(&completion_, ZX_TIME_INFINITE);
    sync_completion_reset(&completion_);
  } else if (!output_connection_ready_) {
    sync_completion_wait(&completion_, ZX_TIME_INFINITE);
    sync_completion_reset(&completion_);
  }

  // ffmpeg keeps decoded frames as references, so it decodes into a private buffer; the frame is
  // converted into a sysmem buffer in |CreateOutputPacket|.
  size_t decode_size = av_image_get_buffer_size(av_codec_context.pix_fmt, aligned_width_,
                                                aligned_height_, kFrameBufferAlign);
  fbl::RefPtr<PayloadBuffer> payload_buffer = decode_buffers_->Get(decode_size);
  if (!payload_buffer) {
    FX_LOGS(ERROR) << "failed to allocate decode buffer of size " << decode_size;
    return -1;
  }

  // Check that the allocator has met the common alignment requirements and
  // that those requirements are good enough for the decoder.
  FX_DCHECK(PayloadBuffer::IsAligned(payload_buffer->data()));
  FX_DCHECK(PayloadBuffer::kByteAlignment >= kFrameBufferAlign);

  av_image_fill_arrays(av_frame->data, av_frame->linesize,
                       reinterpret_cast<uint8_t*>(payload_buffer->data()), av_codec_context.pix_fmt,
                       aligned_width_, aligned_height_, kFrameBufferAlign);

  av_frame->width = coded_size.width();
  av_frame->height = coded_size.height();
  av_frame->format = av_codec_context.pix_fmt;
  av_frame->reordered_opaque = av_codec_context.reordered_opaque;

  FX_DCHECK(av_frame->data[0] == payload_buffer->data());
  av_frame->buf[0] = CreateAVBuffer(std::move(payload_buffer));

  return 0;
}

PacketPtr FfmpegVideoDecoder::CreateOutputPacket(const AVFrame& av_frame,
                                                 fbl::RefPtr<PayloadBuffer> payload_buffer) {
  FX_DCHECK(av_frame.buf[0]);
  FX_DCHECK(payload_buffer);

  const PixelFormat format = output_pixel_format_;
  const uint32_t bytes_per_row = output_bytes_per_row();
  const size_t output_size = OutputBufferSize(format, bytes_per_row, aligned_height_);

  fbl::RefPtr<PayloadBuffer> output_payload_buffer = AllocatePayloadBuffer(output_size);
  if (!output_payload_buffer) {
    FX_LOGS(ERROR) << "failed to allocate output payload buffer of size " << output_size;
    return nullptr;
  }

  if (!ConvertFrame(
          av_frame,
          format == PixelFormat::kArgb ? ConvertedFormat::kB8G8R8A8 : ConvertedFormat::kNv12,
          bytes_per_row, aligned_width_, aligned_height_,
          reinterpret_cast<uint8_t*>(output_payload_buffer->data()), &conversion_scratch_)) {
    FX_LOGS_FIRST_N(ERROR, 1) << "Unsupported decoded pixel format " << av_frame.format
                              << "; dropping frames";
    return nullptr;
  }

  // Recover the pts deposited in Decode.
  set_next_pts(av_frame.reordered_opaque);

  PacketPtr packet = Packet::Create(av_frame.reordered_opaque, pts_rate(), av_frame.key_frame,
                                    false, output_size, std::move(output_payload_buffer));

  // Tell the renderer when the size, format or stride of the images changes.
  if (format != announced_format_ || bytes_per_row != announced_bytes_per_row_ ||
      aligned_width_ != announced_width_ || aligned_height_ != announced_height_) {
    announced_format_ = format;
    announced_bytes_per_row_ = bytes_per_row;
    announced_width_ = aligned_width_;
    announced_height_ = aligned_height_;
    packet->SetRevisedStreamType(output_stream_type());
  }

  return packet;
}

const char* FfmpegVideoDecoder::label() const { return "video_decoder"; }

bool FfmpegVideoDecoder::UpdateSize(const AVCodecContext& av_codec_context) {
  int aligned_width = av_codec_context.coded_width;
  int aligned_height = av_codec_context.coded_height;

  if (aligned_width == 0 && aligned_height == 0) {
    return false;
  }

  avcodec_align_dimensions(const_cast<AVCodecContext*>(&av_codec_context), &aligned_width,
                           &aligned_height);
  FX_DCHECK(aligned_width >= av_codec_context.coded_width);
  FX_DCHECK(aligned_height >= av_codec_context.coded_height);

  if (aligned_width_ == static_cast<uint32_t>(aligned_width) &&
      aligned_height_ == static_cast<uint32_t>(aligned_height)) {
    return false;
  }

  aligned_width_ = aligned_width;
  aligned_height_ = aligned_height;
  return true;
}

}  // namespace media_player
