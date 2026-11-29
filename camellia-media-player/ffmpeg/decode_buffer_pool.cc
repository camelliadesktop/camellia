// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/ffmpeg/decode_buffer_pool.h"

#include <lib/syslog/cpp/macros.h>

#include <cstdlib>
#include <cstring>

namespace media_player {

DecodeBufferPool::~DecodeBufferPool() {
  std::lock_guard<std::mutex> locker(mutex_);
  for (void* data : free_) {
    std::free(data);
  }
}

fbl::RefPtr<PayloadBuffer> DecodeBufferPool::Get(size_t size) {
  FX_DCHECK(size > 0);

  void* data = nullptr;
  {
    std::lock_guard<std::mutex> locker(mutex_);
    if (size != size_) {
      for (void* stale : free_) {
        std::free(stale);
      }
      allocated_count_ -= free_.size();
      free_.clear();
      size_ = size;
    }

    if (!free_.empty()) {
      data = free_.back();
      free_.pop_back();
    }
  }

  if (!data) {
    data = std::aligned_alloc(PayloadBuffer::kByteAlignment, PayloadBuffer::AlignUp(size));
    if (!data) {
      return nullptr;
    }
    // ffmpeg may read reference pixels a damaged stream never wrote; keep that deterministic.
    std::memset(data, 0, size);
    std::lock_guard<std::mutex> locker(mutex_);
    ++allocated_count_;
  }

  return PayloadBuffer::Create(size, data,
                               [weak_pool = weak_from_this()](PayloadBuffer* payload_buffer) {
                                 FX_DCHECK(payload_buffer);
                                 if (auto pool = weak_pool.lock()) {
                                   pool->Recycle(payload_buffer->data(), payload_buffer->size());
                                 } else {
                                   std::free(payload_buffer->data());
                                 }
                                 // The |PayloadBuffer| deletes itself.
                               });
}

void DecodeBufferPool::Recycle(void* data, size_t size) {
  std::lock_guard<std::mutex> locker(mutex_);
  if (size != size_) {
    // Allocated before the size changed.
    std::free(data);
    --allocated_count_;
    return;
  }
  free_.push_back(data);
}

size_t DecodeBufferPool::allocated_count() const {
  std::lock_guard<std::mutex> locker(mutex_);
  return allocated_count_;
}

size_t DecodeBufferPool::free_count() const {
  std::lock_guard<std::mutex> locker(mutex_);
  return free_.size();
}

}  // namespace media_player
