// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_DECODE_BUFFER_POOL_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_DECODE_BUFFER_POOL_H_

#include <lib/fit/thread_safety.h>

#include <memory>
#include <mutex>
#include <vector>

#include <fbl/ref_ptr.h>

#include "src/camellia/camellia-media-player/graph/payloads/payload_buffer.h"

namespace media_player {

// Recycles the private buffers a video decoder decodes into.
//
// ffmpeg keeps decoded frames as references for later frames, so a decoder cannot decode straight
// into a buffer it will hand downstream and then convert in place. It decodes into one of these
// and converts out of place instead. Allocating and zero-filling a whole frame per frame is the
// cost this pool removes: a buffer is zero-filled once, when it is first allocated, and reused
// when ffmpeg and the decoder both drop it.
//
// Thread-safe: with frame threading, ffmpeg calls |get_buffer2| from its own threads. Buffers may
// outlive the pool; one released after the pool is gone is freed.
class DecodeBufferPool : public std::enable_shared_from_this<DecodeBufferPool> {
 public:
  static std::shared_ptr<DecodeBufferPool> Create() {
    return std::shared_ptr<DecodeBufferPool>(new DecodeBufferPool());
  }

  ~DecodeBufferPool();

  // Returns a buffer of |size| bytes, aligned to |PayloadBuffer::kByteAlignment|. A newly
  // allocated buffer is zero-filled; a recycled one holds whatever was decoded into it last. A
  // |size| different from the previous call's discards the free buffers of the old size.
  fbl::RefPtr<PayloadBuffer> Get(size_t size);

  // Number of buffers allocated and not yet freed, in use or free. For tests.
  size_t allocated_count() const;

  // Number of buffers waiting for reuse. For tests.
  size_t free_count() const;

 private:
  DecodeBufferPool() = default;

  void Recycle(void* data, size_t size);

  mutable std::mutex mutex_;
  size_t size_ FIT_GUARDED(mutex_) = 0;
  std::vector<void*> free_ FIT_GUARDED(mutex_);
  size_t allocated_count_ FIT_GUARDED(mutex_) = 0;
};

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FFMPEG_DECODE_BUFFER_POOL_H_
