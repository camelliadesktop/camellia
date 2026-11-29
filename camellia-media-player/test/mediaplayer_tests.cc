// Copyright 2016 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

#include <fuchsia/media/playback/cpp/fidl.h>
#include <fuchsia/ui/views/cpp/fidl.h>
#include <lib/sys/component/cpp/testing/realm_builder.h>
#include <lib/syslog/cpp/macros.h>
#include <zircon/time.h>

#include <array>
#include <memory>
#include <optional>
#include <queue>
#include <string_view>
#include <type_traits>

#include <camellia/media/playback/cpp/fidl.h>
#include <gtest/gtest.h>
#include <src/lib/testing/loop_fixture/real_loop_fixture.h>

#include "lib/async-loop/cpp/loop.h"
#include "lib/media/cpp/timeline_function.h"
#include "lib/media/cpp/type_converters.h"
#include "src/camellia/camellia-media-player/test/command_queue.h"
#include "src/camellia/camellia-media-player/test/fakes/fake_audio.h"
#include "src/camellia/camellia-media-player/test/fakes/fake_flatland.h"
#include "src/camellia/camellia-media-player/test/fakes/fake_sysmem.h"
#include "src/camellia/camellia-media-player/test/fakes/fake_wav_reader.h"
#include "src/camellia/camellia-media-player/test/sink_feeder.h"
#include "src/lib/fsl/io/fd.h"
#include "zircon/status.h"

namespace media_player {
namespace test {
using namespace component_testing;

static constexpr uint16_t kSamplesPerFrame = 2;      // Stereo
static constexpr uint32_t kFramesPerSecond = 48000;  // 48kHz
static constexpr size_t kSinkFeedSize = 65536;
static constexpr uint32_t kSinkFeedMaxPacketSize = 4096;
static constexpr uint32_t kSinkFeedMaxPacketCount = 10;
constexpr char kBearFilePath[] = "/pkg/data/media_test_data/bear.mp4";
constexpr char kOpusFilePath[] = "/pkg/data/media_test_data/sfx-opus-441.webm";
constexpr char kFormatClipDir[] = "/pkg/data/media_test_data/formats/";

// Format of the video images for bear.mp4. Decoders pad the coded height (720 -> 738); the
// renderer samples only the picture.
const FakeFlatland::ExpectedFormat kBearVideoFormat = {
    .pixel_format = fuchsia::images2::PixelFormat::NV12,
    .coded_size = {1280, 738},
    .bytes_per_row = 1280,
    .display_size = {1280, 720},
    // 16:9 letterboxed in the fake's 1024x768 view.
    .video_rect = fuchsia::math::RectU{.x = 0, .y = 96, .width = 1024, .height = 576},
};

// The same, after the NV12 allocation has failed and the decoder has fallen back to B8G8R8A8.
const FakeFlatland::ExpectedFormat kBearBgraVideoFormat = {
    .pixel_format = fuchsia::images2::PixelFormat::B8G8R8A8,
    .coded_size = {1280, 738},
    .bytes_per_row = 6144,  // 1280 * 4 rounded up to the fake's 2048-byte row alignment.
    .display_size = {1280, 720},
    .video_rect = fuchsia::math::RectU{.x = 0, .y = 96, .width = 1024, .height = 576},
};

// Base class for mediaplayer tests.
class MediaPlayerTests : public gtest::RealLoopFixture {
 protected:
  MediaPlayerTests()
      : fake_reader_(dispatcher()),
        fake_audio_owned_(std::make_unique<FakeAudio>(dispatcher())),
        fake_audio_(fake_audio_owned_.get()),
        fake_sysmem_owned_(std::make_unique<FakeSysmem>(dispatcher())),
        fake_sysmem_(fake_sysmem_owned_.get()),
        fake_flatland_allocator_owned_(std::make_unique<FakeFlatlandAllocator>(dispatcher())),
        fake_flatland_allocator_(fake_flatland_allocator_owned_.get()),
        fake_flatland_owned_(
            std::make_unique<FakeFlatland>(dispatcher(), fake_flatland_allocator_)),
        fake_flatland_(fake_flatland_owned_.get()) {}

  void SetUp() override {
    auto realm_builder = component_testing::RealmBuilder::Create();

    realm_builder.AddChild("mediaplayer", "#meta/camellia-media-player.cm");
    realm_builder.AddLocalChild("audio", [this]() {
      EXPECT_TRUE(!!fake_audio_owned_);
      return std::move(fake_audio_owned_);
    });
    realm_builder.AddLocalChild("sysmem", [this]() {
      EXPECT_TRUE(!!fake_sysmem_owned_);
      return std::move(fake_sysmem_owned_);
    });
    realm_builder.AddLocalChild("flatland", [this]() {
      EXPECT_TRUE(!!fake_flatland_owned_);
      return std::move(fake_flatland_owned_);
    });
    realm_builder.AddLocalChild("flatland_allocator", [this]() {
      EXPECT_TRUE(!!fake_flatland_allocator_owned_);
      return std::move(fake_flatland_allocator_owned_);
    });

    // Route camellia.media.playback.Player up to the parent
    realm_builder.AddRoute(component_testing::Route{
        .capabilities = {component_testing::Protocol{camellia::media::playback::Player::Name_}},
        .source = component_testing::ChildRef{"mediaplayer"},
        .targets = {component_testing::ParentRef{}}});

    // // Route fuchsia.media.Audio from audio child to mediaplayer child
    realm_builder.AddRoute(Route{.capabilities = {Protocol{fuchsia::media::Audio::Name_}},
                                 .source = ChildRef{"audio"},
                                 .targets = {ChildRef{"mediaplayer"}}});

    realm_builder.AddRoute(Route{.capabilities = {Protocol{"fuchsia.sysmem.Allocator"},
                                                  Protocol{"fuchsia.sysmem2.Allocator"}},
                                 .source = ChildRef{"sysmem"},
                                 .targets = {ChildRef{"mediaplayer"}}});

    realm_builder.AddRoute(Route{.capabilities = {Protocol{"fuchsia.sysmem2.Allocator"}},
                                 .source = ChildRef{"sysmem"},
                                 .targets = {ChildRef{"flatland_allocator"}}});

    realm_builder.AddRoute(Route{.capabilities = {Protocol{"fuchsia.ui.composition.Flatland"}},
                                 .source = ChildRef{"flatland"},
                                 .targets = {ChildRef{"mediaplayer"}}});

    realm_builder.AddRoute(Route{.capabilities = {Protocol{"fuchsia.ui.composition.Allocator"}},
                                 .source = ChildRef{"flatland_allocator"},
                                 .targets = {ChildRef{"mediaplayer"}}});

    realm_builder.AddRoute(Route{.capabilities =
                                     {
                                         Protocol{"fuchsia.logger.LogSink"},
                                         Protocol{"fuchsia.tracing.provider.Registry"},
                                     },
                                 .source = ParentRef(),
                                 .targets = {ChildRef{"mediaplayer"}}});

    Protocol role_manager_cap;
    role_manager_cap.name = "fuchsia.scheduler.RoleManager";
    role_manager_cap.availability = fuchsia::component::decl::Availability::OPTIONAL;

    realm_builder.AddRoute(Route{.capabilities = {role_manager_cap},
                                 .source = ParentRef(),
                                 .targets = {ChildRef{"mediaplayer"}}});

    realm_ = realm_builder.Build(dispatcher());

    zx_status_t const status = realm_->component().Connect(player_.NewRequest());

    FX_CHECK(status == ZX_OK);

    commands_.Init(player_.get());

    player_.set_error_handler([this](zx_status_t status) {
      FX_LOGS(ERROR) << "Player connection closed, status " << zx_status_get_string(status) << ".";
      player_connection_closed_ = true;
      QuitLoop();
    });

    player_.events().OnStatusChanged = [this](fuchsia::media::playback::PlayerStatus status) {
      commands_.NotifyStatusChanged(status);
      last_status_ = std::move(status);
    };
  }

  void TearDown() override {
    EXPECT_FALSE(player_connection_closed_);
    player_ = nullptr;
    // Wait for realm to teardown before fakes, so we don't end up with crashes that lead to flakes.
    bool done = false;
    realm_->Teardown([&](fit::result<fuchsia::component::Error> err) { done = true; });
    RunLoopUntil([&]() { return done; });
  }

  zx::vmo CreateVmo(size_t size) {
    zx::vmo result;
    zx_status_t status = zx::vmo::create(size, 0, &result);
    FX_CHECK(status == ZX_OK);
    return result;
  }

  // Queues commands to wait for end of stream and to call |QuitLoop|.
  void QuitOnEndOfStream() {
    commands_.WaitForEndOfStream();
    commands_.Invoke([this]() { QuitLoop(); });
  }

  // Executes queued commands
  void Execute() {
    commands_.Execute();
    RunLoop();
  }

  // Plays one of the synthetic pixel-format clips (test/data) silently to the end, with sysmem
  // allocating whatever is asked for (optionally rejecting |reject| to force the BGRA fallback),
  // and checks every presented frame.
  void PlayFormatClip(const std::string& name, const FakeFlatland::ExpectedFormat& format,
                      std::vector<PacketInfo> frames,
                      std::optional<fuchsia::sysmem::PixelFormatType> reject = std::nullopt) {
    fake_sysmem_->SetAutoAllocate(reject);
    fake_flatland_->SetExpectations(format, std::move(frames));

    CreateView();
    commands_.SetFile(std::string(kFormatClipDir) + name, true);  // true -> silent
    commands_.Play();
    QuitOnEndOfStream();
    Execute();

    EXPECT_TRUE(fake_flatland_->expected());
    EXPECT_TRUE(fake_sysmem_->expected());
    EXPECT_TRUE(!last_status_ || !last_status_->problem);
  }

  // Plays a clip whose video the player cannot decode or display, and expects it to say so with
  // PROBLEM_VIDEO_ENCODING_NOT_SUPPORTED rather than crash or hang.
  void ExpectVideoNotSupported(const std::string& name) {
    fake_sysmem_->SetAutoAllocate();

    CreateView();
    commands_.SetFile(std::string(kFormatClipDir) + name, true);  // true -> silent
    commands_.Play();
    commands_.WaitForProblem();
    commands_.Invoke([this]() { QuitLoop(); });
    Execute();

    ASSERT_TRUE(last_status_);
    ASSERT_TRUE(last_status_->problem);
    EXPECT_EQ(last_status_->problem->type,
              fuchsia::media::playback::PROBLEM_VIDEO_ENCODING_NOT_SUPPORTED);
  }

  // Creates a view.
  void CreateView() {
    fuchsia::ui::views::ViewCreationToken view_token;
    fuchsia::ui::views::ViewportCreationToken viewport_token;
    auto status = zx::channel::create(0, &view_token.value, &viewport_token.value);
    FX_CHECK(status == ZX_OK);
    player_->CreateView2(std::move(view_token));
    viewport_creation_token_ = std::move(viewport_token);
  }

  std::list<std::unique_ptr<FakeSysmem::Expectations>> BlackImageSysmemExpectations();
  std::list<std::unique_ptr<FakeSysmem::Expectations>> BearVideoImageSysmemExpectations();
  std::list<std::unique_ptr<FakeSysmem::Expectations>> BearSysmemExpectations();
  std::list<std::unique_ptr<FakeSysmem::Expectations>> BearBgraFallbackSysmemExpectations();

  FakeWavReader fake_reader_;
  std::unique_ptr<FakeAudio> fake_audio_owned_;
  FakeAudio* fake_audio_;
  std::unique_ptr<FakeSysmem> fake_sysmem_owned_;
  FakeSysmem* fake_sysmem_;
  std::unique_ptr<FakeFlatlandAllocator> fake_flatland_allocator_owned_;
  FakeFlatlandAllocator* fake_flatland_allocator_;
  std::unique_ptr<FakeFlatland> fake_flatland_owned_;
  FakeFlatland* fake_flatland_;
  std::optional<component_testing::RealmRoot> realm_;

