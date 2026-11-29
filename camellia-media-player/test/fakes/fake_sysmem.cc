// Copyright 2026 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/test/fakes/fake_sysmem.h"

#include <fidl/fuchsia.sysmem/cpp/hlcpp_conversion.h>
#include <fidl/fuchsia.sysmem2/cpp/hlcpp_conversion.h>
#include <lib/async/cpp/task.h>
#include <lib/async/default.h>
#include <lib/fidl/cpp/comparison.h>
#include <lib/fidl/cpp/hlcpp_conversion.h>
#include <lib/syslog/cpp/macros.h>
#include <lib/sysmem-version/sysmem-version.h>

#include "lib/async/dispatcher.h"
#include "src/camellia/camellia-media-player/test/fakes/formatting.h"

namespace media_player {
namespace test {

fuchsia::sysmem::BufferCollectionInfo_2 DuplicateBufferCollectionInfo(
    const fuchsia::sysmem::BufferCollectionInfo_2& info) {
  fuchsia::sysmem::BufferCollectionInfo_2 result;
  result.buffer_count = info.buffer_count;
  result.settings = fidl::Clone(info.settings);
  for (size_t i = 0; i < info.buffer_count; ++i) {
    if (info.buffers[i].vmo.is_valid()) {
      zx_status_t status =
          info.buffers[i].vmo.duplicate(ZX_RIGHT_SAME_RIGHTS, &result.buffers[i].vmo);
      FX_CHECK(status == ZX_OK);
    }
    result.buffers[i].vmo_usable_start = info.buffers[i].vmo_usable_start;
  }
  return result;
}

std::list<fuchsia::sysmem::BufferCollectionConstraints> Clone(
    const std::list<fuchsia::sysmem::BufferCollectionConstraints>& value) {
  std::list<fuchsia::sysmem::BufferCollectionConstraints> result;

  for (auto& v : value) {
    result.push_back(fidl::Clone(v));
  }

  return result;
}

std::list<std::unique_ptr<FakeSysmem::Expectations>> Clone(
    const std::list<std::unique_ptr<FakeSysmem::Expectations>>& value) {
  std::list<std::unique_ptr<FakeSysmem::Expectations>> result;

  for (auto& v : value) {
    result.push_back(std::make_unique<FakeSysmem::Expectations>(FakeSysmem::Expectations{
        .constraints_ = Clone(v->constraints_),
        .collection_info_ = DuplicateBufferCollectionInfo(v->collection_info_),
        .fail_allocation_ = v->fail_allocation_}));
  }

  return result;
}

bool ConstraintsMatch(const fuchsia::sysmem::BufferCollectionConstraints& actual,
                      const fuchsia::sysmem::BufferCollectionConstraints& expected) {
  if (actual.usage.cpu != expected.usage.cpu) {
    return false;
  }
  if (actual.usage.vulkan != expected.usage.vulkan) {
    return false;
  }
  if (actual.usage.display != expected.usage.display) {
    return false;
  }
  if (actual.usage.video != expected.usage.video) {
    return false;
  }

  if (expected.min_buffer_count != 0 && actual.min_buffer_count != expected.min_buffer_count) {
    return false;
  }
  if (expected.min_buffer_count_for_camping != 0 &&
      actual.min_buffer_count_for_camping != expected.min_buffer_count_for_camping) {
    return false;
  }

  if (expected.has_buffer_memory_constraints) {
    if (!actual.has_buffer_memory_constraints) {
      return false;
    }
    if (expected.buffer_memory_constraints.min_size_bytes != 0 &&
        actual.buffer_memory_constraints.min_size_bytes !=
            expected.buffer_memory_constraints.min_size_bytes) {
      return false;
    }
    if (actual.buffer_memory_constraints.ram_domain_supported !=
        expected.buffer_memory_constraints.ram_domain_supported) {
      return false;
    }
  }

  if (expected.image_format_constraints_count != 0) {
    if (actual.image_format_constraints_count != expected.image_format_constraints_count) {
      return false;
    }
    for (size_t i = 0; i < expected.image_format_constraints_count; ++i) {
      auto& act_img = actual.image_format_constraints[i];
      auto& exp_img = expected.image_format_constraints[i];

      if (act_img.pixel_format.type != exp_img.pixel_format.type) {
        return false;
      }
      if (exp_img.color_spaces_count != 0) {
        if (act_img.color_spaces_count != exp_img.color_spaces_count) {
          return false;
        }
        for (size_t j = 0; j < exp_img.color_spaces_count; ++j) {
          if (act_img.color_space[j].type != exp_img.color_space[j].type) {
            return false;
          }
        }
      }
      if (exp_img.required_min_coded_width != 0 &&
          act_img.required_min_coded_width != exp_img.required_min_coded_width) {
        return false;
      }
      if (exp_img.required_max_coded_width != 0 &&
          act_img.required_max_coded_width != exp_img.required_max_coded_width) {
        return false;
      }
      if (exp_img.required_min_coded_height != 0 &&
          act_img.required_min_coded_height != exp_img.required_min_coded_height) {
        return false;
      }
      if (exp_img.required_max_coded_height != 0 &&
          act_img.required_max_coded_height != exp_img.required_max_coded_height) {
        return false;
      }
    }
  }

  return true;
}

bool FakeSysmem::expected() const {
  if (!expectations_.has_value()) {
    return true;
  }

  if (!expected_) {
    return false;
  }

  for (auto& pair : collections_by_token_) {
    if (!pair.second->expected()) {
      return false;
    }
  }

  for (auto& pair : collections_by_token2_) {
    if (pair.second->collection && !pair.second->collection->expected()) {
      return false;
    }
  }

  return true;
}

void FakeSysmem::RemoveToken(FakeBufferCollectionToken* token) {
  auto count = tokens_.erase(token);
  FX_CHECK(count == 1);
  auto iter = collections_by_token_.find(token);
  if (iter != collections_by_token_.end()) {
    auto collection = std::move(iter->second);
    collection->AllParticipantsBound();

    // Move the collection from |collections_by_token_| to |bound_collections_|, so
    // we don't identify it with a new token with the same address as |token|.
    collections_by_token_.erase(iter);
    auto raw_collection = collection.get();
    bound_collections_.emplace(raw_collection, std::move(collection));
  }
}

void FakeSysmem::RemoveCollection(FakeBufferCollection* collection) {
  auto count = bound_collections_.erase(collection);
  if (count == 1) {
    return;
  }

  for (auto iter = collections_by_token_.begin(); iter != collections_by_token_.end(); ++iter) {
    if (iter->second.get() == collection) {
      collections_by_token_.erase(iter);
      return;
    }
  }

  FX_CHECK(false) << "RemoveCollection called for unrecognized collection";
}

void FakeSysmem::RemoveToken2(FakeBufferCollectionToken2* token) {
  FX_LOGS(ERROR) << "RemoveToken2 called for token " << token;
  auto iter = collections_by_token2_.find(token);
  if (iter != collections_by_token2_.end()) {
    auto context = iter->second;
    collections_by_token2_.erase(iter);

    context->active_tokens.erase(token);
    if (context->active_tokens.empty()) {
      FX_LOGS(ERROR) << "All participants bound for collection";
      if (context->collection) {
        context->collection->AllParticipantsBound();
        auto raw_collection = context->collection.get();
        bound_collections2_.emplace(raw_collection, std::move(context->collection));
      }
    }
  }

  auto count = tokens2_.erase(token);
  FX_CHECK(count == 1);
}

void FakeSysmem::RemoveCollection2(FakeBufferCollection2* collection) {
  auto count = bound_collections2_.erase(collection);
  if (count == 1) {
    return;
  }

  for (auto iter = collections_by_token2_.begin(); iter != collections_by_token2_.end(); ++iter) {
    if (iter->second->collection.get() == collection) {
      collections_by_token2_.erase(iter);
      return;
    }
  }

  FX_CHECK(false) << "RemoveCollection2 called for unrecognized collection";
}

void FakeSysmem::AddToken2(std::unique_ptr<FakeBufferCollectionToken2> token,
                           FakeBufferCollectionToken2* parent) {
  auto raw_token = token.get();
  tokens2_.emplace(raw_token, std::move(token));

  auto iter = collections_by_token2_.find(parent);
  FX_CHECK(iter != collections_by_token2_.end());
  auto context = iter->second;
  context->active_tokens.insert(raw_token);
  collections_by_token2_.emplace(raw_token, context);
}

void FakeSysmem::AllocateSharedCollection(
    fidl::InterfaceRequest<fuchsia::sysmem::BufferCollectionToken> token_request) {
  auto token = std::make_unique<FakeBufferCollectionToken>(this, dispatcher_);
  token->Bind(std::move(token_request));
  auto raw_token_ptr = token.get();
  tokens_.emplace(raw_token_ptr, std::move(token));
}

void FakeSysmem::BindSharedCollection(
    fidl::InterfaceHandle<fuchsia::sysmem::BufferCollectionToken> token,
    fidl::InterfaceRequest<fuchsia::sysmem::BufferCollection> buffer_collection_request) {
  zx_info_handle_basic_t info;
  auto status =
      token.channel().get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info), nullptr, nullptr);
  FX_CHECK(status == ZX_OK);

