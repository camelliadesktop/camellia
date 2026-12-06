# G1 — HiDPI / UI scaling

Status: **design (phase 1) complete**, 2026-08-30. The four open questions were
put to the operator and answered the same day; §12 records the decisions and the
options that were rejected, and the body of this document is written to the
answers.

Roadmap entry: ROADMAP_WM.md Epic G — *"honor `device_pixel_ratio` from
`GetLayout`; chrome, fonts, masks, shadows crisp at any scale. Acceptance: no
blur/aliasing at 1x/1.5x/2x."* This document narrows that to what the platform
can actually deliver, which is not what the roadmap line assumed.

---

## 0. What `device_pixel_ratio` actually does (read this first)

The roadmap said "honor `device_pixel_ratio` from `GetLayout`". Three facts,
verified in Scenic's source, change the shape of the task:

1. **It is one global number, not a per-view one.** `LayoutInfo.device_pixel_
   ratio`'s own doc comment says it is "defined by the sizes and scale
   transforms of the parent", but the implementation ignores the parent
   entirely: `LinkSystem` holds a single `std::atomic<VecF> device_pixel_ratio_`
   (`src/ui/scenic/lib/flatland/link_system.cc:32`), stamps it into *every*
   `LayoutInfo` it ever sends (`link_system.cc:47`, `:286`, `:299`), and
   `UpdateDevicePixelRatio` broadcasts a new value to every view in the scene
   graph at once (`link_system.cc:270-286`, with an in-tree
   `TODO(https://fxbug.dev/42059985): This assumes the same DPR for every
   client`). **A parent cannot give one child a different DPR from another, and
   the window manager cannot use it to tell an application what scale to draw
   at.** Any per-window scale has to travel on our own channel.

2. **It comes from the display, via `scene_manager`.** `SceneManager::new`
   computes `DisplayMetrics::pixels_per_pip()` from the `display_pixel_density`
   structured-config value plus a viewing distance, and calls
   `FlatlandDisplay.SetDevicePixelRatio`
   (`src/ui/lib/scene_management/src/scene_manager.rs:563-571`). Scenic then
   applies it as a `glm::scale` at the display root
   (`flatland_display.cc:176`) and reports the *logical* (= physical / DPR)
   size to the root view. On `workbench_eng.x64`/FEMU today it is **1.0**, so
   `camellia_wm`'s `layout_info.logical_size` is 1920x1080 physical pixels and
   the WM's coordinate space is already the display's pixel grid.

3. **It is not a UI-scale knob for us.** It is a platform-owned, per-product
   number derived from density heuristics; it moves the whole scene graph's
   scale, and if it were ever > 1 the window manager's own chrome would be
   **upscaled by Scenic**, i.e. blurred — the exact defect G1 exists to
   prevent. So the WM must *compensate* for a non-unit DPR rather than
   consume it.

G1 is therefore two separate things wearing one name:

- **The UI scale** — a configurable, possibly fractional factor that makes the
  whole desktop bigger. This is what the operator asked for and is the bulk of
  this task.
- **DPR compensation** — one `SetScale(1/dpr)` on the WM's root transform, so
  the WM always renders 1:1 with physical pixels no matter what the platform
  decided. A no-op today (dpr = 1) and one line of insurance for the NUC's 4K
  panel (H0), where a product config may well set `display_pixel_density`.

---

## 1. Goals

1. `camellia.toml` carries one **`scale`** value, fractional allowed (1.0, 1.2,
   1.5, 2.0), that scales the whole desktop's user interface.
2. **All WM-drawn chrome is crisp at any scale**: title bars, title text,
   window controls, corner masks, the C5 accent ring, the C3 drop shadow, the
   G4 cursor atlas, the desktop background. Crispness is by **re-rasterization
   at the scaled size**, never by stretching a 1x bitmap — every one of those
   surfaces is already generated procedurally at an exact size, which is what
   makes this affordable.
3. **libcosmic applications** (`cosmic_hello_app`, `cosmic_gallery_app`) and
   **iced applications** (`hello_world_app`) render their content at the scale,
   natively and crisply, ideally with **no change to the application's own
   source**.
