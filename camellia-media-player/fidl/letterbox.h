// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_LETTERBOX_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_LETTERBOX_H_

#include <fuchsia/math/cpp/fidl.h>

#include <cstdint>

namespace media_player {

// Where a video goes inside a view: the largest rect with the video's display aspect ratio that
// fits in |view|, centred. The display aspect ratio is |display_size| scaled by
// |pixel_aspect_ratio| (width:height of one pixel). The bars either side are the view's
// background.
//
// A zero pixel-aspect-ratio component is treated as 1. A zero display or view dimension fills the
// view, which is the pre-letterboxing behaviour.
inline fuchsia::math::RectU Letterbox(fuchsia::math::SizeU display_size,
                                      fuchsia::math::Size pixel_aspect_ratio,
                                      fuchsia::math::SizeU view) {
  const uint64_t aspect_w =
      static_cast<uint64_t>(display_size.width) *
      static_cast<uint64_t>(pixel_aspect_ratio.width > 0 ? pixel_aspect_ratio.width : 1);
  const uint64_t aspect_h =
      static_cast<uint64_t>(display_size.height) *
      static_cast<uint64_t>(pixel_aspect_ratio.height > 0 ? pixel_aspect_ratio.height : 1);
  if (aspect_w == 0 || aspect_h == 0 || view.width == 0 || view.height == 0) {
    return {.x = 0, .y = 0, .width = view.width, .height = view.height};
  }

  uint64_t width = view.width;
  uint64_t height = view.height;
  if (view.width * aspect_h > view.height * aspect_w) {
    // The view is wider than the video: bars left and right.
    width = (view.height * aspect_w + aspect_h / 2) / aspect_h;
  } else {
    // The view is taller than (or exactly matches) the video: bars top and bottom.
    height = (view.width * aspect_h + aspect_w / 2) / aspect_w;
  }
  if (width == 0)
    width = 1;
  if (height == 0)
    height = 1;

  return {.x = static_cast<uint32_t>((view.width - width) / 2),
          .y = static_cast<uint32_t>((view.height - height) / 2),
          .width = static_cast<uint32_t>(width),
          .height = static_cast<uint32_t>(height)};
}

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_LETTERBOX_H_
