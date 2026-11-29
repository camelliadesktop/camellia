# C3 — Soft drop shadows for floating windows

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C3**. Depends: B3 (done),
C2 (radius). Feeds C5/D4 (focus crossfade).

## 1. Goals & Non-Goals

**Goals**

- A soft, pre-blurred shadow under every floating window, elevation-graded by
  focus (focused = larger/darker), with **zero per-frame rasterization** —
  move/resize/focus touch only Flatland transforms and properties.

**Non-Goals**

- No real-time blur (that is exactly what Flatland cannot do — H3/W0). No
  shadows for tiled/maximized/fullscreen windows (flush edges; macOS
  behavior). No per-window shadow color (one theme shadow).

## 2. Architecture — one texture, 8 sample-region slices per window

Flatland has no 9-slice primitive, but it has **`SetImageSampleRegion` +
`SetImageDestinationSize`** (verified in flatland.fidl:901/914 — the same
pair the B10.1/B11 client work uses). So:

```
One shared shadow texture (sysmem, allocated once at WM start):
   a pre-blurred rounded-rect ring, radius = corner_radius + blur_margin,
   rendered offline-style at startup by a pure gaussian-ish separable blur
   over the C2 mask (render/shadow_tex.rs) — or regenerated on theme change.

Per floating window: ONE shadow transform + 8 images, all sharing that
texture via sample regions (4 corners fixed-size, 4 edges stretched):

        ┌──c──┬────e────┬──c──┐        c = corner slice (1:1)
        ├──e──┤ (window) ├──e──┤        e = edge slice (stretched via
        └──c──┴────e────┴──c──┘            SetImageDestinationSize)

z-order: the shadow transform is attached immediately BELOW its window's
body+title pair in the existing flat interleave (viewport.rs attach order —
the B3 detach/reattach machinery already realizes arbitrary order, verified
remove_child/add_child usage at viewport.rs:248-262).
```

- **Move:** one `SetTranslation` on the shadow transform (child of the
  window's frame position, so it can ride the same parent transform as C5's
  ring — share one per-window "frame" transform with C5 to halve the calls).
- **Resize:** 8 `SetImageDestinationSize`/`SetTranslation` updates —
  transform-only, no raster.
- **Focus elevation:** two overlapping shadow sets? No — one set; focused vs
  unfocused = `SetOpacity` on the shadow transform (per C0 decision 4,
  perceptual values from theme, e.g. focused 0.35 / unfocused 0.18) plus a
  slightly larger fixed geometry margin that covers both states. Crossfade =
  D4 tweening that opacity. One texture, no swaps.

## 3. Design decisions

1. **Startup-generated texture, not a checked-in asset** — it must match the
   theme radius/color (G3a) and HiDPI scale (G1); generation is a
   few-hundred-µs separable blur over a ≤ (3·margin)² mask, cached per
   (radius, margin, scale).
2. **Fixed blur margin per elevation class** (e.g. 24 px @1×): geometry does
   not animate on focus, only opacity — keeps focus change 1 Flatland call.
3. **Floating-only**, gated on A6 state + tiled/floating mode; state changes
   attach/detach the shadow transform through the existing reattach path.
4. **Premultiplied alpha** authored per C0 decision 5; shadow is pure alpha
   (black), so linear-space compositing (C0 decision 2) darkens correctly
   over any backdrop.

## 4. API & Protocol design

None. TOML/theme: `[theme] shadow_opacity_focused / shadow_opacity_unfocused`
(perceptual, via C0 helper), margin px. No FIDL, no manifest change.

## 5. Performance Impact Assessment

- Memory: one shared texture ≈ (2·(w+h)·margin) region — a single ~few-hundred-KB
  buffer total, **not** per window (the win of sample regions).
- Per window: 8 images + 1 transform (Flatland object count grows ~9/window —
  record in B7 `chrome_tiles`-style gauge; bounded by window count).
- Steady state: zero raster, zero copies; move = 1 call; resize = ≤16 calls,
  all coalesced under B4's single present.

## 6. Security Threat Model & Sandboxing

None — no new capabilities, no client-controlled inputs.

