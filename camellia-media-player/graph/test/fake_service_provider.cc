// Copyright 2019 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/graph/test/fake_service_provider.h"

namespace media_player::test {

//////////////////////////////////////////////////////////////////////////////////////////////
// FakeBufferCollection implementation.

FakeBufferCollection::FakeBufferCollection(FakeServiceProvider* owner) : owner_(owner) {
  bindings_.set_empty_set_handler([this]() { owner_->RemoveCollection(this); });
}

FakeBufferCollection::~FakeBufferCollection() {}

void FakeBufferCollection::Bind(
    fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollection> request) {
  bindings_.AddBinding(this, std::move(request));
}

void FakeBufferCollection::SetBufferCollection(
    zx_status_t status, fuchsia::sysmem2::BufferCollectionInfo buffer_collection_info) {
  EXPECT_EQ(ZX_ERR_UNAVAILABLE, buffer_allocation_status_);
  buffer_allocation_status_ = status;
  buffer_collection_info_ = std::move(buffer_collection_info);
  for (auto& wait_callback : wait_callbacks_) {
    fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Result result;
    if (buffer_allocation_status_ == ZX_OK) {
      fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Response response;
      response.set_buffer_collection_info(fidl::Clone(buffer_collection_info_));
      result.set_response(std::move(response));
    } else {
      result.set_err(static_cast<fuchsia::sysmem2::Error>(buffer_allocation_status_));
    }
    wait_callback(std::move(result));
  }
  wait_callbacks_.clear();
}

void FakeBufferCollection::Sync(SyncCallback callback) {
  fuchsia::sysmem2::Node_Sync_Result result;
  fuchsia::sysmem2::Node_Sync_Response response;
  result.set_response(std::move(response));
  callback(std::move(result));
}

void FakeBufferCollection::SetConstraints(
    fuchsia::sysmem2::BufferCollectionSetConstraintsRequest request) {
  if (request.has_constraints()) {
    constraints_.push_back(fidl::Clone(request.constraints()));
  }
}

void FakeBufferCollection::WaitForAllBuffersAllocated(WaitForAllBuffersAllocatedCallback callback) {
  if (buffer_allocation_status_ == ZX_ERR_UNAVAILABLE) {
    wait_callbacks_.push_back(std::move(callback));
    return;
  }

  fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Result result;
  if (buffer_allocation_status_ == ZX_OK) {
    fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Response response;
    response.set_buffer_collection_info(fidl::Clone(buffer_collection_info_));
    result.set_response(std::move(response));
  } else {
    result.set_err(static_cast<fuchsia::sysmem2::Error>(buffer_allocation_status_));
  }
  callback(std::move(result));
}

void FakeBufferCollection::CheckAllBuffersAllocated(CheckAllBuffersAllocatedCallback callback) {
  fuchsia::sysmem2::BufferCollection_CheckAllBuffersAllocated_Result result;
  if (buffer_allocation_status_ == ZX_OK) {
    fuchsia::sysmem2::BufferCollection_CheckAllBuffersAllocated_Response response;
    result.set_response(std::move(response));
  } else {
    result.set_err(static_cast<fuchsia::sysmem2::Error>(buffer_allocation_status_));
  }
  callback(std::move(result));
}

void FakeBufferCollection::NotImplemented_(const std::string& name) { FX_NOTIMPLEMENTED() << name; }

//////////////////////////////////////////////////////////////////////////////////////////////
// FakeBufferCollectionToken implementation.

FakeBufferCollectionToken::FakeBufferCollectionToken(FakeServiceProvider* owner) : owner_(owner) {
  bindings_.set_empty_set_handler([this]() { owner_->RemoveToken(this); });
}

FakeBufferCollectionToken::~FakeBufferCollectionToken() {}

void FakeBufferCollectionToken::Bind(
    fidl::InterfaceRequest<fuchsia::sysmem2::BufferCollectionToken> request) {
  owner_->AddTokenBinding(this, request.channel());
  bindings_.AddBinding(this, std::move(request));
}

void FakeBufferCollectionToken::Duplicate(
    fuchsia::sysmem2::BufferCollectionTokenDuplicateRequest request) {
  if (request.has_token_request()) {
    Bind(std::move(*request.mutable_token_request()));
  }
}

void FakeBufferCollectionToken::Sync(SyncCallback callback) {
  fuchsia::sysmem2::Node_Sync_Result result;
  fuchsia::sysmem2::Node_Sync_Response response;
  result.set_response(std::move(response));
  callback(std::move(result));
}

void FakeBufferCollectionToken::NotImplemented_(const std::string& name) {
  FX_NOTIMPLEMENTED() << name;
}

//////////////////////////////////////////////////////////////////////////////////////////////
// FakeServiceProvider implementation.

FakeBufferCollection* FakeServiceProvider::GetCollectionFromToken(
    fuchsia::sysmem2::BufferCollectionTokenPtr token) {
  EXPECT_TRUE(!!token);
  return FindOrCreateCollectionForToken(token.Unbind().TakeChannel());
}

FakeServiceProvider::~FakeServiceProvider() {}

void FakeServiceProvider::AddTokenBinding(FakeBufferCollectionToken* token,
                                          const zx::channel& channel) {
  zx_info_handle_basic_t info;
  EXPECT_EQ(ZX_OK, channel.get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info), nullptr, nullptr));
  tokens_by_server_koid_.emplace(info.koid, token);
}

