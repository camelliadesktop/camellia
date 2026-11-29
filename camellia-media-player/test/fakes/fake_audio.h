// Copyright 2018 The Fuchsia Authors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
#ifndef SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_AUDIO_H_
#define SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_AUDIO_H_
#include <fuchsia/media/cpp/fidl.h>
#include <lib/async/default.h>
#include <lib/sys/component/cpp/testing/realm_builder.h>

#include <memory>
#include <queue>
#include <vector>

#include "lib/fidl/cpp/binding_set.h"
#include "src/camellia/camellia-media-player/test/fakes/fake_audio_renderer.h"
namespace media_player {
namespace test {
// Implements Audio for testing.
class FakeAudio : public fuchsia::media::Audio, public component_testing::LocalComponentImpl {
 public:
  FakeAudio(async_dispatcher_t* dispatcher)
      : dispatcher_(dispatcher), fake_audio_renderer_(dispatcher) {}
  ~FakeAudio() override = default;

  // Returns a request handler for binding to this fake service.
  fidl::InterfaceRequestHandler<fuchsia::media::Audio> GetRequestHandler() {
    return bindings_.GetHandler(this);
  }
  FakeAudioRenderer& renderer() { return fake_audio_renderer_; }
  bool create_audio_renderer_called() const { return create_audio_renderer_called_; }
  // Audio implementation.
  void CreateAudioRenderer(
      fidl::InterfaceRequest<fuchsia::media::AudioRenderer> audio_renderer_request) override {
    fake_audio_renderer_.Bind(std::move(audio_renderer_request));
    create_audio_renderer_called_ = true;
  }
  void CreateAudioCapturer(
      fidl::InterfaceRequest<fuchsia::media::AudioCapturer> audio_capturer_request,
      bool loopback) override {
    FX_NOTIMPLEMENTED();
  }
  void OnStart() override { outgoing()->AddPublicService(bindings_.GetHandler(this, dispatcher_)); }

 private:
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::media::Audio> bindings_;
  FakeAudioRenderer fake_audio_renderer_;
  bool create_audio_renderer_called_ = false;
};
class FakeAudioCore : public fuchsia::media::AudioCore,
                      public component_testing::LocalComponentImpl {
 public:
  FakeAudioCore(async_dispatcher_t* dispatcher) : dispatcher_(dispatcher) {
    fake_audio_renderers_.emplace_back(std::make_unique<FakeAudioRenderer>(dispatcher_));
  }
  ~FakeAudioCore() override = default;

  // Returns a request handler for binding to this fake service.
  fidl::InterfaceRequestHandler<fuchsia::media::AudioCore> GetRequestHandler() {
    return bindings_.GetHandler(this, dispatcher_);
  }
  // Returns default/first renderer to be created
  FakeAudioRenderer& renderer() { return *fake_audio_renderers_.front(); }
  // Audio implementation.
  void CreateAudioRenderer(
      fidl::InterfaceRequest<fuchsia::media::AudioRenderer> audio_renderer_request) override {
    // Some tests create multiple renderers, so support that, although we don't currently expose a
    // way to expect packets on the later ones.
    if (fake_audio_renderers_.front()->is_bound()) {
      fake_audio_renderers_.emplace_back(std::make_unique<FakeAudioRenderer>(dispatcher_));
    }
    fake_audio_renderers_.back()->Bind(std::move(audio_renderer_request));
  }
  void CreateAudioCapturerWithConfiguration(
      ::fuchsia::media::AudioStreamType stream_type,
      ::fuchsia::media::AudioCapturerConfiguration configuration,
      ::fidl::InterfaceRequest<::fuchsia::media::AudioCapturer> audio_capturer_request) override {}
  void CreateAudioCapturer(
      bool loopback,
      ::fidl::InterfaceRequest<::fuchsia::media::AudioCapturer> audio_in_request) override {}
  void SetRenderUsageGain(::fuchsia::media::AudioRenderUsage usage, float gain_db) override {}
  void SetCaptureUsageGain(::fuchsia::media::AudioCaptureUsage usage, float gain_db) override {}
  void BindUsageVolumeControl(
      ::fuchsia::media::Usage usage,
      ::fidl::InterfaceRequest<::fuchsia::media::audio::VolumeControl> volume_control) override {}
  void GetVolumeFromDb(::fuchsia::media::Usage usage, float gain_db,
                       GetVolumeFromDbCallback callback) override {
    callback(0.5f);
  }
  void GetDbFromVolume(::fuchsia::media::Usage usage, float volume,
                       GetDbFromVolumeCallback callback) override {
    callback(-20.0f);
  }
  void SetInteraction(::fuchsia::media::Usage active, ::fuchsia::media::Usage affected,
                      ::fuchsia::media::Behavior behavior) override {}

  void SetRenderUsageGain2(::fuchsia::media::AudioRenderUsage2 usage, float gain_db) override {}
  void SetCaptureUsageGain2(::fuchsia::media::AudioCaptureUsage2 usage, float gain_db) override {}
  void BindUsageVolumeControl2(
      ::fuchsia::media::Usage2 usage,
      ::fidl::InterfaceRequest<::fuchsia::media::audio::VolumeControl> volume_control) override {}
  void GetVolumeFromDb2(::fuchsia::media::Usage2 usage, float gain_db,
                        GetVolumeFromDb2Callback callback) override {
    fuchsia::media::AudioCore_GetVolumeFromDb2_Response response;
    response.volume = 0.5f;
    fuchsia::media::AudioCore_GetVolumeFromDb2_Result result;
    result.set_response(std::move(response));
    callback(std::move(result));
  }
  void GetDbFromVolume2(::fuchsia::media::Usage2 usage, float volume,
                        GetDbFromVolume2Callback callback) override {
    fuchsia::media::AudioCore_GetDbFromVolume2_Response response;
    response.gain_db = -20.0f;
    fuchsia::media::AudioCore_GetDbFromVolume2_Result result;
    result.set_response(std::move(response));
    callback(std::move(result));
  }
  void SetInteraction2(::fuchsia::media::Usage2 active, ::fuchsia::media::Usage2 affected,
                       ::fuchsia::media::Behavior behavior) override {}
  void handle_unknown_method(uint64_t ordinal, bool method_has_response) override {}
  void ResetInteractions() override {}
  void LoadDefaults() override {}
  void OnStart() override { outgoing()->AddPublicService(bindings_.GetHandler(this, dispatcher_)); }

 private:
  async_dispatcher_t* dispatcher_;
  fidl::BindingSet<fuchsia::media::AudioCore> bindings_;
  std::vector<std::unique_ptr<FakeAudioRenderer>> fake_audio_renderers_;
};
}  // namespace test
}  // namespace media_player
#endif  // SRC_CAMELLIA_CAMELLIA_MEDIA_PLAYER_TEST_FAKES_FAKE_AUDIO_H_
