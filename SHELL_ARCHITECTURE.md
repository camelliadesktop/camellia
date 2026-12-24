# Camellia architecture

How Camellia is built, and why. Camellia is a floating-first, COSMIC-style
desktop shell for Fuchsia: a window manager and compositor
(`camellia_wm`), a fleet of shell components built on libcosmic, and the
system services a desktop needs (settings, accounts, files, app delivery,
fonts, languages), all running on Fuchsia F33 on top of Scenic's Flatland.

Related documents: [README.md](README.md) (setup, build, run, test),
[camellia_wm/README.md](camellia_wm/README.md) (the window manager as a user
sees it), [CLAUDE.md](CLAUDE.md) (engineering orientation and the design
rules), [ROADMAP.md](ROADMAP.md) (completed tasks, each with its design
document) and the open-work roadmaps [ROADMAP_WM.md](ROADMAP_WM.md) and
[ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md).

---

## 1. Principles

- **The compositor and the shell are separate programs.** COSMIC's own
  design, and the one Camellia follows: `cosmic-comp` composites and manages
  windows but draws no dock or panel. The shell is a fleet of ordinary
  toolkit clients attached to screen edges. In Camellia, `camellia_wm`
  composites Flatland child views and owns input. The panel, dock,
  launcher, notifications and applets are libcosmic applications it embeds.
  A crashing panel cannot take down the window manager, and a new shell
  surface is just another client.
- **Quality comes from the toolkit, not the compositor.** Text, widgets,
  theming and the COSMIC look come from libcosmic (MPL-2.0), its iced fork
  and cosmic-text. The window manager draws only its own chrome: title
  bars, focus ring, shadows and corners.
- **Floating first.** Windows open free-placed; the window manager owns
  position and size and honours an app's preferences when it states them.
  Tiling (a BSP layout) is an opt-in mode.
- **Privilege is a fact of the component graph.** Who may call what is
  decided by capability routing, never by a run-time check. A privileged
  protocol is simply not routed to an ordinary app.
- **Composite, don't repaint.** State changes (move, focus, fade, animate)
  are Flatland transform and opacity changes; pixels are rasterized only
  when content changes.
- **Few protocols.** Exactly four protocols carry shell-to-compositor
  traffic (§3); new capabilities ride them. System services have their own.

---

## 2. Component topology

```
core/session-manager/session:session          camellia_session  (the system layer)
├── camellia_wm                               window manager and compositor
│   ├── #shell      panel (its applets are static children), dock, launcher,
│   │               wallpaper (camellia_bg), on-screen display
│   ├── #settings   the Settings app            (privileged; own collection)
│   ├── #store      the Store app               (privileged; own collection)
│   ├── #monitor    the System Monitor          (privileged; own collection)
│   ├── #about      About Camellia
│   └── #greeter    setup, login, recovery, unlock
├── camellia_settings        configuration, themes, the app library
├── camellia_notifications   notification store, timers, history
├── camellia_clipboard       clipboard and drag data
├── camellia_font_server     the font collection
├── camellia_icons, camellia_wallpapers, camellia_zoneinfo   routed read-only directories
├── camellia_media_player    media playback service
├── camellia_accounts        accounts and their encrypted volumes
├── camellia_app_host        the one launch path, by app id
├── camellia_store           pins, installs, updates, permissions
├── camellia_supervisor      restarts the window manager, relaunches apps
├── *_ctl                    host-side operator tools
└── user:session             camellia_user_session  (the user layer; exists while someone is logged in)
    ├── element_manager
    ├── #elements            ordinary apps
    ├── #files_app           the Files app
    ├── #applets             installed apps' panel applets
    ├── camellia_files_service   the user's files, Open With, Trash
    └── camellia_file_chooser    the system file chooser
```

**The system layer** outlives any user: the window manager (it owns the
display), accounts, the greeter, settings, fonts and assets. Anything other
components must reach is a static child, because a protocol cannot be
routed out of a dynamic collection.

**The user layer** is created at login with the user's volume as a dynamic
offer and destroyed at logout. It holds `element_manager`, the apps, the
files service over the user's encrypted volume and the file chooser. With
nobody logged in, no app can start.

