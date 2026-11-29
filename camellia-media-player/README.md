# Camellia Media Player

`camellia-media-player` is a media playback service for Fuchsia, providing audio and video decoding and presentation capabilities to Camellia.

## Porting History

This codebase is a fork of the legacy Fuchsia media player (originally located at `//src/media/playback/mediaplayer` in older Fuchsia source trees). It was ported to the modern Fuchsia system architecture to support Camellia's desktop and session requirements.

Key porting changes include:
* **Flatland Scenic Integration**: Ported from the deprecated Gfx composition API to Scenic Flatland (`fuchsia.ui.composition`).
* **Sysmem2 Migration**: Updated the buffer allocator and memory allocation constraints to target the newer Sysmem2 protocol.
* **Modern Thread Safety**: Addressed thread checkers and strict thread boundary enforcement in newer Fuchsia toolchains.
* **Dynamic Target/Format Selection**: Added software-based YUV-to-BGRA conversion to support virtualized GPU restrictions.

---

## Summary of Porting Work & Fixes

During the porting and verification process, several critical issues were resolved to ensure correct rendering, prevent crashes, and pass the unit test suite:

### 1. Scenic Token Registration Race
* **Issue**: A race condition existed in `FidlVideoRenderer::View::AddBufferCollection` where Scenic Flatland's `RegisterBufferCollection` was called on an asynchronous channel before the Sysmem token synchronization (`Sync`) callback completed, causing intermittent test hangs.
* **Fix**: Deferred the call to `RegisterBufferCollection` until after the Sysmem token `Sync` callback fires, ensuring token registration is fully synchronized.

### 2. Destructor Re-entry Stalls
* **Issue**: During player teardown, callback invocations accessed partially destructed members of `PlayerImpl`, leading to crashes and thread checker panics.
* **Fix**: Added explicit clearing of `current_source_`, `new_source_`, and `source_impls_by_koid_` inside `PlayerImpl::~PlayerImpl` to prevent callback re-entry during destruction.

### 3. Scenic Present Credit Queueing (`kNoPresentsRemaining`)
* **Issue**: Scenic Flatland connections start with only 1 present credit. The player crashed with `kNoPresentsRemaining` when attempting to call `Present()` multiple times rapidly during layout changes.
* **Fix**: Implemented a credit-based presentation queue. The player tracks `present_credits_` via `OnNextFrameBegin` events. Frames are queued if no credits are available and flushed once new credits are granted by Scenic.

### 4. Sysmem2 Node Release and Sync
* **Issue**: Calling `Sync()` immediately after `Release()` on a Sysmem token triggered a `ZX_ERR_BAD_STATE` failure on real sessions. Furthermore, dropping token proxies without calling `Release()` caused `ZX_ERR_PEER_CLOSED` and logical collection failures.
* **Fix**: Removed the invalid `Sync` calls and added explicit `Release()` calls inside the `Sync` callback right before the token proxy is dropped.

### 5. Sysmem Allocation Constraints (`max_buffer_count`)
* **Issue**: Setting `constraints.set_max_buffer_count(0)` (which meant "no limit" in Sysmem v1) restricted allocations to exactly zero buffers in Sysmem v2, causing black screens.
* **Fix**: Removed the zero constraint entirely, letting Sysmem determine the buffer counts naturally.

### 6. Thread Checker Assertions
* **Issue**: Callbacks running on decoder worker threads (such as `BuildAVFrame`) triggered assertions when invoking thread-restricted main graph thread methods like `output()`.
* **Fix**: Implemented a thread-safe `std::atomic<bool> output_connection_ready_` flag to track state across thread boundaries without invoking restricted methods.

### 7. Goldfish Vulkan NV12 Compatibility
* **Issue**: In emulator environments (`scenic.cm-goldfish`), goldfish Vulkan does not support direct YUV/NV12 sampling, leading to format elimination.
* **Fix**: Implemented dynamic formatting. The player outputs native `kNv12` in tests, but dynamically configures `kArgb` (BGRA) in production, converting YUV420p frames to BGRA in software inside `CreateOutputPacket`.

### 8. YUV Reference Frame Corruption (Pink/Purple Tint)
* **Issue**: Converting YUV frames to BGRA *in-place* in the same payload buffer corrupted the reference frames held by FFmpeg in the Decoded Picture Buffer (DPB). Subsequent P/B-frames reconstructed from this corrupted data, producing a massive pink/purple blocky tint.
* **Fix**: Separated YUV decoding memory from BGRA display memory in production. FFmpeg decodes directly into private malloc-backed YUV buffers (retaining clean reference frames), and the software converter copies the converted pixels into dynamically allocated Sysmem display VMOs.