void FakeServiceProvider::RemoveToken(FakeBufferCollectionToken* token) {
  EXPECT_EQ(1u, tokens_.erase(token));

  for (auto iter = tokens_by_server_koid_.begin(); iter != tokens_by_server_koid_.end();) {
    if (iter->second == token) {
      iter = tokens_by_server_koid_.erase(iter);
    } else {
      ++iter;
    }
  }
}

void FakeServiceProvider::RemoveCollection(FakeBufferCollection* collection) {
  EXPECT_EQ(1u, collections_.erase(collection));
}

void FakeServiceProvider::ConnectToService(std::string service_path, zx::channel channel) {
  EXPECT_EQ(fuchsia::sysmem2::Allocator::Name_, service_path);
  EXPECT_TRUE(!!channel);
  bindings_.AddBinding(this,
                       fidl::InterfaceRequest<fuchsia::sysmem2::Allocator>(std::move(channel)));
}

void FakeServiceProvider::AllocateSharedCollection(
    fuchsia::sysmem2::AllocatorAllocateSharedCollectionRequest request) {
  if (request.has_token_request()) {
    auto token = std::make_unique<FakeBufferCollectionToken>(this);
    auto token_raw_ptr = token.get();
    tokens_.emplace(token_raw_ptr, std::move(token));
    token_raw_ptr->Bind(std::move(*request.mutable_token_request()));
  }
}

void FakeServiceProvider::BindSharedCollection(
    fuchsia::sysmem2::AllocatorBindSharedCollectionRequest request) {
  if (request.has_token() && request.has_buffer_collection_request()) {
    FindOrCreateCollectionForToken(std::move(*request.mutable_token()).TakeChannel())
        ->Bind(std::move(*request.mutable_buffer_collection_request()));
  }
}

void FakeServiceProvider::ValidateBufferCollectionToken(
    fuchsia::sysmem2::AllocatorValidateBufferCollectionTokenRequest request,
    ValidateBufferCollectionTokenCallback callback) {
  bool exists = false;
  if (request.has_token_server_koid()) {
    exists =
        (tokens_by_server_koid_.find(request.token_server_koid()) != tokens_by_server_koid_.end());
  }
  fuchsia::sysmem2::Allocator_ValidateBufferCollectionToken_Response response;
  response.set_is_known(exists);

  fuchsia::sysmem2::Allocator_ValidateBufferCollectionToken_Result result;
  result.set_response(std::move(response));
  callback(std::move(result));
}

void FakeServiceProvider::NotImplemented_(const std::string& name) { FX_NOTIMPLEMENTED() << name; }

FakeBufferCollection* FakeServiceProvider::FindOrCreateCollectionForToken(
    zx::channel client_channel) {
  zx_info_handle_basic_t info;
  EXPECT_EQ(ZX_OK,
            client_channel.get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info), nullptr, nullptr));
  auto iter = tokens_by_server_koid_.find(info.related_koid);
  EXPECT_NE(tokens_by_server_koid_.end(), iter);

  auto token = iter->second;

  // This connection will be closing when |client_channel| goes out of scope.
  tokens_by_server_koid_.erase(iter);

  // Find/create the collection.
  FakeBufferCollection* collection_raw_ptr;

  auto collection_iter = collections_by_token_.find(token);
  if (collection_iter == collections_by_token_.end()) {
    auto collection = std::make_unique<FakeBufferCollection>(this);
    collection_raw_ptr = collection.get();
    collections_.emplace(collection_raw_ptr, std::move(collection));
    collections_by_token_.emplace(token, collection_raw_ptr);
  } else {
    collection_raw_ptr = collection_iter->second;
  }

  return collection_raw_ptr;
}

}  // namespace media_player::test
