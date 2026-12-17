# Camellia roadmap — libcosmic runtime and rendering backends

Open work on the client side: the `winit_fuchsia_runtime` /
`softbuffer_cosmic` / `iced_fuchsia` present pipeline (Epic B client tasks),
**Epic W** (the `wgpu` GPU port) and **Epic N** (internationalisation).
Compositor and shell work is in [ROADMAP_WM.md](ROADMAP_WM.md); completed
tasks are indexed in [ROADMAP.md](ROADMAP.md); app porting is in
[LIBCOSMIC_APPS_PLAN.md](LIBCOSMIC_APPS_PLAN.md).

## The two client stacks

| | toolkit | runtime | softbuffer fork | iced backend |
|---|---|---|---|---|
| **libcosmic path** (the product) | libcosmic | `winit_fuchsia_runtime` | `forks/softbuffer_cosmic` | libcosmic's **forked** iced (`forks/libcosmic/iced`) |
| **iced-0.14 path** (bring-up + B8 fixture) | iced 0.14 | `iced_fuchsia` | `forks/softbuffer` | the **vendored** `iced_tiny_skia` |

Tasks mean the libcosmic path unless stated. The asymmetry is a fork
boundary: the libcosmic path's iced is ours to edit, the iced-0.14 path's is
stock. So `hello_world_app` still repaints in full (damage needs an
`iced_tiny_skia` fork); port it only if a product app ever lands there.

## The CPU path today

```
libcosmic / iced app   (iced_tiny_skia damage diff; re-rasterizes only damage)
        │  softbuffer PresentFn (forks hold no FIDL)
        ▼
winit_fuchsia_runtime  (3-buffer sysmem pool, credit-gated vsync-paced presents,
                        zero-copy at every width, grow-only envelope, parking)
        │  sysmem2 VMOs / Flatland images
        ▼
Flatland               (OnNextFrameBegin credits, SampleRegion/DestinationSize)
```

Done work (B9-B36 client tasks) is in ROADMAP.md. A full 4K BGRA repaint is ~33 MB; B17 (damage) and B10.1
(zero-copy) are what make 4K @ 60 on the CPU plausible, and H0 on the NUC is
where that is measured.

## Epic B (client) — open

### B14 — Sysmem coherency + cache clean (ARM/VIM3 gate)

Implemented and wired: `camellia_coherency` cleans (`op_range(CACHE_CLEAN)`)
only for ARM + RAM domain, after the last CPU write and before present, in
both runtimes and all WM writers; on x64 it is compiled out. FEMU negotiates
CPU domain everywhere. **Open:** the VIM3 leg — the ARM audit rows, a negative
control, the cost at VIM3 resolution. Gates the VIM3 leg of H0, not the NUC.
**Acceptance:** artifact-free rendering on VIM3; the chosen domain and who
pays coherency documented. `documentation/b14_cache_coherency.md`.

### B13 — Scheduler roles for render/present threads

Use `fuchsia.scheduler.RoleManager` (`ProfileProvider` does not exist); the
role → deadline/affinity mapping is **product configuration**, so this
includes a session/product-config leg. Survey roles shipped in
`workbench_eng` before naming any. **Depends:** measurements showing
frame-time variance is scheduler-shaped. **Acceptance:** measured variance and
missed vsyncs drop under load vs default priority.
`documentation/b13_scheduler_roles.md`.

### B16b — Single-executor spike

Moving the Flatland loop onto the main thread is not drop-in: winit's
`run_app` blocks, and one executor per `#[fuchsia::main]` thread is a known
constraint, so this means a pump-style loop restructure. Buys latency and
simplicity, not correctness. **Acceptance:** a spike verdict with measured
input-to-present deltas (B7 `frame` trace flow); adopt only if it pays.
`documentation/b16b_single_executor_spike.md`.

### B24 — Pointer protocol V2 in the client runtimes

The client half of **H9** (ROADMAP_WM.md has the analysis: mouse yes, touch
no). Bind sites: `winit_fuchsia_runtime/src/flatland.rs`,
`iced_fuchsia/src/event_loop.rs`. Weaker case than the WM's: client samples
already crossed the WM's latency; the per-window pump cost is a hypothesis.
**Depends:** H9 adopted and measured. **Acceptance:** a multi-window
input-latency A/B against the H9 baseline, or a recorded decision not to.
Touch stays V1.

### Parked / rejected (do not relitigate)

- **B15 — raw-pointer row copy**: moot since B10.1 (the copy path is reachable
  only for a non-pixel stride, never observed).
- **B10.3 — `unsquashable(false)`**: small A/B under continuous repaint;
  pick the better default.
- **B20 — `rayon` band rasterization**: needs forking the renderer's hot loop.
  Revisit only if H0 shows raster-bound frames at 4K after B17 + B10.1.
- **B21 — client glyph atlas**: rejected; cosmic-text already caches glyph
  masks and iced caches shaped buffers.
- **B22 — dynamic resolution during drags**: redundant with A1 + D3; would
  need a velocity protocol for marginal benefit.

## Epic W — `wgpu` on Fuchsia (GPU port)

Additive, never a prerequisite: the CPU path already gives macOS-grade motion;
wgpu buys per-pixel shaders, 4K headroom and, one day, blur.

**Tenets (held through W0-W5):** apps never know the backend; **no forks of
wgpu/wgpu-hal** -- the Fuchsia specifics live in `wgpu_fuchsia` and a small
FIDL-free hook in the iced_wgpu fork; zero-copy into sysmem images shared
with Flatland; **one present loop** for both backends; the Vulkan loader
reaches an app only by declaration.