  camellia::media::playback::PlayerPtr player_;
  bool player_connection_closed_ = false;
  std::optional<fuchsia::media::playback::PlayerStatus> last_status_;

  fuchsia::ui::views::ViewportCreationToken viewport_creation_token_;
  bool sink_connection_closed_ = false;
  SinkFeeder sink_feeder_;
  CommandQueue commands_;
};

std::list<std::unique_ptr<FakeSysmem::Expectations>>
MediaPlayerTests::BlackImageSysmemExpectations() {
  std::list<std::unique_ptr<FakeSysmem::Expectations>> result;
  result.push_back(
      std::make_unique<FakeSysmem::Expectations>(FakeSysmem::Expectations{
          .constraints_ =
              {fuchsia::sysmem::BufferCollectionConstraints{
                   .usage =
                       {
                           .cpu =
                               fuchsia::sysmem::cpuUsageRead | fuchsia::sysmem::cpuUsageReadOften |
                               fuchsia::sysmem::cpuUsageWrite | fuchsia::sysmem::cpuUsageWriteOften,
                       },
                   .min_buffer_count = 1,
                   .has_buffer_memory_constraints = true,
                   .buffer_memory_constraints =
                       {
                           .min_size_bytes = 16,
                           .ram_domain_supported =
                               true,
                       },
                   .image_format_constraints_count = 1,
                   .image_format_constraints =
                       {
                           fuchsia::sysmem::ImageFormatConstraints{
                               .pixel_format = {.type = fuchsia::sysmem::PixelFormatType::R8G8B8A8},
                               .color_spaces_count = 1,
                               .color_space =
                                   {
                                       fuchsia::sysmem::ColorSpace{
                                           .type = fuchsia::sysmem::ColorSpaceType::SRGB},
                                   },
                               .required_min_coded_width = 2,
                               .required_max_coded_width = 2,
                               .required_min_coded_height = 2,
                               .required_max_coded_height = 2,
                           },
                       },
               },
               fuchsia::sysmem::BufferCollectionConstraints{
                   .usage =
                       {
                           .cpu =
                               fuchsia::sysmem::cpuUsageRead | fuchsia::sysmem::cpuUsageReadOften,
                       },
                   .has_buffer_memory_constraints = true,
                   .buffer_memory_constraints =
                       {
                           .ram_domain_supported = true,
                       },
               }},
          .collection_info_ =
              {
                  .buffer_count = 2,
                  .settings = {.buffer_settings =
                                   {
                                       .size_bytes = 128,
                                       .coherency_domain = fuchsia::sysmem::CoherencyDomain::RAM,
                                       .heap = fuchsia::sysmem::HeapType::SYSTEM_RAM,
                                   },
                               .has_image_format_constraints = true,
                               .image_format_constraints =
                                   {
                                       .pixel_format =
                                           {.type = fuchsia::sysmem::PixelFormatType::R8G8B8A8},
                                       .color_spaces_count = 1,
                                       .color_space =
                                           {
                                               fuchsia::sysmem::ColorSpace{
                                                   .type = fuchsia::sysmem::ColorSpaceType::SRGB}},
                                       .min_coded_width = 0,
                                       .max_coded_width = 16384,
                                       .min_coded_height = 0,
                                       .max_coded_height = 16384,
                                       .min_bytes_per_row = 4,
                                       .max_bytes_per_row = 4294967295,
                                       .bytes_per_row_divisor = 64,
                                       .start_offset_divisor = 4,
                                       .required_min_coded_width = 2,
                                       .required_max_coded_width = 2,
                                       .required_min_coded_height = 2,
                                       .required_max_coded_height = 2,
                                       .required_min_bytes_per_row = 4294967295,
                                       .required_max_bytes_per_row = 0,
                                   }},
                  .buffers =
                      {
                          fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(4096)},
                          fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(4096)},
                      },
              }}));

  return result;
}

std::list<std::unique_ptr<FakeSysmem::Expectations>>
MediaPlayerTests::BearVideoImageSysmemExpectations() {
  std::list<std::unique_ptr<FakeSysmem::Expectations>> result;

  // Video buffers
  result.push_back(std::make_unique<FakeSysmem::Expectations>(FakeSysmem::Expectations{
      .constraints_ =
          {fuchsia::sysmem::BufferCollectionConstraints{
               .usage =
                   {
                       .cpu = fuchsia::sysmem::cpuUsageRead | fuchsia::sysmem::cpuUsageReadOften,
                   },
               .has_buffer_memory_constraints = true,
               .buffer_memory_constraints =
                   {
                       .ram_domain_supported = true,
                   },
           },
           fuchsia::sysmem::BufferCollectionConstraints{
               .usage =
                   {
                       .cpu = fuchsia::sysmem::cpuUsageWrite |
                              fuchsia::sysmem::cpuUsageWriteOften,
                   },
               .min_buffer_count_for_camping = 6,
               .has_buffer_memory_constraints = true,
               .buffer_memory_constraints =
                   {
                       .min_size_bytes = 1416960,
                       .ram_domain_supported = true,
                   },
               .image_format_constraints_count = 1,
               .image_format_constraints =
                   {
                       fuchsia::sysmem::ImageFormatConstraints{
                           .pixel_format = {.type = fuchsia::sysmem::PixelFormatType::NV12},
                           .color_spaces_count = 1,
                           .color_space =
                               {
                                   fuchsia::sysmem::ColorSpace{
                                       .type = fuchsia::sysmem::ColorSpaceType::REC709},
                               },
                           .required_min_coded_width = 1280,
                           .required_max_coded_width = 1280,
                           .required_min_coded_height = 738,
                           .required_max_coded_height = 738,
                       },
                   },
           }},
      .collection_info_ =
          {
              .buffer_count = 8,
              .settings = {.buffer_settings =
                               {
                                   .size_bytes = 1416960,
                                   .coherency_domain = fuchsia::sysmem::CoherencyDomain::RAM,
                                   .heap = fuchsia::sysmem::HeapType::SYSTEM_RAM,
                               },
                           .has_image_format_constraints = true,
                           .image_format_constraints =
                               {
                                   .pixel_format = {.type = fuchsia::sysmem::PixelFormatType::NV12},
                                   .color_spaces_count = 1,
                                   .color_space =
                                       {
                                           fuchsia::sysmem::ColorSpace{
                                               .type = fuchsia::sysmem::ColorSpaceType::REC709}},
                                   .min_coded_width = 0,
                                   .max_coded_width = 16384,
                                   .min_coded_height = 0,
                                   .max_coded_height = 16384,
                                   .min_bytes_per_row = 4,
                                   .max_bytes_per_row = 4294967295,
                                   .coded_width_divisor = 2,
                                   .coded_height_divisor = 2,
                                   .bytes_per_row_divisor = 16,
                                   .start_offset_divisor = 2,
                                   .required_min_coded_width = 1280,
                                   .required_max_coded_width = 1280,
                                   .required_min_coded_height = 738,
                                   .required_max_coded_height = 738,
                                   .required_min_bytes_per_row = 4294967295,
                                   .required_max_bytes_per_row = 0,
                               }},
              .buffers =
                  {
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                      fuchsia::sysmem::VmoBuffer{.vmo = CreateVmo(1417216)},
                  },
          }}));

  return result;
}

std::list<std::unique_ptr<FakeSysmem::Expectations>> MediaPlayerTests::BearSysmemExpectations() {
  return BearVideoImageSysmemExpectations();
}

// The NV12 allocation fails, as it does on FEMU (goldfish Vulkan cannot sample NV12), and the
// decoder retries with B8G8R8A8. The BGRA allocation also demands 2048-byte-aligned rows, as a
// compositor may, so the decoder must write at sysmem's 6144-byte stride rather than its own
// 5120: the frame hashes cover only the picture, so a decoder that ignored the stride would shear
// every row and fail them.
std::list<std::unique_ptr<FakeSysmem::Expectations>>
MediaPlayerTests::BearBgraFallbackSysmemExpectations() {
  constexpr uint32_t kBgraMinSize = 1280 * 738 * 4;
  constexpr uint32_t kBgraSize = 6144 * 738;

  auto result = BearVideoImageSysmemExpectations();
  FX_CHECK(result.size() == 1);
  result.front()->fail_allocation_ = true;

  auto
      bgra =
          std::make_unique<FakeSysmem::Expectations>(
              FakeSysmem::Expectations{
                  .constraints_ =
                      {
                          fuchsia::sysmem::BufferCollectionConstraints{
                              .usage = {.cpu = fuchsia::sysmem::cpuUsageRead |
                                               fuchsia::sysmem::cpuUsageReadOften},
                              .has_buffer_memory_constraints = true,
                              .buffer_memory_constraints = {.ram_domain_supported = true},
                          },
                          fuchsia::sysmem::BufferCollectionConstraints{
                              .usage =
                                  {.cpu = fuchsia::sysmem::cpuUsageWrite | fuchsia::sysmem::cpuUsageWriteOften},
                              .min_buffer_count_for_camping = 6,
                              .has_buffer_memory_constraints = true,
                              .buffer_memory_constraints = {.min_size_bytes = kBgraMinSize,
                                                            .ram_domain_supported = true},
                              .image_format_constraints_count = 1,
                              .image_format_constraints =
                                  {
                                      fuchsia::
                                          sysmem::ImageFormatConstraints{
                                              .pixel_format = {.type =
                                                                   fuchsia::
                                                                       sysmem::PixelFormatType::BGRA32},
                                              .color_spaces_count = 1,
                                              .color_space = {fuchsia::
                                                                  sysmem::ColorSpace{.type = fuchsia::sysmem::ColorSpaceType::SRGB}},
                                              .required_min_coded_width = 1280,
                                              .required_max_coded_width = 1280,
                                              .required_min_coded_height = 738,
                                              .required_max_coded_height = 738,
                                          },
                                  },
                          }},
                  .collection_info_ =
                      {
                          .buffer_count = 8,
                          .settings =
                              {
                                  .buffer_settings =
                                      {
                                          .size_bytes = kBgraSize,
                                          .coherency_domain = fuchsia::sysmem::CoherencyDomain::RAM,
                                          .heap = fuchsia::sysmem::HeapType::SYSTEM_RAM,
                                      },
                                  .has_image_format_constraints = true,
                                  .image_format_constraints =
                                      {
                                          .pixel_format =
                                              {.type = fuchsia::sysmem::PixelFormatType::BGRA32},
                                          .color_spaces_count = 1,
                                          .color_space =
                                              {
                                                  fuchsia::sysmem::ColorSpace{
                                                      .type = fuchsia::sysmem::ColorSpaceType::
                                                          SRGB}},
                                          .min_coded_width = 0,
                                          .max_coded_width = 16384,
                                          .min_coded_height = 0,
                                          .max_coded_height = 16384,
                                          .min_bytes_per_row = 4,
                                          .max_bytes_per_row = 4294967295,
                                          .coded_width_divisor = 1,
                                          .coded_height_divisor = 1,
                                          .bytes_per_row_divisor = 2048,
                                          .start_offset_divisor = 4,
                                          .required_min_coded_width = 1280,
                                          .required_max_coded_width = 1280,
                                          .required_min_coded_height = 738,
                                          .required_max_coded_height = 738,
                                          .required_min_bytes_per_row = 4294967295,
                                          .required_max_bytes_per_row = 0,
                                      }},
                      },
              });
  for (uint32_t i = 0; i < bgra->collection_info_.buffer_count; ++i) {
    bgra->collection_info_.buffers[i].vmo = CreateVmo(kBgraSize);
  }
  result.push_back(std::move(bgra));

  return result;
}

