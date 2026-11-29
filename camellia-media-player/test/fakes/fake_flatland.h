// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_FLATLAND_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_FLATLAND_H_

#include <fuchsia/images2/cpp/fidl.h>
#include <fuchsia/sysmem2/cpp/fidl.h>
#include <fuchsia/ui/composition/cpp/fidl.h>
#include <fuchsia/ui/composition/cpp/fidl_test_base.h>
#include <lib/async/dispatcher.h>
#include <lib/fzl/vmo-mapper.h>
#include <lib/sys/component/cpp/testing/realm_builder.h>
#include <lib/zx/eventpair.h>

#include <deque>
#include <memory>
#include <optional>
#include <unordered_map>
#include <vector>

#include "lib/fidl/cpp/binding_set.h"
#include "src/camellia/camellia-media-player/test/fakes/packet_info.h"

// Flatland fakes for the mediaplayer integration tests. They replace the Gfx-era
// FakeScenic/FakeSession/FakeImagePipe, and check the same things FakeImagePipe did -- image
// format, per-frame presentation time, size and pixel hash -- in Flatland terms.

namespace media_player {
namespace test {

// Implements fuchsia.ui.composition.Allocator. Takes part in every registered buffer collection
// as a CPU reader and maps the buffers, so FakeFlatland can hash what it is asked to show.
class FakeFlatlandAllocator : public fuchsia::ui::composition::testing::Allocator_TestBase,
                              public component_testing::LocalComponentImpl {
 public:
  struct Collection {
    fuchsia::sysmem2::BufferCollectionPtr collection;
    std::vector<fzl::VmoMapper> buffers;
    fuchsia::sysmem2::SingleBufferSettings settings;
    bool ready = false;
  };

  explicit FakeFlatlandAllocator(async_dispatcher_t* dispatcher) : dispatcher_(dispatcher) {}
  ~FakeFlatlandAllocator() override = default;

  // Returns the collection an import token refers to, or nullptr if there is none.
  const Collection* FindCollection(const zx::eventpair& import_token) const;

  // Allocator implementation.
  void RegisterBufferCollection(fuchsia::ui::composition::RegisterBufferCollectionArgs args,
                                RegisterBufferCollectionCallback callback) override;

  void NotImplemented_(const std::string& name) override;

  // LocalComponentImpl implementation.
  void OnStart() override;

 private:
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::ui::composition::Allocator> bindings_;
  fuchsia::sysmem2::AllocatorPtr sysmem_allocator_;
  // Keyed by the koid of the export token, which is the related koid of every import token.
  std::unordered_map<zx_koid_t, std::unique_ptr<Collection>> collections_by_export_koid_;
};

// Implements fuchsia.ui.composition.ParentViewportWatcher with a fixed 1024x768 layout.
class FakeParentViewportWatcher : public fuchsia::ui::composition::ParentViewportWatcher {
 public:
  void Bind(fidl::InterfaceRequest<fuchsia::ui::composition::ParentViewportWatcher> request,
            async_dispatcher_t* dispatcher) {
    binding_.Bind(std::move(request), dispatcher);
  }

  void GetLayout(GetLayoutCallback callback) override;

  void GetStatus(GetStatusCallback callback) override;