**Launching.** Every app launches by its app id through `camellia_app_host`
(`camellia.apps.Launcher`). The host proposes the app to the user layer's
`element_manager`, attaching its permission grants as dynamic offers, or
brings a running instance forward. `element_manager` takes its URL-to-
collection map as configuration capabilities from the user session: the
Files app's URL goes to `#files_app`, everything else to `#elements`.

**Privileged applications** are windows, not shell surfaces, that hold what
ordinary apps never may. Settings holds the settings managers, account
management and the app permissions; the Store holds the catalogue and the
store's installer; the System Monitor holds Quit and Force Quit
(`camellia.apps.AppControl`) and the platform's job and memory readers. The
window manager launches each by a fixed verb (`WindowManager.OpenSettings`,
`OpenStore`, `OpenMonitor`) into its own collection, each
offered exactly what it uses. An offer to a collection reaches every member,
so a shared collection would be a shared privilege.

**Applets** are the panel's static children (clock, volume, network, power,
notifications, workspace indicator, and the system monitor, off by
default), each offered only its own
capabilities, started and stopped by the panel and shown per account in the
order Settings sets. An installed app may add its own applet behind the
`panel.applet` permission; the app host runs it in the user layer's
`#applets` and the panel embeds its view. An applet is an ordinary libcosmic
application that sets libcosmic's applet flags itself. libcosmic's `applet`
feature is bound to Wayland and to the GPL cosmic-panel repository, so it is
not used.

---

## 3. Protocols

All Camellia protocols are in `fidl/`.

**The shell-to-compositor axis: four protocols.**

- `camellia.window`
  - **`WindowSelf`** is held by every app. Every method names its view by
    `ViewRef`; holding one is the authority, and a koid proves nothing. It
    covers activation, state requests (maximize, fullscreen, minimize),
    watching focus, state, scale and close requests, title and decoration,
    starting a move, resize or drag, creating toplevels, popups and modal
    dialogs, registering preferred geometry, and a shell surface's own
    properties within its grants.
  - **`WindowManager`** is for shell components only: enumerate and control
    windows and workspaces, layouts, hosted surfaces (an applet's rectangle
    in the panel), opening Settings, the Store, the System Monitor and
    About, and toggling shell surfaces.
  - `Popup` / `Positioner`, `WindowGeometryRegistry`, `DragTarget`,
    `FocusObserver` (the clipboard alone) and `AppActivator` (the app host
    alone).
- `camellia.notifications`: `Notifier` for apps, `Notifications` for the
  shell.
- `camellia.clipboard`: served by `camellia_clipboard`. Only the view that
  has the keyboard may read or write. Payloads are MIME-typed, and the
  clipboard is emptied whenever the session is not active.
- `camellia.settings`: `Config`, `Theme`, `Library`, `Fonts` and their
  privileged managers.

**System services, off that axis:** `camellia.accounts` (greeter, session,
account management, per-component user state), `camellia.files` (Open
With, documents, the file chooser, Trash), `camellia.apps` (launching, the
store's installer and catalogue, permissions), `camellia.fonts` (installing
user fonts) and `camellia.media.playback`.

Every Camellia hanging get (`Watch*`) uses one state machine,
`camellia_hanging_get`.

---

## 4. The window manager

`camellia_wm` is a single-threaded Flatland client. Its pure logic, layout
and rendering math, lives in `src/layout/` and `src/render/` with unit
tests; the Flatland side is kept thin.

**Three view classes, one hit list.**

- **Windows** live in a set of workspaces. A window is floating or tiled,
  and is normal, minimized, maximized, fullscreen or snapped (to a half or
  a fraction); every state restores exactly.
- **Shell surfaces** are not windows. They are on every workspace, placed by
  an anchor (an edge, the centre, or the whole display) with a margin, and
  may reserve a zone that shrinks the work area. Each has a layer, a
  keyboard mode (none, on demand, exclusive) and a pointer mode, and may
  change its own properties within its machine entry's grants. A dead one is
  relaunched with backoff.
- **Popups** are placed by an anchor and gravity, then flipped, slid or
  resized to fit. They form chains and are dismissed by a press outside the
  chain. A popup never takes the keyboard and never appears in the window
  list. A notification toast is a sticky popup.

**Z-order** is in bands: background < bottom < windows < top < fullscreen
< overlay. Raises are relative within a band, so an app window never
crosses a shell band. Flatland's child order is the z-order.

