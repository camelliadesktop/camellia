# wgpu_fuchsia

wgpu (Vulkan) on Fuchsia without a platform window surface: the library the
app runtime uses to draw a window on the GPU and hand the frames to
Flatland. It has no FIDL server, no windows and no iced; the runtime
(`winit_fuchsia_runtime`, in its `gpu` and `cpu+gpu` builds) owns the Flatland
session and calls into it.

## How it works

- **One device per process** (`context.rs`): the first adapter with the
  Fuchsia Vulkan extensions the swapchain needs. A process with no such
  adapter gets none, and a `cpu+gpu` app then draws on the CPU. Software
  Vulkan is skipped unless `CAMELLIA_GPU_ALLOW_SOFTWARE` is set.
- **One swapchain per window or popup** (`swapchain.rs`): a sysmem
  collection shared between Vulkan and Flatland (`sysmem.rs`), imported as
  wgpu textures through `VK_FUCHSIA_buffer_collection` (`vulkan_import.rs`),
  and cycled by a slot model with no Vulkan and no FIDL in it (`slots.rs`,
  unit-tested in every transition).
- **Synchronisation** (`sync.rs`): each frame carries an acquire fence (a
  semaphore exported to a Zircon event) so Flatland reads it only when the
  GPU is done, with the queue-ownership transfers either side of the render.

The runtime creates the Flatland images from `GpuSwapchain::import_token`
and presents with the fences `GpuSwapchain::submit` returns.

An app gets the Vulkan loader only by declaring `render` in its `app.ron`.
Which apps draw on the GPU is decided at compile time by their render stack
(`render/`, `camellia_cosmic_stack(render_backend = ...)`).

## Tests

- `fx test wgpu_fuchsia_tests`: the slot model and other pure logic.
- `fx test wgpu_fuchsia_device_tests`: on the device's Vulkan, including
  FEMU's software Vulkan.
- `python3 src/camellia/testing/run_all.py --only gpu`: the GPU scenarios.

## Design

[documentation/w0_w3a_wgpu_backend.md](../documentation/w0_w3a_wgpu_backend.md)
(§4: the swapchain, §8: the slot model).