 private:
  fidl::Binding<fuchsia::ui::composition::ParentViewportWatcher> binding_{this};
  bool first_layout_sent_ = false;
  bool first_status_sent_ = false;
  // Hanging gets that never resolve: the layout does not change.
  GetLayoutCallback pending_layout_callback_;
  GetStatusCallback pending_status_callback_;
};

// Implements fuchsia.ui.composition.Flatland for a client that shows one content at a time
// (the video renderer). Presents are applied at their |requested_presentation_time|, and each
// present's release fences are signaled when it is applied -- when the content it replaced has
// left the screen -- which is Flatland's documented contract.
class FakeFlatland : public fuchsia::ui::composition::testing::Flatland_TestBase,
                     public component_testing::LocalComponentImpl {
 public:
  // What every video image is expected to look like.
  struct ExpectedFormat {
    fuchsia::images2::PixelFormat pixel_format;
    fuchsia::math::SizeU coded_size;
    uint32_t bytes_per_row;
    // The image's sample region, which must start at the origin.
    fuchsia::math::SizeU display_size;
    // Where the video is drawn in the view (the letterbox rect): its transform's translation and
    // the image's destination size. Unchecked if absent.
    std::optional<fuchsia::math::RectU> video_rect;
  };

  FakeFlatland(async_dispatcher_t* dispatcher, FakeFlatlandAllocator* allocator);
  ~FakeFlatland() override;

  // Prints the image format and a line per presented frame, for pasting into a test as goldens.
  void DumpExpectations() { dump_expectations_ = true; }

  // Verifies presented frames against |format| and |expected_packets_info|. The first frame's
  // time is 0; later frames' times are relative to the second frame (see |Present|).
  void SetExpectations(const ExpectedFormat& format, std::vector<PacketInfo> expected_packets_info);

  // Returns true if everything has gone as expected so far.
  bool expected() const;

  // Flatland implementation.
  void CreateView2(fuchsia::ui::views::ViewCreationToken token,
                   fuchsia::ui::views::ViewIdentityOnCreation view_identity,
                   fuchsia::ui::composition::ViewBoundProtocols protocols,
                   fidl::InterfaceRequest<fuchsia::ui::composition::ParentViewportWatcher>
                       parent_viewport_watcher) override;

  void CreateImage(fuchsia::ui::composition::ContentId image_id,
                   fuchsia::ui::composition::BufferCollectionImportToken import_token,
                   uint32_t vmo_index,
                   fuchsia::ui::composition::ImageProperties properties) override;

  void SetImageSampleRegion(fuchsia::ui::composition::ContentId image_id,
                            fuchsia::math::RectF rect) override;

  void SetImageDestinationSize(fuchsia::ui::composition::ContentId image_id,
                               fuchsia::math::SizeU size) override;

  void SetTranslation(fuchsia::ui::composition::TransformId transform_id,
                      fuchsia::math::Vec translation) override;

  void ReleaseImage(fuchsia::ui::composition::ContentId image_id) override;

  void SetContent(fuchsia::ui::composition::TransformId transform_id,
                  fuchsia::ui::composition::ContentId content_id) override;

  void Present(fuchsia::ui::composition::PresentArgs args) override;

  void NotImplemented_(const std::string& name) override {}

  // LocalComponentImpl implementation.
  void OnStart() override;

 private:
  struct Image {
    zx::eventpair import_token;
    uint32_t vmo_index;
    fuchsia::math::SizeU size;
    std::optional<fuchsia::math::RectF> sample_region;
    std::optional<fuchsia::math::SizeU> destination_size;
    // Format is checked once, the first time the image is hashed.
    mutable bool format_checked = false;
  };

  // A present waiting for its requested presentation time.
  struct QueuedPresent {
    // Image shown by this present, or nullopt if it shows a non-image (the black fill) or
    // changes no content.
    std::optional<uint64_t> image_id;
    bool changes_content;
    zx::time requested_presentation_time;
    std::vector<zx::event> release_fences;
    // Hash of the image's pixels when it was presented.
    uint64_t hash = 0;
  };

  // Applies every queued present whose time has come, then re-arms for the next one.
  void ApplyDuePresents();

  // Hashes the picture region of |image|, or returns nullopt (and fails the test) if the image's
  // buffers are not mapped.
  std::optional<uint64_t> HashImage(const Image& image, uint64_t* size_out);

  void CheckFormat(const Image& image, const FakeFlatlandAllocator::Collection& collection);

  static uint32_t BytesPerRow(const fuchsia::sysmem2::ImageFormatConstraints& constraints,
                              uint32_t width);

  async_dispatcher_t* dispatcher_;
  FakeFlatlandAllocator* allocator_;
  fidl::BindingSet<fuchsia::ui::composition::Flatland> bindings_;
  std::vector<std::unique_ptr<FakeParentViewportWatcher>> parent_viewport_watchers_;

  std::unordered_map<uint64_t, Image> images_;
  // Content of each transform, and translations, per the commands received so far.
  std::unordered_map<uint64_t, uint64_t> content_by_transform_;
  std::unordered_map<uint64_t, fuchsia::math::Vec> translation_by_transform_;
  // The image shown per the commands received so far: the one transform content that is an
  // image (the renderer's black fill is a filled rect), and that transform.
  std::optional<uint64_t> content_id_;
  uint64_t content_transform_id_ = 0;
  // Content as of the most recent present, to tell a frame change from a layout-only present.
  std::optional<uint64_t> presented_content_id_;

  std::deque<QueuedPresent> queue_;
  // Only the most recently posted apply task acts; earlier ones are stale.
  uint64_t apply_generation_ = 0;
  // The image on screen and its hash when it was presented, if the screen shows an image.
  std::optional<uint64_t> on_screen_image_id_;
  uint64_t on_screen_hash_ = 0;

  bool dump_expectations_ = false;
  std::optional<ExpectedFormat> expected_format_;
  std::vector<PacketInfo> expected_packets_info_;
  size_t next_expected_packet_ = 0;
  size_t frames_presented_ = 0;
  // Presentation time of the second frame, the first one placed by the timeline.
  zx::time timeline_origin_;
  zx::time prev_presentation_time_;
  bool expected_ = true;
};

}  // namespace test
}  // namespace media_player

#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_FLATLAND_H_
