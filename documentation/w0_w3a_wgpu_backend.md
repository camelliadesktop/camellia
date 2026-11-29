# W0-W3a — wgpu rendering for libcosmic apps, chosen at compile time

Status: **W0-W5 done** (2026-11-22..24; §11-§13; ROADMAP.md, Epic W). Next: H0 on the NUC, then W6 (ROADMAP_LIBCOSMIC.md: VIM3 leg W6v, spike W6a, the Intel Vulkan driver W6). Covers W0
(feasibility spike), W2 (the `wgpu_fuchsia` crate), W3 (runtime
integration) and W3a (compile-time backend choice); W1 is folded in (§6),
W4 and W5 stay separate.

## 1. Goals and non-goals

**Goals**

1. A libcosmic application can be built to render with **wgpu on Vulkan**
   instead of tiny-skia, with no change to its source: the choice is one GN
   argument on its target.
2. Three build flavours: `cpu` (today's, the default), `gpu` and `cpu+gpu`
   (GPU with a run-time fallback to tiny-skia). Applets and the shell fleet
   stay `cpu`: a cpu build links no wgpu, naga or ash.
3. **Hardware-neutral.** Only core Vulkan 1.1 and the Fuchsia extensions; the
   physical device is whatever `fuchsia.vulkan.loader.Loader` enumerates; the
   image format is negotiated with sysmem. No code knows the driver
   (goldfish/gfxstream on FEMU, `msd-intel-gen` on the NUC, Mali on VIM3).
4. **Reuse the present loop.** The GPU path feeds the runtime's existing
   credit-gated, vsync-paced present (`surface.rs::present_direct`), its
   release-fence recycling, its watchdog (B23b) and its inspect (B30). Only
   where the pixels come from changes.
5. **No fork of wgpu or wgpu-hal** (Epic W tenet). The libcosmic fork's
   iced is already ours; the Fuchsia hook goes there, in the shape softbuffer
   already uses.

**Non-goals**

- The WM's own rendering (chrome, cursor, shadows): Flatland composition,
  untouched.
- Blur and shader effects (H3): unlocked by W5, not built here.
- Resize envelope and multi-window on the GPU path (W4). W3 recreates the
  swapchain on resize; one window per app is the W3 acceptance.
- Performance claims. FEMU's Vulkan is host SwiftShader through gfxstream;
  smoothness and memory numbers come from the NUC (W5, H0).
- Upstreaming. The design keeps that possible (no FIDL in the iced fork) but
  does not pursue it.

## 2. Facts (checked 2026-11-22)

| | |
|---|---|
| iced pin | `pop-os/iced` `229186b5` (S3.0). Its workspace wants **`wgpu = "28.0"`** (`std`, `wgsl`), `cryoglyph` git rev `e429a025`, `glam 0.25`. |
| wgpu 28 deps | `wgpu-hal`/`wgpu-core`/`wgpu-types`/`naga` 28.0.0, **`ash 0.38`**, `gpu-allocator 0.28`, `gpu-descriptor 0.3.2`. |
| Vendored today | `ash-0.38.0` (matches; ROADMAP said 0.37), `glam-0.25`, `range-alloc`. **Not**: wgpu*, naga, gpu-allocator, gpu-descriptor, cryoglyph. |
| iced fork | `iced_renderer` already has `tiny-skia` / `wgpu-bare` features and `fallback::Compositor<wgpu, tiny_skia>` (tries primary then secondary, honours `ICED_BACKEND`). Camellia stripped `iced_wgpu` from it (third_party_patches §libcosmic). `iced_wgpu` source is present at `forks/libcosmic/iced/wgpu/`. |
| iced_wgpu seam | `window/compositor.rs::present` gets a `wgpu::Surface`, takes `get_current_texture()` and calls `renderer.present(bg, format, &view, viewport)`: **any `TextureView` will do**. `Compositor::request` builds its own instance/adapter/device. |
| wgpu-hal 28 (Vulkan) | `Instance::init_with_callback` (add instance extensions), `Adapter::open_with_callback` (add device extensions, before `vkCreateDevice`), `Device::texture_from_raw(vk_image, desc, drop_callback, TextureMemory::External)`, `Queue::add_signal_semaphore(vk::Semaphore, Option<u64>)`; wgpu: `Adapter::create_device_from_hal`, `Device::create_texture_from_hal`, `Device::as_hal` (unsafe, guard). Raw handles: `raw_device()`, `raw_physical_device()`, `shared_instance().raw_instance()`. `Queue::as_hal` existence **not yet confirmed** (W0 checks). |
| Third-party build | gnaw builds each crate **once, with one feature set**. A second feature set means a second, hand-written GN target over the same source (precedent: `camellia_files:cosmic_files_client`, S3.6). |
| Crates that name the renderer | `iced_renderer`, `iced_widget` (default `Renderer` type), `iced` (facade), `libcosmic`; above them `winit_fuchsia_runtime` and every app. `iced_winit`, `iced_graphics`, `iced_core` do not. |
| FEMU | `ffx emu start` defaults to `gpu = swiftshader_indirect`: the guest's ICD is **goldfish/gfxstream** (`boards/x64`: `goldfish-vulkan`, `gfxstream-vulkan` in base) and SwiftShader runs on the host. "SwiftShader on FEMU" is therefore the default mode. An in-guest software ICD (`lavapipe-vulkan`) exists in the tree but is not on the board. |
| Flutter | The Fuchsia embedder lives on in `flutter/flutter`, `engine/src/flutter/shell/platform/fuchsia/flutter/` (BSD-3; `flutter/engine` archived 2025-02). The patterns we take are listed in §4.6. |

## 3. Decisions (operator, 2026-11-22)

1. **Own swapchain**: sysmem + `VK_FUCHSIA_buffer_collection` images
   imported into wgpu, presented by the runtime's loop. Not the imagepipe
   swapchain layer.
2. **`cpu | gpu | cpu+gpu`** per target; `cpu+gpu` falls back at run time
   with one WARN; a `gpu` build without Vulkan fails loudly at launch.
3. **Extend `winit_fuchsia_runtime`**, with Vulkan/sysmem code in a separate
   `wgpu_fuchsia` crate that knows nothing about windows.
4. **Vendor wgpu at iced's version** (28.0.x), Vulkan backend only; policy
   gates bypassed locally, blessed in third_party_patches.
5. **FEMU first** (default `swiftshader_indirect`), then the NUC; code is
   hardware-neutral.

## 4. Design

### 4.1 Layers

```
 app (unchanged source)
   |  cosmic::app::run
 libcosmic ── iced ── iced_renderer ──┬── iced_tiny_skia ── softbuffer_cosmic ─┐  FIDL-free
                                      └── iced_wgpu ─(cfg fuchsia: window::fuchsia)┤  hooks,
                                                                                   │  keyed by
 ──────────────────────────────────────────────────────────────────────────────────┘  ViewRef koid
 winit_fuchsia_runtime  (FIDL; registers both hooks per view; one present loop)
   ├── surface.rs     FuchsiaSurface::{TinySkia(..), Wgpu(..)}
   └── gpu.rs         process GpuContext; per-window GpuSwapchain
 wgpu_fuchsia       (FIDL + ash; no windows, no iced)
   ├── loader.rs        Vulkan entry through fuchsia.vulkan.loader (the tree's libvulkan)
   ├── context.rs       instance + device via init_with_callback / open_with_callback
   ├── sysmem.rs        sysmem2 collection, token duplicated for Vulkan and Flatland
   ├── vulkan_import.rs VK_FUCHSIA_buffer_collection -> VkImage -> wgpu::Texture
   ├── sync.rs          zx::Event <-> VkSemaphore; FOREIGN ownership barriers
   ├── slots.rs         pure slot state machine (state x owner x age), unit-tested
   └── swapchain.rs     N images; acquire / submit -> acquire fence / presented / released
```

The split repeats the CPU path exactly: softbuffer_cosmic's `fuchsia.rs`
holds a registry of FIDL-free callbacks keyed by the view's koid; the runtime
fills it. iced_wgpu gets the same thing.

### 4.2 The iced_wgpu hook (fork edit, `cfg(target_os = "fuchsia")`)

New `iced/wgpu/src/window/fuchsia.rs`, no FIDL, depends only on wgpu:

```rust
/// One per process, installed by the runtime before the first window.
pub struct GpuContext { pub instance: wgpu::Instance, pub adapter: wgpu::Adapter,
                        pub device: wgpu::Device, pub queue: wgpu::Queue,
                        pub format: wgpu::TextureFormat }
pub fn set_context(ctx: GpuContext);

/// One per view (window, popup, shell surface).
pub trait FrameSource: Send + Sync {
    /// Reserve an image of at least (w, h) physical pixels; Outdated if the
    /// swapchain must be rebuilt.
    fn acquire(&self, w: u32, h: u32) -> Result<AcquiredFrame, SurfaceError>;
    /// The render for `frame` has been submitted; hand it to the compositor.
    fn present(&self, frame: AcquiredFrame, damage: Option<&[Rectangle<u32>]>);
}
pub struct AcquiredFrame { pub index: usize, pub view: wgpu::TextureView,
                           pub age: u8 }
pub fn register_view(koid: u64, source: Arc<dyn FrameSource>);
pub fn unregister_view(koid: u64);
```

**As built (W3, 2026-11-23):** `window/fuchsia.rs` replaces
`window/compositor.rs` on Fuchsia (`window.rs` selects it with `#[path]`).
`FrameSource::acquire` returns `Err(Outdated)` (iced reconfigures and
redraws) or `Err(Skipped)` (the runtime has already told its redraw ledger
the render was dropped; iced treats the frame as done); `present(frame)` takes
no damage, because iced_wgpu redraws the whole target. The koid is read
through `wgpu::rwh`, wgpu's re-export of the patched raw-window-handle, so
iced_wgpu gains no dependency.

`compositor.rs` on Fuchsia: `Compositor::request` takes the installed
`GpuContext` instead of creating one (no context installed is
`Error::GraphicsAdapterNotFound`, which is what makes `fallback::Compositor`
try tiny-skia); `create_surface` reads the koid from the
`FuchsiaWindowHandle` and returns a `Surface::Fuchsia(Arc<dyn FrameSource>)`;
`present` calls `acquire`, `renderer.present(.., &frame.view, ..)`,
`present(frame)`. Everything else in iced_wgpu is untouched.

### 4.3 The runtime

- **Bootstrap** (`gpu`/`cpu+gpu` builds): on the FIDL worker, build the
  `GpuContext` through `wgpu_fuchsia::context` and install it. W0c showed
  the shape: `wgpu::Instance::new` with `Backends::VULKAN` (ash loads the
  package's `libvulkan.so` on Fuchsia; no custom instance needed), then the
  device through `Adapter::as_hal` + `open_with_callback` adding the six
  Fuchsia extensions, then `create_device_from_hal`. **`InstanceFlags` never
  includes `DEBUG`** (wgpu's default under `debug_assertions`, which Fuchsia
  builds have): it makes naga write `OpSource WGSL` (source language 10),
  which FEMU's host SwiftShader rejects, and the emulator process aborts --
  one GPU app would take the whole FEMU instance down. Failure:
  `gpu` build -- `panic!` with the Vulkan error and the loader's ICD list
  (fails loudly, decision 2); `cpu+gpu` -- one `WARN`
  ("no usable Vulkan device: ...; rendering with tiny-skia") and no context,
  so iced falls back. Inspect `root/render/backend = "wgpu" | "tiny_skia"`
  and `root/render/gpu/{device_name, driver_id, api_version}`.
- **As built (W3): not an enum.** A GPU window keeps `FuchsiaSurface`,
  whose bookkeeping is about buffers rather than pixels (the pool and its
  accounting and Inspect, content ids, release fences, generations,
  retirement, B12b parking). With a context installed `FuchsiaSurface::new`
  allocates a `GpuSwapchain` instead of VMOs: the buffers carry no mapping,
  the surface carries `gpu: Some(GpuImages)` (the swapchain and each image's
  pending acquire fence). The pool picks the index (`acquire_next`) and the
  swapchain follows (`acquire_at`); every pool release also recycles the slot
  (`GpuSwapchain::recycle`: from `Submitted` or `Presented`). The frame source
  (`gpu.rs::WindowFrames`) runs on the iced thread: acquire with B28's wait,
  render, `submit` outside the surface lock, store the fence, send the CPU
  path's `PresentFrame`. `present_direct` takes the fence into
  `PresentArgs.acquire_fences`. A frame whose surface was rebuilt meanwhile is
  dropped (`FrameDropped`), never released by index into the new surface.
  **No envelope yet:** iced_wgpu draws across the whole target, so a GPU
  swapchain is exactly the window's size and every size change rebuilds it
  (`resize_within_envelope` answers `Grow`); W4 brings a viewport-aware
  envelope.
- *(Original plan, superseded:)* **`FuchsiaSurface` becomes an enum** `TinySkia(CpuSurface) |
  Wgpu(GpuSwapchain)`. Which one a window has is decided once, by which
  hook iced's compositor actually used (the first `acquire` or
  `buffer_mut`), and recorded. Code that is backend-blind (credits, present
  timing, release fences, watchdog, parking) moves to methods on the enum or
  stays on the compositor; code that maps memory stays in `CpuSurface`.
- **Present**: `present_direct` is reused: set the image as content, sample
  region + destination size (B16c), arm the previous image's release fence,
  `Present` with `unsquashable`. The one addition is
  `acquire_fences: Some(vec![event])` for a GPU frame.
- **Parking** (B12b): a parked GPU window drops its swapchain, as a CPU one
  drops its buffers.

### 4.4 Images (`sysmem.rs`, `vulkan_import.rs`)

Flutter's `vulkan_surface.cc` sequence, sysmem2 throughout:

1. `fuchsia.sysmem2.Allocator.AllocateSharedCollection` -> token; `Duplicate`
   it for Flatland; `Sync`.
2. `fuchsia.ui.composition.Allocator.RegisterBufferCollection` with the
   Flatland token and an export token (the runtime already does this for the
   CPU path).
3. `vkCreateBufferCollectionFUCHSIA` with the Vulkan token;
   `vkSetBufferCollectionImageConstraintsFUCHSIA` with `minBufferCount = N`,
   format candidates **`B8G8R8A8_UNORM` then `R8G8B8A8_UNORM`**, sRGB colour
   space, usage `COLOR_ATTACHMENT | TRANSFER_SRC | TRANSFER_DST`,
   `requiredFormatFeatures = COLOR_ATTACHMENT`. sysmem settles format and
   tiling with Flatland's own constraints; we read the result back with
   `vkGetBufferCollectionPropertiesFUCHSIA` (no hardware assumption).
4. Per index: `vkCreateImage` chained with
   `VkBufferCollectionImageCreateInfoFUCHSIA{index}`; `vkAllocateMemory`
   chained with `VkImportMemoryBufferCollectionFUCHSIA{index}`; bind.
5. `wgpu_hal::vulkan::Device::texture_from_raw(image, desc,
   Some(drop_callback), TextureMemory::External)` and
   `Device::create_texture_from_hal`; the drop callback frees the image and
   memory, so wgpu owns nothing it did not allocate.
6. `Flatland.CreateImage` per index (the CPU path's code, shared).

Three images (`RENDER_BUFFER_COUNT`). Recreated on any size change in W3;
W4 brings the envelope.

**Format (W3).** iced builds its pipelines for one format, so a context
fixes one at start -- the first of `R8G8B8A8_UNORM` (Flutter's only format
on Fuchsia, the one every Fuchsia driver and Flatland agree on) and
`B8G8R8A8_UNORM` the device renders to with optimal tiling -- and every
swapchain asks sysmem for exactly that. W2's "offer both, sysmem chooses"
could hand two windows different formats.

**Colour (C0).** tiny-skia blends in sRGB-encoded space; iced_wgpu blends in
linear space unless built with `web-colors`. To keep themes and goldens
identical across backends, the image is a **`*_UNORM` texture written with
iced_wgpu's `web-colors` blending** (sRGB-encoded values, encoded blending,
like tiny-skia). Accepted cost: no linear-light blending, which nothing in
Camellia relies on.

### 4.5 Synchronisation (`sync.rs`)

- **Acquire fence (GPU done -> Flatland may read).** Per frame: a fresh
  `zx::Event`, a duplicate imported into a binary `VkSemaphore` with
  `vkImportSemaphoreZirconHandleFUCHSIA` (`ZIRCON_EVENT` handle type), queued
  with `Queue::add_signal_semaphore` before iced submits; the event goes in
  `PresentArgs.acquire_fences`. This is the fence the CPU path never used.
- **Release fence (Flatland done -> image reusable).** Unchanged from the CPU
  path: the previous present's event, waited on the worker, recycles the
  index. In Flatland a release fence applies to the *previous* present's
  content (Flutter's `flatland_connection.cc` keeps the same two lists).
- **Default (W3): the semaphore path**, on screen on FEMU (`gallery_gpu`).
  `CAMELLIA_GPU_SYNC=cpu` in a manifest falls back to the CPU wait.
- **W0 and the safe fallback.** Before the semaphore path is proven on a
  driver, `submitted()` waits on the CPU (`device.poll(WaitForSubmission)`)
  and presents with no acquire fence. Correct on every driver, at the cost of
  one frame of latency; the semaphore path replaces it once W0 passes it on
  that leg. If `Queue::as_hal` does not exist in wgpu 28, the CPU wait stays
  until it does (recorded, not worked around).
- **Queue ownership.** Each frame acquires the image from
  `VK_QUEUE_FAMILY_FOREIGN_EXT` and releases it back after rendering (layout
  `GENERAL`), as the platform's own `flatland-rainbow` Vulkan example does
  (`src/ui/examples/flatland-rainbow/src/render_vk.rs`); `vk_probe` does the
  same. Flutter skips the transfer; we follow the spec and the platform.
  **How, without forking wgpu (W2):** each transfer is a barrier in its own
  command encoder used only through `as_hal_mut`, submitted on wgpu's queue
  (acquire before the render, release after it; the release submission
  carries the acquire-fence semaphore). wgpu-core tracks nothing in a raw
  encoder, so the layout change is invisible to it; wgpu's belief is kept
  true by construction instead: the textures are created
  `RENDER_ATTACHMENT` only, so between wgpu uses they are always in
  `COLOR_ATTACHMENT_OPTIMAL`, which is exactly what our acquire produces and
  our release consumes. A fresh image needs no acquire (wgpu transitions it
  from `UNDEFINED` itself); an acquire whose render was abandoned leaves the
  image ours, so the next acquire skips the transfer -- the `Owner` column
  of `slots.rs`. The acquire is submitted before the model commits
  (`SlotModel::peek`), so a failed submit leaves nothing to undo.

Every wait the GPU path adds (the CPU wait, the acquire) is an input to the
B23b watchdog (design rule: every legitimate block is a watchdog input).

### 4.6 What we take from Flutter (patterns, not code)

| Flutter | here |
|---|---|
| `vulkan_surface.cc` `AllocateDeviceMemory` | §4.4 steps 1-5 |
| `SemaphoreFromEvent`, acquire/release events | §4.5 |
| `flatland_connection.cc` credits, two release-fence lists | already ours (B4/B26); compared, nothing to change |
| `vulkan_surface_pool.cc` exact-size pool, max count, age-out | W4 compares against our envelope (B11) instead |

Flutter allocates `R8G8B8A8_UNORM` only; we offer BGRA first because C0's
B8G8R8A8 is what the WM and the CPU path use, and accept either.

### 4.7 Compile-time choice (W3a)

**GN.** One argument on the Camellia app templates:

```gn
camellia_app_package("cosmic_gallery") {
  render_backend = "gpu"   # "cpu" (default) | "gpu" | "cpu+gpu"
  ...
}
```

It selects three things, so they can never disagree:

1. **Which build of the cosmic stack the binary links.** `cpu` uses
   today's gnaw targets (`//third_party/rust_crates:libcosmic`, unchanged:
   every existing app is untouched). `gpu` and `cpu+gpu` use
   `//src/camellia/render:cosmic_gpu` / `:cosmic_cpu_gpu`: second builds of
   `iced_renderer`, `iced_widget`, `iced`, `libcosmic` and
   `winit_fuchsia_runtime` over the same sources, with `--cfg feature=...`
   for `wgpu-bare` (+ `tiny-skia` for `cpu+gpu`), depending on the gnaw
   targets for everything below them. Generated, not hand-kept:
   `tools/gen_render_variants.py` reads the gnaw-generated
   `third_party/rust_crates/BUILD.gn` entries for those crates (sources,
   rustflags, env, deps), renames, adds the cfgs and swaps the deps; a host
   test fails when the output is stale. It joins the Fuchsia-upgrade recipe.
2. **The runtime feature** (`gpu`, `cpu_gpu`) that compiles `gpu.rs` and
   `wgpu_fuchsia` in.
3. **The manifest shard** `//src/camellia/winit_fuchsia_runtime/meta/gpu.shard.cml`
   (`use` `fuchsia.vulkan.loader.Loader`; sysmem2 and the Flatland allocator
   are already used) and the `app.ron` field `render = "gpu"` that §5 keys on.

**As built (W3):** `tools/gen_render_variants.py` writes
`//src/camellia/render/BUILD.gn` (gn-formatted; `--check` and
`tools/test_gen_render_variants.py`, in `run_all.py`'s host stage, fail when
stale). Each copy is the gnaw block with a new name, `output_name` and
`-Cmetadata`, the variant's features, its own sources listed (the strict
sources check: `enforce_source_listing = false` is allowed only in
`//third_party/rust_crates`; non-Rust compile-time inputs in `EXTRA_INPUTS`:
libcosmic's `external-link.svg` and `en/libcosmic.ftl`) and its deps mapped:
the other copies, else the crate's public group, else the gnaw target
itself, which 16 crates make visible to `//src/camellia/render` through
`visibility` in their `[gn.package]` sections (cargo-toml.patch; no Cargo
resolution change). `gpu` drops `tiny-skia` and the `iced_tiny_skia`
dependency from iced_renderer, iced and libcosmic; `cpu_gpu` keeps both.
The runtime is a GN template, `winit_fuchsia_runtime_library`
(`render_backend`), with `src/gpu.rs` behind the `gpu` feature and
`gpu_required` for the gpu build; an app names
`camellia_cosmic_stack("x") { render_backend = ... }`
(`render/render_backend.gni`), a group of the matching libcosmic and runtime.

`iced_wgpu`, `wgpu` and their dependencies are ordinary gnaw targets (one
feature set: Vulkan, WGSL in, SPIR-V out); only the gpu stack depends on them,
so a cpu binary's `gn desc --tree` contains none of them (W3a acceptance).

**Cost.** Two extra builds of five crates (libcosmic is the long pole) when
any gpu app is in the build; none otherwise.

### 4.8 Errors as the user sees them

- `gpu` app, no Vulkan: the app does not open; the store/launcher path shows
  the existing "could not start" notification; the log names the reason.
- `cpu+gpu` app, no Vulkan: opens, renders with tiny-skia; one WARN.
- Device lost mid-session: the window is torn down alone (B27); `cpu+gpu`
  does not switch backends at run time (iced cannot), the app restarts.

## 5. Routing and security

- **As built (W3a):** `app.ron`'s `render` (`"cpu"`, absent = cpu,
  `"gpu"`, `"cpu+gpu"`; validated) is a declaration, not a permission:
  `camellia_store`'s `granted_for` adds `render.gpu`
  (`camellia_apps::permissions::RENDER_GPU`, outside `ALL`, so no app can
  declare it and no Store or Settings page lists it) for an app that uses
  the GPU, and the app host's P7 path makes it a dynamic offer of
  `fuchsia.vulkan.loader.Loader` from the user layer's parent. The static
  offer to `#elements`/`#files_app` is gone (`camellia_user_session.cml`);
  the store's routing test holds that, and `camellia_apps` holds every
  bundled app's `render` to its manifest's use of `vulkan/client.shard.cml`.
  An app started by URL (`ffx session add`) gets no grants, so no loader: a
  `gpu` build panics, a `cpu+gpu` build falls back. **The web view** (URL
  launched, Chromium's Vulkan shard) loses the loader with this; it is
  blocked anyway (web_view_app/README.md) and gets a `render: "gpu"` app.ron when it is
  revived.
- **Found in W3:** the user layer already offers
  `fuchsia.vulkan.loader.Loader` statically to `#elements` and `#files_app`
  (since the media player work; the web view's Chromium shard uses it), so
  W3 needs no routing change and the rule below is W3a's *narrowing*: the
  static offer goes, `render = "gpu"` (and the web view) get the grant.
- `fuchsia.vulkan.loader.Loader` reaches an app only if its `app.ron`
  says `render = "gpu"`: the app host adds it as a **dynamic offer at
  launch**, as P7 does for Music/Pictures/network, never as a static
  collection offer to `#elements` (a capability a client never needed is not
  routed to it). No user consent: it is a declaration, not a permission.
  The session offers Loader to the app host's grant set; the shell fleet,
  greeter and Settings get none.
- `fuchsia.sysmem2.Allocator` and `fuchsia.ui.composition.Allocator` are
  already routed to every app.
- Threat model: the GPU driver is new attack surface reachable from an app.
  Mitigations are the platform's (Magma isolates clients per connection;
  the ICD runs in the client); Camellia's part is to route it only where
  declared and to keep the shell fleet and greeter off it.
- No new FIDL.

## 6. Environment (W1, folded in)

- FEMU: default `swiftshader_indirect`; nothing to set. W0 confirms the
  goldfish/gfxstream ICD enumerates and lists its extensions.
- Fallback leg if goldfish lacks `VK_FUCHSIA_buffer_collection` or
  `VK_FUCHSIA_external_semaphore`: add `lavapipe-vulkan` to
  `//local:camellia_standalone` (blessed) and retry; if neither works, the
  FEMU leg is `cpu+gpu`'s fallback only and GPU testing moves to the NUC.
- NUC: `workbench_eng.x64` carries the Intel MSD but no Intel ICD (§10.5);
  the Vulkan device there is lavapipe (CPU). W0's NUC leg is the same
  binary: `fx test camellia_vk_probe wgpu_fuchsia_device_tests` on the
  device (the live image's `fx set` needs `--with //src/camellia:tests`, or
  `fx test` publishes them over the network).

## 7. Order

1. **W0a — headless probe** (`//src/camellia/testing/vk_probe`, raw ash, no
   wgpu yet): enumerate through the loader; print device, driver and
   extensions; allocate a sysmem collection through
   `VK_FUCHSIA_buffer_collection`; clear it to a colour; export to Flatland
   as a child view; screenshot. Yes/no per leg (FEMU, NUC).
2. **W0b — vendor** wgpu 28 + naga + gpu-allocator + gpu-descriptor +
   cryoglyph (fork, git-only) + `iced_wgpu` via `//third_party/rust_crates`;
   bless. Put the stripped `iced_wgpu?/...` features back in
   `iced/renderer/Cargo.toml` (they are inert until a gpu stack enables them).
3. **W0c — wgpu triangle** in the probe through `wgpu_fuchsia` (W2's first
   cut): `create_texture_from_hal` on the imported images. W0 closes here.
4. **W2** — `wgpu_fuchsia` complete: swapchain, sync (CPU wait first, then
   semaphores per leg), unit tests for the index/fence state machine.
5. **W3** — iced_wgpu hook, `FuchsiaSurface` enum, `cosmic_gallery_app`
   renders on wgpu on FEMU.
6. **W3a** — the generator, `render_backend`, the shard, the `app.ron` field
   and the app host's grant; three builds of `cosmic_gallery_app`.

## 8. Tests

- Unit (host-independent): swapchain index/fence state machine
  (acquire/submit/present/release, rebuild on resize, park), extending
  `PresentLoopModel`; format negotiation picks from what sysmem returned;
  the generator's staleness test.
- Hermetic e2e (T4): `vk_probe` as a test component in a realm with the
  Loader (`vulkan-test.shard.cml`'s pattern); skips with a recorded reason on
  a target without Vulkan.
- Golden (T3): a `cosmic_gallery_gpu` scenario, pixel-diffed against the cpu
  gallery with a small tolerance (rasterisers differ in antialiasing; colours
  must not).
- W3a: `gn desc` assertion that the cpu gallery's tree has no
  `wgpu`/`naga`/`ash`; the `cpu+gpu` build on a target with Vulkan forced off
  logs exactly one WARN and renders.

## 9. Performance

- Memory: a GPU app holds the wgpu device, pipeline caches and naga's
  compiled shaders (several MB) plus three device-local images per window;
  a cpu app holds none of that. That is why applets stay `cpu`. W5 records
  both on the NUC at 4K.
- CPU: rasterisation leaves the app's CPU; on FEMU it moves to host
  SwiftShader, so FEMU timings say nothing (non-goal).
- IPC per frame: unchanged (one `Present`), plus one event handle.

## 10. Open questions

1. ~~`Queue::as_hal` in wgpu 28~~: exists (`wgpu/src/api/queue.rs`), so
   `add_signal_semaphore` is reachable; the semaphore path needs no fork.
2. Does a pNext pushed by `open_with_callback` survive wgpu-hal's own
   `add_to_device_create`? Only extensions are needed today (both FUCHSIA
   extensions are extension-only), so probably moot.
3. ~~Queue family ownership transfer~~: settled, FOREIGN acquire/release
   (§4.5).
5. ~~The NUC's ICD~~ (settled 2026-11-23): **there is no Intel Vulkan
   ICD to enable.** The x64 board carries the kernel side
   (`msd-intel-gen`, which knows Tiger Lake GT2 `0x9A49`, the NUC11's Iris
   Xe) and it advertises `fuchsia-pkg://fuchsia.com/libvulkan_intel_gen`,
   but no GN target builds that package: the tree's Mesa (25.3.4,
   `third_party/mesa-migrating`) has no Magma backend for ANV
   (`anv_magma*.c` are gone; `build/src/intel/vulkan/BUILD.gn` is stale),
   and the platform says so (`magma.gni`: "Intel devices are using lavapipe
   since Intel ANV was dropped"; assembly's `graphics.rs`: magma
   unsupported on x64, hence `allow_magma_icds = false`). Flipping
   `graphics.vulkan_icd.allow_magma` would change nothing. What the NUC
   has instead, **with no configuration change**: lavapipe (Mesa's CPU
   Vulkan, LLVM-JIT), allowed on x64 eng (`allow_lavapipe_icd = true`,
   checked on FEMU) and carrying all six extensions
   (`lvp_device.c`: `FUCHSIA_buffer_collection`,
   `FUCHSIA_external_memory/semaphore`, `EXT_queue_family_foreign`). On
   FEMU goldfish wins; on the NUC (no goldfish device) lavapipe is the
   device. So the NUC leg proves the gpu path's correctness on a second
   driver (a stricter one than SwiftShader about barriers is not
   guaranteed), **not GPU acceleration**: rendering stays on the CPU, in
   lavapipe's threads instead of tiny-skia's. Real Iris Xe acceleration
   means porting ANV's kernel interface to Magma on current Mesa -- a
   separate epic (proposed: **W6**), sized in weeks, not a setting.
   **Operator decision (2026-11-23): the NUC leg is out of W3a.** It moves
   to W6 with the Intel Vulkan driver work, so the NUC is first tested
   hardware-accelerated, not on lavapipe.
4. cryoglyph's licence (expected MIT/Apache-2.0/Zlib, as glyphon) --
   checked at vendoring.

## 12. W4 -- resize and multi-window on the GPU (2026-11-23)

**Goal.** A GPU window resizes like a CPU one (B11): a size that fits the
allocated images costs no allocation -- no sysmem, no Vulkan import, no
Flatland images -- only a different crop; a size that does not fit grows the
envelope by the same policy (`CAMELLIA_ENVELOPE_STEP`); an oversized envelope
is trimmed after the same debounce. Every window and popup of a GPU app has
its own swapchain (A8's seam: one `WindowRuntime`, one surface).

**How.** iced_wgpu takes its projection from the `Viewport` it is handed
(`Viewport::projection` over the physical size) and every render pass covers
the whole target. So the Fuchsia compositor presents with a viewport of the
**image's** physical size and the window's scale factor: the window's content
is drawn 1:1 at the image's top left, the rest is the clear colour, and
`present_direct`'s sample region (already the rendered size, B16c) crops it --
the CPU envelope exactly. Layout is untouched (it uses the window's size). The
hook's `AcquiredFrame` gains the image's size; `GpuSwapchain::acquire*`
accepts any size that fits; the runtime allocates GPU surfaces at the
envelope and stops forcing `Grow` (§4.3's W3 note).

**Cost.** A frame clears and composites the envelope, not the window: at most
one envelope step (default 128 px) of extra fill per axis, until the trim.
Measured below against a rebuild per resize step.

**Tests.** `wgpu_fuchsia_device_tests`: a smaller-than-image acquire renders
and is read back cropped-correct. A golden scenario resizes "Gallery (GPU)" by
its edge and checks by Inspect that the resize was served from the envelope
(`fits_total` up, `surface_rebuilds_total` unchanged), then crops it; a popup
(the Gallery's dropdown) draws through its own swapchain.

## 13. W5 -- default render backends (operator decisions, 2026-11-23)

The roadmap's W5 was "measure on the NUC and VIM3, then pick per-app
defaults". The operator took the decision without measurements (none are
meaningful before an accelerated GPU, W6): **GPU first, tiny-skia if the
GPU cannot be opened** -- `cpu+gpu` -- for the applications, CPU for the
shell. Measurement moves to W6 with the NUC.

| Component | Backend | Loader route |
|---|---|---|
| Files (`camellia_files`) | cpu+gpu | app.ron `render`, dynamic offer (`#files_app`) |
| Text Editor (`camellia_edit`) | cpu+gpu | app.ron `render`, dynamic offer |
| Settings app | cpu+gpu | static, WM -> `#settings` |
| Store app | cpu+gpu | static, WM -> `#store` |
| File chooser | cpu+gpu | static, user layer -> `#camellia_file_chooser` |
| Open-dialog example | cpu+gpu | none (started by URL: always falls back) |
| Gallery / Windows | cpu, and cpu+gpu as "Gallery (GPU)" / "Windows (GPU)" | app.ron `render` |
| Hello, Hello World | cpu | -- |
| Shell (panel, dock, launcher, applets, notifications, background, greeter) | cpu | none |

- **The gpu-only mode** stays supported and compiled
  (`winit_fuchsia_runtime:gpu_only_build_check` in `//src/camellia:tests`);
  no app ships it.
- **One stack per binary.** Every cpu+gpu binary asserts it links no part of
  the cpu stack (`camellia_cpu_stack_targets`: the cpu runtime and cpu
  libcosmic), as cpu binaries assert no wgpu (W3a): two libcosmics or two
  runtimes link but split the app's global state. So the libraries those
  apps share are built for their backend: the cosmic-files fork against the
  cpu+gpu libcosmic (its consumers -- Files, the chooser, the Text Editor --
  all are), and `camellia_apps` per backend (the launcher and dock keep the
  cpu build; Settings uses `camellia_apps_cpu_gpu`).
- **Hardware GPUs only (operator, 2026-11-24).** FEMU's Vulkan is
  SwiftShader on the host CPU through gfxstream: no acceleration, and its
  host side intermittently aborts the whole emulator when a Vulkan client
  tears down (`src/tcmalloc.cc:332] Attempt to free invalid pointer` at the
  end of `emulator.log`; seen twice in long suite runs, as the GPU Store
  closed; not reproduced by 6 open/close cycles alone nor by replaying the
  same 9 scenarios twice). So a cpu+gpu app uses a hardware GPU or none:
  `wgpu_fuchsia::classify` calls an adapter software if its Vulkan device
  type is CPU, its vendor is SwiftShader's (0x1ae0, whatever type the
  goldfish driver claims) or its name is a software rasteriser's
  (llvmpipe/lavapipe/softpipe); `DevicePolicy::HardwareOnly` skips those
  before opening anything, and the app draws with tiny-skia.
  `CAMELLIA_GPU_ALLOW_SOFTWARE=1` (manifest `environ`) allows them: the GPU
  test fixtures set it, so the wgpu path stays exercised on FEMU; the
  gpu-only build takes any device. **Logs:** every adapter
  (`wgpu_fuchsia: adapter '...' type ... vendor ... : a hardware GPU |
  software rendering (why)`), the policy (`W5: GPU device policy: ...`) and
  the outcome (`W5: rendering with wgpu on '...' (hardware)` or `W5:
  rendering with tiny-skia: ...`); Inspect `root/render/{policy, backend,
  fallback_reason}` and `render/gpu/kind`. On today's NUC (lavapipe) every
  cpu+gpu app therefore draws with tiny-skia until W6.
- **The GPU scenarios are opt-in.** The fixtures that still draw on
  SwiftShader (`gallery_gpu`, `gallery_gpu_resize`, `gpu_windows`,
  `gpu_windows_second`) aborted FEMU once more as "Gallery (GPU)" closed,
  silently this time, after every hardware-only app had passed. They are
  marked `gpu = true` and run in `run_all.py --only gpu` (the matrix's
  pattern); `gallery_cpu_gpu` (the fallback, which never touches Vulkan)
  stays in the default suite. On real GPUs none of this applies.
- **Investigation (2026-11-24): the crash was triggered by our bug.** The
  host core dumps (`coredumpctl`, five since W0c) all die on gfxstream's
  render thread (`libOpenglRender.so`) inside SwiftShader
  (`libvk_swiftshader.so + 0x104c..`): heap corruption, a freed object
  used. A new debugging build, `camellia_gpu_validation = true` (GN; the
  Khronos layer packaged with each GPU app, wgpu's
  `InstanceFlags::VALIDATION` -- not `DEBUG`), ran "Gallery (GPU)" through
  open, interaction, resize and close and named it:
  `VUID-vkDestroySemaphore-semaphore-05149` at window close --
  `AcquireFence::destroy` destroyed an acquire-fence semaphore while the
  batch signalling it could still be executing, because it skipped the
  wait whenever the zircon event already looked signalled. That is not
  proof of completion (only a queue wait is), and under gfxstream the
  guest's event is signalled while the host still uses the semaphore, so
  SwiftShader used it after the free. **Fix:** each fence keeps the
  submission that signals it and `destroy` waits for it (free when done).
  After it: no semaphore error in 8 validated GPU app sessions, and the
  `gpu` stage, which had aborted FEMU at the first close twice running,
  passes repeatedly. FEMU's host should not let a guest corrupt it, but
  this was a real spec violation that a real driver could have punished
  differently. The GPU scenarios stay opt-in (the host is still fragile).
  **Still reported by the layer:** `VUID-StandaloneSpirv-None-10684` at
  shader creation (naga 28's SPIR-V lacks explicit layout decorations a
  newer validation rule asks for); upstream naga, harmless to SwiftShader,
  to re-check on the NUC (W6).
- **GPU loss mid-session:** out of scope (operator); a lost device tears the
  window down (B27) as today.
- **Cost:** every cpu+gpu binary carries both renderers; measured in W6.

## 14. Review (senior engineer, 2026-11-24)

Security, safety, Fuchsia practice and maintainability of Epic W's code
(`wgpu_fuchsia`, `winit_fuchsia_runtime/src/gpu.rs` and the GPU arm of
`surface.rs`, iced_wgpu's `window/fuchsia.rs`, the generator, the routes).

**Holds up:** capabilities by routing only -- the Vulkan loader reaches an
app by declaration (dynamic offer) or a named static route, never the shell
or the greeter, held by tests; no FIDL in the forks; one present loop and
one Inspect/log seam; pure state machines unit-tested; every `unsafe` block
is a scoped hal guard or a raw Vulkan call on objects this crate owns; both
build directions guarded by `assert_no_deps`; generated code checked for
staleness.

**Fixed in the review:**
1. `AcquireFence::destroy` destroyed the semaphore even when its wait timed
   out (device lost, a hung GPU): now it leaks it and logs -- a leak is
   safe, a destroy-in-use is the W5 bug.
2. `ImportedCollection::drop` dropped the textures before waiting for the
   queue: wgpu frees an image once no submission *it tracks* uses it, and the
   ownership transfers use raw-only encoders it does not track, so an image
   could be freed under an in-flight transfer. Now idle first.
3. A failed release submit left the slot `Acquired` for ever (the pool's
   recycle refuses an acquired slot) and leaked the fence's semaphore: the
   slot is now abandoned and the unsubmitted fence destroyed.
4. `AcquireFence::new` leaked the event handle when the import failed
   (Vulkan takes ownership only on success).
5. A missing hal queue silently skipped signalling the acquire fence, so
   Flatland would have waited for ever: now an error.
6. wgpu's default for an uncaptured error panics, which ends the app
   (`panic=abort`) on one bad call from any renderer: now logged; a lost
   device is logged with its reason.
7. The image import blocked the runtime's FIDL worker while sysmem
   allocated (`vkGetBufferCollectionPropertiesFUCHSIA`): now on a blocking
   thread (`fuchsia_async::unblock`), so input and other windows' presents
   go on.
8. Dead code that invited the W5 bug (`AcquireFence::is_signalled`) removed;
   the one-submitting-thread invariant the acquire fence relies on is
   documented where it is relied on.

**Left, by judgement:**
- The process's device is never destroyed at exit (it lives in a static);
  the platform reclaims it. Destroying it would mean tearing iced's
  compositor down first; revisit if a driver mishandles the reclaim.
- A view with no frame source answers `Lost`, and iced retries every frame
  with an error log; unreachable while the runtime registers every view
  before iced creates its surface.
- One sysmem connection per swapchain (`shared_collection`); cheap at
  window rates.
- `render` needs no consent: the GPU driver is attack surface any app that
  declares it can reach (§5). **Operator (2026-11-24): keep it a
  declaration for now; decide when third-party apps arrive** (likely a
  permission for Store-installed apps, bundled apps keeping it by
  declaration).

## 11. Progress

- 2026-11-22: design written; facts in §2 checked.
- 2026-11-22, **W0a FEMU leg: yes.** `//src/camellia/testing/vk_probe`
  (`fx test camellia_vk_probe`, in `/core/testing/vulkan-tests`), 3/3 pass on
  FEMU `swiftshader_indirect`:
  - loader: one ICD, `libvulkan_goldfish` (manifest api 1.1.0); device
    `SwiftShader Device (Subzero)` (vendor 0x1ae0, CPU type), **api 1.3.0**,
    `maxImageDimension2D` 16384;
  - all six extensions present (`KHR/FUCHSIA_external_memory`,
    `FUCHSIA_buffer_collection`, `KHR/FUCHSIA_external_semaphore`,
    `EXT_queue_family_foreign`);
  - sysmem allocation through `VK_FUCHSIA_buffer_collection`, 3 images, one
    memory type; offered `B8G8R8A8_UNORM` then `R8G8B8A8_UNORM`, **sysmem
    chose `R8G8B8A8_UNORM`** (Vulkan the only participant); GPU clear read
    back exact;
  - a submit signalling a semaphore imported from a `zx::Event` signals the
    event: the acquire-fence path (§4.5) works on this driver.
  Not yet shown: Flatland as a participant in the same collection (needs the
  Loader routed to an app, §5) -- first thing W0c's triangle does.
- 2026-11-22, **W0b: wgpu vendored.** wgpu/wgpu-core/wgpu-hal/naga 28,
  iced_wgpu (the fork's, restored) and cryoglyph (new fork) build for
  Fuchsia; 31 new crates. Existing targets touched only by feature
  unification: `ash` gains `loaded`/`debug` (its own build, harmless),
  `half`/`portable-atomic` gain defaults, `web-sys`/`windows` (never built
  here), and **`iced_graphics` gains `web-colors`** -- one build of it is
  shared by the cpu and gpu stacks, so §4.4's colour choice is global. Only
  iced_wgpu reads it (tiny-skia never touches `iced_graphics::color`), and
  the golden suite proves it: 81/81 scenarios at `worst=0` after the change.
  iced_renderer's manifest stays CPU-only: restoring its weak
  `iced_wgpu?/...` features made cargo-gnaw add iced_wgpu to the shared
  target, i.e. wgpu into every cpu app's graph (caught by diffing every
  existing target's block, and reverted). Vulkan on Fuchsia is a
  build-configuration fact, not a fork: wgpu's build scripts enable the
  backend only on Windows/Linux/Android, so the `vulkan` (and sibling) cfgs
  are set by hand in `[gn.package.wgpu*]`, and wgpu-hal's `vulkan` feature is
  named directly. Recorded in `third_party_patches/README.md` (the
  `Cargo.toml` row, the libcosmic row, §7c2).
- 2026-11-22, **W0c FEMU leg: yes.** `vk_probe`'s
  `wgpu_draws_into_a_sysmem_image`: wgpu adapter `SwiftShader Device
  (Subzero)` (VirtualGpu); device opened with the Fuchsia extensions through
  `open_with_callback`; a sysmem image (`Rgba8Unorm`) wrapped with
  `texture_from_raw(External)` + `create_texture_from_hal`; a WGSL triangle
  over a clear read back exact (corner = clear, centre = triangle). 4/4 tests
  pass. Found on the way: `InstanceFlags::DEBUG` aborts FEMU (§4.3).
  Still not shown: Flatland displaying a GPU image (needs §5's route), and
  the NUC leg (Intel ICD disabled by `allow_magma_icds = false`, §10.5).
- 2026-11-23, **W2: `//src/camellia/wgpu_fuchsia`.** `GpuContext::new`
  (first adapter with the six extensions; never `DEBUG`; limits are the
  adapter's, for 4K), `sysmem::shared_collection` (sysmem2 token, a
  duplicate registered with Flatland's allocator when given one),
  `vulkan_import::ImportedCollection` (§4.4 3-5; device-local memory
  preferred; the collection destroyed after wgpu frees the images),
  `sync` (acquire fence, ownership barriers, `SyncMode::{Semaphore,
  CpuWait}` with `CAMELLIA_GPU_SYNC`), `slots::SlotModel` and
  `GpuSwapchain` (`acquire(w, h)` -> `Outdated` / `NoFreeImage`, `submit` ->
  acquire fence or CPU wait time, `abandon`, `presented`, `discard`,
  `released`). Flatland images and presents stay with the runtime (W3).
  Tests: `fx test wgpu_fuchsia_tests` (16 pure: every slot transition and
  refusal, age, peek, format and memory choice, the barriers are inverses)
  and `fx test wgpu_fuchsia_device_tests` (3, Vulkan test realm): frames
  cycle 0,1,2,0,1,2 and the fourth in flight waits; the semaphore-mode
  acquire fence fires every frame; **a foreign consumer (the test, playing
  Flatland: FOREIGN acquire in `GENERAL`, copy, release) reads back exactly
  the colour wgpu rendered**, on fresh images and on an image that went to
  the consumer and came back (age 3). All pass on FEMU (SwiftShader,
  `Rgba8Unorm`). SwiftShader is lenient about barriers, so the transfers are
  proven correct in effect only there; the NUC (W0's second leg) is where a
  wrong barrier would show (compression). The runtime's default stays
  `CpuWait` until W3 shows a GPU frame on screen through Flatland.
- 2026-11-23, **W3: the Gallery draws on the GPU, on screen.**
  `cosmic_gallery_gpu_app` (the Gallery's source built with
  `render_backend = "gpu"`, `APP_ID` `org.camelliadesktop.CosmicGalleryGpu`)
  renders through iced_wgpu's Fuchsia compositor into a `GpuSwapchain`
  shared with Flatland (sysmem: Flatland and Vulkan both participants,
  `Rgba8Unorm`), presented by the CPU path's present loop with the
  semaphore acquire fence. Inspect: `render/backend = wgpu`,
  `render/gpu/{device = SwiftShader Device (Subzero), format = Rgba8Unorm,
  sync = Semaphore}`, no acquire waits. Text, CJK, colour emoji, icons and
  the theme are right; a click repaints, a maximize rebuilds the swapchain
  (1920x1080). Also run with `CpuWait` (the fallback): identical.
  New pieces: iced_wgpu `window/fuchsia.rs` (fork, blessed), runtime
  `src/gpu.rs` + the GPU arm of `FuchsiaSurface` (§4.3 as built),
  `wgpu_fuchsia` gains the context's fixed format (§4.4), `acquire_at` and
  `recycle` (pool-driven slots, unit-tested), the generator and
  `//src/camellia/render` (§4.7 as built; 16 crates' visibility in
  cargo-toml.patch), `render_backend.gni`, the runtime as a template.
  The GPU Gallery is a **fixture**, launched by URL and not in the library
  (no app.ron) until W3a gives apps a declared backend; it is in the cache
  set. Tests: `gallery_gpu` golden scenario (backend and sync by Inspect,
  maximize, two clicks, three crops; 3 replays at worst=0),
  `test_gen_render_variants.py` (host stage: the generated file is current;
  gpu drops tiny-skia, cpu_gpu keeps it; copies depend on each other; unique
  metadata), the new slot tests. run_all: host, build, unit 55/55 green; the
  full golden run was green but for `launcher`, which the fixture's library
  entry had changed (fixed by taking it out of the library; replayed
  worst=0). Not yet: the cpu-vs-gpu pixel comparison of §8 (rasterisers
  differ in antialiasing; to be measured with a tolerance), the cpu_gpu
  build (generated and compiling as a target set, not yet linked by an app),
  §5's narrowing of the Loader route. The NUC leg moved to W6 (§10.5).
- 2026-11-23, **W3a: the backend is chosen at compile time and routed by
  declaration.** Three builds of the Gallery from one source:
  `cosmic_gallery_app` (cpu), `cosmic_gallery_gpu_app` ("Gallery (GPU)",
  `render: "gpu"`, in the library) and `cosmic_gallery_cpu_gpu_app` (a
  URL-launched fixture). The cpu runtime and the cpu Gallery carry
  `assert_no_deps = camellia_gpu_only_targets` (wgpu, wgpu-core, wgpu-hal,
  naga, iced_wgpu, cryoglyph, wgpu_fuchsia): proved by injecting iced_wgpu
  into the cpu runtime, which `fx gen` refused; the generator's host test
  checks every label still names a target. Routing as in §5 (as built).
  **Fallback, measured:** the cpu+gpu build with no loader logs one WARN
  ("no usable Vulkan device: the Vulkan loader enumerated no device ...;
  rendering with tiny-skia") and reports `render/backend = tiny_skia`.
  **CPU vs GPU, measured** (harness `golden_of`: `gallery_cpu_gpu`'s crops
  against `gallery_gpu`'s goldens): text agrees to 0.1-0.26 px in ink
  centroid with the same mean ink, flat colour exact; but **every icon was
  one pixel lower on the GPU** -- iced_wgpu's image shader snapped with
  `round()`, tiny-skia truncates (`as i32`). Fork fix (blessed):
  `image.wgsl` snaps with `floor()`, so a cpu+gpu app draws icons at the
  same pixel on either backend. After it: edges only, worst delta 21, p99
  <= 17 (the button's rounded edge), none past 24; the scenario holds
  `tolerance = 24` with the default budget and hard limit. Tests:
  `gallery_gpu` now launches from the launcher (the app host's path) and
  passes 3x at worst=0 (goldens re-made for the icon fix);
  `gallery_cpu_gpu` 2x; `grants` asserts Play and Hello have no loader;
  routing and metadata unit tests; run_all host/build/unit green.
- 2026-11-23, **W4: GPU windows resize inside an envelope; every window and
  popup has its own swapchain** (§12). The hook's `AcquiredFrame` carries the
  image's size and the Fuchsia compositor presents with a viewport of that
  size (fork, blessed); `GpuSwapchain::fits` replaces the exact-size check;
  GPU surfaces are allocated at the envelope and fitting resizes are `Fit`
  (W3's forced `Grow` removed). **Measured:** a GPU swapchain rebuild costs
  4-24 ms of worker time on FEMU (median ~15: sysmem, Vulkan import, three
  Flatland images); W3 paid it on every live-resize step, W4 on none --
  `gallery_gpu_resize` narrows the Gallery by 300 px and back, and Inspect
  shows `surface_rebuilds_total` and `envelope/grows_total` unchanged (1:
  the launch-time growth). **A side effect, measured:** with an envelope the
  GPU's text now matches tiny-skia's to worst delta 2 (W3: 21); only quad
  edges differ (the button, 19), which is the GPU's antialiasing. Likely
  because an image larger than its destination always takes Flatland's GPU
  composition, as the (enveloped) CPU windows do, where an exact-size image
  could be composited another way; not verified. `gallery_gpu`'s goldens
  were re-made; `gallery_cpu_gpu` keeps tolerance 24 for the quad edges.
  **Multi-window:** the Gallery's dropdown and tooltip are in-window iced
  overlays on Fuchsia (libcosmic makes popup surfaces only on Linux
  Wayland), so the multi-window fixture gained a gpu build,
  `cosmic_multi_window_gpu_app` ("Windows (GPU)", `render: "gpu"`,
  `hidden: true`, launched through the app host by a scenario keybinding):
  its window-manager popup (360x140 in a 512x256 envelope) and a second
  toplevel each get their own swapchain and draw (`gpu_windows`,
  `gpu_windows_second`, 3 replays each at worst=0). **Found on the way:**
  the fixture's main window declines a close (A8's confirmation), so a
  `close` teardown left it running and the next scenario's launch only
  brought the old instance forward; the harness gained a `remove` step
  (destroy the element by app id) for such apps.
