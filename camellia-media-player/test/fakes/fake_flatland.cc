// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/test/fakes/fake_flatland.h"

#include <lib/async/cpp/task.h>
#include <lib/syslog/cpp/macros.h>
#include <lib/zx/clock.h>
#include <zircon/status.h>

#include <iomanip>
#include <iostream>

namespace media_player {
namespace test {
namespace {

std::optional<zx_info_handle_basic_t> HandleInfo(const zx::object_base& handle) {
  zx_info_handle_basic_t info;
  zx_status_t status = handle.get_info(ZX_INFO_HANDLE_BASIC, &info, sizeof(info), nullptr, nullptr);
  if (status != ZX_OK) {
    FX_PLOGS(ERROR, status) << "get_info(ZX_INFO_HANDLE_BASIC) failed";
    return std::nullopt;
  }
  return info;
}

uint32_t BytesPerPixelPlane0(fuchsia::images2::PixelFormat pixel_format) {
  switch (pixel_format) {
    case fuchsia::images2::PixelFormat::B8G8R8A8:
    case fuchsia::images2::PixelFormat::R8G8B8A8:
      return 4;
    case fuchsia::images2::PixelFormat::NV12:
    case fuchsia::images2::PixelFormat::I420:
    case fuchsia::images2::PixelFormat::YV12:
      return 1;
    default:
      return 0;
  }
}

}  // namespace

////////////////////////////////////////////////////////////////////////////////
// FakeFlatlandAllocator implementation.

void FakeFlatlandAllocator::OnStart() {
  outgoing()->AddPublicService(bindings_.GetHandler(this, dispatcher_));
}

void FakeFlatlandAllocator::NotImplemented_(const std::string& name) {
  FX_LOGS(ERROR) << "FakeFlatlandAllocator: unexpected call to " << name;
}

const FakeFlatlandAllocator::Collection* FakeFlatlandAllocator::FindCollection(
    const zx::eventpair& import_token) const {
  auto info = HandleInfo(import_token);
  if (!info) {
    return nullptr;
  }
  auto iter = collections_by_export_koid_.find(info->related_koid);
  return iter == collections_by_export_koid_.end() ? nullptr : iter->second.get();
}

void FakeFlatlandAllocator::RegisterBufferCollection(
    fuchsia::ui::composition::RegisterBufferCollectionArgs args,
    RegisterBufferCollectionCallback callback) {
  auto fail = [&callback](const char* why) {
    FX_LOGS(ERROR) << "FakeFlatlandAllocator::RegisterBufferCollection: " << why;
    callback(fuchsia::ui::composition::Allocator_RegisterBufferCollection_Result::WithErr(
        fuchsia::ui::composition::RegisterBufferCollectionError::BAD_OPERATION));
  };

  if (!args.has_export_token() || !args.has_buffer_collection_token2()) {
    fail("missing export_token or buffer_collection_token2");
    return;
  }

  auto export_info = HandleInfo(args.export_token().value);
  if (!export_info) {
    fail("bad export token");
    return;
  }

  if (!sysmem_allocator_) {
    zx_status_t status = svc().Connect(sysmem_allocator_.NewRequest(dispatcher_));
    if (status != ZX_OK) {
      fail("could not connect to fuchsia.sysmem2.Allocator");
      return;
    }
  }

  auto collection = std::make_unique<Collection>();
  Collection* raw = collection.get();

  fuchsia::sysmem2::AllocatorBindSharedCollectionRequest bind_request;
  bind_request.set_token(std::move(*args.mutable_buffer_collection_token2()));
  bind_request.set_buffer_collection_request(raw->collection.NewRequest(dispatcher_));
  sysmem_allocator_->BindSharedCollection(std::move(bind_request));

  fuchsia::sysmem2::BufferCollectionConstraints constraints;
  constraints.mutable_usage()->set_cpu(fuchsia::sysmem2::CPU_USAGE_READ |
                                       fuchsia::sysmem2::CPU_USAGE_READ_OFTEN);
  constraints.mutable_buffer_memory_constraints()->set_ram_domain_supported(true);
  fuchsia::sysmem2::BufferCollectionSetConstraintsRequest set_constraints_request;
  set_constraints_request.set_constraints(std::move(constraints));
  raw->collection->SetConstraints(std::move(set_constraints_request));

  raw->collection->WaitForAllBuffersAllocated(
      [raw](fuchsia::sysmem2::BufferCollection_WaitForAllBuffersAllocated_Result result) {
        if (!result.is_response()) {
          FX_LOGS(ERROR) << "FakeFlatlandAllocator: buffer allocation failed";
          return;
        }
        auto& info = *result.response().mutable_buffer_collection_info();
        raw->buffers.resize(info.buffers().size());
        for (size_t i = 0; i < info.buffers().size(); ++i) {
          const zx::vmo& vmo = info.buffers()[i].vmo();
          uint64_t size;
          zx_status_t status = vmo.get_size(&size);
          if (status == ZX_OK) {
            status = raw->buffers[i].Map(vmo, 0, size, ZX_VM_PERM_READ);
          }
          if (status != ZX_OK) {
            FX_PLOGS(ERROR, status) << "FakeFlatlandAllocator: could not map buffer " << i;
            return;
          }
        }
        raw->settings = std::move(*info.mutable_settings());
        raw->ready = true;
      });

  collections_by_export_koid_.emplace(export_info->koid, std::move(collection));

  callback(fuchsia::ui::composition::Allocator_RegisterBufferCollection_Result::WithResponse({}));
}

////////////////////////////////////////////////////////////////////////////////
// FakeParentViewportWatcher implementation.

void FakeParentViewportWatcher::GetLayout(GetLayoutCallback callback) {
  if (first_layout_sent_) {
    pending_layout_callback_ = std::move(callback);
    return;
  }
  fuchsia::ui::composition::LayoutInfo info;
  info.set_logical_size({1024, 768});
  info.set_device_pixel_ratio({1.0f, 1.0f});
  callback(std::move(info));
  first_layout_sent_ = true;
}

void FakeParentViewportWatcher::GetStatus(GetStatusCallback callback) {
  if (first_status_sent_) {
    pending_status_callback_ = std::move(callback);
    return;
  }
  callback(fuchsia::ui::composition::ParentViewportStatus::CONNECTED_TO_DISPLAY);
  first_status_sent_ = true;
}

////////////////////////////////////////////////////////////////////////////////
// FakeFlatland implementation.

FakeFlatland::FakeFlatland(async_dispatcher_t* dispatcher, FakeFlatlandAllocator* allocator)
    : dispatcher_(dispatcher), allocator_(allocator) {
  FX_CHECK(allocator_);
}

FakeFlatland::~FakeFlatland() {
  // Hand back everything still queued, so the player is never left waiting on a fence.
  for (auto& present : queue_) {
    for (auto& fence : present.release_fences) {
      fence.signal(0, ZX_EVENT_SIGNALED);
    }
  }
}

void FakeFlatland::OnStart() {
  outgoing()->AddPublicService(bindings_.GetHandler(this, dispatcher_));
}

void FakeFlatland::SetExpectations(const ExpectedFormat& format,
                                   std::vector<PacketInfo> expected_packets_info) {
  expected_format_ = format;
  expected_packets_info_ = std::move(expected_packets_info);
  next_expected_packet_ = 0;
}

bool FakeFlatland::expected() const {
  if (!expected_) {
    return false;
  }
  if (next_expected_packet_ != expected_packets_info_.size()) {
    FX_LOGS(ERROR) << "FakeFlatland: " << next_expected_packet_ << " frames presented, "
                   << expected_packets_info_.size() << " expected";
    return false;
  }
  return true;
}

void FakeFlatland::CreateView2(
    fuchsia::ui::views::ViewCreationToken token,
    fuchsia::ui::views::ViewIdentityOnCreation view_identity,
    fuchsia::ui::composition::ViewBoundProtocols protocols,
    fidl::InterfaceRequest<fuchsia::ui::composition::ParentViewportWatcher>
        parent_viewport_watcher) {
  auto watcher = std::make_unique<FakeParentViewportWatcher>();
  watcher->Bind(std::move(parent_viewport_watcher), dispatcher_);
  parent_viewport_watchers_.push_back(std::move(watcher));
}

void FakeFlatland::CreateImage(fuchsia::ui::composition::ContentId image_id,
                               fuchsia::ui::composition::BufferCollectionImportToken import_token,
                               uint32_t vmo_index,
                               fuchsia::ui::composition::ImageProperties properties) {
  if (!properties.has_size()) {
    FX_LOGS(ERROR) << "CreateImage: image " << image_id.value << " has no size";
    expected_ = false;
    return;
  }
  auto [iter, inserted] =
      images_.emplace(image_id.value, Image{.import_token = std::move(import_token.value),
                                            .vmo_index = vmo_index,
                                            .size = properties.size()});
  if (!inserted) {
    FX_LOGS(ERROR) << "CreateImage: image " << image_id.value << " already exists";
    expected_ = false;
  }
}

void FakeFlatland::SetImageSampleRegion(fuchsia::ui::composition::ContentId image_id,
                                        fuchsia::math::RectF rect) {
  auto iter = images_.find(image_id.value);
  if (iter == images_.end()) {
    FX_LOGS(ERROR) << "SetImageSampleRegion: unknown image " << image_id.value;
    expected_ = false;
    return;
  }
  iter->second.sample_region = rect;
}

void FakeFlatland::ReleaseImage(fuchsia::ui::composition::ContentId image_id) {
  // Like Flatland, an image that is still on screen stays usable until it is replaced; the fake
  // only needs the id to stop resolving.
  if (images_.erase(image_id.value) != 1) {
    FX_LOGS(ERROR) << "ReleaseImage: unknown image " << image_id.value;
    expected_ = false;
  }
}

void FakeFlatland::SetImageDestinationSize(fuchsia::ui::composition::ContentId image_id,
                                           fuchsia::math::SizeU size) {
  auto iter = images_.find(image_id.value);
  if (iter == images_.end()) {
    FX_LOGS(ERROR) << "SetImageDestinationSize: unknown image " << image_id.value;
    expected_ = false;
    return;
  }
  iter->second.destination_size = size;
}

void FakeFlatland::SetTranslation(fuchsia::ui::composition::TransformId transform_id,
                                  fuchsia::math::Vec translation) {
  translation_by_transform_[transform_id.value] = translation;
}

void FakeFlatland::SetContent(fuchsia::ui::composition::TransformId transform_id,
                              fuchsia::ui::composition::ContentId content_id) {
  if (content_id.value == 0) {
    content_by_transform_.erase(transform_id.value);
  } else {
    content_by_transform_[transform_id.value] = content_id.value;
  }

  content_id_.reset();
  for (const auto& [transform, content] : content_by_transform_) {
    if (images_.count(content) != 0) {
      content_id_ = content;
      content_transform_id_ = transform;
    }
  }
}

void FakeFlatland::Present(fuchsia::ui::composition::PresentArgs args) {
  if (args.has_acquire_fences() && !args.acquire_fences().empty()) {
    // The video renderer writes buffers before presenting them; it has no use for these.
    FX_LOGS(ERROR) << "Present: acquire fences are not supported by the fake";
    expected_ = false;
  }

  QueuedPresent present{
      .changes_content = content_id_ != presented_content_id_,
      .requested_presentation_time =
          zx::time(args.has_requested_presentation_time() ? args.requested_presentation_time() : 0),
  };
  if (args.has_release_fences()) {
    present.release_fences = std::move(*args.mutable_release_fences());
  }
  presented_content_id_ = content_id_;

  auto image_iter =
      present.changes_content && content_id_ ? images_.find(*content_id_) : images_.end();
  if (image_iter != images_.end()) {
    present.image_id = *content_id_;

    zx::time presentation_time = present.requested_presentation_time;
    if (presentation_time < prev_presentation_time_) {
      FX_LOGS(ERROR) << "Present: presentation time " << presentation_time.get()
                     << " is before the previous frame's " << prev_presentation_time_.get();
      expected_ = false;
    }
    prev_presentation_time_ = presentation_time;

    // The first frame is shown as soon as it is decoded, before the timeline runs, so its time
    // depends on scheduling. Every later frame is placed by the timeline, so times are measured
    // from the second frame, and the first is reported at 0.
    int64_t pts = 0;
    if (frames_presented_ == 1) {
      timeline_origin_ = presentation_time;
    }
    if (frames_presented_ >= 1) {
      pts = (presentation_time - timeline_origin_).get();
    }
    ++frames_presented_;

    uint64_t size = 0;
    std::optional<uint64_t> hash = HashImage(image_iter->second, &size);
    present.hash = hash.value_or(0);

    if (expected_format_ && expected_format_->video_rect) {
      const fuchsia::math::RectU& want = *expected_format_->video_rect;
      fuchsia::math::SizeU destination =
          image_iter->second.destination_size.value_or(image_iter->second.size);
      fuchsia::math::Vec translation = translation_by_transform_[content_transform_id_];
      if (destination.width != want.width || destination.height != want.height ||
          translation.x != static_cast<int32_t>(want.x) ||
          translation.y != static_cast<int32_t>(want.y)) {
        FX_LOGS(ERROR) << "Present: video drawn at (" << translation.x << "," << translation.y
                       << ") " << destination.width << "x" << destination.height << ", expected ("
                       << want.x << "," << want.y << ") " << want.width << "x" << want.height;
        expected_ = false;
      }
    }

    if (dump_expectations_) {
      // std::cerr rather than FX_LOGS: this is C++ to paste into a test, without log headers.
      std::cerr << "{" << pts << ", " << size << ", 0x" << std::hex << std::setw(16)
                << std::setfill('0') << present.hash << std::dec << "},\n";
    }

    if (!expected_packets_info_.empty() && hash) {
      if (next_expected_packet_ >= expected_packets_info_.size()) {
        FX_LOGS(ERROR) << "Present: frame at " << pts << " presented after all expected frames";
        expected_ = false;
      } else {
        const PacketInfo& want = expected_packets_info_[next_expected_packet_];
        if (want.pts() != pts || want.size() != size || want.hash() != *hash) {
          FX_LOGS(ERROR) << "Present: frame " << next_expected_packet_
                         << " doesn't match expected packet info";
          FX_LOGS(ERROR) << "actual:   " << pts << ", " << size << ", 0x" << std::hex << *hash;
          FX_LOGS(ERROR) << "expected: " << want.pts() << ", " << want.size() << ", 0x" << std::hex
                         << want.hash();
          expected_ = false;
        }
      }
      ++next_expected_packet_;
    }
  }

  queue_.push_back(std::move(present));
  ApplyDuePresents();
}

void FakeFlatland::ApplyDuePresents() {
  zx::time now = zx::clock::get_monotonic();

  while (!queue_.empty() && queue_.front().requested_presentation_time <= now) {
    QueuedPresent present = std::move(queue_.front());
    queue_.pop_front();

    if (present.changes_content) {
      // The content leaving the screen must not have been rewritten while it was on screen: that
      // is what premature buffer release looks like from here.
      if (on_screen_image_id_) {
        auto iter = images_.find(*on_screen_image_id_);
        uint64_t unused_size;
        if (iter != images_.end()) {
          std::optional<uint64_t> hash = HashImage(iter->second, &unused_size);
          if (hash && *hash != on_screen_hash_) {
            FX_LOGS(ERROR) << "Image " << *on_screen_image_id_
                           << " was rewritten while it was on screen";
            expected_ = false;
          }
        }
      }
      on_screen_image_id_ = present.image_id;
      on_screen_hash_ = present.hash;
    }

    // What this present took off screen may now be reused.
    for (auto& fence : present.release_fences) {
      fence.signal(0, ZX_EVENT_SIGNALED);
    }

    for (const auto& binding : bindings_.bindings()) {
      fuchsia::ui::composition::OnNextFrameBeginValues values;
      values.set_additional_present_credits(1);
      binding->events().OnNextFrameBegin(std::move(values));
    }
  }

  if (!queue_.empty()) {
    async::PostTaskForTime(
        dispatcher_,
        [this, generation = ++apply_generation_]() {
          if (generation == apply_generation_) {
            ApplyDuePresents();
          }
        },
        queue_.front().requested_presentation_time);
  }
}

uint32_t FakeFlatland::BytesPerRow(const fuchsia::sysmem2::ImageFormatConstraints& constraints,
                                   uint32_t width) {
  uint32_t bytes_per_row = width * BytesPerPixelPlane0(constraints.pixel_format());
  if (constraints.has_min_bytes_per_row()) {
    bytes_per_row = std::max(bytes_per_row, constraints.min_bytes_per_row());
  }
  uint32_t divisor =
      constraints.has_bytes_per_row_divisor() ? constraints.bytes_per_row_divisor() : 1;
  if (divisor > 1) {
    bytes_per_row = (bytes_per_row + divisor - 1) / divisor * divisor;
  }
  return bytes_per_row;
}

void FakeFlatland::CheckFormat(const Image& image,
                               const FakeFlatlandAllocator::Collection& collection) {
  if (!collection.settings.has_image_format_constraints()) {
    FX_LOGS(ERROR) << "Video buffer collection has no image format constraints";
    expected_ = false;
    return;
  }
  const auto& constraints = collection.settings.image_format_constraints();
  uint32_t bytes_per_row = BytesPerRow(constraints, image.size.width);
  fuchsia::math::SizeU display_size = image.size;
  if (image.sample_region) {
    display_size = {static_cast<uint32_t>(image.sample_region->width),
                    static_cast<uint32_t>(image.sample_region->height)};
  }

  if (dump_expectations_) {
    std::cerr << "// pixel_format " << static_cast<uint32_t>(constraints.pixel_format())
              << ", coded " << image.size.width << "x" << image.size.height << ", bytes_per_row "
              << bytes_per_row << ", display " << display_size.width << "x" << display_size.height
              << "\n";
  }

  if (!expected_format_) {
    return;
  }
  if (constraints.pixel_format() != expected_format_->pixel_format) {
    FX_LOGS(ERROR) << "Unexpected pixel format "
                   << static_cast<uint32_t>(constraints.pixel_format());
    expected_ = false;
  }
  if (image.size.width != expected_format_->coded_size.width ||
      image.size.height != expected_format_->coded_size.height) {
    FX_LOGS(ERROR) << "Unexpected coded size " << image.size.width << "x" << image.size.height;
    expected_ = false;
  }
  if (bytes_per_row != expected_format_->bytes_per_row) {
    FX_LOGS(ERROR) << "Unexpected bytes per row " << bytes_per_row;
    expected_ = false;
  }
  if (display_size.width != expected_format_->display_size.width ||
      display_size.height != expected_format_->display_size.height) {
    FX_LOGS(ERROR) << "Unexpected display size " << display_size.width << "x"
                   << display_size.height;
    expected_ = false;
  }
  if (image.sample_region && (image.sample_region->x != 0 || image.sample_region->y != 0)) {
    FX_LOGS(ERROR) << "Sample region does not start at the origin";
    expected_ = false;
  }
}

std::optional<uint64_t> FakeFlatland::HashImage(const Image& image, uint64_t* size_out) {
  const FakeFlatlandAllocator::Collection* collection =
      allocator_->FindCollection(image.import_token);
  if (!collection || !collection->ready || image.vmo_index >= collection->buffers.size()) {
    FX_LOGS(ERROR) << "HashImage: buffers for image not available";
    expected_ = false;
    return std::nullopt;
  }

  if (!image.format_checked) {
    image.format_checked = true;
    CheckFormat(image, *collection);
  }

  const auto& constraints = collection->settings.image_format_constraints();
  const uint32_t bytes_per_row = BytesPerRow(constraints, image.size.width);
  const uint32_t coded_height = image.size.height;
  uint32_t width = image.size.width;
  uint32_t height = image.size.height;
  if (image.sample_region) {
    width = static_cast<uint32_t>(image.sample_region->width);
    height = static_cast<uint32_t>(image.sample_region->height);
  }

  const fzl::VmoMapper& buffer = collection->buffers[image.vmo_index];
  const uint8_t* bytes = reinterpret_cast<const uint8_t*>(buffer.start());
  *size_out = static_cast<uint64_t>(bytes_per_row) * coded_height;
  // Planar formats need room for their chroma planes too, which is at most as much again.
  if (*size_out > buffer.size() || width > image.size.width || height > coded_height) {
    FX_LOGS(ERROR) << "HashImage: image " << image.size.width << "x" << coded_height << " (stride "
                   << bytes_per_row << ") does not fit its " << buffer.size() << "-byte buffer";
    expected_ = false;
    return std::nullopt;
  }

  uint64_t hash = 0;
  auto hash_plane = [&hash](const uint8_t* plane, uint32_t rows, uint32_t row_bytes,
                            uint32_t stride) {
    for (uint32_t row = 0; row < rows; ++row) {
      hash = PacketInfo::Hash(plane + static_cast<size_t>(row) * stride, row_bytes, hash);
    }
  };

  const uint8_t* plane1 = bytes + static_cast<size_t>(bytes_per_row) * coded_height;
  switch (constraints.pixel_format()) {
    case fuchsia::images2::PixelFormat::B8G8R8A8:
    case fuchsia::images2::PixelFormat::R8G8B8A8:
      hash_plane(bytes, height, width * 4, bytes_per_row);
      break;
    case fuchsia::images2::PixelFormat::NV12:
      hash_plane(bytes, height, width, bytes_per_row);
      hash_plane(plane1, height / 2, width, bytes_per_row);
      break;
    case fuchsia::images2::PixelFormat::I420:
    case fuchsia::images2::PixelFormat::YV12: {
      hash_plane(bytes, height, width, bytes_per_row);
      hash_plane(plane1, height / 2, width / 2, bytes_per_row / 2);
      const uint8_t* plane2 = plane1 + static_cast<size_t>(bytes_per_row / 2) * (coded_height / 2);
      hash_plane(plane2, height / 2, width / 2, bytes_per_row / 2);
      break;
    }
    default:
      FX_LOGS(ERROR) << "HashImage: unsupported pixel format "
                     << static_cast<uint32_t>(constraints.pixel_format());
      expected_ = false;
      return std::nullopt;
  }

  return hash;
}

}  // namespace test
}  // namespace media_player
