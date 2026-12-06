# Camellia — Fuchsia third-party patches

> **Naming:** the project is now **Camellia** (the shell + WM). The on-disk
> location is still `//src/camellia/` and several in-tree identifiers
> (`//src/camellia`, the `camellia` GN group, `camellia_chromium_extras`) keep the
> legacy name because they are real paths/targets in the Fuchsia checkout — only
> prose has been renamed. Rename those identifiers in a dedicated pass if/when the
> directory itself is moved.

This directory holds every modification Camellia makes **outside**
`//src/camellia/` in the Fuchsia tree. Use it to:

- Recover after a destructive Fuchsia rebase / reset.
- Re-apply Camellia's modifications on a fresh Fuchsia checkout.
- Audit exactly what we're patching upstream.

## Why these files live here AND in Fuchsia

We tried moving the forks out of `//third_party/rust_crates/` and
patching to point at `//src/camellia/forks/...`. That fails: Bazel's
`crates_vendor` rule (`//build/bazel/update-rustc-third-party:`) runs
cargo in a sandbox that only sees `//third_party/rust_crates/`, so a
`path = "../../src/camellia/..."` patch resolves to nothing in the
sandbox and `fx update-rustc-third-party` errors out.

The pragmatic compromise:
- The **live, build-fed copy** of each fork lives at
  `//third_party/rust_crates/forks/<name>/`.
- The **Camellia-owned, blessed copy** lives here in
  `third_party_patches/forks/<name>/`.
- On a Fuchsia upgrade we `cp -r` from here back into the Fuchsia tree.

The two copies should always match — Camellia commits modify both. If
this becomes painful, the cleaner long-term fix is to bend the Bazel
`crates_vendor` rule to add `//src/camellia` as an extra source root.

## Two product lines share this dir

1. **iced 0.14 path** (the original `iced_fuchsia/` + `hello_world_app/`):
   uses `forks/raw-window-handle/` and `forks/softbuffer/`.
2. **libcosmic / COSMIC path** (Option D — see
   [`../LIBCOSMIC_FUCHSIA_PLAN.md`](../LIBCOSMIC_FUCHSIA_PLAN.md)): a
   Fuchsia `winit` backend so libcosmic + pop-os/iced build unmodified.
   As of **2026-05-31 the whole cosmic stack compiles for Fuchsia**
   (`fx build //src/camellia/iced_fuchsia` and `fx build //src/camellia`
   are green). It uses the six `*_cosmic` / cosmic forks below plus the
   `[gn.package]` env/cfg injections and the `compat/libcosmic` shim.

Both paths coexist; do not delete the iced-0.14 forks.

## Layout

```
third_party_patches/
├── README.md                   this file
├── forks/                      blessed copies of the active forks
│   ├── raw-window-handle/       iced-0.14 path: Fuchsia variant + README.fuchsia
│   ├── softbuffer/              iced-0.14 path: upstream 0.4.6 + Fuchsia backend
│   ├── softbuffer_cosmic/       cosmic: pop-os/softbuffer cosmic-4.0 (=0.4.1) + Fuchsia backend
│   ├── winit_cosmic/            cosmic: pop-os/winit cosmic-0.14 (v0.31.0-beta.2) + NEW winit-fuchsia/ backend crate
│   ├── libcosmic/               cosmic: pop-os/libcosmic 430f3d48 (COSMIC Epoch 1.11.0) with the pop-os/iced submodule materialized at iced/
│   ├── window_clipboard_cosmic/ cosmic: pop-os/window_clipboard (window_clipboard + dnd + mime) with no-op Fuchsia backends
│   ├── atomicwrites_cosmic/     cosmic: jackpot51/rust-atomicwrites (atomic-write-file) self-contained manifest
│   ├── cosmic_files/            GPL-3.0: pop-os/cosmic-files epoch-1.11.0 + src/fuchsia.rs (S3.1). NOT deployed:
│   │                            built by GN from here (//src/camellia/camellia_files), so this copy is the live one
│   ├── cosmic_edit/             GPL-3.0: pop-os/cosmic-edit epoch-1.11.0 + src/{fuchsia,git_fuchsia}.rs (S3.6). NOT deployed:
│   │                            built by GN from here (//src/camellia/camellia_edit), so this copy is the live one
│   ├── compio-driver-0.11.4/    S3.1: crates.io compio-driver, `impl AsRawFd` gated off on Fuchsia (README.fuchsia)
│   ├── recently-used-xbel-1.2.0/ S6b: crates.io recently-used-xbel, `dir()` honours $XDG_DATA_HOME (README.fuchsia)
│   ├── compio-runtime-0.11.0/   S3.1: crates.io compio-runtime, the same gate
│   ├── cosmic-text-0.19.0/      S3.6: crates.io cosmic-text, syntect on fancy-regex (no Oniguruma) (README.fuchsia)
│   ├── cryoglyph/               W0b: iced-rs/cryoglyph at iced's git rev (iced_wgpu's text), no dev-deps (README.fuchsia)
│   └── cosmic-syntax-theme/     S3.6: pop-os/cosmic-syntax-theme b1e1eb0 without its build script (README.fuchsia)
├── empty/                      S3.1: Camellia's empty crate stubs, as the tree's own empty/ (windows-0.62.1,
│                               windows-core-0.61.2); restored by sync-submodules.sh step 4b
├── submodules/                 pristine upstream, as git submodules (the patch baseline)
├── patches/                    Camellia's delta against submodules/, for the six forks that have one
│                               (winit-fuchsia, softbuffer-cosmic-fuchsia,
│                                window-clipboard-fuchsia, libcosmic-fuchsia, cosmic-files-fuchsia,
│                                cosmic-edit-fuchsia)
├── sync-submodules.sh          restores forks/ into the live tree; --verify-only just round-trips the patches
├── propagate-fork-licenses.sh  single authority for licence files inside the forks
├── compat/                     hand-placed stand-ins for build-script OUTPUT the hermetic build can't generate
│   ├── libcosmic/bundled_icons.rs   empty phf ICONS map, stood in for build.rs's OUT_DIR output
│   ├── palette/named.rs             palette's build.rs output (colour name table)
│   └── cosmic-client-toolkit/       empty stand-in manifest for libcosmic's optional `cctk` git dep
├── cargo-toml.patch            diff against //third_party/rust_crates/Cargo.toml
│                               (consumer deps + [patch] + [gn.package] env/cfg injections)
├── rust-crates-visibility.patch  diff against //third_party/rust_crates/visibility.gni (S3.1, S3.6: camellia_files, camellia_edit on the regex allowlist)
├── cargo-config.patch          diff against //third_party/rust_crates/.cargo/config.toml
│                               ([source.*] redirects pinning transitive git deps to vendored-sources)
├── cargo-gnaw-cfg.patch        diff against //tools/cargo-gnaw/src/cfg.rs
├── gen_camellia_icons.py       offline: vendors the cosmic-icons symbolic set into
│                               //src/camellia/camellia_icons (run with a cosmic-icons checkout)
├── gen_camellia_wallpapers.sh  offline: fetches + converts the wallpaper set, makes thumbnails (K3/K9)
├── gen_camellia_cursors.py     offline: cuts GNOME's Adwaita cursor sheet into one SVG per cursor (G4b)
├── gen_camellia_layouts.py     offline: drives the host's libxkbcommon over xkeyboard-config
│                               to generate the WM's keyboard-layout tables (A12)
├── gen_c0_ramps.py             offline: generates the C0 sRGB/linear transfer ramps
├── apply-vendor-licenses.sh    drops LICENSE files into vendored crates that ship none
├── vendor-licenses/            canonical license texts used by apply-vendor-licenses.sh
│   ├── iced.LICENSE  MIT.LICENSE  Apache-2.0.LICENSE  BSL-1.0.LICENSE  CC0-1.0.LICENSE  CC-BY-SA-4.0.LICENSE
├── workbench.patch             diff against //products/workbench/ (fonts, audio, session capabilities)
├── mediaplayer.patch           diff against player.fidl, scheduler.deprecated, ffmpeg, and session_manager (media playback support)
├── intl-timezones.patch        diff against //src/intl/intl_services/ (A20a: serve and offer fuchsia.intl.TimeZones)
├── session-manager-volumes.patch  diff against //src/session/bin/session_manager/meta/session_manager.cml{,.golden} (U0: offer fuchsia.fs.startup.Volumes + volumes into #session)
├── pkg-cache-full-resolver.patch  diff against session_manager.cml{,.golden} (P0 §4.5: pkg-cache's full resolver into #session; since F33 the rest is upstream's)
├── element-manager-dynamic-offers.patch  diff against //src/session/bin/element_manager/src/element_manager.rs (P7: a proposed element's `element_manager/dynamic_offers` annotation becomes its CreateChildArgs.dynamic_offers)
├── component-policy-package-cache.patch  diff against //src/security/policy/component_manager_policy_eng.json5 (P0a: fuchsia.pkg.PackageCache to camellia_store; F33: also Resolver-full, PackageResolver-full)
├── component-policy-browser.patch  diff against //src/security/policy/component_manager_policy_base.json5 (BR1, BR5: fuchsia.kernel.VmexResource to Camellia Browser's two app ids, every build type)
├── chromium-web-engine-visibility.patch  diff against //src/chromium/generate_chromium_targets.gni (BR1: //local may put web_engine in the image)
├── intel-display-nuc11.patch   diff against //src/graphics/display/drivers/{intel-display,framebuffer-intel-display}/ (H0b: route NUC11 Tiger Lake 0x9a49 to framebuffer-intel-display for 4K UEFI GOP HDMI/USB-C output)
├── assembly-setui-paths.patch  diff against //build/assembly/product_assembly_config_file_impl.gni (F5: setui's file fields convert in developer overrides)
├── x64-board-no-fake-battery.patch  diff against //boards/x64/BUILD.bazel (F3: no fake battery driver on x64 machines)
├── bazel-visibility.patch      F33: //src/camellia on the visibility of nine Bazel-migrated targets (BUILD.bazel + bazel2gn's BUILD.gn)
├── rust-crates-Cargo.lock      the tested //third_party/rust_crates/Cargo.lock for this release; installed by
│                               sync-submodules.sh so vendoring reproduces it (--fresh-lock skips it on an uptake)
├── local-BUILD.gn              blessed copy of the //local/BUILD.gn developer overrides
└── local-camellia_emu_large.json  blessed copy of //local/camellia_emu_large.json
                               (the 1920x1080 FEMU virtual-device spec; README.md section 6)
```

## Files Camellia modifies in the Fuchsia tree