// Play a synthetic WAV file from beginning to end.
TEST_F(MediaPlayerTests, PlayWav) {
  fake_audio_->renderer().ExpectPackets({{0, 4096, 0x20c39d1e31991800},
                                         {1024, 4096, 0xeaf137125d313800},
                                         {2048, 4096, 0x6162095671991800},
                                         {3072, 4096, 0x36e551c7dd41f800},
                                         {4096, 4096, 0x23dcbf6fb1991800},
                                         {5120, 4096, 0xee0a5963dd313800},
                                         {6144, 4096, 0x647b2ba7f1991800},
                                         {7168, 4096, 0x39fe74195d41f800},
                                         {8192, 4096, 0xb3de76b931991800},
                                         {9216, 4096, 0x7e0c10ad5d313800},
                                         {10240, 4096, 0xf47ce2f171991800},
                                         {11264, 4096, 0xca002b62dd41f800},
                                         {12288, 4096, 0xb6f7990ab1991800},
                                         {13312, 4096, 0x812532fedd313800},
                                         {14336, 4096, 0xf7960542f1991800},
                                         {15360, 4052, 0x7308a9824acbd5ea}});

  fuchsia::media::playback::SeekingReaderPtr fake_reader_ptr;
  fidl::InterfaceRequest<fuchsia::media::playback::SeekingReader> reader_request =
      fake_reader_ptr.NewRequest();
  fake_reader_.Bind(std::move(reader_request));

  fuchsia::media::playback::SourcePtr source;
  player_->CreateReaderSource(std::move(fake_reader_ptr), source.NewRequest());
  player_->SetSource(std::move(source));

  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
}

// Play a synthetic WAV file from beginning to end, delaying the retirement of
// the last packet to simulate delayed end-of-stream recognition.
// TODO(fxbug.dev/35616): Flaking.
TEST_F(MediaPlayerTests, PlayWavDelayEos) {
  fake_audio_->renderer().ExpectPackets({{0, 4096, 0x20c39d1e31991800},
                                         {1024, 4096, 0xeaf137125d313800},
                                         {2048, 4096, 0x6162095671991800},
                                         {3072, 4096, 0x36e551c7dd41f800},
                                         {4096, 4096, 0x23dcbf6fb1991800},
                                         {5120, 4096, 0xee0a5963dd313800},
                                         {6144, 4096, 0x647b2ba7f1991800},
                                         {7168, 4096, 0x39fe74195d41f800},
                                         {8192, 4096, 0xb3de76b931991800},
                                         {9216, 4096, 0x7e0c10ad5d313800},
                                         {10240, 4096, 0xf47ce2f171991800},
                                         {11264, 4096, 0xca002b62dd41f800},
                                         {12288, 4096, 0xb6f7990ab1991800},
                                         {13312, 4096, 0x812532fedd313800},
                                         {14336, 4096, 0xf7960542f1991800},
                                         {15360, 4052, 0x7308a9824acbd5ea}});

  fuchsia::media::playback::SeekingReaderPtr fake_reader_ptr;
  fidl::InterfaceRequest<fuchsia::media::playback::SeekingReader> reader_request =
      fake_reader_ptr.NewRequest();
  fake_reader_.Bind(std::move(reader_request));

  fuchsia::media::playback::SourcePtr source;
  player_->CreateReaderSource(std::move(fake_reader_ptr), source.NewRequest());
  player_->SetSource(std::move(source));

  fake_audio_->renderer().DelayPacketRetirement(15360);

  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
}

// Play a synthetic WAV file from beginning to end, retaining packets. This
// tests the ability of the player to handle the case in which the audio
// renderer is holding on to packets for too long.
TEST_F(MediaPlayerTests, PlayWavRetainPackets) {
  fake_audio_->renderer().SetRetainPackets(true);
  fake_audio_->renderer().ExpectPackets({
      {0, 4096, 0x20c39d1e31991800},     {1024, 4096, 0xeaf137125d313800},
      {2048, 4096, 0x6162095671991800},  {3072, 4096, 0x36e551c7dd41f800},
      {4096, 4096, 0x23dcbf6fb1991800},  {5120, 4096, 0xee0a5963dd313800},
      {6144, 4096, 0x647b2ba7f1991800},  {7168, 4096, 0x39fe74195d41f800},
      {8192, 4096, 0xb3de76b931991800},  {9216, 4096, 0x7e0c10ad5d313800},
      {10240, 4096, 0xf47ce2f171991800}, {11264, 4096, 0xca002b62dd41f800},
      {12288, 4096, 0xb6f7990ab1991800}, {13312, 4096, 0x812532fedd313800},
      {14336, 4096, 0xf7960542f1991800}, {15360, 4096, 0x5cdf188f881c7800},
      {16384, 4096, 0x20c39d1e31991800}, {17408, 4096, 0xeaf137125d313800},
      {18432, 4096, 0x6162095671991800}, {19456, 4096, 0x36e551c7dd41f800},
      {20480, 4096, 0x23dcbf6fb1991800}, {21504, 4096, 0xee0a5963dd313800},
      {22528, 4096, 0x647b2ba7f1991800}, {23552, 4096, 0x39fe74195d41f800},
      {24576, 4096, 0xb3de76b931991800}, {25600, 4096, 0x7e0c10ad5d313800},
      {26624, 4096, 0xf47ce2f171991800}, {27648, 4096, 0xca002b62dd41f800},
      {28672, 4096, 0xb6f7990ab1991800}, {29696, 4096, 0x812532fedd313800},
      {30720, 4096, 0xf7960542f1991800}, {31744, 4096, 0x5cdf188f881c7800},
      {32768, 4096, 0x20c39d1e31991800}, {33792, 4096, 0xeaf137125d313800},
      {34816, 4096, 0x6162095671991800}, {35840, 4096, 0x36e551c7dd41f800},
      {36864, 4096, 0x23dcbf6fb1991800}, {37888, 4096, 0xee0a5963dd313800},
      {38912, 4096, 0x647b2ba7f1991800}, {39936, 4096, 0x39fe74195d41f800},
      {40960, 4096, 0xb3de76b931991800}, {41984, 4096, 0x7e0c10ad5d313800},
      {43008, 4096, 0xf47ce2f171991800}, {44032, 4096, 0xca002b62dd41f800},
      {45056, 4096, 0xb6f7990ab1991800}, {46080, 4096, 0x812532fedd313800},
      {47104, 4096, 0xf7960542f1991800}, {48128, 4096, 0x5cdf188f881c7800},
      {49152, 4096, 0x20c39d1e31991800}, {50176, 4096, 0xeaf137125d313800},
      {51200, 4096, 0x6162095671991800}, {52224, 4096, 0x36e551c7dd41f800},
      {53248, 4096, 0x23dcbf6fb1991800}, {54272, 4096, 0xee0a5963dd313800},
      {55296, 4096, 0x647b2ba7f1991800}, {56320, 4096, 0x39fe74195d41f800},
      {57344, 4096, 0xb3de76b931991800}, {58368, 4096, 0x7e0c10ad5d313800},
      {59392, 4096, 0xf47ce2f171991800}, {60416, 4096, 0xca002b62dd41f800},
      {61440, 4096, 0xb6f7990ab1991800}, {62464, 4096, 0x812532fedd313800},
      {63488, 2004, 0xfbff1847deca6dea},
  });

  fuchsia::media::playback::SeekingReaderPtr fake_reader_ptr;
  fidl::InterfaceRequest<fuchsia::media::playback::SeekingReader> reader_request =
      fake_reader_ptr.NewRequest();
  fake_reader_.Bind(std::move(reader_request));

  // Need more than 1s of data.
  fake_reader_.SetSize(256000);

  fuchsia::media::playback::SourcePtr source;
  player_->CreateReaderSource(std::move(fake_reader_ptr), source.NewRequest());
  player_->SetSource(std::move(source));

  commands_.Play();

  // Wait a bit.
  commands_.Sleep(zx::sec(2));

  commands_.Invoke([this]() {
    // We should not be at end-of-stream in spite of waiting long enough, because the pipeline
    // has been stalled by the renderer retaining packets.
    EXPECT_FALSE(commands_.at_end_of_stream());

    // Retire packets.
    fake_audio_->renderer().SetRetainPackets(false);
  });

  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
}

// Play a short synthetic WAV file from beginning to end, retaining packets. This
// tests the ability of the player to handle the case in which the audio
// renderer not retiring packets, but all of the audio content fits into the
// payload VMO.
TEST_F(MediaPlayerTests, PlayShortWavRetainPackets) {
  fake_audio_->renderer().SetRetainPackets(true);
  fake_audio_->renderer().ExpectPackets({{0, 4096, 0x20c39d1e31991800},
                                         {1024, 4096, 0xeaf137125d313800},
                                         {2048, 4096, 0x6162095671991800},
                                         {3072, 4096, 0x36e551c7dd41f800},
                                         {4096, 4096, 0x23dcbf6fb1991800},
                                         {5120, 4096, 0xee0a5963dd313800},
                                         {6144, 4096, 0x647b2ba7f1991800},
                                         {7168, 4096, 0x39fe74195d41f800},
                                         {8192, 4096, 0xb3de76b931991800},
                                         {9216, 4096, 0x7e0c10ad5d313800},
                                         {10240, 4096, 0xf47ce2f171991800},
                                         {11264, 4096, 0xca002b62dd41f800},
                                         {12288, 4096, 0xb6f7990ab1991800},
                                         {13312, 4096, 0x812532fedd313800},
                                         {14336, 4096, 0xf7960542f1991800},
                                         {15360, 4052, 0x7308a9824acbd5ea}});

  fuchsia::media::playback::SeekingReaderPtr fake_reader_ptr;
  fidl::InterfaceRequest<fuchsia::media::playback::SeekingReader> reader_request =
      fake_reader_ptr.NewRequest();
  fake_reader_.Bind(std::move(reader_request));

  fuchsia::media::playback::SourcePtr source;
  player_->CreateReaderSource(std::move(fake_reader_ptr), source.NewRequest());
  player_->SetSource(std::move(source));

  commands_.Play();

  // Wait a bit.
  commands_.Sleep(zx::sec(2));

  commands_.Invoke([this]() {
    // We should not be at end-of-stream in spite of waiting long enough, because the pipeline
    // has been stalled by the renderer retaining packets.
    EXPECT_FALSE(commands_.at_end_of_stream());

    // Retire packets.
    fake_audio_->renderer().SetRetainPackets(false);
  });

  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
}

// Opens an SBC elementary stream using |ElementarySource|.
TEST_F(MediaPlayerTests, ElementarySourceWithSBC) {
  fuchsia::media::playback::ElementarySourcePtr elementary_source;
  player_->CreateElementarySource(1, false, false, nullptr, elementary_source.NewRequest());

  fuchsia::media::AudioStreamType audio_stream_type;
  audio_stream_type.sample_format = fuchsia::media::AudioSampleFormat::SIGNED_16;
  audio_stream_type.channels = kSamplesPerFrame;
  audio_stream_type.frames_per_second = kFramesPerSecond;
  fuchsia::media::StreamType stream_type;
  stream_type.medium_specific.set_audio(std::move(audio_stream_type));
  stream_type.encoding = fuchsia::media::AUDIO_ENCODING_SBC;

  fuchsia::media::SimpleStreamSinkPtr sink;
  elementary_source->AddStream(std::move(stream_type), kFramesPerSecond, 1, sink.NewRequest());
  sink.set_error_handler([this](zx_status_t status) {
    FX_LOGS(ERROR) << "SimpleStreamSink connection closed.";
    sink_connection_closed_ = true;
    QuitLoop();
  });

  // Here we're upcasting from a
  // |fidl::InterfaceHandle<fuchsia::media::playback::ElementarySource>| to a
  // |fidl::InterfaceHandle<fuchsia::media::playback::Source>| the only way we
  // currently can. The compiler has no way of knowing whether this is
  // legit.
  // TODO(fxbug.dev/7664): Do this safely once fxbug.dev/7664 is fixed.
  player_->SetSource(fidl::InterfaceHandle<fuchsia::media::playback::Source>(
      elementary_source.Unbind().TakeChannel()));

  commands_.WaitForAudioConnected();
  commands_.Invoke([this]() { QuitLoop(); });

  Execute();
  EXPECT_FALSE(sink_connection_closed_);
}

