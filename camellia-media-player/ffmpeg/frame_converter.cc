// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/ffmpeg/frame_converter.h"

#include "libyuv.h"

namespace media_player {
namespace {

enum class Subsampling { k420, k422, k444 };

struct Layout {
  int bits;  // 8, 10 or 12.
  Subsampling subsampling;
};

bool Describe(AVPixelFormat format, Layout* layout) {
  switch (format) {
    case AV_PIX_FMT_YUV420P:
    case AV_PIX_FMT_YUVJ420P:
      *layout = {8, Subsampling::k420};
      return true;
    case AV_PIX_FMT_YUV422P:
    case AV_PIX_FMT_YUVJ422P:
      *layout = {8, Subsampling::k422};
      return true;
    case AV_PIX_FMT_YUV444P:
    case AV_PIX_FMT_YUVJ444P:
      *layout = {8, Subsampling::k444};
      return true;
    case AV_PIX_FMT_YUV420P10LE:
      *layout = {10, Subsampling::k420};
      return true;
    case AV_PIX_FMT_YUV422P10LE:
      *layout = {10, Subsampling::k422};
      return true;
    case AV_PIX_FMT_YUV444P10LE:
      *layout = {10, Subsampling::k444};
      return true;
    case AV_PIX_FMT_YUV420P12LE:
      *layout = {12, Subsampling::k420};
      return true;
    case AV_PIX_FMT_YUV422P12LE:
      *layout = {12, Subsampling::k422};
      return true;
    case AV_PIX_FMT_YUV444P12LE:
      *layout = {12, Subsampling::k444};
      return true;
    default:
      return false;
  }
}

// Source planes, as 8-bit or 16-bit samples. libyuv takes 16-bit strides in samples, and ffmpeg
// gives them in bytes.
struct Planes {
  explicit Planes(const AVFrame& frame) {
    for (int i = 0; i < 3; ++i) {
      p8[i] = frame.data[i];
      s8[i] = frame.linesize[i];
      p16[i] = reinterpret_cast<const uint16_t*>(frame.data[i]);
      s16[i] = frame.linesize[i] / 2;
    }
  }
  const uint8_t* p8[3];
  int s8[3];
  const uint16_t* p16[3];
  int s16[3];
};

const libyuv::YuvConstants* MatrixFor(const AVFrame& frame) {
  const bool full_range =
      frame.color_range == AVCOL_RANGE_JPEG || frame.format == AV_PIX_FMT_YUVJ420P ||
      frame.format == AV_PIX_FMT_YUVJ422P || frame.format == AV_PIX_FMT_YUVJ444P;
  switch (frame.colorspace) {
    case AVCOL_SPC_BT709:
      return full_range ? &libyuv::kYuvF709Constants : &libyuv::kYuvH709Constants;
    case AVCOL_SPC_BT2020_NCL:
    case AVCOL_SPC_BT2020_CL:
      return full_range ? &libyuv::kYuvV2020Constants : &libyuv::kYuv2020Constants;
    default:
      return full_range ? &libyuv::kYuvJPEGConstants : &libyuv::kYuvI601Constants;
  }
}

bool ToNv12(const Layout& layout, const Planes& in, int w, int h, uint8_t* out, int stride,
            std::vector<uint8_t>* scratch) {
  uint8_t* out_uv = out + static_cast<size_t>(stride) * h;

  if (layout.bits == 8 && layout.subsampling == Subsampling::k420) {
    return libyuv::I420ToNV12(in.p8[0], in.s8[0], in.p8[1], in.s8[1], in.p8[2], in.s8[2], out,
                              stride, out_uv, stride, w, h) == 0;
  }
  if (layout.bits == 8 && layout.subsampling == Subsampling::k444) {
    return libyuv::I444ToNV12(in.p8[0], in.s8[0], in.p8[1], in.s8[1], in.p8[2], in.s8[2], out,
                              stride, out_uv, stride, w, h) == 0;
  }
  if (layout.bits == 10 && layout.subsampling == Subsampling::k420) {
    return libyuv::I010ToNV12(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2], in.s16[2], out,
                              stride, out_uv, stride, w, h) == 0;
  }

  // Everything else goes through I420: the Y plane straight into |out|, U and V into |scratch|,
  // then U and V are interleaved into the NV12 UV plane.
  const int cw = (w + 1) / 2;
  const int ch = (h + 1) / 2;
  scratch->resize(static_cast<size_t>(cw) * ch * 2);
  uint8_t* u = scratch->data();
  uint8_t* v = u + static_cast<size_t>(cw) * ch;

