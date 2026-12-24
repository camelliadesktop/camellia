# Camellia Browser

A demonstration web browser, not a full-featured one (one page; no tabs,
history or downloads), shown in the launcher as "Demo: Camellia Browser": a
libcosmic toolbar (back, forward, reload / stop, an address bar) over a page
drawn by Chromium's WebEngine (`fuchsia.web`, the F33 prebuilt,
`158.0.8112.0`). App id `org.camelliadesktop.Browser`.

It ships twice, to compare the CPU and the GPU on hardware (BR5,
[br5_browser_gpu.md](../documentation/br5_browser_gpu.md)):

| Launcher name | App id | Page | Toolbar |
|---|---|---|---|
| Demo: Camellia Browser | `org.camelliadesktop.Browser` | CPU | CPU |
| Demo: Camellia Browser (GPU) | `org.camelliadesktop.BrowserGpu` | Vulkan, always | GPU on real hardware, else CPU |

They are separate apps: each has its own logins and site data, and its own
permissions in Settings > Apps. `ffx inspect show org.camelliadesktop.BrowserGpu`
shows `browser/vulkan` (`on`, or why not) and `render/backend` (the toolbar).

Design and close-out: [documentation/br1_camellia_browser.md](../documentation/br1_camellia_browser.md);
the page under the window: [br2_page_under_window.md](../documentation/br2_page_under_window.md);
connection badge and web profile: [br3_browser_security_profile.md](../documentation/br3_browser_security_profile.md);
review fixes and the home page: [br6_browser_review_fixes.md](../documentation/br6_browser_review_fixes.md);
known issues and decisions: [br_backlog.md](../documentation/br_backlog.md);
how its renderer crash was found and fixed:
[documentation/br0_web_engine_v8_oom.md](../documentation/br0_web_engine_v8_oom.md).

## Security, in plain English

