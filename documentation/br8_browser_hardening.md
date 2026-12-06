# BR8 — Camellia Browser: security, correctness and runtime hardening

Status: **done** (2026-12-05; close-out §8). Follows BR0–BR6 (`br_backlog.md`) and
precedes BR7 (`br7_full_browser_plan.md`).

This document records the findings from an architectural and code review of
Camellia Browser (`camellia_browser/`, `winit_fuchsia_runtime/`, `session/`,
`camellia_apps/`), and defines a phased plan to resolve them.

---

## 1. Goals and non-goals

**Goals:**
- Close capability-routing gaps so ordinary apps in `#elements` truly receive
  no platform authority beyond audio and codecs (`SHELL_ARCHITECTURE.md` §7).
- Eliminate URL-parser differentials and security-indicator spoofing in the
  address bar and window title.
- Ensure "Clear browsing data and quit" removes `/data/web` before exit rather
  than leaving user data on disk until the next launch.
- Fix keyboard, focus, startup-scale, and Flatland concurrency bugs in the
  browser and `winit_fuchsia_runtime`.
- Bring documentation, tests, and the BR7 plan into alignment with the code.

**Non-goals:**
- Features planned for BR7 (tabs, history, bookmarks, downloads, file upload,
  clipboard bridge, persistent cookies, Safe Browsing, or building WebEngine
  from source).