**Each window is one frame transform** whose position is the sum of the
layout, an animation offset and a drag offset, each owned by one party.
Its children are, bottom to top: shadow, the app's viewport, title tile,
control-hover chip and focus ring. A move is one `SetTranslation`.

**Chrome.**

- The title bar is one atlas per window, sliced into caps, a stretchable
  middle and the title, so a resize re-rasterizes nothing.
- The focus ring and the shadow are shared pre-baked textures, nine-sliced
  per window. Focus changes are two opacity changes; the ring is the
  accent colour when focused.
- Rounded corners are an alpha mask, because Flatland clips only to
  rectangles.
- Apps that draw their own header (client-side decorations) get no title
  tile, only a move band. Fullscreen windows get no chrome.
- The control glyphs are cosmic-icons geometry, and metrics and colours
  are libcosmic's own, so server-drawn and client-drawn headers match.

**Presenting.** One present per frame signal, credit-gated and coalescing,
aimed at vsync. An idle desktop presents nothing. The top of each present
resamples the pointer, places the cursor and ticks the animations (one
tween per window property, retargeted rather than queued). A watchdog
reports a stuck pipeline; watchdogs report, they never recover.

**Input.** The window manager is the input authority:

- **Keyboard.** It holds Scenic focus permanently and runs an `input3`
  interposer. Hotkeys and keyboard layouts (with compose) are applied, a
  shell surface or the greeter can take the keyboard, and the rest goes to
  the focused window. Apps learn their focus through
  `WindowSelf.WatchFocused`.
- **Mouse.** It publishes an infinite hit region, receives every mouse
  event, draws the cursor (GNOME's Adwaita shapes, from SVG: the WM's own
  over resize edges and during drags, an app's over its content through
  `WindowSelf.SetCursor`, the arrow over shell surfaces)
  and re-injects each event into the right child through
  `fuchsia.ui.pointerinjector` with `EXCLUSIVE_TARGET`. Clicking anywhere in
  any window raises it, whatever drew it.
- **Touch** is not interposed.

**Sizing on Flatland is parent-authoritative.** The window manager creates
each child viewport and sets its size; the child renders to what it is
given, and Fuchsia's `GraphicalPresenter` carries no geometry. An app states
a preference through `WindowGeometryRegistry` or the preferred-size
annotations of `CreateToplevel` / `CreateTransient`, in logical units; the
window manager applies the display scale. A window's last size and position
are saved per account and win over the app's preference. Apps that state
nothing get a default size, a cascaded origin and a clamp to the work area.

**Interactive resize** keeps the viewport at its starting size and scales
it during the drag, committing the real size on release. Apps draw into a
grow-only buffer envelope, so a resize that fits costs no allocation.

**Multi-window and popups.** In-app menus, tooltips and libcosmic dialogs
draw inside the app's own surface and need nothing from the window manager.
A second toplevel window is a real window (`WindowSelf.CreateToplevel`); a
modal dialog is a transient window tied to its parent
(`CreateTransient`); a menu that must leave its window's rectangle is a
popup (`CreatePopup`). An applet's popup anchors under the applet because
the panel registers each applet's rectangle (`RegisterHostedSurface`).
Closing is arbitrated when the app asks to be (`WatchCloseRequested`), with
a deadline so no window becomes unclosable.

**The curtain.** While the session is logged out or locked, the window
manager shows the greeter over an opaque fill, lays out no window, refuses
popups other than the greeter's, sends every key to the greeter and makes it
the only pointer target. It is up until the accounts daemon first reports,
so it fails closed. The idle timer locks the screen and later turns it off.

**HiDPI.** One scale factor is applied to the configuration once. The
window manager cancels Scenic's global pixel ratio and works in device
pixels; scale-aware apps learn the factor from `WatchScale`.

**Resilience.** `camellia_supervisor` restarts the window manager if it
dies and relaunches the apps that were open.

---

## 5. Apps and rendering

**The runtime.** Apps are libcosmic applications on
`winit_fuchsia_runtime`, a Fuchsia backend for winit and softbuffer, so
libcosmic and COSMIC's iced build essentially unmodified
([LIBCOSMIC_FUCHSIA_PLAN.md](LIBCOSMIC_FUCHSIA_PLAN.md)). The runtime owns
the Flatland view, input, the window protocols, the theme, fonts, the
clipboard, drag-and-drop and the file chooser. A second, plain iced 0.14
backend (`iced_fuchsia`, with `hello_world_app`) is kept as a test fixture;
new work targets the libcosmic path.

