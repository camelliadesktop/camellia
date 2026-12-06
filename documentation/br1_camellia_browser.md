# BR1 — Camellia Browser

Status: **done** (2026-12-04; close-out §8). Later: the page under the
window (BR2), badge and profile (BR3), the demo name and a GPU build with
Vulkan pages (BR5, which supersedes this doc's GPU non-goal and §10's GPU
row for that build), review fixes (BR6, `br_backlog.md`). Follows BR0
(`br0_web_engine_v8_oom.md`), which found why the web view's renderer died
(the security policy refused it `fuchsia.kernel.VmexResource`) and proved
the fix on eng.

Operator decisions (2026-12-04):
- **Name**: Camellia Browser, app id `org.camelliadesktop.Browser`,
  package and directory `camellia_browser`. The web view demo is gone.
- **Search**: text in the address bar that is not an address is searched
  with Google by default; the search URL is configurable (structured
  config; no Settings page yet).
- **Consent like network access**: a P7 permission, granted with the image,
  revocable in Settings > Apps; no launch-time prompt.
- **The image includes it**: `web_engine` ships in the standalone image, so
  the NUC and a release image have a browser.

## 1. Goals and non-goals

Goals:
1. A small browser: an address bar, back, forward, reload / stop, the page
   below, the page's title as the window's title, a loading state.
2. Typing an address loads it (`example.com` gets `https://`); typing
   anything else searches (`search_url`, default
   `https://www.google.com/search?q=%s`).
3. **The page is usable**: clicks, scrolling and typing reach it; the
   address bar and the page share the keyboard (whichever was last clicked,
   `Ctrl+L` / `F6` to the address bar).
4. **The page is opaque**: drawn over the browser's own background, never
   over the desktop.
5. The web engine's executable memory (V8) and the browser's input
   injection are a **P7 permission**, `web.content`, routed by dynamic offer
   to the app that declares it and is granted it, and gated by the security
   policy for this one app id on every build type.
6. `web_engine` is in the standalone image (base, §6); the browser works
   with no package server.

Non-goals (now): tabs, history and bookmarks, downloads, a Settings page for
the search engine, GPU web content (`ContextFeatureFlags::VULKAN`; H0 on the
NUC decides), an on-screen keyboard, IME, file uploads, popups opened by
pages (`window.open`).

## 2. Where it lives

```
camellia_browser (an app in #elements, libcosmic)
  window (one Flatland view, the runtime's)
    toolbar: iced (address bar, buttons)          <- WM injects pointer, keys
    page slot: an opaque iced container
      child viewport "page" (runtime)             <- the app re-injects pointer
        Chromium Frame's view (web_instance)      <- keys via the app's Keyboard
  fuchsia.web.ContextProvider (core/context_provider)
    Context(service_directory = the app's own, served by the app)
      Frame: NavigationController, NavigationEventListener
```

- **The page is a child viewport** of the browser's window
  (`winit_fuchsia_runtime::shell::embed_child_viewport`, Play's video path),
  placed at the page slot's bounds on every layout change.
- **Pointer** (`winit_fuchsia_runtime`, new: an *interactive* child
  viewport). The WM injects into the browser's view with
  `EXCLUSIVE_TARGET`, so nothing reaches the page unless the browser passes
  it on: the runtime's A8 §24 applet path (`applet_input::Router`,
  `register_injector`, `route_mouse`) generalised to a child viewport. The
  page's `ViewRef` comes from its `ChildViewWatcher`; the injector's context
  is the window's own `ViewRef`; its rectangle is the placed one. A press
  that lands in the page is reported to the app (`ShellEvent`), which gives
  the page the keyboard.