### 9. Dynamic Buffer Pooling
* **Issue**: Slow virtualized GPU composition in emulator environments led to buffer exhaustion and read/write races under a static 6-buffer limit.
* **Fix**: Configured the output buffer pool count dynamically: `6` in unit tests (to align with fake expectations) and `24` in production apps to ensure smooth recycling and eliminate races.

### 10. Performance Optimizations (Hardware Decoding & Software Converter)
* **Direct NV12 zero-copy on ARM64 (Option 2)**: Dynamically checks compiling architecture. On real hardware devices (ARM64 / VIM3), it targets and outputs native `kNv12` formats to Flatland without CPU-bound color space conversions or extra copies.
* **Google `libyuv` Local Fork Integration (Option 3)**: For software fallback (requiring BGRA conversion or NV12 formatting), we integrate a local fork of **Google's `libyuv`** inside `third_party/libyuv`. This compiles with architecture-specific compiler flags and vector assembly/intrinsics (SSE/AVX for x64, NEON for ARM64) to perform color space conversion and chroma interleaving using SIMD instructions.
  * Uses `libyuv::I420ToARGB` (limited range) and `libyuv::J420ToARGB` (full range) for highly optimized BGRA software conversion.
  * Uses `libyuv::I420ToNV12` for NV12 conversion, bypassing the Y-plane copy (reducing copy overhead by 2/3) by passing `nullptr` as the Y plane destination since it is already correctly positioned in memory.
* **Copy-free input tracking**: Kept the input payload buffers alive during conversion to eliminate per-frame allocations and copies of three temporary `std::vector` objects, achieving zero-allocation software rendering.

### 11. Scheduler Capability Routing Modernization
* **Issue**: The component manager printed verbose, disruptive `WARN` logs stating `protocol fuchsia.scheduler.RoleManager was not available... availability requested by the target has stronger guarantees than what is being provided at the source` during unit test runs under `test_manager`. In addition, running `camellia_play` in the session emitted a warning that `RoleManager` was not offered to the player component, causing thread priority configuration to fail with `ZX_ERR_PEER_CLOSED`.
* **Fix**:
  * Declared `fuchsia.scheduler.RoleManager` as an optional dependency (`availability: "optional"`) in all player manifests (`camellia-media-player.cml`, `camellia-media-player_isolate.cml`, and `camellia-media-player_tests.cml`).
  * Modernized the C++ unit test suites (`audio_consumer_tests.cc` and `mediaplayer_tests.cc`) to route `RoleManager` via RealmBuilder using the `Availability::OPTIONAL` setting.
  * Added `fuchsia.scheduler.RoleManager` to the list of offered parent capabilities in `camellia_session.cml` and `camellia_session.cml`, successfully routing the capability from the core parent down to `#camellia_media_player` in session environments.

---

### 12. Flatland Presentation Semantics and the Re-enabled Tests (2026-09-23)
* **Issue 1 -- release fences were attached to the wrong frame**: A Flatland `PresentArgs.release_fences` fence signals when the resources a present *removes* from the scene are free (`flatland.fidl`), not when the present's own image leaves the screen, as `ImagePipe2.PresentImage` did. The port attached present N's fence to packet N, so every frame's buffer went back to the decoder the moment it went on screen. The 24-buffer pool (section 9) made the resulting write-while-displayed race rare rather than impossible.
* **Issue 2 -- presentation time was dropped**: `PresentArgs.requested_presentation_time` was never set, so frames went up as soon as a present credit allowed instead of at their PTS.
* **Issue 3 -- a deferred present could carry a later frame**: `SetContent` was issued immediately, but the `Present` waited for a credit, so a queued present picked up whatever content was set last.
* **Issue 4 -- decoder padding was displayed**: Images were sampled at the coded size (e.g. 1280x738 for a 720p H.264 stream), and `video_size()` reported it.
* **Fix**: `FidlVideoRenderer::View` queues whole presents (`PendingPresent`: content, requested time, packet), issues `SetContent` only when the present is sent, and hands the present's fence to the packet it *replaces* (`on_screen_tracker_`). Images are cropped with `SetImageSampleRegion`, and `video_size()`/`pixel_aspect_ratio()` report the display size and the stream's PAR. On flush, presents not yet sent are discarded.
* **Tests**: The Gfx fakes (`FakeScenic`, `FakeSession`, `FakeImagePipe`) no longer compiled once Fuchsia deleted `fuchsia.ui.scenic.Session`. Since the Flatland port they had also checked nothing, because the player never created a Gfx image pipe, so `session().expected()` was trivially true. They are replaced by `test/fakes/fake_flatland.{h,cc}`, which applies presents at their requested time, signals fences with Flatland's semantics, maps the buffers through `FakeFlatlandAllocator`, and checks format, per-frame time, size and pixel hash (plus that an on-screen buffer is not rewritten). Frame 0 goes up before the timeline runs, so frame times are measured from frame 1. The video goldens were regenerated with `FakeFlatland::DumpExpectations()`. `fx test camellia-media-player_tests` runs all 7 components (~75 s on FEMU).

