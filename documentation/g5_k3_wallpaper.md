# G5 + K3 -- the wallpaper layer (`camellia_bg`) and the bundled wallpapers

**Status:** DONE -- built, unit-tested and QA'd on FEMU 2026-09-13 (§9); the
Settings page's chooser is hand-verified by the operator (§9.2). Depends on
E1 (shell surfaces, the `background` band), G3 (`camellia.settings.Config`),
G6 (the Settings application), K1 (the asset-package pattern). All done.

## 0. Facts (verified in source, 2026-09-13)

1. **E1 already has the band and the launch path.** `Layer::parse` accepts
   `"background"` (`layout/stacking.rs:67`), `attach_order` emits the
   `Background`/`Bottom` band *before* every window frame
   (`layout/shell.rs:318-337`), and a `[[shell_surface]]` entry is launched into
   the WM's `#shell` collection by `sync_shell_surfaces` with a `ViewProvider`
   + `CreateView2` contract every Camellia client implements. What E1 lacks is
   an **anchor that covers the display**: `Anchor` is `Top|Bottom|Left|Right`
   and `anchored_rect` has no case for "all of it" (`layout/shell.rs:27-49,
   218-251`).
2. **The hit list prepends every shell surface** (`viewport.rs:249-250`,
   "shell surfaces first, so one wins an overlap with an app window"). That
   is right for the `Top`/`Overlay` bands and **wrong for a surface below the
   windows**: a display-sized surface listed first would take every press on
   the desktop away from the window under it.
3. **`overlay_theme` paints every shell surface's backdrop with the header
   colour** (`wm.rs:1105-1107`), unconditionally. A wallpaper wants no filled
   rect beneath it (§3.4), so the overlay must respect an empty `background`,
   which E1 already documents as "paint nothing".
4. **The `image` crate is already in the tree with `jpeg` + `png`** -- vendored
   at 0.25.10 as libcosmic's dependency, built with `--cfg=feature="jpeg"`
   and `"png"` (`third_party/rust_crates/BUILD.gn:15222-15253`) and **compiled
   into the iced renderer** (`iced_tiny_skia`/`iced_graphics`/`iced_widget`
   all carry `feature="image"`), so `cosmic::widget::image` decodes a JPEG in
   the Settings application today. It has **no public `group("image")`**
   (`visibility = [":*"]`), so `camellia_bg` cannot name it until it is
   promoted to a direct dependency of `//third_party/rust_crates/Cargo.toml` --
   the D1 `lilt` recipe (`third_party_patches/README.md`, "Deps named only to
   emit a public GN group").
5. **A directory capability from a dynamic child cannot be statically
   routed.** The roadmap's "ship the wallpapers with `camellia_bg`" would put
   the files in a `#shell` collection member, and the Settings application
   (`#privileged`) could not be offered them. K1's shape -- a **static**
   session child exposing a read-only directory (`camellia_icons/meta/
   camellia_icons.cml`) -- is what lets two consumers read one blob.
6. **`Config` is unprivileged and meant for shell components**
   (`settings.fidl:34-40`: "routed to the window manager (and to any shell
   component that reads a settings section of its own)"), but the WM offers
   it onward to `#privileged` only (`camellia_wm.cml`, the G6 block). The
   provider stores and merges documents without interpreting them, so a
   section the WM does not know is carried, not refused
   (`settings.fidl:27-31`; `AppConfig` has no `deny_unknown_fields`).
7. **cosmic-wallpapers is not one licence.** The repository's `LICENSE` is
   CC-BY-SA-4.0, but its README licenses each file separately: the
   System76-made images are **CC BY 4.0**, the NASA/ESA photographs are under
   NASA's media guidelines or ESA's CC BY 4.0. Every JPEG is 3840x2160 --
   exactly the NUC's panel -- and the JPEGs are git-LFS objects (the raw
   GitHub URL returns a pointer; `media.githubusercontent.com` returns the
   bytes).
8. **B8's goldens are unaffected by construction**: the harness's override
   store sets `shell_surface: []` (`testing/golden/config/golden.ron`), so no
   wallpaper surface is launched under a golden and the desktop stays the C0
   filled rect.