- **Keyboard** (the app, plus a runtime hook). The WM serves
  `fuchsia.ui.input3.Keyboard` and sends keys to the listener registered for
  the focused *window's* view; Chromium's view is a child, so it would
  never get any. The browser serves the web context's service directory
  itself (it already must: it is how the context's capabilities are
  chosen), so it serves `fuchsia.ui.input3.Keyboard` there too and holds
  Chromium's `KeyboardListener`. The runtime gains `keys::set_sink`: while
  the page has the keyboard, the window's raw `input3` events go to the sink
  (the browser forwards them to Chromium) instead of the toolkit, except the
  browser's own shortcuts. The context sets
  `ContextFeatureFlags::KEYBOARD` (BR0's web view never did, so it never
  received a key).
- **The service directory** replaces the hand-written proxy with a
  `ServiceFs`: every protocol in the app's `/svc` is forwarded by name,
  except `fuchsia.ui.input3.Keyboard`, served by the app.
- **Opaque page**: the page slot is an iced container with an opaque
  background (white, as a page assumes) under the child viewport; Chromium
  composites `SrcOver`, so a page area it leaves transparent shows white,
  not the wallpaper. `fuchsia.web` has no page-background setting.
- **Pure logic** (unit-tested off device): `address.rs` (address-bar text to
  a URL or a search, the display form of a URL), the runtime's routing
  (already tested in `applet_input.rs`).

## 3. Protocols

No new protocol and no new method. Platform APIs used, confirmed against
`sdk/fidl/fuchsia.web` (F33): `ContextProvider.Create`,
`CreateContextParams{service_directory, features}`,
`ContextFeatureFlags::{NETWORK, AUDIO, KEYBOARD}`, `Context.CreateFrame`,
`Frame.{GetNavigationController, CreateView2, SetNavigationEventListener2,
SetContentAreaSettings}`, `NavigationController.{LoadUrl, GoBack, GoForward,
Reload, Stop}`, `NavigationEventListener.OnNavigationStateChanged`
(`url`, `title`, `can_go_back`, `can_go_forward`, `is_main_document_loaded`,
`page_type`); `fuchsia.ui.input3.{Keyboard.AddListener,
KeyboardListener.OnKeyEvent}`; `fuchsia.ui.pointerinjector.Registry`.

## 4. Security

| Capability | To | How |
|---|---|---|
| `fuchsia.web.ContextProvider` (+ `process.Launcher`, `buildinfo.Provider`, `device.NameProvider`, `memorypressure.Provider`, `scheduler.RoleManager`) | the browser | **`web.content` grant** (BR8: moved out of static `#elements` offers into dynamic offers alongside `VmexResource` and pointer injection) |
| `fuchsia.kernel.VmexResource` | the browser | **`web.content` grant** (dynamic offer); no longer a static offer to `#elements`; policy: this moniker only, in `component_manager_policy_base.json5` (every build type) |
| `fuchsia.ui.pointerinjector.Registry` | the browser | **`web.content` grant**; it can inject only into views below its own (`context` must be an ancestor of `target`, and it holds only its own `ViewRef`) |
| network (`network` permission) | the browser | P7, unchanged |
| the Vulkan loader | none here; BR5's GPU build | the web view's `render: "cpu+gpu"` and Vulkan shard are dropped (non-goal); BR5 adds them to the GPU build |

- `web.content` ("Show web pages and run their code") is granted with
  the image (P7: image apps keep what their image version declares) and
  revocable in Settings > Apps. Note (BR8): this consent also covers the
  WebEngine platform dependencies (`ContextProvider`, `process.Launcher`,
  `device.NameProvider`, `buildinfo.Provider`, `memorypressure.Provider`,
  `scheduler.RoleManager`) needed to start a web context. Revoked, the page
  shows the browser's own message instead of loading (the context is not
  created).
- The policy line names
  `/core/session-manager/session:session/user:session/elements:org.camelliadesktop.Browser`.
  An app that is not the browser and declares `web.content` gets the offer
  but the policy refuses VmexResource, so it gains no executable memory.
  The store's one-id-one-package rule keeps the id honest.