| | toolkit | runtime | softbuffer | iced |
|---|---|---|---|---|
| libcosmic path (the product) | libcosmic | `winit_fuchsia_runtime` | `forks/softbuffer_cosmic` | libcosmic's iced fork |
| iced 0.14 path (test fixture) | iced 0.14 | `iced_fuchsia` | `forks/softbuffer` | vendored `iced_tiny_skia` |

**The client present pipeline.**

- A three-buffer sysmem pool, credit-gated and paced to vsync. Apps render
  straight into the shared buffer.
- Damage tracking and buffer age, so only changed pixels are rasterized.
- A grow-only envelope for resizes, backpressure on buffer acquisition, and
  hidden windows that release their buffers.
- A watchdog, and per-window fault isolation.

**Render backends.** Each app picks `cpu` (tiny-skia), `cpu+gpu` (wgpu on a
hardware GPU, else tiny-skia) or `gpu` at compile time. The applications
(Files, Text Editor, Settings, Store, file chooser) are `cpu+gpu`; the shell
stays on the CPU. The browser's pages are drawn by its web engine (below).

- **How the GPU path works.** wgpu's Vulkan backend runs on Fuchsia without
  a fork: frames are sysmem images shared with Flatland through
  `VK_FUCHSIA_buffer_collection`, handed over with semaphores imported from
  Zircon events.
- **Access.** An app gets the Vulkan loader only by declaring `render` in
  its `app.ron`.
- **On the emulator** apps skip software Vulkan and draw on the CPU (the
  browser's GPU build hands its pages to software Vulkan on purpose). On
  an Intel host's GPU (`--gpu host`, with Camellia's host Vulkan layer,
  `tools/aemu_host_layer/`) gfxstream gives the guest a hardware device,
  and the `cpu+gpu` apps draw with it at 60 fps.
- **On the Intel NUC** Mesa's Intel Vulkan driver currently lacks a Fuchsia
  (Magma) backend, so apps there also draw on the CPU until it is ported
  (W6).

**Web content.** Demo: Camellia Browser is a libcosmic toolbar over a page
drawn by Chromium's WebEngine, the platform's prebuilt `context_provider`
in `core`. The browser creates the web context itself and hands it a
service directory holding only the protocols WebEngine's manifest shards
name; Camellia's own protocols never reach the engine. The page is a child
view the app embeds under its own window, so its in-window menus draw over
the page; the runtime re-injects the pointer into it and forwards the
window's keys, because the window manager routes input only to the
window's own view. The browser ships twice: a CPU build, and a GPU build
that always asks the engine for Vulkan, software Vulkan included, so the
two can be compared on hardware.

**Colour.** Images are `B8G8R8A8` sRGB; Scenic decodes them to linear,
composites and re-encodes, so `SetOpacity` is linear and animated opacity
is corrected for perception. tiny-skia's byte order differs from
`B8G8R8A8`, and one helper converts it.
[documentation/c0_color_blend_policy.md](documentation/c0_color_blend_policy.md)
is normative.

**Smoothness without a GPU.** Motion (open, close, minimize, snap, workspace
switch, fades) is Flatland transform, scale and opacity changes driven per
frame, not re-rasterization, so it needs no GPU in the apps. What remains
for the GPU is blur and per-pixel shader effects. Flatland cannot express
blur, so blur behind a window needs the window manager to composite on the
GPU, a design that follows the NUC's Vulkan driver.

---

## 6. Settings, theme, fonts and assets

