# Camellia Browser — review findings and backlog

The browser tasks so far: BR0 (the V8 crash), BR1 (the browser), BR2 (the
page under the window), BR3 (connection badge, web profile), BR5 (the
demo name and the GPU build). This is the review of all of them
(2026-12-05), each finding with the operator's decision. **Fix** items
are BR6 (`br6_browser_review_fixes.md`); **Accepted** items are known,
documented and not planned; **Open** items are later tasks.

| # | Finding | Decision |
|---|---|---|
| 1 | The engine is the F33 WebEngine prebuilt (158.0.8112.0) in the system image: Chromium security fixes arrive only with a Fuchsia release uptake. WebEngine has no Safe Browsing (no phishing or malware warnings). | Fix (documentation) + **Accepted** risk for a demo. The README, the home page and this backlog say so. The home page is a page bundled in the package (no request to any site at start). Updating the engine is part of each Fuchsia uptake (`third_party_patches/README.md`). |
| 2 | The page key sink's Ctrl latch (`CTRL_HELD`) misses a release the toolbar receives: after `Ctrl+L`, every `l` typed into a page is dropped. | Fix (BR6) |
| 3 | `editing` is cleared only by Enter: text typed and abandoned stays in the address bar across navigations, and the connection badge stays hidden. | Fix (BR6) |
| 4 | A notice (invalid address, engine stopped, load failed) covers the page opaquely, but the page under it still takes clicks and keys. | Fix (BR6) |
| 5 | The engine is handed the browser's whole `/svc` but `camellia.*` and the keyboard (a denylist), including `fuchsia.ui.pointerinjector.Registry`. | Fix (BR6): an allowlist from WebEngine's shards |
| 6 | Full URLs and page titles in the system log and Inspect (search queries, tokens, subjects). | Fix (BR6) |
| 7 | "Clear browsing data" drops its request even when the removal failed (and reports `cleared`); the removal blocks the runtime's worker thread; each build has its own data. | Fix (BR6) + README |
| 8 | A key held while the keyboard moves between the page and the toolbar is never released on the side it left. | Fix (BR6) |
| 9 | The page's rectangle is measured on a window resize and at engine start only; a toolbar height change without a resize (theme density) leaves the hit rectangle stale. | **Accepted** (no density setting changes the toolbar today) |
| 10 | No clipboard between the page and the system (Chromium's is its own), no file uploads, JavaScript dialogs unhandled, no cursor shapes over the page, no touch into the page. | **Accepted**; listed in the README and on the home page |
| 11 | The page sets the window's title alone: a page can call itself "Settings" in the task list and the header. | Fix (BR6): "page — app name" |
| 12 | The address bar shows a URL's `user:password@` part, so `https://google.com@evil.example` reads as Google. | Fix (BR6) |
| 13 | The security policy allows executable memory by **app id** (the element's moniker), not by package; safe because ids are unique in the library and `ffx session add` grants nothing. The browser's own process (libcosmic and all) may create executable memory, not only the engine, and its start-up check obtains the resource once. | **Accepted**, documented in BR1 §4 |
| 14 | An engine crash is final: "The web engine stopped." until the browser is restarted. | **Accepted**, documented in the README (no restart button) |
| 15 | Ctrl is one latch for both Ctrl keys (releasing one while holding the other reads as released). | **Accepted** |
| 16 | Escape does not close the address bar's menu (libcosmic's in-window menu); the page stays covered until the next press, which only closes the menu. | **Accepted** |
| 17 | Every load is `was_user_activated` (autoplay with sound), the home page's too. | **Accepted** (the home page is now the bundled page) |
| 18 | Both builds carry libcosmic `APP_ID` `org.camelliadesktop.Browser`. | **Accepted** (unused on Camellia) |
| 19 | With no mouse (a touch-only machine) the runtime polls every 100 ms for a mouse that never comes, and the page is never clickable. | **Accepted** (touch into the page is #10) |
| 20 | The badge follows the URL the engine reports; whether a pending navigation's URL shows before it commits is not verified. An HTTPS page with mixed passive content shows the padlock. | **Accepted**, open to verify on the NUC |
| 21 | Docs: BR1 still calls GPU a non-goal; the top-level README does not say the browser is a demo. | Fix (BR6) |
| 22 | Tests: no unit test of the page key sink (#2 would have failed it); no scenario of a notice over a page (#4); `browser_revoked` and `browser_clear_data` run the cpu build only. | Fix (BR6) |

## Open (later tasks)

- **BR8** *(done)*: browser and runtime hardening
  (`br8_browser_hardening.md`): scoping WebEngine's platform protocols into
  `web.content`, WHATWG URL parsing (`url` crate), pending-navigation badge
  fix, runtime `SetTitle` truncation / error-handling / log-privacy fix,
  immediate browsing-data removal, no engine without `network` (and a notice), live theme sync,
  pointer-injector wakeup / hover cleanup, and per-`koid` multi-window
  child-viewport / pointer / `key_sink` state.
- **BR9** *(done)*: window chrome (`br9_browser_window_chrome.md`):
  the toolbar in libcosmic's header and a status bar footer round all four
  corners; the backdrop under the page follows the theme; the home page has a
  dark scheme.
- **BR7**: a full-featured browser on Chromium (`br7_full_browser_plan.md`:
  options A-C, B recommended). Its stages close #1 and #10's clipboard.
- **BR4**: sign-in popups as windows (BR3 §6).
- A Chromium update policy beyond "with each Fuchsia uptake" (#1).
- A clipboard bridge between the page and `camellia.clipboard` (#10):
  `fuchsia.web` has no clipboard API in this release.
