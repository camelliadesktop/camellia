// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/fidl/letterbox.h"

#include <gtest/gtest.h>

namespace media_player {
namespace {

void ExpectRect(fuchsia::math::RectU actual, uint32_t x, uint32_t y, uint32_t width,
                uint32_t height) {
  EXPECT_EQ(actual.x, x);
  EXPECT_EQ(actual.y, y);
  EXPECT_EQ(actual.width, width);
  EXPECT_EQ(actual.height, height);
}

TEST(LetterboxTest, WideViewGetsPillarbox) {
  // 16:9 in the window camellia_play showed stretched on FEMU.
  ExpectRect(Letterbox({1280, 720}, {1, 1}, {1144, 551}), 82, 0, 980, 551);
}

TEST(LetterboxTest, TallViewGetsLetterbox) {
  ExpectRect(Letterbox({1280, 720}, {1, 1}, {1024, 768}), 0, 96, 1024, 576);
}

TEST(LetterboxTest, MatchingAspectFillsView) {
  ExpectRect(Letterbox({1280, 720}, {1, 1}, {1920, 1080}), 0, 0, 1920, 1080);
}

TEST(LetterboxTest, PixelAspectRatioWidensPicture) {
  // Anamorphic DVD: 720x480 storage with 32:27 pixels displays at about 16:9 (853.3x480).
  ExpectRect(Letterbox({720, 480}, {32, 27}, {1920, 1080}), 0, 0, 1920, 1080);
  // Square pixels, the same storage size is 3:2.
  ExpectRect(Letterbox({720, 480}, {1, 1}, {1920, 1080}), 150, 0, 1620, 1080);
}

TEST(LetterboxTest, DegenerateInputsFillView) {
  ExpectRect(Letterbox({0, 0}, {1, 1}, {800, 600}), 0, 0, 800, 600);
  ExpectRect(Letterbox({1280, 720}, {0, 0}, {800, 600}), 0, 75, 800, 450);
  ExpectRect(Letterbox({1280, 720}, {1, 1}, {0, 0}), 0, 0, 0, 0);
}

TEST(LetterboxTest, TinyViewNeverCollapsesToZero) {
  ExpectRect(Letterbox({1920, 1080}, {1, 1}, {1, 100}), 0, 49, 1, 1);
}

}  // namespace
}  // namespace media_player