  for (auto& pair : tokens_) {
    if (pair.first->HoldsBinding(info.related_koid)) {
      auto iter = collections_by_token_.find(pair.first);
      if (iter == collections_by_token_.end()) {
        std::unique_ptr<FakeBufferCollection> collection;
        if (expectations_.has_value()) {
          if (expectations_.value().empty()) {
            FX_LOGS(ERROR) << "Unexpected call to BindSharedCollection, request dropped.";
            expected_ = false;
            return;
          }

          collection = std::make_unique<FakeBufferCollection>(this, next_collection_id_++,
                                                              Clone(expectations_.value()),
                                                              dump_expectations_, dispatcher_);
        } else {
          collection = std::make_unique<FakeBufferCollection>(
              this, next_collection_id_++,
              std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>>(),
              dump_expectations_, dispatcher_);
        }

        collection->Bind(std::move(buffer_collection_request));
        collections_by_token_.emplace(pair.first, std::move(collection));
      } else {
        iter->second->Bind(std::move(buffer_collection_request));
      }

      return;
    }
  }

  FX_CHECK(false) << "BindSharedCollection: token not recognized";
}

void FakeSysmem::AllocateSharedCollection(
    ::fuchsia::sysmem2::AllocatorAllocateSharedCollectionRequest request) {
  FX_LOGS(ERROR) << "AllocateSharedCollection v2";
  auto token = std::make_unique<FakeBufferCollectionToken2>(this, dispatcher_);
  token->Bind(std::move(*request.mutable_token_request()));
  auto raw_token_ptr = token.get();
  tokens2_.emplace(raw_token_ptr, std::move(token));

  auto context = std::make_shared<CollectionContext2>();
  context->active_tokens.insert(raw_token_ptr);
  collections_by_token2_.emplace(raw_token_ptr, std::move(context));
}

