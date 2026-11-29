// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_GRAPH_METADATA_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_GRAPH_METADATA_H_

#include <string>
#include <unordered_map>

namespace media_player {

using Metadata = ::std::unordered_map<std::string, std::string>;

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_GRAPH_METADATA_H_