## 1. Goals & Non-Goals

### Goals

- A wallpaper behind every window, on every workspace, below every shell
  surface, in the `background` band -- chosen from a bundled set, with a
  scaling mode (zoom / fit / stretch), from the Settings application.
- Bundle a small default set of cosmic-wallpapers with per-file attribution
  in `NOTICE`, in one package, exposed as a routed directory (K3).
- The compositor stays out of it: **the WM decodes nothing and allocates
  nothing** for the wallpaper. A JPEG decoder in the compositor is a crash
  surface the WM's "cosmic-text and nothing else that draws" floor exists to
  keep out, and E1 was built precisely so a shell component can be a
  separate process, Flatland session and failure domain.
- Idle cost zero: a wallpaper that is on screen presents nothing (B4's
  zero-work-when-idle property, in a client).

### Non-Goals

- Per-workspace or per-display wallpapers (G2), slideshows / rotation,
  user-supplied files (no file picker on the platform yet -- the same gap G6
  records for theme import), gradients, dark/light-filtered sets. cosmic-bg
  has all of these; the *config shape* below leaves room for them and builds
  none.
- A desktop right-click menu or any pointer behaviour on the wallpaper (§3.6).
- Blur behind translucent surfaces (H3 / W0).

## 2. Architecture & topology

```
camellia_session
├── camellia_wallpapers      static child (K3): /pkg/data/wallpapers -> `wallpapers` dir
├── camellia_settings        Config.Watch -> (background: (wallpaper, scaling))
└── camellia_wm
    ├── desktop.rs           C0's filled rect, unchanged, beneath everything
    ├── #shell
    │   ├── camellia_panel   (E2)
    │   └── camellia_bg      G5: a shell surface, anchor "fill", layer "background"
    │        reads /wallpapers/<file>, watches Config, presents one image
    └── #privileged
        └── camellia_settings_app   reads /wallpapers/index.ron + thumbs/, writes Config
```

Data flow: the Settings app writes `(background: (wallpaper: "x"))` with
`ConfigManager.Set`; the provider merges and publishes; `camellia_bg`'s
`Config.Watch` fires, it re-reads the index, decodes the file, scales it to
its viewport and presents. The WM sees the same document and ignores the
section. Nothing new crosses the WM.

### 2.1 Why a shell surface and not `desktop.rs`

The alternative -- the WM allocating one display-sized image and decoding
into it, as it does the cursor atlas -- is fewer moving parts and was
rejected for three reasons. (1) **Failure domain**: a malformed file, a decoder
bug or a 4K decode that takes a second on FEMU would be *in the compositor*;
as a shell surface it is a child with E1's backoff relaunch and its own
Flatland session. (2) **The WM's dependency floor**: G4.1 and C2 transcribed
SVGs by hand rather than link `resvg`; linking `image` + `zune-jpeg` into
the WM is the same trade in the wrong direction. (3) **It is what E1 was
for** -- the `background` band has been in `attach_order` since 2026-08-29
with nothing in it; this is its first occupant, and it proves the band under
a real workload (D2e's inherited "no window passes under the panel" check has
a bottom-side twin now: no window ever passes *under* the wallpaper).

### 2.2 Why the assets are their own package

§0.5. Also K1's economics: one content-addressed blob per file, read by two
components, no copy in any package that uses them. The thumbnails are
derivatives (downscaled, §7) and live beside the originals so the Settings
application never decodes a 4K JPEG to show a 384-pixel chip.

## 3. Design

### 3.1 `Anchor::Fill` (E1 amendment)

A fifth anchor, `"fill"`: `anchored_rect` returns the display rect; `size`
and `margin` are ignored; `reserve()` is **0 whatever `exclusive_zone`
says** (a surface that covers the display cannot reserve an edge, and a
config that tried would push every window off screen); `place_all`'s
corner pass ignores it; `effective_struts` skips it. `Anchor::parse("fill")`
is the only new spelling.

### 3.2 The hit list splits by band (E1 amendment)

