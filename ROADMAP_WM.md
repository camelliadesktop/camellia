# Camellia roadmap — Window manager and shell

Open work on the compositor and shell side: `camellia_wm`, the shell fleet,
applets, platform polish, hardware, and the platform-services epics. Client
runtime, GPU port and internationalisation are in [ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md);
completed tasks are indexed in [ROADMAP.md](ROADMAP.md). Each task lists
**Why**, **Depends** and **Acceptance**. Every task lands with its scripted
test (a T3 scenario or a T4 e2e case) and keeps `testing/run_all.py` green.

## Guiding principles

- **Composite, don't repaint.** State changes are Flatland transform ops;
  rasterize only what changed.
- **One present scheduler.** Everything rides `OnNextFrameBegin` credits;
  never present without one. Idle is 0 presents/s.
- **Motion is a feature**: time-based, eased, present-synced.
- **No allocation storms**: bounded collections, no realloc per input event.
- **Reuse libcosmic (MPL); COSMIC shell apps (GPL-3.0) are behavioural
  references only** (SHELL_ARCHITECTURE.md §8). MPL libraries (pop-launcher
  matcher, cosmic-bg, cosmic-randr) may be forked.
- **Protocol budget.** Shell-to-compositor stays at four FIDLs:
  `camellia.window`, `camellia.notifications`, `camellia.clipboard` (B36),
  and `camellia.settings` in place of `camellia.theme`. New capabilities ride
  existing protocols. Off-axis system services (`camellia.accounts`,
  `camellia.files`, `camellia.apps`, like `camellia.settings` and
  `camellia.media.playback`) get their own, each with a privileged half routed
  only to the greeter / Settings / shell.
- **Measure** (Inspect + tracing) before tuning.
- Never let visual scope outrun the efficiency foundation; smoothness comes
  from the compositing/motion spine, not the GPU.

## Constraints (verified)

- Flatland sizing is parent-authoritative; preferred size arrives via geometry
  registration.
- Flatland has `SetOpacity`, `SrcOver`, rectangle-only `SetClipBoundary`,
  `SetScale` — no rounded clip, no blur, **no group opacity**.
- Mouse is WM-owned (infinite hit region + re-injection); touch is not
  interposed; the WM cannot see motion inside a client's widgets (app cursor
  shapes are a `WindowSelf` request, G4b). A grandchild
  view is a legal injector target (`Snapshot::IsDescendant` is transitive).
- `fuchsia.ui.shortcut` and `fuchsia.ui.clipboard` are removed;
  `camellia.clipboard` (B36) is modelled on RFC-0179.

## Verification gaps FEMU cannot close

- **Smoothness**: FEMU delivers ~11 Hz frame signals; motion and drag
  smoothness wait on **H0** (NUC, 4K @ 60 Hz).
- **Held modifiers from real hardware** (`Mod`+drag, B25): H0a.
- **CJK/emoji in SSD chrome**: no product client can set an arbitrary SSD
  title; revisit when the puppet grows an SSD mode.
- **Snap preview mid-drag** (B33): `wm-ctl input` releases on exit.
- **G1 "reads correctly"** and the **G5 wallpaper chooser**: judgement /
  needs Settings widget rects.

## Epic A — Foundations

- **A16 — `camellia_play`'s nested view receives pointer input** *(deferred:
  `camellia_play`'s controls now live in its own libcosmic UI around the nested
  video viewport, so the video surface itself has nothing to click).*
  `camellia_play` re-injects into the nested player view for presses inside it,
  reusing `winit_fuchsia_runtime::applet_input`'s routing. Pick up if it ever
  grows in-video overlays. **Acceptance:** a click reaches the nested player.

## Epic C — Chrome: the default theme

Phases A and B and the defaults rounds are done (ROADMAP.md). **Non-goal:
runtime blur** (Flatland has none; H3 is a design after W6).

