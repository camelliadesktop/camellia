// Copyright 2018 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_FIDL_VIDEO_RENDERER_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_FIDL_VIDEO_RENDERER_H_

#include <fuchsia/media/cpp/fidl.h>
#include <fuchsia/sysmem2/cpp/fidl.h>
#include <fuchsia/ui/composition/cpp/fidl.h>
#include <fuchsia/ui/views/cpp/fidl.h>
#include <lib/async/cpp/wait.h>
#include <lib/sys/cpp/component_context.h>
#include <lib/syslog/cpp/macros.h>

#include <memory>
#include <optional>
#include <queue>
#include <vector>

#include <fbl/array.h>
#include <fbl/ref_counted.h>
#include <fbl/ref_ptr.h>

#include "src/camellia/camellia-media-player/metrics/packet_timing_tracker.h"
#include "src/camellia/camellia-media-player/render/video_renderer.h"

namespace media_player {

// VideoRenderer that renders video via FIDL services.
class FidlVideoRenderer : public VideoRenderer, public ServiceProvider {
 public:
  static std::shared_ptr<FidlVideoRenderer> Create(sys::ComponentContext* component_context);

  FidlVideoRenderer(sys::ComponentContext* component_context);

  ~FidlVideoRenderer() override;

  // VideoRenderer implementation.
  const char* label() const override;

  void Dump(std::ostream& os) const override;

  void ConfigureConnectors() override;

  void OnInputConnectionReady(size_t input_index) override;

  void OnNewInputSysmemToken(size_t output_index) override;

  void FlushInput(bool hold_frame, size_t input_index, fit::closure callback) override;

  void PutInputPacket(PacketPtr packet, size_t input_index) override;

  const std::vector<std::unique_ptr<StreamTypeSet>>& GetSupportedStreamTypes() override {
    return supported_stream_types_;
  }

  void SetStreamType(const StreamType& stream_type) override;

  void Prime(fit::closure callback) override;

  fuchsia::math::Size video_size() const override;

  fuchsia::math::Size pixel_aspect_ratio() const override;

  // ServiceProvider implementation.
  void ConnectToService(std::string service_path, zx::channel channel) override;

  // Registers a callback that's called when the values returned by |video_size|
  // or |pixel_aspect_ratio| change.
  void SetGeometryUpdateCallback(fit::closure callback);

  // Creates a Flatland view.
  void CreateView2(fuchsia::ui::views::ViewCreationToken view_creation_token);

  void UpdateImages();

  // Legacy Gfx entry point, kept for |camellia.media.playback.Player|. Does nothing.
  void CreateView(fuchsia::ui::views::ViewToken view_token) {}

 protected:
  // Renderer overrides.
  void OnTimelineTransition() override;

 private:
  static constexpr uint32_t kPacketDemand = 3;

  // Used to determine when Flatland has released a buffer. Holds the renderer weakly: the renderer
  // owns the view, which owns trackers, so a strong reference would keep the renderer alive
  // forever.
  class ReleaseTracker : public fbl::RefCounted<ReleaseTracker> {
   public:
    ReleaseTracker(PacketPtr packet, std::weak_ptr<FidlVideoRenderer> renderer);
    ~ReleaseTracker();

   private:
    PacketPtr packet_;
    std::weak_ptr<FidlVideoRenderer> renderer_;
  };

  class View {
   public:
    View(sys::ComponentContext* component_context, std::shared_ptr<FidlVideoRenderer> renderer);
    ~View();

    void CreateView2(fuchsia::ui::views::ViewCreationToken view_creation_token);

    void AddBufferCollection(uint32_t buffer_collection_id,
                             fuchsia::sysmem2::BufferCollectionTokenPtr token);

    void RemoveBufferCollection(uint32_t buffer_collection_id);

    // Presents the image in |buffer_index| no earlier than |presentation_time|. |release_tracker|
    // is held until a later present has replaced the image on screen.
    void PresentImage(uint32_t buffer_index, zx_time_t presentation_time,
                      fbl::RefPtr<ReleaseTracker> release_tracker);

    // Replaces whatever is on screen with the black fill as soon as possible.
    void PresentBlackImage();

    // Drops presents that are still queued waiting for a present credit, releasing their packets.
    // A present already sent to Flatland cannot be recalled.
    void DiscardPendingPresents();

    // |coded_size| is the size of the buffer images.
    void UpdateImages(uint32_t image_id_base, uint32_t image_count, uint32_t buffer_collection_id,
                      fuchsia::math::SizeU coded_size);

    // Sets the region of each image that holds picture (the top-left |display_size|; the rest is
    // decoder padding) and the shape of a pixel, and re-lays the video out. Takes effect with the
    // next present.
    void SetVideoGeometry(fuchsia::math::SizeU display_size,
                          fuchsia::math::Size pixel_aspect_ratio);

   private:
    // One Flatland |Present|, and the content change it carries. Commands are issued only when
    // the present is actually sent, so a present waiting for a credit cannot pick up a later
    // frame's |SetContent|.
    struct PendingPresent {
      // Content for the video transform, or none for a present that changes no content.
      std::optional<fuchsia::ui::composition::ContentId> content;
      zx_time_t requested_presentation_time = 0;
      // Tracker for the packet backing |content|, if any.
      fbl::RefPtr<ReleaseTracker> release_tracker;
    };