void FakeSysmem::BindSharedCollection(
    ::fuchsia::sysmem2::AllocatorBindSharedCollectionRequest request) {
  zx_info_handle_basic_t info;
  auto status = request.token().channel().get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info),
                                                   nullptr, nullptr);
  FX_CHECK(status == ZX_OK);
  FX_LOGS(ERROR) << "BindSharedCollection v2: koid=" << info.koid
                 << ", related_koid=" << info.related_koid
                 << ", tokens2_.size()=" << tokens2_.size();
  for (auto& pair : tokens2_) {
    if (pair.first->HoldsBinding(info.related_koid)) {
      auto iter = collections_by_token2_.find(pair.first);
      FX_CHECK(iter != collections_by_token2_.end());
      auto context = iter->second;

      if (!context->collection) {
        if (expectations_.has_value()) {
          if (expectations_.value().empty()) {
            FX_LOGS(ERROR) << "Unexpected call to BindSharedCollection, request dropped.";
            expected_ = false;
            return;
          }

          context->collection = std::make_unique<FakeBufferCollection2>(
              this, next_collection_id_++, Clone(expectations_.value()), dump_expectations_,
              dispatcher_);
        } else {
          context->collection = std::make_unique<FakeBufferCollection2>(
              this, next_collection_id_++,
              std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>>(),
              dump_expectations_, dispatcher_);
        }
      }

      context->collection->Bind(std::move(*request.mutable_buffer_collection_request()));
      return;
    }
  }

  FX_CHECK(false) << "BindSharedCollection: token not recognized";
}

void FakeSysmem::NotImplemented_(const std::string& name) { FX_NOTIMPLEMENTED() << name; }
void FakeSysmem::handle_unknown_method(uint64_t ordinal, bool method_has_response) {
  FX_LOGS(WARNING) << "FakeSysmem::handle_unknown_method: ordinal " << ordinal;
}

////////////////////////////////////////////////////////////////////////////////
// FakeBufferCollectionToken implementation.