## 7. Automated testing instructions

Unit (`--test-filter shadow`):

1. Slice math: for arbitrary (window rect, margin), the 8 sample/destination
   rects tile the ring exactly — no gaps, no overlaps, corners unscaled,
   edges stretched on one axis only (property test over random rects).
2. Texture generator: separable blur output is symmetric, monotonically
   decaying outward, zero at the outer edge, and matches a small golden
   array for a fixed (radius, margin).
3. State gating: pure fn — shadows present iff floating+Normal/Snapped(non-flush),
   absent for tiled/maximized/fullscreen/minimized (table-driven with A6
   states).
4. Focus delta: `chrome_diff` classifies focus change as transform-only with
   shadows active (extends the B5 test).

On-FEMU QA / B8: golden of an overlapped pair — shadow visible under the top
window, correctly *under* its body but *over* the lower window; focus flick
changes shadow strength with `chrome_redraws_total` frozen; drag at 60 fps
with `raster_ns` flat (B7).

---

# 8. Build design (2026-08-24)

Verified before writing any code, because the whole design rests on them:

1. **`SetImageSampleRegion` is unnormalized texel space** and errors if the
   rect leaves the image (`flatland.fidl:888-905`). So slice arithmetic is
   integer pixels in the texture, and an off-by-one is a channel teardown, not
   a smear — worth a property test (§7.1).
2. **N images may share one VMO.** `CreateImage` rejects a duplicate
   `image_id` and nothing else; each call mints its own
   `GenerateUniqueImageId()` over the same `(collection_id, vmo_index)`
   (`src/ui/scenic/lib/flatland/flatland.cc:1452-1530`). This is what makes
   "one texture, 8 slices per window" real rather than 8 copies.