- Touch input or cursor shapes over the page (accepted demo limits in
  `br_backlog.md` #10).

---

## 2. Where it lives

- **`camellia_apps/` & `session/`**: `web.content` permission grants
  (`camellia_apps/src/permissions.rs`) and `#elements` offers
  (`session/meta/camellia_user_session.cml`).
- **`camellia_browser/`**:
  - `src/address.rs`: WHATWG URL parsing (`url` crate), display/redaction,
    effective security badge (pending navigation), and bidi-isolated window
    title formatting.
  - `src/main.rs`: pending-navigation badge state, Caps Lock shortcut handling,
    2 s quit fallback timer, no engine without `network` (and a notice), dark/light theme sync,
    and themed notices.
  - `src/engine.rs`: clean shutdown for immediate browsing-data removal,
    initial `page_scale` and `theme` before `home` load, `network` permission
    check, and dead-listener / worker-start error handling.
- **`winit_fuchsia_runtime/`**:
  - `src/window_loop.rs`: shared `sanitize_title` (512-byte UTF-8 truncation,
    preserving LRM/RLM, isolates and ZWNJ/ZWJ while stripping bidi
    overrides/embeddings, control, line/paragraph separators and invisible
    padding: `U+200B`, `U+2060`, `U+FEFF`), `wm_link::note_error`
    on `SetTitle` (never severing the WM connection on `StringTooLong`), and
    byte-length-only debug logging of titles.
  - `src/applet_input.rs`, `src/shell.rs`, `src/key_sink.rs`, `src/lib.rs`:
    replacing the 100 ms `mouse_device()` poll with a oneshot wake list,
    emitting `REMOVE` when a child viewport becomes covered, keying child
    viewports, pointer routing, and `key_sink` per window `koid` (cleaned up
    on window close), and routing `PlaceChildViewport` /
    `RemoveChildViewport` through `RuntimeMessage` on the worker loop.
- **`documentation/`**: aligning `SHELL_ARCHITECTURE.md`,
  `camellia_browser/README.md`, `br7_full_browser_plan.md`, and manifest
  comments.

---

## 3. Protocols

No new FIDL protocols are introduced.

- **`web.content` dynamic offers** (all already routed from `core` →
  `session_manager` → `camellia_session` → `#user`):
  - `fuchsia.kernel.VmexResource` (also allowlisted by app id in
    `component-policy-browser.patch`)
  - `fuchsia.ui.pointerinjector.Registry`
  - `fuchsia.web.ContextProvider`
  - `fuchsia.process.Launcher`
  - `fuchsia.buildinfo.Provider`
  - `fuchsia.device.NameProvider`
  - `fuchsia.memorypressure.Provider`
  - `fuchsia.scheduler.RoleManager`
- Existing `fuchsia.web` (`ContextProvider`, `Context`, `Frame`,
  `NavigationController`, `NavigationEventListener`) and `camellia.*`
  protocols are unchanged. Any future use of `Frame.SetPreferredTheme` will be
  confirmed against `sdk/fidl/fuchsia.web/frame.fidl` before implementation.

---

## 4. Performance

- Replacing the 100 ms `mouse_device()` polling loop in
  `winit_fuchsia_runtime/src/shell.rs` with a wake/notify primitive eliminates
  both idle timer wakeups on touch-only machines and the up-to-100 ms delay
  before the first click reaches the page.
- Applying `page_scale` before the initial `home` navigation avoids a full
  layout/rasterize pass at 1.0 followed immediately by a reflow at
  `scale.factor`.
- Capping `document.title` in UTF-8 bytes (256 bytes, well under
  `camellia.window`'s 512-byte `MAX_TITLE_LENGTH`) prevents a page's title from
  failing FIDL `SetTitle` encoding (`StringTooLong`) and avoids large title
  allocations.

---

## 5. Security

1. **Least privilege in `#elements` (P0):** `session/meta/camellia_user_session.cml`
   previously offered `fuchsia.web.ContextProvider` (and five other WebEngine
   platform dependencies carried over from P7b: `fuchsia.process.Launcher`,
   `fuchsia.device.NameProvider`, `fuchsia.buildinfo.Provider`,
   `fuchsia.memorypressure.Provider`, `fuchsia.scheduler.RoleManager`)
   statically to every app in `#elements`. Without `web.content` an app's
   renderers still fail for lack of `VmexResource`, and `process.Launcher`
   only runs code the caller already has, so the practical risks are wasted
   resources and device fingerprinting — plus contradicting
   `SHELL_ARCHITECTURE.md` §7. Moving all six into the `web.content` dynamic
   grant restores the invariant that ordinary apps receive only audio and
   codecs from the platform.
2. **URL parser differential (P0):** `address.rs`'s hand-rolled `web_parts()`
   did not treat `\` as a path delimiter for `http(s)` URLs, so between
   pressing Enter and the engine's first canonicalized `NavigationState`
   update, `https://evil.example\@google.com` displayed as
   `https://google.com`. Switching to Fuchsia's existing
   `//third_party/rust_crates:url` (WHATWG parser, already used by
   `winit_fuchsia_runtime` and `camellia_files`) aligns `address.rs` with
   Chromium's `GURL` and also handles IPv6 literals cleanly.
3. **Security badge spoofing on submit (P0):** Submitting a new URL set
   `editing = false` and updated `address` immediately while `page_url` still
   held the previous page, pairing a newly submitted `http://` URL with the
   previous `https://` page's padlock while loading. Tracking pending
   navigation state ensures the badge stays `Neutral` until the navigation
   commits.
4. **Window title spoofing, WM disconnection & log leak (P0/P1):**
   - In `winit_fuchsia_runtime/src/window_loop.rs`, `Message::SetTitle` did not
     truncate titles to `camellia.window`'s 512-byte `MAX_TITLE_LENGTH` and
     treated *any* `set_title` error (including `StringTooLong`) as "the window
     manager has gone" (`wm_link::mark_gone`), permanently severing the entire
     process from `camellia_wm`. Fixed in the runtime by stripping bidi/control
     characters, truncating on a UTF-8 char boundary to 512 bytes, and using
     `wm_link::note_error` so only `ClientChannelClosed` marks the WM gone.
   - `Message::SetTitle` also logged `Published window title: {:?}` in full to
     the system log, bypassing BR6 #6's redaction of network page titles.
     Changed to log byte length only at `debug`.
   - `camellia_browser` additionally strips bidi/control characters and caps
     the page's portion of the title to 256 UTF-8 bytes so the `— <APP_NAME>`
     suffix is never pushed past 512 bytes or garbled by an RLO override.
5. **Immediate browsing-data deletion (P1):** Shutting down `Frame` and
   `Context` cleanly on "Clear browsing data and quit" and deleting `/data/web`
   before exiting ensures user site storage and caches are not left on disk
   until a future launch.

---

## 6. Phased resolution plan

### Phase 1 (P0 — Security & URL/Badge Correctness) — **done**
- **1.1** *(done)* Move the 6 WebEngine-only platform protocols out of static `#elements`
  offers in `session/meta/camellia_user_session.cml` and into `web.content`
  (`camellia_apps/src/permissions.rs`); update `camellia_apps` unit tests and
  `camellia_apps/README.md`.
- **1.2** *(done)* Replace hand-rolled URL slicing in `camellia_browser/src/address.rs`
  with `//third_party/rust_crates:url` (fixes `\` authority parsing, IPv6
  literals like `[::1]:8080`, user-info stripping, and loopback detection);
  add unit tests covering these cases.
- **1.3** *(done)* Track `pending_navigation` in `camellia_browser/src/main.rs`
  (tested via `address::effective_security`) so a submitted or failed URL never
  inherits the previous page's security badge, and only a new committed
  `nav.url` clears it.

### Phase 2 (P1 — Title Sanitization, Clear Data, Keyboard & Focus Bugs) — **done**
- **2.1** *(done)* Shared `winit_fuchsia_runtime::window_loop::sanitize_title`
  (strips bidi overrides/embeddings, control, line/paragraph separators, and
  invisible padding -- `U+200B`, `U+2060`, `U+FEFF` -- while preserving LRM/RLM,
  the bidi isolates, and ZWNJ/ZWJ, which Persian and Indic text and emoji
  sequences need; truncates on a UTF-8 char boundary). Runtime caps to 512 bytes, uses `wm_link::note_error`
  so `StringTooLong` never severs the WM connection, and logs byte length at
  `debug` instead of title text. Browser caps page title to 256 bytes and wraps
  it in a First-Strong Isolate (`U+2068..U+2069`) before `— <APP_NAME>`,
  after dropping the page's own isolate characters (`U+2066..U+2069`): an
  initiator the page left open would otherwise swallow the closing `U+2069`
  and carry the suffix into the page's isolate.
- **2.2** *(done)* Implement `Command::ClearAndShutdown` in `engine.rs`: drops
  `Frame` and `Context` and removes `/data/web` immediately (with one 200 ms
  retry if `web_instance` is still tearing down; `CLEAR_MARKER` remains as a
  crash-recovery fallback and for `profile = cleared` on next start). A 2 s
  UI-side fallback timer in `main.rs` ensures the window closes even if the
  engine is wedged in `load_url`.
- **2.3** *(done)* Fix `Ctrl+L` with Caps Lock (`eq_ignore_ascii_case`), emit
  `Event::Failed` if `run_on_worker` fails, clear dead `PAGE_KEYS` with a
  generation check when `on_key_event` fails, and apply initial `page_scale`
  and `theme` before loading `home`.

### Phase 3 (P2 — Runtime Input Hardening, UX & Docs) — **done**
- **3.1** *(done)* Replaced the 100 ms `mouse_device()` poll in `shell.rs`
  with a oneshot wake list, and emit `REMOVE` via `Router::leave_if_hovered`
  when a child viewport becomes `covered`. (Note: `attach_child_viewport` /
  `Picture::lift` and `present` already ran on the same fasync worker loop;
  `PlaceChildViewport` and `RemoveChildViewport` are now serialized onto the
  worker loop as part of Phase 4.)
- **3.2** *(done)* Detect revoked `network` permission by one real call
  (`fuchsia.posix.socket.Provider.InterfaceIndexToName`; a closed channel is
  "not granted"). A `/svc` listing proves nothing: it lists every protocol
  the manifest uses, routed or not. BR5's Vulkan-loader check had the same
  flaw and now calls `Loader.GetSupportedFeatures`. Without the network the
  browser starts no engine and says which permission is off, as for
  `web.content`: measured on FEMU, WebEngine's `web_instance` aborts at
  start without `fuchsia.net.interfaces.State` (part of the `network`
  grant; Chromium's network change notifier), even when the context omits
  `ContextFeatureFlags::NETWORK`, so the bundled pages need it too. Wire
  `ContentAreaSettings.theme` (`Frame.SetContentAreaSettings`) to Camellia's
  dark/light mode -- at start, and on a switch through libcosmic's
  `system_theme_update`, which Camellia's theme feed drives
  (`system_theme_mode_update` belongs to the cosmic-config mode feed, off on
  Camellia, G3a) -- and theme the notice container. (In-app engine restart
  button stays deferred per BR6 #14.)
- **3.3** *(done)* Fix stale documentation (`CLAUDE.md`, `SHELL_ARCHITECTURE.md`,
  `br1_camellia_browser.md`, `camellia_session.cml`, `engine.rs` header,
  `camellia_browser.shard.cml`, `camellia_browser/README.md`, `br_backlog.md`,
  `ROADMAP.md`), include `gpu_app.ron` + `camellia_browser_gpu.cml` in
  `camellia_apps` validation tests, and amend `documentation/br7_full_browser_plan.md`
  for persistent cookies and Stage 4 `/core/context_provider` update
  architecture.

### Phase 4 (P3 — Multi-Window Runtime Refactor, pre-BR4/BR7) — **done**
- Keyed `winit_fuchsia_runtime`'s `CHILD_VIEWPORTS`, `PENDING_CHILD_RECTS`,
  `WINDOW_POINTERS` (`Router`, `last_pressed`, `last_sample`), and
  `key_sink::SINKS` by window `koid`, with `*_for(koid, ...)` APIs alongside
  the existing main-window helpers, `forget_window(koid)` cleanup on teardown,
  and `PlaceChildViewport` / `RemoveChildViewport` routed through
  `RuntimeMessage` on the worker loop. Unit-tested in `key_sink.rs` and
  `shell.rs`.

---

## 7. Test plan

- **Unit tests (`fx test camellia_apps_tests camellia_browser_tests winit_fuchsia_runtime_tests camellia_app_host_tests`):**
  - `web.content` grants all 8 WebEngine/web-content protocols and no other
    permission grants any of them; `camellia_apps` bundled-app validation
    covers both CPU and GPU browser manifests.
  - `address.rs`: `\` authority parsing, IPv6 literals (`[::1]:8080`),
    user-info stripping, redaction, bidi-isolated title formatting, and
    `effective_security` keeping the badge `Neutral` while pending.
  - `address.rs`: a page title's unbalanced isolates cannot carry the
    suffix into them.
  - `winit_fuchsia_runtime`: `sanitize_title` (bidi overrides, control and
    padding chars, preserving RTL isolates/LRM/RLM and ZWNJ/ZWJ, UTF-8
    char-boundary truncation) and `Router::leave_if_hovered`.
- **Formatting:** `python3 src/camellia/tools/format.py`.
- **On-device scenarios (FEMU, after full `fx build`):**
  - Existing `browser`, `browser_clear_data`, `browser_revoked`,
    `browser_revoked_gpu`, and ordinary-app scenarios stay green after removing
    the 6 static `#elements` offers.
  - New `browser_network_revoked`: `network` denied, no engine starts and the
    notice names the permission.
  - New `browser_follows_mode_switch`: a page reporting
    `prefers-color-scheme` reads `dark` at start and `light` after a mode
    switch while the browser runs.
  - *Follow-up scenario:* verify `/data/web` is removed on quit before the next
    launch (current `browser_clear_data` checks `browser/profile == cleared`
    on the next start).

## 8. Close-out (2026-12-05)

Measured on FEMU after a full `fx build`:

- **Suite:** `run_all.py` green: host, build, unit (66/66 packages) and
  golden (107 scenarios, the two new ones included); `--only gpu` green (6).
  The runtime's per-window refactor touched every app's pointer and
  keyboard path; the panel's applets, Play's video view and the browser
  all pass. The ordinary-app scenarios pass without the six offers.
- **The network (3.2), a design change found by the test:** with `network`
  denied, the real-call check works, but WebEngine's `web_instance` then
  aborts at start (`network_change_notifier_fuchsia.cc`: `Watch() failed:
  ZX_ERR_PEER_CLOSED` on `fuchsia.net.interfaces.State`), whatever the
  context's flags. So the browser starts no engine without the network and
  says which permission is off; `browser_network_revoked` checks it.
- **Theme (3.2):** a page reading `prefers-color-scheme` reports `dark` at
  start and `light` after a mode switch while the browser runs
  (`browser_follows_mode_switch`). The first version hooked
  `system_theme_mode_update`, which never fires on Camellia.
- **Clearing browsing data (2.2):** on quit the first removal failed
  (`Directory not empty`: the engine was still writing as it shut down) and
  the 200 ms retry removed `/data/web` before exit (`BR8: browsing data
  removed before exit`); the next start reported `cleared`. The retry is
  needed, not defensive.
- **The window title (2.1):** a page titled "Isolate check" shows as
  "Isolate check — Demo: Camellia Browser" in the header; the isolate
  characters draw nothing.
- **Vulkan (3.2):** the GPU build launched from the launcher reports `on`
  through the loader call (`browser_gpu`). The no-loader branch is not
  reachable from the harness: a launch without grants also lacks
  `web.content`, which is checked first.
- **Not measured:** held keys across the page/toolbar switch (FEMU never
  holds a key; the NUC); the window manager's copy of the title (the same
  string the header draws).