FakeBufferCollectionToken::FakeBufferCollectionToken(FakeSysmem* owner,
                                                     async_dispatcher_t* dispatcher)
    : owner_(owner), dispatcher_(dispatcher) {
  bindings_.set_empty_set_handler([this]() {
    bindings_.set_empty_set_handler(nullptr);
    owner_->RemoveToken(this);
  });
}

bool FakeBufferCollectionToken::HoldsBinding(zx_koid_t koid) {
  for (auto& binding : bindings_.bindings()) {
    zx_info_handle_basic_t info;
    auto status =
        binding->channel().get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info), nullptr, nullptr);
    FX_CHECK(status == ZX_OK);
    if (info.koid == koid) {
      return true;
    }
  }

  return false;
}

void FakeBufferCollectionToken::Bind(
    fidl::InterfaceRequest<fuchsia::sysmem::BufferCollectionToken> request) {
  bindings_.AddBinding(this, std::move(request), dispatcher_);
}

void FakeBufferCollectionToken::Duplicate(
    uint32_t rights_attenuation_mask,
    fidl::InterfaceRequest<fuchsia::sysmem::BufferCollectionToken> token_request) {
  Bind(std::move(token_request));
}

void FakeBufferCollectionToken::Sync(SyncCallback callback) { callback(); }

void FakeBufferCollectionToken::Close() {}

void FakeBufferCollectionToken::SetDebugClientInfo(std::string name, uint64_t id) {}

void FakeBufferCollectionToken::SetDebugTimeoutLogDeadline(int64_t deadline) {}

void FakeBufferCollectionToken::NotImplemented_(const std::string& name) {
  FX_NOTIMPLEMENTED() << name;
}

////////////////////////////////////////////////////////////////////////////////
// FakeBufferCollectionToken2 implementation.

FakeBufferCollectionToken2::FakeBufferCollectionToken2(FakeSysmem* owner,
                                                       async_dispatcher_t* dispatcher)
    : owner_(owner), dispatcher_(dispatcher) {
  bindings_.set_empty_set_handler([this]() {
    bindings_.set_empty_set_handler(nullptr);
    owner_->RemoveToken2(this);
  });
}

bool FakeBufferCollectionToken2::HoldsBinding(zx_koid_t koid) {
  FX_LOGS(ERROR) << "HoldsBinding checking koid=" << koid << " across "
                 << bindings_.bindings().size() << " bindings:";
  for (auto& binding : bindings_.bindings()) {
    zx_info_handle_basic_t info;
    auto status =
        binding->channel().get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info), nullptr, nullptr);
    FX_CHECK(status == ZX_OK);
    FX_LOGS(ERROR) << "  token binding koid=" << info.koid
                   << ", related_koid=" << info.related_koid;
    if (info.koid == koid) {
      return true;
    }
  }

  return false;
}

void FakeBufferCollectionToken2::Bind(
    fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollectionToken> request) {
  bindings_.AddBinding(this, std::move(request), dispatcher_);
}

void FakeBufferCollectionToken2::Duplicate(
    ::fuchsia::sysmem2::BufferCollectionTokenDuplicateRequest request) {
  FX_LOGS(ERROR) << "Duplicate v2 called on token";
  if (request.has_token_request()) {
    auto token = std::make_unique<FakeBufferCollectionToken2>(owner_, dispatcher_);
    token->Bind(std::move(*request.mutable_token_request()));
    owner_->AddToken2(std::move(token), this);
  }
}

void FakeBufferCollectionToken2::Sync(SyncCallback callback) {
  FX_LOGS(ERROR) << "Sync v2 called on token";
  fuchsia::sysmem2::Node_Sync_Response response;
  fuchsia::sysmem2::Node_Sync_Result result;
  result.set_response(std::move(response));
  callback(std::move(result));
}

void FakeBufferCollectionToken2::NotImplemented_(const std::string& name) {
  FX_NOTIMPLEMENTED() << name;
}

////////////////////////////////////////////////////////////////////////////////
// FakeBufferCollection implementation.

FakeBufferCollection::FakeBufferCollection(
    FakeSysmem* owner, uint32_t id,
    std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>> expectations,
    bool dump_expectations, async_dispatcher_t* dispatcher)
    : owner_(owner),
      id_(id),
      expectations_(std::move(expectations)),
      dump_expectations_(dump_expectations),
      dispatcher_(dispatcher) {
  bindings_.set_empty_set_handler([this]() {
    bindings_.set_empty_set_handler(nullptr);
    owner_->RemoveCollection(this);
  });
}

