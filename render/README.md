# render

How a Camellia app chooses to draw on the CPU or the GPU, at compile time.

The Rust third-party build (cargo-gnaw) builds each crate once, with one
feature set. The crates whose public types name the renderer (iced_renderer,
iced_widget, iced and libcosmic) are therefore built a second and third time
here, with the wgpu features on, so an app can link a GPU-capable stack
without putting wgpu into every CPU app.

| File | What |
|---|---|
| `render_backend.gni` | **`camellia_cosmic_stack()`**, the template an app uses instead of depending on libcosmic and the runtime directly |
| `BUILD.gn` | **Generated** by `tools/gen_render_variants.py` from `//third_party/rust_crates/BUILD.gn`. Do not edit. |

## Choosing a backend

```gn
import("//src/camellia/render/render_backend.gni")

camellia_cosmic_stack("cosmic") {
  render_backend = "cpu_gpu"   # "cpu" | "cpu_gpu" | "gpu"
}

rustc_binary("bin") {
  deps = [ ":cosmic", ... ]    # instead of libcosmic + winit_fuchsia_runtime
}
```

| Backend | Draws with | Used by |
|---|---|---|
| `cpu` | tiny-skia | the shell: panel, dock, launcher, applets |
| `cpu_gpu` | wgpu on a hardware GPU, else tiny-skia | Files, Text Editor, Settings, Store, the file chooser |
| `gpu` | wgpu only | the GPU test fixtures |

An app also gets the Vulkan loader only by declaring `render` in its
`app.ron`; without it a `cpu_gpu` app draws on the CPU.

## Keeping it current

Re-run the generator after every `fx update-rustc-third-party`:

```bash
python3 src/camellia/tools/gen_render_variants.py           # rewrite BUILD.gn
python3 src/camellia/tools/gen_render_variants.py --check   # exit 1 if stale
```

It fails, naming the crate, when a dependency the copies need is not
visible to `//src/camellia/render`. That crate's visibility is set in
`//third_party/rust_crates/Cargo.toml` (`cargo-toml.patch`).

## Design

[documentation/w0_w3a_wgpu_backend.md](../documentation/w0_w3a_wgpu_backend.md)
§4.7.