3. ~~**A transform with image content gets a default hit region** unless
   `SetHitRegions` says otherwise.~~ **This was wrong — corrected 2026-08-25
   while building C5a.** `flatland.fidl` is explicit ("By default, Content is
   not interactive; hit regions must be placed for a user to interact with the
   Content in a View") and `flatland.cc:512-513` shows the only default is an
   *infinite* region installed on the **root** transform, and only when the
   client has not set one there itself. So the empty `SetHitRegions` calls on
   the shadow roots and slices are **harmless no-ops, not load bearing** —
   they stay because they are free and they document intent, but nothing should
   be built on the belief that they are required. See
   [c5a_window_frame_transform.md](c5a_window_frame_transform.md) §7.

## 8.1 Geometry — the ring, and why the corner slice is `margin + radius`

The shadow's outer boundary is the window rect inflated by `margin`. Its inner
boundary is **not** the window rect: it is the C2 rounded rect, so the corner
slices reach `radius` *inward*. That is what puts shadow behind a window's
rounded corner cut-out — without it, a rounded corner shows bare backdrop and
reads as a hole rather than as a card lifted off the desktop.

So the corner extent is `C = margin + radius`. The reference window baked into
the texture is `W = 2C + 1` and the texture is `W + 2 * margin` square.

`W` is deliberately **not** the smallest well-formed rounded rect
(`2 * radius + 1`), and the difference is not cosmetic: the blur reaches
`margin` in from every edge, so a 25 px reference window blurred with 24 px of
support washes out its own centre and the ring's inner boundary comes out
translucent instead of solid — the shadow would visibly fade *under* the
window. At `W = 2C + 1` the centre is `C` from each edge, which exceeds the
blur support, so the middle is exactly opaque and the one-pixel strip the
stretched slices sample carries the converged straight-edge profile. At the
defaults (`radius` 12, `margin` 24) the texture is **121 x 121 = 58 KB, once,
for the whole desktop**.

Texture slices (`s`) and destination rects (`d`), for window rect `R`, with
`mid_w = R.w - 2 * radius`, `mid_h = R.h - 2 * radius`, and the destination
origin `O = (R.x - margin, R.y - margin)`:

```
        C        mid_w      C          s(TL) = (0,   0,   C, C)   d = O + (0,        0)
     ┌──────┬────────────┬──────┐      s(T)  = (M,   0,   1, C)   d = O + (C,        0)  stretch x
   C │  TL  │     T      │  TR  │      s(TR) = (T-C, 0,   C, C)   d = O + (C+mid_w,  0)
     ├──────┼────────────┼──────┤      s(L)  = (0,   M,   C, 1)   d = O + (0,        C)  stretch y
mid_h│  L   │  (window)  │  R   │      s(R)  = (T-C, M,   C, 1)   d = O + (C+mid_w,  C)
     ├──────┼────────────┼──────┤      s(BL) = (0,   T-C, C, C)   d = O + (0,        C+mid_h)
   C │  BL  │     B      │  BR  │      s(B)  = (M,   T-C, 1, C)   d = O + (C,        C+mid_h)
     └──────┴────────────┴──────┘      s(BR) = (T-C, T-C, C, C)   d = O + (C+mid_w,  C+mid_h)
```

where `T` is the texture side and `M = margin + C` is its centre texel.

```
```

The eight destinations tile `(O, R.w + 2*margin, R.h + 2*margin)` exactly —
`C + mid + C = R.w + 2*margin` falls straight out of `2C = 2*margin + 2*radius`
— with the centre hole `(R.x + radius, R.y + radius, mid_w, mid_h)` left
undrawn because the window is opaque over it.

**Small windows.** When `R.w + 2*margin < 2C` the corners would overlap, which
would double-composite the shadow and leave a dark cross. The corner extent is
clamped per axis (`c = min(C, (R.w + 2*margin) / 2)`) and the sample is taken
from the corner's **outer** `c` columns, keeping the silhouette people actually
see and clipping the inner half. `mid` then falls to 0 and the edge slices are
dropped. Total, and property-tested over random rects (§7.1).

## 8.2 The texture — a triple box blur, reusing C2's mask

`render/shadow.rs::draw_texture` builds the shape by **reusing
`render::corners`** rather than re-deriving a rounded rect: fill the reference
rect opaque, then `apply_rounding` with all four corners and C2's own
`quadrant_mask`. The radius therefore cannot drift between the window and its
shadow, which is the whole reason ROADMAP_WM made C3 depend on C2.

The blur is **three box passes**, separable, not a Gaussian. Three boxes of
radius `b` approximate a Gaussian to well within a quantisation step, and —
the reason for the choice — their support is *exactly* `3b`, so the texture is
**exactly zero at its outer edge** (§7.2's assertion) instead of carrying a
clipped tail that would show as a faint seam where slices meet. `b` is derived
as `margin / 3` and the geometric margin is then re-derived as `3 * b`, so the
blur support and the slice arithmetic are the same number by construction
rather than by coincidence.

Colour is `[theme] shadow_color` (default black) routed through
`render::color::to_ts_color` (C0 decision 7) and written **premultiplied** (C0
decision 5): `(r*a, g*a, b*a, a)`. Black hides a channel swap perfectly, which
is exactly the C0 failure mode B6's QA found — hence the routing and the test.

## 8.3 Topology and the per-frame cost

```
shadow_root (per window)              SetTranslation (move), SetOpacity (focus)
  ├─ 8 child transforms               SetTranslation (local, size-dependent only)
  └─ 8 images, one shared VMO         SetImageSampleRegion (once), SetImageDestinationSize
```

Splitting position onto the parent and size onto the children is what keeps the
common case cheap: **a move is one `SetTranslation`** — the slice destinations
are in the parent's local space and depend only on `(w, h)`. A resize costs at
most 16 calls, all no-op-guarded and coalesced under B4's single present. A
focus change is one `SetOpacity`, with the perceptual->linear conversion from
C0 decision 4 (`shadow_opacity_focused` 0.45 / `unfocused` 0.25).

`shadow_offset_y` (default 4) is applied to the **parent translation only**.
That is exactly how an offset shadow behaves — the top band slides under the
window and the bottom extends — so it costs no extra geometry and no second
texture.

Z-order: the shadow root is attached **immediately before** its window's
viewport in `layout_tiles`'s flat interleave, making the per-window run
`shadow -> viewport -> title tile`. The B3 detach/reattach machinery already
realizes arbitrary order; this adds one transform to each of its two loops.

## 8.4 Gating

`render/shadow.rs::casts_shadow(state, mode)` — pure, table-driven (§7.3):
shadow iff `mode == Floating` and the state is `Normal` or `Snapped(..)`.
Tiled, `Maximized`, `Fullscreen` and `Minimized` get none: their edges are
flush or they are not on screen, and this is macOS's rule too. Realized as
`SetOpacity(0)` on the shadow root, so a state change is one call and no
resource churn.

## 8.5 Files

New: `src/render/shadow.rs` (pure: slices, texture, gating, opacity),
`src/shadow_tile.rs` (Flatland adapter: the shared `ShadowTexture` allocated
once at bring-up, and the per-window `WindowShadow`).
Changed: `render/mod.rs`, `viewport.rs`, `wm.rs`, `main.rs`, `camellia.toml`,
`BUILD.gn`. No FIDL, no manifest, no capability, no out-of-tree change.

## 8.6 Config

```toml
[theme]
shadow_margin = 24            # blur extent in logical px; 0 disables shadows
shadow_offset_y = 4           # downward offset of the shadow
shadow_opacity_focused = 0.45   # perceptual (C0 decision 4)
shadow_opacity_unfocused = 0.25
shadow_color = "#000000"
```

Live-reloadable through A4. A radius/margin/colour change regenerates the one
texture and re-applies the slices; opacity is one call per window.

---

# 9. Close-out (2026-08-24) — built, unit-tested, QA'd on FEMU

Landed as designed. `fx test camellia_wm_tests`: **334 passed, 0 failed**
(7 new `shadow_*` cases).

## 9.1 What shipped

- `render/shadow.rs` — `ShadowGeometry`, the nine-patch `slices`,
  `root_translation`, `casts_shadow`, `elevation_opacity`, and `draw_texture`
  (C2's rounded rect, three separable box passes, premultiplied output).
- `shadow_tile.rs` — `ShadowTexture` (one 257x257 buffer, allocated for the
  largest permitted shape so a theme reload re-blurs **in place**) and
  `WindowShadow` (one root transform + eight child transforms/images).
- `viewport.rs::reconcile_shadows`, the `shadow -> viewport -> title tile`
  z-order interleave, per-window create/release in `wm.rs`, five `[theme]`
  values, and a `root/render/shadows_active` gauge.

## 9.2 FEMU verification (2026-08-24)

1. **The texture is real and cheap.** `C3: shadow texture blurred in 0.39 ms
   (257x257 buffer, margin 24)` at bring-up — 264 KB once, for the whole
   desktop, whatever the window count.
2. **The shadow composites correctly.** Sampling across the boundary of an
   overlapped pair: the lower window's body darkens from `(26,28,38)` to
   `(21,23,32)` at the upper window's edge and returns to `(26,28,38)` about
   24 px out; the upper window's own body is untouched. So the shadow is under
   its window and over the one below it, which is the §7 acceptance.
   Contrast-stretched crops show a smooth falloff that follows C2's **rounded
   corner**, with no banding, no seam where the corner slice meets a stretched
   edge slice, and no hard cut at the outer boundary.
3. **Nothing rasterizes.** Across a run with several focus and layout
   operations, `chrome_bytes_written_total` stayed at exactly
   `3 x 1920 x 1080 x 4` (the three initial buffer fills) and
   `chrome_redraws_total` at 4 — C2's zero-byte property survives C3 intact,
   which is the point of putting the shadow in its own transforms rather than
   in the chrome raster.
4. **The object-count sentinel tracks.** `shadows_active = 2`,
   `floating = 2`, `chrome_tiles = 2`.
5. **A live theme reload re-blurs in place.** `shadow_margin = 24 -> 45` and
   `shadow_opacity_focused = 0.62 -> 0.85` applied without a restart: the
   shadow got both darker at the edge (`(21,23,32) -> (17,19,27)`) and longer
   in reach, with no Flatland error and no image re-creation. This was the
   riskiest path on device — a bad sample region is a channel teardown, not a
   smear — and it is clean.

## 9.3 Things worth remembering

1. **The reference window inside the texture must be `2 * corner + 1`, not
   `2 * radius + 1`.** Caught while writing the tests, before it ever ran: the
   blur reaches `margin` in from every edge, so a 25 px reference window
   blurred with 24 px of support washes out its own centre, and the ring's
   inner boundary comes out translucent — the shadow would visibly fade *under*
   the window and the stretched edge slices would sample a profile that never
   converged. At `2 * corner + 1` the centre is `corner` from each edge, which
   exceeds the support, so the middle is exactly opaque.
2. **Perceptual and linear opacity are much further apart than they look, and
   it showed on device.** The first FEMU run had a shadow you had to *measure*
   to find. `shadow_opacity_focused = 0.45` is a perceptual value, and C0
   decision 4 turns it into a linear **0.17**. §2's own "focused 0.35 /
   unfocused 0.18" were linear numbers being quoted as perceptual ones. The
   defaults are now derived the other way round — from the linear strength the
   design wants — and are `0.62 / 0.44`, landing at linear 0.35 / 0.16.
3. **Three box passes, not a Gaussian, and the margin is snapped to a multiple
   of 3.** The support of three boxes of radius `b` is exactly `3b`, so tying
   the geometric margin to the same `b` makes the texture exactly zero at its
   outer edge — asserted by a test that would fail for a truncated Gaussian.
   A clipped tail would show as a seam wherever two stretched slices meet.
4. **Every shadow transform publishes an empty hit region.** Flatland's default
   is a hit region covering the content, and with nine more transforms per
   window the WM's own G4 interposer would start resolving clicks in a
   window's shadow margin to the shadow instead of to the desktop.
   `cursor.rs` documents the same trap for one transform; C3 has nine.
5. **`ffx`'s `input` tool gets garbage-collected.** Several keyevents during
   QA were silently dropped with only `core/ui/input-helper is not resolved`
   on stderr, which made a live reload look like it had failed to fire and a
   focus walk look like it had done nothing. Re-run `ffx component resolve
   core/ui/input-helper` before a run of injections. Worth knowing for B8 and
   H6, which both depend on this tool.
6. **`vk_renderer: Collection was not allocated (FIDL error)` is the
   screenshot path**, not C3. It comes from
   `screen_capture_buffer_collection_importer` on every `ffx target
   screenshot` and predates this work.

## 9.4 Not verified on device

**The focused/unfocused elevation difference.** It is one `SetOpacity` with a
different value and is unit-tested (`shadow_elevation_opacity_goes_through_
the_c0_curve`), but making it *visible* needs a focus change between two
overlapping windows, and the only headless focus verb is the directional walk,
which finds no neighbour between a window and the one it sits on top of.
Clicking either window does it — the same hand-verification C2's controls
needed, and the same B8 prerequisite (the in-tree `input`-tool fix).

## 9.5 Left for the tasks that own them

- **The focus crossfade is D4's.** C3 sets the opacity directly; D4 tweens it
  through `wm.rs::animate_property`, and the seam is the single
  `shadow.set_opacity` call in `reconcile_shadows`.
- **C5's ring** should become a sibling under the same per-window frame
  transform, so ring and shadow share one `SetTranslation` on a move (§2).
- **G1** scales `shadow_margin` by the device pixel ratio; the texture is
  already allocated for the largest permitted shape, so that is a re-blur, not
  a reallocation.

---

# 10. A shadow needs something to fall on (2026-08-25)

Reported by the operator: no drop shadow visible where a window overlaps a
video, and none on the desktop either.

**The desktop half was real.** The WM painted nothing at the root, so the
backdrop was whatever Scenic clears to — black — and a black shadow over a
black backdrop is a no-op. Fixed by giving the desktop a solid colour
(`[theme] background_color`, default mid grey `#808080`), drawn as a Flatland
filled rect. That change found its own bug: `SetSolidFill` takes **linear**
float channels, unlike the image buffers Vulkan decodes for us, so `#808080`
rendered at **188** until it went through the new C0 decision 8 conversion.

**The video half was not a bug.** Measured by capturing the same video frame
with and without a window above it — `camellia_play` did not move between the
two, so the pixels are directly comparable:

| distance from the window edge | backdrop | with a window above | delta |
|---|---|---|---|
| 0 px | 146 | 134 | **-12** |
| 6 px | 130 | 125 | -5 |
| 12 px | 195 | 193 | -2 |
| 18 px | 211 | 211 | 0 |

The shadow is there, and it matches the design's own model **pixel for pixel**:
at the window edge the blurred texture alpha is only ~0.5 (half the blur kernel
is inside the shape), times the focused `SetOpacity` of 0.35 linear, giving an
effective ~0.175 — which over a backdrop of 146 predicts exactly 134.

So the honest statement is: **a drop shadow is a multiplicative darkening, and
its visibility is a property of the backdrop, not of the shadow.** The same
shadow is -12/255 over a mid-bright video, -11 over the grey desktop, and -2
over a `#1B1B1B` app body — invisible, correctly. Anyone who wants it stronger
turns `shadow_opacity_focused` up or `shadow_margin` wider; both are live.

---

# 11. Is multiplicative blending the right model? (2026-08-26)

Asked while making the shadow stronger, and worth answering properly because it
determines what "stronger" can and cannot buy.

## 11.1 What we actually compute

The shadow texture is pure black with an alpha ramp, composited `SrcOver`, and
Scenic composites in **linear** light (C0's verified fact (a): our buffers are
declared sRGB, so Vulkan decodes on sample). For a black source, SrcOver reduces
to exactly

```
dst_linear' = dst_linear * (1 - a)
```

so the shadow **is** a multiplicative attenuation of linear radiance. Nothing
approximate about it.

## 11.2 Physically: yes, unambiguously

A shadow is an occlusion of illumination. A surface in shadow receives a
fraction of the light and re-emits proportionally, so its outgoing radiance is
*scaled*. Multiplication in linear light is the physically correct operator, and
it is what we do. An additive darkening, or a lerp toward a non-black colour,
would both be wrong in the same way: they would make the shadow's effect depend
on something other than the light it blocks.

(This is also why `shadow_color` should stay black. A non-black shadow colour
turns the operator into `dst*(1-a) + c*a`, a lerp toward `c` — which over a
sufficiently dark backdrop *lightens* it. A "blue-tinted shadow" is a paint
effect, not a shadow.)

## 11.3 Perceptually: yes, and that is exactly why it looks weak on black

Lightness is roughly a cube root of luminance (CIE `L* = 116·(Y/Yn)^(1/3) − 16`
above the toe). Substituting the attenuation:

```
ΔL*  =  116 · (Y/Yn)^(1/3) · [1 − (1−a)^(1/3)]
     ∝  (L* + 16)
```

**The perceived darkening is proportional to the backdrop's own lightness.** A
multiplicative shadow is therefore *self-scaling*: constant in ratio, and
constant in perceived contrast-against-its-surroundings, but not constant in
absolute ΔL*. On mid grey it reads clearly; on near-black there is nothing to
take away.

That is not a defect of the model — it is what real shadows do. A shadow cast on
black velvet is invisible in the world too. The measurements in §10 are this
formula: −12/255 over mid-bright video, −11 over the grey desktop, −2 over a
`#1B1B1B` app body.

## 11.4 The consequence for design

**A drop shadow is a good depth cue and a bad affordance.** Its legibility is a
property of the backdrop, which a window manager does not control — the window
below might be a dark editor or a white document. So:

- Turning the opacity up does not fix dark backdrops. It cannot: `a → 1` still
  multiplies `0.01` down to `0`. It only makes the shadow crushing everywhere
  it was already legible.
- The right lever for the common case was the **backdrop**, which is why the
  desktop is now mid grey rather than black.
- Where depth must be legible regardless of what is behind it, the answer is an
  **additive mark, not an occlusion** — a border or ring, which paints its own
  colour rather than scaling what is there. Camellia already has one (C5), and
  this is a second, independent reason it earns its place beside the shadow.

## 11.5 What changed

`shadow_opacity_focused` 0.62 → **0.72** (linear 0.35 → 0.49) and
`shadow_opacity_unfocused` 0.44 → **0.55** (0.16 → 0.27). Perceptual values, as
always, through C0 decision 4. Past roughly 0.8 the shadow stops reading as
depth and starts reading as a dark border.

## 12. The shadow reached inward on every edge, not just the corners (2026-09-08)

Found while chasing a "rectangle outline" the operator saw on **every** popup
and **every** window during D2's fade, and only during the fade. Three earlier
attempts had explained it away (§17.7-§19.10 of the A8 doc); the operator's own
hypothesis -- *the shadow seems to be positioned a few pixels inside the
window* -- was right, and this is the mechanism.

`nine_slice::slices` builds a 3x3 grid whose corner cells are
`c = outset + radius` thick, and the four **edge** slices inherited that
thickness:

```rust
push(SlicePos::Top,
     Rect { x: mid_x, y: sy_t, w: 1,     h: ch },   // ch = outset + radius
     Rect { x: dx_m,  y: dy_t, w: mid_w, h: ch });
```

The patch root is translated by `-outset`, so the Top slice occupied window-y
from `-outset` to **`+radius`**. Same on all four sides. **The shadow reached
`radius` inside the window along its entire perimeter.**

The inward reach is wanted **only at the corners**, where the window's own
pixels are rounded away and there must be shadow behind the arc. On a straight
edge the window is opaque to its boundary, so the ink is invisible -- **until
the content is translucent**, which is precisely what D2's fade makes it. Then
it reads as a dark rectangle inset by `radius`, for the length of every
transition.

**Why it survived so long.** It is invisible in every settled scene, so B8's
goldens could never see it; it is invisible under any opaque client, so it
never appeared in ordinary use; and it is *symmetric*, so it looks like a
deliberate border rather than a misplacement. Every measurement that finally
pinned it came from decoding a screenshot the operator supplied mid-animation.

**The fix** adds `NineSlice::edge_reaches_inward` -- true for C5's ring, whose
whole body is inside the rect, false for C3's shadow -- and gives the edge
slices thickness `geom.edge()`: the corner extent when it is true, the outset
alone when it is false. The ring path reduces to the original arithmetic
exactly (`ew == cw`, `eh == ch`), which is why C5's tests did not move.

**It cannot be derived from `outset`.** The ring has `outset = 0`, so a rule
like "edges are `outset` thick" would delete the ring entirely. The two
constructors are now named for what they build (`NineSlice::ring`,
`NineSlice::shadow`) rather than taking a bare pair of numbers, so the
distinction is stated at the call site instead of inferred.

**The tiling invariant genuinely changed and was restated, not relaxed.** The
eight destinations no longer tile "everything but the centre hole"; they tile
the region *outside* the rect plus the four corner squares. The property test
now spells that region out, and a **second** assertion was added beside it:
*no shadow ink lands inside the window except within `radius` of a corner*.
The first is about the slices agreeing with each other; the second is about
them agreeing with the window, and only the second would have caught this.

### 12.1 …and removing it opened a gap under the window

§12's fix traded one artefact for another, and the operator found it in one
frame: a light band immediately under a popup, then the shadow starting below
it. Measured on the screenshot -- 4 rows of **undarkened desktop (128-129)**
between the popup's bottom edge and the first shadow pixel, with the falloff's
strongest part pushed past them.

Four pixels is exactly `shadow_offset_y` (4 logical), and the arithmetic says
why. `root_translation` slides the whole ring down by the offset -- which is
what an offset shadow is -- so a bottom band that merely hugs the inflated
rect's bottom edge now begins `offset_y` *below* the window. **The old geometry
had been absorbing that silently:** the band was `outset + radius` thick and
started *above* the window's bottom edge, so it carried `radius` pixels of
slack, and removing the inward reach removed the slack with it.

The bottom band is now `outset + offset_y` thick, so it starts exactly at the
window's bottom edge. The extra rows are sampled from the reference window's
solid interior above the falloff, which is right: immediately under an offset
shadow's window the ink is at full strength.

**Two claims are now separate tests, and only the second would have caught
either bug.** The tiling test says the slices agree *with each other*; a new
`the_bottom_band_starts_at_the_windows_edge` says the bottom band agrees *with
the window*, across four offsets and three sizes. The property test also runs
at a **non-zero offset** now — with `offset_y = 0` the bottom band needs no
slack and this regression is unreachable, so the old test could never have
failed on it.

**What remains inward, stated exactly rather than left vague:** the top band
reaches `offset_y` into the window, and the top corners `radius + offset_y`,
because the ring slides down as one piece. That is an offset shadow's
definition, it is bounded by 4 rather than 12, and `shadow_offset_y = 0`
removes it entirely. The left, right and bottom edges now reach in by nothing
at all, which is the part that had regressed.

**The shape of the mistake is worth keeping.** §12 was a correct fix to a real
defect, and it broke something a hundred lines away that had been quietly
depending on the very slack it removed. Neither the tiling test nor B8's
goldens could see it: the slices still tiled perfectly, and a settled scene
with an opaque window looks identical either way. **Slack that nothing names is
a dependency nothing can protect.**

### 12.2 Subtracting the caster: the square at each corner

The last of the family. With §12 removing the straight edges' inward reach and
§12.1 restoring the bottom band, what remained was **a hard-edged square at
each corner**, visible only while a surface faded. The operator asked whether
it was aliasing. It was not: measured on the screenshot, the popup's interior
read 103-105 mid-fade while a band hugging each corner read **97** — a
seven-level dip with straight inner edges, where the antialiasing of the
client's own rounded corner accounts for about two.

**The texture was solid inside its silhouette.** `draw_texture` blurs a rounded
rect, and a blurred rounded rect is *dark in the middle*; the nine-patch omits
the centre cell because a window covers it, but the four **corner** cells are
`outset + radius` on a side and carry `radius x radius` of that solid interior
inward. §12 kept that deliberately — it is what puts shadow behind a rounded
corner. It is square rather than curved because a slice destination is a
rectangle, so the ink's inner boundary is the slice's straight edge.

**A drop shadow is the blurred silhouette minus the thing casting it**, and the
texture had never subtracted the caster. It does now, and the only subtlety is
*which* rectangle the caster is: not the silhouette, because
`root_translation` slides the ring down by `offset_y`, so relative to the
texture the window sits `offset_y` **above** the shape. Subtracting the shape
itself would have re-opened §12.1's gap; subtracting the shape shifted up by
the offset keeps exactly the band between the caster's bottom edge and the
silhouette's, which is the un-cast region that stops the gap.

The arithmetic lands exactly, which is the sign it is the right model: the
caster ends at texture row `outset + reference_window - offset_y`, and that is
precisely the row the bottom slice starts sampling.

It is a **multiply by the caster's complement**, not a threshold, so a
half-covered edge texel keeps half its shadow and there is no hard alpha step
where the cut meets the blur.

**Two things came free.** The top band's `offset_y` of inward reach — the
residual §12.1 recorded as "an offset shadow's definition" — is now transparent
texels rather than ink, so nothing reaches inside the window along any straight
edge at all. And the texture is cheaper to composite: everything it draws is
now ink that can actually be seen.

**Three tests changed, and none was relaxed.** The texture's centre is now
asserted **transparent** rather than opaque — the same claim inverted, and the
one that would have caught this from the beginning. Vertical symmetry is now
checked at a **zero offset** only, because with an offset the texture is
deliberately heavier below than above; a new test states that asymmetry
directly. And the premultiplication test reads the channel order at the most
opaque surviving texel rather than at a centre that is now empty.

**The family, in one line each,** because four defects in one mechanism is
worth summarising: the shadow was **twice as strong** as a window's (nobody set
its opacity), reached `radius` **inward on every edge** (the edge slices
inherited the corner cell's thickness), left a **gap under the window** when
that was fixed (the inward reach had been absorbing the offset), and carried a
**solid square at each corner** (the texture never subtracted its caster). Every
one was invisible in a settled scene, and every one was found by decoding a
screenshot of an animation.