bool FakeBufferCollection::expected() const { return expected_; }

void FakeBufferCollection::AllParticipantsBound() {
  all_participants_bound_ = true;
  MaybeCompleteAllocation();
}

void FakeBufferCollection::Sync(SyncCallback callback) { callback(); }

void FakeBufferCollection::SetConstraints(
    bool has_constraints, fuchsia::sysmem::BufferCollectionConstraints constraints) {
  if (allocation_complete_) {
    FX_LOGS(ERROR) << "SetConstraints: called after allocation complete, id " << id_
                   << ", constraints " << constraints;
    expected_ = false;
    return;
  }

  if (dump_expectations_) {
    std::cerr << "// collection " << id_ << "\n";
    std::cerr << constraints << "\n";
  }

  if (!expectations_.has_value() || expectations_.value().empty()) {
    return;
  }

  auto iter = expectations_.value().begin();
  while (iter != expectations_.value().end()) {
    auto& e = *iter;

    bool found = false;
    for (auto i = e->constraints_.begin(); i != e->constraints_.end(); ++i) {
      if (fidl::Equals(constraints, *i)) {
        e->constraints_.erase(i);
        found = true;
        break;
      }
    }

    if (found) {
      ++iter;
    } else {
      iter = expectations_.value().erase(iter);
    }
  }

  if (expectations_.value().empty()) {
    FX_LOGS(ERROR) << "No expectations match constraints " << constraints;
    expected_ = false;
  }
}

void FakeBufferCollection::WaitForBuffersAllocated(WaitForBuffersAllocatedCallback callback) {
  waiter_callbacks_.push_back(std::move(callback));
  MaybeCompleteAllocation();
}

void FakeBufferCollection::Close() {}

void FakeBufferCollection::SetName(uint32_t priority, std::string name) {}

void FakeBufferCollection::SetDebugClientInfo(std::string name, uint64_t id) {}

void FakeBufferCollection::NotImplemented_(const std::string& name) { FX_NOTIMPLEMENTED() << name; }

void FakeBufferCollection::MaybeCompleteAllocation() {
  if (!all_participants_bound_ || waiter_callbacks_.size() != bindings_.size()) {
    return;
  }

  if (!expectations_.has_value()) {
    FX_LOGS(ERROR) << "Lacking expectations required to answer WaitForBuffersAllocated";
    ClearWaitCallbacks();
    return;
  }

  // Remove expectations that still have unmatched constraints.
  auto iter = expectations_.value().begin();
  while (iter != expectations_.value().end()) {
    if ((*iter)->constraints_.empty()) {
      ++iter;
    } else {
      iter = expectations_.value().erase(iter);
    }
  }

  // Make sure only one expectation qualifies.
  if (expectations_.value().size() != 1) {
    FX_LOGS(ERROR) << expectations_.value().size()
                   << " expectations have survived to answer WaitForBuffersAllocated";
    ClearWaitCallbacks();
    return;
  }

  auto& e = *expectations_.value().front();

  allocation_complete_ = true;

  while (!waiter_callbacks_.empty()) {
    waiter_callbacks_.back()(ZX_OK, DuplicateBufferCollectionInfo(e.collection_info_));
    waiter_callbacks_.pop_back();
  }
}

void FakeBufferCollection::ClearWaitCallbacks() {
  while (!waiter_callbacks_.empty()) {
    waiter_callbacks_.pop_back();
  }
}

////////////////////////////////////////////////////////////////////////////////
// FakeBufferCollection2 implementation.

FakeBufferCollection2::FakeBufferCollection2(
    FakeSysmem* owner, uint32_t id,
    std::optional<std::list<std::unique_ptr<FakeSysmem::Expectations>>> expectations,
    bool dump_expectations, async_dispatcher_t* dispatcher)
    : owner_(owner),
      id_(id),
      expectations_(std::move(expectations)),
      dump_expectations_(dump_expectations),
      dispatcher_(dispatcher) {
  bindings_.set_empty_set_handler([this]() {
    bindings_.set_empty_set_handler(nullptr);
    owner_->RemoveCollection2(this);
  });
}

bool FakeBufferCollection2::expected() const { return expected_; }

