# libcosmic on Fuchsia: the winit runtime

How libcosmic applications run on Fuchsia. Camellia gives **winit** and
**softbuffer** a Fuchsia backend, so libcosmic and COSMIC's iced fork build
essentially unmodified; everything Fuchsia-specific lives in one Camellia
crate, `winit_fuchsia_runtime`. Window management, z-order and the shell
are in [SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md).

---

## 1. Layers

```
[libcosmic app]
      |
[libcosmic + its iced fork]            forks/libcosmic (iced materialized at iced/)
      |
[winit (pop-os fork)] --> [winit-fuchsia]          forks/winit_cosmic/winit-fuchsia: pure Rust, no FIDL
      |                         ^
[softbuffer_cosmic / wgpu]      |  register_window / inject_* / callbacks
                                |
                   [winit_fuchsia_runtime]          //src/camellia: all FIDL, Flatland, sysmem
                                |
                   Scenic (Flatland), camellia.window, camellia.settings, ...
```

- **`winit-fuchsia`** is a backend crate inside the winit fork. It has no
  FIDL dependency. It implements winit's event loop and `Window` (its
  `raw_window_handle` is the view's `ViewRef` koid) and is driven by the
  runtime through an injection API (`register_window`, `inject_*`) and
  callbacks (redraw, title, size requests, move and resize, window state).
- **`softbuffer_cosmic`** (CPU frames) and **iced_wgpu's Fuchsia
  compositor** (GPU frames) present through hooks the runtime installs per
  view; neither holds any FIDL.
- **`window_clipboard_cosmic`** gives libcosmic a Fuchsia clipboard and
  drag-and-drop platform, again backed by the runtime.
- **`winit_fuchsia_runtime`** holds everything Fuchsia-specific: the
  `ViewProvider`, one Flatland session and buffer pool per window, the input
  pumps, `camellia.window` (focus, state, scale, close, popups,
  multi-window, drags), the theme and fonts, the clipboard, Open With
  documents and the file chooser.

The forks' blessed copies and their patches against upstream are in
[third_party_patches/](third_party_patches/README.md).

---

## 2. Starting an app

```rust
#[fuchsia::main]
async fn main() -> anyhow::Result<()> {
    winit_fuchsia_runtime::bootstrap().await?;   // the view, before the app runs
    cosmic::app::run::<App>(cosmic::app::Settings::default(), ())?;
    Ok(())
}
```

- `bootstrap()` serves `ViewProvider` and registers the first window before
  libcosmic's event loop consumes it.
- `bootstrap_windowless()` starts with no window (the file chooser).
- `serve::<P>()` adds a protocol to the app's outgoing directory.
- An app opts into Fuchsia features through manifest shards:
  `user_files.shard.cml` (its folders and the file chooser) and
  `document_handler.shard.cml` (Open With).

---

## 3. Threads

winit's loop blocks the main thread, and Fuchsia's FIDL needs an executor.
So the runtime's FIDL work runs on a **worker thread** with its own
`fuchsia_async` executor, and iced runs on **tokio** on the main thread.
`shell::run_on_worker` is the bridge between them: tokio can await a
channel, not a Zircon handle. Never create a second executor on the
`#[fuchsia::main]` thread.

Connections to window-manager protocols go through one door,
`wm_link::connect`. It latches shut at the first sign the window manager is
going, so nothing reconnects to a stopping window manager, which would
deadlock its restart.

---

## 4. Presenting

The CPU path:

- **Buffers.** A three-buffer sysmem pool per window, credit-gated and paced
  to vsync. iced's tiny-skia renderer draws straight into the shared
  buffer, at the buffer's row stride.
- **Only what changed.** Damage and buffer age mean only changed pixels are
  rasterized.
- **Resizes.** A grow-only buffer envelope makes a resize that fits free of
  allocation; a frame of the old size is shown stretched until the new one
  is ready.
- **Pacing.** A blocking buffer acquire gives backpressure; a redraw is
  owed until its frame is presented, not merely injected.
- **Parking.** Hidden windows release their buffers.
- **Faults.** A watchdog reports a stuck window, and a failing window is
  torn down alone.

**The GPU path.** Each app links one render stack, chosen at compile time
(`camellia_cosmic_stack(render_backend = ...)`):

| Backend | Draws with |
|---|---|
| `cpu` | tiny-skia; the shell uses this |
| `cpu+gpu` | wgpu (Vulkan) on a hardware GPU, otherwise tiny-skia; the applications use this |
| `gpu` | wgpu only |

- **Frames.** wgpu renders into sysmem images shared with Flatland
  (`VK_FUCHSIA_buffer_collection`), handed over with semaphores imported
  from Zircon events.
- **One loop.** The runtime's one present loop drives both backends.
- **Access.** An app gets the Vulkan loader only by declaring `render` in
  its `app.ron`.
- **Design.** Details are in
  [documentation/w0_w3a_wgpu_backend.md](documentation/w0_w3a_wgpu_backend.md).

**Tuning** (a manifest's `program.environ`): `CAMELLIA_DAMAGE`,
`CAMELLIA_ENVELOPE_STEP`, `CAMELLIA_ENVELOPE_TRIM_MS`, `CAMELLIA_PARK`,
`CAMELLIA_PARK_RELEASE_MS`, `CAMELLIA_ACQUIRE_WAIT_MS`; for GPU builds,
`CAMELLIA_GPU_SYNC` and `CAMELLIA_GPU_ALLOW_SOFTWARE`.

---

## 5. Behaviour and pitfalls

- **Theme:** the theme comes from `camellia.settings` through libcosmic's own
  system-theme change. libcosmic's cosmic-config feeds for the theme are
  switched off while the runtime's feed is installed.
- **Fonts:** the whole collection from Camellia's font server is registered
  lazily in cosmic-text, one memory object per file, mapped on first read.
  No font is compiled into an app.
- **Scale:** the window manager's display scale arrives through
  `WatchScale`, and sizes an app sends are logical. Scenic's global pixel
  ratio is ignored.
- **Text input:** key events fill `KeyEvent.text_with_all_modifiers`, which
  libcosmic's text widgets insert from.
- **Mouse buttons** are 1-indexed: 1 is primary, 2 secondary, 3 middle.
- **Window state:** the window manager decides. The runtime forwards
  requests (`RequestState`) and reports the answers (`WatchState`); an
  un-minimize is forwarded only for a minimized window.
- **Quitting:** an app that closes its last window stays until the window
  manager has faded it (2 s at most), if it leaves through the event loop
  (`iced::exit`). `process::exit` skips that, and the window vanishes.
- **Clipboard and drag-and-drop:** the clipboard platform calls
  `camellia.clipboard` from the focused window with a short deadline. A
  drag inside one window is handled in the app; a drag across apps goes
  through the window manager and the clipboard's drag slot.
- **Widget identity:** libcosmic carries widget state across views by widget
  `Id`, so two differently built widgets must never share one.