  int result = -1;
  switch (layout.bits) {
    case 8:  // 4:2:2 (4:2:0 and 4:4:4 are handled above).
      result = libyuv::I422ToI420(in.p8[0], in.s8[0], in.p8[1], in.s8[1], in.p8[2], in.s8[2], out,
                                  stride, u, cw, v, cw, w, h);
      break;
    case 10:
      result = layout.subsampling == Subsampling::k422
                   ? libyuv::I210ToI420(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                        in.s16[2], out, stride, u, cw, v, cw, w, h)
                   : libyuv::I410ToI420(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                        in.s16[2], out, stride, u, cw, v, cw, w, h);
      break;
    case 12:
      switch (layout.subsampling) {
        case Subsampling::k420:
          result = libyuv::I012ToI420(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                      in.s16[2], out, stride, u, cw, v, cw, w, h);
          break;
        case Subsampling::k422:
          result = libyuv::I212ToI420(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                      in.s16[2], out, stride, u, cw, v, cw, w, h);
          break;
        case Subsampling::k444:
          result = libyuv::I412ToI420(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                      in.s16[2], out, stride, u, cw, v, cw, w, h);
          break;
      }
      break;
  }
  if (result != 0) {
    return false;
  }
  libyuv::MergeUVPlane(u, cw, v, cw, out_uv, stride, cw, ch);
  return true;
}

bool ToB8G8R8A8(const Layout& layout, const Planes& in, const libyuv::YuvConstants* m, int w, int h,
                uint8_t* out, int stride, std::vector<uint8_t>* scratch) {
  switch (layout.bits) {
    case 8:
      switch (layout.subsampling) {
        case Subsampling::k420:
          return libyuv::I420ToARGBMatrix(in.p8[0], in.s8[0], in.p8[1], in.s8[1], in.p8[2],
                                          in.s8[2], out, stride, m, w, h) == 0;
        case Subsampling::k422:
          return libyuv::I422ToARGBMatrix(in.p8[0], in.s8[0], in.p8[1], in.s8[1], in.p8[2],
                                          in.s8[2], out, stride, m, w, h) == 0;
        case Subsampling::k444:
          return libyuv::I444ToARGBMatrix(in.p8[0], in.s8[0], in.p8[1], in.s8[1], in.p8[2],
                                          in.s8[2], out, stride, m, w, h) == 0;
      }
      break;
    case 10:
      switch (layout.subsampling) {
        case Subsampling::k420:
          return libyuv::I010ToARGBMatrix(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                          in.s16[2], out, stride, m, w, h) == 0;
        case Subsampling::k422:
          return libyuv::I210ToARGBMatrix(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                          in.s16[2], out, stride, m, w, h) == 0;
        case Subsampling::k444:
          return libyuv::I410ToARGBMatrix(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                          in.s16[2], out, stride, m, w, h) == 0;
      }
      break;
    case 12: {
      if (layout.subsampling == Subsampling::k420) {
        return libyuv::I012ToARGBMatrix(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2],
                                        in.s16[2], out, stride, m, w, h) == 0;
      }
      // libyuv has no direct 12-bit 4:2:2 / 4:4:4 to RGB, so drop to 8 bits first, keeping the
      // chroma resolution.
      const int cw = layout.subsampling == Subsampling::k422 ? (w + 1) / 2 : w;
      scratch->resize(static_cast<size_t>(w) * h + static_cast<size_t>(cw) * h * 2);
      uint8_t* y = scratch->data();
      uint8_t* u = y + static_cast<size_t>(w) * h;
      uint8_t* v = u + static_cast<size_t>(cw) * h;
      if (layout.subsampling == Subsampling::k422) {
        return libyuv::I212ToI422(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2], in.s16[2],
                                  y, w, u, cw, v, cw, w, h) == 0 &&
               libyuv::I422ToARGBMatrix(y, w, u, cw, v, cw, out, stride, m, w, h) == 0;
      }
      return libyuv::I412ToI444(in.p16[0], in.s16[0], in.p16[1], in.s16[1], in.p16[2], in.s16[2], y,
                                w, u, cw, v, cw, w, h) == 0 &&
             libyuv::I444ToARGBMatrix(y, w, u, cw, v, cw, out, stride, m, w, h) == 0;
    }
  }
  return false;
}

}  // namespace

bool CanConvert(AVPixelFormat format) {
  Layout layout;
  return Describe(format, &layout);
}

bool ConvertFrame(const AVFrame& frame, ConvertedFormat format, uint32_t bytes_per_row,
                  uint32_t width, uint32_t height, uint8_t* out, std::vector<uint8_t>* scratch) {
  Layout layout;
  if (!Describe(static_cast<AVPixelFormat>(frame.format), &layout)) {
    return false;
  }

  const Planes in(frame);
  const int w = static_cast<int>(width);
  const int h = static_cast<int>(height);
  const int stride = static_cast<int>(bytes_per_row);

  if (format == ConvertedFormat::kNv12) {
    return ToNv12(layout, in, w, h, out, stride, scratch);
  }
  return ToB8G8R8A8(layout, in, MatrixFor(frame), w, h, out, stride, scratch);
}

}  // namespace media_player