`shell_hit_windows` becomes two: surfaces in `Top`/`Overlay` stay **before**
the windows, surfaces in `Background`/`Bottom` go **after** them. This is the
hit-test twin of `attach_order`, stated where E1 stated the first half. With
§3.6 the wallpaper is not in either list today, but the split is the
correctness condition for the band and is what a future `Bottom` surface
(a desktop widget) needs; it is cheaper to state now than to rediscover.

### 3.3 `overlay_theme` respects an empty backdrop (E2 amendment)

`spec.background = hex(header_bg)` only when `spec.background` is non-empty.
E1's documented meaning of empty is "paint nothing"; the theme overlay was
overriding it because no surface had ever asked for nothing.

### 3.4 `camellia_bg`

A raw Flatland client in `shell_stub`'s shape (`ViewProvider` ->
`CreateView2` -> `GetLayout` hanging get -> present on change), plus a
`Config.Watch` pump. State is `(viewport size, background config)`; either
changing rebuilds the picture:

1. Resolve `background.wallpaper` against `/wallpapers/index.ron` (§3.5).
   Empty, or a name the index does not have, means **no image**: the root
   transform has no content and the WM's desktop colour shows through. That
   is what makes the existing "Desktop colour" setting the solid-colour case
   rather than a second colour authority: `desktop_bg` stays the one colour,
   and a wallpaper is a layer over it.
2. Decode the file with `image` (`jpeg`/`png`), then compute the
   **placement** (pure, `camellia_wallpapers::placement`): `zoom` crops the
   source to the viewport's aspect and scales it to cover; `fit` scales the
   whole source to fit and centres it, and the letterbox is **not painted** --
   the image is allocated at its fitted size and translated, so the bars are
   the desktop colour by omission, with no coupling to the theme; `stretch`
   maps the whole source onto the whole viewport. Placement is
   `{ crop: (x, y, w, h) of the source, dest: (x, y, w, h) in the view }`.
