// Copyright 2026 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_SYSMEM_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_SYSMEM_H_

#include <fuchsia/sysmem/cpp/fidl_test_base.h>
#include <fuchsia/sysmem2/cpp/fidl_test_base.h>
#include <lib/async/dispatcher.h>
#include <lib/sys/component/cpp/testing/realm_builder.h>

#include <list>
#include <unordered_map>
#include <unordered_set>

#include "lib/fidl/cpp/binding_set.h"

namespace media_player {
namespace test {

class FakeBufferCollectionToken;
class FakeBufferCollection;
class FakeBufferCollectionToken2;
class FakeBufferCollection2;

// Implements sysmem for testing.
class FakeSysmem : public fuchsia::sysmem::testing::Allocator_TestBase,
                   public fuchsia::sysmem2::testing::Allocator_TestBase,
                   public component_testing::LocalComponentImpl {
 public:
  explicit FakeSysmem(async_dispatcher_t* dispatcher) : dispatcher_(dispatcher) {}
  ~FakeSysmem() override = default;

  // Expectations relating to a single buffer collection.
  struct Expectations {
    std::list<fuchsia::sysmem::BufferCollectionConstraints> constraints_;
    fuchsia::sysmem::BufferCollectionInfo_2 collection_info_;
    // If true, a collection matching these expectations fails allocation the way real sysmem
    // does when a participant cannot use the offered format: every channel to the collection is
    // closed with ZX_ERR_INTERNAL and no waiter is answered. |collection_info_| is unused.
    bool fail_allocation_ = false;
  };

  void SetExpectations(std::list<std::unique_ptr<Expectations>> expectations) {
    expectations_ = std::move(expectations);
  }

  // Instead of matching expectations, allocate whatever the participants ask for (sysmem2
  // collections only): enough buffers for everyone's camping plus two, of the largest minimum
  // size, with the image format constraints the first participant that set any asked for. An
  // allocation whose image format is |reject_pixel_format| fails the way real sysmem fails, as if
  // the compositor could not use it. For tests whose subject is not the buffer constraints.
  void SetAutoAllocate(
      std::optional<fuchsia::sysmem::PixelFormatType> reject_pixel_format = std::nullopt) {
    auto_allocate_ = true;
    auto_reject_pixel_format_ = reject_pixel_format;
  }
  bool auto_allocate() const { return auto_allocate_; }
  const std::optional<fuchsia::sysmem::PixelFormatType>& auto_reject_pixel_format() const {
    return auto_reject_pixel_format_;
  }

  bool expected() const;

  void DumpExpectations() { dump_expectations_ = true; }

  // v1 Allocator implementation.
  fidl::InterfaceRequestHandler<fuchsia::sysmem::Allocator> GetRequestHandler() {
    return bindings_.GetHandler(this, dispatcher_);
  }

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem::Allocator> request) {
    bindings_.AddBinding(this, std::move(request), dispatcher_);
  }

  void RemoveToken(FakeBufferCollectionToken* token);
  void RemoveCollection(FakeBufferCollection* collection);

  void AllocateSharedCollection(
      fidl::InterfaceRequest<fuchsia::sysmem::BufferCollectionToken> token_request) override;

  void BindSharedCollection(
      fidl::InterfaceHandle<fuchsia::sysmem::BufferCollectionToken> token,
      fidl::InterfaceRequest<fuchsia::sysmem::BufferCollection> buffer_collection_request) override;

  // v2 Allocator implementation.
  fidl::InterfaceRequestHandler<fuchsia::sysmem2::Allocator> GetRequestHandler2() {
    return bindings2_.GetHandler(this, dispatcher_);
  }

  void Bind2(fidl::InterfaceRequest<fuchsia::sysmem2::Allocator> request) {
    bindings2_.AddBinding(this, std::move(request), dispatcher_);
  }

  void RemoveToken2(FakeBufferCollectionToken2* token);
  void RemoveCollection2(FakeBufferCollection2* collection);
  void AddToken2(std::unique_ptr<FakeBufferCollectionToken2> token,
                 FakeBufferCollectionToken2* parent);

  void AllocateSharedCollection(
      ::fuchsia::sysmem2::AllocatorAllocateSharedCollectionRequest request) override;

  void BindSharedCollection(
      ::fuchsia::sysmem2::AllocatorBindSharedCollectionRequest request) override;