void FakeBufferCollection2::AllParticipantsBound() {
  all_participants_bound_ = true;
  MaybeCompleteAllocation();
}

void FakeBufferCollection2::Sync(SyncCallback callback) {
  fuchsia::sysmem2::Node_Sync_Response response;
  fuchsia::sysmem2::Node_Sync_Result result;
  result.set_response(std::move(response));
  callback(std::move(result));
}

void FakeBufferCollection2::SetConstraints(
    ::fuchsia::sysmem2::BufferCollectionSetConstraintsRequest request) {
  FX_LOGS(ERROR) << "SetConstraints v2: id=" << id_;
  if (allocation_complete_) {
    FX_LOGS(ERROR) << "SetConstraints: called after allocation complete, id " << id_;
    expected_ = false;
    return;
  }

  if (!request.has_constraints()) {
    return;
  }

  auto natural_v2 = fidl::HLCPPToNatural(fidl::Clone(request.constraints()));
  auto v1_result = sysmem::V1CopyFromV2BufferCollectionConstraints(natural_v2);
  if (v1_result.is_error()) {
    FX_LOGS(ERROR) << "Failed to convert v2 constraints to v1";
    expected_ = false;
    return;
  }

  auto& opt_v1 = v1_result.value();
  if (!opt_v1.has_value()) {
    FX_LOGS(ERROR) << "Converted v1 constraints is empty";
    expected_ = false;
    return;
  }

  fuchsia::sysmem::BufferCollectionConstraints constraints_v1 =
      fidl::NaturalToHLCPP(std::move(opt_v1.value()));

  if (dump_expectations_) {
    std::cerr << "// collection " << id_ << "\n";
    std::cerr << constraints_v1 << "\n";
  }

  received_constraints_.push_back(fidl::Clone(constraints_v1));

  if (!expectations_.has_value() || expectations_.value().empty()) {
    return;
  }

  auto iter = expectations_.value().begin();
  while (iter != expectations_.value().end()) {
    auto& e = *iter;

    bool found = false;
    for (auto i = e->constraints_.begin(); i != e->constraints_.end(); ++i) {
      if (ConstraintsMatch(constraints_v1, *i)) {
        e->constraints_.erase(i);
        found = true;
        break;
      } else {
        std::cerr << "--- CONSTRAINT MISMATCH ---" << std::endl;
        std::cerr << "EXPECTED:" << std::endl << *i << std::endl;
        std::cerr << "ACTUAL:" << std::endl << constraints_v1 << std::endl;
        std::cerr << "---------------------------" << std::endl;
      }
    }

    if (found) {
      ++iter;
    } else {
      iter = expectations_.value().erase(iter);
    }
  }

  if (expectations_.value().empty()) {
    FX_LOGS(ERROR) << "No expectations match constraints " << constraints_v1;
    expected_ = false;
  }
}

void FakeBufferCollection2::WaitForAllBuffersAllocated(
    WaitForAllBuffersAllocatedCallback callback) {
  waiter_callbacks_.push_back(std::move(callback));
  MaybeCompleteAllocation();
}

void FakeBufferCollection2::NotImplemented_(const std::string& name) {
  FX_NOTIMPLEMENTED() << name;
}

void FakeBufferCollection2::MaybeCompleteAllocation() {
  FX_LOGS(ERROR) << "MaybeCompleteAllocation: id=" << id_
                 << ", all_participants_bound=" << all_participants_bound_
                 << ", waiter_callbacks=" << waiter_callbacks_.size()
                 << ", bindings=" << bindings_.size();
  if (!all_participants_bound_ || waiter_callbacks_.size() != bindings_.size()) {
    return;
  }

  if (!expectations_.has_value() && owner_->auto_allocate()) {
    AutoAllocate();
    return;
  }

  if (!expectations_.has_value()) {
    FX_LOGS(ERROR) << "Lacking expectations required to answer WaitForAllBuffersAllocated";
    ClearWaitCallbacks();
    return;
  }

  // Remove expectations that still have unmatched constraints.
  auto iter = expectations_.value().begin();
  while (iter != expectations_.value().end()) {
    if ((*iter)->constraints_.empty()) {
      ++iter;
    } else {
      iter = expectations_.value().erase(iter);
    }
  }

  if (expectations_.value().size() != 1) {
    FX_LOGS(ERROR) << expectations_.value().size()
                   << " expectations have survived to answer WaitForAllBuffersAllocated";
    ClearWaitCallbacks();
    return;
  }

  auto& e = *expectations_.value().front();

  allocation_complete_ = true;

  if (e.fail_allocation_) {
    // Like real sysmem: a failed allocation answers no waiter; it closes every participant's
    // channel with the epitaph ZX_ERR_INTERNAL.
    ClearWaitCallbacks();
    bindings_.CloseAll(ZX_ERR_INTERNAL);  // May destroy |this| via the empty-set handler.
    return;
  }

  RespondAllocated(e.collection_info_);
}