- **Parked: C15a / C15 — wallpaper-through surfaces** (phase C). Not needed
  (operator decision, after C16's A/B: the hue-only hint is adequate).
  The design (one shared pre-blurred wallpaper image cropped under every
  window; libcosmic's frosted surfaces) is in git:
  `git show 41ba9ea:ROADMAP_WM.md`, Epic C.
- **Unscheduled:** an accent that follows the wallpaper (macOS
  "multicolor"), after C16; a high-contrast variant of each default theme.

## Epic E — Shell surfaces

E0-E6 are complete (ROADMAP.md). Unscheduled follow-ons, none planned:

- writable dock favourites (one `LibraryManager` verb);
- fuzzy launcher ranking and package-metadata discovery;
- the WM as a notification sender ("window not responding");
- Do Not Disturb as a settings key.

## Epic F — Applets

F0-F9 are complete (ROADMAP.md), F4b in part. Each applet is an ordinary
libcosmic app: a static child of the panel with its own offers and a
catalogue entry (F0), or an installed app's (F8). Copy
`camellia_clock_applet`.

**Open:**

- **F4b — Wi-Fi picker, finishing** (`documentation/f4_network_applet.md`
  §9.4). The section, model and wlancfg client are built and unit-tested.
  Remaining:
  - the password dialog for a new secured network;
  - verification on real Wi-Fi: scan, connect, forget, the toggle.

  **Depends:** H0a (FEMU has no Wi-Fi; the NUC's AX201 under Fuchsia is
  unverified).

**Follow-ups, verified on the NUC (H0a):**

- what the NUC's keyboard sends for mute and keyboard-page volume (F5 §2.5);
- **the ACPI power button**: x64 Fuchsia has had no driver for it since
  December 2023 (`dev-pwrbtn` removed, commit `63c2b21a594`), so the NUC's
  case button reaches nothing (F3 §9.4). Find out why it was removed, then
  port it to today's driver framework and x64 board driver (a blessed
  patch, offered upstream), publishing the HID "system power down" device
  that critical-services consumes and the accounts daemon already takes
  over (F3); nothing above the daemon changes. F3b's keyboard power key
  stays alongside it. It also makes QEMU's `system_powerdown` work (H0d
  §7.2). **Acceptance:** on the NUC one press opens "Shut down now?"
  (panel or greeter), as `power_key` does on FEMU;
- the display's own power-off (F3 §6);
- the doubled wheel event seen on FEMU (F5 §9.2).

**Follow-ups, unscheduled:**

- moving an applet to another group of the bar, in Settings (F9 orders
  within a group only);
- an output picker, once the platform has an API (F5);
- an inhibit, so a fullscreen video holds the screen on (F3);
- a greeter message after a refused restart (F7 §9);
- the F3 and F5 FEMU QA by hand (F3 §9.4, F5 §9.4);
- in the fork's iced `mouse_area`, `on_enter` is still published twice
  (F6 §6).

## Epic G — Platform polish

- **G2 — Multi-display**: per-display work areas, struts, placement.
- **G4c — A window that stops responding** (follow-on to G4b, done:
  documentation/g4b_app_cursor_shapes.md; its own design doc first). **Why:** the WM cannot tell a hung app from an idle one: input
  is injected without acknowledgement and an app's frames are its own
  Flatland session. **Scope:** a ping on `WindowSelf` (a hanging get the
  window answers with a pong), sent only when the user gives the window
  input or asks it to close, never on a timer; no pong within a few seconds
  shows the `wait` spinner over that window's content, and possibly a "not
  responding: Wait / Force quit" dialog on close. Only windows that subscribe
  are judged (Chromium and carnelian never are). The pong must be answered
  from the iced event loop, not the runtime's FIDL worker thread, or a
  frozen UI still answers. **Acceptance:** a puppet window that blocks its
  UI thread gets the spinner after the timeout and loses it when it recovers;
  an idle desktop sends no pings.
- **Unscheduled:**
  - **Typing Chinese, Japanese and Korean**: an input method (candidate
    window, composition), interposed through the WM; the text already
    displays. `documentation/a12_keyboard_layouts.md`, the deferred IME layer;
  - **a first-boot setup step** for the language and time zone (an admin sets
    both in Settings today): with P0d, for real devices.

G8 (language, region and time zone) and A12b (the keyboard indicator) are
done; what is left of internationalisation is ROADMAP_LIBCOSMIC.md, Epic N.

## Epic K — Assets: conventions