**Done: W0-W5** (ROADMAP.md, Epic W). Every libcosmic app
picks `cpu`, `cpu+gpu` or `gpu` at compile time; Files, the Text Editor,
Settings, the Store and the file chooser are cpu+gpu and use a **hardware**
GPU when there is one (FEMU's SwiftShader and today's NUC lavapipe are
skipped; FEMU on an Intel host's GPU, H0d, is used). **Design:** [`documentation/w0_w3a_wgpu_backend.md`](documentation/w0_w3a_wgpu_backend.md).

### Open: the NUC

Nothing in Camellia waits on these; the app side switches itself on when a
hardware driver appears. The order is set by what decides W6's worth:

1. **H0 first** (ROADMAP_WM.md): the NUC at 4K with tiny-skia apps --
   idle, drag, typing, N windows -- **and which path Scenic composites on**
   (display planes, or its Vulkan renderer on lavapipe, i.e. the CPU). If
   Scenic falls back to lavapipe at 4K, an Intel driver accelerates the
   whole desktop, not only GPU apps, and W6 becomes the next big
   investment; if CPU raster and plane composition hold, W6 can wait.
2. **W6v -- VIM3 leg (optional, cheap).** The VIM3 board has an in-tree
   Mali Vulkan ICD (`src/graphics/drivers/arm-mali/icd`): run
   `camellia_vk_probe`, `wgpu_fuchsia_device_tests` and the `gpu` stage
   there, to prove the GPU path on real silicon before any driver work.
3. **W6a -- scoping spike (about a week), before committing to W6.**
   `msd-intel-gen`'s own tests on the NUC (Gen 12 lists one device id,
   0x9A49, and nothing in the tree exercises it for 3D); recover Fuchsia's
   old `anv_magma` backend from Mesa's history and judge how much of it maps
   onto Mesa 25.3's kernel-interface layer (`anv_kmd_backend`); the
   Fuchsia extensions it must carry (`VK_FUCHSIA_buffer_collection`,
   external memory and semaphores). Output: an estimate and a go/no-go.
4. **W6 -- the Intel Vulkan driver and the NUC leg.** Port ANV's kernel
   interface to Magma on current Mesa, package `libvulkan_intel_gen` (the
   URL `msd-intel-gen` advertises), enable `allow_magma` for the product,
   then on the NUC, hardware-accelerated: `camellia_vk_probe`,
   `wgpu_fuchsia_device_tests`, the `gpu` stage under the validation layer,
   and the measurements W5 deferred (CPU vs GPU per app at 4K: frame time,
   CPU per frame, memory, start-up). Sized in weeks; a Mesa roll costs a
   rebase thereafter.

### Deferred

- **GPU access for third-party apps** (operator decision): `render` is a
  declaration with no consent today; decide when third-party apps arrive
  whether Store-installed apps must be granted it as a permission (the GPU
  driver is attack surface).
- **GPU loss mid-session** (operator decision): a lost device tears the
  window down (B27); no switch to tiny-skia at run time.
- **naga's SPIR-V and the validation layer**: `VUID-StandaloneSpirv-None-10684`
  at shader creation (naga 28 omits layout decorations a newer rule asks
  for); upstream; re-check on real hardware in W6.
- **Blur (ROADMAP_WM.md H3)**: wgpu is now in the apps, but Flatland has no
  blur, so window blur needs the WM to composite (part of) the scene on the
  GPU itself -- a design of its own, after W6.

## Epic N — Internationalisation

The setting itself is ROADMAP_WM.md **G8**; this epic makes every libcosmic
app, shell fleet included, follow it. libcosmic localises with Fluent through
`i18n-embed` + `fl!`; the needed crates (`fluent-*`, `i18n-embed*`,
`unic-langid`, `sys-locale`, `icu_*` 2.2 core) are vendored. Three gaps:
nothing tells libcosmic the locale (`sys-locale` has no Fuchsia backend, though
`fuchsia.intl.PropertyProvider` is routed to `#elements`); only the English
fallback is embedded (`I18nAssets` impl, since `rust-embed` embeds only in
release); Camellia's own apps hard-code English.

- **N0 — Spike + design.** Translations compiled in vs `/pkg/data/i18n/`;
  locale source; formatting approach; first non-English locale (Greek is the
  candidate — confirm with the operator); an **`en-XA` pseudo-locale**. RTL is
  a v1 non-goal.
- **N1 — Fuchsia language requester**: read the ordered locale list on the
  FIDL worker before first layout, inject it into libcosmic's `localize`
  (small `cfg(fuchsia)` fork edit), watch for changes and redraw.
  **Depends:** N0, G8. **Acceptance:** libcosmic's own strings follow a live
  change.
- **N2 — Translation assets**: N0's choice for libcosmic's `.ftl` files and
  each Camellia app's `i18n/`; one GN helper. **Acceptance:** `en-XA` and Greek
  strings from an app's own catalogue.
- **N3 — Localise the shell fleet and Settings** (including G6a display names
  and schema labels); new apps start localised; a B8 scenario per shell
  surface under `en-XA`. **Acceptance:** no English string remains under
  `en-XA`; goldens pass.
- **N4 — Locale-aware dates, times, numbers**: one formatter across clock,
  notifications and Settings — vendor `icu_datetime`/`icu_decimal` or keep a
  small table for shipped locales; honour G8's 12/24 h.
- **N5 — Script coverage check** per shipped locale in the default family
  (Plex Sans, its companions, then Noto); measure the ink
  (`documentation/k6_plex_identity.md` §1.1-1.2). Plex Mono has no Greek.