// Opens an AAC elementary stream using |ElementarySource|.
TEST_F(MediaPlayerTests, ElementarySourceWithAAC) {
  fuchsia::media::playback::ElementarySourcePtr elementary_source;
  player_->CreateElementarySource(1, false, false, nullptr, elementary_source.NewRequest());

  fuchsia::media::AudioStreamType audio_stream_type;
  audio_stream_type.sample_format = fuchsia::media::AudioSampleFormat::SIGNED_16;
  audio_stream_type.channels = kSamplesPerFrame;
  audio_stream_type.frames_per_second = kFramesPerSecond;
  fuchsia::media::StreamType stream_type;
  stream_type.medium_specific.set_audio(std::move(audio_stream_type));
  stream_type.encoding = fuchsia::media::AUDIO_ENCODING_AAC;

  fuchsia::media::SimpleStreamSinkPtr sink;
  elementary_source->AddStream(std::move(stream_type), kFramesPerSecond, 1, sink.NewRequest());
  sink.set_error_handler([this](zx_status_t status) {
    FX_LOGS(ERROR) << "SimpleStreamSink connection closed.";
    sink_connection_closed_ = true;
    QuitLoop();
  });

  // Here we're upcasting from a
  // |fidl::InterfaceHandle<fuchsia::media::playback::ElementarySource>| to a
  // |fidl::InterfaceHandle<fuchsia::media::playback::Source>| the only way we
  // currently can. The compiler has no way of knowing whether this is
  // legit.
  // TODO(fxbug.dev/7664): Do this safely once fxbug.dev/7664 is fixed.
  player_->SetSource(fidl::InterfaceHandle<fuchsia::media::playback::Source>(
      elementary_source.Unbind().TakeChannel()));

  commands_.WaitForAudioConnected();
  commands_.Invoke([this]() { QuitLoop(); });

  Execute();
  EXPECT_FALSE(sink_connection_closed_);
}

// Opens an AACLATM elementary stream using |ElementarySource|.
TEST_F(MediaPlayerTests, ElementarySourceWithAACLATM) {
  fuchsia::media::playback::ElementarySourcePtr elementary_source;
  player_->CreateElementarySource(1, false, false, nullptr, elementary_source.NewRequest());

  fuchsia::media::AudioStreamType audio_stream_type;
  audio_stream_type.sample_format = fuchsia::media::AudioSampleFormat::SIGNED_16;
  audio_stream_type.channels = kSamplesPerFrame;
  audio_stream_type.frames_per_second = kFramesPerSecond;
  fuchsia::media::StreamType stream_type;
  stream_type.medium_specific.set_audio(std::move(audio_stream_type));
  stream_type.encoding = fuchsia::media::AUDIO_ENCODING_AACLATM;

  fuchsia::media::SimpleStreamSinkPtr sink;
  elementary_source->AddStream(std::move(stream_type), kFramesPerSecond, 1, sink.NewRequest());
  sink.set_error_handler([this](zx_status_t status) {
    FX_LOGS(ERROR) << "SimpleStreamSink connection closed.";
    sink_connection_closed_ = true;
    QuitLoop();
  });

  // Here we're upcasting from a
  // |fidl::InterfaceHandle<fuchsia::media::playback::ElementarySource>| to a
  // |fidl::InterfaceHandle<fuchsia::media::playback::Source>| the only way we
  // currently can. The compiler has no way of knowing whether this is
  // legit.
  // TODO(fxbug.dev/7664): Do this safely once fxbug.dev/7664 is fixed.
  player_->SetSource(fidl::InterfaceHandle<fuchsia::media::playback::Source>(
      elementary_source.Unbind().TakeChannel()));

  commands_.WaitForAudioConnected();
  commands_.Invoke([this]() { QuitLoop(); });

  Execute();
  EXPECT_FALSE(sink_connection_closed_);
}

// Tries to open a bogus elementary stream using |ElementarySource|.
TEST_F(MediaPlayerTests, ElementarySourceWithBogus) {
  fuchsia::media::playback::ElementarySourcePtr elementary_source;
  player_->CreateElementarySource(1, false, false, nullptr, elementary_source.NewRequest());

  fuchsia::media::AudioStreamType audio_stream_type;
  audio_stream_type.sample_format = fuchsia::media::AudioSampleFormat::SIGNED_16;
  audio_stream_type.channels = kSamplesPerFrame;
  audio_stream_type.frames_per_second = kFramesPerSecond;
  fuchsia::media::StreamType stream_type;
  stream_type.medium_specific.set_audio(std::move(audio_stream_type));
  stream_type.encoding = "bogus encoding";

  fuchsia::media::SimpleStreamSinkPtr sink;
  elementary_source->AddStream(std::move(stream_type), kFramesPerSecond, 1, sink.NewRequest());
  sink.set_error_handler([this](zx_status_t status) {
    FX_LOGS(ERROR) << "SimpleStreamSink connection closed.";
    sink_connection_closed_ = true;
    QuitLoop();
  });

  // Here we're upcasting from a
  // |fidl::InterfaceHandle<fuchsia::media::playback::ElementarySource>| to a
  // |fidl::InterfaceHandle<fuchsia::media::playback::Source>| the only way we
  // currently can. The compiler has no way of knowing whether this is
  // legit.
  // TODO(fxbug.dev/7664): Do this safely once is fixed.
  player_->SetSource(fidl::InterfaceHandle<fuchsia::media::playback::Source>(
      elementary_source.Unbind().TakeChannel()));

  commands_.WaitForProblem();
  commands_.Invoke([this]() { QuitLoop(); });

  Execute();
  EXPECT_FALSE(sink_connection_closed_);
}