    void OnLayoutChanged(const fuchsia::ui::composition::LayoutInfo& layout_info);
    void OnNextFrameBegin(const fuchsia::ui::composition::OnNextFrameBeginValues& values);
    void EnqueuePresent(PendingPresent present);
    void SendPresent(PendingPresent present);
    // Letterboxes the video in the view: sizes every image and centres the video transform.
    void LayOutVideo();
    // Rect the video should be drawn in: letterboxed in the view once its size is known, else the
    // display size at the origin.
    fuchsia::math::RectU VideoRect() const;

    uint32_t present_credits_ = 1;
    std::queue<PendingPresent> pending_presents_;

    // Tracker for the packet whose image was set by the most recently *sent* present. Flatland's
    // release fences signal when the resources a present *removes* from the scene are free, so
    // this tracker is released by the fence of the next present that changes the content.
    fbl::RefPtr<ReleaseTracker> on_screen_tracker_;

    sys::ComponentContext* component_context_;
    // Weak for the same reason as |ReleaseTracker::renderer_|.
    std::weak_ptr<FidlVideoRenderer> renderer_;

    fuchsia::ui::composition::FlatlandPtr flatland_;
    fuchsia::ui::composition::ParentViewportWatcherPtr parent_watcher_;
    fuchsia::ui::composition::AllocatorPtr flatland_allocator_;

    uint32_t view_width_ = 0;
    uint32_t view_height_ = 0;
    fuchsia::math::SizeU display_size_ = {0, 0};
    fuchsia::math::Size pixel_aspect_ratio_ = {1, 1};

    // The root transform carries the black fill, the size of the view, behind everything: it is
    // the letterbox bars, and what shows when no frame is. The video transform is its child and
    // carries the current image, if any.
    static constexpr fuchsia::ui::composition::TransformId kRootTransformId = {1};
    static constexpr fuchsia::ui::composition::TransformId kVideoTransformId = {2};
    static constexpr fuchsia::ui::composition::ContentId kBlackRectContentId = {1};
    // |SetContent| with id 0 removes a transform's content.
    static constexpr fuchsia::ui::composition::ContentId kNoContentId = {0};

    struct ImageInfo {
      uint32_t buffer_collection_id;
      uint32_t buffer_index;
      fuchsia::ui::composition::ContentId image_id;
    };
    std::vector<ImageInfo> images_;

    struct BufferCollectionInfo {
      uint32_t id;
      fuchsia::ui::composition::BufferCollectionImportToken import_token;
    };
    std::vector<BufferCollectionInfo> collections_;
  };

  // Presents a black image immediately.
  void PresentBlackImage();

  // Present |packet| at |scenic_presentation_time|.
  void PresentPacket(PacketPtr packet, int64_t scenic_presentation_time);

  // Called when Flatland has released an image.
  void PacketReleased(PacketPtr packet);

  // Completes a pending flush if all packets are released.
  void MaybeCompleteFlush();

  // Checks |packet| for a revised stream type and updates state accordingly.
  void CheckForRevisedStreamType(const PacketPtr& packet);

  // Determines whether we need more packets.
  bool need_more_packets() const {
    return !flushed_ && !end_of_stream_pending() &&
           (presented_packets_not_released_ + packets_awaiting_presentation_.size()) <
               kPacketDemand;
  }

  bool have_valid_image_format() const { return coded_size_.width != 0 && coded_size_.height != 0; }

  sys::ComponentContext* component_context_;

  std::vector<std::unique_ptr<StreamTypeSet>> supported_stream_types_;
  bool input_connection_ready_ = false;

  // Size of the decoded buffers, including any decoder padding.
  fuchsia::math::SizeU coded_size_ = {0, 0};
  // Top-left region of |coded_size_| that holds picture.
  fuchsia::math::SizeU display_size_ = {0, 0};
  fuchsia::math::Size pixel_aspect_ratio_ = {1, 1};
  // Smallest payload VMO that holds one image of the current stream type.
  size_t min_image_bytes_ = 0;

  uint32_t presented_packets_not_released_ = 0;
  bool flushed_ = true;
  fit::closure flush_callback_;
  bool flush_hold_frame_;
  bool initial_packet_presented_ = false;
  std::queue<PacketPtr> packets_awaiting_presentation_;
  std::unique_ptr<View> view_;
  fit::closure prime_callback_;
  fit::closure geometry_update_callback_;
  uint32_t image_id_base_ = 2;  // 1 is reserved for the black rect fill.
  uint32_t next_image_id_base_ = 2;
  int64_t prev_scenic_presentation_time_ = 0;

  PacketTimingTracker arrivals_;

  // Disallow copy, assign and move.
  FidlVideoRenderer(const FidlVideoRenderer&) = delete;
  FidlVideoRenderer(FidlVideoRenderer&&) = delete;
  FidlVideoRenderer& operator=(const FidlVideoRenderer&) = delete;
  FidlVideoRenderer& operator=(FidlVideoRenderer&&) = delete;
};

}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_FIDL_FIDL_VIDEO_RENDERER_H_
