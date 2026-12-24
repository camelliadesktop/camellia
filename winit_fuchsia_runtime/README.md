# winit_fuchsia_runtime

The library that lets a libcosmic (iced + winit) application run as a
Camellia window on Fuchsia. An application links it, calls `bootstrap()`
before `cosmic::app::run`, and from then on has a window, input, presentation,
the system theme, and the window-manager integration a COSMIC application
expects -- without the application knowing it is on Fuchsia.

Every Camellia libcosmic client uses it: the demo apps, the panel, the clock
applet, the Settings application.

## What it does

**Bootstrap.** Serves `fuchsia.ui.app.ViewProvider` on a dedicated
`fuchsia_async` worker thread. When the window manager (or the session's
element manager) calls `CreateView2`, the runtime completes the Flatland view
handshake, registers the window with the forked `winit-fuchsia` backend, and
the application's winit event loop starts with a real window. Shell surfaces
and applets call `bootstrap_as(SurfaceRole::ShellSurface)`, which skips the
per-window state that only a window has.

**Language and time zone.** Before `main`, `camellia_posix_locale` reads the
desktop's profile and sets `LANGUAGE`, `LC_*`, `TZ` and `TZDIR`, which the
application's own i18n and time crates read as on Linux. The manifest includes
`meta/intl.shard.cml`; what an app got is in its Inspect tree (`locale/`).

**Presentation.** Frames rendered by iced's tiny-skia backend (through the
forked `softbuffer`) land in sysmem VMOs and are presented over
`fuchsia.ui.composition.Flatland`:

- Rendering goes straight into the VMO for every window width; the buffer's
  row stride is taken from the allocator, never computed.
- Presents are vsync-paced and credit-gated; an idle window settles to no
  presents at all.
- A resize within an allocated **envelope** costs no reallocation; the
  envelope grows in steps and is trimmed after a period of rest.
- iced is told each buffer's **age**, so it repaints only what changed, and
  the copy of a padded-stride frame is bounded to the damaged rows.
- A frame whose size the window has moved past is presented stretched rather
  than dropped; a render is only started when a buffer is free to hold it.
- When every buffer is busy, a render **waits** for one (up to 33 ms, like a
  swapchain acquire) instead of rasterizing into a throw-away CPU buffer
  (B28). The pool is three buffers; the B28 design doc records why a fourth is
  not needed.
- A render holds its own reference to the buffer mapping it draws into, so a
  pool that lets go of a buffer mid-render (a parked window's release, a
  rebuild) cannot unmap it under the raster (B29). Rebuilds allocate the new
  surface without holding the surface lock, so the UI thread does not stall
  on sysmem (B29 item 1).
- A present that only flushes queued operations never releases the buffer
  still on screen (B26).
- **Cache coherency (B14, wired; VIM3 acceptance open):** each collection's
  negotiated sysmem coherency domain is logged and published
  (`buffer_pool/coherency_domain`), and on **ARM** a RAM-domain buffer is
  cache-cleaned over the rows a frame wrote, before it is presented. On x64
  the clean is compiled out (`camellia_coherency`).
- A window that is minimized or on an inactive workspace **parks**: it stops
  presenting and, after a grace period, releases its whole buffer collection,
  reallocating when it is shown again.
- A liveness watchdog reports a present pipeline that has stalled.
- **One window's failure is that window's** (B27): a per-window error (a
  sysmem allocation failing, a Flatland session closing) tears down that
  window alone and asks the toolkit to close it; the rest of the application
  keeps running. If the runtime loop itself ever ends, the process exits
  rather than hanging with no windows.

**Input.** Pumps for `fuchsia.ui.pointer.MouseSource` / `TouchSource` and
`fuchsia.ui.input3.Keyboard` translate Fuchsia events into winit events, in
the window's logical coordinates at the desktop's scale factor. Held keys are
tracked across focus changes (B25): `SYNC`/`CANCEL` are honoured, and losing
focus releases every held key synthetically before `Focused(false)`, so a
modifier held while focus moves does not stay stuck in the window it left.