// Play a real A/V file from beginning to end.
TEST_F(MediaPlayerTests, PlayBear) {
  fake_sysmem_->SetExpectations(BearSysmemExpectations());

  // ARM64 hashes
  fake_audio_->renderer().ExpectPackets(
      {{1024, 8192, 0xe378bf675ba71490},   {2048, 8192, 0x5f7fc82beb8b4b74},
       {3072, 8192, 0xb25935423814b8a6},   {4096, 8192, 0xc9fb1d58b0bde3f6},
       {5120, 8192, 0xb896f085158b4586},   {6144, 8192, 0x0fd4218f2faef458},
       {7168, 8192, 0x4f8116da4dc6b28a},   {8192, 8192, 0x32091a93269776fc},
       {9216, 8192, 0x4f7e9d36ec1b8b4e},   {10240, 8192, 0xad8ed32d90242ae0},
       {11264, 8192, 0x49f1a268c9cff980},  {12288, 8192, 0x64742cd58ac6c22e},
       {13312, 8192, 0x72079f9f21705496},  {14336, 8192, 0xc323f949fe02e528},
       {15360, 8192, 0xd50113f31abc80bc},  {16384, 8192, 0xa6474b0944bef530},
       {17408, 8192, 0x586ff0bb43d38cf4},  {18432, 8192, 0xb3ab96f86039eef6},
       {19456, 8192, 0x19d0d34a083ee8ec},  {20480, 8192, 0x4e534dbfdfc34710},
       {21504, 8192, 0x8f33738d2347df2a},  {22528, 8192, 0x524c8b4b9429f554},
       {23552, 8192, 0x8215f88c173ccfac},  {24576, 8192, 0x8ecd0819bc5eb5ee},
       {25600, 8192, 0xd452486f6ec7e774},  {26624, 8192, 0x2e5bc5f378b5823c},
       {27648, 8192, 0x34031a02410688fa},  {28672, 8192, 0x350321100c085212},
       {29696, 8192, 0x4fdbcdfeebde00ca},  {30720, 8192, 0x0d054da954b2c35a},
       {31744, 8192, 0x0443303df505c864},  {32768, 8192, 0x3e7706767fc93696},
       {33792, 8192, 0x5f555df0ee0e68ce},  {34816, 8192, 0x40b62bd3de931d94},
       {35840, 8192, 0xd73efaddd2c31ca0},  {36864, 8192, 0x366cfd403b27444a},
       {37888, 8192, 0x6e6e339acbfe94b2},  {38912, 8192, 0x4e4ae0ff82f02fe4},
       {39936, 8192, 0x999d4a3175bb5188},  {40960, 8192, 0x6e61424992d9a268},
       {41984, 8192, 0xc0d6a024162fd1c8},  {43008, 8192, 0x78f3afad01a3e276},
       {44032, 8192, 0x930283e1fb4202d4},  {45056, 8192, 0x2bdd851dcffa4080},
       {46080, 8192, 0xa17900e74b5189ee},  {47104, 8192, 0x89b1e172a13d431c},
       {48128, 8192, 0xcaddea50e4234222},  {49152, 8192, 0xeb263f8ce068c084},
       {50176, 8192, 0xf5648b51c1497ab4},  {51200, 8192, 0xb2c9efb9e61bae6c},
       {52224, 8192, 0x251fd6e581d36824},  {53248, 8192, 0x8f9e5cdc7b9db9d8},
       {54272, 8192, 0x245c4ec91ceec142},  {55296, 8192, 0x943b4f098eb11498},
       {56320, 8192, 0xcd078ed886da307c},  {57344, 8192, 0x4a47778091fb6748},
       {58368, 8192, 0xe10aeb8c4e48c9ba},  {59392, 8192, 0x82feae2dc18a1ca6},
       {60416, 8192, 0x063b518491b66d2c},  {61440, 8192, 0x8893b7d1435d1cd8},
       {62464, 8192, 0xd743f5b4a1cd25ae},  {63488, 8192, 0x0631dacbe0260396},
       {64512, 8192, 0x9871be037107d926},  {65536, 8192, 0xc2fd7f8431296d26},
       {66560, 8192, 0x040faf3e488989b4},  {67584, 8192, 0x4e3899c184dafb9e},
       {68608, 8192, 0x1e172f91690b5a48},  {69632, 8192, 0x74940c17184fb6ea},
       {70656, 8192, 0xea3eb83823ef84a2},  {71680, 8192, 0x8229d6eec16beb9c},
       {72704, 8192, 0xfd40e1dc0acc7c70},  {73728, 8192, 0xa24440f46272b872},
       {74752, 8192, 0xecda392d1658266c},  {75776, 8192, 0xcceb933a91533e82},
       {76800, 8192, 0x83bdf67e40281fde},  {77824, 8192, 0x0f32f74dcf779620},
       {78848, 8192, 0x628facdf5f56d366},  {79872, 8192, 0xd0a4b2b4b633ddc4},
       {80896, 8192, 0xf03f415b49f3f08e},  {81920, 8192, 0x6962cb29ff70dc4a},
       {82944, 8192, 0x4b63b039ce5e6292},  {83968, 8192, 0x98c2eba2dc607ed4},
       {84992, 8192, 0x04680dbb9e52f2de},  {86016, 8192, 0x996730f73524f45a},
       {87040, 8192, 0x2d6e4a03c3f5f36e},  {88064, 8192, 0xf395b48ca422c94a},
       {89088, 8192, 0xc25e28e0b28c0758},  {90112, 8192, 0x0b352780cd68bd96},
       {91136, 8192, 0x9a7ac0d8565922ba},  {92160, 8192, 0x58d325b0b2a7dfc2},
       {93184, 8192, 0x687222156517fede},  {94208, 8192, 0xe0987d30b9229542},
       {95232, 8192, 0xf239835603346e7c},  {96256, 8192, 0xa5bc27db8a5a2e6e},
       {97280, 8192, 0x3240c439f17f7e8c},  {98304, 8192, 0x90c367db9515fd2c},
       {99328, 8192, 0x8076b2ea67ecb4ba},  {100352, 8192, 0x96dd82019e8c75e6},
       {101376, 8192, 0x8a98db93059d690e}, {102400, 8192, 0xc4d6a95d22e80e8c},
       {103424, 8192, 0xce1ec7e9f4813ea0}, {104448, 8192, 0x6bedaa1372b9dab2},
       {105472, 8192, 0xb90e1c646784b7f8}, {106496, 8192, 0x3b6cc09b62bf5e2c},
       {107520, 8192, 0x93049f9eb1ca2040}, {108544, 8192, 0x8aa9d79d3737a300},
       {109568, 8192, 0x0c59abb66b651876}, {110592, 8192, 0xb9903a57092ea688},
       {111616, 8192, 0x56a4a184093d63be}, {112640, 8192, 0x9011ad111b2a3596},
       {113664, 8192, 0xa35992a25b4697e8}, {114688, 8192, 0xf2e6c6600b9192e4},
       {115712, 8192, 0x99139b1eafaac746}, {116736, 8192, 0x0000000000000000},
       {117760, 8192, 0x0000000000000000}, {118784, 8192, 0x0000000000000000},
       {119808, 8192, 0x0000000000000000}, {120832, 8192, 0x0000000000000000}});

  // X64 hashes
  fake_audio_->renderer().ExpectPackets(
      {{1024, 8192, 0xe07048ea42002dc8},   {2048, 8192, 0x56ccb8a6089d573c},
       {3072, 8192, 0x4d1bebb95f7baa6a},   {4096, 8192, 0x8fb71764268f4c7a},
       {5120, 8192, 0x7b33af6ed09ce576},   {6144, 8192, 0x48ed1201b9eefa48},
       {7168, 8192, 0xf7da361cdc44cdfc},   {8192, 8192, 0xff276202afd0d990},
       {9216, 8192, 0x0f2a06a0e713d4de},   {10240, 8192, 0x8d6c214b1c28d0f4},
       {11264, 8192, 0xbbebad03edf0f218},  {12288, 8192, 0xc793371fc6c6b274},
       {13312, 8192, 0x666d565875a0a90a},  {14336, 8192, 0xe873a46b1df9a8ca},
       {15360, 8192, 0xf2a738773576e102},  {16384, 8192, 0x73d97cf32df29b6a},
       {17408, 8192, 0xb8371b8364a3f04a},  {18432, 8192, 0x04758eafbb08dd02},
       {19456, 8192, 0x46e121c7a2949ac0},  {20480, 8192, 0x8e842c69c6a30734},
       {21504, 8192, 0x37f2368ede9ff60a},  {22528, 8192, 0xd922dc101949b5fe},
       {23552, 8192, 0x91924bd83306a0de},  {24576, 8192, 0xfd413297262e5864},
       {25600, 8192, 0x6f0c36406ddada0c},  {26624, 8192, 0xa9b5bb928a964f86},
       {27648, 8192, 0x010bd68d40ac585a},  {28672, 8192, 0x771778993e4cf7e6},
       {29696, 8192, 0xea0cbf478731ab48},  {30720, 8192, 0xa847cc095eca0a52},
       {31744, 8192, 0x4dad81e06b73b5fa},  {32768, 8192, 0x79193e3d6cd3b0d0},
       {33792, 8192, 0xace570c8718bed06},  {34816, 8192, 0x8328c2729e0230ee},
       {35840, 8192, 0x86bf3663fba59b06},  {36864, 8192, 0xa5ee21fe270a754e},
       {37888, 8192, 0x9217963c010a5f6c},  {38912, 8192, 0xf6407a7f99a22c32},
       {39936, 8192, 0xc732eba49f1a2458},  {40960, 8192, 0xcc70dc5bc2bcdefe},
       {41984, 8192, 0x919d2b9244f10b7e},  {43008, 8192, 0x88287ed2dd9ed982},
       {44032, 8192, 0xfcf762913a344dac},  {45056, 8192, 0x6eb78d25c098a8ba},
       {46080, 8192, 0xa4acac73456f2ff4},  {47104, 8192, 0x01163dd1e8def692},
       {48128, 8192, 0x8da60c2fb78bb1ce},  {49152, 8192, 0x57613f21dc6048b8},
       {50176, 8192, 0x7fb9731ad640c646},  {51200, 8192, 0xa3215a4f58b465ca},
       {52224, 8192, 0x4b0c4b346cdc5278},  {53248, 8192, 0xc556925fef0d300a},
       {54272, 8192, 0x8b470fab15c0c680},  {55296, 8192, 0x35be5e27cbfb9dfe},
       {56320, 8192, 0x19705bbb3096003e},  {57344, 8192, 0xa1451c1a7b60c922},
       {58368, 8192, 0x34319151c1f2f84c},  {59392, 8192, 0x4e7e0c52f7f88b74},
       {60416, 8192, 0x52250e7f427de308},  {61440, 8192, 0xc9ce53d293ede012},
       {62464, 8192, 0x98890e49141641c4},  {63488, 8192, 0x6511024a3daa2a88},
       {64512, 8192, 0xad865e490f55b4b0},  {65536, 8192, 0x061e09fd34dad5d8},
       {66560, 8192, 0xdcb56d3f7b922edc},  {67584, 8192, 0x14fde740dfef633a},
       {68608, 8192, 0xa9d874b5c49d6854},  {69632, 8192, 0x90f532855cb593c4},
       {70656, 8192, 0xff341aae71e8cffe},  {71680, 8192, 0xd516442941cc7c6e},
       {72704, 8192, 0x97711ff386fe3cfa},  {73728, 8192, 0x1795c91fd87297e8},
       {74752, 8192, 0x8dbd5969ae4c79a4},  {75776, 8192, 0x5913acc40119b706},
       {76800, 8192, 0xb25d01d4a4f66804},  {77824, 8192, 0xc8b2c623249734b8},
       {78848, 8192, 0x1296a2693d5c8b66},  {79872, 8192, 0xb5605c5877374dc8},
       {80896, 8192, 0x0d4a70097114e2de},  {81920, 8192, 0xba9d5b2368c16b1c},
       {82944, 8192, 0x3885818f4c03f1e8},  {83968, 8192, 0x6f991203b29e99d8},
       {84992, 8192, 0xcdaa5a21f84d9ddc},  {86016, 8192, 0x2c9090bddb1f302a},
       {87040, 8192, 0x00046a36299086c2},  {88064, 8192, 0xd878df9a7d04f554},
       {89088, 8192, 0x43c288db8ea0c1d0},  {90112, 8192, 0x5d831fc01b30762e},
       {91136, 8192, 0xac2a7b67273a81fc},  {92160, 8192, 0xe21966c79303a938},
       {93184, 8192, 0x59d837f4bcebfd02},  {94208, 8192, 0x814e88b91b1229a4},
       {95232, 8192, 0x9f1a78beeb4fa414},  {96256, 8192, 0x7f8ff018d9cc9720},
       {97280, 8192, 0xcb4b129681b91b2a},  {98304, 8192, 0xbb3d48aa3f62d486},
       {99328, 8192, 0xaa9d642ab0856c4e},  {100352, 8192, 0x8b179bc7c2323d7a},
       {101376, 8192, 0x06c73fa3037af4a8}, {102400, 8192, 0xcb8b533f4a2640d2},
       {103424, 8192, 0x177825150ba16718}, {104448, 8192, 0x62749ca362394b14},
       {105472, 8192, 0x57247528ac244288}, {106496, 8192, 0x74a451316a5e9f4c},
       {107520, 8192, 0xfa863a3072b86888}, {108544, 8192, 0xf7d71018bc978038},
       {109568, 8192, 0xdabc1a437f54a878}, {110592, 8192, 0x90e9f43b9b00ce94},
       {111616, 8192, 0x05695a101ce2691c}, {112640, 8192, 0xd57dd116aec078fc},
       {113664, 8192, 0x067388568736b478}, {114688, 8192, 0x69f5ec70dbc7478e},
       {115712, 8192, 0xbd9c0421959f25a6}, {116736, 8192, 0x0000000000000000},
       {117760, 8192, 0x0000000000000000}, {118784, 8192, 0x0000000000000000},
       {119808, 8192, 0x0000000000000000}, {120832, 8192, 0x0000000000000000}});

  fake_flatland_->SetExpectations(
      kBearVideoFormat,
      {
          {0, 944640, 0x2b39b287e7131581},          {0, 944640, 0x9a06cabed59a3dc4},
          {33366667, 944640, 0x14ee2b2f89e63c0a},   {66733333, 944640, 0x5bb7082f023ce377},
          {100100000, 944640, 0xfc3ddaa8de135d1f},  {133466667, 944640, 0x23cb92a868070788},
          {166833333, 944640, 0xd87314a457811d0d},  {200200000, 944640, 0xd4b362ed4b2e1472},
          {233566667, 944640, 0xc1bb279210298089},  {266933333, 944640, 0x47b5498fa15c5c3a},
          {300300000, 944640, 0x9757489d5202638b},  {333666667, 944640, 0x730827911cf31d78},
          {367033333, 944640, 0x7224f77bae5c3e73},  {400400000, 944640, 0x53d3160fc0831bf7},
          {433766667, 944640, 0xa8286f2720bc6cd7},  {467133333, 944640, 0x4d70715387e32e1f},
          {500500000, 944640, 0xb3472839a313d2c3},  {533866667, 944640, 0x02178f3a3fc78e0c},
          {567233333, 944640, 0x72c776ba5aff5bd5},  {600600000, 944640, 0xd3781ee15a831b07},
          {633966667, 944640, 0x47aaeffdf1e6db8d},  {667333333, 944640, 0x49819d771c6f8f18},
          {700700000, 944640, 0x8149c7f83014f8e1},  {734066667, 944640, 0xdbf1d7760755e813},
          {767433333, 944640, 0x7e46c27ceae91e16},  {800800000, 944640, 0x7c55ae42f9b8f50d},
          {834166667, 944640, 0x7f987601df513b35},  {867533333, 944640, 0x2da95caed24dd652},
          {900900000, 944640, 0x7b0a107ff4d0ab73},  {934266667, 944640, 0xc3c6d11ebea6ce92},
          {967633333, 944640, 0xf856c795e0fd4dd3},  {1001000000, 944640, 0x20d0ae97d66bb979},
          {1034366667, 944640, 0x432e8a8b0450c047}, {1067733333, 944640, 0x5f7ddca8fe069991},
          {1101100000, 944640, 0xea35bbce787f71d5}, {1134466667, 944640, 0xe91e84774ac1920d},
          {1167833333, 944640, 0x2c4afe0f8818ec25}, {1201200000, 944640, 0xc7d6534bc2376452},
          {1234566667, 944640, 0x1b067eaf08854dcd}, {1267933333, 944640, 0x0651a9d1d7120423},
          {1301300000, 944640, 0x2dc9c068718fe333}, {1334666667, 944640, 0x12e300bbae4339ea},
          {1368033333, 944640, 0xc0db0f1fe46d603b}, {1401400000, 944640, 0x61a3723da7063c5c},
          {1434766667, 944640, 0x222e2b4a9d319507}, {1468133333, 944640, 0x88f0b6d335a95e24},
          {1501500000, 944640, 0xc2a94eca1e9f3b79}, {1534866667, 944640, 0x5cca5c568f95e7c4},
          {1568233333, 944640, 0xf14655ed0b53604f}, {1601600000, 944640, 0xa84ebd2fc5a01d5c},
          {1634966667, 944640, 0x6d6202d20b16e2c1}, {1668333333, 944640, 0x4d130c5be1091866},
          {1701700000, 944640, 0xa7c99a978b638f34}, {1735066667, 944640, 0x365d0f53da6c98e1},
          {1768433333, 944640, 0x17a7ac2a4c9a1c90}, {1801800000, 944640, 0xdb5b8e9456555f1b},
          {1835166667, 944640, 0x6aeb99f720a91c23}, {1868533333, 944640, 0xbcb3e98097120179},
          {1901900000, 944640, 0x84c9b8eab199a92b}, {1935266667, 944640, 0x652485655e889880},
          {1968633333, 944640, 0xca931d69f6ffabb1}, {2002000000, 944640, 0x0d555900cc47553f},
          {2035366667, 944640, 0xe818ee6bac706826}, {2068733333, 944640, 0xf5141b4a302f8c1c},
          {2102100000, 944640, 0x3405a74ebf6f02d4}, {2135466667, 944640, 0x89ff81cffa1cad3b},
          {2168833333, 944640, 0x7ab5d17d8d2bd75b}, {2202200000, 944640, 0x18242a4a4f4b1605},
          {2235566667, 944640, 0x2a79db2eb22cfa2e}, {2268933333, 944640, 0x31f2c813faf81089},
          {2302300000, 944640, 0x2d4d60b338af0739}, {2335666667, 944640, 0xdc543869770b0772},
          {2369033333, 944640, 0x64958a81ed2397fb}, {2402400000, 944640, 0x3e5753f0098f03d0},
          {2435766667, 944640, 0xafff5fce3d9a8a37}, {2469133333, 944640, 0x8df6882ae7ac85d2},
          {2502500000, 944640, 0x308de8cda9671232}, {2535866667, 944640, 0x81659822a19db7be},
          {2569233333, 944640, 0x51f2f7ab73eb49df}, {2602600000, 944640, 0x54d222260d780d9e},
          {2635966667, 944640, 0x3aa7cd6e77c7195d}, {2669333333, 944640, 0x9b8ed7116705794e},
      });

  CreateView();
  commands_.SetFile(kBearFilePath);
  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->create_audio_renderer_called());
  EXPECT_TRUE(fake_audio_->renderer().expected());
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

