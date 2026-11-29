// Copyright 2018 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include "src/camellia/camellia-media-player/fidl/fidl_video_renderer.h"

#include <lib/fzl/vmo-mapper.h>
#include <lib/ui/scenic/cpp/view_identity.h>
#include <lib/zx/clock.h>

#include <algorithm>
#include <limits>

#include "src/camellia/camellia-media-player/fidl/fidl_type_conversions.h"
#include "src/camellia/camellia-media-player/fidl/letterbox.h"
#include "src/camellia/camellia-media-player/graph/formatting.h"
#include "src/camellia/camellia-media-player/graph/service_provider.h"

namespace media_player {
namespace {

static constexpr uint32_t kVideoBufferCollectionId = 1;

}  // namespace

// static
std::shared_ptr<FidlVideoRenderer> FidlVideoRenderer::Create(
    sys::ComponentContext* component_context) {
  return std::make_shared<FidlVideoRenderer>(component_context);
}

FidlVideoRenderer::FidlVideoRenderer(sys::ComponentContext* component_context)
    : component_context_(component_context), arrivals_(true) {
  supported_stream_types_.push_back(
      VideoStreamTypeSet::Create({StreamType::kVideoEncodingUncompressed},
                                 Range<uint32_t>(0, std::numeric_limits<uint32_t>::max()),
                                 Range<uint32_t>(0, std::numeric_limits<uint32_t>::max())));
}

FidlVideoRenderer::~FidlVideoRenderer() {}

const char* FidlVideoRenderer::label() const { return "video renderer"; }

void FidlVideoRenderer::Dump(std::ostream& os) const {
  Renderer::Dump(os);

  os << fostr::Indent;
  os << fostr::NewLine << "priming:               " << !!prime_callback_;
  os << fostr::NewLine << "flushed:               " << flushed_;
  os << fostr::NewLine << "flushing:              " << !!flush_callback_;
  os << fostr::NewLine << "presentation time:     "
     << AsNs(current_timeline_function()(zx::clock::get_monotonic().get()));
  os << fostr::NewLine << "video size:            " << video_size().width << "x"
     << video_size().height;
  os << fostr::NewLine << "pixel aspect ratio:    " << pixel_aspect_ratio().width << "x"
     << pixel_aspect_ratio().height;

  if (arrivals_.count() != 0) {
    os << fostr::NewLine << "video packet arrivals: " << fostr::Indent << arrivals_
       << fostr::Outdent;
  }

  os << fostr::Outdent;
}

void FidlVideoRenderer::ConfigureConnectors() {
  ConfigureInputToUseSysmemVmos(this,
                                0,  // max_aggregate_payload_size
                                VmoAllocation::kVmoPerBuffer,
                                0);  // map_flags
}

void FidlVideoRenderer::OnInputConnectionReady(size_t input_index) {
  FX_DCHECK(input_index == 0);

  input_connection_ready_ = true;

  if (have_valid_image_format()) {
    UpdateImages();
  }
}

void FidlVideoRenderer::OnNewInputSysmemToken(size_t input_index) {
  FX_DCHECK(input_index == 0);

  if (view_) {
    view_->RemoveBufferCollection(kVideoBufferCollectionId);
    view_->AddBufferCollection(kVideoBufferCollectionId, TakeInputSysmemToken());
  }
}

void FidlVideoRenderer::FlushInput(bool hold_frame, size_t input_index, fit::closure callback) {
  FX_DCHECK(input_index == 0);
  FX_DCHECK(callback);

  flushed_ = true;

  if (view_) {
    view_->DiscardPendingPresents();
  }

  if (!hold_frame) {
    PresentBlackImage();
  }

  SetEndOfStreamPts(Packet::kNoPts);

  while (!packets_awaiting_presentation_.empty()) {
    packets_awaiting_presentation_.pop();
  }

  flush_callback_ = std::move(callback);
  flush_hold_frame_ = hold_frame;
  MaybeCompleteFlush();
}

void FidlVideoRenderer::PutInputPacket(PacketPtr packet, size_t input_index) {
  FX_DCHECK(packet);
  FX_DCHECK(input_index == 0);

  CheckForRevisedStreamType(packet);

  int64_t packet_pts_ns = packet->GetPts(media::TimelineRate::NsPerSecond);

  if (!flushed_ && packet->end_of_stream()) {
    SetEndOfStreamPts(packet_pts_ns);

    if (prime_callback_) {
      prime_callback_();
      prime_callback_ = nullptr;
    }
  }

  if (flushed_ || packet->size() == 0 || packet_pts_ns < min_pts(0) || packet_pts_ns > max_pts(0)) {
    if (packet->end_of_stream() && presented_packets_not_released_ <= 1) {
      UpdateLastRenderedPts(packet_pts_ns);
    }

    if (need_more_packets()) {
      RequestInputPacket();
    }

    return;
  }

  int64_t now = zx::clock::get_monotonic().get();

  arrivals_.AddSample(now, current_timeline_function()(now), packet_pts_ns, Progressing());

  if (current_timeline_function().invertible()) {
    PresentPacket(packet, current_timeline_function().ApplyInverse(packet_pts_ns));
  } else {
    if (!initial_packet_presented_) {
      initial_packet_presented_ = true;
      PresentPacket(packet, now);
    } else {
      packets_awaiting_presentation_.push(packet);
    }
  }

  if (need_more_packets()) {
    RequestInputPacket();
    return;
  }

  if (prime_callback_) {
    prime_callback_();
    prime_callback_ = nullptr;
  }
}

void FidlVideoRenderer::PresentPacket(PacketPtr packet, int64_t scenic_presentation_time) {
  auto release_tracker = fbl::AdoptRef(
      new ReleaseTracker(packet, std::static_pointer_cast<FidlVideoRenderer>(shared_from_this())));

  FX_DCHECK(packet->payload_buffer()->vmo());
  uint32_t buffer_index = packet->payload_buffer()->vmo()->index();

  FX_DCHECK(scenic_presentation_time >= prev_scenic_presentation_time_);

  if (view_) {
#if !defined(__x86_64__)
    // The decoder wrote the frame through the CPU cache, and the compositor may read RAM
    // directly. x86 caches are coherent with device reads, so there this would be pure cost: a
    // flush of the whole frame, every frame, on the renderer thread.
    if (packet->payload()) {
      zx_status_t status = zx_cache_flush(packet->payload(), packet->size(), ZX_CACHE_FLUSH_DATA);
      if (status != ZX_OK) {
        FX_PLOGS(ERROR, status) << "Failed to flush payload";
      }
    }
#endif

    view_->PresentImage(buffer_index, scenic_presentation_time, std::move(release_tracker));
  }

  prev_scenic_presentation_time_ = scenic_presentation_time;
  ++presented_packets_not_released_;
}

void FidlVideoRenderer::SetStreamType(const StreamType& stream_type) {
  FX_DCHECK(stream_type.medium() == StreamType::Medium::kVideo);
  FX_DCHECK(stream_type.encoding() == StreamType::kVideoEncodingUncompressed);

  const VideoStreamType& video_stream_type = *stream_type.video();

  FX_LOGS(INFO) << "FidlVideoRenderer::SetStreamType: pixel_format="
                << static_cast<int>(video_stream_type.pixel_format()) << ", display "
                << video_stream_type.width() << "x" << video_stream_type.height() << ", coded "
                << video_stream_type.coded_width() << "x" << video_stream_type.coded_height();

  if (video_stream_type.pixel_format() == VideoStreamType::PixelFormat::kUnknown ||
      video_stream_type.width() == 0 || video_stream_type.height() == 0) {
    return;
  }

  bool had_valid_image_info = have_valid_image_format();

  // The buffers are |coded| in size; only the top-left |width| x |height| of them is picture.
  coded_size_ = {std::max(video_stream_type.coded_width(), video_stream_type.width()),
                 std::max(video_stream_type.coded_height(), video_stream_type.height())};
  display_size_ = {video_stream_type.width(), video_stream_type.height()};
  pixel_aspect_ratio_ = {
      .width = static_cast<int32_t>(std::max(video_stream_type.pixel_aspect_ratio_width(), 1u)),
      .height = static_cast<int32_t>(std::max(video_stream_type.pixel_aspect_ratio_height(), 1u))};

  // Planar and semi-planar 4:2:0 formats carry half as much chroma again after the luma plane.
  size_t plane0_bytes = static_cast<size_t>(video_stream_type.line_stride()) * coded_size_.height;
  switch (video_stream_type.pixel_format()) {
    case VideoStreamType::PixelFormat::kNv12:
    case VideoStreamType::PixelFormat::kYv12:
    case VideoStreamType::PixelFormat::kI420:
      min_image_bytes_ = plane0_bytes + plane0_bytes / 2;
      break;
    default:
      min_image_bytes_ = plane0_bytes;
      break;
  }

  FX_DCHECK(have_valid_image_format());

  if (view_) {
    view_->SetVideoGeometry(display_size_, pixel_aspect_ratio_);
  }

  if (!had_valid_image_info && input_connection_ready_) {
    UpdateImages();
  }
}

void FidlVideoRenderer::Prime(fit::closure callback) {
  flushed_ = false;

  if (presented_packets_not_released_ >= kPacketDemand || end_of_stream_pending()) {
    callback();
    return;
  }

  prime_callback_ = std::move(callback);
  RequestInputPacket();
}

fuchsia::math::Size FidlVideoRenderer::video_size() const {
  return fuchsia::math::Size{.width = static_cast<int32_t>(display_size_.width),
                             .height = static_cast<int32_t>(display_size_.height)};
}

fuchsia::math::Size FidlVideoRenderer::pixel_aspect_ratio() const { return pixel_aspect_ratio_; }

void FidlVideoRenderer::ConnectToService(std::string service_path, zx::channel channel) {
  FX_DCHECK(component_context_);
  component_context_->svc()->Connect(service_path, std::move(channel));
}

void FidlVideoRenderer::SetGeometryUpdateCallback(fit::closure callback) {
  geometry_update_callback_ = std::move(callback);
}

void FidlVideoRenderer::CreateView2(fuchsia::ui::views::ViewCreationToken view_creation_token) {
  view_ = std::make_unique<View>(component_context_,
                                 std::static_pointer_cast<FidlVideoRenderer>(shared_from_this()));

  view_->CreateView2(std::move(view_creation_token));

  view_->AddBufferCollection(kVideoBufferCollectionId, TakeInputSysmemToken());

  if (have_valid_image_format()) {
    view_->SetVideoGeometry(display_size_, pixel_aspect_ratio_);
  }

  if (have_valid_image_format() && input_connection_ready_) {
    UpdateImages();
  }
}

void FidlVideoRenderer::UpdateImages() {
  std::vector<fbl::RefPtr<PayloadVmo>> vmos = UseInputVmos().GetVmos();
  FX_DCHECK(!vmos.empty());

  if (vmos[0]->size() < min_image_bytes_) {
    // An image would overrun its buffer, which Flatland treats as an error and closes the
    // channel. A new set of VMOs is on its way; |OnInputConnectionReady| brings us back here.
    FX_LOGS(WARNING) << "Payload VMOs (" << vmos[0]->size() << " bytes) are smaller than an image ("
                     << min_image_bytes_ << " bytes); waiting for new buffers";
    return;
  }

  image_id_base_ = next_image_id_base_;
  next_image_id_base_ = image_id_base_ + vmos.size();

  if (view_) {
    view_->UpdateImages(image_id_base_, vmos.size(), kVideoBufferCollectionId, coded_size_);
  }
}

void FidlVideoRenderer::PresentBlackImage() {
  if (view_) {
    view_->PresentBlackImage();
  }
}

void FidlVideoRenderer::PacketReleased(PacketPtr packet) {
  --presented_packets_not_released_;

  if (end_of_stream_pending() && presented_packets_not_released_ == 1) {
    UpdateLastRenderedPts(end_of_stream_pts());
  } else {
    UpdateLastRenderedPts(packet->GetPts(media::TimelineRate::NsPerSecond));
  }

  MaybeCompleteFlush();

  if (need_more_packets()) {
    RequestInputPacket();
  }
}

void FidlVideoRenderer::MaybeCompleteFlush() {
  if (flush_callback_ && (presented_packets_not_released_ <= flush_hold_frame_ ? 1 : 0)) {
    flush_callback_();
    flush_callback_ = nullptr;
  }
}

void FidlVideoRenderer::OnTimelineTransition() {
  if (!current_timeline_function().invertible()) {
    return;
  }

  while (!packets_awaiting_presentation_.empty()) {
    auto packet = packets_awaiting_presentation_.front();
    packets_awaiting_presentation_.pop();
    int64_t packet_pts_ns = packet->GetPts(media::TimelineRate::NsPerSecond);
    PresentPacket(packet, current_timeline_function().ApplyInverse(packet_pts_ns));
  }

  if (need_more_packets()) {
    RequestInputPacket();
  }
}

void FidlVideoRenderer::CheckForRevisedStreamType(const PacketPtr& packet) {
  FX_DCHECK(packet);

  auto revised_stream_type = packet->revised_stream_type();
  if (!revised_stream_type) {
    return;
  }

  if (revised_stream_type->medium() != StreamType::Medium::kVideo) {
    FX_LOGS(FATAL) << "Revised stream type was not video.";
  }

  FX_DCHECK(revised_stream_type->video());

  SetStreamType(*revised_stream_type);

  if (geometry_update_callback_) {
    geometry_update_callback_();
  }
}

////////////////////////////////////////////////////////////////////////////////
// FidlVideoRenderer::ReleaseTracker implementation.

FidlVideoRenderer::ReleaseTracker::ReleaseTracker(PacketPtr packet,
                                                  std::weak_ptr<FidlVideoRenderer> renderer)
    : packet_(packet), renderer_(std::move(renderer)) {
  FX_DCHECK(packet_);
}

FidlVideoRenderer::ReleaseTracker::~ReleaseTracker() {
  // A tracker dropped while the renderer is being destroyed has no one to tell.
  if (auto renderer = renderer_.lock()) {
    renderer->PacketReleased(packet_);
  }
}

////////////////////////////////////////////////////////////////////////////////
// FidlVideoRenderer::View implementation.

FidlVideoRenderer::View::View(sys::ComponentContext* component_context,
                              std::shared_ptr<FidlVideoRenderer> renderer)
    : component_context_(component_context), renderer_(renderer) {
  flatland_ = component_context_->svc()->Connect<fuchsia::ui::composition::Flatland>();
  flatland_.set_error_handler([](zx_status_t status) {
    FX_LOGS(ERROR) << "Lost connection to Scenic Flatland: " << zx_status_get_string(status);
  });

  parent_watcher_.set_error_handler([](zx_status_t status) {
    FX_LOGS(ERROR) << "Error from ParentViewportWatcher: " << zx_status_get_string(status);
  });

  flatland_allocator_ = component_context_->svc()->Connect<fuchsia::ui::composition::Allocator>();
  flatland_allocator_.set_error_handler([](zx_status_t status) {
    FX_LOGS(ERROR) << "Lost connection to Scenic Allocator: " << zx_status_get_string(status);
  });

  flatland_.events().OnError = [](fuchsia::ui::composition::FlatlandError error) {
    FX_LOGS(ERROR) << "Flatland error: " << static_cast<int>(error);
  };

  flatland_.events().OnNextFrameBegin =
      [this](fuchsia::ui::composition::OnNextFrameBeginValues values) { OnNextFrameBegin(values); };
}

FidlVideoRenderer::View::~View() {
  if (flatland_) {
    flatland_->ReleaseTransform(kRootTransformId);
    flatland_->ReleaseTransform(kVideoTransformId);
    flatland_->ReleaseFilledRect(kBlackRectContentId);
    for (const auto& image : images_) {
      flatland_->ReleaseImage(image.image_id);
    }
  }
}

void FidlVideoRenderer::View::CreateView2(
    fuchsia::ui::views::ViewCreationToken view_creation_token) {
  auto view_identity = scenic::NewViewIdentityOnCreation();
  flatland_->CreateView2(std::move(view_creation_token), std::move(view_identity),
                         /* protocols = */ {}, parent_watcher_.NewRequest());

  flatland_->CreateTransform(kRootTransformId);
  flatland_->SetRootTransform(kRootTransformId);

  flatland_->CreateTransform(kVideoTransformId);
  flatland_->AddChild(kRootTransformId, kVideoTransformId);

  flatland_->CreateFilledRect(kBlackRectContentId);
  flatland_->SetSolidFill(kBlackRectContentId, {0.0f, 0.0f, 0.0f, 1.0f}, {1, 1});
  flatland_->SetContent(kRootTransformId, kBlackRectContentId);

  EnqueuePresent({});

  parent_watcher_->GetLayout(
      [this](fuchsia::ui::composition::LayoutInfo layout_info) { OnLayoutChanged(layout_info); });
}

void FidlVideoRenderer::View::AddBufferCollection(
    uint32_t buffer_collection_id, fuchsia::sysmem2::BufferCollectionTokenPtr token) {
  fuchsia::ui::composition::BufferCollectionExportToken export_token;
  fuchsia::ui::composition::BufferCollectionImportToken import_token;
  zx_status_t status = zx::eventpair::create(0, &export_token.value, &import_token.value);
  FX_CHECK(status == ZX_OK);

  fuchsia::sysmem2::BufferCollectionTokenPtr dup_token;
  fuchsia::sysmem2::BufferCollectionTokenDuplicateRequest dup_request;
  dup_request.set_rights_attenuation_mask(ZX_RIGHT_SAME_RIGHTS);
  dup_request.set_token_request(dup_token.NewRequest());
  token->Duplicate(std::move(dup_request));

  std::weak_ptr<FidlVideoRenderer> weak_renderer = renderer_;
  auto shared_token =
      std::make_shared<fuchsia::sysmem2::BufferCollectionTokenPtr>(std::move(token));
  auto* token_raw = shared_token->get();
  token_raw->Sync(
      [this, weak_renderer, shared_token, dup_token = std::move(dup_token),
       export_token = std::move(export_token)](fuchsia::sysmem2::Node_Sync_Result result) mutable {
        auto renderer = weak_renderer.lock();
        if (!renderer || renderer->view_.get() != this) {
          return;
        }

        if (result.is_framework_err()) {
          FX_LOGS(ERROR) << "Sync on BufferCollectionToken framework err";
          return;
        }

        fuchsia::ui::composition::RegisterBufferCollectionArgs reg_args;
        reg_args.set_export_token(std::move(export_token));
        reg_args.set_buffer_collection_token2(dup_token.Unbind());
        reg_args.set_usages(fuchsia::ui::composition::RegisterBufferCollectionUsages::DEFAULT);

        flatland_allocator_->RegisterBufferCollection(
            std::move(reg_args),
            [](fuchsia::ui::composition::Allocator_RegisterBufferCollection_Result result) {
              if (result.is_err()) {
                FX_LOGS(ERROR) << "Flatland RegisterBufferCollection failed";
              }
            });

        // Explicitly release the token cleanly so that the sysmem server knows
        // this participant is done with the token and doesn't treat the channel closure
        // as a peer closed error (which would fail the whole buffer collection).
        (*shared_token)->Release();
      });

  collections_.push_back({.id = buffer_collection_id, .import_token = std::move(import_token)});
}

void FidlVideoRenderer::View::RemoveBufferCollection(uint32_t buffer_collection_id) {
  for (auto it = collections_.begin(); it != collections_.end(); ++it) {
    if (it->id == buffer_collection_id) {
      collections_.erase(it);
      break;
    }
  }
  for (auto it = images_.begin(); it != images_.end();) {
    if (it->buffer_collection_id == buffer_collection_id) {
      flatland_->ReleaseImage(it->image_id);
      it = images_.erase(it);
    } else {
      ++it;
    }
  }
}

void FidlVideoRenderer::View::UpdateImages(uint32_t image_id_base, uint32_t image_count,
                                           uint32_t buffer_collection_id,
                                           fuchsia::math::SizeU coded_size) {
  fuchsia::ui::composition::BufferCollectionImportToken* import_token = nullptr;
  for (auto& col : collections_) {
    if (col.id == buffer_collection_id) {
      import_token = &col.import_token;
      break;
    }
  }
  if (!import_token) {
    FX_LOGS(ERROR) << "View::UpdateImages: Buffer collection token not found: "
                   << buffer_collection_id;
    return;
  }

  for (uint32_t i = 0; i < image_count; ++i) {
    fuchsia::ui::composition::BufferCollectionImportToken import_token_copy;
    zx_status_t status =
        import_token->value.duplicate(ZX_RIGHT_SAME_RIGHTS, &import_token_copy.value);
    FX_CHECK(status == ZX_OK);

    fuchsia::ui::composition::ImageProperties image_properties;
    image_properties.set_size(coded_size);

    fuchsia::ui::composition::ContentId image_id = {image_id_base + i};
    flatland_->CreateImage(image_id, std::move(import_token_copy), i, std::move(image_properties));

    images_.push_back(
        {.buffer_collection_id = buffer_collection_id, .buffer_index = i, .image_id = image_id});
  }

  LayOutVideo();
}

void FidlVideoRenderer::View::SetVideoGeometry(fuchsia::math::SizeU display_size,
                                               fuchsia::math::Size pixel_aspect_ratio) {
  display_size_ = display_size;
  pixel_aspect_ratio_ = pixel_aspect_ratio;
  LayOutVideo();
}

void FidlVideoRenderer::View::LayOutVideo() {
  fuchsia::math::RectU rect = VideoRect();
  for (const auto& img : images_) {
    // Decoders pad the coded size (e.g. 720 -> 738 rows for H.264); sample only the picture.
    if (display_size_.width != 0 && display_size_.height != 0) {
      flatland_->SetImageSampleRegion(img.image_id,
                                      {0.0f, 0.0f, static_cast<float>(display_size_.width),
                                       static_cast<float>(display_size_.height)});
    }
    flatland_->SetImageDestinationSize(img.image_id, {rect.width, rect.height});
  }
  flatland_->SetTranslation(kVideoTransformId,
                            {static_cast<int32_t>(rect.x), static_cast<int32_t>(rect.y)});
}

void FidlVideoRenderer::View::PresentImage(uint32_t buffer_index, zx_time_t presentation_time,
                                           fbl::RefPtr<ReleaseTracker> release_tracker) {
  fuchsia::ui::composition::ContentId image_id = kNoContentId;
  for (const auto& img : images_) {
    if (img.buffer_collection_id == kVideoBufferCollectionId && img.buffer_index == buffer_index) {
      image_id = img.image_id;
      break;
    }
  }
  if (image_id.value == kNoContentId.value) {
    FX_LOGS(WARNING) << "View::PresentImage: no image for buffer " << buffer_index;
  }

  EnqueuePresent({.content = image_id,
                  .requested_presentation_time = presentation_time,
                  .release_tracker = std::move(release_tracker)});
}

void FidlVideoRenderer::View::PresentBlackImage() {
  // Taking the image off the video transform leaves the root's black fill showing.
  EnqueuePresent({.content = kNoContentId});
}

void FidlVideoRenderer::View::DiscardPendingPresents() {
  // Dropping a tracker calls back into the renderer, so empty the queue before that happens.
  std::queue<PendingPresent> pending;
  std::swap(pending, pending_presents_);
  while (!pending.empty()) {
    if (!pending.front().release_tracker) {
      pending_presents_.push(std::move(pending.front()));
    }
    pending.pop();
  }
}

void FidlVideoRenderer::View::OnLayoutChanged(
    const fuchsia::ui::composition::LayoutInfo& layout_info) {
  view_width_ = layout_info.logical_size().width;
  view_height_ = layout_info.logical_size().height;

  flatland_->SetSolidFill(kBlackRectContentId, {0.0f, 0.0f, 0.0f, 1.0f},
                          {view_width_, view_height_});
  LayOutVideo();

  EnqueuePresent({});

  parent_watcher_->GetLayout(
      [this](fuchsia::ui::composition::LayoutInfo layout_info) { OnLayoutChanged(layout_info); });
}

fuchsia::math::RectU FidlVideoRenderer::View::VideoRect() const {
  if (view_width_ == 0 || view_height_ == 0) {
    return {.x = 0, .y = 0, .width = display_size_.width, .height = display_size_.height};
  }
  return Letterbox(display_size_, pixel_aspect_ratio_, {view_width_, view_height_});
}

void FidlVideoRenderer::View::OnNextFrameBegin(
    const fuchsia::ui::composition::OnNextFrameBeginValues& values) {
  present_credits_ += values.additional_present_credits();
  while (present_credits_ > 0 && !pending_presents_.empty()) {
    PendingPresent present = std::move(pending_presents_.front());
    pending_presents_.pop();
    SendPresent(std::move(present));
  }
}

void FidlVideoRenderer::View::EnqueuePresent(PendingPresent present) {
  if (present_credits_ == 0 || !pending_presents_.empty()) {
    pending_presents_.push(std::move(present));
    return;
  }
  SendPresent(std::move(present));
}

void FidlVideoRenderer::View::SendPresent(PendingPresent present) {
  FX_DCHECK(present_credits_ > 0);
  --present_credits_;

  fuchsia::ui::composition::PresentArgs present_args;
  present_args.set_requested_presentation_time(present.requested_presentation_time);

  if (present.content) {
    flatland_->SetContent(kVideoTransformId, *present.content);

    // This present takes the previous frame off screen. Its release fence says when that
    // frame's buffer may be rewritten, so the fence releases the *previous* packet, and this
    // packet stays held until some later present replaces it.
    fbl::RefPtr<ReleaseTracker> replaced = std::move(on_screen_tracker_);
    on_screen_tracker_ = std::move(present.release_tracker);

    if (replaced) {
      zx::event release_fence;
      zx_status_t status = zx::event::create(0, &release_fence);
      FX_CHECK(status == ZX_OK);

      zx::event flatland_fence;
      status = release_fence.duplicate(ZX_RIGHT_SIGNAL | ZX_RIGHTS_BASIC, &flatland_fence);
      FX_CHECK(status == ZX_OK);
      present_args.mutable_release_fences()->push_back(std::move(flatland_fence));

      auto renderer = renderer_.lock();
      FX_CHECK(renderer) << "The renderer owns the view";
      auto wait = std::make_shared<async::WaitOnce>(release_fence.get(), ZX_EVENT_SIGNALED);
      status = wait->Begin(renderer->dispatcher(),
                           [wait, fence = std::move(release_fence), replaced = std::move(replaced)](
                               async_dispatcher_t*, async::WaitOnce*, zx_status_t status,
                               const zx_packet_signal_t* signal) mutable {
                             // Dropping the tracker tells the renderer the packet's buffer is free.
                             replaced = nullptr;
                           });
      FX_CHECK(status == ZX_OK);
    }
  }

  flatland_->Present(std::move(present_args));
}

}  // namespace media_player