### 13. Follow-ups to Section 12: Formats, Memory, Letterboxing (2026-09-23)
Found while reviewing the port after section 12. Each item names the problem, the fix, and how it is verified. Everything below is done, and QA'd on FEMU unless it says otherwise.

* **Test detection in production code**: `ffmpeg_video_decoder.cc` checked for `/pkg/bin/camellia-media-player_tests` to choose NV12 and a 6-buffer pool, and `#if defined(__aarch64__)` for NV12 on hardware. So on x64 the tests checked NV12 while the product shipped BGRA, and the BGRA path had no golden. **Fix**: no detection at all; see the next item. The pool is a constant 6 everywhere.
* **Pixel format: NV12 first, BGRA fallback**: Simply offering both formats to sysmem does not express a preference. With a LINEAR modifier, x64 (and vim3, for a software decoder) has no format-cost entry for either format, so sysmem's tie-breaker picks the lower `images2.PixelFormat` value, which is B8G8R8A8 (101) over NV12 (104) (`logical_buffer_collection.cc`, `CompareImageFormatConstraintsTieBreaker`). **Fix**: the decoder asks for NV12 only. If the allocation fails (FEMU: goldfish Vulkan cannot sample NV12, section 7), `PayloadManager` now reports it to the output node (`Node::OnOutputSysmemAllocationFailed`) instead of never becoming ready, and the decoder reconfigures once with B8G8R8A8. NV12 needs no RGB conversion on devices whose compositor can sample it (NUC, vim3). **How real sysmem fails, found on FEMU**: it does *not* answer `WaitForAllBuffersAllocated` with an error; it closes the collection channel with the epitaph `ZX_ERR_INTERNAL`. The first version only handled the error response, so on FEMU the player hung on a black view while the unit tests passed. `PayloadManager` now treats a channel closure before the result as the failure (reported once per allocation, via `allocation_resolved_`), and the fake sysmem fails the same way, so the test covers the real signal. **Tests**: `PlayBear*` cover NV12; the new `PlayBearBgraFallback` fails the NV12 allocation and checks BGRA frames. **FEMU**: `all pixel_format(s) eliminated ... scenic.cm-goldfish`, then `falling back to B8G8R8A8` 2 ms later, then playback to end of stream.
* **Row stride comes from sysmem**: The decoder wrote rows at its own stride (aligned width x bytes per pixel). But every consumer lays the buffer out at sysmem's stride (`ImageFormatMinimumRowBytes` over the allocated `image_format_constraints`, rounded to the consumer's `bytes_per_row_divisor`). The two differ as soon as a consumer needs aligned rows, and the image then shears. BGRA at widths that are multiples of 16 happened to hide it, but NV12 at a width such as 854 would not. **Fix**: `Node::OutputSysmemImageFormatConstraints` exposes the allocated settings, and the decoder takes its stride from them when the output becomes ready and announces it in a revised stream type. **Test**: `PlayBearBgraFallback` makes the fake demand 2048-byte rows, so the stride is 6144 rather than 5120, and the pixel hashes are identical to the unpadded run. A mutation that ignores the stride fails every frame.
* **Color space for sysmem**: `fidl::To<ImageFormatConstraints>` mapped an unknown or full-range (JPEG) color space to SRGB even for NV12. Sysmem pairs YUV formats only with YUV color spaces, so under NV12-first every such stream would have failed its allocation and fallen back for no reason. **Fix**: RGB is always SRGB; YUV maps JPEG to REC601_NTSC_FULL_RANGE and anything unknown to REC709.
* **Color matrix for BGRA**: The BGRA conversion used BT.601 for everything, so HD (BT.709) content was slightly off-colour. **Fix**: `I420ToARGBMatrix` with the stream's matrix and range (BT.601, BT.709 or BT.2020; limited or full).
* **NV12 reference-frame corruption**: Section 8 fixed this for BGRA only. In the NV12 path ffmpeg decoded straight into the sysmem buffer and `CreateOutputPacket` rewrote its chroma planes in place (I420 to NV12), although ffmpeg still held that frame as a reference for later P/B frames. **Fix**: both formats decode into private I420 buffers and convert *out of place* into the sysmem buffer (`I420ToNV12` / `I420ToARGB`). This also removes the per-frame chroma scratch `std::vector`. **Verified by**: with the same per-pixel conversion and deterministic old hashes, frame 0 (the I-frame) and frame 2 hash exactly as before, and every other frame changed, so the predicted frames had been built on rewritten chroma.
* **Per-frame decode allocation**: The BGRA path `malloc`ed and zero-filled a whole frame for every frame. **Fix**: `DecodeBufferPool` recycles decode buffers (thread-safe, because ffmpeg frame threading calls `get_buffer2` from its own threads) and zero-fills each buffer only when it is first allocated.
* **24 output buffers**: About 90 MB at 720p BGRA and 800 MB at 4K. Section 9's races at 6 buffers were section 12's release-fence bug. **Fix**: 6, which is upstream's value.
* **Per-frame `zx_cache_flush`**: `PresentPacket` flushed every frame's whole buffer on the renderer thread. x86 caches are coherent with device reads, so this was pure cost there. **Fix**: flush only on architectures that need it (non-x86).
* **Aspect ratio: letterbox in the renderer**: The video was stretched to fill the view. The renderer is the component that knows the display size and pixel aspect ratio, and learns about a mid-stream change on the exact frame it happens. A client only learns later, from `PlayerStatus`, and every embedder would have to repeat the fit. **Fix**: the root transform carries a black fill the size of the view, and the video transform is sized to the largest rect of the stream's display aspect (display size x PAR) that fits, and centred (`fidl/letterbox.h`, pure and unit-tested). "Black" is now removing the image from the video transform (`SetContent` with id 0). **Tests**: `letterbox_test.cc`, plus the fake checks every frame's destination rect (0,96 1024x576 in its 1024x768 view). **FEMU**: `camellia_play`'s 1146x552 window shows the video pillarboxed at 16:9. A client that wants no bars sizes its window to `PlayerStatus.video_size` / `pixel_aspect_ratio`, which is window policy and stays with the client.
* **Renderer never freed**: `View` and `ReleaseTracker` held `shared_ptr`s to the renderer that owns them, so it formed a cycle (inherited from upstream). **Fix**: both hold `weak_ptr`s.
* **Missing "buffers too small" guard**: Upstream skipped `UpdateImages` when the payload VMOs were smaller than an image; the port dropped the check, and `CreateImage` on an undersized buffer is a Flatland error that closes the channel. **Fix**: restored, with the size computed for the stream's pixel format.
* **Diagnostics**: The allocator identifies itself with `SetDebugClientInfo` (`bootstrap/sysmem` Inspect shows `camellia-media-player_isolate`), and collections carry a low-priority `SetName`, which a consumer's own name (Flatland's `FlatlandImageMemory-N`) overrides. The ERROR-level debug logs left in `payload_manager.cc` are gone.
* **Decoded pixel formats other than 8-bit 4:2:0**: this bullet first said they were "dropped with one error log". That was wrong: they crashed the player. Fixed in section 14.

