# BR5 — Camellia Browser on the GPU, beside the CPU build

Status: **done** (2026-12-05; close-out §6). Follows BR1-BR3.

Operator decisions (2026-12-05):

- The browser is a demonstration, and says so: the launcher shows
  **"Demo: Camellia Browser"**.
- A second package of the same browser, **"Demo: Camellia Browser (GPU)"**,
  as the Gallery and the multi-window app ship twice (W5), so the CPU and
  GPU paths can be compared side by side on the NUC (H0).
- The GPU build asks the engine for Vulkan **always**, with no check for a
  hardware GPU (unlike libcosmic's cpu+gpu, which skips software
  rasterisers): on FEMU that is SwiftShader.
- The second app id is added to the security policy's executable-memory
  allowlist.

## 1. What "GPU" means for the browser

Two things draw: the toolbar (libcosmic, our runtime) and the page
(Chromium, its own buffers in its own Flatland view, BR1 §10).

| | `camellia_browser` (cpu) | `camellia_browser_gpu` (cpu+gpu) |
|---|---|---|
| app id | `org.camelliadesktop.Browser` | `org.camelliadesktop.BrowserGpu` |
| launcher name | Demo: Camellia Browser | Demo: Camellia Browser (GPU) |
| toolbar | tiny-skia | wgpu on a hardware GPU, else tiny-skia (W5 policy) |
| page | software (no `VULKAN` flag) | `ContextFeatureFlags::VULKAN` when the loader is routed |
| app.ron `render` | none | `"cpu+gpu"` (routes the Vulkan loader, W3a) |
| Inspect `browser/vulkan` | `off (cpu build)` | `on`, or `off (no Vulkan loader)` |

The page flag needs the loader in the browser's `/svc`, which it hands to
the engine whole (BR1 §4): the GPU manifest includes WebEngine's
`context_provider_create_with_vulkan.shard.cml` (the Vulkan client shard),
and the app host routes the loader for `render`. Started by URL with no
grants there is no loader, and the browser leaves the flag off rather than
ask the engine for what is not there (logged and in Inspect).

Hardware video decode (`HARDWARE_VIDEO_DECODER`) is a separate flag and
not part of this task.

## 2. Build

`camellia_browser/BUILD.gn` is a template instantiated twice, as the
Gallery's: each a `camellia_cosmic_stack` of its backend, its own binary
(the `cpu_gpu` Rust feature selects the flag), component and package. The
manifest's body is `meta/camellia_browser.shard.cml`; the two components
add only their program (and the GPU one the Vulkan shard). Both declare the
same configuration, so one structured-config library reads either. Unit
tests run on the cpu build.

Each app id is its own app: its own storage (so its own web profile),
permissions in Settings > Apps, and window. Both can run at once.

## 3. Security

- `component-policy-browser.patch`: `fuchsia.kernel.VmexResource` for
  `...elements:org.camelliadesktop.BrowserGpu` too. Still offered only with
  that app's `web.content` grant.
- The Vulkan loader is what any `render` app gets (W3a).

## 4. Fixed with it: the address bar's menu items did nothing

Reported 2026-12-05: Cut, Copy, Paste and Select All closed the menu and
did nothing. libcosmic runs a menu item on the button's **release**. The
press, over the page, stayed with the window (the page was covered, BR2);
the press uncovered the page, and the runtime's pointer router sent the
**release** to whatever was under the pointer -- the page. The router now
keeps the release of a press the window took with the window
(`applet_input.rs`, unit-tested); the next sample is routed by position.
BR2's scenario checked only that the click did not reach the page; it now
checks the item's effect (Inspect `browser/address_chars`, the field's
length, never its text).

Found while testing the fix: the browser's manifest never used
`camellia.clipboard.Clipboard`, so Cut and Copy reached no clipboard and
Paste was always greyed out. It does now (optional, as for every app). The
browser also stops handing Camellia's own protocols (`camellia.*`: window,
clipboard, theme) to the engine, which uses none of them.

## 5. Test plan

- `fx test winit_fuchsia_runtime_tests`: the release rule.
- T3 `browser`: Cut from the address bar's menu empties the field, Paste
  restores it; `browser/vulkan` is `off (cpu build)`.
- T3 `browser_gpu` (`gpu = true`, opt-in: SwiftShader can abort FEMU when a
  Vulkan client tears down): launched from the launcher, `browser/vulkan`
  is `on` and a page loads.
- NUC (H0): the two side by side.

## 6. Close-out (2026-12-05)

- **The menu works**: on FEMU, Cut from the address bar's menu (over the
  page) empties the field and Paste puts back what it took; `browser`
  (73 steps) checks both through `browser/address_chars`. A long `data:`
  address is shown as its first 64 characters and an ellipsis, so that is
  what Cut takes. Inspect is now published from `view()`: `update()`
  returned early from most arms, which left `address_chars` (and before it
  `notice`) stale.
- **The GPU build on FEMU** (`browser_gpu`, opt-in): `browser/vulkan` is
  `on`; a page has WebGL (`getContext('webgl')`), which the cpu build has
  not; a page drawn with Vulkan shows on screen (checked by a capture). The
  toolbar falls back to tiny-skia there, as designed (SwiftShader is not
  hardware: `W5: rendering with tiny-skia`). The emulator survived the
  teardown.
- **Speed is not measured**: SwiftShader on FEMU says nothing about the
  GPU. The comparison is the NUC's (H0).