**Window-manager integration** over `camellia.window.WindowSelf`: the
window's initial size, its title, that it draws its own header bar,
focus, window state (maximize / restore glyph, fullscreen for corner
rounding), header-bar drags (move and resize), close requests and a graceful
close, a fade-out on exit, additional toplevels (`window::open`), popups, and
another instance of the application (`shell::new_window`). It answers the window
manager's "are you there?" (`WatchPing`, G4c) from the application's own event
loop, so an application that hangs is seen to.

**Theme.** Watches `camellia.settings.Theme` and installs the active
`cosmic_theme::Theme` as libcosmic's system theme, so every application
restyles live when the theme changes. The bar-menu gap is read from the same
snapshot.

**Fonts.** Registers Camellia's font collection (`camellia_font_server`) with
iced's font system at start-up through `camellia_fonts`; the interface and
monospace families, and stem darkening (K11), follow the settings.

**Shell support** (`shell.rs`, `applet_input.rs`, `popup.rs`): the pieces the
panel and applets need beyond a window -- launching applications, watching
workspaces, embedding an applet's view as a child viewport and routing
pointer events into it, opening a popup anchored to one of the caller's
surfaces, and `run_on_worker`, the general way for an application to run a
FIDL job on the runtime's executor and get the answer back on iced's.