  void NotImplemented_(const std::string& name) override;
  void handle_unknown_method(uint64_t ordinal, bool method_has_response) override;

  void OnStart() override {
    outgoing()->AddPublicService(bindings_.GetHandler(this, dispatcher_));
    outgoing()->AddPublicService(bindings2_.GetHandler(this, dispatcher_));
  }

 private:
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::sysmem::Allocator> bindings_;
  fidl::BindingSet<fuchsia::sysmem2::Allocator> bindings2_;
  std::optional<std::list<std::unique_ptr<Expectations>>> expectations_;
  bool expected_ = true;
  bool dump_expectations_ = false;
  bool auto_allocate_ = false;
  std::optional<fuchsia::sysmem::PixelFormatType> auto_reject_pixel_format_;
  uint32_t next_collection_id_ = 1;

  std::unordered_map<FakeBufferCollectionToken*, std::unique_ptr<FakeBufferCollectionToken>>
      tokens_;
  std::unordered_map<FakeBufferCollectionToken*, std::unique_ptr<FakeBufferCollection>>
      collections_by_token_;
  std::unordered_map<FakeBufferCollection*, std::unique_ptr<FakeBufferCollection>>
      bound_collections_;

  struct CollectionContext2 {
    std::unique_ptr<FakeBufferCollection2> collection;
    std::unordered_set<FakeBufferCollectionToken2*> active_tokens;
  };

  std::unordered_map<FakeBufferCollectionToken2*, std::unique_ptr<FakeBufferCollectionToken2>>
      tokens2_;
  std::unordered_map<FakeBufferCollectionToken2*, std::shared_ptr<CollectionContext2>>
      collections_by_token2_;
  std::unordered_map<FakeBufferCollection2*, std::unique_ptr<FakeBufferCollection2>>
      bound_collections2_;

  // Disallow copy, assign and move.
  FakeSysmem(const FakeSysmem&) = delete;
  FakeSysmem(FakeSysmem&&) = delete;
  FakeSysmem& operator=(const FakeSysmem&) = delete;
  FakeSysmem& operator=(FakeSysmem&&) = delete;
};

class FakeBufferCollectionToken : public fuchsia::sysmem::testing::BufferCollectionToken_TestBase {
 public:
  FakeBufferCollectionToken(FakeSysmem* owner, async_dispatcher_t* dispatcher);
  ~FakeBufferCollectionToken() override = default;

  bool HoldsBinding(zx_koid_t koid);

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem::BufferCollectionToken> request);

  void Duplicate(
      uint32_t rights_attenuation_mask,
      fidl::InterfaceRequest<fuchsia::sysmem::BufferCollectionToken> token_request) override;

  void Sync(SyncCallback callback) override;
  void Close() override;
  void SetDebugClientInfo(std::string name, uint64_t id) override;
  void SetDebugTimeoutLogDeadline(int64_t deadline) override;
  void NotImplemented_(const std::string& name) override;

 private:
  FakeSysmem* owner_;
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::sysmem::BufferCollectionToken> bindings_;

  FakeBufferCollectionToken(const FakeBufferCollectionToken&) = delete;
  FakeBufferCollectionToken(FakeBufferCollectionToken&&) = delete;
  FakeBufferCollectionToken& operator=(const FakeBufferCollectionToken&) = delete;
  FakeBufferCollectionToken& operator=(FakeBufferCollectionToken&&) = delete;
};

class FakeBufferCollectionToken2
    : public fuchsia::sysmem2::testing::BufferCollectionToken_TestBase {
 public:
  FakeBufferCollectionToken2(FakeSysmem* owner, async_dispatcher_t* dispatcher);
  ~FakeBufferCollectionToken2() override = default;

  bool HoldsBinding(zx_koid_t koid);

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollectionToken> request);

  void Duplicate(::fuchsia::sysmem2::BufferCollectionTokenDuplicateRequest request) override;
  void Sync(SyncCallback callback) override;
  void Release() override {}
  void NotImplemented_(const std::string& name) override;
  void handle_unknown_method(uint64_t ordinal, bool method_has_response) override {}

 private:
  FakeSysmem* owner_;
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::sysmem2::BufferCollectionToken> bindings_;

  FakeBufferCollectionToken2(const FakeBufferCollectionToken2&) = delete;
  FakeBufferCollectionToken2(FakeBufferCollectionToken2&&) = delete;
  FakeBufferCollectionToken2& operator=(const FakeBufferCollectionToken2&) = delete;
  FakeBufferCollectionToken2& operator=(FakeBufferCollectionToken2&&) = delete;
};