3. Resize the crop to `dest` with `image::imageops::resize` (bilinear:
   `FilterType::Triangle` -- a downscale from 4K to 1080p wants an area
   filter more than a sharpening one), write BGRA rows into a
   **single-buffer sysmem collection** allocated at `dest` size honouring the
   negotiated stride (the cursor atlas's exact sequence, `cursor.rs:84-160`),
   `CreateImage` + `SetContent` + `SetTranslation(dest.x, dest.y)`, present.
   The previous image and collection are released *after* the present that
   replaces them, so a change never shows a frame of desktop.
4. Nothing else presents. A viewport resize is rare (display change); a
   config change is a user act. Between them the component holds one mapped
   VMO and does nothing.

Pixels are sRGB bytes straight from the decoder into a `B8G8R8A8` buffer,
which Scenic declares sRGB and decodes on sample (C0 decision 8 applies to
`SetSolidFill`, not to images). Opaque, so blend mode is the default `Src`.

**Cost model.** Decode of a 4K JPEG is ~25 MB of RGB transient, the resized
1080p frame 8 MB, the VMO 8 MB; the transients are dropped after the upload.
The work is on the component's own thread and the WM never waits for it --
the surface is parked until its `ViewRef` resolves and simply appears when
the first present lands (E1's rule). Decode, resize and upload times are
logged and exported in Inspect (`root/wallpaper/{name, decode_ms, resize_ms,
upload_ms, presents_total}`), because FEMU's numbers will be the worst it
ever sees and H0 wants the NUC's.

### 3.5 The index

`/wallpapers/index.ron`, shipped with the assets:

```ron
[
    (name: "webb-inspired", file: "webb-inspired-wallpaper-system76.jpg",
     title: "Webb inspired", credit: "System76 (CC BY 4.0)"),
    ...
]
```

`camellia_wallpapers` (a small library crate beside the package) parses it
and owns the placement arithmetic, so `camellia_bg` and the Settings
application read one file the same way and neither hard-codes a filename.
Thumbnails are `thumbs/<file>` at 384x216.

### 3.6 Pointer: the wallpaper is not a target

The wallpaper is excluded from the hit list entirely (`shell_hit_windows`
skips `Anchor::Fill`), so a press on the desktop stays `HoverTarget::Desktop`
and routes to the WM exactly as before G5 -- `Mod`+drag's desktop route, the
popup dismissal arithmetic and the C6a latch are untouched. When a desktop
menu is wanted (E4-adjacent), §3.2's below-band list is where it goes, and
the surface needs an `injection_view_refs` entry like every other target.

### 3.7 Configuration and the Settings application

A new section in `defaults.ron`, owned by `camellia_bg` (the WM ignores it):

```ron
background: (
    // A name from /wallpapers/index.ron, or "" for the solid desktop colour.
    wallpaper: "camellia-dark",
    // "zoom" fills the display and crops; "fit" shows the whole image with
    // the desktop colour either side; "stretch" ignores the aspect ratio.
    scaling: "zoom",
),
```

and a seventh `[[shell_surface]]` entry: `url` = `camellia_bg`, `anchor:
"fill"`, `layer: "background"`, `exclusive_zone: 0`, `background: ""`. The
Settings application's Appearance page gains a **Wallpaper** section: a row
of thumbnail buttons (a "None" chip first, showing the desktop colour), the
selected one ringed, its title and credit as the caption; and the scaling
dropdown as an ordinary schema row. `background.scaling` is a `Row`;
`background.wallpaper` has a custom editor and is listed as such for the
bijection test. "Reset this page" restores both.

### 3.8 Routing (least privilege)

| Capability | From | To | Why |
|---|---|---|---|
| `wallpapers` dir | `#camellia_wallpapers` | `#camellia_wm` (offer-through only; the WM does not `use` it) | the two consumers are WM children |
| `wallpapers` dir | `camellia_wm` parent | `#shell`, `#privileged` | `camellia_bg` reads files; the Settings app reads the index and thumbnails |
| `camellia.settings.Config` | `camellia_wm` parent | `#shell` (new) | `camellia_bg` watches its section; §0.6 says this is what `Config` is for. It is read-only. |

`camellia_bg` uses `Flatland`, `sysmem2.Allocator`, `composition.Allocator`
(all already offered to `#shell`), `Config`, the directory, and Inspect. No
input, no fonts, no `WindowSelf`.

## 4. Protocol budget

No FIDL change. The wallpaper choice rides `camellia.settings.Config` as a
section, which is the protocol's stated purpose for shell components.

## 5. Performance

- WM: zero. No allocation, no raster, no new per-frame call. The band
  reorder already runs; one more child in it.
- `camellia_bg`: one decode + resize + upload per change; zero presents at
  rest; one 8 MB VMO (1080p) / 33 MB (4K) resident, which is the display's
  own size once and the price of a wallpaper anywhere.
- Settings app: thumbnails at 384x216, decoded by iced's image cache once per
  handle.

## 6. Security

The wallpaper component reads a read-only directory and a read-only config
stream and draws into its own view. It can crash without consequence (E1
backoff), cannot see input, and holds no capability a panel does not.

## 7. Files

- `camellia_wallpapers/` -- `BUILD.gn` (library + assets package),
  `src/lib.rs` (index, placement, tests), `src/main.rs` (the directory
  exposer, `camellia_icons`'s), `meta/camellia_wallpapers.cml`,
  `wallpapers/{*.jpg, *.png, thumbs/, index.ron, LICENSE, README.md}`,
  `wallpaper_sources.gni`.
- `camellia_bg/` -- `BUILD.gn`, `meta/camellia_bg.cml`, `src/main.rs`
  (bootstrap, the two pumps, the present loop), `src/picture.rs` (decode,
  scale, the sysmem buffer, the Flatland image).
- `camellia_wm/src/layout/shell.rs` (`Anchor::Fill`), `shell.rs` (hit split),
  `wm.rs` (`overlay_theme`), `meta/camellia_wm.cml` (offers).
- `session/meta/camellia_session.cml`, `session/BUILD.gn` (the new child).
- `camellia_settings/data/defaults.ron`; `camellia_settings_app/src/
  {schema,pages,main}.rs` + `meta/*.cml`; `BUILD.gn` (groups).
- `third_party_patches/gen_camellia_wallpapers.sh` (download + thumbnails),
  `cargo-toml.patch` (the `image` promotion), `NOTICE`.

## 8. Testing

- Pure: `camellia_wallpapers` -- index parsing (a malformed entry is skipped,
  not fatal), placement for all three modes on wider, taller and equal
  aspects (crop stays inside the source, dest stays inside the view, zoom
  covers exactly, fit touches two edges and is centred, stretch is the view).
- WM: `Anchor::Fill` rect, zero strut whatever the zone, ignored by the
  corner pass; the hit list orders above-band before and below-band after
  the windows; `overlay_theme` leaves an empty backdrop empty.
- Settings app: the bijection test covers the two new keys; sections order.
- On device: §9.

## 9. Close-out (2026-09-13)

### 9.1 What was verified on FEMU

- **First launch, no code changes after the build.** `E1: launching shell
  surface camellia_bg` -> `6 bundled wallpapers` -> `background =
  BackgroundConfig { wallpaper: "webb-inspired", scaling: "zoom" }` -> `view is
  1920x1080` -> `picture 1920x1080 at (0, 0) -- decode 175 ms, resize 729 ms,
  upload 33 ms` -> `status ContentHasPresented`. The wallpaper is under the
  panel and, once a window was added, under the window and its shadow (the
  shadow is visible on the light pattern, which is C3 §11's backdrop argument
  made by a wallpaper). Colours are right (the Webb image reads blue, so the
  BGRA order is correct).
- **Live change**, via `settings-ctl config set '(background: (wallpaper:
  "cosmic-pattern-light", scaling: "fit"))'`: the layer re-decoded and
  re-presented within a second, no restart, the window stayed where it was.
  `"fit"` at 1920x1080 from a 3840x2160 source is the same rect as zoom
  (matching aspects), so the letterbox path is covered by the placement tests
  only -- there is no non-16:9 display here to try it on.
- **"None"** (`wallpaper: ""`): the image is released and the WM's mid-grey
  desktop colour shows, exactly as before G5. So the solid-colour case is the
  existing Desktop colour setting, as designed.
- **Idle cost is zero.** `root/wallpaper/presents_total` is exactly the
  rebuild count (`3` after three configuration changes, `4` after a reset)
  and did not move over a 10 s idle read. `failures_total = 0`.
- **B8: 10/10 crops at `worst=0`** after the change, with `--reset`.
- **`settings-ctl config reset`** returns to the packaged default and the
  wallpaper comes back -- the packaged `shell_surface` list carries the
  layer, so a device with no overrides gets it on the next session start.

### 9.2 What the operator's hand pass covers

No input can be synthesised on this FEMU, so these are the checks a script
cannot make; the Settings page in particular is unreached by anything but a
click on the panel's system menu.

1. Panel > System Settings > Appearance > **Wallpaper**: six thumbnails and a
   "None" chip in the desktop colour, the current one ringed in the accent,
   its title and credit under the row. Click another: the desktop changes
   within ~1 s (decode + resize on FEMU; the log line says how long), the
   ring moves. Click None: the desktop colour. The **Wallpaper fit** dropdown
   changes the mode (at 16:9 all three look alike; the arithmetic is what the
   unit tests pin). **Reset this page** puts `camellia-dark` / `zoom` back.
2. Open a window, `Mod+F`: fullscreen covers the wallpaper entirely.
   `Mod+Up`, snaps, `Mod+Space` tiling: the wallpaper is always under every
   window and never under the panel. `Mod+1..4`: it is on every workspace.
3. Click on the desktop: nothing happens, as before -- and a popup (the
   clock's) still dismisses on a desktop click.
4. `ffx inspect show core/session-manager/session:session/camellia_wm/shell:camellia_bg`
   after a minute of ordinary use: `presents_total` equals `rebuilds_total`.

### 9.3 Numbers

FEMU, 3840x2160 JPEG into 1920x1080: decode 115-175 ms, resize 514-729 ms,
upload 12-33 ms. The resize dominates and is `image`'s Triangle filter over
8.3 M output pixels on an emulated CPU; on the NUC's 4K panel the same files
need **no resize at all** (crop == dest, a copy), so the NUC number is the
decode alone. Memory: one 8 MB VMO at rest at 1080p (33 MB at 4K), the
decoded transients dropped after upload.

### 9.4 Things worth remembering

1. **A directory from a dynamic child cannot be routed statically** (§0.5).
   The roadmap's "ship them with `camellia_bg`" would have made the Settings
   app's thumbnails impossible; the assets are their own static child, K1's
   shape, for that reason and not for tidiness.
2. **The band split of the hit list was latent since E1.** Every shell
   surface was prepended, which is only correct for the bands above the
   windows. Nothing below the windows had ever existed, so nothing was wrong
   yet -- the same shape as E1 §10's fullscreen bugs, which were unreachable
   until the first strut. `Layer::is_above_windows` states the rule once.
3. **`overlay_theme` painted a backdrop nobody asked for.** E1 documented
   empty as "paint nothing" and no surface had ever said so; the first one
   found the overlay ignoring it.
4. **cosmic-wallpapers is licensed per file**, not per repository (§0.7).
   NOTICE and `wallpapers/README.md` credit each image separately.
5. **Decode off the loop.** `image` has no cancellation point; a 4K decode on
   the executor thread would stall the hanging gets for most of a second on
   FEMU. A `std::thread` plus a generation counter is the whole mechanism,
   and a superseded decode's answer is simply dropped.

## 10. The set, the default and the themes (2026-09-13, by request)

The operator replaced the initial set the same day: the System76 images
(the Webb-inspired default and the two COSMIC patterns) are out, two
**Camellia-made** wallpapers are in and are the defaults, and the Earth
photograph joins the three NASA files. Three things came with that:

1. **The Camellia wallpapers are CC BY-SA 4.0** (Camellia Project
   contributors) -- first party, but under a share-alike asset licence rather
   than the code's BSD, so they have their own NOTICE entry. Their masters
   are 7.5 MB / 6.4 MB PNGs, already at zip level 9 (a lossless re-encode
   gained 0.06%). The packaged files are the masters as **JPEG q95, 4:4:4
   chroma, full 3840x2160** -- 1.2 MB / 0.8 MB at 45.5 / 47.4 dB PSNR, which
   is under the visible threshold and, being soft gradients, banding-free at
   that setting. The masters stay in `camellia_wallpapers/masters/`, not
   packaged.
2. **`camellia-dark` / `camellia-light` are the default themes**
   (`State::default`, `BUNDLED` first). Each is the stock cosmic palette of
   its mode with `bg_color`, `primary_container_bg`, `neutral_tint`,
   `text_tint` and `accent` drawn from its wallpaper, round corners and
   libcosmic's standard spacing, gaps `(0, 8)` and `active_hint` 3. The
   light theme is the wallpaper's own blush (`#f6eef1` / `#edded6`, accent
   `#b14f7a`, darkened for contrast on light surfaces). The dark theme was
   retuned the same day by request: the backgrounds are pulled towards
   neutral and darker -- a warm near-black grey, `#262124` app and `#322a2f`
   container, so a window sits *on* the plum wallpaper rather than in it --
   and the accent is muted to `#c67a95`, in Rose Pine's family but
   distinctly Camellia's (measured on device: window body `#262124`, the
   ring the muted rose).
3. **B8's harness now pins `cosmic-dark`** in a `golden_theme.ron` store
   the way it pins its config deltas, because the goldens were captured under
   that palette and pin the *renderer*, not the palette of the day. A run
   without the pin is reported as not authoritative, as before for a config
   override.

The operator also retuned the packaged `scale.factor` (1.2 -> 1.35),
`animations.duration_scale` (5.0 -> 2.0, Epic D being complete) and the
directional bindings (`J`/`K`/`I`/`L` for left/down/up/right, in place of
vi's `H`/`J`/`K`/`L`); the WM's packaged-config test and the READMEs follow.

## 12. New wallpapers and retuned themes (2026-09-27)

The operator replaced both Camellia masters and asked for the themes to
follow. Re-encoded as before (JPEG q95, 4:4:4): dark 0.96 MB at 48.0 dB,
light 1.07 MB at 46.5 dB, thumbnails regenerated.

| | dark | light |
|---|---|---|
| wallpaper ground (measured) | `#010001`, rose glow `#4e202e`, lines `#c75d7b` | paper `#cfc7bb`-`#dbcfc4`, lines `#ba5773` |
| `bg_color` / `primary_container_bg` | `#161215` / `#211a1f` (deeper, between the black and the glow) | `#f3efe7` / `#e9e3d8` (bone and paper, not bright white; lighter than the wallpaper so windows lift off it) |
| `neutral_tint` / `text_tint` | rose, unchanged | warm taupe `#7a6e62` / charcoal `#4a3f3c` |
| `accent` | `#f7e062` (libcosmic's own `accent_yellow`) | `#ec84a0` |
| corners | slightly round | slightly round |

Slightly round is cosmic-theme's `Roundness::SlightlyRound`: `radius_xs` 2,
`radius_s` through `radius_xl` 8. The WM's window radius derives from
`radius_s` (+4) and stays **12**; popups and the control-hover chip follow
`radius_m` / `radius_xl` down to 8. The packaged `panel.opacity` is now 0.0
(the panel's fill fully transparent over the wallpaper) and `dock.opacity`
0.2; the WM's code defaults and the dock's own fallback moved with them, as
the packaged-config test requires. B8 pins `cosmic-dark` and its own config,
so the only golden this touches is the `dock` pill (its fill is 0.2 now) --
a packaged default changing, which the harness is designed to flag.

## 13. Second revision the same day

New masters again (dark 0.95 MB at 48.0 dB, light 1.09 MB at 46.5 dB); the
light ground is now a cool near-white, `#eceae8`. The themes followed, and
superseded §12's values:

- **Both:** `radius_s` 4, so a window's corner (libcosmic's `radius_s + 4`,
  mirrored by the WM for SSD windows) is 8 -- the same as a popup's. The
  Settings roundness preset still reads "Slightly round" (it classifies by
  `radius_m`); choosing that preset again restores `radius_s` 8 and 12 px
  windows.
- **Dark:** app `#0d1011`, container `#191d1e`, neutral tint `#8f9a9c`, text
  tint `#eef1f1` -- the complement of the wallpaper's rose rather than more
  of it (the first pass, `#161215` / `#2e2c2d` with rose tints, read pink and
  lilac); accent `#f8acbc`.
- **Light:** app `#f6f5f4`, container `#eceae8`, neutral tint `#6f6d6b`, text
  tint `#000000`. Text lightness is structural in cosmic-theme (`get_text`
  puts it 70 OKLab-lightness steps below its surface) and `text_tint` sets only
  hue and chroma, so a colourless tint is how text gets as dark as that rule
  allows -- a neutral grey below `#303030` here, pinned by the defaults test.

And **G5b**, a wallpaper per mode: `g5b_per_mode_wallpaper.md`.

**The desktop colour** (the solid fill behind the wallpaper, and all there is
before the wallpaper arrives at launch) now defaults to camellia-dark's deep
slate `#0d1011` instead of mid grey, in both places it is set: the theme
extension's `desktop_bg` (what reaches the screen) and the WM's
`theme.background_color` (the fallback when no provider answers). B8 pins the
old grey in `golden_theme.ron`'s `ext`, because a drop shadow is a
multiplicative darkening and all but vanishes over `#0d1011` (C3 §10) -- the
shadow crops would stop being able to catch a shadow regression. With the pin
all 14 crops stay at `worst=0`; no golden was regenerated.

The dark container then moved to a true neutral grey, `#191d1e` ->
`#1c1c1c` (same perceived lightness, the teal cast removed), by request; the
app surface stays `#0d1011`.