void FakeBufferCollection2::AutoAllocate() {
  allocation_complete_ = true;

  uint32_t camping = 0;
  uint32_t size = 0;
  const fuchsia::sysmem::ImageFormatConstraints* image = nullptr;
  for (const auto& constraints : received_constraints_) {
    camping += constraints.min_buffer_count_for_camping;
    if (constraints.has_buffer_memory_constraints) {
      size = std::max(size, constraints.buffer_memory_constraints.min_size_bytes);
    }
    if (!image && constraints.image_format_constraints_count != 0) {
      image = &constraints.image_format_constraints[0];
    }
  }

  const auto& reject = owner_->auto_reject_pixel_format();
  if (image && reject && image->pixel_format.type == *reject) {
    // Like real sysmem: no waiter is answered and every channel closes with ZX_ERR_INTERNAL.
    ClearWaitCallbacks();
    bindings_.CloseAll(ZX_ERR_INTERNAL);  // May destroy |this| via the empty-set handler.
    return;
  }

  fuchsia::sysmem::BufferCollectionInfo_2 info;
  info.buffer_count =
      std::min<uint32_t>(camping + 2, fuchsia::sysmem::MAX_COUNT_BUFFER_COLLECTION_INFO_BUFFERS);
  info.settings.buffer_settings.size_bytes = size;
  info.settings.buffer_settings.coherency_domain = fuchsia::sysmem::CoherencyDomain::RAM;
  info.settings.buffer_settings.heap = fuchsia::sysmem::HeapType::SYSTEM_RAM;
  if (image) {
    info.settings.has_image_format_constraints = true;
    auto& settings_image = info.settings.image_format_constraints;
    settings_image = *image;
    settings_image.max_coded_width = 16384;
    settings_image.max_coded_height = 16384;
    settings_image.max_bytes_per_row = 0xffffffff;
    settings_image.coded_width_divisor = std::max(settings_image.coded_width_divisor, 1u);
    settings_image.coded_height_divisor = std::max(settings_image.coded_height_divisor, 1u);
    settings_image.bytes_per_row_divisor = std::max(settings_image.bytes_per_row_divisor, 1u);
    settings_image.start_offset_divisor = std::max(settings_image.start_offset_divisor, 1u);
  }
  for (uint32_t i = 0; i < info.buffer_count; ++i) {
    zx_status_t status = zx::vmo::create(size, 0, &info.buffers[i].vmo);
    FX_CHECK(status == ZX_OK);
  }

  RespondAllocated(info);
}

void FakeBufferCollection2::RespondAllocated(const fuchsia::sysmem::BufferCollectionInfo_2& info) {
  while (!waiter_callbacks_.empty()) {
    fuchsia::sysmem::BufferCollectionInfo_2 dup_info = DuplicateBufferCollectionInfo(info);
    auto natural_v1 = fidl::HLCPPToNatural(std::move(dup_info));
    auto v2_result = sysmem::V2MoveFromV1BufferCollectionInfo(std::move(natural_v1));
    if (v2_result.is_error()) {
      FX_LOGS(ERROR) << "Failed to convert v1 collection info to v2";
      ClearWaitCallbacks();
      return;
    }
    fuchsia::sysmem2::BufferCollectionInfo info_v2 =
        fidl::NaturalToHLCPP(std::move(v2_result.value()));

    fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Response response;
    response.set_buffer_collection_info(std::move(info_v2));

    fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Result result;
    result.set_response(std::move(response));

    waiter_callbacks_.back()(std::move(result));
    waiter_callbacks_.pop_back();
  }
}

void FakeBufferCollection2::ClearWaitCallbacks() {
  while (!waiter_callbacks_.empty()) {
    waiter_callbacks_.pop_back();
  }
}

}  // namespace test
}  // namespace media_player
