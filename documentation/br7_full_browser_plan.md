# BR7 — A full-featured browser on Chromium: options and plan

Status: **plan** (2026-12-05). No code yet. Follows BR0-BR6
(`br_backlog.md`). Recommendation: **option B**, staged (§5).

Demo: Camellia Browser (BR1-BR6) is a libcosmic toolbar over Chromium's
WebEngine, the platform's prebuilt (158.0.8112.0, in the system image),
driven through `fuchsia.web`. This document is how Camellia would get a
full-featured browser from Chromium, as simply as possible and in
Fuchsia's own patterns.

## 1. What `fuchsia.web` gives, and what it lacks

`fuchsia.web` is Fuchsia's SDK API for embedding web content. It already
gives: a `Context` per profile (with or without a data directory), a
`Frame` per page, navigation and its state, page scale, popup frames
(`PopupFrameCreationListener`), per-origin permissions
(`SetPermissionState`), cookies (`CookieManager`), request rewriting,
injected JavaScript and message ports to the page, content directories,
Vulkan, and remote DevTools.

It has no API for: persistent cookies (WebEngine 158 keeps cookies in memory
even with a `data_directory`), downloads, file upload (`<input type=file>`),
JavaScript dialogs (`alert`, `confirm`, `prompt`, `beforeunload`), the
system clipboard (Chromium keeps its own), the page's context menu, find
in page, printing, autofill and passwords, Safe Browsing, extensions --
and the engine updates only with a Fuchsia release (`br_backlog.md` #1).

Each gap is a capability Chromium's content layer has and WebEngine does
not expose: they are unimplemented delegates, not missing engine
features.

## 2. Option A — stock WebEngine, every feature in the app

Keep the prebuilt; build the browser in the app over `fuchsia.web`:

- tabs (a `Frame` each), a private window (a `Context` with no data
  directory), profiles (a `Context` each);
- history, bookmarks, address-bar suggestions, session restore (the app's
  own storage);
- popups as tabs (BR4), a permission prompt, DevTools.

**Limit:** §1's gaps stay closed. Workarounds through injected JavaScript
(overriding `alert`, `window.find`) are fragile: `alert` must block the
page, and injected script cannot wait on an answer from outside it.

**Cost:** weeks, all in Camellia's Rust. **Verdict:** the first stage of B
(it does not depend on B's engine build), not an end state.

## 3. Option B — build WebEngine from source and extend it (recommended)

WebEngine is Chromium's own Fuchsia embedder on the content layer
(`//fuchsia_web/webengine`). Each gap in §1 is a standard content-layer
hook it leaves unimplemented:

| Gap | Content-layer hook |
|---|---|
| file upload | `WebContentsDelegate::RunFileChooser` |
| JavaScript dialogs | `JavaScriptDialogManager` |
| downloads | `DownloadManagerDelegate` |
| the page's context menu | `RenderFrameHost` context-menu handling |
| find in page | `WebContents::Find` |
| history, bookmarks, Safe Browsing, autofill, passwords | `//components/*`, later and one at a time |

### 3.1 The pattern: the engine talks only to its embedder

The public `fuchsia.web` API is **not forked**. The patched engine also
serves a small Camellia protocol, `camellia.web` (a `FrameDelegate` the
app hands each frame), and calls the app for what it lacks. The app uses
Camellia's services as itself:

- **File upload:** the engine asks the app; the app opens
  `camellia.files.FileChooser` with its window as parent and hands back
  only the chosen files (`fuchsia.io` file channels). The engine never
  holds a folder.
- **Downloads:** the app gives the engine one directory to write into (a
  Downloads folder, and a permission for it, are new).
- **Clipboard:** the engine asks the app, and the app calls
  `camellia.clipboard`. Wiring the engine to the clipboard directly would
  fail by design: the clipboard serves only the view that has the
  keyboard, which is the browser's window, not the page's view.
- **Dialogs, the page's menu, web notifications:** the app draws the
  first two in libcosmic and sends the third to `camellia.notifications`.

This keeps BR6 §5 (the engine is handed no `camellia.*` protocol) and
"privilege is a fact of the component graph": every Camellia capability
stays with the app, which can show the user what is asked.

### 3.2 Building it

- Chromium pins its own Fuchsia SDK; the engine must target an API level
  F33 supports. Start with exactly **158.0.8112.0**, the prebuilt's
  version, then move forward a milestone at a time.
- The build: `target_os = "fuchsia"`, `target_cpu = "x64"`, an official
  release configuration, target `//fuchsia_web/webengine:web_engine`.
  Chromium's `web_engine_shell` is a reference embedder for smoke tests.
- Into Camellia: `//src/chromium` may take packages from a local Chromium
  build (to verify); otherwise publish the package to Camellia's
  repository (§5 stage 4).
- Cost: a Chromium checkout (about 100 GB more disk) and builds of hours.
  A 32 GB host that also holds the Fuchsia tree will struggle; a cloud
  build machine is worth it. The patch set is delegates only, rebased
  about once a milestone.

**Verdict:** the gaps close with small, conventional Chromium changes;
the browser stays a Camellia app; the engine's security updates follow
Camellia's schedule.

## 4. Option C — port Chrome (`//chrome`) itself

Chromium's full browser on its Flatland platform layer (Ozone). It brings
everything: tabs, settings, extensions, sync, the PDF viewer, DevTools.

The cost:

- Chrome's toolkit (Views) creates and manages its own windows, menus,
  drags and moves; Camellia would need its own Ozone platform speaking
  `camellia.window` (toplevels, popups, transients, move and resize).
- A Camellia implementation of each integration: clipboard, file dialogs,
  notifications, input methods.
- An experimental Chrome build for Fuchsia is believed to have existed for
  the Workstation product and to have been dropped upstream (to verify).
  If so, Camellia owns it alone, at Chromium's pace.
- It looks like Chrome, not COSMIC.

**Verdict:** months to start and a permanent large fork; only if
extensions or sync become requirements.

## 5. Plan (option B, staged)

Each stage has its exit test.

1. **Prove the build.** Build 158.0.8112.0 from source and swap it in for
   the prebuilt, unchanged. *Exit:* every browser scenario passes as is.
2. **Option A's features on stock `fuchsia.web`** (independent of stage 1,
   so it can start now): tabs, private window, history, bookmarks,
   suggestions, session restore, popups as tabs (BR4), permission prompt.
   *Exit:* T3 scenarios for each.
3. **`camellia.web` and persistent cookies**, by value: persistent cookie
   storage in `data_directory`, file upload, downloads, JavaScript
   dialogs, the clipboard bridge (closes `br_backlog.md` #10's clipboard),
   the page's context menu, find in page. *Exit:* a T3 scenario each, over
   a bundled test page.
4. **The engine from Camellia's repository** (`camelliadesktop.org`), not
   the system image: the Store updates it as any package, with a policy of
   following Chromium's stable channel. *Design prerequisite (BR8):* today
   `context_provider` runs in `/core` from `fuchsia.com` (base), while
   `camellia_store` pins per-account apps in `#elements`. Stage 4 must
   either run `web_instance` inside the browser's own realm/subpackage or
   extend Store/pkg-cache pinning to `/core`. *Exit:* an engine update reaches
   FEMU without a system update; `br_backlog.md` #1 closes.
5. **Chromium components** as wanted: Safe Browsing (a Google API key and
   its terms), autofill and passwords (secret storage on the user's
   volume), printing (Fuchsia has no print system: likely never).

## 6. Risks to decide early

- **Owning Chromium's security fixes**: building the engine makes the
  update cadence Camellia's commitment.
- **The NUC's GPU**: the GPU build's pages wait on the NUC's Vulkan driver
  (W6); software rendering stays the default there.
- **Safe Browsing** needs Google's agreement and an API key.
- **Memory**: many tabs are many renderer processes; measure on the NUC.

To verify before stage 1: whether `//src/chromium` takes a local Chromium
build, and the state of Chrome for Fuchsia upstream (option C).
