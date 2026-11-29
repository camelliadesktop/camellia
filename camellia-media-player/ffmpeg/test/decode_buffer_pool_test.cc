// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/ffmpeg/decode_buffer_pool.h"

#include <cstring>
#include <thread>
#include <vector>

#include <gtest/gtest.h>

namespace media_player {
namespace {

constexpr size_t kSize = 4096;

bool IsZero(const PayloadBuffer& buffer) {
  auto bytes = reinterpret_cast<const uint8_t*>(buffer.data());
  for (size_t i = 0; i < buffer.size(); ++i) {
    if (bytes[i] != 0) {
      return false;
    }
  }
  return true;
}

TEST(DecodeBufferPoolTest, NewBuffersAreZeroedAndAligned) {
  auto pool = DecodeBufferPool::Create();
  auto buffer = pool->Get(kSize);
  ASSERT_TRUE(buffer);
  EXPECT_EQ(buffer->size(), kSize);
  EXPECT_TRUE(PayloadBuffer::IsAligned(buffer->data()));
  EXPECT_TRUE(IsZero(*buffer));
}

TEST(DecodeBufferPoolTest, ReleasedBufferIsReused) {
  auto pool = DecodeBufferPool::Create();
  void* first_data;
  {
    auto buffer = pool->Get(kSize);
    first_data = buffer->data();
    std::memset(buffer->data(), 0xab, kSize);
  }
  EXPECT_EQ(pool->free_count(), 1u);

  auto buffer = pool->Get(kSize);
  EXPECT_EQ(buffer->data(), first_data);
  // Reuse does not zero: the decoder overwrites the whole frame.
  EXPECT_EQ(reinterpret_cast<uint8_t*>(buffer->data())[0], 0xab);
  EXPECT_EQ(pool->allocated_count(), 1u);
  EXPECT_EQ(pool->free_count(), 0u);
}

TEST(DecodeBufferPoolTest, BuffersInUseAreDistinct) {
  auto pool = DecodeBufferPool::Create();
  auto a = pool->Get(kSize);
  auto b = pool->Get(kSize);
  EXPECT_NE(a->data(), b->data());
  EXPECT_EQ(pool->allocated_count(), 2u);
}

TEST(DecodeBufferPoolTest, SizeChangeDiscardsOldBuffers) {
  auto pool = DecodeBufferPool::Create();
  auto held_old = pool->Get(kSize);
  pool->Get(kSize);  // Released immediately, so free.
  EXPECT_EQ(pool->free_count(), 1u);

  auto bigger = pool->Get(kSize * 2);
  EXPECT_EQ(bigger->size(), kSize * 2);
  EXPECT_EQ(pool->free_count(), 0u);
  EXPECT_EQ(pool->allocated_count(), 2u);

  // A buffer of the old size released after the change is freed, not pooled.
  held_old = nullptr;
  EXPECT_EQ(pool->free_count(), 0u);
  EXPECT_EQ(pool->allocated_count(), 1u);
}

TEST(DecodeBufferPoolTest, BufferMayOutlivePool) {
  auto pool = DecodeBufferPool::Create();
  auto buffer = pool->Get(kSize);
  pool = nullptr;
  // Must not touch the destroyed pool (ASan would report it).
  buffer = nullptr;
}

TEST(DecodeBufferPoolTest, ConcurrentGetAndRelease) {
  auto pool = DecodeBufferPool::Create();
  std::vector<std::thread> threads;
  for (int t = 0; t < 4; ++t) {
    threads.emplace_back([pool]() {
      for (int i = 0; i < 1000; ++i) {
        auto buffer = pool->Get(kSize);
        ASSERT_TRUE(buffer);
        reinterpret_cast<uint8_t*>(buffer->data())[0] = 1;
      }
    });
  }
  for (auto& thread : threads) {
    thread.join();
  }
  EXPECT_LE(pool->allocated_count(), 4u);
  EXPECT_EQ(pool->free_count(), pool->allocated_count());
}

}  // namespace
}  // namespace media_player
