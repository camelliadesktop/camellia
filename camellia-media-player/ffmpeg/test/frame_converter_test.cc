// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/ffmpeg/frame_converter.h"

#include <algorithm>
#include <cstdlib>
#include <memory>
#include <string>
#include <vector>

#include <gtest/gtest.h>

#include "libyuv.h"

extern "C" {
#include "libavutil/pixdesc.h"
}

namespace media_player {
namespace {

constexpr int kWidth = 64;
constexpr int kHeight = 32;

// A saturated, non-grey colour, so a swapped U and V or a wrong matrix shows.
constexpr uint8_t kY = 150;
constexpr uint8_t kU = 90;
constexpr uint8_t kV = 200;

struct FrameDeleter {
  void operator()(AVFrame* frame) const { av_frame_free(&frame); }
};
using FramePtr = std::unique_ptr<AVFrame, FrameDeleter>;

// A frame of |format| filled with (kY, kU, kV) at the format's bit depth.
FramePtr SolidFrame(AVPixelFormat format, AVColorSpace colorspace = AVCOL_SPC_BT470BG) {
  FramePtr frame(av_frame_alloc());
  frame->format = format;
  frame->width = kWidth;
  frame->height = kHeight;
  frame->colorspace = colorspace;
  frame->color_range = AVCOL_RANGE_MPEG;
  EXPECT_EQ(av_frame_get_buffer(frame.get(), 32), 0);

  const AVPixFmtDescriptor* desc = av_pix_fmt_desc_get(format);
  const int depth = desc->comp[0].depth;
  const uint8_t values[3] = {kY, kU, kV};
  for (int plane = 0; plane < std::min<int>(desc->nb_components, 3); ++plane) {
    const int w = plane == 0 ? kWidth : AV_CEIL_RSHIFT(kWidth, desc->log2_chroma_w);
    const int h = plane == 0 ? kHeight : AV_CEIL_RSHIFT(kHeight, desc->log2_chroma_h);
    for (int row = 0; row < h; ++row) {
      uint8_t* line = frame->data[plane] + static_cast<ptrdiff_t>(row) * frame->linesize[plane];
      for (int col = 0; col < w; ++col) {
        if (depth == 8) {
          line[col] = values[plane];
        } else {
          reinterpret_cast<uint16_t*>(line)[col] =
              static_cast<uint16_t>(values[plane] << (depth - 8));
        }
      }
    }
  }
  return frame;
}

// The B, G, R, A that an 8-bit 4:2:0 frame of the test colour converts to with |matrix|.
std::vector<uint8_t> ReferenceBgra(const libyuv::YuvConstants* matrix) {
  std::vector<uint8_t> y(kWidth * kHeight, kY);
  std::vector<uint8_t> u((kWidth / 2) * (kHeight / 2), kU);
  std::vector<uint8_t> v((kWidth / 2) * (kHeight / 2), kV);
  std::vector<uint8_t> bgra(kWidth * kHeight * 4);
  EXPECT_EQ(libyuv::I420ToARGBMatrix(y.data(), kWidth, u.data(), kWidth / 2, v.data(), kWidth / 2,
                                     bgra.data(), kWidth * 4, matrix, kWidth, kHeight),
            0);
  return {bgra.begin(), bgra.begin() + 4};
}

void ExpectNear(uint8_t actual, uint8_t expected, int tolerance, const char* what) {
  EXPECT_LE(std::abs(static_cast<int>(actual) - static_cast<int>(expected)), tolerance)
      << what << ": " << static_cast<int>(actual) << " vs " << static_cast<int>(expected);
}

const AVPixelFormat kSupported[] = {
    AV_PIX_FMT_YUV420P,     AV_PIX_FMT_YUVJ420P,    AV_PIX_FMT_YUV422P,     AV_PIX_FMT_YUVJ422P,
    AV_PIX_FMT_YUV444P,     AV_PIX_FMT_YUVJ444P,    AV_PIX_FMT_YUV420P10LE, AV_PIX_FMT_YUV422P10LE,
    AV_PIX_FMT_YUV444P10LE, AV_PIX_FMT_YUV420P12LE, AV_PIX_FMT_YUV422P12LE, AV_PIX_FMT_YUV444P12LE,
};

// The YUVJ formats are full range (JPEG); the rest are limited range.
bool IsFullRange(AVPixelFormat format) {
  return format == AV_PIX_FMT_YUVJ420P || format == AV_PIX_FMT_YUVJ422P ||
         format == AV_PIX_FMT_YUVJ444P;
}

class FrameConverterTest : public testing::TestWithParam<AVPixelFormat> {};

TEST_P(FrameConverterTest, Nv12KeepsTheColour) {
  auto frame = SolidFrame(GetParam());
  const uint32_t stride = kWidth + 32;  // Padded, as a compositor may require.
  std::vector<uint8_t> out(stride * kHeight * 3 / 2, 0xee);
  std::vector<uint8_t> scratch;

  ASSERT_TRUE(
      ConvertFrame(*frame, ConvertedFormat::kNv12, stride, kWidth, kHeight, out.data(), &scratch));

  for (int row = 0; row < kHeight; ++row) {
    for (int col = 0; col < kWidth; ++col) {
      ExpectNear(out[row * stride + col], kY, 1, "Y");
    }
    EXPECT_EQ(out[row * stride + kWidth], 0xee) << "wrote into the row padding";
  }
  const uint8_t* uv = out.data() + stride * kHeight;
  for (int row = 0; row < kHeight / 2; ++row) {
    for (int col = 0; col < kWidth; col += 2) {
      ExpectNear(uv[row * stride + col], kU, 1, "U");
      ExpectNear(uv[row * stride + col + 1], kV, 1, "V");
    }
  }
}

TEST_P(FrameConverterTest, BgraMatchesEightBitReference) {
  auto frame = SolidFrame(GetParam());
  const uint32_t stride = kWidth * 4 + 64;
  std::vector<uint8_t> out(stride * kHeight, 0xee);
  std::vector<uint8_t> scratch;

  ASSERT_TRUE(ConvertFrame(*frame, ConvertedFormat::kB8G8R8A8, stride, kWidth, kHeight, out.data(),
                           &scratch));

  const std::vector<uint8_t> expected = ReferenceBgra(
      IsFullRange(GetParam()) ? &libyuv::kYuvJPEGConstants : &libyuv::kYuvI601Constants);
  for (int row = 0; row < kHeight; ++row) {
    for (int col = 0; col < kWidth; ++col) {
      const uint8_t* pixel = &out[row * stride + col * 4];
      ExpectNear(pixel[0], expected[0], 2, "B");
      ExpectNear(pixel[1], expected[1], 2, "G");
      ExpectNear(pixel[2], expected[2], 2, "R");
      EXPECT_EQ(pixel[3], 255);
    }
    EXPECT_EQ(out[row * stride + kWidth * 4], 0xee) << "wrote into the row padding";
  }
}

INSTANTIATE_TEST_SUITE_P(AllSupportedFormats, FrameConverterTest, testing::ValuesIn(kSupported),
                         [](const testing::TestParamInfo<AVPixelFormat>& info) {
                           std::string name = av_get_pix_fmt_name(info.param);
                           for (char& c : name) {
                             if (!isalnum(static_cast<unsigned char>(c)))
                               c = '_';
                           }
                           return name;
                         });

TEST(FrameConverterMatrixTest, Bt709StreamUsesBt709Matrix) {
  auto frame = SolidFrame(AV_PIX_FMT_YUV420P10LE, AVCOL_SPC_BT709);
  std::vector<uint8_t> out(kWidth * 4 * kHeight);
  std::vector<uint8_t> scratch;
  ASSERT_TRUE(ConvertFrame(*frame, ConvertedFormat::kB8G8R8A8, kWidth * 4, kWidth, kHeight,
                           out.data(), &scratch));

  const std::vector<uint8_t> bt709 = ReferenceBgra(&libyuv::kYuvH709Constants);
  const std::vector<uint8_t> bt601 = ReferenceBgra(&libyuv::kYuvI601Constants);
  ASSERT_NE(bt709, bt601) << "test colour does not distinguish the matrices";
  for (int i = 0; i < 3; ++i) {
    ExpectNear(out[i], bt709[i], 2, "BT.709 channel");
  }
}

TEST(FrameConverterFormatTest, RejectsFormatsItCannotConvert) {
  for (AVPixelFormat format : kSupported) {
    EXPECT_TRUE(CanConvert(format)) << av_get_pix_fmt_name(format);
  }

  const AVPixelFormat unsupported[] = {AV_PIX_FMT_RGB24,       AV_PIX_FMT_GRAY8, AV_PIX_FMT_NV12,
                                       AV_PIX_FMT_YUV420P16LE, AV_PIX_FMT_PAL8,  AV_PIX_FMT_NONE};
  for (AVPixelFormat format : unsupported) {
    EXPECT_FALSE(CanConvert(format)) << format;
  }

  auto frame = SolidFrame(AV_PIX_FMT_GRAY8);
  std::vector<uint8_t> out(kWidth * kHeight * 4);
  std::vector<uint8_t> scratch;
  EXPECT_FALSE(
      ConvertFrame(*frame, ConvertedFormat::kNv12, kWidth, kWidth, kHeight, out.data(), &scratch));
}

}  // namespace
}  // namespace media_player
