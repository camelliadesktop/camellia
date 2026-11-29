# iced_fuchsia

A Fuchsia backend for **upstream iced 0.14**: an application implements
[`Program`](src/program.rs) (an `update` / `view` pair) and calls
`run_program` from `#[fuchsia::main]`. The crate owns the Flatland view, the
sysmem buffers, input and presentation.

It is Camellia's original bring-up path and is kept as a **B8 golden fixture**
(`hello_world_app`). It is **not** where product work lands: every COSMIC
application uses the libcosmic path, `winit_fuchsia_runtime`, whose README
covers far more. The two share nothing but Flatland — this path uses the
vendored `iced_tiny_skia` and its own loop, not winit, so features built for
the libcosmic path do not reach it unless ported.

## Using it

```rust
#[fuchsia::main]
async fn main() {
    if let Err(e) = iced_fuchsia::run_program("my-app", MyProgram::default()).await {
        log::error!("iced_fuchsia::run_program exited with error: {e:?}");
    }
}
```

The manifest needs `fuchsia.ui.composition.Flatland` and `Allocator`,
`fuchsia.sysmem2.Allocator`, `fuchsia.ui.input3.Keyboard`, and (optionally)
`camellia.window.WindowSelf` and `fuchsia.fonts.Provider` — see
`hello_world_app/meta/hello_world_app.cml`. A capability a client has never
needed is not routed to it, and the fallbacks (scale 1.0, no focus reports,
the embedded Latin font) look like decisions, so check the log's warnings.

## What it does

- **One loop** (`program.rs`): hosts `fuchsia.ui.app.ViewProvider`, waits for
  `CreateView2`, then dispatches every source — Flatland events, layout,
  input, buffer releases — through one `Message` funnel (`event_loop.rs`).
- **Rendering straight into sysmem** (B32). iced's `Renderer` draws directly
  into a free buffer of a three-buffer pool, at the **row width sysmem
  allocated** (`stride / 4`); the extra columns sit in the row padding the
  image never samples. There is no intermediate pixmap and no copy. A stride
  that is not a whole number of pixels is refused rather than sheared.
- **Presents** are credit-gated and paced to Scenic's predicted vsync. A frame
  is rendered only when it can be shown (something owed, a present credit and
  a free buffer), and the request is kept until the present is issued, so the
  last state of an interaction is never left off screen.
- **Resize** allocates a new collection and releases the old one's images.
- **Cache coherency** (B14, wired; VIM3 acceptance open): the negotiated
  sysmem domain is logged, and on ARM a RAM-domain buffer is cache-cleaned
  after each frame is drawn. Compiled out on x64 (`camellia_coherency`).
- **Scale** (G1): `WindowSelf.WatchScale` sets the viewport's scale factor,
  and pointer samples are divided by it.
- **Focus** from `WindowSelf.WatchFocused` (E0), with the same bounded retry
  as the libcosmic runtime.
- **Keyboard** through `fuchsia.ui.input3`, honouring `Sync`/`Cancel`, so the
  window manager's cancel of a key held across a focus change (B25) clears it.
- **Fonts** (K2): the platform's typefaces are registered with iced's font
  system before the first layout.

## Not on this path (by design)

- **Damage / buffer age**: every frame is a full repaint. Forwarding damage
  needs a fork of `iced_tiny_skia`'s compositor, which is not worth carrying
  for a fixture (ROADMAP_LIBCOSMIC.md, B17 note).
- Parking, the resize envelope, multi-window, popups, CSD, window-state
  reporting, Inspect and the liveness watchdog — all libcosmic-path features.
- Subscriptions and async tasks: `Program` is synchronous.

## Source

| File | Role |
|---|---|
| `program.rs` | `Program`, `run_program` and the loop; builds, updates and draws the UI. |
| `event_loop.rs` | `Message`, the ViewProvider server, the Flatland and layout pumps. |
| `window.rs` | The Flatland view and its view-bound protocols. |
| `surface.rs` | Sysmem buffers and images; stride arithmetic (unit-tested). |
| `compositor.rs` | Presents, credits, release fences, vsync pacing, the render gate (unit-tested). |
| `input.rs`, `iced_input.rs` | Pointer, touch, keyboard and focus pumps; translation into iced events. |
| `fonts.rs` | Typeface registration. |

## Tests

```sh
fx test iced_fuchsia_tests
```

On device, B8's hello_world goldens (`testing/golden/`) are the regression
check. Design notes: `documentation/b32_iced_fuchsia_fixes.md`.