| File / dir | What | Recovery source in this dir |
|---|---|---|
| `//third_party/rust_crates/forks/raw-window-handle/**` | iced-0.14: Fuchsia variant | `forks/raw-window-handle/` |
| `//third_party/rust_crates/forks/softbuffer/**` | iced-0.14: Fuchsia backend | `forks/softbuffer/` |
| `//third_party/rust_crates/forks/softbuffer_cosmic/**` | cosmic: pop-os/softbuffer cosmic-4.0 + Fuchsia backend | `forks/softbuffer_cosmic/` |
| `//third_party/rust_crates/forks/winit_cosmic/**` | cosmic: pop-os/winit subtree + `winit-fuchsia/` backend crate; wiring in `winit/{build.rs,Cargo.toml,src/platform_impl/mod.rs}`. **E4 §14 (2026-09-19): `Window::request_surface_size` forwards the logical size through a new `FuchsiaCallbacks::request_size` instead of recording it -- the runtime turns a popup's into `Popup.Reposition`, which is how `autosize` works on Fuchsia.** **G4b (2026-12-06): `Window::set_cursor` (a named `CursorIcon`; a custom image is ignored) and `set_cursor_visible` forward through two new `FuchsiaCallbacks`, `set_cursor_icon` and `set_cursor_visible`; the runtime (`winit_fuchsia_runtime/src/cursor.rs`) keeps them together and sends `WindowSelf.SetCursor` on a change.** | `forks/winit_cosmic/` |
| `//third_party/rust_crates/forks/libcosmic/**` | cosmic: pop-os/libcosmic + materialized `iced/` submodule. Patches: `src/widget/icon/{bundle,named}.rs` + `Cargo.toml` (route Fuchsia onto the bundled-icon path, off freedesktop-icons). **`src/widget/icon/bundle.rs` Fuchsia branch reads `/icons/<name>.svg` at runtime (the routed dir from the `camellia_icons` package, L1) instead of the empty phf map.** `iced/renderer/Cargo.toml` (strip `iced_wgpu?/...` weak features → drops wgpu/naga), `iced/winit/src/lib.rs` (`try_recv`→`try_next`, inline no-op `debug` module replacing external `iced_debug`), `iced/accessibility/Cargo.toml` + `iced/Cargo.toml` (gate `accesskit_winit` behind `a11y` feature only), `iced/tiny_skia/Cargo.toml` (`default=[]`), de-inherited workspace manifests. **`iced/widget/src/container.rs` (A8 phase 3): `visible_bounds`'s `Operation::traverse` called `self.traverse(operate)` -- itself, unconditionally -- so any use of it overflowed the stack. `operate` is what returns control to the widget tree; the fork's split of `container`/`traverse` moved the call site without moving the call. Fixed to `operate(self)`.** **`src/localize.rs` (A8 phase 5): `rust-embed` only embeds in **release** builds -- without its `debug-embed` feature the derive emits `#[cfg(not(debug_assertions))]` on the data and reads the folder off the filesystem at runtime -- so on Fuchsia (`-Cdebug-assertions=yes`, no such filesystem) `load_fallback_language` failed and the `.expect` aborted the process, making **every `fl!` in libcosmic a latent panic**. The fallback `en/libcosmic.ftl` is now embedded with `include_bytes!` behind a hand-written three-method `I18nAssets` impl, gated `cfg(target_os = "fuchsia")`; the `RustEmbed` derive is kept for every other target. Chosen over enabling `debug-embed`, which would add a direct dependency and an `fx update-rustc-third-party` run for the same bytes.** Two further edits are B17's and B10.1's, in `iced/tiny_skia/src/window/compositor.rs`. **E4 §14 (2026-09-19): `src/widget/autosize.rs` requests its measured size on every `RedrawRequested` under `cfg(target_os = "fuchsia")` (there is no Wayland `RequestResize` event here), and `iced/winit/src/lib.rs` drains that request on the redraw that produced it (iced's own drain runs only in the `AboutToWait` arm for a window with pending events, so without this a request could sit until the next pointer motion). The `autosize` cargo feature is enabled in the tree (`cargo-toml.patch`) -- the regeneration added exactly one `--cfg=feature="autosize"` line to `BUILD.gn`, the `lilt` result.** **T5a (2026-10-23): `iced/winit/src/lib.rs` gives a window with `resizable: false` a zero resize border, and `iced/winit/src/application/drag_resize.rs` installs no resize handler for a zero border. Upstream gives every undecorated window an 8 px border whatever `resizable` says, and with a stale surface size `cursor_resize_direction` classified the centre of a fresh popup as its bottom-right edge, so the press became a refused `StartResize` instead of a click (found by the T4 e2e case `a_popup_press_stays_in_the_popup`, about 1 run in 8). The runtime's `popup::get_popup` now opens popups non-resizable.** **K4d (2026-10-23): `iced/graphics/src/text.rs` gains `FontSystem::bump_version()`. A paragraph re-shapes only when the font system's version moves, and only `load_font` (which copies the bytes) moved it, so faces registered or removed through `raw()` -- K4b's lazy `push_face_info`, K4d's installs and removals -- were invisible to text already laid out.** **K4e (2026-10-23): `src/app/mod.rs` gates `EMBEDDED_FONTS` (Open Sans x5, Noto Sans Mono x2) and `preload_fonts()`'s body, and `iced/graphics/src/text.rs` gates `FIRA_SANS_REGULAR` and its load, `cfg(not(target_os = "fuchsia"))`: `camellia_font_server` serves byte-identical copies, so every application binary is 2.58 MB smaller with zero pixel difference.** **K5 (2026-10-24): `iced/graphics/src/text.rs` gains a process-wide `HINTING` flag, read by `to_attributes` -- the one place every paragraph, editor and canvas text builds its `cosmic_text::Attrs` -- which adds `CacheKeyFlags::DISABLE_HINTING` when off, and `set_hinting()`, which reports a change so the caller can `bump_version()`. That is the whole of Camellia's smooth (macOS-style) text switch on the client side.** **K6a (2026-10-24): the same file gains `FontSystem::set_fallback(impl cosmic_text::Fallback)`, which rebuilds the cosmic-text system around the same database and locale (cosmic-text reads its fallback lists only at construction) and bumps the version. `camellia_fonts::CompanionFallback` is what Camellia passes: the interface family's companion fonts (IBM Plex Sans Arabic, ... SC) in front of the Noto names cosmic-text's per-script lists ask for.** **C11 (2026-10-25): `src/app/mod.rs` (`view_main`) and `src/app/cosmic.rs` (the Fuchsia secondary-window wrapper) draw no window border and no 1 px border padding on Fuchsia: the window manager's ring (the accent when active, a divider-grey hairline when not) is the only edge, so a CSD header's metrics are the WM's own (47 px, controls 7 px in).** **S2 (2026-10-31): Open With without D-Bus. `src/lib.rs` compiles `dbus_activation` on Fuchsia from the new `src/dbus_activation_fuchsia.rs` (upstream's `Message`/`Details`, plus `set_open_source` and a subscription fed by `winit_fuchsia_runtime::documents`); `src/action.rs` (`Action::DbusActivation`), `src/app/mod.rs` (`Application::dbus_activation`) and `src/app/cosmic.rs` (its handler, and the subscription pushed on Fuchsia) are gated `any(feature = "single-instance", target_os = "fuchsia")`. Upstream's `dbus_activation.rs` is untouched.** **S3.4 (2026-11-06): `iced/tiny_skia/src/window/compositor.rs` answers a softbuffer buffer shorter than the viewport (a surface configured for another size; seen in the system file chooser's windows as a 1280x640 buffer under a 1280x800 viewport) with `SurfaceError::Outdated`, which iced_winit answers by reconfiguring the surface and redrawing, instead of `expect("Create pixel map")`, which ended the process and every window in it.** **S3.5 (2026-11-06): file dialogs on Fuchsia. `src/lib.rs` compiles `dialog` on Fuchsia; the new `src/dialog/file_chooser/fuchsia.rs` is a transport-free back end (portal-shaped `FileFilter` and `Choice`, a `Request`, and `set_chooser`, the hook `winit_fuchsia_runtime::chooser` installs, the `dbus_activation_fuchsia.rs` shape); `open.rs` and `save.rs` compile the portal's builder methods (`accept_label`, `choice`, `current_filter`, `modal`) on Fuchsia too and gain a `camellia` module answering through it. The portal and rfd back ends are untouched. `src/core.rs` gains `Core::set_exit_on_main_window_closed` (until then only `app::run` could set it), for an application embedded in another with a `Core` of its own.** **W0b (2026-11-22, Epic W): the wgpu renderer is back for Camellia's gpu render stacks.** `iced/Cargo.toml`: `wgpu` is a workspace member again, `iced_wgpu`, `wgpu` (28.0, `std`+`wgsl`) and `cryoglyph` (path `../../cryoglyph`) are workspace dependencies again; `iced/renderer/Cargo.toml` stays CPU-only (**not** restored: its weak `iced_wgpu?/...` features made cargo-gnaw add an `iced_wgpu` dependency to the one shared `iced_renderer` target, putting wgpu in every cpu app's graph; the gpu stacks' second builds pass their own cfgs and dependencies, W3a); `iced/wgpu/Cargo.toml`: no default features (no wgpu backends by default), `wayland = []` and the unix-only Wayland/X11/rustix dependencies and the `async-std` build dependency removed (Fuchsia is `unix`, and cargo resolves every target), `webgl = []`; `iced/wgpu/src/window.rs`: the X11/DRM device-id helpers gated `not(target_os = "fuchsia")`. **W3 (2026-11-23): `iced/wgpu/src/window/fuchsia.rs` (new) is iced_wgpu's Fuchsia compositor, compiled in place of `window/compositor.rs` under `cfg(target_os = "fuchsia")` (`window.rs` selects it with `#[path]` and re-exports its `Surface`): no FIDL, the softbuffer_cosmic shape -- the embedder installs the process's device (`set_context`, `GpuContext`) and registers one `FrameSource` per view by `ViewRef` koid (`register_view`); `Compositor::request` fails `GraphicsAdapterNotFound` with no context installed (so iced_renderer's fallback compositor uses tiny-skia); `present` is acquire -> `Renderer::present` into the frame's view -> hand back. The koid is read through `wgpu::rwh` (wgpu re-exports the patched raw-window-handle), so iced_wgpu gains no dependency.** **W3a (2026-11-23): `iced/wgpu/src/shader/image.wgsl` snaps an image's position with `floor()` instead of `round()`, as tiny-skia places images (`as i32`): measured, every icon was one pixel lower on the GPU than on the CPU, so a cpu+gpu app changed its look with its backend.** **W4 (2026-11-23): `window/fuchsia.rs`'s `AcquiredFrame` carries the image's size, and `present` draws with a viewport of that size (the window's scale) when the embedder hands out a larger image (an envelope): iced projects onto the whole target, so the content lands 1:1 at the top left and the embedder crops.** **F5 (2026-11-25): `iced/widget/src/mouse_area.rs` publishes `on_scroll` once per wheel event. The fork had a `WheelScrolled` arm in the button `match` that published it and fell through to upstream's own `on_scroll` block, which published it again, so every `mouse_area` with `on_scroll` (the audio applet's icon) saw each wheel event twice. The arm is removed; upstream's block stands.** | `forks/libcosmic/` |
| `//third_party/rust_crates/forks/window_clipboard_cosmic/**` | cosmic: `window_clipboard`+`dnd`+`mime` with `target_os="fuchsia"` backends (`mime/src/platform/mod.rs` & `src/lib.rs` Unix cfgs exclude Fuchsia; DnD the no-op stub; **B36: the clipboard is `src/platform/fuchsia.rs`, a backend the runtime installs**) | `forks/window_clipboard_cosmic/` |
| `//third_party/rust_crates/forks/atomicwrites_cosmic/**` | cosmic: `atomic-write-file`, self-contained manifest | `forks/atomicwrites_cosmic/` |
| `//third_party/rust_crates/compat/palette/named.rs` | Stand-in for palette's build.rs output (the colour-name table), reached via the `OUT_DIR` injection below | `compat/palette/named.rs` |
| `//third_party/rust_crates/compat/cosmic-client-toolkit/**` | Empty stand-in manifest for `cctk`, libcosmic's optional `cosmic-protocols` git dependency. Nothing enables the feature on Fuchsia; the manifest exists so cargo can resolve the graph | `compat/cosmic-client-toolkit/` |
| `//third_party/rust_crates/compat/libcosmic/bundled_icons.rs` | Stand-in for libcosmic build.rs's OUT_DIR output (empty phf ICONS map). **No longer the icon source on Fuchsia** — the `include!` is now gated off for `target_os="fuchsia"`; Fuchsia icons come from the routed `/icons` dir (the `camellia_icons` package, L1). Kept for the macOS/non-unix bundled path + to satisfy the OUT_DIR `include!` there. | `compat/libcosmic/bundled_icons.rs` |
| `//third_party/rust_crates/.cargo/config.toml` | `[source.*]` redirects pinning transitive git deps (accesskit, smithay-clipboard, cryoglyph) that the libcosmic lock records to `vendored-sources` | `cargo-config.patch` |
| `//third_party/rust_crates/forks/compio-driver-0.11.4/**`, `forks/compio-runtime-0.11.0/**` | S3.1: `impl AsRawFd` gated off on Fuchsia (`polling`'s Fuchsia backend is poll(2), no single fd); redirected by `[patch.crates-io]` | `forks/compio-*/` |
| `//third_party/rust_crates/forks/recently-used-xbel-1.2.0/**` | S6b: `dir()` honours `$XDG_DATA_HOME` (the freedesktop rule) before `~/.local/share`, so cosmic-files' Recents is its own storage, not the user's files; redirected by `[patch.crates-io]` | `forks/recently-used-xbel-1.2.0/` |
| `//third_party/rust_crates/forks/cosmic-text-0.19.0/**` | S3.6: the optional `syntect` dependency built with `default-features = false, features = ["default-fancy"]` (pure-Rust fancy-regex, not Oniguruma); redirected by `[patch.crates-io]`. The consumer entry enables `syntect` + `vi` (cosmic-edit) | `forks/cosmic-text-0.19.0/` |
| `//third_party/rust_crates/forks/cryoglyph/**` | W0b (Epic W): iced_wgpu's text renderer, which iced pins as a git dependency (rev `e429a025`); vendored at that rev without its `[dev-dependencies]`/`[[bench]]` (winit, pollster, criterion would be resolved for nothing). A path dependency of the iced workspace (`../../cryoglyph`), so no `[patch]` entry | `forks/cryoglyph/` |
| `//third_party/rust_crates/forks/cosmic-syntax-theme/**` | S3.6: cosmic-edit's syntax themes (MPL-2.0, git b1e1eb0); `Cargo.toml` without the build script and its build-dependencies; redirected by `[patch."https://github.com/pop-os/cosmic-syntax-theme.git"]` | `forks/cosmic-syntax-theme/` |
| `//third_party/rust_crates/compat/cosmic-syntax-theme/**` | S3.6: the two `.tmTheme` files its build.rs renders, reached via the `OUT_DIR` injection | `compat/cosmic-syntax-theme/` |
| `//third_party/rust_crates/empty/windows-0.62.1/**`, `empty/windows-core-0.61.2/**` | S3.1: empty stubs, as the tree's `windows-0.61.3` / `windows-core-0.62.2`: trash's Windows backend asks for windows 0.62, which otherwise vendors 14 Windows crates and re-resolves iana-time-zone's windows-core. **W0b: `windows-0.62.1` also declares the features wgpu-hal's DX12/GL backends and gpu-allocator's d3d12 name** (never built); without them cargo vendors the real 111 MB `windows 0.62.0` and moves existing crates onto it | `empty/` |
| `//third_party/rust_crates/visibility.gni` | S3.1: `//src/camellia/camellia_files:*` on `regex_visibility`; S3.6: `//src/camellia/camellia_edit:*` | `rust-crates-visibility.patch` |
| `//third_party/rust_crates/Cargo.toml` | consumer `libcosmic` (features `winit`, `about`, `multi-window`, `autosize`, `surface-message`) + **cosmic-files' direct dependencies (S3.1, see below)** + `cosmic-text` + `lilt` + `unicode-script` deps; **G4b: `resvg` 0.45 (already vendored as iced's SVG backend, default features unchanged; only adds the public `group("resvg")`, see the G4b note below)**; **`argon2` (U2, newly vendored; see below)**; **W0b: `iced_wgpu` (path, `image`/`svg`/`geometry`/`web-colors`), `wgpu` 28 (`std`, `wgsl`, `vulkan`) and `wgpu-hal` 28 (`vulkan`, because wgpu-core reaches it only through a Windows/Linux/Android-only dependency); `[gn.package]` sections for `wgpu`, `wgpu-core`, `wgpu-hal`, `naga` (their build scripts' cfg_aliases, set by hand, `vulkan` included, plus `CARGO_MANIFEST_DIR` for `document_features!`) and an empty one for `iced_wgpu`; see the W0b entry below**; **W3a: `visibility = [ "//third_party/rust_crates:*", "//src/camellia/render/*" ]` on the 16 crates the generated gpu builds of iced_renderer/iced_widget/iced/libcosmic (`//src/camellia/render`, `tools/gen_render_variants.py`) depend on that have no public group (`dnd`, `ouroboros`, `window_clipboard` 0.4.1, `iced_program`, `iced_winit`, `mime` 0.1.0, `auto_enums`, `cosmic-config`, `css-color`, `derive_setters`, `enumflags2`, `float-cmp`, `palette`, `phf` 0.13.1, `roxmltree` 0.20.0, `taffy`); gnaw replaces the default `":*"`, so the list repeats it. Regenerated with cargo-gnaw alone: those 16 visibility blocks were the whole BUILD.gn diff, Cargo.lock unchanged**; `[patch.*]` entries; `[gn.package.*]` env/cfg injections (see below) | `cargo-toml.patch` |
| `//tools/cargo-gnaw/src/cfg.rs` | Windows triples + default-false unknown cfgs | `cargo-gnaw-cfg.patch` |
| `//sdk/fidl/fuchsia.scheduler.deprecated/BUILD.gn` + `//src/media/lib/ffmpeg/BUILD.gn` + `//src/session/bin/session_manager/meta/session_manager.core_shard.cml` + `//build/cpp/hlcpp_visibility.gni` + `//sdk/lib/fidl/hlcpp/BUILD.bazel` + `//sdk/lib/fidl/hlcpp/BUILD.gn` | Media player support (sets up required scheduler/ffmpeg/HLCPP visibilities and codec factory routing) | `mediaplayer.patch` |
| `//src/intl/intl_services/meta/intl.core_shard.cml` + `//src/intl/intl_services/main.cc` | A20a: the default intl variant **serves** and **offers** `fuchsia.intl.TimeZones`. Upstream, `intl.cml` declares and exposes it but `main.cc` calls `serve_intl_profile_provider`, which registers only `PropertyProvider` (every connection closed `NOT_FOUND`), and only the `small_with_timezone` variant's shard offers it to `#session-manager`. So the clock applet could read its zone but not its UTC offset, and showed GMT during BST. `main.cc` now calls `run.cc`'s existing `serve_fuchsia_intl_services` (both protocols, same library), and the shard offers it from `#intl` to `#session-manager`; `session_manager` already offers it on into `#session` | `intl-timezones.patch` |
| `//src/graphics/display/drivers/intel-display/meta/intel-display.dml` (F33: the source; `intel-display.bind` is now dmlc's output, checked in as a golden, so both carry the edit) + `intel-display.bind` (`+ intel-display-bind-tests.json`) + `//src/graphics/display/drivers/framebuffer-intel-display/meta/framebuffer-intel-display.bind` (`+ framebuffer-intel-display-bind-tests.json`) | H0b (2026-10-25): route NUC11 Tiger Lake UP3 GT2 (`8086:9a49`) from `intel-display.cm` to `framebuffer-intel-display.cm`. Upstream `intel-display` resets the BIOS-initialized DDIs (`InitDisplays` -> `ResetDdi`) and then rejects 4K@60Hz (`533.25`–`594 MHz`) on both HDMI and USB-C because `BringUpDisplayEngine` caps Tiger Lake `CDCLK` at `307.2 MHz` (1 px/clk in `CheckDisplayLimits`), `DpDisplay::InitDdi` caps 4-lane DP at `2700 Mbps` (`360 MHz` max pixel clock), `HdmiDisplay::CheckPixelRate` caps HDMI at `300 MHz`, and `DekelPllTigerLake::EnableHdmi` is unimplemented (`documentation/h0b_live_usb.md` §5.7). Routing `0x9a49` to `framebuffer-intel-display` preserves the UEFI GOP 4K framebuffer in PCI BAR 2 across both HDMI and USB-C | `intel-display-nuc11.patch` |
| *(no tree change)* `gen_camellia_cursors.py` | G4b: fetches `adwaita-icon-theme-legacy` at commit `700a0786` (blobless), cuts `src/cursors/adwaita.svg` into one standalone SVG per slice Camellia uses (34 shapes, 118 further spinner frames: the elements that reach the slice and the defs they use, nothing redrawn), reads the hotspots from the same commit's built Xcursor files, copies the licences, writes `cursors.gni`, and checks every file against the sheet with `rsvg-convert` + `magick`; output is `camellia_wm/cursors/`, in-tree (CC BY-SA 3.0, `NOTICE`) | `gen_camellia_cursors.py` |
| *(no tree change)* `gen_camellia_wallpapers.sh` | K3/K9: fetches the third-party wallpapers -- two NASA files from pop-os/cosmic-wallpapers (JPEGs are git-LFS, fetched from the media host) and 14 GNOME/gnome-backgrounds originals pinned to tags 52.0.1 / 45.0, converted to sRGB JPEG with `djxl` / `rsvg-convert` / `magick` -- and makes the 384x216 thumbnails; output is `camellia_wallpapers/wallpapers/`, in-tree | `gen_camellia_wallpapers.sh` |
| `//src/session/bin/session_manager/meta/session_manager.cml` + `session_manager.cml.golden` | U0 (2026-10-30): offer `fuchsia.fs.startup.Volumes` and the `volumes` directory from parent to `#session`, `optional`. `session_manager.cml` forwards a fixed, hand-maintained list, and neither was on it. Core gets both from root only on eng builds (the test-realm root shard); `//local`'s `camellia_volumes.core_shard.cml` (in `camellia_accounts/meta/`) carries them to `#session-manager`. In the session only `camellia_accounts` receives them (`documentation/u0_encrypted_volumes_spike.md`, `u2_accounts_daemon.md`) | `session-manager-volumes.patch` |
| `//src/session/bin/session_manager/meta/session_manager.cml` + `.golden` | P0 §4.5 (2026-11-21; reduced on the F33 uptake, 2026-11-26): offer `fuchsia.component.resolution.Resolver-pkg-cache` and `fuchsia.pkg.PackageResolver-pkg-cache` from parent into `#session` (optional). **Before F33** the patch also gave pkg-cache's full resolver repository access (upstream offered it `fuchsia.pkg.Authority` and `fuchsia.pkg.http.Client` from `void`) and routed `Resolver-full`/`PackageResolver-full` out of bootstrap and through root and core, because the session's `fuchsia-pkg` resolver was core's legacy pkg-resolver, which ignores the upgradable pins. **F33 does all of that itself** (upstream `ddd2aaffc4e`, "Use pkg-cache's remote resolvers instead of pkg-resolver's": bootstrap exposes both, root offers them to core, pkg-cache takes `Authority` and `http.Client` from its parent, and core's `full_resolver` is pkg-cache's). `//local`'s `camellia_store.core_shard.cml` now offers upstream's `Resolver-full`/`PackageResolver-full` from core's parent to `#session-manager` *as* the `-pkg-cache` names, so nothing in Camellia's session or code changed. F33 also allowlists both capabilities (eng: test_manager, process_resolver, toolbox, ...): `camellia_store` is added to both in `component-policy-package-cache.patch` -- a rename along the route does not escape a policy, which checks the source capability. Follow-up: the default `fuchsia-pkg` resolver now honours the pins, so `camellia_app_resolver` may be redundant | | `pkg-cache-full-resolver.patch` |
| `//src/session/bin/element_manager/src/element_manager.rs` | P7 (2026-11-22): per-app grants. `ProposeElement` takes one reserved annotation, `{ namespace: "element_manager", value: "dynamic_offers" }`, a buffer holding a persisted `fuchsia.component.decl.Component` with only `offers`; it is removed from the element's annotations and its offers become `CreateChildArgs.dynamic_offers` (upstream creates every element with none). Malformed, over 64 KiB, or with `persist_element`: `INVALID_ARGS`. Generic: it knows nothing of Camellia; only Camellia's app host proposes to the user layer's element_manager, and it strips the annotation from anything it forwards. Unit-tested in the patch (`dynamic_offers_tests`), run from `//src/camellia:tests` (`documentation/p7_permissions.md` §3) | `element-manager-dynamic-offers.patch` |
| `//src/security/policy/component_manager_policy_eng.json5` | F33 uptake (2026-11-26): `camellia_store` added to the `Resolver-full` and `PackageResolver-full` allowlists (P0 §4.5, see the pkg-cache row). P0a (2026-11-21): allow `fuchsia.pkg.PackageCache` from `/bootstrap/pkg-cache` to `/core/session-manager/session:session/camellia_store`. `software_delivery.enable_upgradable_packages` routes it to the session, but the platform allowlist names no session component. The intended path, a product policy (`product.component_policy.product_policies`), cannot pass through developer overrides: assembly's `developer_provided_files` takes one path per field and the field is a list. Eng (and userdebug with sl4f) only, which is P0's decision (`documentation/p0_software_delivery_spike.md`) | `component-policy-package-cache.patch` |
| `//src/security/policy/component_manager_policy_base.json5` | BR1 (2026-12-04): allow `fuchsia.kernel.VmexResource` from `<component_manager>` to `/core/session-manager/session:session/user:session/elements:org.camelliadesktop.Browser` and (BR5, 2026-12-05) `...elements:org.camelliadesktop.BrowserGpu`, the browser's two app ids (its CPU and GPU builds), in the file every build type merges. Camellia Browser gives Chromium's web context its own service directory, so the renderer's executable memory (V8's code range) comes through the app; refused, V8 reports "process OOM" and the renderer aborts (`documentation/br0_web_engine_v8_oom.md`). The app host offers it only with the P7 `web.content` grant (`documentation/br1_camellia_browser.md` §4) | `component-policy-browser.patch` |
| `//src/chromium/generate_chromium_targets.gni` | BR1 (2026-12-04): `//local/*` added to `web_engine_pkg`'s visibility (it allowed `//products/*` and its own group), so `camellia_standalone` can put WebEngine in base for Camellia Browser | `chromium-web-engine-visibility.patch` |
| `//local/BUILD.gn` | Assembly developer overrides: `camellia_standalone` (H0a) and `camellia_live` (H0b, `netboot_mode = true` RAM-disk ZBI), sharing `camellia_base_packages` imported from `//src/camellia/base_packages.gni` (since S1, 2026-10-31; the list lives in Camellia's tree because overrides may only live under `//local`). Since U0 (2026-10-30) `camellia_standalone` and `camellia_live` also inject `_camellia_core_shards` (`//src/camellia/camellia_accounts/meta/camellia_volumes.core_shard.cml`, and since P0 §4.5 `//src/camellia/camellia_store/meta/camellia_store.core_shard.cml`). Since P0a (2026-11-21) both set `platform.software_delivery.enable_upgradable_packages = true` and pass `camellia_cache_packages` (the applications, preinstalled and updatable) as `cache_packages`; which routes `fuchsia.pkg.PackageCache` to the session for `camellia_store` (eng/userdebug only; `documentation/p0_software_delivery_spike.md`). Since F5 (2026-11-25) both set `platform.setui.interface` to `//src/camellia/session/config/setui_interfaces.json` -- setui's defaults (Accessibility, Intl, Privacy, Setup) plus Audio, the system volume (`documentation/f5_audio_volume_osd.md` §2.1; needs `assembly-setui-paths.patch`). Since the G1 addendum (2026-12-04) both pin Scenic's device pixel ratio to 1.0 on every display: `platform.ui.display_pixel_density = "4.1725"` with `viewing_distance = "near"`, the pair scene_manager's `DisplayMetrics` turns into exactly 1.0 pixel per pip whatever the resolution (unset, it guesses 2.0 for 3840x2160). `scale.factor` is Camellia's only scale, the WM cancels any other, and an engine that follows Scenic's ratio (Chromium) would render ratio² the pixels for nothing (`documentation/g1_hidpi_scaling.md` §14) | `local-BUILD.gn` |
| `//build/assembly/product_assembly_config_file_impl.gni` | F5 (2026-11-25): `platform.setui`'s five file fields (`display`, `interface`, `agent`, `input_device_config`, `light_hardware_config`) join the list of fields whose GN paths a developer override converts. The schema has them, the converter's list did not, so an override naming setui's `interface_configuration.json` reached assembly as an unresolved `//` path ("No such file or directory"). Generic and upstreamable: any product override of setui's files needs it | `assembly-setui-paths.patch` |
| `//boards/x64/BUILD.bazel` | F3 (2026-11-25): `fuchsia::fake_battery` removed from `_COMMON_PROVIDED_FEATURES`. With it, assembly includes the `fake_battery_driver` bundle in every standard product on any x64 board, and the driver binds on FEMU and the NUC beside the real `acpi-battery`: battery_manager reported a battery charging at 98.7% on a desktop. Without it, a machine with no battery reports none (the power applet shows mains) and a laptop's ACPI battery is the only one; scenarios use battery_manager's simulator instead (`documentation/f3_power.md` §3). When Camellia has its own board the feature is simply not listed | `x64-board-no-fake-battery.patch` |
| `BUILD.bazel` + generated `BUILD.gn` of `//src/lib/ui/fuchsia-scenic`, `//src/storage/fidl/fuchsia.fs.startup`, `//src/lib/network/fidl_fuchsia_net_interfaces_ext`, `//sdk/fidl/fuchsia.power.battery`, `//src/lib/fuchsia-url`, `//src/lib/mapped-vmo`, `//src/lib/ui/keymaps`, `//src/sys/pkg/fidl/fuchsia.update.installer`, `//src/storage/lib/fs_management/rust` | F33 uptake (2026-11-26): F33's Bazel migration gave each of these a closed visibility list of its in-tree users, and Camellia uses them (the scenic view helpers, Volumes for accounts, battery for power, the URL, VMO and keymap libraries, the system updater). `"//src/camellia:__subpackages__"` is added to each target's `visibility` in `BUILD.bazel` and the GN side regenerated with `fx bazel2gn -d <dir>` (it adds `"//src/camellia/*"`). On an uptake GN stops at the first `Dependency not allowed`; repeat per target (chosen over copying the helpers into Camellia, 2026-11-26) | `bazel-visibility.patch` |
| `//local/camellia_emu_large.json` | FEMU virtual-device spec: 1920x1080 landscape, 4 CPUs, 8 GB, mouse pointer. Not a build input — `ffx emu start --device` reads it | `local-camellia_emu_large.json` |
| `//third_party/rust_crates/vendor/<crate>/LICENSE` | Added **only where the upstream tarball ships none** — never overwriting one, which would restate a third party's terms in our words | `apply-vendor-licenses.sh` + `vendor-licenses/` |

`//third_party/rust_crates/{BUILD.gn,Cargo.lock}`,
`//build/bazel/update-rustc-third-party/crate_annotations.bzl` (since upstream
`1aaa12ae`, 2026-09-20: `generate_crate_annotations.py` derives it from
`Cargo.toml`'s `[gn.package]` sections, so Camellia's sections appear in it;
verified byte-identical on 2026-11-26) and **all** `BUILD.bazel`
files (both `vendor/**/BUILD.bazel` and the per-crate `forks/**/BUILD.bazel`,
plus any `forks/**/Cargo.lock`) are **regenerated** by
`fx update-rustc-third-party` — they carry an `@generated DO NOT MODIFY`
header. Do not hand-patch them, and do **not** copy them into the blessed
`forks/` copies (the bless rsync below excludes them so the blessed trees stay
pure source). The one exception is the top-level `Cargo.lock`, kept whole as
`rust-crates-Cargo.lock` so that vendoring on a fresh tree reproduces the
tested crate versions. Re-copy it whenever the lock changes.

### The `[gn.package.*]` env/cfg injections (inside `cargo-toml.patch`)

The Fuchsia hermetic build runs **no** build scripts and sets **no** Cargo
env vars, and our empty `[gn.package.X."ver"]` sections suppress cargo-gnaw's
auto-generation. Each crate below needs the cfg/env its `build.rs` would have
emitted, injected via `rustflags` / `env_vars` in that section. Full per-crate
detail (line numbers, error strings) is in the `project-d3-build-state` memory.

| Crate (gn.package) | Injection | Why |
|---|---|---|
| `rustix` 0.38.44 **and** 1.1.4 | `rustflags = ["--cfg=libc"]` | build.rs picks the libc backend for non-Linux; without it `mod backend` is missing (E0583) |
| `winit` 0.31.0-beta.2 | `rustflags = ["--cfg=fuchsia_platform"]`, `env_vars = ["CARGO_PKG_VERSION=0.31.0-beta.2"]` | `cfg_aliases!` selects the `winit_fuchsia` backend; else `compile_error!("not supported by winit")` |
| `uncased` 0.9.10 | `rustflags = ["--cfg=const_fn_transmute"]` | makes `UncasedStr::new` const; else csscolorparser's phf maps fail E0015 |
| `palette` 0.7.7 | `env_vars = ["OUT_DIR=../../../compat/palette"]` | build.rs generates `named.rs`; points at the checked-in compat copy |
| `keyboard-types` 0.8.3 | `env_vars = ["CARGO_PKG_VERSION=0.8.3"]` | read via `env!()` |
| `tokio` 1.53.1, Fuchsia only | `rustflags = ["--cfg=feature=\"fs\""]` | S3.5: upstream Fuchsia builds tokio without `fs` on target; a COSMIC app opens what its file dialog returns with `tokio::fs` (libcosmic's open-dialog example does). `fs` is in the crate's `reviewed_features`; it is std::fs on the blocking pool `rt` already builds. The regeneration added exactly that one cfg line |
| `libcosmic` 1.0.0 | `env_vars = ["OUT_DIR=../../../../../compat/libcosmic", "CARGO_MANIFEST_DIR=../../third_party/rust_crates/forks/libcosmic", "CARGO_PKG_NAME=libcosmic", "CARGO_PKG_VERSION=1.0.0"]` | OUT_DIR → `compat/libcosmic/bundled_icons.rs` (icon `include!`); the rest feed the i18n-embed proc-macros (`RustEmbed #[folder="i18n/"]`, `fluent_language_loader!`, `fl!`) reading `i18n.toml` + `i18n/en/libcosmic.ftl` |

Relative-path note: `OUT_DIR` is consumed by `include!`, which resolves
**relative to the source file** doing the include (libcosmic's bundle.rs is 5
dirs below `rust_crates`, palette's named.rs is 3). `CARGO_MANIFEST_DIR` is read
by a proc-macro at the **rustc cwd** (the build out dir), so `../../` reaches
`$FUCHSIA`. Keep both forms if you move things.

### Deps named only to emit a public GN group

`cargo-gnaw` emits a public `group("<crate>")` target **only** for crates named
directly in `Cargo.toml`'s `[dependencies]`. A crate that is merely a
transitive dep gets a versioned `rustc_library` with `visibility = [":*"]`,
which nothing under `//src/camellia` can depend on — "it is already vendored"
is not the same as "there is a target for it".

So a crate can appear in `[dependencies]` purely to make it addressable:

| Crate | Named for | Consumer |
|---|---|---|
| `cosmic-text = "0.19"` | K2b: the WM shapes titlebar text with cosmic-text **only** — it is a raw Flatland compositor and must not link a widget toolkit to get text | `//src/camellia/camellia_wm` |
| `lilt = "0.8"` | D1: the WM's tween engine reuses lilt's easing and its retarget-from-the-in-flight-value semantics — the same engine the cosmic iced fork's `iced_core::animation` wraps, so compositor motion and app motion ease identically | `//src/camellia/camellia_wm` |
| `ron = "0.12"` | G3: the settings provider stores and merges documents as `ron::Value`, and the WM parses its configuration from RON — cosmic-config's own dialect, so theme files and the settings store read the same way. Promoted 2026-09-12 with exactly the `lilt` result: two `group` stanzas, nothing else | `//src/camellia/camellia_settings`, `//src/camellia/camellia_wm` |
| `image = { version = "0.25", default-features = false, features = ["jpeg", "png"] }` | G5: `camellia_bg` decodes the bundled wallpapers. Already vendored and built with exactly these codecs as libcosmic's dep (the iced renderer decodes the same files for thumbnails). Promoted 2026-09-13 with the `lilt` result: two `group` stanzas + one `Cargo.lock` line | `//src/camellia/camellia_bg` |
| `unicode-script = "0.5"` | K6a: `camellia_fonts::CompanionFallback` implements cosmic-text's `Fallback` trait, whose `script_fallback` names `unicode_script::Script`; nothing re-exports it. Already vendored at 0.5.8 as a cosmic-text dependency. Promoted 2026-10-24 with the `lilt` result: two `group` stanzas + one `Cargo.lock` line | `//src/camellia/camellia_fonts` |
| `apply = "0.3"` | S3.5: libcosmic's `examples/open-dialog`, built unmodified as the file chooser's acceptance app, uses it. Already vendored as a libcosmic dependency. Promoted 2026-11-06 with the `lilt` result: two `group` stanzas + one `Cargo.lock` line | `//src/camellia/cosmic_open_dialog` |
| `cosmic-theme` (git rev of libcosmic, patched to `forks/libcosmic/cosmic-theme`) | G3: the settings provider is the one component that runs `ThemeBuilder::build()`; same path as libcosmic's own, so one build of it. Promoted 2026-09-12, two `group` stanzas, nothing else | `//src/camellia/camellia_settings` |

**`argon2 = { version = "0.5", default-features = false, features = ["alloc"] }`**
(U2, 2026-10-31) is different: it was **not** in the tree, so the run vendored
`argon2-0.5.3`, `blake2-0.10.6` and `password-hash-0.5.0` (the last only
because the lockfile lists optional dependencies; argon2's `alloc` turns on
its `password-hash` feature). The regenerated `BUILD.gn` was additions only:
their `license`/`rustc_library` stanzas and the public `argon2` group.
Consumer: `//src/camellia/camellia_accounts` (the Argon2id KDF,
u1_accounts_design.md §3.1). Two things learned on that run:

- **It needs `--no-min-publish-age` on this checkout.** `cargo-gnaw` checks
  the 14-day bake-time policy with a `cargo update --dry-run`, which fails on
  an existing dependency (`p256 0.14` needs `crypto-bigint ^0.7.5`; 0.7.5-0.7.8
  are yanked and 0.7.9+ are younger than 14 days), whatever is being added.
  The new crates are from 2024 or earlier, so the policy's intent holds; the
  flag skips only that check, and BUILD.gn is still left stale if anything
  else fails (check its diff, as always).
- **No `zeroize` feature.** The tree's `zeroize` is a deliberate no-op fork
  (`forks/zeroize/README.fuchsia`: signatures only, empty bodies) and its
  group is visible to `//vendor/*` only. Enabling argon2's `zeroize` would
  have compiled and wiped nothing; Camellia wipes its own secrets
  (`camellia_accounts/src/secret.rs`) and gives argon2 memory it owns.

The version must match what the rest of the graph already resolves (here, the
libcosmic/iced graph's 0.19), or the tree ends up with two builds of the same
crate. Adding one is: edit `Cargo.toml`, run `fx update-rustc-third-party`,
confirm the regenerated `BUILD.gn` diff contains **only** the new
`group(...)` targets, then re-bless `cargo-toml.patch`.

**Worked example, D1 / `lilt` (2026-08-23).** The recipe above was run
end-to-end and is confirmed: adding `lilt = "0.8"` to `[dependencies]` and
running `fx update-rustc-third-party` regenerated exactly two `group("lilt")`
/ `group("lilt-0.8.2")` stanzas in `BUILD.gn` and added one `lilt` line to the
workspace's dependency list in `Cargo.lock`. **Nothing else changed** — no
vendoring, no `BUILD.bazel` churn, no license or `reviewed_features` gate,
because lilt 0.8.2 was already in the tree as a libcosmic transitive dep and
the promotion to a direct dep only makes it *addressable*. The whole run took
well under a minute (the bazel `crates_vendor` step dominates) and
`fx build src/camellia/camellia_wm:bin` passed unchanged afterwards.

Two things that example is worth remembering for:

- The generated `group(...)` targets are emitted in **alphabetical position**,
  not next to the crate's `rustc_library`. If you hand-write a group as a
  stopgap, expect the regeneration to relocate it — that diff is the tool
  agreeing with you, not a conflict.
- The `rustc_library` keeps `visibility = [":*"]` even for a direct dep. The
  public `group(...)` is the only thing outside `//third_party/rust_crates`
  can name, which is exactly why a crate has to be listed in `Cargo.toml` to
  be usable at all.

**G4b / `resvg` (2026-12-06).** `resvg = "0.45"` was added to
`[dependencies]`. The first `fx update-rustc-third-party` stopped in
cargo-gnaw: `pin-project-lite` 0.2.17 and 0.2.18 had been yanked and gnaw's
default minimum publish age (14 days) rejected 0.2.19, so cargo could not
re-resolve that requirement (an offline `cargo metadata` against the lock
succeeded). The operator re-ran it with the script's own
`--no-min-publish-age`. Exactly as for lilt: nothing was vendored, `Cargo.lock`
gained one `resvg` line in the workspace list, and `BUILD.gn` gained only
`group("resvg")` / `group("resvg-0.45.1")`. That was the gate to expect after
any yank upstream: run without the switch first, and use it only for a
promotion that vendors nothing.

### Chromium WebEngine (Camellia Browser)

Camellia Browser (BR1, `documentation/br1_camellia_browser.md`) runs pages
in Chromium's `web_engine`, the F33 CIPD prebuilt:
- `workbench.patch`: open-fonts-collection, full_stack audio, and
  `fuchsia.web.ContextProvider` (with WebEngine's platform dependencies)
  routed to the session.
- `local-BUILD.gn`: both overrides inject the platform's
  `web_context_provider.core_shard.cml` and Camellia's
  `camellia_browser/meta/camellia_chromium_extras.core_shard.cml`
  (`tzdata-icu`, which the platform shard omits) into `/core`, and
  `base_packages.gni` puts `web_engine` in base
  (`chromium-web-engine-visibility.patch`).
- `component-policy-browser.patch`: VmexResource for the browser's two app ids.

## libcosmic vendoring: status & next steps

The libcosmic graph compiles and runs, but it was vendored **minimally** — a
trimmed feature set and two key assets (icons, broad fonts) are missing. This is
the gap to close for a premium shell. Verified against the fork 2026-06.

### What is enabled / bundled today

- **libcosmic features:** the consumer dep (`cargo-toml.patch`) is
  `default-features = false, features = ["winit", "about", "multi-window",
  "autosize"]`. The fork's own `[features] default` is upstream's and is not
  used. `multi-window` arrived with A8 phase 1, `autosize` with E4 §14. Only CPU
  rendering (tiny-skia / softbuffer) is enabled; wgpu is off.
- **iced features (libcosmic's vendored iced):** `advanced`,
  `image-without-codecs`, `lazy`, `svg`, `web-colors`, `tiny-skia` — **no
  `fira-sans`, no `wgpu`, no `a11y`**.
- **Fonts (libcosmic path):** libcosmic's `src/app/mod.rs::preload_fonts()`
  `include_bytes!`-embeds **Open Sans** (Light/Regular/Semibold/Bold/ExtraBold) +
  **Noto Sans Mono** (Regular/Bold) — ~2.1 MB from `forks/libcosmic/res/` — and
  loads them into the iced `FontSystem`. `CosmicTk`'s defaults
  (`src/config/mod.rs`) name exactly those: interface = `"Open Sans"`, mono =
  `"Noto Sans Mono"`, so both resolve **by name**, not by fallback. Until K2
  this was the only reason cosmic text rendered at all — Fuchsia has no system
  fonts and `fontdb::load_system_fonts()` finds nothing.
- **Fonts (iced-0.14 path):** separate graph; `hello_world_app` gets **Fira
  Sans** via `iced_graphics = { features = ["fira-sans"] }` in `cargo-toml.patch`
  and `Font::with_name("Fira Sans")` in `iced_fuchsia/src/program.rs`. Note both
  paths share **one** process-global `FontSystem` (there is a single
  `iced_graphics` in the tree — the libcosmic fork), so a libcosmic app's
  database holds Fira Sans + Iced-Icons + Open Sans + Noto Sans Mono.
- **Fonts (added by K2 / K2b, 2026-08-22):** the embedded sets above are Latin
  only. **CJK and emoji now come from `fuchsia.fonts.Provider` at runtime** via
  `//src/camellia/camellia_fonts` — Roboto, Roboto Mono, Noto Sans CJK and Noto
  Color Emoji, mapped from the platform's blobs rather than embedded (see
  `documentation/k2_font_provider_stack.md`). Nothing was added to or removed
  from the fork for this; the embedded faces remain the always-available floor.
  `camellia_wm` does the same through cosmic-text directly (K2b) — it links no
  libcosmic, so it gets **none** of the embedded faces above and ships its own
  147 KiB Roboto floor in its package.
- **Icons:** the `camellia_icons` package (K1) serves the COSMIC symbolic set as
  a routed read-only `/icons` directory, and the fork's
  `src/widget/icon/bundle.rs` Fuchsia branch reads `/icons/<name>.svg` at
  runtime. `compat/libcosmic/bundled_icons.rs` stays an empty `phf_map!{}` — the
  `include!` is gated off for `target_os="fuchsia"`, so it only serves the
  macOS/non-unix bundled path.
- **No-op stubs:** `window_clipboard_cosmic` (clipboard + dnd + mime) are
  Fuchsia no-ops.

### Assessment — do we need to "update libcosmic" or enable more features?

- **Bump libcosmic by COSMIC epoch, through the submodule + patch record**
  (S3.0, `documentation/s3_0_cosmic_epoch_1_11.md` §3): move
  `submodules/libcosmic` to the epoch's libcosmic rev (the one its
  cosmic-files `Cargo.lock` pins), three-way merge the blessed fork, regenerate
  and `--verify-only` the patch, deploy, then build and review every golden
  diff. Keep the fork on a released epoch so ported COSMIC apps pair with it
  (spike §4: pair an app by the fork's real base, never by a recorded rev).
- **The real gap is assets, not cargo features.** The feature set is adequate for
  the shell; what's missing for "premium out of the box" is the **icon set**
  (empty) and a **complete font set** (Latin+mono only — no CJK, no emoji, no
  symbol fallback; the WM's own chrome has no bundled font at all).
- **Keep OFF (Linux-only — leave stubbed):** `desktop`, `rfd`, `xdg-portal`,
  `single-instance`, `dbus-config`, `wayland`, `surface-message`.
- **Defer:** `wgpu` (gated on the Magma spike — ROADMAP.md H5);
  `a11y`/accesskit (accessibility, later).
- **Enable on demand (per app/shell need):** `highlighter` (cosmic-edit syntax),
  `markdown` / `qr_code` (app widgets), `animated-image` (premium
  spinners/avatars). **Not** libcosmic's `tokio` — the executor is selected via
  the `iced_futures` consumer dep instead; see L3 below for why.
- **Wire real backends when reached:** clipboard → `fuchsia.ui.clipboard`
  (LIBCOSMIC_APPS_PLAN.md Step 2); dnd can stay a no-op longer.

### Next-steps plan (sequenced)

- **L1 — Shared `camellia_icons` package (DONE — verified on FEMU 2026-06).**
  Named icons render in `cosmic_gallery_app` from the routed `/icons` dir.
  **Model: routed directory, not embedded bytes.** Embedding icons in a `phf`
  static would compile the whole set into *every* app binary (no tree-shaking
  possible — `get()` keys are runtime strings) and duplicate them per binary. So
  instead, all of COSMIC's symbolic icons (621 SVGs, CC-BY-SA-4.0) are vendored
  **once** in a new `//src/camellia/camellia_icons/` package that exposes them as a
  read-only **`icons` directory capability** (program-less-style exposer modeled
  on the in-tree package-directory-exposer / the Vulkan ICD `/pkg` exposers).
  - The session offers `icons` from `#camellia_icons` to `#elements` + `#camellia_wm`;
    each consumer `use`s it at `/icons`. **Gotcha (cost us a runtime
    `PackageNotFound`):** session children with bare URLs (`camellia_icons#meta/…`)
    resolve as **subpackages** of the session package, so `camellia_icons` must be
    in `session/BUILD.gn`'s `subpackages` list (next to `camellia_wm`), not just a
    `children` entry in the cml.
  - `libcosmic/src/widget/icon/bundle.rs` Fuchsia branch now **reads
    `/icons/<name>.svg` at runtime** (`std::fs::read` → `Handle::from_memory`,
    cached) instead of the empty `phf` map. **No icons in any binary**; one
    content-addressed blob on disk; only used icons are mapped in memory.
  - Regenerate the vendored set with `gen_camellia_icons.py <cosmic-icons checkout>`
    (flattens `freedesktop`+`extra/scalable`, emits `camellia_icons/icon_sources.gni`).
  - Licensing: CC-BY-SA-4.0 (assets only, not code). Attribution in the top-level
    `NOTICE`; license text in `vendor-licenses/CC-BY-SA-4.0.LICENSE` and
    `camellia_icons/icons/LICENSE`. See [LICENSE](../LICENSE) §4.
- **L2 — Complete the font stack via `fuchsia.fonts.Provider` (don't embed the big
  fonts).** Verified 2026-06: Fuchsia already ships the **open-fonts collection**
  (Roboto Latin, **Noto Sans CJK** SC/TC/HK/KR/JP, **Noto Color Emoji**) in the
  Camellia workbench build (`workbench.patch`), served by the font server via
  **`fuchsia.fonts.Provider`**, which is **already routed** to the session
  (`session/meta/camellia_session.cml:76`). So:
  - At startup, connect to `fuchsia.fonts.Provider`, call `GetTypeface` for the
    families/scripts you need (it returns a `fuchsia.mem.Buffer` VMO and does
    server-side `fallback_group` for CJK/emoji), map the VMO, and
    `font_system().write().load_font(...)` into iced's cosmic-text `FontSystem`.
  - **Do not embed Noto CJK/emoji** (tens of MB each) — fetch them from the
    provider. The fonts live once in the open-fonts font packages
    (content-addressed in blobfs, shared by every consumer); the provider *is* the
    "bundle once" mechanism. libcosmic's small embedded Open Sans + iced's icon
    font can stay (negligible, guarantees first-paint); optionally drop Open Sans
    for provider Roboto if you want zero per-binary font bytes.
  - Set cosmic-text's fallback chain so missing glyphs degrade to CJK/emoji
    instead of tofu. `use fuchsia.fonts.Provider` in each app/WM cml.
- **L2b — WM chrome font: same provider, NOT a libcosmic rewrite.** `camellia_wm`
  is **not** a libcosmic app and must not become one (it needs raw Flatland
  control to embed/position child viewports + be the input interposer — iced can't
  host foreign child viewports; cosmic-comp isn't a libcosmic app either). The WM
  already uses tiny-skia + cosmic-text; just have it connect to
  `fuchsia.fonts.Provider` (the same call as apps) and load typefaces into its own
  `FontSystem` for titlebar text (ROADMAP C1). Same font source → chrome and shell
  match, no framework, no rewrite.
- ~~**L3 — Confirm the async executor feature.**~~ **Resolved 2026-09-05
  (Camellia A8 phase 0).** It was `futures::executor::ThreadPool`, not tokio:
  `iced/runtime/Cargo.toml:35` hard-enables `iced_futures/thread-pool`, and this
  fork had *stripped tokio out of iced* — `iced/Cargo.toml` rewired
  `tokio`/`smol`/`async-std` all to `["iced_futures/thread-pool"]` and
  `iced_futures`'s tokio dependency was commented out. So enabling the `tokio`
  feature on the consumer libcosmic dep would **not** have changed the executor;
  it would only have added `dep:tokio` plus ashpd/rfd/zbus/cosmic-config, whose
  manifests then fail to resolve against this tree's stubbed `windows-sys`.
  The fix is a fork edit restoring the dependency + `tokio` feature in
  `iced/futures/Cargo.toml`, selected from the consumer manifest with
  `iced_futures = { version = "0.14", features = ["tokio"] }`.
  **Gotcha:** tokio's `Runtime::new()` is `enable_all()`, which builds an
  epoll-backed IO driver whenever tokio's `net` feature is compiled in
  (`builder.rs:377-382`) — and it is, because tokio is one GN target shared with
  in-tree consumers that need `net`. On Fuchsia that aborts start-up with
  `the futures executor could not be created`, so
  `iced/futures/src/backend/native/tokio.rs` carries a
  `cfg(target_os = "fuchsia")` branch building `worker_threads(1).enable_time()`
  instead. Motivation: `iced::time::every` does not exist under `thread-pool`
  (its `backend::default::time` is an empty module), and `ThreadPool::new()`
  spawns `max(1, num_cpus)` threads per app.
  **Full write-up** -- the tokio -> std -> Zircon mechanism, why mio's missing
  Fuchsia backend is the real blocker, the comparison against the thread pool,
  what the missing IO driver costs (nothing: libcosmic has no networking at
  all), and the alternatives rejected -- is
  [documentation/a8_multi_window_popups_applets.md](../documentation/a8_multi_window_popups_applets.md)
  section 14.
- **L4 — Clipboard backend (new `camellia.clipboard` FIDL — model it on
  RFC-0179).** Verified 2026-06: there is no *live* `fuchsia.ui.clipboard` in
  this tree — but one **existed**: implemented per **RFC-0179** ("basic
  clipboard service", focus-gated copy/paste) and later removed; the tombstone
  at `//src/ui/bin/clipboard/README.md` points at the old implementation.
  Define **`camellia.clipboard`** by cribbing the RFC-0179 design (don't design
  from scratch), with the WM as the focus-gated broker (it owns focus), and
  bridge `winit-fuchsia`'s no-op clipboard to it via the runtime worker thread
  (LIBCOSMIC_APPS_PLAN.md Step 2).
- **L5 — App-driven features.** Turn on `highlighter` / `markdown` / `qr_code` /
  `animated-image` only when a target app needs them (each may drag new crates →
  expect the usual `fx update-rustc-third-party` license/build-script gates).
- **L6 — Later / last.** `a11y` (accesskit) for accessibility; `wgpu` only after
  the Magma feasibility spike (ROADMAP H5).

### Bundled assets & licensing (decided)

We **bundle COSMIC's `cosmic-icons` and `cosmic-wallpapers`**, both
**CC-BY-SA-4.0**. This is fine: CC-BY-SA reaches the *assets* only, not the code
(mere aggregation — bundling does not make any Camellia component CC-BY-SA; see
[LICENSE](../LICENSE) §4). Obligations to satisfy:

- **Attribution.** Credit System76 / the COSMIC project + the CC-BY-SA-4.0 license
  in a top-level `NOTICE`/attribution file and the shell's about screen.
- **License text.** Add `CC-BY-SA-4.0.LICENSE` to `vendor-licenses/` and keep the
  upstream license file alongside the vendored assets.
- **Share-alike** applies only to *adaptations* — an icon/wallpaper we edit must
  stay CC-BY-SA-4.0; verbatim use needs only attribution.

### Mechanics

- **Fonts** (OFL/Apache — permissive): live under `forks/libcosmic/res/`
  (already the home of Open Sans / Noto).
- **Icons** (`cosmic-icons`, CC-BY-SA): **not** bundled into any binary. The
  SVGs are vendored once in `//src/camellia/camellia_icons` and served as a
  routed read-only `/icons` directory (L1 below); `compat/libcosmic/
  bundled_icons.rs` stays an empty phf map whose `include!` is gated off for
  Fuchsia. Regenerate the set with `gen_camellia_icons.py`.
- **Wallpapers** (two NASA files via `cosmic-wallpapers`, 14 from
  `gnome-backgrounds` under CC BY-SA 3.0 (K9), plus two Camellia-made ones
  under CC BY-SA 4.0): vendored in `//src/camellia/camellia_wallpapers` and
  routed as a `wallpapers` directory to the background component
  (`camellia_bg`, G5/K3, landed 2026-09-13). Regenerate with
  `gen_camellia_wallpapers.sh`; per-file credits live in the top-level
  `NOTICE`.

Bless font/icon trees via the *Discipline when editing a fork* rsync below; the
offline icon/font generators belong next to `gen_camellia_icons.py` in this directory.

## Moving to a new Fuchsia release

Camellia currently targets **F33**: `fuchsia.git` `releases/f33` (`08effcaa`),
pinned by integration commit `e469c5671bf5`. A **fresh setup** on F33 is the
main README's sections 3-4; nothing here is needed for it. This section is
for moving an existing tree to the *next* release. The F33 uptake is the
worked example (`../documentation/f33_fuchsia_uptake.md`).

`//src/camellia` is its own repository, untracked by `fuchsia.git`, so jiri
never touches it. Everything else Camellia changed is overwritten by the
sync and comes back from this directory.

### 1. Before the sync

```bash
cd "$FUCHSIA_DIR"
# Prove the records agree with the live tree, or the sync loses work.
src/camellia/third_party_patches/sync-submodules.sh --verify-only
#   ...and replay every tracked-file patch onto `git show HEAD:<file>` in the
#   order the main README applies them; each result must equal the live file.
#   Any live edit that is in no patch must be blessed first.

# Back up everything outside src/camellia to a durable directory (never
# `git checkout` / `git stash` in this tree):
B=~/fuchsia-pre-sync-backup && mkdir -p $B
git diff HEAD --binary > $B/fuchsia-tracked.diff
git ls-files -z --others --exclude-standard -- third_party local build tools \
  | tar --null -cf $B/untracked.tar -T - local
```

### 2. Find the release and sync

The public integration repository may lack the release branch. Find the
integration commit that pins the release's `fuchsia.git` revision:

```bash
git fetch origin refs/heads/releases/fNN:refs/remotes/origin/releases/fNN
REV=$(git rev-parse origin/releases/fNN)
git -C integration fetch origin
for h in $(git -C integration log origin/main --format=%H --since=<release date>); do
  git -C integration show $h:stem | grep -q $REV && echo $h; done
```

Untracked vendored crates that the release now tracks block jiri's checkout.
Back them up and delete them:

```bash
comm -12 <(git ls-files --others --exclude-standard -- third_party | sort) \
         <(git ls-tree -r --name-only $REV -- third_party | sort)
```

`fx sync-to` refuses to move a tree with uncommitted changes, and `--force`
does not discard them on this path. Discard them yourself (they are blessed
and backed up), then sync:

```bash
git checkout --force JIRI_HEAD
echo y | fx sync-to <integration commit>
```

### 3. Re-apply, rebasing what no longer fits

1. Dry-run every tracked-file patch against the release's copy of its
   files first (`git show $REV:<file>` into a scratch directory). The ones
   that fail are the work.
2. Apply them in the main README's order, merging failed hunks by hand.
   Read the upstream commits that moved the code. F33's rebases were
   mostly upstream doing part of a patch's job (pkg-cache's resolver) or
   moving its file (intel-display to DML).
3. `local/`, then the minimal `fx set` (main README section 4, step 3).
4. `sync-submodules.sh --fresh-lock`: keep the release's `Cargo.lock` and
   let Camellia's crates resolve against it. Then handle the gates listed
   under "Likely failure modes" below.
5. `python3 src/camellia/tools/gen_render_variants.py`.
6. The full `fx set`. GN stops at the first `Dependency not allowed`; see
   below.
7. `fx build -- -k 0` collects every compile error in one pass. Fix the API
   changes in Camellia's code.
8. `run_all.py`, then `--only matrix,gpu,repository`. The golden suite is
   what finds a silent break: F33's element_manager configuration built
   cleanly and broke every Files scenario.

### 4. Re-bless

Regenerate every tracked-file patch ("Refreshing the tracked-file patches"
below), copy the live `third_party/rust_crates/Cargo.lock` to
`rust-crates-Cargo.lock`, update the release pin in the main README and in
this section, and write the uptake's close-out in `../documentation/`.

### Likely failure modes on a new Fuchsia release

- **A `*.patch` doesn't apply.** `Cargo.toml` / `.cargo/config.toml` line numbers
  drift upstream — apply with fuzz or merge by hand, using the patch as the
  reference for what to add. For `cargo-gnaw-cfg.patch`, `cfg.rs` may have been refactored — re-derive
  the two changes (the Windows triples + the final `else { Ok("false") }`) from
  the patch diff.
- **A `[gn.package.X."v"]` section we carry has been adopted upstream.** TOML
  rejects a duplicated table outright (`Cannot declare ('gn','package','uncased',
  '0.9.10') twice`), and the failure is in `generate_crate_annotations.py`, not a
  Camellia file, so it does not look like ours. Grep for duplicated `[...]`
  headers in `Cargo.toml` and delete **our** copy. Seen on the 2026-09-20 uptake,
  where upstream had independently added the same `uncased` workaround.
- **An untracked file we vendored is now tracked upstream, so `jiri` cannot
  check out.** `fx sync-to reset` aborts with "The following untracked working
  tree files would be overwritten by checkout", leaves `//integration` advanced
  and the `fuchsia` repo behind, and still exits before the tree is consistent.
  The colliding paths are vendored crates that `fx update-rustc-third-party`
  regenerates, so back them up and delete them:
  `comm -12 <(git ls-files --others --exclude-standard | sort) <(git ls-tree -r --name-only JIRI_HEAD | sort)`
  then re-run. On the 2026-09-20 uptake this was `bytemuck-1.25.2` and
  `uncased-0.9.10`, 55 files.
- **A `[gn.package.X."v"]` section we carry names a version that has moved.**
  cargo-gnaw reports it as *"GNaw config exists for crates that were not found
  in the Cargo build graph"*, which reads like the crate is gone -- usually it
  has only been bumped, and **deleting the section is the wrong fix**: the next
  run then fails with *"uses a build script but no section defined"* for the new
  version. Rename the version instead. Cross-check the whole set against the
  regenerated lock rather than iterating one run at a time:
  compare every `^\[gn\.package\.NAME."VER"\]` header against
  `name`/`version` pairs in `Cargo.lock`. Seen on the 2026-09-20 uptake:
  `portable-atomic-util` 0.2.7 -> 0.2.8.
- **`fx update-rustc-third-party` hits a new license / build-script / cfg gate**
  for a crate whose version bumped. Add the matching LICENSE (via
  `apply-vendor-licenses.sh` + `vendor-licenses/`) or the corresponding empty
  `[gn.package.X."v"]` section / env-cfg injection. The full gate sequence is in
  [`../CLAUDE.md`](../CLAUDE.md) and the `project-d3-build-state` memory.
- **`fx sync-to` will not move a dirty `fuchsia.git`** (F33, 2026-11-26).
  It refuses with uncommitted changes, `--force` does not discard them on
  the integration-commit path (jiri fails and cancels its downloads), and it
  asks y/n even without `--force`. Back up, `git checkout --force JIRI_HEAD`,
  then `echo y | fx sync-to <rev>`.
- **GN: "Dependency not allowed" on a Bazel-migrated target** (F33). Upstream
  gives migrated targets a closed visibility list; add
  `"//src/camellia:__subpackages__"` in its `BUILD.bazel`, run
  `fx bazel2gn -d <dir>`, and add the pair to `bazel-visibility.patch`. GN
  stops at the first; loop until `fx gen` is clean.
- **An upstream component Camellia configures moves to configuration
  capabilities** (F33: element_manager). The build stays green and the
  packaged values are silently ignored; only the golden suite shows it.
  Grep `//src/camellia` for `fuchsia_structured_config_values` of upstream
  components on every uptake.
- **A Camellia version pin drags an upstream crate down** (F33: `icu ~2.2`).
  After re-vendoring, check that every version the release's own
  `Cargo.lock` holds is still locked.
- **`fx build //src/camellia` fails on a Fuchsia-side API rename** (FIDL types,
  `LocalExecutor::new` vs `default`, `koid()` vs `get_koid()`, etc.). The
  `CLAUDE.md` gotchas list at the camellia root is the place to look first.

## Discipline when editing a fork

Always edit the **live** copy at `//third_party/rust_crates/forks/<name>/`
(that's what the build sees), then sync to the blessed copy:

```bash
cd "$FUCHSIA_DIR"
for f in raw-window-handle softbuffer \
         softbuffer_cosmic winit_cosmic libcosmic \
         window_clipboard_cosmic atomicwrites_cosmic; do
  rsync -a --delete \
    --exclude '.git' --exclude 'target' --exclude '.github' \
    --exclude 'BUILD.bazel' --exclude 'Cargo.lock' \
    "third_party/rust_crates/forks/$f/" \
    "src/camellia/third_party_patches/forks/$f/"
done
```

### Regenerating the fork patches (do this in the same commit)

The blessed `forks/` tree is the **source of truth**, and it is what
`sync-submodules.sh` deploys. But there is a **second, independent record** of
what Camellia changed: `submodules/<name>/` holds the pristine upstream as a git
submodule and `patches/*.patch` holds the delta against it. That record is what
you carry onto a new upstream release, so **an edit to a fork is not blessed
until its patch is regenerated too.**

Only four of the seven forks have a patch. `raw-window-handle`, `softbuffer`
and `atomicwrites_cosmic` are **blessed-copy-only** — their delta is inventoried
in "Upgrading / Bumping Upstream Submodules & Forks" below and nowhere else.

```bash
cd "$FUCHSIA_DIR"
TP=src/camellia/third_party_patches
for pair in "winit_cosmic winit-fuchsia" \
            "softbuffer_cosmic softbuffer-cosmic-fuchsia" \
            "window_clipboard_cosmic window-clipboard-fuchsia" \
            "libcosmic libcosmic-fuchsia"; do
  set -- $pair
  diff -ruN -x .git -x target -x .github -x BUILD.bazel -x Cargo.lock \
    "$TP/submodules/$1" "$TP/forks/$1" > "$TP/patches/$2.patch"
done
```

Then **drop the propagated licence files** from the generated patches. A fork
subcrate that ships no licence of its own gets its project's licence copied in
by `propagate-fork-licenses.sh`, which is the single authority for those files.
Carrying them in the patches too would duplicate that authority and add ~7,000
lines of MPL/MIT boilerplate (measured: `libcosmic-fuchsia.patch` was 4,525
lines with the old incorrect texts and would be 10,688 with the correct ones,
against **1,809** as a pure source delta). Drop only *pure additions* named
`LICENSE`/`LICENCE` — a **modified** upstream licence is a relicensing and must
stay visible in the diff.

The exclusions must match `sync-submodules.sh`'s `EXCLUDES` exactly. Paths in
the generated patches are relative to `$FUCHSIA_DIR`, which is why the script
applies them with **`-p5`**.

To prove the patches are right, round-trip them:

```bash
src/camellia/third_party_patches/sync-submodules.sh --verify-only
```

That copies each submodule to a scratch dir, applies its patch, propagates the
licences and diffs the result against the blessed fork. It must be
byte-identical **and the apply must be silent** — any prompt means the patch and
the exclusion list disagree. It exits non-zero on drift, so it is safe in CI.

**Four traps this mechanism has, all of which have bitten:**

* **`diff -ruN` cannot represent an empty new file.** It emits no hunks, so the
  file is silently absent from the patch and `patch` cannot create it. This
  really happened: `window_clipboard_cosmic/dnd/src/platform/dummy.rs` is a
  zero-byte stub that `dnd/src/lib.rs` points a `#[path]` at, and a recovery
  would have produced a dangling path and a build failure. It now carries a
  comment explaining why it must never be empty again. **Any new Camellia file
  in a fork must have at least one byte in it.**
* **The patches were applied with `-p1` and `|| true`** until 2026-08-30, so
  `sync-submodules.sh` applied *nothing* and reported success — and then
  deployed pristine upstream over the live forks. Fixed to `-p5` with no
  swallowing.
* **The deploy step sourced from `submodules/`, not `forks/`** until
  2026-09-20 — the same bug in a second place, and it survived the fix above
  because the loop covered all seven forks while the patching covered four. Every
  run silently deployed **pristine upstream** for `raw-window-handle`,
  `softbuffer` and `atomicwrites_cosmic`, destroying ~940 lines including the
  whole of `raw-window-handle/src/fuchsia.rs` and
  `softbuffer/src/backends/fuchsia.rs` — the entire iced-0.14 render path — and
  exiting 0. Step 3 now deploys `forks/`, which is what this document always
  said it did. **A recovery tool must never have a path that writes upstream
  over Camellia's work; the blessed copy is the only legitimate source.**
* **The patch and the blessed copy drift apart silently**, because the build
  only ever reads the live tree. When this was first audited (2026-08-30) the
  patches were missing **B17** entirely and had been stale since 2026-08-23,
  also losing **C6a**'s `drag_window`/`drag_resize_window`, **C6c**'s
  `set_maximized`/`is_maximized`/`set_minimized` and **G1**'s `scale_factor` —
  three completed tasks whose fork halves existed only in the blessed snapshot.
  Regenerate in the same commit as the fork edit, and run `--verify-only`.

### Refreshing the tracked-file patches

And after editing the shared config files, refresh their patches:

```bash
cd "$FUCHSIA_DIR"
git diff -- third_party/rust_crates/Cargo.toml          > src/camellia/third_party_patches/cargo-toml.patch
git diff -- third_party/rust_crates/.cargo/config.toml  > src/camellia/third_party_patches/cargo-config.patch
git diff -- tools/cargo-gnaw/src/cfg.rs                 > src/camellia/third_party_patches/cargo-gnaw-cfg.patch
git diff -- third_party/rust_crates/visibility.gni      > src/camellia/third_party_patches/rust-crates-visibility.patch
git diff -- build/cpp/hlcpp_visibility.gni sdk/fidl/fuchsia.scheduler.deprecated/BUILD.gn sdk/lib/fidl/hlcpp/BUILD.bazel sdk/lib/fidl/hlcpp/BUILD.gn src/media/lib/ffmpeg/BUILD.gn src/session/bin/session_manager/meta/session_manager.core_shard.cml > src/camellia/third_party_patches/mediaplayer.patch
git diff -- products/workbench > src/camellia/third_party_patches/workbench.patch
git diff -- src/intl/intl_services/meta/intl.core_shard.cml src/intl/intl_services/main.cc > src/camellia/third_party_patches/intl-timezones.patch
git diff -- src/graphics/display/drivers/intel-display/meta src/graphics/display/drivers/framebuffer-intel-display/meta > src/camellia/third_party_patches/intel-display-nuc11.patch
git diff -- build/assembly/product_assembly_config_file_impl.gni > src/camellia/third_party_patches/assembly-setui-paths.patch
git diff -- boards/x64/BUILD.bazel > src/camellia/third_party_patches/x64-board-no-fake-battery.patch
# bazel-visibility: every BUILD.bazel/BUILD.gn pair it names (`grep '^+++' bazel-visibility.patch`).
git diff -- src/security/policy/component_manager_policy_eng.json5 > src/camellia/third_party_patches/component-policy-package-cache.patch
git diff -- src/security/policy/component_manager_policy_base.json5 > src/camellia/third_party_patches/component-policy-browser.patch
git diff -- src/chromium/generate_chromium_targets.gni > src/camellia/third_party_patches/chromium-web-engine-visibility.patch
git diff -- src/session/bin/element_manager/src/element_manager.rs > src/camellia/third_party_patches/element-manager-dynamic-offers.patch
# session-manager-volumes and pkg-cache-full-resolver both edit
# session_manager.cml{,.golden}: refresh them by hand (each hunk to its patch),
# then prove the set by replaying every patch onto `git show HEAD:<file>`.
cp local/BUILD.gn src/camellia/third_party_patches/local-BUILD.gn
cp local/camellia_emu_large.json src/camellia/third_party_patches/local-camellia_emu_large.json
```

Commit both sides (the blessed copies in Camellia, and — if you also keep the
Fuchsia tree under version control — the live tree).

## Upgrading / Bumping Upstream Submodules & Forks

This is the inventory to carry forward when any fork is rebased onto a new
upstream release. It is generated from the patches themselves — regenerate it
from `patches/*.patch` (`grep '^+++ '`) if you suspect it has drifted, and for
the three patchless forks from `diff -rq submodules/<f> forks/<f>`.

**Licence files are not listed and not patched.** A fork subcrate shipping no
licence of its own receives its project's licence from
`propagate-fork-licenses.sh`, which is the single authority for them. Nothing
Camellia does may *replace* a licence a crate already ships.

**And nothing Camellia does may reach a fork that is not ours.**
`//third_party/rust_crates/forks/` holds Fuchsia's own forks too, and some are
declared `uses_fuchsia_license = true`, which cargo-gnaw rejects outright if the
directory *also* contains a licence file (`ERROR: Crate zstd_sys... has license
files but is set with uses_fuchsia_license = true`). So
`propagate-fork-licenses.sh` **requires** an explicit fork list and refuses to
walk the directory. This is not hypothetical: the 2026-09-20 rewrite of that
step walked every fork, put a LICENSE into `zstd-sys`, and broke
`fx update-rustc-third-party` two runs later -- with an error naming a crate
Camellia has nothing to do with.

### 1. `raw-window-handle` (`forks/raw-window-handle/`) — no patch, blessed copy only
* **Upstream:** `rust-windowing/raw-window-handle` v0.6.2
* `src/fuchsia.rs` **(new)**: `FuchsiaWindowHandle` / `FuchsiaDisplayHandle`.
* `src/lib.rs`: expose `RawWindowHandle::Fuchsia` / `RawDisplayHandle::Fuchsia`
  under `#[cfg(target_os = "fuchsia")]`.
* `Cargo.toml`, plus vendoring artifacts carried verbatim
  (`.cargo-checksum.json`, `.cargo_vcs_info.json`, `Cargo.toml.orig`) and
  `README.fuchsia`.

### 2. `softbuffer` (`forks/softbuffer/`) — no patch, blessed copy only
* **Upstream:** `rust-windowing/softbuffer` v0.4.6 (the **iced-0.14** path)
* `src/backends/fuchsia.rs` **(new)**: software pixel-buffer backend over
  Flatland.
* `src/backends/mod.rs`, `src/backend_dispatch.rs`, `src/lib.rs`: route
  `target_os = "fuchsia"` to it.
* `Cargo.toml`, the same three vendoring artifacts, and `README.fuchsia`.

### 3. `softbuffer_cosmic` (`forks/softbuffer_cosmic/`) — `softbuffer-cosmic-fuchsia.patch`
* **Upstream:** `pop-os/softbuffer` (tag `cosmic-4.0` / v0.4.1)
* `src/fuchsia.rs` **(new)**: callback-driven backend — no FIDL dependency of
  its own; it receives a `PresentFn` from the runtime.
  **B26 (2026-09-25):** `PresentFn` takes a `PresentedFrame` enum
  (`Direct { index }` | `Copied(&[u32])`) instead of a `&[u32]` whose length
  said which path the frame took (a 1x1 copy-path frame used to read as a VMO
  index). Re-exported from `src/lib.rs`.
  **B28 (2026-09-25):** the CPU fallback vector is freed (`Vec::new()`, not
  `clear()`) on a resize and as soon as the direct path resumes, so a single
  fallback no longer pins a full frame of heap for the window's life.
  **B29 (2026-09-26):** `FuchsiaBufferInfo` carries `keep_alive:
  Option<KeepAlive>` (`Arc<dyn Any + Send + Sync>`, type-erased so the fork
  stays free of `mapped-vmo`), held by the backend from `buffer_mut` until the
  frame is presented, so the embedder's mapping cannot be unmapped under an
  in-flight render. `FuchsiaBufferInfo` is no longer `Copy`.
* `src/lib.rs`: route `target_os = "fuchsia"` to it.
* `Cargo.toml`; `README.fuchsia`.

### 4. `winit_cosmic` (`forks/winit_cosmic/`) — `winit-fuchsia.patch`
* **Upstream:** `pop-os/winit` (tag `cosmic-0.14` / v0.31.0-beta.2)
* `winit-fuchsia/` **(new crate)**: `Cargo.toml`, `src/lib.rs`,
  `src/event_loop.rs`, `src/window.rs` — the Fuchsia event loop and Flatland
  integration. Everything the runtime calls into lives here:
  * **G1:** `WindowState` carries the desktop's UI scale, `register_window`
    takes it, and `Window::scale_factor()` returns it instead of `1.0`. That
    single value is what scales every libcosmic app unmodified, since iced
    computes its viewport as
    `window.scale_factor() * application.scale_factor()`.
  * **C1b:** `FuchsiaCallbacks::set_title` / `Window::set_title`.
  * **B31:** the injection channel's `Sender` is no longer wrapped in a
    `Mutex` (a global lock per injected event; `Sender` is `Sync`).
  * **C6a:** `drag_window` / `drag_resize_window` (previously empty stubs)
    reach `WindowSelf.StartMove` / `StartResize`.
  * **C6c:** `set_maximized` / `is_maximized` / `set_minimized`.
  * **E4 §14:** `Window::request_surface_size` *forwards* the logical size
    through `FuchsiaCallbacks::request_size` instead of recording it — the
    runtime turns a popup's request into `Popup.Reposition`, which is how
    `autosize` works on Fuchsia.
* `Cargo.toml` (workspace `members`), `winit/Cargo.toml`
  (`winit-fuchsia` as a `cfg(target_os = "fuchsia")` dep, **and** the manifest
  trimmed to a Fuchsia-only backend set — Bazel's `crate_universe` resolves
  every supported triple, so leaving the appkit/x11/wayland/objc2 backends
  declared would drag that whole universe into the vendor),
  `winit/build.rs` (inject the `fuchsia_platform` cfg alias),
  `winit/src/platform_impl/mod.rs`
  (`#[cfg(fuchsia_platform)] pub use winit_fuchsia as platform_impl;`),
  `winit/src/event_loop.rs` (the `fuchsia_platform` arm).
* **De-inherited workspace manifests** so each subcrate resolves standalone:
  `dpi/Cargo.toml`, `winit-core/Cargo.toml`, `winit-orbital/Cargo.toml`.
* `winit-orbital/src/{lib,event_loop,window}.rs`: the Redox backend is stripped
  of its `libredox` dependency, which is not vendored, for the same
  all-triples reason as `winit/Cargo.toml`.

### 5. `libcosmic` + materialized `iced` submodule (`forks/libcosmic/`) — `libcosmic-fuchsia.patch`
* **Upstream:** `pop-os/libcosmic` rev `430f3d48` (**COSMIC Epoch 1.11.0**,
  since S3.0 on 2026-11-02; before that `87ab8179` of 2026-09-15, which the
  records called `c1897c01` / "cosmic-epoch 1.0.13" / "1.1.0") with
  `pop-os/iced` `229186b5` materialized at `iced/`. The submodule pin is the
  authority.
* **Bump by epoch** through the submodule + patch record, as in the
  assessment above.

**libcosmic proper:**
* `src/widget/icon/bundle.rs`: Fuchsia branch reads `/icons/<name>.svg` at
  runtime (the routed dir from the `camellia_icons` package, L1) instead of the
  phf map, and gates the `include!(concat!(env!("OUT_DIR"), ...))` off for
  Fuchsia. **`build.rs` is NOT patched** -- it is identical to upstream and has
  no Fuchsia branch, contrary to what this file claimed until 2026-09-20. The
  hermetic build runs no build script at all; the empty map is reached purely
  through the `OUT_DIR` injection in `cargo-toml.patch`.
* `src/widget/icon/named.rs`: exclude Fuchsia from the `unix` freedesktop-icons
  path so it takes the bundled path above.
* `src/core.rs` **(C1b)**: `Core::set_header_title` also writes `Core::title` on
  Fuchsia, so the one call apps already make flows through to
  `WindowSelf.SetTitle`.
* `src/localize.rs` **(A8 phase 5)**: `rust-embed` only embeds in *release*
  builds, so on Fuchsia (`-Cdebug-assertions=yes`, no such filesystem)
  `load_fallback_language` aborted the process — making **every `fl!` a latent
  panic**. The fallback `en/libcosmic.ftl` is now `include_bytes!`'d behind a
  hand-written three-method `I18nAssets` impl, `cfg(target_os = "fuchsia")`;
  the `RustEmbed` derive is kept for every other target.
* `src/theme/fuchsia.rs` **(new, G3)** and `src/theme/mod.rs`: the
  `camellia.settings` theme source: this subscription is the feed, and both
  the dark and light readers answer with whatever the provider has in force.
  G3a: before its first answer they answer COSMIC's stock dark as a *system*
  theme (`system_or_pending`), so the served one can replace it.
* `src/app/action.rs` **(G3 + C9)**: `Action::CamelliaTheme`,
  `Action::WindowFullscreen`, `Action::WindowDecorated`.
* `src/app/cosmic.rs` **(G3 + C9)**: subscribe to the theme source; paint a
  secondary toplevel's rounded window background, square only when the WM says
  fullscreen. G3a: while the source is installed, the cosmic-config
  subscriptions for `CosmicTk`, the theme and the theme mode are off -- they
  work once an app sets `XDG_CONFIG_HOME`, and their stored defaults (COSMIC's
  dark) replaced the served theme (`documentation/g3a_theme_feed.md`).
* `src/theme/style/iced.rs` **(C9)**: round **all four** corners of the
  container under a secondary window's header bar. On Wayland the compositor
  clips the toplevel, so upstream leaves the top corners square; Fuchsia's
  cannot touch a client's pixels and the square corners bled past the WM ring.
* `src/widget/autosize.rs` **(E4 §14)**: request the measured size on every
  `RedrawRequested` under `cfg(target_os = "fuchsia")` — there is no Wayland
  `RequestResize` event here.
* `src/widget/menu/menu_bar.rs` **(A8 phase 3)**: `MenuBar::update` opens a menu
  without `shell.request_redraw()`. Invisible on Wayland, where the open path
  creates a real popup surface. **Reproduces upstream.**
* `src/widget/dropdown/widget.rs`, `src/widget/dropdown/multi/widget.rs`: the
  same missing `request_redraw` on open/select.
* `Cargo.toml`, `cosmic-config/Cargo.toml`, `cosmic-theme/Cargo.toml`:
  de-inherited workspace manifests; Fuchsia cfgs.

**Vendored `iced/`:**
* `iced/winit/src/lib.rs`: `event_receiver.try_recv()` → `try_next()`; drain an
  `autosize` size request on the redraw that produced it (iced's own drain runs
  only in the `AboutToWait` arm for a window with pending events, so without
  this a request could sit until the next pointer motion).
* `iced/src/lib.rs`: inline, zero-overhead `debug` module replacing the external
  `iced_debug` crate; `iced/src/application.rs`, `iced/src/application/timed.rs`,
  `iced/src/daemon.rs` switch `use iced_debug as debug` to `use crate::debug`.
* `iced/renderer/Cargo.toml`: strip the `iced_wgpu?/...` weak features, which
  drops wgpu/naga.
* `iced/tiny_skia/Cargo.toml`: `default = []`.
* `iced/tiny_skia/src/window/compositor.rs` **(B17 + B10.1)**: call
  `present_with_damage` (nothing ever did — the windowed compositor ended at a
  bare `buffer.present()` on every backend) with damage converted from iced's
  **logical** units; and lay out at the logical width while rasterizing into the
  buffer's **padded** row width, the only place that sees both the viewport and
  the buffer.
* `iced/widget/src/container.rs` **(A8 phase 3)**: `visible_bounds`'s
  `Operation::traverse` called `self.traverse(operate)` — itself,
  unconditionally — so any use of it overflowed the stack. Fixed to
  `operate(self)`. **Reproduces upstream.**
* `iced/runtime/src/window.rs` **(C9)**: `Action::GetDecorated` + the
  `is_decorated(id)` task, so a wrapper can ask at **open** whether a window is
  decorated.
* `iced/futures/Cargo.toml` + `iced/futures/src/backend/native/tokio.rs`
  **(A8 phase 0 / L3)**: restore the tokio dependency and feature (this fork had
  rewired `tokio`/`smol`/`async-std` all to `thread-pool`), and build
  `worker_threads(1).enable_time()` on Fuchsia — `Runtime::new()` is
  `enable_all()`, which builds an epoll-backed IO driver and aborts start-up.
  This is what makes `iced::time::every` exist.
* `iced/accessibility/Cargo.toml` + `iced/Cargo.toml`: gate `accesskit_winit`
  behind the `a11y` feature only, not `winit`.
* `iced/{core,debug,widget,runtime}/Cargo.toml`: de-inherited manifests.
* `iced/.cargo/config.toml`, `.vscode/settings.json`, `.zed/settings.json`:
  removed (editor/lint config, not build input).
* **B31:** `iced/winit/src/lib.rs`'s Fuchsia autosize drain rounds the
  requested logical size **up** before scaling, matching the runtime's
  `round(ceil(logical) * scale)`; rounding disagreed by a pixel at a
  fractional scale and re-requested on every redraw. The clip-mask comment in
  `iced/tiny_skia/src/window/compositor.rs` now says the mask reallocates on
  every frame of a live resize.
* **S6c:** `iced/winit/src/clipboard.rs` hands the clipboard platform the
  event loop's sender (`init_dnd`) on Fuchsia as on Wayland, so
  `window_clipboard`'s Fuchsia platform can deliver drag-and-drop events.
  Starting a drag and registering drop targets already ran on every platform.
* **S6d:** `src/widget/text_input/input.rs`: every drag-and-drop gate
  (`#[cfg(wayland_platform)]` and its negation; 19 lines, each marked
  `Camellia S6d`) also takes `target_os = "fuchsia"`, so a text field is a drag
  source and a drop target. The three Wayland windowing gates
  (`all(wayland_platform, feature = "winit")`, its popup context menu) stay.

### 6. `window_clipboard_cosmic` (`forks/window_clipboard_cosmic/`) — `window-clipboard-fuchsia.patch`
* **Upstream:** `pop-os/window_clipboard` (subcrates `window_clipboard`, `dnd`,
  `mime`)
* `src/lib.rs`, `dnd/src/lib.rs`, `mime/src/platform/mod.rs`: add
  `target_os = "fuchsia"` to the Unix exclusion lists, so `smithay_clipboard` is
  never compiled and Fuchsia selects the no-op stubs.
* `dnd/src/platform/dummy.rs` **(new)**: the no-op DnD stub. **It must never be
  a zero-byte file** — see the first trap above.
* `Cargo.toml`, `dnd/Cargo.toml`, `mime/Cargo.toml`.
* **B36 (2026-11-07):** the clipboard. `src/platform/fuchsia.rs` **(new)**, the
  platform `src/lib.rs` now selects on Fuchsia (no longer the no-op stub): a
  transport-free `ClipboardProvider` whose text and typed calls (`read`,
  `write`, `read_data`, `write_data`, `read_raw`) go to a `Backend` the client
  runtime installs (`window_clipboard::fuchsia::set_backend`, answered over
  `camellia.clipboard` by `winit_fuchsia_runtime/src/clipboard.rs`); no
  backend, no clipboard (as before). Primary selection stays a no-op; DnD
  came later (S6c, S6d below).
  `src/lib.rs` re-exports `fuchsia::{set_backend, Backend, TEXT}`. The tree's
  `Cargo.toml` names `window_clipboard` (iced's git source, tag sctk-0.20) so
  gnaw emits its group for the runtime.

* **S6c (2026-11-07):** drag-and-drop within one window, in
  `src/platform/fuchsia.rs`: the `DndProvider` keeps each window's drop
  targets and the active drag (its types and bytes, taken at start), and
  `dnd_pointer` (the runtime's hook, fed the window's pointer events while a
  drag lasts) makes Enter / Motion / LeaveDestination / SelectedAction /
  Drop / Data and the source's Action / Mime / Dropped / Finished /
  Cancelled, as a Wayland compositor does; the target is the smallest under
  the pointer. `dnd_outcome` says how the last drag ended, for the runtime's
  log. `src/lib.rs` re-exports them.

* **S6d (2026-11-08):** drags across apps, through the window manager
  (s6d_cross_app_dnd.md). `src/platform/fuchsia.rs`: `start_dnd` hands the
  drag to a `DragBackend` the runtime installs (`set_drag_backend`) and, when
  it takes it, stops making events from the window's own pointer; the source's
  end comes back as `drag_ended` (`DragEnd`). Files from an app that installed
  a `FileDropHook` (`set_file_drop_hook`: Files) are a files drag, and a drop
  on another app calls the hook (Open With) instead of moving anything. As a
  target, `target_enter` / `target_motion` / `target_leave` / `target_drop` /
  `target_deliver` turn the window manager's `DragTarget` calls into the
  toolkit's offer events for the window's registered drop targets (matched
  by its `ViewRef` koid from `FuchsiaWindowHandle`); `targets_of` describes
  them for the runtime's log. `src/lib.rs` re-exports them and `DndAction`.

### 7. `atomicwrites_cosmic` (`forks/atomicwrites_cosmic/`) — no patch, **no delta**
* **Upstream:** `jackpot51/rust-atomicwrites`
* As of 2026-09-20 this fork is **byte-identical to upstream**. The earlier
  "self-contained `Cargo.toml` manifest" patch is gone — upstream's manifest
  already resolves — and the only remaining difference was a LICENSE file this
  repo had wrongly overwritten with Fuchsia's BSD notice, since restored to
  upstream's MIT. The directory exists solely so `[patch.crates-io]` can point
  `atomicwrites` at a path inside `rust_crates` and cargo-gnaw can emit a target
  for it.

### 7e. `cosmic_edit` (`forks/cosmic_edit/`) — `cosmic-edit-fuchsia.patch`, GPL-3.0
* **Upstream:** `pop-os/cosmic-edit` tag **epoch-1.11.0** (`4ac1cc8`), the
  same COSMIC epoch as libcosmic and cosmic-files; bump the three together.
* **Not deployed**, as cosmic-files: GN builds it from this directory
  (`//src/camellia/camellia_edit`, `rustc_binary("bin")` with the fork's
  `src/main.rs` as the crate root, sources in `cosmic_edit_sources.gni` from
  `gen_cosmic_edit_sources.sh`). It links `camellia_files:cosmic_files_client`
  (the dialog as a client of the system file chooser, 7a).
* The delta (`s3_file_chooser.md` §4.14): `main.rs` gains a Fuchsia `main`
  (`#[::fuchsia::main]`: the client runtime, then upstream's body, now
  `run`), points `mod git` at the new `src/git_fuchsia.rs` (upstream's types,
  no repository: there is no `git` program), takes `open` from the new
  `src/fuchsia.rs` (`that_detached` fails `Unsupported`), skips
  `fork::daemon` and `env_logger`; `tab.rs` logs a failed save instead of
  trying `pkexec`; `menu.rs` and `key_bind.rs` drop New window (it starts a
  second copy of the executable). `Cargo.toml` records the same for cargo
  (GN does not read it).
* S4: on Fuchsia `main.rs` implements `Application::dbus_activation`:
  `Details::Open` (an Open With document, mounted by the runtime) opens each
  path with the in-app Open's rule (an untouched new tab is replaced),
  without going through `OpenFileResult`, which would drop an open dialog.
* S6b: Open Recent neither records nor keeps a path under `/open/` (an Open
  With document, gone after the run): `fuchsia::reopenable`, used in
  `add_to_recents` and when the state loads; unit-tested in the new
  `camellia_edit_tests`.
* G3a: on Fuchsia `main.rs` implements `Application::system_theme_update` as
  `update_config()`, so the tabs choose their syntax theme again when the
  served theme changes (upstream does it on a cosmic-config subscription).
* Its new tree crates: 7c (cosmic-text's `syntect` + `vi`), 7d
  (cosmic-syntax-theme, grep, two-face, syntect; bstr's `unicode`), and
  `notify` declared for Fuchsia (it was host-only; cosmic-files reaches it
  through `notify-debouncer-full`) and `[gn.package.two-face."0.4.5"]`'s
  `CARGO_PKG_VERSION`, in `cargo-toml.patch`.

S4 (2026-11-06): `infer = "0.16"` is a consumer entry in the Fuchsia section
(`camellia_mime` sniffs a file's type by magic bytes); it was already vendored
and built with its default features for cosmic-files (`recently-used-xbel`),
so the regeneration only added its group.

### 7a. `cosmic_files` (`forks/cosmic_files/`) — `cosmic-files-fuchsia.patch`, GPL-3.0
* **Upstream:** `pop-os/cosmic-files` tag **epoch-1.11.0** (`3cc4b80`), the
  same COSMIC epoch as libcosmic. **Bump the two together**
  (`documentation/s3_0_cosmic_epoch_1_11.md` §3, `s3_file_chooser.md` §5.1).
* **Not deployed.** GPL, so it never enters `//third_party/rust_crates`: GN
  builds it from this directory (`//src/camellia/camellia_files`,
  `rustc_library("cosmic_files")`, sources in `cosmic_files_sources.gni` from
  `gen_cosmic_files_sources.sh`, which must be re-run when a file is added or
  removed). This copy is the live one; `sync-submodules.sh` verifies its
  patch and skips it when deploying.
* `src/fuchsia.rs` **(new)**: the `open` and `uzers` shims, and `run()`, the
  Files app's entry point (upstream's `main` minus `tracing_subscriber`,
  argument parsing and daemonizing); S3.2's names and favourites.
* `src/lib.rs`: `pub mod fuchsia`; `fork::daemon` gated off.
* `src/app.rs`, `src/tab.rs`: `use crate::fuchsia::{open, uzers}` on Fuchsia;
  `app.rs` matches the fork's Fuchsia-only `cosmic::Action::DbusActivation`
  (S2). **S3.2:** one hook in `tab.rs` (`display_name_for_file`:
  Application Data and app names); `fuchsia.rs` also writes
  `user-dirs.dirs` (Music, Pictures, Videos) and adds the Application Data
  favourite. (S3.2a removed S3.2's two other hooks, which hid CF's
  `elements:<id>:0/data` levels: app folders are now named by app id.)
  **S3.2b:** Application Data and the app folders in it are protected
  (`fuchsia::protected`): `app.rs` refuses a file operation at the top of
  `App::operation` (`fuchsia::refused`) and a shortcut or menu message at the
  top of `update` (`fuchsia::guarded`/`refuses`); `menu.rs` greys the
  context menu's and the menu bar's entries (`grey_out`, `grey_out_bar`,
  with an identity `grey_out_bar` off Fuchsia so the menu bar call is one
  edited line).
  **S4:** file associations (`s4_file_associations.md` §4.5). The new
  `src/mime_app/fuchsia.rs` fills `MimeAppCache` from the app library (each
  entry's `mime_types`, a family such as `text/*` cached under itself, the
  user's `default_apps` first and marked); `mime_app.rs` gates `reload` and
  `set_default` to it and to `fuchsia::set_default`, and `get` falls back to
  the family key. `fuchsia.rs` holds the library (`set_library`, replacing
  S3.2's `set_app_names`; a subscription reloads the cache on each new one),
  the hooks `camellia_files` installs (`set_hooks`: Open With, set default),
  and `spawn`, which `spawn_detached.rs` calls on Fuchsia (one line): an
  app's command is `camellia-open-with <app id> %F`, handed to the Open With
  hook with paths relative to `files/`; any other program is `Unsupported`.
  `mime_icon.rs` takes a file's type and parents from `camellia_mime` on
  Fuchsia. `app.rs` adds the library subscription (one line), and in
  `open_file` asks with the Open With dialog when no app declares a type
  (upstream falls back to `xdg-open`). An app declaring no types, or a WM
  verb, is `no_display`: never offered (S2's rule).
  **S4 follow-up (2026-11-07):** `app.rs`'s `NotifyEvents` clears an
  item's preview (`thumbnail_opt = None`) when its contents change (a
  `Data` event, or a new modification time, which is how the polling
  watcher reports a write on Fuchsia); the thumbnail subscription rebuilds
  it. Upstream reloaded only the size and date there (its `//TODO
  item.thumbnail_opt =`), so a file rewritten in place, as cosmic-edit
  saves, kept its old preview. A candidate for upstream.
  `tab.rs` hides the details pane's permission rows (Owner, Group, Other,
  for one item and for a selection) on Fuchsia: two `#[cfg(unix)]` become
  `all(unix, not(target_os = "fuchsia"))`. Fuchsia has no owner, group or
  mode bits; rights belong to each connection.
  It also hides the Accessed line: Fuchsia keeps no access time (it read
  as the epoch, Jan 1, 1970).
  **S3.6:** with `feature = "fuchsia-client"` (declared in `Cargo.toml`, set
  by the second GN build `camellia_files:cosmic_files_client`) `dialog.rs`
  re-exports `Dialog` from the new `src/dialog/client.rs`, a client of the
  system file chooser through libcosmic's `file_chooser` (no window; the
  result comes back through `update`), for apps that embed the dialog
  (cosmic-edit); upstream's `Dialog` and its `impl` are gated off by one
  `cfg` each. Upstream's five `#[cfg(test)]` modules (`app.rs`, `config.rs`,
  `mime_app.rs`, `tab.rs`, `operation/mod.rs`) are gated off on Fuchsia:
  they need `test-log`, not vendored, and a Linux home; the fork's test
  binaries run Camellia's tests only.
  **S3.5:** `dialog.rs` gains `Dialog::set_focused` (an embedder that runs
  one dialog's subscription forwards the window's focus itself, or a dialog
  focused before its subscription ran draws unfocused for good) and
  `DialogSettings::size` (the picker's dialog size instead of 1024x640);
  `config.rs` starts the dialog's details pane closed on Fuchsia; and
  `Dialog::new` gives the dialog's own `Core` no exit on its window
  closing (it used to `iced::exit` the embedding picker).
  **S3.4:** the picker's dialog shows only its request's folders
  (`fuchsia::Place`): `dialog.rs` carries them in `DialogSettings::places`
  (and `Flags`), gives the dialog's tab its roots, builds the sidebar from
  them (`fuchsia::places_nav`) and takes the start folder as given (no
  `canonicalize`); `tab.rs` adds `Tab::roots`, refuses a location outside
  them in `change_location` (`fuchsia::within`, the one place a tab's
  location changes) and stops the path bar at a place, under its label
  (`folder_name`, `fuchsia::place_label`).
  **New Window (2026-11-08):** `app.rs`'s four new-window paths (New
  Window, a folder's and a sidebar place's Open in New Window, the tab's
  command) start a second process upstream, which Fuchsia has none of; on
  Fuchsia they open a new tab at that location instead, until the app host
  can start a second instance.
  **S6d:** `fuchsia.rs` gains `apps_opening(paths)`: the apps that open every
  dragged file's type (the library, as Open With lists them), the drag's
  hint for the window manager.
  **S6b:** `fuchsia.rs` turns Recents back on once (a marker in its state
  dir; builds before S6b saved it off) and seeds an empty
  `recently-used.xbel` in its data home; `dialog.rs` records no picks on
  Fuchsia (the picker's paths are the asking app's). **S6c:** `app.rs`'s
  `rescan_operation_selection` rescans the active tab after an operation on
  Fuchsia (its file watcher polls every 30 s, so a file dragged into a
  folder stayed listed).
  **S6a:** the Trash is the files service's (`camellia.files.Trash`).
  `src/trash_fuchsia.rs` **(new)**: a transport-free `Backend` that
  `camellia_files` installs, mapped onto the `trash` crate's `TrashItem`
  (id `/trash/<id>`, the service's read-only view, so a trashed folder opens
  and a file previews as upstream's paths do), the count that drives the
  sidebar's icon and a rescan subscription. `trash.rs`: the freedesktop
  `TrashExt` impl excludes Fuchsia and a Fuchsia impl calls the new module;
  `is_trash_path` and `original_path_for_trash_child` defer to it.
  `operation/mod.rs`: Delete, Delete permanently, Empty trash and Restore
  call it under `cfg` (a refusal is the operation's error: before, the
  freedesktop backend reported success and moved nothing). `app.rs`: the
  `notify` trash watcher is off on Fuchsia, the count subscription on.
  `lib.rs`: the module.
* `src/mime_icon.rs`: Fuchsia takes upstream's non-unix path (`mime_guess` by
  extension, no shared-mime-info); `is_mime_subclass_of` gets the non-unix
  variant upstream lacks.
* `Cargo.toml`: `open`, `xdg-mime`, `jxl-oxide`, `fork`, `uzers` only off
  Fuchsia; `zip` and `image` without C or encoder codecs; libcosmic without
  `tokio` and `advanced-shaping` (the tree's one libcosmic would switch every
  app's executor and shaping). Informational for cargo users: the GN build
  reads `//third_party/rust_crates/Cargo.toml`'s consumer block instead.
* **Its dependencies in the tree (`cargo-toml.patch`):** a consumer block
  after `cosmic-theme` (ICU on `~2.3` since the F33 uptake -- `~2.2` pulled F33's own ICU back down; `rust-embed` with `debug-embed`, or the
  fallback language is read from a filesystem that is not there; `md5-0_10`
  with `group_name = "md-5-0.10"`, since gnaw cannot derive a group from an
  alias of a hyphenated crate); `num_cpus`, `tar`, `zip` in the Fuchsia
  target section (they were host-only); `zip` gains `aes-crypto`;
  `sha2-0.10`'s group visibility gains `//src/camellia/*`; `[gn.package]`
  sections for the ICU data crates, `compio-driver` (`--cfg=datasync`),
  `compio-fs` and `objc2` 0.6.5; `scoped-tls`'s visibility gains
  compio-runtime (**it carries `non_production_tag`**, see
  `documentation/tech_debt.md`). `apply-vendor-licenses.sh` drops MIT into
  the compio family and synchrony.

### 7b. `compio-driver-0.11.4`, `compio-runtime-0.11.0` — no patch, blessed copy only
* **Upstream:** crates.io, the versions cosmic-files epoch-1.11.0 resolves.
* `impl AsRawFd` for `Driver` (`src/sys/poll/mod.rs`), `Proactor`
  (`src/lib.rs`) and `Runtime` (compio-runtime `src/runtime/mod.rs`) gated
  `not(target_os = "fuchsia")`. Re-apply on a compio bump (three lines).

### 7b2. `recently-used-xbel-1.2.0` — no patch, blessed copy only
* **Upstream:** crates.io, the version cosmic-files epoch-1.11.0 resolves
  (MPL-2.0).
* `src/lib.rs`: `dir()` returns `$XDG_DATA_HOME/recently-used.xbel` when the
  variable is set and absolute, else upstream's `~/.local/share/...`. Every
  other function goes through `dir()`. On Fuchsia cosmic-files' home is the
  user's files; its `XDG_DATA_HOME` is its own `/data/share`. Re-apply on a
  bump (five lines). Regenerating with `fx update-rustc-third-party` on
  2026-11-07 needed `--no-min-publish-age`: crates.io had yanked the locked
  `crypto-bigint` 0.7.5-0.7.8 and the only newer ones were under the
  14-day minimum age; the lock did not move.

### 7c. `cosmic-text-0.19.0` — no patch, blessed copy only
* **Upstream:** crates.io, the version libcosmic epoch-1.11.0 resolves.
* `Cargo.toml` and `Cargo.toml.orig`: the optional `syntect` dependency drops
  its default features (Oniguruma, a C library) for `default-fancy`. cosmic-text
  asks for syntect with default features, so no consumer can turn them off.
  The consumer entry in `cargo-toml.patch` enables `syntect` and `vi` for
  cosmic-edit (S3.6, `s3_file_chooser.md` §4.14); its new crates are syntect,
  fancy-regex 0.16, plist, quick-xml 0.38, yaml-rust, time, modit and
  `cosmic_undo_2` (no licence file in the tarball: MIT from
  `apply-vendor-licenses.sh`; its build script only sets unused
  `RUSTC_IS_*` cfgs, acknowledged by an empty `[gn.package]` section).
  Re-apply on a cosmic-text bump (two lines).

### 7c2. `cryoglyph` — no patch, blessed copy only
* **Upstream:** `iced-rs/cryoglyph` at `e429a025df36ab8145708acb309080ae3deec17a`,
  the rev `pop-os/iced` `229186b5` pins (iced_wgpu's text renderer, a glyphon
  fork; MIT OR Apache-2.0 OR Zlib, all three licence files shipped).
* `Cargo.toml`: `[dev-dependencies]` and `[[bench]]` removed; `benches/`,
  `examples/`, `samples/` not copied. Re-take on an iced bump that moves the rev.
* **W0b, the vendoring run (2026-11-22)** that brought it in added 31 crates
  (wgpu/wgpu-core/wgpu-hal/wgpu-types/naga 28, gpu-allocator 0.28,
  gpu-descriptor 0.3, spirv, lyon, etagere, guillotiere, lru, libloading, ...),
  all reachable only through the `wgpu`, `wgpu-hal` and `iced_wgpu` groups;
  the regenerated BUILD.gn was additions only. Gates met, in order: licences
  (`gpu-descriptor*`, `spirv`, `svg_fmt` added to `apply-vendor-licenses.sh`;
  `hexf-parse`, `lyon*`, `profiling` were already there); build scripts
  (`[gn.package]` sections, see the `Cargo.toml` row); `windows 0.62` features
  on the empty stub (see the `empty/` row; restore `Cargo.lock` before the
  re-run, or the real crate stays locked); `CARGO_MANIFEST_DIR` for wgpu's
  and wgpu-core's `document_features!`. **On a wgpu bump, re-derive the
  `[gn.package.wgpu*]` cfgs from each crate's `build.rs`**: they are the
  whole of "Vulkan on Fuchsia", and a missing one builds a wgpu with no
  backend and no error.

### 7d. `cosmic-syntax-theme` — no patch, blessed copy only
* **Upstream:** `pop-os/cosmic-syntax-theme` at b1e1eb0, the revision
  cosmic-edit epoch-1.11.0 locks.
* `Cargo.toml`: `build = false`, no build-dependencies (handlebars, serde,
  toml). `build.rs` renders `templates/` with `themes/` into `OUT_DIR`; its
  output at this revision is checked in at `compat/cosmic-syntax-theme/`, and
  `[gn.package.cosmic-syntax-theme."0.1.0"]` points `OUT_DIR` there. On a
  bump, regenerate both themes with `cargo build` of the new revision.
* With it (S3.6, cosmic-edit's direct dependencies): `grep` 0.3 (project
  search), `two-face` 0.4 (`syntect-default-fancy`), `syntect` 5.3
  (`default-fancy`). `grep-cli`, `grep-regex` and `grep-printer` take
  `bstr`'s default features, so `[gn.package.bstr."1.13.1"]` reviews
  `default` and `unicode` too (segmentation over regex-automata DFAs; read
  locally, see the comment there).

### 8. Full re-vendoring workflow after bumping any fork

```bash
cd "$FUCHSIA_DIR"

# 1. Regenerate the patches for whatever you changed, then prove both records
#    of every fork still agree (see "Regenerating the fork patches").
src/camellia/third_party_patches/sync-submodules.sh --verify-only

# 2. Deploy forks/ to the live tree, restore the compat shims, apply the
#    licence additions and re-vendor (Bazel splicer + cargo-gnaw).
src/camellia/third_party_patches/sync-submodules.sh

# 3. Refresh the GN build plan and verify.
fx set workbench_eng.x64 --balanced \
  --with //src/camellia \
  --args=rust_cap_lints='"warn"' --cargo-toml-gen

fx build //src/camellia //build/images/updates
```

`fx build //src/camellia` alone builds the packages but skips the
repository-publish action, so the device keeps resolving the previous build —
always include `//build/images/updates`.