### 14. Decoded Pixel Formats: 8/10/12-bit, 4:2:0/4:2:2/4:4:4 (2026-09-23)
* **Issue: a crash, not a dropped frame.** `VideoStreamType::PixelFormat` had no values for layouts other than 8-bit 4:2:0. So the demuxer turned a 10-bit or 4:2:2 stream's format into `kUnknown`, the codec context got `AV_PIX_FMT_NONE`, and `StreamTypeFromVideoCodecContext` hit `FX_LOGS(FATAL)` while the graph was being built. Any High 10 or High 4:2:2 H.264, VP9 profile 1-3 file, or 4:4:4 screen recording took the player down.
* **Fix, part 1: say what the stream is.** The enum gains libyuv-named layouts (`kI422`, `kI444`, `kI010`, `kI210`, `kI410`, `kI012`, `kI212`, `kI412`) and `kOther`, for "a real format this player cannot convert" as opposed to `kUnknown` ("not known yet"). The FATAL is gone: the stride comes from `av_image_get_linesize`, and is 0 when unknown.
* **Fix, part 2: refuse cleanly.** `FfmpegDecoderFactory` refuses a video stream whose format is `kOther`, or whose opened context reports a format `CanConvert` rejects. The renderer sink then reports `PROBLEM_VIDEO_ENCODING_NOT_SUPPORTED` in `PlayerStatus` and audio carries on, which is the same path a missing codec takes.
* **Fix, part 3: convert them.** `ffmpeg/frame_converter.{h,cc}` (`CanConvert`, `ConvertFrame`) handles planar YUV at 8, 10 and 12 bits with 4:2:0, 4:2:2 and 4:4:4 chroma, into both output formats. All of it goes through libyuv. It is a single pass where libyuv has a direct function (`I420`/`I444`/`I010ToNV12`, and `I*/I0*/I2*/I4*ToARGBMatrix`). Otherwise the Y plane is written straight into the output and the chroma is staged in a reusable scratch buffer (`I422`/`I210`/`I410`/`I012`/`I212`/`I412ToI420` then `MergeUVPlane`, and for 12-bit 4:2:2/4:4:4 to BGRA, `I212ToI422`/`I412ToI444` first). The RGB matrix follows the frame's color space and range.
* **What it does not do**: the output is always 8-bit (NV12 or B8G8R8A8), so 10/12-bit streams play at 8-bit precision; NV12 filters 4:2:2/4:4:4 chroma down to 4:2:0, while BGRA keeps it. There is no HDR tone mapping: a PQ/HLG stream plays with the BT.2020 matrix and looks flat, and Flatland does not composite HDR anyway. Still refused: planar RGB (e.g. RGB H.264), greyscale, palettized, and anything above 12 bits.
* **Tests**: `frame_converter_test` checks all 12 accepted `AVPixelFormat`s into both outputs: a solid non-grey colour against an 8-bit I420 reference (full-range references for the YUVJ formats), padded strides with sentinel bytes, and BT.709 matrix selection. That is 26 cases. `mediaplayer_tests` plays synthetic clips from `test/data/` (see `make_test_clips.sh`: ffmpeg's `testsrc2`, 128x72, 10 frames, no third-party content): H.264 High 10 and High 4:2:2, VP9 profiles 1, 2 and 3, and VP9 profile 2 through the BGRA fallback. Each checks format, letterbox, timing and per-frame hashes. `UnsupportedPixelFormatReportsProblem` (RGB H.264) and `UnsupportedCodecReportsProblem` (HEVC) check that the player reports a problem rather than crashing. The fake sysmem gained `SetAutoAllocate(reject)` so these tests need no hand-written buffer expectations.
* **FEMU**: the 12-bit 4:4:4 VP9 clip, played through `camellia_play`, fell back to BGRA (goldfish again) and shows the same frame as the host's own `ffmpeg` decode: bars, gradient, noise and timecode.

## High-Frequency Log Cleanup

To prevent system log flooding and performance degradation during media playback, high-frequency per-packet logging was cleaned up:
* Removed debugging outputs in `BuildAVFrame` (audio & video), `CreateOutputPacket`, `PutInputPacket`, and `SendPacket` callback.
* Downgraded setup/initialization logs in `FidlProcessor`, `FidlDecoderFactory`, and `FfmpegAudioDecoder` from `ERROR` to `INFO`.

---

## Common System Logs & Warnings Explained

You may observe the following logs during player startup and playback. They are **benign, expected behavior** and do not indicate errors:

* **`EnsureProvisionedSysmemVmoAllocator called, is_bound=1`** / **`FidlVideoRenderer::SetStreamType: pixel_format=1...`**
  * *Explanation*: These are printed at the `ERROR` severity by `payload_manager.cc` and `fidl_video_renderer.cc`, but they are actually **debug messages** misusing the `ERROR` severity level to bypass system log filters. They indicate successful Sysmem allocation and video format configuration.
* **`Failed to call fuchsia.scheduler.GetProfile...`** / **`No capability available at path...ProfileProvider...`**
  * *Explanation*: The media player requests thread scheduling profiles from the Fuchsia scheduler to prioritize playback threads. When running on emulators (FEMU) or in test environments, this capability is not routed, so the component manager warns about it. The player safely falls back to standard scheduler priority.
* **`Optional protocol fuchsia.scheduler.RoleManager was not available...`**
  * *Explanation*: Under unit tests, the test environment run by `test_manager` does not offer `RoleManager` capability to the test root. Because the player declares this protocol as optional and the test runner routes it with optional availability, this is logged as a benign `INFO` log entry rather than a loud system `WARN` warning.
* **`fuchsia.scheduler.RoleManager::SetRole returned error: -25 (ZX_ERR_NOT_FOUND)`**
  * *Explanation*: This indicates that the connection to `RoleManager` was successful, but the requested scheduler role name (e.g., `"fuchsia.media.video.decode"`) is not defined in the active system configuration. This is expected and benign on generic virtualized emulators (FEMU) and workstation development builds.
  * *VIM3/Real Hardware Note*: When deploying to production physical targets like the **VIM3**, these thread priority roles must be defined and configured in the board/product assembly configuration so that the media player threads can run with high-priority real-time scheduling.
* **`protocol fuchsia.mediacodec.CodecFactory was not available...`**
  * *Explanation*: This indicates that hardware-accelerated codecs are not supported by the environment (which is expected inside emulators like FEMU). The player detects this and falls back to software-based FFmpeg decoding automatically.
* **`Protocol name not provided, cannot determine if input is local...`**
  * *Explanation*: An FFmpeg warning emitted because the demuxer received a file descriptor instead of a full URL scheme (like `file://`). Playback functions normally.
* **`Renderer::Pause called when not playing`**
  * *Explanation*: A minor warning from Fuchsia's `audio_core` service. The player issues a reset pause command during cleanup; if the renderer was already idle, the service warns about it. This is safe and handled gracefully.
* **`OUTPUT UNDERFLOW: Missed mix target...`** / **`Recovered after...`**
  * *Explanation*: Warnings from `audio_core` indicating that the host CPU running the emulator missed the real-time audio mixing deadline. This is common under virtualization.
* **`Boot Item ZBI_TYPE_SERIAL_NUMBER not found`** / **`Failed to get serial...`**
  * *Explanation*: Standard warnings printed when running inside an emulator, which lacks a physical serial number.

---

## Supported Formats

What plays is decided by the ffmpeg build the player links (`//src/media/lib/ffmpeg`, the prebuilt `default` profile), plus whatever hardware decoders the device's `fuchsia.mediacodec.CodecFactory` offers. The player asks `CodecFactory` first and falls back to ffmpeg. Checked against the prebuilt's `config_components.h` on 2026-09-23.

### Containers
MP4/MOV, Matroska/WebM, Ogg, AVI, WAV, MP3, AAC (ADTS), FLAC, AMR, GSM. **Not included:** MPEG-TS (broadcast, and HLS segments), MPEG-PS (DVD), FLV, ASF/WMV.

### Video (software, every device)
* **H.264**: 8-bit, High 10 and High 4:2:2 (section 14)
* **VP9**: profiles 0-3 (8/10/12-bit, 4:2:0/4:2:2/4:4:4)
* **VP8**, **MPEG-4 Part 2**, **H.263**, **Theora**, **VP3**
* Decoded layouts: planar YUV at 8/10/12 bits, 4:2:0/4:2:2/4:4:4, displayed at 8-bit (section 14). Other layouts are refused with `PROBLEM_VIDEO_ENCODING_NOT_SUPPORTED`.
* **Not included:** HEVC/H.265, AV1, MPEG-2, VC-1, ProRes. A file with one of these reports `PROBLEM_VIDEO_ENCODING_NOT_SUPPORTED` (tested for HEVC).

### Video (hardware, device-dependent)
* **vim3** (Amlogic decoder driver): H.264, VP9, MPEG-2.
* **x64 (FEMU, NUC)**: none. Fuchsia removed its Intel hardware codec upstream (commit `98b39c3fb74`, 2024-04-22). See "Next steps".
* This list used to claim HEVC and AV1 "via hardware acceleration". No in-tree driver provides either.

### Audio
AAC / AAC-LATM, MP3, Opus, Vorbis, FLAC, PCM (8/16/24/32-bit integer, 32-bit float, A-law, mu-law), SBC, aptX, AMR-NB / AMR-WB, GSM-MS. **Not included:** AC-3 / E-AC-3 (Dolby Digital / Digital Plus), DTS, TrueHD, ALAC, WMA. Surround channel layouts have not been tested.

## Next Steps: Broader Format Coverage

Sections 13 and 14 made the engine general: a decoded frame in any planar YUV layout reaches the screen through one converter, and an unsupported stream fails cleanly. What still limits coverage is the **ffmpeg build**, which is a stripped-down prebuilt, and **how media arrives** (local files only). Neither is an engine change.

### Step 3: build ffmpeg in-tree with more codecs
* **What**: set `use_prebuilt_ffmpeg = false` and build `//third_party/ffmpeg` with a Camellia profile that adds, in order of value: **HEVC** (iPhone and most phone recordings), **AV1** (via dav1d; web video and newer cameras), **MPEG-2** (DVD, broadcast), **AC-3 / E-AC-3**, **ALAC**, the **MPEG-TS** demuxer, and **swscale / swresample** as a fallback converter for layouts libyuv lacks.
* **Cost**: `//third_party/ffmpeg` is not in this checkout, so it needs a manifest (jiri) addition. That is a change outside `//src/camellia` and must be blessed per `third_party_patches/README.md`. Build time grows, and every added codec is attack surface in a process that parses untrusted files.
* **Engine work**: small. A new codec needs an `EncodingFromCodecId` / MIME mapping (`fidl_type_conversions.cc` already lists HEVC and AV1). New decoded layouts go into `CanConvert` / `ConvertFrame` with a test in `frame_converter_test.cc` and a clip in `test/data/`.
* **Patents: the decision that is yours, not the build's.** ffmpeg's LGPL licence covers the *code*. Patents are separate: in jurisdictions that recognise software patents, *distributing* a decoder can need a patent licence, whatever the code's licence. Personal and development use is a different situation from shipping Camellia to others. The summary below is orientation, not legal advice. Check the current state before distributing anything.

  | Format | Status (as generally understood, 2026) | Notes |
  |---|---|---|
  | H.264, AAC | Pooled patents (Via LA); some still in force | **Already in the current build.** Not a new category of risk. |
  | HEVC / H.265 | Several competing pools (Access Advance, Via LA) plus independent licensors | The most fragmented and expensive landscape; the main reason browsers and Linux distributions leave it out or make it optional. |
  | AV1, VP9, VP8 | Royalty-free licence from AOMedia / Google | A third-party pool (Sisvel) asserts patents; AOMedia disputes it. dav1d is BSD-licensed. |
  | MPEG-2 video, MP3 | Patents expired | Safe to add on patent grounds. |
  | AC-3 (Dolby Digital) | Core patents widely reported expired | E-AC-3, TrueHD and Atmos are a different, Dolby-licensed matter. |
  | DTS | Check | Status varies by extension (DTS-HD, DTS:X). |
  | Opus, Vorbis, FLAC, ALAC | Royalty-free / open licences | Safe to add. |

  A reasonable split: add the patent-clear set (AV1, MPEG-2, AC-3, ALAC, MPEG-TS, swscale/swresample) unconditionally, and put HEVC and E-AC-3 behind a separate build profile that is off by default, so a distributable build and a personal build are one GN argument apart.

### Step 4: streaming (HLS / DASH)
* **What**: play `http(s)://` playlists, not just local files. HLS (`.m3u8`, MPEG-TS or fMP4 segments) and DASH (`.mpd`, fMP4) cover almost all web and broadcast streaming.
* **Why it is a separate task**: the player's source today is a single seekable reader (`camellia_play` downloads a URL to `/tmp` first). Streaming needs a playlist parser, segment fetching with retry, adaptive bitrate (switching quality as bandwidth changes, which means a mid-stream format revision the renderer already handles), live-edge handling, and seeking across segments. ffmpeg's `hls` / `dash` demuxers could do the parsing, but they need its network protocols, which conflicts with Fuchsia's sandboxing (the player has no sockets). Fetching belongs in a component with network capabilities that hands the player segments.
* **Depends on**: step 3's MPEG-TS demuxer for HLS. DRM (Widevine and similar) is out of scope: it needs a CDM and a protected media path Fuchsia only has on specific hardware.

### Also considered: hardware decoding on the NUC (not available today)
Fuchsia used to ship Intel hardware video decoding as `codec_runner_intel_gen`. It was a prebuilt package from CIPD holding Intel's media-driver and libva behind the adapter in `//src/media/codec/codecs/vaapi`, and the Intel GPU driver `msd-intel-gen` advertised it to `fuchsia.mediacodec.CodecFactory`. Commit `98b39c3fb74` ("[boards][media] Remove Intel media codecs", 2024-04-22) removed the package from the x64 board, deleted its build target, and dropped the advertisement from `msd-intel-gen`. The README there now reads "VAAPI codecs on Intel are no longer supported." This is **independent of ffmpeg**: hardware decoding comes through `CodecFactory`, which the player already tries first, so the player itself would need no change.

**The stack, and whether it is open source.** Every layer is open source, so reviving it is legally unencumbered. The patent questions in step 3 depend on which *formats* are decoded, not on this code.

| Layer | Role | Licence | In this checkout? |
|---|---|---|---|
| libva | The standard video-acceleration API a codec runner calls | MIT | Yes, `//third_party/intel/libva` |
| Intel media-driver (iHD) | Turns libva calls into GPU video-engine commands | MIT (some files BSD-3); Intel, on GitHub | No. Fuchsia kept a fork (`fuchsia.googlesource.com/third_party/github.com/intel/media-driver`) whose OS layer talks **Magma** instead of Linux's i915/xe interface |
| VA-API codec adapter | Serves `fuchsia.mediacodec` on top of libva (H.264, VP9, MJPEG) | BSD (Fuchsia) | Yes, `//src/media/codec/codecs/vaapi`, as a test-only library with no component |
| `msd-intel-gen` | Fuchsia's Intel GPU kernel-side driver (Magma system driver) | BSD (Fuchsia) | Yes, `//src/graphics/drivers/msd-intel-gen` |

**Intel GPUs Fuchsia's driver supports.** `msd-intel-gen/src/device_id.h` lists two generations, and a GPU not in this list gets no Vulkan either, so Scenic, not just video, would not run on it:
* **Gen9**: Skylake (HD 510/515/520/530, Iris 540, Iris Pro 580) and Kaby Lake / Amber Lake (HD 615/620/630, Iris 640/650/655).
* **Gen12**: exactly one device, `0x9A49`, "Intel(R) Xe Graphics (Tigerlake GT2)". That is the **NUC11TNHi5's i5-1135G7**, Camellia's primary hardware target.
* **Not supported**: every other Gen12 part (other Tiger Lake SKUs, Rocket Lake, Alder Lake, Raptor Lake), Meteor Lake and later, and discrete Arc.

**The NUC's kernel side appears intact.** The 2024 removal took out only the user-space package and the `CodecFactory` entry. `msd-intel-gen` still creates a `VideoCommandStreamer`, enables the Gen12 video-decode interrupt (`GtInterruptEnable1Gen12::enable_video_decode`), and accepts command buffers aimed at the video engine (`kMagmaIntelGenCommandBufferForVideo`). This is from reading the code; nothing has been run on the NUC.

**Reviving it on the NUC** (a research item, not scheduled):
1. **Spike first, about half a day.** Fetch the Fuchsia media-driver fork (the old route was `jiri init -fetch-optional=vaapi-intel`; it may no longer be served), check its history for Gen12 / Tiger Lake support, and see whether it builds against today's Magma SDK. The removed prebuilt may only ever have been validated on Gen9.
2. Restore the codec runner component (`codec_runner_intel_gen`) over the adapter in `//src/media/codec/codecs/vaapi`.
3. Re-add the `ICD_SUPPORT_FLAG_MEDIA_CODEC_FACTORY` entry in `MsdIntelDevice::GetIcdList`. That is a Fuchsia GPU-driver change outside `//src/camellia`, to be blessed per `third_party_patches/README.md`.
4. Validate on the NUC: H.264 and VP9 at 4K, compared against the software path's CPU cost (H0). FEMU has no Intel GPU and cannot test any of it.

**Newer Intel drivers and GPUs are two separate questions:**
* **A newer media-driver on the NUC: feasible.** Upstream's OS layer targets Linux's i915/xe kernel interface. Fuchsia's fork replaced it with Magma calls, and that layer is the whole port. Taking a newer upstream means rebasing it, which is real but bounded work, and Tiger Lake is a mature target in Intel's driver.
* **Newer Intel GPUs: a much bigger project.** They are absent from `msd-intel-gen` entirely. Supporting them means new device IDs at least, and likely generation-specific engine, memory and power-management work in the kernel-side driver, before either Vulkan or video works. Fuchsia upstream is not doing this, so Camellia would own it.