// Play a real A/V file from beginning to end with no audio.
// The synthetic clips are 128x72 (16:9), so they letterbox like bear in the fake's 1024x768 view.
FakeFlatland::ExpectedFormat FormatClipFormat(fuchsia::images2::PixelFormat pixel_format,
                                              fuchsia::math::SizeU coded_size,
                                              uint32_t bytes_per_row) {
  return {
      .pixel_format = pixel_format,
      .coded_size = coded_size,
      .bytes_per_row = bytes_per_row,
      .display_size = {128, 72},
      .video_rect = fuchsia::math::RectU{.x = 0, .y = 96, .width = 1024, .height = 576},
  };
}

TEST_F(MediaPlayerTests, PlayH264High10) {
  PlayFormatClip("h264_high10_yuv420p10.mp4",
                 FormatClipFormat(fuchsia::images2::PixelFormat::NV12, {128, 98}, 128),
                 {
                     {0, 12544, 0xf7bb923026409781},
                     {0, 12544, 0x290ae5545a907397},
                     {33333333, 12544, 0x5fd4ecdb94be0322},
                     {66666667, 12544, 0x922dd8a0fa88c762},
                     {100000000, 12544, 0x07ed45cd35754d9d},
                     {133333333, 12544, 0xf4468407b443fa4c},
                     {166666667, 12544, 0xa3bbf992b883406c},
                     {200000000, 12544, 0x6741cad1dedcfc92},
                     {233333333, 12544, 0x226cd934c9d03147},
                     {266666667, 12544, 0xbb0b8e2a78613281},
                 });
}

TEST_F(MediaPlayerTests, PlayH264High422) {
  PlayFormatClip("h264_high422_yuv422p.mp4",
                 FormatClipFormat(fuchsia::images2::PixelFormat::NV12, {128, 98}, 128),
                 {
                     {0, 12544, 0xf2ddbb9e00f6823c},
                     {0, 12544, 0x62931353456b8481},
                     {33333333, 12544, 0xabeb4ebd9808c394},
                     {66666667, 12544, 0xa92ffd5adf52de01},
                     {100000000, 12544, 0x6c49186001f11a70},
                     {133333333, 12544, 0x402009a2768b20ed},
                     {166666667, 12544, 0x075b509d842c0e50},
                     {200000000, 12544, 0x6f40828d3eab4a78},
                     {233333333, 12544, 0xdc4d0f45e5f42438},
                     {266666667, 12544, 0x634d3099bf4b1940},
                 });
}

TEST_F(MediaPlayerTests, PlayVp9Profile1Yuv444) {
  PlayFormatClip("vp9_profile1_yuv444p.webm",
                 FormatClipFormat(fuchsia::images2::PixelFormat::NV12, {128, 96}, 128),
                 {
                     {0, 12288, 0x4aebb871c0c8ab91},
                     {0, 12288, 0x1c0db9760a9c3530},
                     {34000000, 12288, 0xb75a3471bd615aab},
                     {67000000, 12288, 0xd02d2764759f4b76},
                     {100000000, 12288, 0x1c6aa479ad2dd16e},
                     {134000000, 12288, 0x34edba7bbe839091},
                     {167000000, 12288, 0x92046840052913f2},
                     {200000000, 12288, 0x7621ec18ab45d3a7},
                     {234000000, 12288, 0x7780c36d8abfd08a},
                     {267000000, 12288, 0x1c7a63d6fb32c632},
                 });
}

TEST_F(MediaPlayerTests, PlayVp9Profile2TenBit) {
  PlayFormatClip("vp9_profile2_yuv420p10.webm",
                 FormatClipFormat(fuchsia::images2::PixelFormat::NV12, {128, 96}, 128),
                 {
                     {0, 12288, 0xa7b5e2dd1d289491},
                     {0, 12288, 0x677eb4e7a049d30a},
                     {34000000, 12288, 0x7eef8859f571b418},
                     {67000000, 12288, 0xa3f89eecf7690ac8},
                     {100000000, 12288, 0xe59d1c71de4d5b19},
                     {134000000, 12288, 0xebbb30ac1ccba6cf},
                     {167000000, 12288, 0xf0acf02b33876f6f},
                     {200000000, 12288, 0xc5229b0422cd5a97},
                     {234000000, 12288, 0x6efd1fed7ae1fea1},
                     {267000000, 12288, 0xc883bc100d09ff52},
                 });
}

TEST_F(MediaPlayerTests, PlayVp9Profile3TwelveBit444) {
  PlayFormatClip("vp9_profile3_yuv444p12.webm",
                 FormatClipFormat(fuchsia::images2::PixelFormat::NV12, {128, 96}, 128),
                 {
                     {0, 12288, 0xf028ebc5fcdee9dd},
                     {0, 12288, 0x2e08e3b6184c2ec8},
                     {34000000, 12288, 0xe52e1c517b9357a7},
                     {67000000, 12288, 0x929636c6adb6cea5},
                     {100000000, 12288, 0x37609f23dff8508a},
                     {134000000, 12288, 0xefe6976432756e34},
                     {167000000, 12288, 0xdf0ea733ee72b44c},
                     {200000000, 12288, 0xec366fc6314ace3a},
                     {234000000, 12288, 0x8b0c54af3baf3a08},
                     {267000000, 12288, 0x5bd5401f846f363c},
                 });
}

// A 10-bit stream on a compositor without NV12 goes through the BGRA path.
TEST_F(MediaPlayerTests, PlayVp9Profile2TenBitBgraFallback) {
  PlayFormatClip("vp9_profile2_yuv420p10.webm",
                 FormatClipFormat(fuchsia::images2::PixelFormat::B8G8R8A8, {128, 96}, 128 * 4),
                 {
                     {0, 49152, 0x6578fd6736a455bb},
                     {0, 49152, 0xa141767143ae2aa9},
                     {34000000, 49152, 0x69ef22f21d54d276},
                     {67000000, 49152, 0x68f53ac91941cf6f},
                     {100000000, 49152, 0xd731eee4201f75f6},
                     {134000000, 49152, 0x31797cd03e7fb629},
                     {167000000, 49152, 0x1d5af73a77b87d02},
                     {200000000, 49152, 0x6d394fdeecff2cb7},
                     {234000000, 49152, 0x818bd77cf73357a9},
                     {267000000, 49152, 0xb8ceb0b86fadf96d},
                 },
                 fuchsia::sysmem::PixelFormatType::NV12);
}

// RGB H.264 decodes to planar RGB, which the player does not convert.
TEST_F(MediaPlayerTests, UnsupportedPixelFormatReportsProblem) {
  ExpectVideoNotSupported("h264_rgb.mp4");
}

// The player's ffmpeg build has no HEVC decoder.
TEST_F(MediaPlayerTests, UnsupportedCodecReportsProblem) {
  ExpectVideoNotSupported("hevc_yuv420p.mp4");
}