- The engine's other services (fonts, sysmem, Flatland, audio, network)
  reach it only through the browser's own namespace: the browser's grants
  bound the page.
  BR6 (#5): only the protocols WebEngine's shards name are forwarded
  (`engine::ENGINE_PROTOCOLS`), never the pointer injector, the window or
  the clipboard.
- **Accepted risk (2026-12-05, backlog #13).** The policy allows
  executable memory by app id (the element's moniker), not by package: it
  holds because ids are unique in the library (the store refuses a second
  package with an id) and `ffx session add` grants nothing, so an element
  named after the browser but started by URL is offered no VmexResource.
  The capability reaches the browser's own process (libcosmic, the
  toolbar), not only the engine, and the start-up check
  (`executable_memory_allowed`) obtains the resource once and drops it.
  WebEngine takes its services only from the app's service directory, so
  there is no narrower route; the browser itself never maps executable
  memory.

## 5. Performance

- No allocation per frame in the browser: iced redraws the toolbar on
  change; the page is composited by Scenic.
- Pointer samples over the page cost one `Inject` each (serialised, A8
  §24.2); keys one `OnKeyEvent` each.
- Placement is sent only when the page slot's bounds change.
- `web_engine` adds ~150 MB to the image (66 MB compressed).

## 6. Image

- `//src/chromium:web_engine_pkg` joins **`camellia_base_packages`**
  (`base_packages.gni`), not cache: it is a system component core starts by
  its absolute `fuchsia-pkg://fuchsia.com/web_engine` URL (the platform's
  `web_context_provider.core_shard.cml`), which is CLAUDE.md's rule for
  base, base imposes `fuchsia.com`, and an unpinned cache package's
  resolution with no package server is not something to depend on. Its
  visibility allows `//products/*` and its own group; Camellia adds
  `//local/*` (blessed: `chromium-web-engine-visibility.patch`).
- `context_provider`'s core shards are already in `camellia_standalone`;
  the `camellia_web_view` override is removed.

## 7. Test plan

- Units: `address.rs` (address vs search, schemes, IPv4, `localhost`,
  whitespace, escaping); `permissions.rs` (`web.content` grants exactly
  VmexResource and the injector registry); the runtime's routing for a child
  viewport.
- T3 `browser` (offline, `data:` URLs, no network): launch through the
  launcher; type an address into the address bar; the page's title shows
  (`browser/title`), which also proves V8 runs (the title is set by a
  script); click the page (pointer re-injection; the page takes the
  keyboard); click a text field, wait on its focus, type into it (key
  forwarding); `Ctrl+L` returns the keyboard to the address bar.
- T3 `browser_revoked`: `web.content` denied, the browser says so.
- FEMU: bbc.com and a Google search render, scroll, and take typing;
  revoking `web.content` shows the message; the standalone image without
  `fx serve` launches the browser.

## 8. Close-out (2026-12-04)

Built as designed (§2-§6). On FEMU (`camellia_emu_large`, KVM), with no
package server: the browser launches from the image, loads Google, searches
from the address bar ("fuchsia operating system" renders Google's results),
and loads typed addresses; the page is opaque; clicks and typing reach it.

What it took beyond the design:

- **A re-injected mouse must be declared as the real one.** The first click
  on a page aborted Chromium's browser process
  (`ui::PointerEventsHandler::OnMouseSourceWatchResult`,
  `bad_optional_access`): the runtime's applet injector declared no
  `buttons`, which the runtime's own decoder never needed. The runtime now
  records the mouse's `MouseDeviceInfo` from its own stream and declares its
  buttons (in priority order) and ranges; an interactive child viewport
  registers its injector once the mouse is known (signalled as
  `input/child_injectors_total`), so the first press after launch can stay
  with the window.
- **Modifiers go to both sides.** With the page holding the keyboard, a Ctrl
  given only to the page left the toolbar's tracker seeing a bare `L`: the
  key sink now forwards modifier keys and leaves them to the toolbar too,
  and tracks Ctrl itself (an event's `modifiers` field is not always set on
  the way here).
- **Chromium takes typed text only after a click in the page.** Its view
  never holds Scenic focus (the WM keeps it on its root, A15), and Chromium
  activates its window on a pointer press, so `autofocus` and typing straight
  after Enter type nothing, though the keys reach its listener (counted).
  The scenario clicks the field first and waits on the field's own `focus`
  (keys go straight to the page's listener, the click through Scenic, so a
  scripted key can overtake it). A fix needs the WM to let an app's embedded
  view hold focus: a follow-up, not this task's.
- **A component that hands its `/svc` to another files that one's logs and
  Inspect under its own moniker.** Chromium's tree appears under the
  browser's moniker, in either order; the harness's `tree_of` took the first
  and read the wrong one half the time. It now merges every tree of a
  moniker (`waits.merge_roots`, host-tested).
- `libcosmic`'s header shows the header title, not the window title: both
  are set to the page's.
- The panel matches `ShellEvent` exhaustively and gained an arm for the new
  variant.

Measured: T3 `browser` (33 steps) and `browser_revoked` pass three runs in a
row; `grants` unchanged; the full suite is in §11.

Follow-ups: the page holding Scenic focus (above); held keys across a sink
change (`key_sink.rs`, NUC); tabs, history, downloads, `window.open`; GPU web
content on the NUC (H0); Settings for the search engine; the Text Editor's
links (LIBCOSMIC_APPS_PLAN) can now open in the browser once it takes a URL
at launch.

## 9. HiDPI: the page at the desktop scale (2026-12-04)

Camellia's scale is G1's: the operator's `scale.factor` (packaged 1.35) is
the only scale that shows. Scenic's `device_pixel_ratio` is one global
value from the display (1.0 on `workbench_eng.x64`), which the WM cancels
with `SetScale(1/dpr)` on its root, and every Camellia client applies the
desktop scale itself (`WatchScale`). Chromium knows only Scenic's, so the
page rendered at 1.0 beside a toolbar at 1.35.

`fuchsia.web` has the knob: `Frame.SetContentAreaSettings { page_scale }`,
which multiplies into the page's `window.devicePixelRatio` (frame.fidl). The
browser sets `page_scale` to the desktop scale (`engine::page_scale`:
clamped to 0.5-4, nonsense is 1.0), once the window is laid out and the
runtime has the scale (`WatchScale` answers at the window's creation).
Effects:

- The page lays out as large as the toolbar and renders at the display's
  resolution: text is sharp, not upscaled. `devicePixelRatio` is 1.35, so
  sites choose their high-resolution images.
- On a display whose Scenic ratio `d` is not 1 (the NUC's 4K panel may
  report 2; H0 measures it), Chromium renders `d` times larger and the WM's
  root scales it back by `1/d`: the page still *looks* `page_scale` times
  larger, at `d²` the pixels. Correct, and a cost to measure on H0, not a
  reason to fold `d` into `page_scale`.
- Not scaled by `page_scale` (frame.fidl): Chromium's native scrollbars;
  the cursor is the WM's anyway. A scale change applies at the browser's
  next start, as for every Camellia app (`scale.factor` is not live).

Measured on FEMU at the packaged 1.35: the runtime's `WatchScale` answers
1.35 and the browser sends `page_scale` 1.35 (`browser/page_scale`).
Google, at the same window size as before, is drawn 1.35 times larger (its
search box ~687 to ~928 px wide), sharp, matching the toolbar. **A `data:`
page is not zoomed** (`devicePixelRatio` 1, `innerWidth` the slot's width):
Chromium keeps zoom per host and a `data:` URL's origin is opaque. Harmless
(no one browses `data:` pages), and the reason the scenario's check below
proves no double scaling rather than the zoom itself.

Tests: `engine::tests::the_page_is_zoomed_by_the_desktop_scale`; T3
`browser` checks `browser/page_scale` and that a page's `devicePixelRatio`
is 1 at the harness's 1.0 (no double scaling).

Scenic's own ratio, for the record (`scene_manager`, F33): `top.rs` reads
`display_pixel_density` and `viewing_distance` (assembly's
`platform.ui.*`; workbench sets neither), and `DisplayMetrics`
(`display_metrics.rs`) guesses both from the resolution when absent, then
sizes a "pip" to a 0.0255-degree visual angle at that distance;
`scene_manager.rs:568` hands the result to `FlatlandDisplay
.SetDevicePixelRatio`. 1920x1080 gives exactly 1.0 (FEMU's boot log:
`Device Pixel Ratio: 1x1`); 3840x2160 gives **2.0** (the NUC's 4K panel,
guessed a Pixelbook Go 4K at "near"). The ratio depends only on density and
distance, so `display_pixel_density = "4.1725"` with `viewing_distance =
"near"` pins 1.0 on any display. **Done** (G1 §14, 2026-12-04): measured
1x1 on FEMU at 1920x1080 and at 3840x2160.

Confirmed on a real host (served from the host to FEMU, §10): the page
reports `devicePixelRatio` 1.35 and `innerWidth` 1093 in a 1476-pixel slot.

## 10. What the engine can do: GPU and media (measured 2026-12-04)

A probe page served from the host (FEMU's user-mode network reaches the
host's loopback as 10.0.2.2) asked the engine and played one of Chromium's
own test clips per codec (`prebuilt/test_data/media/third_party/
chromium_media_test_data`), muted:

| | Result |
|---|---|
| **GPU** | **None: CPU only.** `getContext('webgl')` is null (no WebGL, no WebGL2). The context does not set `ContextFeatureFlags::VULKAN` and the browser has no Vulkan loader (§4), so Chromium rasterizes and composites in software. |
| VP8 video (1280x720) | plays (time advances, frames drawn) |
| VP9 video | plays |
| AV1 video | claimed (`canPlayType` "probably") but **fails to decode**: `PIPELINE_ERROR_DECODE: dav1d_send_data() failed with error -22`. Not yet investigated (the clip, or dav1d on FEMU's CPU). |
| H.264, HEVC video; AAC audio | **not supported**: `canPlayType` "no", the MP4 fails `DEMUXER_ERROR_NO_SUPPORTED_STREAMS`. This WebEngine build carries no proprietary codecs. |
| MP3, FLAC, Opus audio | play |
| Media Source Extensions | VP8, VP9, AV1, MP3, Opus yes; FLAC no |
| Encrypted media (EME) | none (`requestMediaKeySystemAccess` absent): Widevine needs `ContextFeatureFlags::WIDEVINE_CDM`, a CDM data directory and `fuchsia.media.drm.Widevine`, none routed |

So most of the web's video works (YouTube serves VP9 or AV1 to browsers
without H.264, though AV1 is the open item above), sites that serve only
H.264/AAC do not, and DRM services do not. Audio is played through
`fuchsia.media.Audio` (the `with_audio` shard); this probe played muted.

GPU web content is the next step and the NUC's question (H0): set
`ContextFeatureFlags::VULKAN` (and `HARDWARE_VIDEO_DECODER` for decode),
include the vulkan shard and declare `render` in `app.ron` so the browser
is routed the Vulkan loader (W3a), measured on the NUC's Intel GPU. Not on
FEMU: its SwiftShader-through-gfxstream path can abort the emulator when a
Vulkan client tears down (W5).

## 11. Test run (2026-12-04)

- Full suite (`run_all.py`): host, build, unit (66/66) and every scenario
  green across three runs, except: run 1, three goldens changed by design
  (the browser in the launcher and in Settings > Apps, re-blessed; and
  `files_protected_keys`, which was state-dependent: the account's
  Text Editor folder left by an earlier run; it now removes it first and
  passes against its original golden); run 3, `volume_keys` once (passed in
  runs 1 and 2 and on rerun: intermittent, not the browser's).
- After the new icon: `launcher` re-blessed; `browser` and
  `browser_revoked` pass repeatedly; `volume_keys` passes.
