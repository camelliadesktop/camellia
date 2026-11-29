// Copyright 2019 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_GRAPH_TEST_FAKE_SERVICE_PROVIDER_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_GRAPH_TEST_FAKE_SERVICE_PROVIDER_H_

#include <fuchsia/sysmem2/cpp/fidl_test_base.h>

#include <unordered_map>

#include "lib/fidl/cpp/binding_set.h"
#include "src/camellia/camellia-media-player/graph/formatting.h"
#include "src/camellia/camellia-media-player/graph/payloads/payload_manager.h"
#include "src/lib/testing/loop_fixture/test_loop_fixture.h"

namespace media_player::test {

class FakeServiceProvider;

class FakeBufferCollection : public fuchsia::sysmem2::testing::BufferCollection_TestBase {
 public:
  explicit FakeBufferCollection(FakeServiceProvider* owner);

  ~FakeBufferCollection() override;

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollection> request);

  const std::vector<fuchsia::sysmem2::BufferCollectionConstraints>& constraints() const {
    return constraints_;
  }

  void SetBufferCollection(zx_status_t status,
                           fuchsia::sysmem2::BufferCollectionInfo buffer_collection_info);

 private:
  // fuchsia::sysmem2::BufferCollection implementation.
  void Sync(SyncCallback callback) override;

  void SetConstraints(fuchsia::sysmem2::BufferCollectionSetConstraintsRequest request) override;

  void WaitForAllBuffersAllocated(WaitForAllBuffersAllocatedCallback callback) override;

  void CheckAllBuffersAllocated(CheckAllBuffersAllocatedCallback callback) override;

  void SetName(::fuchsia::sysmem2::NodeSetNameRequest NodeSetNameRequest) override {}
  void SetDebugClientInfo(
      ::fuchsia::sysmem2::NodeSetDebugClientInfoRequest NodeSetDebugClientInfoRequest) override {}
  void NotImplemented_(const std::string& name) override;

  FakeServiceProvider* owner_;
  fidl::BindingSet<fuchsia::sysmem2::BufferCollection> bindings_;
  std::vector<fuchsia::sysmem2::BufferCollectionConstraints> constraints_;
  zx_status_t buffer_allocation_status_ = ZX_ERR_UNAVAILABLE;
  std::vector<WaitForAllBuffersAllocatedCallback> wait_callbacks_;
  fuchsia::sysmem2::BufferCollectionInfo buffer_collection_info_;
};

class FakeBufferCollectionToken : public fuchsia::sysmem2::testing::BufferCollectionToken_TestBase {
 public:
  explicit FakeBufferCollectionToken(FakeServiceProvider* owner);
  ~FakeBufferCollectionToken() override;

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollectionToken> request);

 private:
  // fuchsia::sysmem2::BufferCollectionToken implementation.
  void Duplicate(fuchsia::sysmem2::BufferCollectionTokenDuplicateRequest request) override;

  void Sync(SyncCallback callback) override;

  void SetDebugClientInfo(
      ::fuchsia::sysmem2::NodeSetDebugClientInfoRequest NodeSetDebugClientInfoRequest) override {}
  void SetDebugTimeoutLogDeadline(::fuchsia::sysmem2::NodeSetDebugTimeoutLogDeadlineRequest
                                      NodeSetDebugTimeoutLogDeadlineRequest) override {}
  void SetDispensable() override {}
  void NotImplemented_(const std::string& name) override;

  FakeServiceProvider* owner_;
  fidl::BindingSet<fuchsia::sysmem2::BufferCollectionToken> bindings_;
};

class FakeServiceProvider : public ServiceProvider,
                            public fuchsia::sysmem2::testing::Allocator_TestBase {
 public:
  FakeBufferCollection* GetCollectionFromToken(fuchsia::sysmem2::BufferCollectionTokenPtr token);

  ~FakeServiceProvider() override;

  // Methods called by FakeBufferCollection and FakeBufferCollectionToken.
  void AddTokenBinding(FakeBufferCollectionToken* token, const zx::channel& channel);

  void RemoveToken(FakeBufferCollectionToken* token);

  void RemoveCollection(FakeBufferCollection* collection);

  // ServiceProvider implementation.
  void ConnectToService(std::string service_path, zx::channel channel) override;

 private:
  // fuchsia::sysmem2::Allocator implementation.
  void AllocateSharedCollection(
      fuchsia::sysmem2::AllocatorAllocateSharedCollectionRequest request) override;

  void BindSharedCollection(
      fuchsia::sysmem2::AllocatorBindSharedCollectionRequest request) override;

  void ValidateBufferCollectionToken(
      fuchsia::sysmem2::AllocatorValidateBufferCollectionTokenRequest request,
      ValidateBufferCollectionTokenCallback callback) override;
  void SetDebugClientInfo(::fuchsia::sysmem2::AllocatorSetDebugClientInfoRequest
                              AllocatorSetDebugClientInfoRequest) override {}
  void NotImplemented_(const std::string& name) override;

  FakeBufferCollection* FindOrCreateCollectionForToken(zx::channel client_channel);

  fidl::BindingSet<fuchsia::sysmem2::Allocator> bindings_;
  std::unordered_map<FakeBufferCollectionToken*, std::unique_ptr<FakeBufferCollectionToken>>
      tokens_;
  std::unordered_map<zx_koid_t, FakeBufferCollectionToken*> tokens_by_server_koid_;
  std::unordered_map<FakeBufferCollection*, std::unique_ptr<FakeBufferCollection>> collections_;
  std::unordered_map<FakeBufferCollectionToken*, FakeBufferCollection*> collections_by_token_;
};

}  // namespace media_player::test

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_GRAPH_TEST_FAKE_SERVICE_PROVIDER_H_