- **Settings.** `camellia_settings` serves the configuration (`Config`:
  compiled-in defaults under deep-merged overrides) and the theme (`Theme`:
  COSMIC's dark and light builders and the mode) by hanging get. Everything
  applies live except the display scale.
- **Three layers:** defaults, then the machine, then the logged-in user.
  Machine keys (the display, and anything that names a component run with
  privilege) need an admin. Without a login, writes go to the machine
  layer. The greeter always sees the machine's theme, never a user's.
- **Theme reach.** Apps receive the theme through libcosmic's own
  system-theme channel. The window manager overlays a typed chrome table
  from the same snapshot, so chrome and apps derive from the same inputs.
- **Fonts.** `camellia_font_server` serves `fuchsia.fonts.Provider` from a
  curated collection: IBM Plex Sans (interface) and JetBrains Mono by
  default, Plex's script families as fallback ahead of Noto, and a library
  of sans, mono and serif families. Clients register the whole collection
  lazily, one shared memory object per file mapped on first use, and no
  font is compiled into any binary. Users can install their own fonts.
- **Language and region.** Each account orders its languages; the time zone
  and the login screen's language are the machine's. `camellia_settings`
  writes them through to the platform's `fuchsia.settings.Intl`, and
  everything reads them back from `fuchsia.intl.PropertyProvider`. An app gets
  a POSIX locale environment before `main` (`camellia_posix_locale`) and the
  time zone files (`camellia_zoneinfo`), so a ported app needs no change. Camellia's own text is in Fluent catalogues
  (`camellia_l10n`), whose formatter writes dates, times and numbers as the
  first language does. A language change relaunches the shell at once and
  reaches an app at its next start.
- **Assets.** The COSMIC symbolic icons (`camellia_icons`) and the
  wallpapers (`camellia_wallpapers`) are routed read-only directories,
  shipped once and read at run time.

---

## 7. Users, storage and app delivery

Fuchsia has no ambient filesystem, no home directory and no user switching.
**The session is the broker**: a user's data is a directory capability
served by a Camellia component, and an app sees exactly the directories
routed or handed to it. A `fuchsia.io` channel cannot be escaped with `..`
and rights only attenuate, so scoped access is safe by construction.

**Accounts.**

- **One unlocked user at a time;** switching user means logging out.
- **An encrypted Fxfs volume per user,** its keys served by a per-user
  crypt instance that `camellia_accounts` runs. The volume key is wrapped by
  a key derived from the passphrase with Argon2id. Security rests on the
  passphrase (there is no hardware binding yet).
- **At logout** the user layer is destroyed, every app is asked to close,
  the volume is shut down and the keys are wiped. Inspect audits that
  nothing of the user remains.

**Files.**

- **Access is decided by where a file is.** Each app has a hidden folder
  (`/data`) and a visible one (`/documents`, shown in Files under
  Application Data), both per-app storage capabilities, so the component
  framework does the isolation.
- **Shared folders.** Music, Pictures and Videos are shared: the Files app
  reads and writes everything, and other apps reach a media folder only by
  a permission.
- **Handing over files.** Open With hands a named app one file. The system
  file chooser shows an app only the folders its request names and returns
  paths inside them; it grants nothing.

**Permissions** are capabilities routed to one app.

- **Declared.** An app declares in its `app.ron` what it needs, each with a
  reason: a media folder, read-only or writable, the network, or running
  web content (Chromium's `ContextProvider`, executable memory, input into
  its own embedded views, and WebEngine's platform dependencies — the
  browser's).
- **Decided per account.** An image app keeps what its image version
  declares; installing from the Store is consent; a permission new in an
  update waits for the user; Settings > Apps switches each.
- **Enforced by routing.** The app host attaches the grants at launch as
  dynamic offers. An app without a grant has no such folder or protocol in
  its namespace, so there is no run-time check to get wrong. Apps get no
  other platform authority beyond audio and codecs. Executable memory is
  also allowed by the system's security policy, named per app id, so the
  grant alone is not enough.

**App delivery.**

- **The repository.** Camellia's one signed (TUF) repository holds the
  system image, the apps and a signed catalogue. Everything a working
  image needs is in base and changes only by system update. The
  applications ship in cache as `fuchsia-pkg://camelliadesktop.org/...`,
  preinstalled and updatable.
- **Pinning.** `camellia_store` pins the version each account runs, using
  pkg-cache's upgradable packages, set at every boot. A launch runs the
  pinned version, offline too, resolved by pkg-cache's full resolver.
- **Updating.** Installs and updates fetch only changed blobs and apply on
  the app's next launch. The store checks for updates itself (strictly
  newer versions only) and stages system updates behind "Restart to
  update".
- **Self-description.** Each package describes itself in `data/app.ron`:
  its listing, icon, file types and permissions. Publishing is described in
  [camellia_store/README.md](camellia_store/README.md).

---

## 8. Reuse and licensing

COSMIC ([pop-os/cosmic-epoch](https://github.com/pop-os/cosmic-epoch)) has a
polished dock, launcher, notifications and applets, but its licences split
cleanly:

| Permissive: used directly | GPL-3.0: behavioural reference only, unless ported as a separate component |
|---|---|
| libcosmic, cosmic-config, cosmic-theme (MPL-2.0) | cosmic-panel, cosmic-applets, cosmic-launcher, cosmic-notifications, cosmic-applibrary, cosmic-osd, cosmic-workspaces |
| COSMIC's iced fork (MIT), cosmic-text (Apache-2.0) | cosmic-comp, cosmic-session, cosmic-settings, cosmic-greeter, cosmic-idle |
| pop-launcher, cosmic-bg, cosmic-randr (MPL-2.0) | apps: cosmic-files, cosmic-edit, cosmic-term, cosmic-store, cosmic-player |

**The premium look lives in the permissive toolkit,** which Camellia uses
directly. A COSMIC shell app is mostly libcosmic widgets wired to Linux
services (D-Bus, Wayland protocols, `.desktop` files), and that second half
has to be rewritten for Fuchsia anyway. So:

- **Shell components are Camellia's own code, built on libcosmic**
  (BSD-licensed), with the GPL apps as a behavioural reference, never a
  source. This covers the panel, dock, launcher, notifications, the OSD and
  every applet.
- **Whole applications may be ported under the GPL** when that saves real
  work. Each one stays GPL-3.0, lives in `third_party_patches/forks/`, is
  built from `//src/camellia` (never `//third_party`), and runs as its own
  component that talks to everything else over FIDL. The GPL does not cross
  that process boundary. Files (cosmic-files, which also provides the
  system file chooser) and the Text Editor (cosmic-edit) are ported this
  way. Porting is described in [LIBCOSMIC_APPS_PLAN.md](LIBCOSMIC_APPS_PLAN.md).
- **Assets are bundled with attribution.** The COSMIC icons (CC-BY-SA-4.0),
  the wallpapers (CC BY-SA and NASA media) and the fonts (SIL OFL,
  Apache-2.0) are credited in [NOTICE](NOTICE). Share-alike binds only the
  assets, not the code.

[LICENSE](LICENSE) states which licence covers what.

---

## 9. Where it runs

- **The emulator (FEMU)**, where Camellia is developed and tested: in
  software rendering, or on an Intel host's GPU (§5).
- **The appliance image** (`appliance/`), a very early alpha for trying
  Camellia: a USB stick image for ordinary x86-64 PCs. Debian drives the hardware, and AEMU runs the same Fuchsia
  image fullscreen on the PC's GPU, so Camellia reaches hardware Fuchsia
  has no drivers for. Its boot menu adds a Try mode and, on an operator's
  own images, a Developer mode. Through the emulator, GPU-rendered apps
  are slow; it is not the direction, Fuchsia on the hardware is
  ([documentation/h0d_appliance_live_image.md](documentation/h0d_appliance_live_image.md)).
- **Fuchsia on the Intel NUC11**, the bare-metal target: installed, or
  live from USB, at 4K. Its display runs through the firmware's
  framebuffer, and apps draw on the CPU until Mesa's Intel Vulkan driver
  is ported (W6).

---

## 10. Not in scope, and open questions

**Not in scope:**
- an on-screen keyboard and IME text entry, which typing Chinese, Japanese
  and Korean needs (the platform's IME service is
  unused under Camellia's keyboard interposer);
- accessibility;
- screen capture;
- Wayland app compatibility;
- multiple seats;
- more than one unlocked user at a time.

**Open:**
- performance at 4K on the Intel NUC (the CPU-raster budget, and whether
  the GPU path is needed for headroom), followed by the NUC's Vulkan driver
  and blur;
- the appliance on more machines than one Intel laptop, and on AMD and
  Nvidia GPUs;
- multiple displays;
- Wi-Fi;
- a clipboard between web pages and the system (WebEngine has no clipboard API
  in this release).

[ROADMAP_WM.md](ROADMAP_WM.md), [ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md)
and [LIBCOSMIC_APPS_PLAN.md](LIBCOSMIC_APPS_PLAN.md) track them.