**GPU rendering (Epic W).** The runtime is built once per render backend
(`winit_fuchsia_runtime`, `_gpu`, `_cpu_gpu`); an app picks one with
`camellia_cosmic_stack(render_backend = ...)` from
`//src/camellia/render/render_backend.gni`, never by naming these targets.
In a gpu or cpu+gpu build, `gpu.rs` opens the process's Vulkan device at
bootstrap (`wgpu_fuchsia`; hardware GPUs only unless the build is gpu-only or
`CAMELLIA_GPU_ALLOW_SOFTWARE=1`), hands it to iced_wgpu's Fuchsia hook, and
gives each window a frame source over its surface. With a device, a window's
`FuchsiaSurface` holds a wgpu swapchain's images instead of VMOs, and the
present loop is unchanged (an acquire fence rides each GPU present). With
none, a cpu+gpu app logs why and draws with tiny-skia. The manifest also
needs `vulkan/client.shard.cml`, and the app needs the Vulkan loader routed:
`render` in its app.ron (Camellia's app host grants it), or a static route
for a component outside `#elements`.

## Using it

```rust
#[fuchsia::main(logging_tags = ["camellia", "my_app"])]
async fn main() -> Result<(), anyhow::Error> {
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = cosmic::app::Settings::default()
        .size(cosmic::iced::Size::new(900.0, 640.0));
    cosmic::app::run::<MyApp>(settings, ())?;
    Ok(())
}
```

The component manifest must `use` the protocols the runtime needs:
`fuchsia.ui.composition.Flatland` and `Allocator`, `fuchsia.sysmem2.Allocator`,
`fuchsia.ui.input3.Keyboard`, `camellia.window.WindowSelf`,
`camellia.window.WindowGeometryRegistry`, `camellia.settings.Theme`, and
(optionally) `fuchsia.fonts.Provider` and `fuchsia.tracing.provider.Registry`;
plus the `icons` directory. See any of the app manifests under `//src/camellia`.

A popup, from an application:

```rust
let positioner = winit_fuchsia_runtime::popup::Positioner::menu_under(button_rect, size);
winit_fuchsia_runtime::popup::open(my_view_ref_koid, positioner)?;
let (id, task) = cosmic::iced::window::open(window::Settings { decorations: false, .. });
```

A FIDL call from an application:

```rust
winit_fuchsia_runtime::shell::run_on_worker(move || async move {
    let proxy = fuchsia_component::client::connect_to_protocol::<SomeMarker>()?;
    let _ = tx.send(proxy.call().await);
})?;
```

## Environment knobs

Set in a component manifest's `program.environ`; each is a switch for
bisecting, not a tuning users are expected to touch.

| Variable | Effect |
|---|---|
| `CAMELLIA_ACQUIRE_WAIT_MS=<ms>` | How long a render waits for a free buffer (default 33); `0` falls back to the CPU buffer at once, as before B28. |
| `CAMELLIA_GPU_SYNC=cpu` | gpu / cpu+gpu builds (W3): wait for each frame on the CPU and present with no acquire fence, instead of the GPU signalling Flatland (the default, `semaphore`). |
| `CAMELLIA_GPU_ALLOW_SOFTWARE=1` | cpu+gpu builds (W5): render with wgpu on a software Vulkan device too (SwiftShader on FEMU, lavapipe). Without it such a device is skipped and the app draws with tiny-skia; the GPU test fixtures set it. |
| `CAMELLIA_DAMAGE=0` | Report every buffer age as unknown: full repaints, full copies. |
| `CAMELLIA_ENVELOPE_STEP=<px>` | Envelope growth step (default 256); `0` disables the envelope. |
| `CAMELLIA_ENVELOPE_TRIM_MS=<ms>` | Rest before an oversized envelope is trimmed (default 5000); `0` never trims. |
| `CAMELLIA_PARK=0` | Never park a hidden window. |
| `CAMELLIA_PARK_RELEASE_MS=<ms>` | Grace period before a parked window releases its buffers; `0` parks presents but keeps the buffers. |

## Inspect

Each window, popup and shell surface has its own subtree,
`root/windows/<koid>/` (B30), with a `role` property (`window`,
`shell_surface` or `popup`) and five nodes: `present_pipeline/` (presents,
credits, redraws owed, liveness), `buffer_pool/` (occupancy, acquires,
failures, B28's waits), `damage/` (full and partial frames, bytes copied, last
age), `envelope/` and `visibility/`. The subtree is removed when the window
goes. A gpu or cpu+gpu build also publishes `root/render/` (Epic W):
`policy`, `backend` (`wgpu` or `tiny_skia`), `fallback_reason`, and with a
device `gpu/{device, kind, driver, format, sync}`.

Read it by component name -- `ffx inspect show cosmic_gallery`, or
`watch -n1 "ffx inspect show cosmic_gallery | grep -E 'presents_total|acquire_waits_total'"`.
A `'core/*/...'` glob does not match an application: elements live at
`core/session-manager/session:session/elements:<random id>`.

## Source

| File | Role |
|---|---|
| `lib.rs` | Bootstrap, the worker thread, the per-window runtime, the message loop. |
| `window_loop.rs` | The per-window state machine: presents, credits, resize, close, exit. |
| `surface.rs`, `flatland.rs` | Sysmem allocation, Flatland images and the present call. |
| `render_size.rs`, `envelope.rs`, `damage.rs`, `visibility.rs`, `watchdog.rs`, `metrics.rs`, `acquire.rs` | Pure halves of the presentation pipeline, each unit-tested. |
| `input.rs`, `keys.rs` | Pointer and keyboard translation; the held-key tracker (B25); the window-state pump. |
| `theme.rs`, `fonts.rs` | The system theme feed and typeface registration. |
| `popup.rs` | Popups anchored to a surface. |
| `shell.rs`, `applet_input.rs` | Shell-surface roles, applet embedding and input routing, `run_on_worker`. |
| `gpu.rs` | Epic W (gpu and cpu+gpu builds): the device and its policy, the GPU arm of a surface, iced_wgpu's frame source. |
| `soak.rs` | An optional long-running self-test. |

## Tests

```sh
fx test winit_fuchsia_runtime_tests
```

Two drills are compiled in only on request (`fx set ... --args=...`):
`camellia_client_stall_injector=true` (B23b, swallows one present so the
liveness watchdog must fire) and `camellia_client_fault_injector=true` (B27,
fails every popup so its teardown can be checked alone). Both default off;
remove the arg and rebuild afterwards. A third, `camellia_gpu_validation=true`,
packages the Khronos Vulkan validation layer with every GPU app and turns it
on (`Validation Error: [ VUID-... ]` in the app's log).

## Status

The client-runtime review of 2026-09-25 is closed: B25 (held keys), B26
(present path), B27 (fault isolation), B28 (blocking acquire), B29
(render-pointer lifetime, no lock across a rebuild), B30 (per-window Inspect)
and B31 (hygiene) are done, recorded in ROADMAP.md's Epic B. B25's hand test
needs real hardware (FEMU never reports a key as held). Design notes for
each are in `../documentation/b2*_*.md` and `b3*_*.md`. Open work on this
runtime is B14 (cache coherency for the ARM
target), in ROADMAP_LIBCOSMIC.md. Epic W's W0-W5 are done (the GPU
path above); its open item, W6, is the NUC's Intel Vulkan driver, not this
runtime.