K1-K10 are done (ROADMAP.md); K11 is planned.

- Text is **IBM Plex Sans**, code **JetBrains Mono**, unhinted. Any font or
  rasterization change moves every text measurement: land it alone and
  re-bless only the text crops.
- A new family is a file in `camellia_font_server/fonts/` + a catalog line
  (+ a `groups` entry). An interface font needs every weight with italics, or
  one variable file per style; never mix a family's static and variable files.
- **K11 — Stem darkening, then Regular (operator decision).** Thicken glyph
  outlines slightly at small sizes, as macOS does, then return the interface
  weight from Medium to Regular. K5 left it out by choice. swash's
  `Render::embolden` and cosmic-text's `swash_image` are the one place
  titles, CPU-drawn and GPU-drawn apps share. The operator chooses the strength
  on screen; the goldens are re-blessed once, at the end.
- **Follow-ups, unscheduled:** persist the font server's index (cold boot is
  ~1 s with ~250 files; measure on the NUC first); expose a variable font's
  named instances in the picker; cosmic-text drives only `wght` (no `opsz`).

## Epic M — System monitor

M1 is done (ROADMAP.md).

- **Follow-ons** (m1 §8, §11, with their triggers):
  - measure the sampling costs on the NUC with H0 (FEMU: memory_monitor2's
    snapshot at 39-81 ms of CPU against a 50 ms budget, the job walk
    0.4-6.4 ms with processes against 1 ms) and settle the intervals;
  - the monitor in the scale matrix (`matrix.toml`), at the next change
    to its layout;
  - GPU utilisation, after W6, if the Intel driver exposes counters;
  - opening a Settings page from a notification or the monitor: one
    mechanism for the low-space warning, the Disk card and the Store's
    updated-apps notification (Epic P's "Open Store" action);
  - an install's size in the catalogue, so the store refuses one that
    would not fit (today the threshold alone; Epic P, catalogue format);
  - per-account quotas (Epic U): the low-space check already reads the
    account's volume, so a limited volume reports its own totals.

## Epic H — Performance hardening and hardware

**Hardware strategy (`documentation/h0d_appliance_live_image.md` §1):** Focus on
Intel x86-64 rather than ARM SBCs. Raspberry Pi is deprioritized (Pi 4 skipped
permanently for 4K @ 60 Hz limits; Pi 5 deferred as a later community port).
Path: **H0d** (the appliance image, done as a very early alpha for trying
Camellia on PCs people have, inside an emulator; ROADMAP.md) → **H0a/H0b/H0** (bare-metal Intel 11th Gen Tiger Lake
reference hardware: NUC 11 first, then one Tier-1 11th Gen laptop) → modern
Intel laptops (12th–14th Gen / Core Ultra: GuC, newer display PHYs, `iwlwifi`
AX211/BE200, UCSI, SOF audio).

- **H0u — Upstream the H0d fixes** *(backlog; send when convenient)*. Each
  patch leaves `third_party_patches/` once a release Camellia moves to
  carries it. Fuchsia changes go through Gerrit under the author's CLA:
  1. `intel-hda-qemu-codec.patch` (one line): first check Fuchsia `main`
     has not fixed it; the bug is the DML rename leaving the `intel_hda`
     bundle and the `driver_symbols` allowlist on the old manifest name
     (H0d §6).
  2. `goldfish-display-vsync.patch` (with `VsyncSchedule` tests): rebase
     onto `main`, send to the display team with the 29.5 -> 59.0 fps
     measurement (H0d §5.1).
  3. gfxstream (Android's gfxstream/AEMU, not Fuchsia): keep the host
     memory's caching on the address-space path and check host-pointer
     imports against `vkGetMemoryHostPointerPropertiesEXT` (H0d §4.6). The
     host layer works without it, so no rush.
- **H0a — NUC bring-up.** The standalone build and flash recipe are ready
  (`documentation/h0a_nuc_bringup.md`, README section 10); the device run is next.
  **Acceptance:** `camellia_session` + two apps at 4K on the NUC;
  `ffx inspect` / `ffx trace` reachable; recipe documented.
- **H0b — Live USB stick** *(P0 & P1 done; NUC run next)*. Boots Camellia from
  a RAM disk in the ZBI (`netboot_mode`) on any EFI x64 machine, offline,
  without touching the internal disk: a `camellia_live` override plus
  `tools/mklive.py` (writes the stick with `zircon_r` + `zircon_a` and
  recovery-only `durable_boot` so `system-update-committer` no-ops and never
  touches the internal SSD). Verified under QEMU + OVMF (P1); NUC P2/P3 run
  next. H0c (install to disk via the paver) follows. **Acceptance:** boots
  offline on the NUC, survives the stick being pulled, 20 consecutive boots,
  internal SSD untouched. `documentation/h0b_live_usb.md`.
- **H0 — Real-hardware checkpoint.** NUC (primary, 4K) first; VIM3 (reduced
  resolution) after B14. 4K quadruples the raster/copy budget (~33 MB per
  full BGRA frame). Re-run the B4 drag measurement first with
  `--categories gfx,scenic,camellia`. **Acceptance:** frame-time/raster
  numbers at native resolution for idle, drag-move, focus flicks and N
  windows (header counters `header_*_rasters_total` / `header_bytes_written_total`:
  a resize moves none); **which path Scenic composites on** at 4K (display
  planes, or its Vulkan renderer -- on the NUC today lavapipe, the CPU) and
  its frame times; a go/adjust decision (shrink chrome, coarsen damage, or
  start W6, the Intel Vulkan driver: ROADMAP_LIBCOSMIC.md, Epic W).
- **H1 — Frame-budget QA**: 60 fps with many windows + drag + animations; no
  missed credits.
- **H2 — Allocation discipline**: regression guard against per-event realloc.
- **H3 — Blur.** W0-W5 put wgpu in the apps, but Flatland has no blur, so
  window blur needs the WM to composite (part of) the scene on the GPU
  itself: a design of its own, after W6 gives the NUC a hardware GPU.
- **H4 — Soak/crash testing**: hours of resize/move/launch; sysmem and memory
  stable.
- **H6 — Performance-regression suite.** Scripted T3 scenarios (drag-move,
  focus flick, workspace switch, N-window launch) reading B7/A10 histograms;
  p95 frame time / bytes written / stalls per target, baselines in-repo,
  joins `run_all.py`. Stall gating per B4's two regimes (`present_frame_gated`
  is pacing, never failure). **Acceptance:** disabling a damage bound fails
  it; clean runs pass reproducibly. `documentation/h6_perf_regression_suite.md`.
- **H7b — Keep apps alive across a WM restart** *(not scheduled; H7 is
  done)*. A
  blessed `element_manager` change (do not drop an element when its
  presenter dies; re-present its view to the next one) and per-window view
  re-creation in the client runtime.
- **H9 — Pointer protocol V2 for the mouse, not touch** *(gated).*
  `MouseSourceV2` pushes events under a 150-event credit window instead of
  V1's hanging get, which only flushes while a `Watch` is outstanding — so V1
  couples sample availability to the WM's own scheduling while it is in
  `build_frame`. Mouse V2 is a transport choice for the desktop's single input
  hot path. **Touch stays V1**: `TouchSourceV2` has no gesture
  disambiguation and a11y augmentation is V1-bound. **Gated** on an H0
  baseline (the benefit is jitter under load, invisible on FEMU) and on V2
  leaving `@available(added=NEXT)`. **Scope:** swap `mouse_source` for
  `mouse_source_v2` in the WM's `ViewBoundProtocols`; rewrite the mouse pump
  as an event stream with proactive `AcknowledgeEvents`; make credit
  exhaustion a watchdog input. **Acceptance:** an NUC A/B of sample staleness
  and drag smoothness, or closed as not worth it with the numbers.

## Platform services — accounts, storage, app delivery

**Shared shape:** no ambient filesystem, so the session is the capability
broker. A user's data is a directory capability served by a Camellia
component; apps see only what is routed or handed to them.

**Decisions:** one unlocked user at a time (switching = logout: components
destroyed, volume locked, keys zeroized); **per-user Fxfs encrypted volumes**;
**the initial release is password-only on every device, the NUC included**
(decided): Argon2id protects the volume key on its own, users set
passphrases, not PINs, and the UI says there is no hardware binding; fTPM
binding (U3) is post-release hardening, added by re-wrapping without a
reformat; new off-axis FIDLs `camellia.accounts`,
`camellia.files`, `camellia.apps`; apps install system-wide, the installed
list is per user; a self-hosted TUF repository with root keys in the image.

### Epic U — Users and accounts

U0-U2 and U4-U8 are done (ROADMAP.md): accounts, encrypted per-user
volumes, the user layer, greeter and lock, per-user state, Settings >
Accounts, the logout audit.

- **U3 — TPM 2.0 binding on the NUC** *(post-initial-release hardening,
  decided)*. Seal a per-account secret to the fTPM with a password
  policy and anti-hammering, combined with the Argon2id key, so short PINs
  become safe and a moved disk is useless. Likely starts with a CRB `fuchsia.tpm`
  IMPL driver (Intel PTT is CRB; the tree has only `tpm-lpc`, U0 §2.5), then
  `src/security/lib/tpm`. Needs the U1 recovery key first: an fTPM clear or
  BIOS update would otherwise destroy every account. **Acceptance:** the disk
  moved to another machine cannot be unlocked with the right password.
- Follow-ons: fast user switching, guest account, quotas.

### Epic S — Storage and files

S0-S6, S6d and S6e are done (ROADMAP.md): the file model, the files service, Open With,
the Files app in the user layer, the system file chooser (S3 = B35; the
Text Editor), file associations, the Trash, Recents, and drag-and-drop
within an app and across apps. S5 (the Files app) was pulled forward as S3.2.

- **Drops on the panel and the desktop** (unscheduled; S6e did the dock):
  only once something on them stands for an app or a folder.
- **Share sheet** (deferred): send a file or text to another
  app (mail, chat, transfer), distinct from Open With's edit in place. Waits
  for apps to share to (Epic P).
- **S7 — Cloud sync** (deferred; a local sync agent mirroring a folder).

### Epic P — App delivery

Fuchsia already provides content-addressed, TUF-verified, differential,
atomic package updates; the store is a **policy layer** over `pkg-resolver`
and `pkg-cache`. Base packages change only by system OTA.

**Decisions (`documentation/p0_software_delivery_spike.md`):**
one TUF repository on `camelliadesktop.org` (Cloudflare R2) for the image,
the apps and the catalogue; pkg-cache's **upgradable packages**
(`PackageCache.SetUpgradableUrls`, routed to the session on eng/userdebug)
are the installed set, owned by a boot-time `camellia_store` in base;
everything a functioning image needs (the session and its subpackages,
the greeter, the shell fleet, the Settings app) is **base** and updates by
OTA; the applications, demo apps included, ship in **cache** under
`fuchsia-pkg://camelliadesktop.org/` (preinstalled, updatable without OTA); Camellia is the update checker
(`product_provided`: the stock one reboots unasked) and drives
`fuchsia.update.installer` for "Restart to update"; one publisher, one
`alpha` channel, keys encrypted on the build machine with root backed up
offline; apps may later release independently, gated by a system range in
the catalogue.

P0-P7c are done (ROADMAP.md): the store daemon and its pins, app
metadata and icons, the catalogue, per-account installs and uninstall, the
Store app, automatic updates, per-app permissions as dynamic offers with
consent, Settings > Apps, and no ambient authority for apps. How to
publish new app versions, new apps and system images today (to a local
test repository) is `camellia_store/README.md`, "Publishing".

- **P0d — Release configuration** *(next, before real devices)*. A
  `userdebug` Camellia product config: our root and repository configs
  (`camelliadesktop.org`, its staging name, and `fuchsia.com` for the
  update package's contents) with the R2 mirror; `PackageCache` for the
  store as a product policy (not the eng patch); a `major.minor.patch`
  product version, which automatic system updates need; no synthetic
  input, no devhost keys, **no test tools in base** (SEC3 finding 14:
  `camellia_power_ctl`, `camellia_shell_stub` and the other `*_ctl` and
  fixture packages leave `base_packages.gni`'s release list; the shell
  stub also connects to `WindowSelf` directly, against H7's rule; with
  `store-ctl` goes the only client of the store's `Installer` -- `Install`
  by URL and M1's `SimulateFreeSpace` -- so its route goes too, or the
  release store stops serving it). M1's platform routes are eng-only
  patches today: the System Monitor's `RootJobForInspect` and
  `MemoryMonitor` need a product policy for userdebug, and its
  ArchiveAccessor, archivist's unfiltered pipeline, may want a
  Camellia-only filtered one (m1 §6, §8).
  G8c's timekeeper settings (`//local`'s `_camellia_timekeeper`) move into
  the product config, and the time source is chosen: the platform's default
  asks `clients3.google.com` at boot and hourly (g8_n0 §20).
  Developer overrides cannot carry
  `tuf_config_paths` (a list), hence a product config. **Acceptance:** a
  userdebug image updates itself and its apps from
  `pkg.camelliadesktop.org` with no developer tooling.
- **P0c — Publishing pipeline** *(before real devices)*: `tools/release.py`
  (build, publish, sign, the catalogue **with its `system` release** --
  `make_catalog.py` has no input for it yet -- and upload to R2: blobs
  before metadata, cache headers) and `tools/repo_gc.py` (delete blobs
  outside the live set, dry-run first); timestamp re-signing on a
  schedule. **Acceptance:** a release from one command; an old version's
  blobs leave R2 and nothing a device needs does.
- **P8 — Release channels** *(deferred: one channel while
  everything is early alpha)*. `beta` and `stable` as repository paths
  under one root, switched from Settings through `RepositoryManager`
  (P0 §6.5). Picked up when there is a second channel.
- **Follow-ons** (recorded in the close-outs, with their triggers):
  - grants for camera, microphone and removable drives, with the hardware
    (the P7b mechanism);
  - `Catalog.List` paging (one FIDL message holds ~200 apps; before the
    catalogue nears that, P6b review);
  - pruning catalogue icons of apps that left the catalogue; an "Open
    Store" action on the updated-apps notification;
  - an end-to-end test of picking a file from a **granted** media folder
    (needs a library app that declares a folder and opens a dialog; P7);
  - not yet exercised on a device: an automatic system update (needs P0c
    and P0d), Remove update from Settings, an app declining a restart;
  - publisher signing, paid apps, user-added repositories.

### The browser

BR0-BR3, BR5, BR6, BR8 and BR9 are done (ROADMAP.md); open items are
collected in `documentation/br_backlog.md`.

- **BR4 — Sign-in popups as windows.** A page's `window.open` ("Sign in
  with Google") does nothing: no `PopupFrameCreationListener` is set, so
  the engine drops it. Each popup `Frame` gets its own window with a
  toolbar-less page, closed when the page calls `window.close()`. BR8 made
  child viewports, pointer routing and the key sink per window, which this
  needed. **Acceptance:** a sign-in popup opens as a window, takes input
  and closes itself (`documentation/br3_browser_security_profile.md` §6).
- **BR7 — A full-featured browser** *(plan)*: build WebEngine from source
  and extend it with a small `camellia.web` protocol the engine calls on
  the app (file upload, downloads, dialogs, the clipboard), the engine
  shipped from Camellia's repository; tabs, history and bookmarks in the
  app first. Options and stages: `documentation/br7_full_browser_plan.md`.

## Recommended sequencing

1. **H0a now** (Intel NUC 11 bring-up; the H0d appliance is done as an alpha),
   then **H0** on the NUC; **H6** locks in the baseline. H0's Scenic and 4K
   numbers decide W6 (ROADMAP_LIBCOSMIC.md: optional VIM3 leg W6v, a one-week
   spike W6a, then the Intel driver W6).
2. **Shell fleet:** complete but F4b, which follows H0a.
3. **Text:** K11 (stem darkening, then Regular), on the emulator, in
   parallel with the NUC work; the full golden suite runs before it starts.
4. **Platform services:** P0d and P0c (release config, publishing) before
   real devices; P8 when there is a second channel; U3 after the initial
   release.
5. **Scale and hardening:** G2, H1/H2/H4; H9 only after H0 (then B24); A16
   when needed; H3 after W6.
6. **The browser:** BR4, then BR7's stages, when the browser is next
   taken up.