// Play a real A/V file with no audio, where the compositor cannot use NV12.
TEST_F(MediaPlayerTests, PlayBearBgraFallback) {
  fake_sysmem_->SetExpectations(BearBgraFallbackSysmemExpectations());

  fake_flatland_->SetExpectations(
      kBearBgraVideoFormat,
      {
          {0, 4534272, 0x3df51b9448a74ffc},          {0, 4534272, 0x5f82a4033c2d45e6},
          {33366667, 4534272, 0xbb1bb21fe65fad87},   {66733333, 4534272, 0x00800f68fd3211fb},
          {100100000, 4534272, 0x9b743a78fa83ead6},  {133466667, 4534272, 0x7f133f2608e48a29},
          {166833333, 4534272, 0xa6178a9e2fce6ba2},  {200200000, 4534272, 0x1881bceb905ab010},
          {233566667, 4534272, 0x4937774710f33d2e},  {266933333, 4534272, 0xb7cd90608081c974},
          {300300000, 4534272, 0xe262ee5bb7bda90f},  {333666667, 4534272, 0xd799d1c9facb84d9},
          {367033333, 4534272, 0x9b5b02c73a42e8fa},  {400400000, 4534272, 0x923242938cc6d2a0},
          {433766667, 4534272, 0x3bb4f606263743d8},  {467133333, 4534272, 0x4d534a6965108350},
          {500500000, 4534272, 0x80cab1a945e7f80f},  {533866667, 4534272, 0x5c61ffeb8cadd6f1},
          {567233333, 4534272, 0x5f02e01b56893c46},  {600600000, 4534272, 0x9b64a85ade63031b},
          {633966667, 4534272, 0xdf00d5316311183b},  {667333333, 4534272, 0xea8529e50d664857},
          {700700000, 4534272, 0x66cb7191dba81df8},  {734066667, 4534272, 0x8d934aea34ef47f7},
          {767433333, 4534272, 0x77d206bb8d7e434f},  {800800000, 4534272, 0x301763469a43ea94},
          {834166667, 4534272, 0x7b6e522ed533a056},  {867533333, 4534272, 0x630e0546f2f4d730},
          {900900000, 4534272, 0xa66f87a2c869b7a5},  {934266667, 4534272, 0x0719b4241ec8e75b},
          {967633333, 4534272, 0xdad077dc574240cb},  {1001000000, 4534272, 0xaf232b89f596565c},
          {1034366667, 4534272, 0x3965aa732dde56ca}, {1067733333, 4534272, 0x62e0ea3d8792a63d},
          {1101100000, 4534272, 0xb7934f00ddf7daeb}, {1134466667, 4534272, 0x04303b14975a0055},
          {1167833333, 4534272, 0xfbb9ec014a7a74be}, {1201200000, 4534272, 0xfda697e43f5d0959},
          {1234566667, 4534272, 0x59234250d4d32e57}, {1267933333, 4534272, 0x65e5dc158fc02540},
          {1301300000, 4534272, 0x3053610b0c48f27d}, {1334666667, 4534272, 0x57f049e934834a7c},
          {1368033333, 4534272, 0xe4bdcc43c1edd3a6}, {1401400000, 4534272, 0xcb457484d4bb2324},
          {1434766667, 4534272, 0xee9f5eaf48aad5e4}, {1468133333, 4534272, 0xad486b2b4b15402a},
          {1501500000, 4534272, 0x595c54ff57760cf4}, {1534866667, 4534272, 0x87494b597645f279},
          {1568233333, 4534272, 0x8c80c6522c76d745}, {1601600000, 4534272, 0xb9173dbab98039e1},
          {1634966667, 4534272, 0x65e3a9dcd7559a29}, {1668333333, 4534272, 0x0bc19fc5ae3d85f4},
          {1701700000, 4534272, 0xd5d708cb6e95b02b}, {1735066667, 4534272, 0x9842d8543eb13282},
          {1768433333, 4534272, 0x74601cd15c31d99a}, {1801800000, 4534272, 0x0fd38b8086a4a153},
          {1835166667, 4534272, 0x84fdd6d0ca6011e1}, {1868533333, 4534272, 0xe707ccebcae29b57},
          {1901900000, 4534272, 0x2d2b46da2a019bba}, {1935266667, 4534272, 0x5fe4ce0d6da633de},
          {1968633333, 4534272, 0x5aef95c043f505ed}, {2002000000, 4534272, 0x7178a728b3801a75},
          {2035366667, 4534272, 0x94ccb068b12f6518}, {2068733333, 4534272, 0x5a693940bcf2048a},
          {2102100000, 4534272, 0x13b8a08cdd3c2b13}, {2135466667, 4534272, 0xf6e13bb9871fd664},
          {2168833333, 4534272, 0x041b2173a46e0ac9}, {2202200000, 4534272, 0x804a55df104db37f},
          {2235566667, 4534272, 0x95006bc5c03482cd}, {2268933333, 4534272, 0xaed69dcaf40f2701},
          {2302300000, 4534272, 0xdbd199fb36706751}, {2335666667, 4534272, 0xed64ba82eedc81ec},
          {2369033333, 4534272, 0x5e1a5b10455d627d}, {2402400000, 4534272, 0x875516a30554ca99},
          {2435766667, 4534272, 0xc096cf7c57722350}, {2469133333, 4534272, 0xf90ca50e750952f4},
          {2502500000, 4534272, 0xee3ff6f5a6ae1620}, {2535866667, 4534272, 0x02794ef697c84e78},
          {2569233333, 4534272, 0x1d1927e69a37331d}, {2602600000, 4534272, 0x19114550652cb430},
          {2635966667, 4534272, 0x5c8fc7cc33f44cbf}, {2669333333, 4534272, 0x23f8a8343febb4d9},
      });

  CreateView();
  commands_.SetFile(kBearFilePath, true);  // true -> silent
  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

TEST_F(MediaPlayerTests, PlayBearSilent) {
  fake_sysmem_->SetExpectations(BearSysmemExpectations());

  fake_flatland_->SetExpectations(
      kBearVideoFormat,
      {
          {0, 944640, 0x2b39b287e7131581},          {0, 944640, 0x9a06cabed59a3dc4},
          {33366667, 944640, 0x14ee2b2f89e63c0a},   {66733333, 944640, 0x5bb7082f023ce377},
          {100100000, 944640, 0xfc3ddaa8de135d1f},  {133466667, 944640, 0x23cb92a868070788},
          {166833333, 944640, 0xd87314a457811d0d},  {200200000, 944640, 0xd4b362ed4b2e1472},
          {233566667, 944640, 0xc1bb279210298089},  {266933333, 944640, 0x47b5498fa15c5c3a},
          {300300000, 944640, 0x9757489d5202638b},  {333666667, 944640, 0x730827911cf31d78},
          {367033333, 944640, 0x7224f77bae5c3e73},  {400400000, 944640, 0x53d3160fc0831bf7},
          {433766667, 944640, 0xa8286f2720bc6cd7},  {467133333, 944640, 0x4d70715387e32e1f},
          {500500000, 944640, 0xb3472839a313d2c3},  {533866667, 944640, 0x02178f3a3fc78e0c},
          {567233333, 944640, 0x72c776ba5aff5bd5},  {600600000, 944640, 0xd3781ee15a831b07},
          {633966667, 944640, 0x47aaeffdf1e6db8d},  {667333333, 944640, 0x49819d771c6f8f18},
          {700700000, 944640, 0x8149c7f83014f8e1},  {734066667, 944640, 0xdbf1d7760755e813},
          {767433333, 944640, 0x7e46c27ceae91e16},  {800800000, 944640, 0x7c55ae42f9b8f50d},
          {834166667, 944640, 0x7f987601df513b35},  {867533333, 944640, 0x2da95caed24dd652},
          {900900000, 944640, 0x7b0a107ff4d0ab73},  {934266667, 944640, 0xc3c6d11ebea6ce92},
          {967633333, 944640, 0xf856c795e0fd4dd3},  {1001000000, 944640, 0x20d0ae97d66bb979},
          {1034366667, 944640, 0x432e8a8b0450c047}, {1067733333, 944640, 0x5f7ddca8fe069991},
          {1101100000, 944640, 0xea35bbce787f71d5}, {1134466667, 944640, 0xe91e84774ac1920d},
          {1167833333, 944640, 0x2c4afe0f8818ec25}, {1201200000, 944640, 0xc7d6534bc2376452},
          {1234566667, 944640, 0x1b067eaf08854dcd}, {1267933333, 944640, 0x0651a9d1d7120423},
          {1301300000, 944640, 0x2dc9c068718fe333}, {1334666667, 944640, 0x12e300bbae4339ea},
          {1368033333, 944640, 0xc0db0f1fe46d603b}, {1401400000, 944640, 0x61a3723da7063c5c},
          {1434766667, 944640, 0x222e2b4a9d319507}, {1468133333, 944640, 0x88f0b6d335a95e24},
          {1501500000, 944640, 0xc2a94eca1e9f3b79}, {1534866667, 944640, 0x5cca5c568f95e7c4},
          {1568233333, 944640, 0xf14655ed0b53604f}, {1601600000, 944640, 0xa84ebd2fc5a01d5c},
          {1634966667, 944640, 0x6d6202d20b16e2c1}, {1668333333, 944640, 0x4d130c5be1091866},
          {1701700000, 944640, 0xa7c99a978b638f34}, {1735066667, 944640, 0x365d0f53da6c98e1},
          {1768433333, 944640, 0x17a7ac2a4c9a1c90}, {1801800000, 944640, 0xdb5b8e9456555f1b},
          {1835166667, 944640, 0x6aeb99f720a91c23}, {1868533333, 944640, 0xbcb3e98097120179},
          {1901900000, 944640, 0x84c9b8eab199a92b}, {1935266667, 944640, 0x652485655e889880},
          {1968633333, 944640, 0xca931d69f6ffabb1}, {2002000000, 944640, 0x0d555900cc47553f},
          {2035366667, 944640, 0xe818ee6bac706826}, {2068733333, 944640, 0xf5141b4a302f8c1c},
          {2102100000, 944640, 0x3405a74ebf6f02d4}, {2135466667, 944640, 0x89ff81cffa1cad3b},
          {2168833333, 944640, 0x7ab5d17d8d2bd75b}, {2202200000, 944640, 0x18242a4a4f4b1605},
          {2235566667, 944640, 0x2a79db2eb22cfa2e}, {2268933333, 944640, 0x31f2c813faf81089},
          {2302300000, 944640, 0x2d4d60b338af0739}, {2335666667, 944640, 0xdc543869770b0772},
          {2369033333, 944640, 0x64958a81ed2397fb}, {2402400000, 944640, 0x3e5753f0098f03d0},
          {2435766667, 944640, 0xafff5fce3d9a8a37}, {2469133333, 944640, 0x8df6882ae7ac85d2},
          {2502500000, 944640, 0x308de8cda9671232}, {2535866667, 944640, 0x81659822a19db7be},
          {2569233333, 944640, 0x51f2f7ab73eb49df}, {2602600000, 944640, 0x54d222260d780d9e},
          {2635966667, 944640, 0x3aa7cd6e77c7195d}, {2669333333, 944640, 0x9b8ed7116705794e},
      });

  CreateView();
  commands_.SetFile(kBearFilePath, true);  // true -> silent
  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_FALSE(fake_audio_->create_audio_renderer_called());
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

// Play an opus file from beginning to end.
TEST_F(MediaPlayerTests, PlayOpus) {
  // The decoder works a bit differently on x64 vs arm64, hence the two lists here.
  fake_audio_->renderer().ExpectPackets({{-336, 1296, 0x47ff30edd64831d6},
                                         {312, 1920, 0xcc4016bbb348e52b},
                                         {1272, 1920, 0xe54a89514c636028},
                                         {2232, 1920, 0x8ef31ce86009d7da},
                                         {3192, 1920, 0x36490fe70ca3bb81},
                                         {4152, 1920, 0x4a8bdd8e9c2f42bb},
                                         {5112, 1920, 0xbc8cea1839f0299e},
                                         {6072, 1920, 0x868a68451d7ab814},
                                         {7032, 1920, 0x84ac9b11a685a9a9},
                                         {7992, 1920, 0xe4359c110afe8adb},
                                         {8952, 1920, 0x2092c7fbf2ff0f0c},
                                         {9912, 1920, 0x8002d77665736d63},
                                         {10872, 1920, 0x541b415fbdc7b268},
                                         {11832, 1920, 0xe81ef757a5953573},
                                         {12792, 1920, 0xbc70aba0ed44f7dc}});
  fake_audio_->renderer().ExpectPackets({{-336, 1296, 0xbf1f56243e245a2c},
                                         {312, 1920, 0x670e69ee3076c4b2},
                                         {1272, 1920, 0xe0667e312e65207d},
                                         {2232, 1920, 0x291ffa6baf5dd2b1},
                                         {3192, 1920, 0x1b408d840e27bcc1},
                                         {4152, 1920, 0xdbf5034a75bc761b},
                                         {5112, 1920, 0x46fa968eb705415b},
                                         {6072, 1920, 0x9f47ee9cbb3c814c},
                                         {7032, 1920, 0x7256d4c58d7afe56},
                                         {7992, 1920, 0xb2a7bc50ce80c898},
                                         {8952, 1920, 0xb314415fd9c3a694},
                                         {9912, 1920, 0x34d9ce067ffacc37},
                                         {10872, 1920, 0x661cc8ec834fb30a},
                                         {11832, 1920, 0x05fd64442f53c5cc},
                                         {12792, 1920, 0x3e2a98426c8680d0}});

  commands_.SetFile(kOpusFilePath);
  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
}

// Play a real A/V file from beginning to end, retaining audio packets. This
// tests the ability of the player to handle the case in which the audio
// renderer is holding on to packets for too long.
TEST_F(MediaPlayerTests, PlayBearRetainAudioPackets) {
  fake_sysmem_->SetExpectations(BearSysmemExpectations());

  CreateView();
  fake_audio_->renderer().SetRetainPackets(true);

  commands_.SetFile(kBearFilePath);
  commands_.Play();

  // Wait a bit.
  commands_.Sleep(zx::sec(2));

  commands_.Invoke([this]() {
    // We should not be at end-of-stream in spite of waiting long enough, because the pipeline
    // has been stalled by the renderer retaining packets.
    EXPECT_FALSE(commands_.at_end_of_stream());

    // Retire packets.
    fake_audio_->renderer().SetRetainPackets(false);
  });

  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

// Regression test for fxbug.dev/28417.
TEST_F(MediaPlayerTests, RegressionTestUS544) {
  fake_sysmem_->SetExpectations(BearSysmemExpectations());

  CreateView();
  commands_.SetFile(kBearFilePath);

  // Play for two seconds and pause.
  commands_.Play();
  commands_.WaitForPosition(zx::sec(2));
  commands_.Pause();

  // Wait a bit.
  commands_.Sleep(zx::sec(2));

  // Seek to the beginning and resume playing.
  commands_.Seek(zx::sec(0));
  commands_.Play();

  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

// Regression test for QA-539.
// Verifies that the player can play two files in a row.
TEST_F(MediaPlayerTests, RegressionTestQA539) {
  fake_sysmem_->SetExpectations(BearSysmemExpectations());

  CreateView();
  commands_.SetFile(kBearFilePath);

  // Play the file to the end.
  commands_.Play();
  commands_.WaitForEndOfStream();

  // Reload the file.
  commands_.SetFile(kBearFilePath);

  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

// Play an LPCM elementary stream using |ElementarySource|. We delay calling SetSource to ensure
// that the SimpleStreamSink defers taking any action until it's properly connected.
TEST_F(MediaPlayerTests, ElementarySourceDeferred) {
  fake_audio_->renderer().ExpectPackets({{0, 4096, 0xd2fbd957e3bf0000},
                                         {1024, 4096, 0xda25db3fa3bf0000},
                                         {2048, 4096, 0xe227e0f6e3bf0000},
                                         {3072, 4096, 0xe951e2dea3bf0000},
                                         {4096, 4096, 0x37ebf7d3e3bf0000},
                                         {5120, 4096, 0x3f15f9bba3bf0000},
                                         {6144, 4096, 0x4717ff72e3bf0000},
                                         {7168, 4096, 0x4e42015aa3bf0000},
                                         {8192, 4096, 0xeabc5347e3bf0000},
                                         {9216, 4096, 0xf1e6552fa3bf0000},
                                         {10240, 4096, 0xf9e85ae6e3bf0000},
                                         {11264, 4096, 0x01125ccea3bf0000},
                                         {12288, 4096, 0x4fac71c3e3bf0000},
                                         {13312, 4096, 0x56d673aba3bf0000},
                                         {14336, 4096, 0x5ed87962e3bf0000},
                                         {15360, 4096, 0x66027b4aa3bf0000}});

  fuchsia::media::playback::ElementarySourcePtr elementary_source;
  player_->CreateElementarySource(0, false, false, nullptr, elementary_source.NewRequest());

  fuchsia::media::AudioStreamType audio_stream_type;
  audio_stream_type.sample_format = fuchsia::media::AudioSampleFormat::SIGNED_16;
  audio_stream_type.channels = kSamplesPerFrame;
  audio_stream_type.frames_per_second = kFramesPerSecond;
  fuchsia::media::StreamType stream_type;
  stream_type.medium_specific.set_audio(std::move(audio_stream_type));
  stream_type.encoding = fuchsia::media::AUDIO_ENCODING_LPCM;

  fuchsia::media::SimpleStreamSinkPtr sink;
  elementary_source->AddStream(std::move(stream_type), kFramesPerSecond, 1, sink.NewRequest());
  sink.set_error_handler([this](zx_status_t status) {
    FX_LOGS(ERROR) << "SimpleStreamSink connection closed.";
    sink_connection_closed_ = true;
    QuitLoop();
  });

  sink_feeder_.Init(std::move(sink), kSinkFeedSize, kSamplesPerFrame * sizeof(int16_t),
                    kSinkFeedMaxPacketSize, kSinkFeedMaxPacketCount);

  // Here we're upcasting from a
  // |fidl::InterfaceHandle<fuchsia::media::playback::ElementarySource>| to a
  // |fidl::InterfaceHandle<fuchsia::media::playback::Source>| the only way we
  // currently can. The compiler has no way of knowing whether this is
  // legit.
  // TODO(dalesat): Do this safely once fxbug.dev/7664 is fixed.
  player_->SetSource(fidl::InterfaceHandle<fuchsia::media::playback::Source>(
      elementary_source.Unbind().TakeChannel()));

  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
  EXPECT_FALSE(sink_connection_closed_);
}

// Play a real A/V file from beginning to end at rate 2.0.
TEST_F(MediaPlayerTests, PlayBear2) {
  fake_sysmem_->SetExpectations(BearSysmemExpectations());

  // Only a few packets will be seen by audio renderer, and none of them would be actually rendered
  // since Play won't be called due to 2.0 being an unsupported rate.

  // ARM64 hashes
  fake_audio_->renderer().ExpectPackets({{1024, 8192, 0xe378bf675ba71490},
                                         {2048, 8192, 0x5f7fc82beb8b4b74},
                                         {3072, 8192, 0xb25935423814b8a6},
                                         {4096, 8192, 0xc9fb1d58b0bde3f6},
                                         {5120, 8192, 0xb896f085158b4586}});

  // X64 hashes
  fake_audio_->renderer().ExpectPackets({{1024, 8192, 0xe07048ea42002dc8},
                                         {2048, 8192, 0x56ccb8a6089d573c},
                                         {3072, 8192, 0x4d1bebb95f7baa6a},
                                         {4096, 8192, 0x8fb71764268f4c7a},
                                         {5120, 8192, 0x7b33af6ed09ce576}});

  fake_flatland_->SetExpectations(
      kBearVideoFormat,
      {
          {0, 944640, 0x2b39b287e7131581},          {0, 944640, 0x9a06cabed59a3dc4},
          {16683334, 944640, 0x14ee2b2f89e63c0a},   {33366667, 944640, 0x5bb7082f023ce377},
          {50050000, 944640, 0xfc3ddaa8de135d1f},   {66733334, 944640, 0x23cb92a868070788},
          {83416667, 944640, 0xd87314a457811d0d},   {100100000, 944640, 0xd4b362ed4b2e1472},
          {116783334, 944640, 0xc1bb279210298089},  {133466667, 944640, 0x47b5498fa15c5c3a},
          {150150000, 944640, 0x9757489d5202638b},  {166833334, 944640, 0x730827911cf31d78},
          {183516667, 944640, 0x7224f77bae5c3e73},  {200200000, 944640, 0x53d3160fc0831bf7},
          {216883334, 944640, 0xa8286f2720bc6cd7},  {233566667, 944640, 0x4d70715387e32e1f},
          {250250000, 944640, 0xb3472839a313d2c3},  {266933334, 944640, 0x02178f3a3fc78e0c},
          {283616667, 944640, 0x72c776ba5aff5bd5},  {300300000, 944640, 0xd3781ee15a831b07},
          {316983334, 944640, 0x47aaeffdf1e6db8d},  {333666667, 944640, 0x49819d771c6f8f18},
          {350350000, 944640, 0x8149c7f83014f8e1},  {367033334, 944640, 0xdbf1d7760755e813},
          {383716667, 944640, 0x7e46c27ceae91e16},  {400400000, 944640, 0x7c55ae42f9b8f50d},
          {417083334, 944640, 0x7f987601df513b35},  {433766667, 944640, 0x2da95caed24dd652},
          {450450000, 944640, 0x7b0a107ff4d0ab73},  {467133334, 944640, 0xc3c6d11ebea6ce92},
          {483816667, 944640, 0xf856c795e0fd4dd3},  {500500000, 944640, 0x20d0ae97d66bb979},
          {517183334, 944640, 0x432e8a8b0450c047},  {533866667, 944640, 0x5f7ddca8fe069991},
          {550550000, 944640, 0xea35bbce787f71d5},  {567233334, 944640, 0xe91e84774ac1920d},
          {583916667, 944640, 0x2c4afe0f8818ec25},  {600600000, 944640, 0xc7d6534bc2376452},
          {617283334, 944640, 0x1b067eaf08854dcd},  {633966667, 944640, 0x0651a9d1d7120423},
          {650650000, 944640, 0x2dc9c068718fe333},  {667333334, 944640, 0x12e300bbae4339ea},
          {684016667, 944640, 0xc0db0f1fe46d603b},  {700700000, 944640, 0x61a3723da7063c5c},
          {717383334, 944640, 0x222e2b4a9d319507},  {734066667, 944640, 0x88f0b6d335a95e24},
          {750750000, 944640, 0xc2a94eca1e9f3b79},  {767433334, 944640, 0x5cca5c568f95e7c4},
          {784116667, 944640, 0xf14655ed0b53604f},  {800800000, 944640, 0xa84ebd2fc5a01d5c},
          {817483334, 944640, 0x6d6202d20b16e2c1},  {834166667, 944640, 0x4d130c5be1091866},
          {850850000, 944640, 0xa7c99a978b638f34},  {867533334, 944640, 0x365d0f53da6c98e1},
          {884216667, 944640, 0x17a7ac2a4c9a1c90},  {900900000, 944640, 0xdb5b8e9456555f1b},
          {917583334, 944640, 0x6aeb99f720a91c23},  {934266667, 944640, 0xbcb3e98097120179},
          {950950000, 944640, 0x84c9b8eab199a92b},  {967633334, 944640, 0x652485655e889880},
          {984316667, 944640, 0xca931d69f6ffabb1},  {1001000000, 944640, 0x0d555900cc47553f},
          {1017683334, 944640, 0xe818ee6bac706826}, {1034366667, 944640, 0xf5141b4a302f8c1c},
          {1051050000, 944640, 0x3405a74ebf6f02d4}, {1067733334, 944640, 0x89ff81cffa1cad3b},
          {1084416667, 944640, 0x7ab5d17d8d2bd75b}, {1101100000, 944640, 0x18242a4a4f4b1605},
          {1117783334, 944640, 0x2a79db2eb22cfa2e}, {1134466667, 944640, 0x31f2c813faf81089},
          {1151150000, 944640, 0x2d4d60b338af0739}, {1167833334, 944640, 0xdc543869770b0772},
          {1184516667, 944640, 0x64958a81ed2397fb}, {1201200000, 944640, 0x3e5753f0098f03d0},
          {1217883334, 944640, 0xafff5fce3d9a8a37}, {1234566667, 944640, 0x8df6882ae7ac85d2},
          {1251250000, 944640, 0x308de8cda9671232}, {1267933334, 944640, 0x81659822a19db7be},
          {1284616667, 944640, 0x51f2f7ab73eb49df}, {1301300000, 944640, 0x54d222260d780d9e},
          {1317983334, 944640, 0x3aa7cd6e77c7195d}, {1334666667, 944640, 0x9b8ed7116705794e},
      });

  CreateView();
  commands_.SetFile(kBearFilePath);
  commands_.SetPlaybackRate(2.0);
  commands_.Play();
  QuitOnEndOfStream();

  Execute();
  EXPECT_TRUE(fake_audio_->renderer().expected());
  EXPECT_TRUE(fake_flatland_->expected());
  EXPECT_TRUE(fake_sysmem_->expected());
}

}  // namespace test
}  // namespace media_player