4. **E1 shell surfaces** (the stub today, E2's panel next) are laid out and
   drawn at the scale: a 32-unit panel is 38 physical pixels at 1.2, and its
   own content is crisp because it is a Camellia client like any other.
5. **Foreign / non-scale-aware applications keep working**, under an operator
   choice: either the WM scales their content with a Flatland transform
   (correct size, soft pixels), or it ignores the scale for them entirely
   (native size, crisp, small). Their **SSD chrome is scaled either way** —
   title bar, title text and controls — because that is the WM's own ink.
6. At `scale = 1.0` the desktop is **bit-identical** to today. B8's ten goldens
   pass at `worst = 0`; this is the C5a acceptance shape and the cheapest proof
   that a pervasive refactor changed nothing.

## 2. Non-goals

- **Per-window and per-display scale.** One scale for the desktop. Per-display
  is G2's problem and Scenic's global DPR is evidence the platform is not ready
  for it either.
- **Live scale switching.** D4: a scale
  change takes effect on session restart, because applications read the scale
  once at start-up and a chrome tile is allocated once at insert (C2 §9's
  `title_bar_height` gotcha, at every window's expense).
- **Automatic scale from display density.** No DPI sniffing, and no `"auto"`
  spelling. The value is the operator's, per the request (D2).
- **Scaling the mouse cursor's *motion*.** Pointer travel is physical.
- **A `camellia.theme` FIDL** (G3b). Scale rides an existing protocol.

---

## 3. The model: three coordinate spaces, named once

| Space | Unit | Who works in it |
|---|---|---|
| **Design units** | "logical pixels at scale 1" | `camellia.toml`, every number a human types, `WindowGeometryRegistry` preferences |
| **Device pixels** | one physical display pixel | `camellia_wm` internals — every `Rect`, every buffer, every Flatland coordinate, the pointer stream, `window_states.json` |
| **Client logical** | a client's own drawing unit | inside an application, `= device / scale` when the client is scale-aware |

Two conversions, and only two:

- **`device = round(design * scale)`** — applied **once**, at the config
  boundary (`CamelliaWm::apply_config`), where `ThemeConfig` is copied into
  `ChromeConfig` and the shared textures are baked. Nothing downstream of that
  function ever multiplies by the scale again. This is the whole design: the
  WM's existing physical-pixel machinery is untouched, and G1 becomes a change
  to *the numbers it is handed*.
- **`client_logical = device / scale`** — applied inside the client runtime,
  as winit's scale factor. iced already multiplies `window.scale_factor()` by
  the application's own `scale_factor()` into its viewport
  (`iced/winit/src/application/state.rs:37-52`), so a scale-aware client needs
  the number and nothing else.

The WM keeps working in device pixels because that is what it already does,
and because the alternative — a logical-unit WM with a scale transform on the
root — is exactly the blurry-chrome defect.

### 3.1 Dataflow

```
   camellia.toml                       Scenic / scene_manager
   [scale] factor = 1.2                display_pixel_density -> DPR (1.0 today)
        |                                        |
        v                                        v
   AppConfig.scale ------------------> CamelliaWm::apply_config <-- layout_info.device_pixel_ratio
        |                                        |                        |
        |                                        |                        +-> root SetScale(1/dpr)
        |                        design -> device (one multiply, rounded)      (no-op at 1.0)
        |                                        |
        |                          +-------------+---------------------+
        |                          v             v                     v
        |                   ChromeConfig   shared textures        layout gaps,
        |                   (metrics)      (corner mask, ring,    struts, shell
        |                                   shadow, cursor)       surface sizes
        |                                        |
        |                                        v
        |                                  every existing consumer, unchanged
        |
        +--> camellia.window/WindowSelf.WatchScale() -----------------+
                                                                      |
   +------------------------------------------------------------------+
   |
   v
 winit_fuchsia_runtime / iced_fuchsia bootstrap
   |                                        |
   v                                        v
 winit-fuchsia Window::scale_factor()   iced Viewport::with_physical_size(.., scale)
   |                                        |
   v                                        v
 libcosmic app (unmodified)             iced app (unmodified)
```

---

## 4. Window-manager side

### 4.1 The one seam

`wm.rs::apply_config` (currently ~lines 1540-1690) already is the single place
that turns `ThemeConfig` into `ChromeConfig` and re-bakes the corner mask, the
ring texture and the shadow texture. G1 adds one line at the top —

```rust
let s = self.ui_scale();          // config scale, clamped, finite
```

— and wraps each numeric copy in `scale_px(value, s)`
(`(v as f32 * s).round() as u32`, saturating). A new pure module
`camellia_wm/src/render/scale.rs` owns `UiScale` (a validated newtype), the
rounding helpers `scale_px` / `scale_i32` / `scale_f32`, and the clamping
policy — so the rounding rule is stated once and unit-tested, rather than
being twelve `as u32` casts.

`corners::scaled_radius(radius, scale)` — the seam C2 deliberately left, called
with `1.0` since 2026-08-24 (`wm.rs:1579`) — is finally called with the real
scale. It is already written and already tested.

### 4.2 What scales, and what does not

**Scaled (design units -> device pixels):**

| Value | Why |
|---|---|
| `title_bar_height`, `close_button_size`, `control_icon_size`, `close_button_inset`, `control_spacing`, `title_padding`, `csd_drag_band` | chrome ink and its hit targets |
| `corner_radius` (via `scaled_radius`), `ring_width`, `floating_border` | must move together — the ring fills the gutter the border reserves (C5) |
| `shadow_margin`, `shadow_offset_y` | the blur is regenerated, never stretched |
| `title_font_px` | float, **not** rounded — cosmic-text takes an `f32` and B6's cache is keyed on it |
| `grab_margin`, `hover_hysteresis` | they guard visual affordances that just grew; keeping them fixed would make a 4-px handle a smaller *fraction* of a 5-px ring |
| `[layout] inner_gap`, `outer_gap`; `[struts] *` | desktop composition, same visual language |
| `[[shell_surface]] size`, `margin`, `exclusive_zone` | a 32-unit panel is 38 px at 1.2, and E1's strut arithmetic then follows for free |
| G4's cursor atlas `CELL` (28) and its stroke widths | the atlas is rasterized **once at bring-up** (1.32 ms for 8 shapes), so a scaled atlas is free; a stretched one would be the only blurry thing on screen |
| `WindowGeometryRegistry.RegisterPreferredGeometry` w/h, and `camellia:preferred_*` annotations | a client asking for 800x600 means 800x600 of *its* units |

**Not scaled:**

| Value | Why |
|---|---|
| `double_click_slop_px`, `drag_slop_px`, `double_click_ms`, D7's resample tunables | pointer *feel*, measured in physical travel and real time; a person's hand does not scale |
| Opacities, colours, `duration_scale` | dimensionless |
| `/data/window_states.json` | device pixels, written and read in the same space; a scale change makes remembered geometry read large or small, which is honest and self-correcting on the next move (see §9 risks) |

**Clamped:** `MAX_CORNER_RADIUS = 32`, `MAX_RING_WIDTH = 16`,
`MAX_SHADOW_MARGIN = 48` size the shared textures, which are allocated once at
bring-up for the largest shape a theme may ask for. They stay **absolute
device-pixel ceilings** rather than growing with the scale: today's defaults at
2.0 land at radius 24, ring 8 and shadow margin 48 — the last exactly at the
cap — so the whole acceptance range fits, and raising them would cost every
desktop a 2.4 MB shadow texture to serve a scale nobody has asked for. Above
2.0 a shadow margin clamps, which is a shadow that stops growing, not a wrong
one; the existing overflow behaviour (WARN, keep the previous texture) remains
the backstop. `UiScale` clamps the factor itself at
`MAX_SUPPORTED_SCALE = 3.0`.

### 4.3 DPR compensation

At bring-up, and on any `GetLayout` change, the WM reads
`layout_info.device_pixel_ratio`. If it is not (1,1):

- multiply `logical_size` by it to get the device-pixel display rect;
- `SetScale(1/dpr, 1/dpr)` on the WM's **root transform**, so the WM's
  coordinate space becomes the physical pixel grid and Scenic's display-level
  scale is exactly undone;
- log it once at INFO.

This is orthogonal to `[scale] factor` and multiplies with nothing: the UI
scale is the operator's, the DPR is the platform's rendering transform, and
after compensation the platform's is invisible (D2).

**Camellia clients must ignore `LayoutInfo.device_pixel_ratio` entirely** —
after compensation it describes a transform that is no longer in their
ancestry. §0 fact 1 is why it could never have been the transport anyway. This
is stated in the FIDL doc comment for `WatchScale`.

### 4.4 What does *not* change

Nothing in `layout/`, `render/hover.rs`, `frame.rs`, `chrome_tile.rs`,
`ring_tile.rs`, `shadow_tile.rs`, `injector.rs`, D1/D2's transitions or D7's
resampler. They all consume `ChromeConfig`/`ChromeMetrics` and device-pixel
`Rect`s, and they keep doing so. That is the point of putting the multiply at
the config boundary: **G1 is a change of inputs, not of machinery.**

---

## 5. Application content

### 5.1 Scale-aware clients (both Camellia runtimes)

The mechanism (D1) is **runtime-transparent**:

- `winit-fuchsia`'s `Window::scale_factor()` returns `1.0` today
  (`forks/winit_cosmic/winit-fuchsia/src/window.rs:106`). It returns the
  Camellia scale instead, carried in the existing `WindowState` beside `size`
  and `focused`. `register_window(koid, callbacks, initial_size)` grows a
  `scale` argument.
- iced computes its viewport as `window.scale_factor() * application.
  scale_factor()` (`iced/winit/src/application/state.rs:37-52`) and re-reads it
  on `ScaleFactorChanged`. So **`cosmic_hello_app` and `cosmic_gallery_app`
  need no change at all**: layout, fonts, icons and the CSD headerbar all come
  out at the scale, crisp, because libcosmic re-lays-out in logical units and
  rasterizes into a physical-pixel buffer that `winit_fuchsia_runtime` already
  sizes from the WM's viewport.
- `cosmic::app::settings::scale_factor(v)` — the API the operator found —
  stays available as a **per-application multiplier on top**, which is exactly
  its upstream meaning. We do not use it for the system scale, because it is a
  per-app constant compiled into each binary and would have to be edited in
  every application we ever ship.
- `iced_fuchsia` has the same seam: `program.rs` hard-codes `scale_factor: 1.0`
  in its `Viewport`. It takes the fetched scale — for the viewport, for the
  logical size it builds the `UserInterface` at, and for the renderer style
  (which is what `iced_winit` passes too) — and `hello_world_app` needs no
  change either. It has one thing the winit path gets for free: iced's winit
  integration converts pointer positions to logical coordinates using the scale
  factor, and `iced_fuchsia` decodes Fuchsia's pointer events itself, so
  `IcedInputState` carries the scale and divides every sample by it. A scaled
  interface whose hit-testing is still in device pixels is a desktop where
  every click lands above and left of where it looks.

The scale is fetched **before** `winit_fuchsia::register_window`, which is
already on the async bootstrap path (`winit_fuchsia_runtime/src/lib.rs:290`),
so a hanging-get await costs one round trip at start-up and nothing after.

Two fork files change (`winit-fuchsia/src/{lib,window}.rs`) plus
`iced_fuchsia`, and both forks must be re-blessed per
`third_party_patches/README.md`. **No `Cargo.toml` change**, so no
`fx update-rustc-third-party` gates (C1b's shape).

### 5.2 Foreign / non-scale-aware clients

An application that never calls `WatchScale` draws in whatever units it likes
into the device-pixel viewport the WM gives it — so at `scale = 1.5` its UI is
2/3 the size it should be. `[scale] content_mode` picks the
behaviour, and **the default is `"none"`** (D3):

- **`content_mode = "none"` (the default)** — the viewport is the full device
  rect, no scale transform, the client draws at 1:1. Small but crisp. Nothing on
  screen is ever soft unless the operator asks for it, and it is the right
  answer for `camellia_play`, whose content is video: a video is
  resolution-independent and upscaling it twice is strictly worse.
- **`content_mode = "flatland"`** — the WM gives the child a viewport whose
  `logical_size` is `device / scale` and puts `SetScale(scale)` on the
  viewport's transform inside the C5a frame. The client renders a small,
  correctly-proportioned UI and Scenic upscales it: right size, soft pixels.
  Pointer input is correct for free — the WM injects in its own view's
  coordinates with an identity `viewport_to_context_transform` (G4,
  `injector.rs:38-41`) and Scenic composes the view-tree transform into the
  `viewport_to_view_transform` clients already honour, so the extra scale is
  accounted for by the platform. (QA item: verify on device; this is the one
  claim in G1 that rests on Scenic doing the composition, and E1 §3.3 is the
  standing reminder that a plausible platform claim can be false.)

**Chrome is scaled in both modes.** The title bar, its text and the controls
are the WM's own ink and never enter this decision; only the *client's*
viewport does. That is what the operator asked for and it falls out of the
architecture — the two are separate surfaces under one C5a frame.

**A scale-aware client is exempt from `content_mode` automatically.** It says
so by calling `WatchScale`: the WM records the caller's koid in one
`scale_aware` set and never applies a Flatland content scale to it, whatever
`content_mode` says (D3).

That set needs **no `pending_*` parking**, unlike C1b's titles and C6's
decorations, and the reason is worth stating because it looks like the same
race: those two are applied *when the declaration arrives*, so a declaration
that arrives before the `ViewRef` resolves has nowhere to go. This one is read
*at layout time* — and a window whose `ViewRef` has not resolved has not been
laid out either. The koid is recorded early and consulted late, so the race
cannot arise. (The set is still bounded by `MAX_PENDING_TITLES`, for the same
reason those maps are: a client sending junk koids must not grow WM memory.)

### 5.3 E1 shell surfaces

A shell surface is `ViewProvider` + `CreateView2` + `GetLayout` and nothing
else (E1 §7.6), so a panel written with libcosmic is a scale-aware client by
§5.1 with no extra work. Its *placement* — `size`, `margin`, `exclusive_zone`
— is scaled at the config boundary with everything else (§4.2), so the strut
arithmetic, `root_rect()` and every A6 consumer follow unchanged.

`WindowSelf` is **already offered into the `#shell` collection** — E1 offered
both it and the privileged `WindowManager` there, "so a shell surface can also
behave as a window client" — so G1 needs no manifest change at all. (The design
originally claimed the opposite; checking `camellia_wm.cml` was cheaper than
being right.)

---

## 6. API & protocol

No new protocol — the four-FIDL budget is respected. One method on the
existing unprivileged `camellia.window/WindowSelf`:

```fidl
/// Reports the desktop's UI scale factor: how many physical pixels the client
/// should draw per logical pixel of its own layout.
///
/// Hanging get, with the same contract as `WatchFocused`: the first call on a
/// connection returns the current value immediately; each subsequent call
/// blocks until it changes.
///
/// A client **must not** use `fuchsia.ui.composition/LayoutInfo.
/// device_pixel_ratio` for this. That field is a single global value derived
/// from the display and broadcast unchanged to every view in the scene graph;
/// it cannot express a window manager's scale, and Camellia's window manager
/// compensates for it on its own root so that it describes a transform which
/// is no longer in a client's ancestry.
///
/// Calling this also **declares the caller scale-aware**: the window manager
/// stops compensating for the caller's content with a Flatland scale, because
/// the caller is about to do it properly.
strict WatchScale(struct {
    view_ref_koid uint64;
}) -> (struct {
    scale float32;
});
```

The koid is present so the declaration in the last paragraph has a subject, and
so a future per-window or per-display scale is a change of *value*, not of
signature. A hanging get rather than a one-shot getter for the same reason —
D4 makes the value constant for a session, so in practice the get parks and
never fires again — one channel per client, which is what `WatchFocused`
already costs per window.

Server side is `snapshot.rs` / `hanging_get.rs` / `self_requests.rs`,
unchanged in shape — E0 built the machinery and C6c's `WatchState` is the
worked example to copy.

---

## 7. Performance impact

- **Steady state: zero.** The scale is a multiply performed once per config
  load. No hot path gains an instruction; no per-frame code sees the scale at
  all.
- **Raster cost grows with `scale^2`**, which is inherent to drawing more
  pixels. Concretely at 2.0: the corner mask 12->24 px radius (a 24x24 alpha
  quadrant), the ring texture 65 KB -> ~260 KB, the shadow texture 264 KB ->
  ~1 MB (257x257 -> 513x513 at the 48-px cap), the cursor atlas 1.32 ms ->
  ~5 ms, all **once at bring-up or config reload**. D3a's header atlas grows
  with the title strip; its per-frame cost is still zero for a drag, because
  D3a's slice arithmetic is scale-agnostic.
- **Glyphs:** shaping and rastering at `14 * scale` px is a different cache
  key, so a scale change is one cold cache — B6's LRU absorbs it. No new
  allocations on the hit path.
- **IPC:** one extra `WatchScale` round trip per client at start-up, plus one
  parked channel per client for the life of the process.
- **Memory:** the shared texture allocations above, once, desktop-wide.

## 8. Security & sandboxing

`WatchScale` is on `WindowSelf`, which is already routed to every element and
now additionally to `#shell`. It discloses one desktop-wide float that is
visible in every pixel on the screen. No new capability, no new component, no
manifest change beyond the `#shell` offer of an existing protocol.

---

## 9. Risks and known traps

1. **The packaged-config trap, for the fifth time.** `[scale]` is a new block;
   a device with an existing `/data/camellia.toml` will not have it, and the
   file is copied once and never re-synced. It defaults to 1.0, so the
   *behaviour* is right — but an operator who edits the packaged file and sees
   nothing happen is hitting C2's, B8's, C6a's and E1's trap again. The QA
   script deletes the device copy.
2. **Rounding is a policy, not an accident.** `round()` at the config boundary,
   once. `title_bar_height = 47` at 1.2 is 56, not 56.4 propagated into six
   consumers that each round differently. This is why `render/scale.rs` exists
   and why every consumer keeps taking `u32`.
3. **Odd-scale asymmetry.** At 1.5, `ring_width = 4 -> 6` and
   `floating_border = 4 -> 6` stay equal (C5's standing requirement) only
   because both scale through the same helper. A test pins
   `ring_width == floating_border` after scaling whenever they were equal
   before.
4. **Remembered geometry is in device pixels.** After a scale change,
   `window_states.json` restores windows at their old physical size, so at
   scale 2.0 a window that "felt right" comes back looking cramped. Options
   were: version the file by scale, rescale on load, or leave it. **Leave it**
   — the file records where the user put a window, the user is present, and
   silently moving windows on a config edit is worse than a window that is the
   size it was.
5. **A live scale change is not free**, which is why D4 says restart. A chrome tile is allocated
   once at insert, so a *larger* `title_bar_height` clips until the window
   reopens (C2 §9). The honest live implementation re-allocates every
   chrome tile, which is a different and larger task; a reload logs
   "scale changed; restart the session" and applies everything else.
6. **B8's goldens are captured at 1.0 and must stay bit-identical.** If they
   churn, something scaled that should not have. Per D3a §15, an atlas-origin
   change moves antialiased pixels even when nothing visible changed — so at
   1.0 the multiply must be exactly the identity, which is why `scale_px` is
   `round`, not `ceil`, and why `UiScale::is_unit()` short-circuits the DPR
   compensation and the content-scale transform entirely.
7. **Fractional scale and the one-texel mid.** D3a's `MID_GUARD = 3` protects a
   one-texel sample from filter bleed. A fractional destination width makes
   Scenic's filtering *more* likely to sample off-centre, not less; the guard
   is already the fix, but the 1.2/1.5 QA pass must look at a title bar's
   middle for a seam.

---

## 10. Testing (phase 3)

Pure unit tests, no device:

- `render/scale.rs`: rounding, clamping, non-finite and non-positive input
  (`scale = 0` and `NaN` fall back to 1.0, matching `scaled_radius`'s existing
  policy), `is_unit()`.
- `apply_config` at `scale = 1.0` produces a `ChromeConfig` **equal** to
  today's — the identity property, asserted directly.
- `ring_width == floating_border` is preserved across scaling.
- Scaled values are clamped to the texture ceilings, and the ceilings are
  allocated for `max_supported_scale`.
- `layout::shell`: a scaled `[[shell_surface]]` spec produces scaled struts and
  a scaled placement rect; work-area arithmetic is unchanged.
- Preferred-geometry scaling: a client's 800x600 becomes 960x720 at 1.2.
- `content_mode`: the pure decision function
  `content_scale_for(mode, scale, scale_aware) -> Option<f32>` — `None` for a
  scale-aware client and for `"none"`, `Some(scale)` otherwise, and always
  `None` at `scale = 1.0`.
- Hanging-get: `WatchScale` returns immediately on first call and parks after
  (copy C6c's `WatchState` tests).

## 11. QA on FEMU (phase 4)

1. **Identity.** `scale = 1.0`: run B8's harness. Ten crops, `worst = 0`.
   Anything else is a regression, not a tolerance question.
2. **1.5 and 1.2.** Screenshot a titled SSD window and a CSD libcosmic window
   side by side and measure, per C2 §10's method rather than by eye:
   title-bar height, control pitch, glyph ink extent, ring width, corner arc.
   Each must be `round(design * scale)` within a pixel, and glyph stems must
   be *thicker in ink*, not blurrier — the K2b §9 lesson is that a font stack
   degrades silently and only ink measurement proves anything.
3. **Crispness.** Zoom the capture: chrome edges must be hard. A soft edge
   means something was stretched, which means a texture was not re-baked.
4. **Panel.** E1's stub at `size = 32`, `scale = 1.5`: exactly 48 rows of
   `#1b1b1b`, and a maximized window stops at row 48.
5. **Applications.** `cosmic_gallery_app` unmodified at 1.5: every widget,
   font and icon larger and crisp; the CSD headerbar matching the SSD titlebar
   next to it. `hello_world_app` (iced) the same.
6. **Foreign content.** `content_mode = "flatland"` on a client with
   `WatchScale` stubbed out: correct size, soft pixels, and **pointer input
   still lands where it looks like it should** — click each of its widgets.
   Then `"none"`: small, crisp, pointer still correct.
7. **Cursor.** Shapes at 1.5 are larger and hard-edged, and the hotspot is
   still on the pixel the pointer is over (a scaled atlas with an unscaled
   hotspot is a plausible bug with a 3-px symptom).
8. **Interaction.** Resize a window by each edge and corner at 1.5: the grab
   bands are proportionate, D3a's counters stay flat for a fitting title, and
   D3b's maximize keeps the chrome true.

---

## 12. Decisions (operator, 2026-08-30)

**[D1] libcosmic applications get the scale runtime-transparently.**
`winit-fuchsia`'s `Window::scale_factor()` returns Camellia's scale and iced
multiplies it into its viewport already, so `cosmic_hello_app`,
`cosmic_gallery_app` and `hello_world_app` need **no source change**.
`cosmic::app::settings::scale_factor` stays available as a per-app override on
top. *Rejected:* a per-app explicit `.scale_factor(...)` call (every app must
opt in, and one that forgets is silently the wrong size — K2b §9's failure
mode), and CML structured config (static per component, wrong owner for a value
that lives in `camellia.toml`).

**[D2] The scale is absolute.** `factor = 1.2` means 1.2 physical pixels per
design pixel on every machine. The platform's `device_pixel_ratio` is
compensated away on the WM's own root (§4.3) before the operator's number is
applied, so the two never compose and a config file means the same thing on
FEMU and on the NUC. *Rejected:* an `"auto"` spelling that adopts the platform
DPR, and treating the config value as a multiplier on it.

**[D3] `content_mode` defaults to `"none"`, and a scale-aware client is exempt
automatically.** Nothing on screen is ever soft by default: a foreign
application draws 1:1 into the full device rect and simply looks small until the
operator sets `content_mode = "flatland"`. A client that has called
`WatchScale` is recorded scale-aware and is **never** Flatland-scaled whatever
the flag says, so our own applications need no per-app configuration. WM chrome
— title bar, title text, controls, ring, shadow — is scaled in both modes
regardless; only the client's own viewport is at stake. *Rejected:* a
`"flatland"` default, and applying the flag uniformly with no exemption (which
would scale a scale-aware app twice).

**[D4] `scale` is startup-only.** Every other key in `camellia.toml` stays
live-reloadable. A reload that changes `scale` logs
`"G1: scale changed 1.0 -> 1.2; restart the session to apply"`, keeps the
running value, and applies the rest of the file normally. Two reasons: a chrome
tile is allocated once at insert, so growing `title_bar_height` live clips the
strip until the window reopens (C2 §9), and an application reads its scale once
at bootstrap in any case. *Rejected:* fully live (re-allocating every chrome
tile and pushing the new value down the `WatchScale` hanging get is a real
feature, and a larger one than G1 — its own entry, after this lands), and live
chrome with startup applications (a half-scaled desktop is a reachable state
that is confusing to look at and expensive to make correct).

---

## 13. Close-out (built, tested, QA'd on FEMU 2026-08-30)

**Built as designed**, with the decisions in §12 and four corrections to this
document made while building (each is folded into the sections above):
`WindowSelf` was already offered to `#shell`; the texture caps stay absolute
rather than growing with the scale; the scale-aware set needs no `pending_*`
parking; and `iced_fuchsia` needed one thing the winit path gets free — pointer
samples divided by the scale.

### 13.1 What landed

| Where | What |
|---|---|
| `camellia_wm/src/render/scale.rs` | new, pure: `UiScale` (validation, clamping, `px`/`i32`/`f32`), `ContentMode`, `content_scale_for`, `content_logical_size` |
| `camellia_wm/src/wm.rs` | `ScaleConfig` in `AppConfig`; `scale_config_in_place` (the one conversion); `read_scale_config` (bring-up, before the cursor atlas); `compensate_device_pixel_ratio`; `content_scale`; the `WatchScale` handler and the `scale_aware` set; preferred geometry scaled on arrival |
| `camellia_wm/src/render/cursor_shapes.rs`, `cursor.rs` | the atlas is baked at `CELL * scale`, geometry and stroke widths scaled with it, hotspots scaled and clamped inside their cell |
| `camellia_wm/src/viewport.rs` | the content scale multiplies into the existing viewport scale at both sites (layout pass, D3b transition path) |
| `camellia_wm/src/window_service.rs` | `Observers::watch_scale`, the request route |
| `fidl/camellia.window/window.fidl` | `WindowSelf.WatchScale` |
| `forks/winit_cosmic/winit-fuchsia` | `WindowState::scale`, `register_window(.., scale)`, `Window::scale_factor()` returns it |
| `winit_fuchsia_runtime`, `iced_fuchsia` | `fetch_ui_scale` before the first window; iced viewport, logical size, renderer style and pointer conversion |
| `hello_world_app/meta/*.cml` | `use` `camellia.window.WindowSelf`, optional |
| `camellia_wm/camellia.toml`, `testing/golden/config/golden.toml` | the `[scale]` block, at the identity |

**No application source changed.** `cosmic_hello_app`, `cosmic_gallery_app` and
`hello_world_app` are untouched and all three scale.

### 13.2 Tests

531 pure unit tests green (`fx test camellia_wm_tests`), 20 of them new: the
`UiScale` rounding and fallback policy, the cursor atlas properties re-run at
1.0/1.2/1.5/2.0 (they were single-scale before), the config identity at 1.0,
the device-pixel values at 1.5, the ring/border equality across nine factors
including the awkward ones, `content_scale_for`'s exemption table, and the
packaged file's `[scale]` block.

**Amended 2026-08-30:** `the_packaged_scale_is_the_identity` was removed at
the operator's request — the packaged `factor` is now a value they tweak, so
pinning it to 1.0 was a test of a preference rather than of an invariant. The
identity property it was confused with survives in `a unit scale must be the
exact identity`, which asserts it of the *function* at any packaged value, and
the `[scale]` block is still proven to parse by the two tests that read the
real file.

One test needed fixing on the first run and the reason is worth keeping:
`f32(14.0)` at 1.2 is not `16.8`, it is `14.0f32 * 1.2`. Asserting the decimal
literal was asserting that the product had been rounded — the opposite of what
the function promises.

### 13.3 FEMU results

1. **Identity.** All four B8 scenarios pass at `scale = 1.0`: ten crops, nine at
   `worst = 0` and one at 3 (`unfocused_titlebar`, which is B8's own known
   non-bit-exact crop). A pervasive change to every chrome dimension leaves the
   resting desktop byte-identical.
2. **1.5, measured not eyeballed.** WM log: `title bar 71 px, radius 18,
   ring 6, shadow margin 36` — every one `round(design * 1.5)`. On screen, a
   column through an SSD window reads 6 rows of `#cba6f7` ring then 65 rows of
   `#1b1b1b` header: 71 total, exactly the configured strip.
3. **Panel.** E1's stub at `size = 32` occupies rows 0..47 — 48 px — and the
   window below it starts under the strut.
4. **libcosmic, unmodified.** `cosmic_gallery_app` at 1.5: every widget, both
   font stacks, the icons, the emoji and its own CSD headerbar are 1.5x and
   crisp — text is re-shaped at the larger size, not magnified.
5. **iced, unmodified.** `hello_world_app` the same. Its content overflows the
   window, correctly: the window is the same *physical* size, so a 1.5x scale
   leaves two thirds of the logical room and the third button falls below the
   fold. That is what a scale means.
6. **Foreign client, `content_mode = "flatland"`.** `flatland-rainbow` (an
   in-tree example that has never heard of Camellia) fills its client area
   exactly — no desktop showing through the ring, no overhang — which is the
   `content_logical_size` round-up doing its job.
7. **The exemption.** With `content_mode = "flatland"` still set,
   `cosmic_hello_app` renders at 1.5 and *not* 2.25: calling `WatchScale`
   exempted it, so nothing is scaled twice.
8. **Preferred geometry.** The same window comes up 1.5x larger than at scale
   1.0, because a client's request is in its own units.

**Not verified on device, and why:** the live-reload refusal (`A4`'s config
reload is keyboard-gated — H8 — and no input can be synthesised on this FEMU,
the standing blocker that also gates B8's snap scenarios and H6); the cursor at
1.5 (the WM cursor is hidden until a pointer sample, and there is no way to
inject one here — the atlas is unit-tested at four scales instead); and pointer
*hit accuracy* at 1.5, for the same reason. The arithmetic for the last is one
division in `IcedInputState` and Scenic's own `viewport_to_view_transform` for
the Flatland path; both are hand-checkable the moment G1 meets a real mouse.

### 13.4 One defect, found by the logs

`hello_world_app` came up with
`WatchScale failed: ClientChannelClosed { Explicit(NOT_FOUND) }` and drew at
1.0 on a 1.5 desktop. The route existed — `camellia_session.cml` offers
`WindowSelf` to `#elements` — but the app's own manifest never `use`d it,
because before G1 an iced application had nothing to say to the window manager.
Declared `availability: "optional"`, so the app still runs outside a Camellia
session.

Worth remembering because of *how* it was found: not by looking at the window,
which was plausibly small rather than obviously wrong, but by grepping the log
for the line the runtime prints on the way past. **A capability a client has
never needed before is not routed to it, and a fallback that is a legitimate
value (1.0) makes the failure look like a design decision.** The warning is
the only thing that distinguishes them, which is why `fetch_ui_scale` logs on
both branches.

### 13.5 Operator verification (2026-08-30)

Confirmed by hand on FEMU by the operator, in addition to the measured pass
above: a scaled desktop reads correctly and is usable — chrome, applications
and the panel all come up at the configured factor and stay sharp.

This matters because of what the mechanical checks cannot see. B8's goldens pin
a *settled* scene at scale 1.0 and the 1.5 numbers above were read off a
framebuffer with a script; neither answers "does this look right and behave
like a desktop". Every D-epic task recorded the same lesson from the other
direction (D2 §10.5: budget a human pass, because the pure tests covered the
catalog while both real bugs were in the wiring), and G1's own remaining gaps —
the cursor at scale, pointer hit accuracy, the live-reload refusal — are
exactly the three things that need a real mouse and keyboard, which this FEMU
cannot synthesise. An operator sitting in front of it is the only instrument
available for them until H0.

## 14. Addendum: Scenic's ratio pinned to 1.0 (2026-12-04)

**Decision (operator, 2026-12-04):** Camellia's images pin Scenic's device
pixel ratio to 1.0 on every display. `scale.factor` is the only scale in the
system; §4.3's compensation stays, as insurance.

**How Scenic's ratio is made** (re-verified on F33). `scene_manager` computes
it once at boot and hands it to `FlatlandDisplay.SetDevicePixelRatio`
(`src/ui/lib/scene_management/src/scene_manager.rs:568`). The number is
`DisplayMetrics::pixels_per_pip()` (`display_metrics.rs`): a "pip" sized to a
0.0255-degree visual angle at the viewing distance, with an empirical
adaptation factor, quantized to 8 bits. Its inputs are two structured-config
values, assembly's `platform.ui.display_pixel_density` (px/mm) and
`platform.ui.viewing_distance` (`top.rs`); workbench sets neither, so both
are guessed from the resolution: 1920x1080 is taken for a Pixelbook Go 2K
(4.1725 px/mm, "near"), 3840x2160 for a Pixelbook Go 4K (8.345 px/mm,
"near"). Evaluated:

| Display | Density | Distance | Ratio |
|---|---|---|---|
| FEMU 1920x1080 (guessed) | 4.1725 | near (720 mm) | 1.0 (Scenic logs `Device Pixel Ratio: 1x1`) |
| NUC 3840x2160 (guessed) | 8.345 | near | **2.0** |
| NUC 3840x2160 (guessed) | 8.345 | midrange (1200 mm) | 2.89 |

**Why pin it.** The ratio is a density heuristic, fixed at boot and global
(§0), so it can carry neither the user's choice nor a fractional scale
without the compositor resampling everything. G1 already made the WM cancel
it; what the pin adds:

1. **No wasted work in foreign engines.** A client that follows Scenic's
   ratio renders `ratio` times larger in each direction for the WM's root to
   scale back down. Chromium does (BR1 §9): at the NUC's guessed 2.0 it
   would draw four times the pixels of every page, invisibly, on a 4K
   panel where GPU and CPU time are what H0 is measuring. Camellia's own
   clients ignore the ratio, so nothing of ours depends on it.
2. **One scale everywhere.** With the ratio at 1.0 the WM's root carries no
   scale, `LayoutInfo.logical_size` is the display's pixel grid on every
   machine, and an engine given `scale.factor` through its own knob
   (Chromium's `page_scale`) needs no correction for the display.
3. **Deterministic across machines.** The same image behaves the same on
   FEMU, the NUC and the VIM3; a guess keyed on exact resolutions (a 4K panel
   that is not 3840x2160 would get 5.24 px/mm) no longer decides anything.

**How.** Because the ratio depends only on density and distance (the
resolution enters only through the guesses), one pair pins 1.0 on any
display: `display_pixel_density = "4.1725"` with `viewing_distance =
"near"`, which is exactly 1.0 after quantization. Both overrides in
`//local/BUILD.gn` (`camellia_standalone`, `camellia_live`) set it under
`platform.ui`; blessed as `third_party_patches/local-BUILD.gn`.

**What it changes.** Nothing on FEMU, which was already at 1.0 (Scenic's boot
log reads `1x1` before and after). On the NUC, the WM's compensation becomes
a no-op instead of a `SetScale(0.5)`. scene_manager's own pip conversions
(`graphics_utils.rs`, its screen coordinates and sizes) then count one pip
per pixel; Camellia's WM does its own geometry in device pixels and does
not use them.

**Measured (2026-12-04).** FEMU at 1920x1080: `Device Pixel Ratio: 1x1`
(as before the pin). FEMU booted with a 3840x2160 display (a scratch copy of
`camellia_emu_large.json` with that `window_size`): Scenic initializes
`3840x2160px` and logs `Device Pixel Ratio: 1x1`, where the unpinned guess
is 2.0; the screenshot is 3840x2160 and the WM logs no compensation.
**Still to see on H0:** the same line on the NUC's real panel.