class FakeBufferCollection : public fuchsia::sysmem::testing::BufferCollection_TestBase {
 public:
  FakeBufferCollection(
      FakeSysmem* owner, uint32_t id,
      std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>> expectations,
      bool dump_expectations, async_dispatcher_t* dispatcher);
  ~FakeBufferCollection() override = default;

  uint32_t id() const { return id_; }

  bool expected() const;

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem::BufferCollection> request) {
    bindings_.AddBinding(this, std::move(request), dispatcher_);
  }

  void AllParticipantsBound();

  void Sync(SyncCallback callback) override;
  void SetConstraints(bool has_constraints,
                      fuchsia::sysmem::BufferCollectionConstraints constraints) override;
  void WaitForBuffersAllocated(WaitForBuffersAllocatedCallback callback) override;
  void Close() override;
  void SetName(uint32_t priority, std::string name) override;
  void SetDebugClientInfo(std::string name, uint64_t id) override;
  void NotImplemented_(const std::string& name) override;

 private:
  void MaybeCompleteAllocation();
  void ClearWaitCallbacks();

  FakeSysmem* owner_;
  uint32_t id_;
  std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>> expectations_;
  bool expected_ = true;
  bool dump_expectations_ = false;
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::sysmem::BufferCollection> bindings_;
  std::list<WaitForBuffersAllocatedCallback> waiter_callbacks_;
  bool all_participants_bound_ = false;
  bool allocation_complete_ = false;

  FakeBufferCollection(const FakeBufferCollection&) = delete;
  FakeBufferCollection(FakeBufferCollection&&) = delete;
  FakeBufferCollection& operator=(const FakeBufferCollection&) = delete;
  FakeBufferCollection& operator=(FakeBufferCollection&&) = delete;
};

class FakeBufferCollection2 : public fuchsia::sysmem2::testing::BufferCollection_TestBase {
 public:
  FakeBufferCollection2(
      FakeSysmem* owner, uint32_t id,
      std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>> expectations,
      bool dump_expectations, async_dispatcher_t* dispatcher);
  ~FakeBufferCollection2() override = default;

  uint32_t id() const { return id_; }

  bool expected() const;

  void Bind(fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollection> request) {
    bindings_.AddBinding(this, std::move(request), dispatcher_);
  }

  void AllParticipantsBound();

  void Sync(SyncCallback callback) override;
  void SetConstraints(::fuchsia::sysmem2::BufferCollectionSetConstraintsRequest request) override;
  void WaitForAllBuffersAllocated(WaitForAllBuffersAllocatedCallback callback) override;
  void Release() override {}
  void SetName(::fuchsia::sysmem2::NodeSetNameRequest request) override {}
  void NotImplemented_(const std::string& name) override;
  void handle_unknown_method(uint64_t ordinal, bool method_has_response) override {}

 private:
  void MaybeCompleteAllocation();
  void ClearWaitCallbacks();

  FakeSysmem* owner_;
  uint32_t id_;
  std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>> expectations_;
  bool expected_ = true;
  bool dump_expectations_ = false;
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::sysmem2::BufferCollection> bindings_;
  std::list<WaitForAllBuffersAllocatedCallback> waiter_callbacks_;
  bool all_participants_bound_ = false;
  bool allocation_complete_ = false;
  // Every participant's constraints, for |AutoAllocate|.
  std::vector<fuchsia::sysmem::BufferCollectionConstraints> received_constraints_;

  // |FakeSysmem::SetAutoAllocate|'s allocation. May destroy |this| (when it fails).
  void AutoAllocate();
  // Answers every waiter with |info|.
  void RespondAllocated(const fuchsia::sysmem::BufferCollectionInfo_2& info);

  FakeBufferCollection2(const FakeBufferCollection2&) = delete;
  FakeBufferCollection2(FakeBufferCollection2&&) = delete;
  FakeBufferCollection2& operator=(const FakeBufferCollection2&) = delete;
  FakeBufferCollection2& operator=(FakeBufferCollection2&&) = delete;
};

}  // namespace test
}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_SYSMEM_H_