- **The engine is not updated like a desktop browser.** WebEngine is the
  prebuilt that comes with Camellia's Fuchsia release (158.0.8112.0): it
  gets Chromium's security fixes only when Camellia moves to a new Fuchsia
  release (`third_party_patches/README.md`, "Moving to a new Fuchsia
  release"), not every few weeks.
- **No phishing or malware warnings**: WebEngine has no Safe Browsing.
- So: a demonstration. Do not use it for banking or anything sensitive.
  The home page says the same.

## Using it

- It opens on its own home page, bundled in the package
  (`fuchsia-dir://camellia/index.html`, `home/`): what the demo can and
  cannot do. Nothing is fetched from the network at start.

- Type an address (`example.com` gets `https://`; `localhost` and IPv4
  addresses get `http://`) or anything else, which is searched with Google.
- Clicking the page gives it the keyboard; `Ctrl+L` or `F6` gives it back to
  the address bar; `Enter` in the address bar loads and hands the keyboard to
  the page. `F5` reloads.
- The window's title is the page's followed by the app's name ("Example
  Domain — Demo: Camellia Browser"), so a page cannot pass for another app.
- The address bar never shows a URL's `user:password@` part
  (`https://google.com@evil.example` shows as `https://evil.example`).
- Text typed in the address bar and left (a click elsewhere) is dropped:
  the bar shows the page's address again, with its badge.
- The address field shows a **padlock** for HTTPS and **"Not secure"** for
  plain HTTP to another machine. A page whose certificate does not verify is
  refused (there is no way past it), with a message where the page would be.
- Right-click the address bar for Cut, Copy, Paste and Select All; the menu
  button at the end of the toolbar has "Clear browsing data and quit".
- **What it cannot do**: tabs, history, bookmarks, downloads; sign-in
  pop-ups (BR4); copy and paste between a page and other apps (the page has
  Chromium's own clipboard; the address bar has the system's); file
  uploads; pages' JavaScript dialogs; touch on the page; pointer shapes
  over links and text (the pointer keeps its arrow). The same list is on
  the home page.
- **If the engine stops** ("The web engine stopped."), close and reopen the
  browser; there is no restart button.
- **Click in the page before typing into it.** Chromium accepts typed text
  only once a press in the page has activated it: its view never holds
  Scenic focus (the window manager keeps it, A15), so `autofocus` and typing
  straight after Enter type nothing (BR1 §8).

## How the page is scaled, in plain English

Camellia has one scale, the desktop's `scale.factor` (1.35 by default).
Every Camellia window draws itself at that size, in real screen pixels.
Chromium does not know Camellia's setting, so the browser passes it on: it
tells Chromium "zoom this page by 1.35" (`page_scale`).

This is **real fractional scaling, not a stretched picture.** Chromium
lays the page out again as if the screen were 1.35 times smaller (a
1476-pixel-wide slot is 1093 CSS pixels wide, so responsive sites adapt),
then draws every glyph, border, form control and SVG directly at the final
pixel size. Nothing is drawn small and enlarged afterwards, so text and
edges stay sharp at 1.35, 1.5 or any other factor.

- **Text, CSS boxes, borders, form controls, SVG, canvas text:** drawn at the
  scaled size, sharp.
- **Photos and other bitmaps:** the page reports `devicePixelRatio` 1.35, so
  sites that offer high-resolution images (`srcset`, `image-set`) send them.
  An image a site offers only at one size is enlarged, as in any browser on
  any HiDPI screen.
- **Not scaled:** Chromium's own scrollbars (a `page_scale` rule). The
  cursor is the window manager's and follows the desktop scale anyway.
- **`data:` pages stay at 1.0:** Chromium keeps zoom per website, and a
  `data:` page belongs to none.
- **Nothing is resampled on the way to the screen.** The window manager and
  Scenic add no scaling of their own: Scenic's display ratio is pinned to
  1.0 on every machine (G1 §14), so the pixels Chromium draws are the pixels
  shown.
- A change of the desktop scale applies when the browser next starts, as for
  every Camellia app.

## Fonts and text, in plain English

- **Where fonts come from:** Camellia's font server. The browser hands
  Chromium its own service directory, and in it `fuchsia.fonts.Provider` is
  Camellia's (`camellia_font_server`), so pages see Camellia's curated
  collection, the same families every app sees.
- **Common web fonts are covered by metric-compatible families**
  (`data/catalog.ron`): Arial is Arimo, Times New Roman is Tinos, Courier New
  is Cousine; `sans-serif`, `serif` and `monospace` resolve through the
  catalogue's generic families. Web fonts a site downloads (`@font-face`)
  are used as on any browser. A missing character falls back through the
  catalogue's chain (Noto and the per-script companions).
- **Drawing the text is Chromium's own** (its Skia text pipeline):
  anti-aliasing, hinting and subpixel positioning are Chromium's defaults
  for Fuchsia. `fuchsia.web` offers no setting for them, so the browser
  cannot choose them the way libcosmic apps are configured (unhinted,
  cosmic-text). The page and the toolbar therefore use the same fonts but
  two renderers; at a fractional scale both draw at the final pixel size.

## Graphics and media (measured on FEMU, BR1 §10)

- **Drawn on the CPU** in "Demo: Camellia Browser" (no WebGL). "Demo:
  Camellia Browser (GPU)" asks the engine for Vulkan and has WebGL; on FEMU
  that is SwiftShader (software Vulkan), so judge its speed on the host GPU
  (FEMU with `run_femu_gpu_host.sh`, H0d) or the NUC (H0).
- **Plays:** VP8 and VP9 video; MP3, FLAC and Opus audio.
- **Does not play:** H.264, HEVC and AAC (this WebEngine build has no
  proprietary codecs), and DRM-protected media. AV1 is announced but fails
  to decode (open).

## Logins, cookies and privacy, in plain English

- **Cookies last until you close the browser.** This WebEngine keeps cookies
  in memory even when it has a folder to keep things in (measured: it never
  writes a cookie file), and `fuchsia.web` has no way for the app to save
  and restore them. Most sites keep your login in a cookie, so you sign in
  again after reopening the browser.
- **Site storage is kept**: what sites store in `localStorage` and IndexedDB,
  and the caches, live in the browser's own storage (`/data/web`), on your
  account's encrypted volume. A site that keeps its login there stays signed
  in. No other app and no other account can read it, and it is removed with
  the app.
- **No saved passwords or form autofill**: `fuchsia.web` offers neither.
- **Clear browsing data and quit** (the menu button) removes the stored data
  the next time the browser starts; it is never removed while the engine is
  running, which still holds it. If removing it fails, it is tried again at
  every start until it succeeds, and the menu says so.
- **Each build keeps its own data**: "Demo: Camellia Browser" and "Demo:
  Camellia Browser (GPU)" are separate apps; clearing one leaves the other.
- **What the system log and Inspect keep**: for a page on the network, only
  its scheme and host (never its path, query or title); local pages
  (`data:`, the home page, this machine) in full, for the tests.
- **Camera, microphone and location** are refused to every site; **remote
  debugging** is off.
- Text in the address bar that is not an address goes to the search engine
  (`search_url`, Google by default).
- **Not yet**: pages that open a new window (some "Sign in with ..." buttons)
  get nothing (BR4, BR3 §6).

## Configuration

Structured config (`config/default_values.json5`); no Settings page yet:

| Key | Default | Meaning |
|---|---|---|
| `home_url` | `fuchsia-dir://camellia/index.html` | loaded at start, as if typed (the bundled home page) |
| `search_url` | `https://www.google.com/search?q=%s` | `%s` is replaced by the escaped query |

## Permissions (P7)

| Permission | Grants |
|---|---|
| `network` | sockets, name lookup, interface state, root certificates |
| `web.content` | `fuchsia.web.ContextProvider`, `fuchsia.kernel.VmexResource` (V8's executable memory), `fuchsia.ui.pointerinjector.Registry` (clicks into the page), `fuchsia.process.Launcher`, and WebEngine's remaining platform dependencies |

Both are granted with the image and revocable in Settings > Apps. The web
profile (`/data/web`) is the app's own `data` storage, which every app has;
it is not a permission. Without either one the browser starts no engine
and says which is off (the engine aborts without the network's interface
watcher, so even the bundled home page needs `network`). The security policy
also names both app ids for VmexResource on every build type
(`third_party_patches/component-policy-browser.patch`). Accepted risk
(BR1 §4, backlog #13): the policy trusts the app id, and the browser's own
process, not only the engine, may create executable memory.

## How it fits together

- The page is the window's **interactive child viewport** `page`
  (`winit_fuchsia_runtime::shell::embed_interactive_child_viewport`): the
  runtime passes pointer samples inside it to the page's view, as the panel
  does for applets.
- The web context's **service directory is served by the browser**
  (`src/engine.rs`): of its own `/svc`, only the protocols WebEngine's
  shards ask for (`ENGINE_PROTOCOLS`, held to the shards by a unit test;
  never the window, clipboard or pointer injector), plus
  `fuchsia.ui.input3.Keyboard`, so the page's keyboard listener is the
  browser's to feed. While the page has the keyboard the runtime's key sink
  (`winit_fuchsia_runtime::key_sink`) sends it every key but the browser's
  shortcuts.
- **HiDPI**: the page is zoomed by the desktop scale
  (`Frame.SetContentAreaSettings { page_scale }` = `scale.factor`), so it is
  laid out as large as the toolbar and rendered at the display's
  resolution; Scenic's own ratio is the WM's to cancel (G1, BR1 §9).
  Chromium zooms per host, so a `data:` page stays at 1.0.
- **The page is under the window** (BR2,
  `embed_interactive_child_viewport_under`): the window's own picture is
  drawn over it, with the page slot left transparent, so the toolbar's
  menus show over the page. While a menu is open the page is *covered*: its
  clicks go to the menu (`set_child_viewport_covered`). The runtime puts a
  backdrop of the theme's window colour under the page, so whatever the
  engine leaves transparent never shows the desktop (BR9). The toolbar is
  libcosmic's header (the address bar shows the site and the page's title
  until it is clicked), and a thin status bar (libcosmic's `footer`) rounds the
  bottom corners, which the page's rectangle cannot (BR9).
- `web_engine` is in the image's **base** (`base_packages.gni`), and
  `context_provider` is started by core (`//local`'s core shards, plus
  `meta/camellia_chromium_extras.core_shard.cml` for the `tzdata-icu` offer
  the platform shard omits).

## Layout

```
.
├── BUILD.gn
├── README.md                                    (this file)
├── app.ron, gpu_app.ron, icon.svg               library entries (CPU & GPU), permissions
├── config/default_values.json5                  home and search URLs
├── home/                                        bundled home page (`fuchsia-dir://camellia/`)
├── meta/
│   ├── camellia_browser.shard.cml               shared component manifest
│   ├── camellia_browser.cml                     CPU component manifest
│   ├── camellia_browser_gpu.cml                 GPU component manifest
│   └── camellia_chromium_extras.core_shard.cml  tzdata-icu to context_provider
└── src/
    ├── main.rs                                  the toolbar (libcosmic)
    ├── engine.rs                                fuchsia.web: context, frame, keyboard, profile
    ├── address.rs                               address text to URL or search; connection badge (unit tested)
    └── inspect.rs                               root/browser, for the scenarios
```

## Languages

Eleven, in `i18n/` ([camellia_l10n](../camellia_l10n/README.md)); the name and
summary the launcher and the Store show are in `app.ron`.

## Tests

- `fx test camellia_browser_tests` (address resolution, connection badge,
  shortcuts).
- T3 scenarios `browser`, `browser_clear_data`, `browser_revoked`,
  `browser_network_revoked` and `browser_follows_mode_switch`
  (`testing/golden/scenarios.toml`), offline (`data:` URLs, `localhost`);
  `browser_gpu` (opt-in, `run_all.py --only gpu`) for the GPU build.
