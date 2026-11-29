# C0 — Color & blend-space policy

**Status: DONE — policy verified against sources, `render/color.rs` landed with
tests, reference ramps generated (2026-08-22).** §7 records what the
verification pass changed. This document is normative: C1–C5, D1, D4 and W3
cite decision numbers here rather than re-deriving blend maths.

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C0**. A **decision
document**: one page of policy + a small compensation helper + test ramps.
Must land before C4 (translucency), C5 (ring crossfade), D1 (animation
framework), D4 (focus transitions) — each of those references this policy
instead of relitigating blend math.

## 1. Goals & Non-Goals

**Goals**

- Write down, once, which color space every blend in the stack happens in,
  what content is authored in, and how animated opacity is eased — so that
  fades, focus dims, and translucency look *intended* rather than subtly
  wrong, and so polish bugs ("the crossfade looks off") have a reference to
  be triaged against.
- Ship the one code artifact the policy needs: a pure, unit-tested
  **perceptual-alpha compensation helper** for D1's tweener, plus reference
  ramp assets for B8 goldens.

**Non-Goals**

- No color management / ICC / wide-gamut / HDR (display is treated as sRGB;
  revisit if a hardware target ever isn't). No renderer changes — Flatland's
  blend space is platform fact, not ours to change. No theme work (G3 owns
  palette values; C0 owns the *spaces* they move through).

## 2. The verified facts (the problem statement)

| Blend site | Space | Evidence (re-verified 2026-08-22) |
|---|---|---|
| Flatland `SetOpacity` | **linear** | "Sets an opacity in linear space to be applied to a transform and its descendents" — `flatland.fidl:666` (and `SetImageOpacity`, :943) |
| Flatland SrcOver compositing of our BGRA images | **linear** | Stronger than a doc comment: Scenic's Vulkan renderer maps our sysmem `PixelFormat.kB8G8R8A8` to **`vk::Format::eB8G8R8A8Srgb`** (`vk_renderer.cc: ConvertToVkFormat`) and renders into `eB8G8R8A8Srgb` targets. An `_SRGB` format makes the GPU decode sRGB→linear on sample, blend in linear, and encode back on write. The platform therefore *assumes* our buffers are sRGB and composites in linear — decision 1 is not merely our convention. |
| tiny-skia SrcOver inside app/chrome buffers (iced, `chrome.rs`) | **gamma** (sRGB-encoded values blended directly) | `source_over_rgba` is `dst*(1-a) + src` over the loaded 8888 values, and **there is no transfer-function stage anywhere in the pixel path** — searching `tiny-skia-0.11.4/src/pipeline/` for `srgb`/`gamma` returns nothing |
| cosmic-text glyph AA → tiny-skia (C1's `blend_straight_over`) | **gamma** | C1's blitter deliberately mirrors tiny-skia's formula, so text edges blend like every other in-buffer pixel |
| **Channel order** of every buffer we hand Flatland | tiny-skia writes `[r,g,b,a]`; Flatland reads byte 0 as **blue** | `PremultipliedColorU8([u8; 4])` vs. `kB8G8R8A8 → eB8G8R8A8Srgb`. Decision 7 |
| Future `iced_wgpu` (Epic W) | linear (wgpu sRGB targets convert on write) | wgpu docs — flagged for W3 |

Consequences if unmanaged: (1) a 50%-`SetOpacity` dim looks **lighter** than
the same dim baked in sRGB by tiny-skia — so the *same* visual effect
implemented at the two layers disagrees; (2) a linear-space opacity animation
driven by a time-linear alpha spends perceptually too long near-opaque and
snaps at the transparent end; (3) antialiased edges (C2 rounded masks, C1
glyphs) fringe differently against light vs. dark when the compositing space
changes underneath them; (4) when Epic W arrives, `iced_wgpu` blends linear
while `iced_tiny_skia` blends gamma — the same app renders visibly different
unless the policy anticipates it.

## 3. The policy (decisions)

1. **Content is authored sRGB.** Every buffer we hand Flatland (app pixmaps,
   chrome tiles, masks, shadows) contains sRGB-encoded BGRA. Status quo,
   now normative.
2. **Cross-surface composition happens in Flatland, in linear space, and
   that is accepted** — linear compositing is the *more correct* model
   (physically plausible light addition); we do not fight it, we compensate
   at the animation layer (decision 4).
3. **One effect, one layer.** Any given visual effect must be implemented
   entirely in one blend domain: dims/fades/translucency → Flatland
   `SetOpacity` (GPU, linear); pattern/texture alpha (masks, shadows,
   gradients) → baked into the sRGB buffer by tiny-skia. Never split one
   effect across both (that is how §2's mismatch becomes visible).
   Consequence: C4/C5 *replace* today's baked-alpha chrome styling with
   `SetOpacity`-driven styling, per SHELL_ARCHITECTURE §3c — they do not mix.
4. **Animated opacity uses perceptual easing.** D1's tweener animates a
   *perceptual* progress `p ∈ [0,1]` and applies
   `SetOpacity(perceptual_to_linear_alpha(p))`, where
   `perceptual_to_linear_alpha(p) = p.powf(2.2)` (γ = 2.2 as the standard
   sRGB-approximating exponent; exact sRGB piecewise EOTF is overkill for an
   opacity ramp — documented as an approximation). Static opacity values in
   TOML/theme (C4 "inactive opacity 0.85") are **perceptual** and go through
   the same helper. One helper, both uses, no scattered `powf`s.
5. **AA edges are premultiplied-safe:** mask/shadow assets (C2/C3) are
   authored with straight alpha in sRGB and any premultiplication happens at
   a single documented point in the chrome raster path (tiny-skia's SrcOver
   expects premultiplied — the chrome renderer owns the conversion; C2/C3
   docs must reference this clause).
6. **Epic W rider:** W3 must render `iced_wgpu` into an sRGB-format target
   (`B8G8R8A8UnormSrgb`-class) so the *stored* bytes stay sRGB and decisions
   1–5 hold identically for GPU-rendered apps. Recorded here so W3's design
   inherits it. (The §2 finding that Scenic already samples our buffers as
   `eB8G8R8A8Srgb` makes this mandatory, not stylistic: a `Unorm` target would
   store linear-light bytes that the compositor would then decode a second
   time.)
7. **Colour is authored true-RGB; the channel reorder happens once, in
   `render::color::to_ts_color`.** *(Added 2026-08-22 — found while building
   C1, and the reason this document is worth having.)* tiny-skia stores a pixel
   as `[r, g, b, a]` in memory order, and our chrome pixmaps are memcpy'd
   straight into Flatland images whose format is `B8G8R8A8` — byte 0 is
   **blue**. Anything crossing that boundary therefore has red and blue
   exchanged unless something reorders it.

   Before C1 nothing did, and the mismatch had been absorbed **in the config
   file** instead: `camellia.toml`'s `focused_color = "#6e0000"` (dark red)
   rendered navy, and every pre-C1 screenshot shows it. Flat fills tolerate
   that — you pick whatever hex yields the colour you want — but it fails the
   moment pixels come from somewhere that cannot be hand-tuned. Colour-emoji
   glyphs are exactly that: swash returns real RGBA bitmaps. So the swap is now
   compensated in code, at one function, and every colour and every chrome
   asset is authored as true RGB.

   **Consequences for later tasks.** C2's rounded-rect alpha masks and C3's
   pre-blurred 9-slice shadows are *authored assets*: generate them as true
   RGB(A) and route their colour through `to_ts_color`, exactly as C1's glyph
   blitter does. Do not bake a pre-swapped asset — it will be indistinguishable
   from a correct one on greys and on green (both invariant under the swap),
   and wrong everywhere else. A `/data/camellia.toml` written before C1 keeps
   pre-swap values and will look wrong until deleted; swapping each hex
   colour's first and last byte pair converts it (the reorder is an
   involution, pinned by a test).

8. **A solid fill is authored sRGB and converted to linear once, in
   `render::color::srgb_to_linear`.** *(Added 2026-08-25 — found while giving
   the desktop a backdrop.)* This is the third member of decisions 4 and 7's
   family, and the least obvious, because it is the **one place the platform
   does not convert for us**:

   | surface | what Flatland is given | who converts |
   |---|---|---|
   | image buffer | `B8G8R8A8`, mapped to `eB8G8R8A8Srgb` | **Vulkan**, on sample — author sRGB and be right |
   | `SetOpacity` | a float, documented linear | us, decision 4 |
   | `SetSolidFill` | a `ColorRgba` of floats, **no format attached** | us, decision 8 |

   `ColorRgba` is four named `float32` fields, so decision 7's byte reorder does
   **not** apply — a struct with a `red` field has no byte order to get wrong.
   But Scenic reads those floats as linear. Handing it sRGB renders far too
   light, and measurably so: `#808080` was sent as `0.502`, re-encoded for
   display, and came out at **188** instead of 128 on FEMU. The two rules pull
   in opposite directions on the same call, which is exactly why both are cited
   at the call site.

   The conversion reuses this module's single [`GAMMA`] approximation rather
   than the exact piecewise sRGB curve: the round trip lands within one
   quantisation step (128 → 129, verified on device), and a second transfer
   function here would invite precisely the confusion the module exists to
   prevent.

## 4. Architecture & code artifact

One pure module, no Fuchsia deps:

```
camellia_wm/src/render/color.rs
  pub const GAMMA: f32 = 2.2;
  pub fn perceptual_to_linear_alpha(p: f32) -> f32   // clamp(0,1), NaN->0, p^2.2
  pub fn linear_to_perceptual_alpha(a: f32) -> f32   // inverse, a^(1/2.2)
  pub fn to_ts_color(c: Rgba) -> (u8, u8, u8)        // decision 7
```

D1 and C4/C5 import the alpha helpers; `chrome.rs` (`fill_rect`) and
`render/title_text.rs` (the glyph blitter) already import `to_ts_color`, and
C2/C3 must. ROADMAP_LIBCOSMIC/W3 inherits decision 6.

**Reference ramps.** `documentation/assets/c0/` holds two 11-step strips, each
drawn over **both** a white and a black backdrop — a gamma error is nearly
invisible against one and obvious against the other:

| File | What it shows |
|---|---|
| `opacity_ramp_naive.png` | The bug: a time-linear alpha handed straight to `SetOpacity`. Perceptually back-loaded — steps crowd at the opaque end and the transparent end falls off a cliff. |
| `opacity_ramp_perceptual.png` | The policy: perceptual progress through `perceptual_to_linear_alpha` first. Evenly spaced to the eye. |

They are **reference** images, not goldens: `third_party_patches/gen_c0_ramps.py`
computes them on the host from the policy, so they show what each domain is
*supposed* to produce. Device goldens arrive with C4 through the B8 harness, and
comparing the two is the actual check. Note the generator composites **in linear
light** (decode → lerp → encode), because that is what Flatland does; lerping the
sRGB bytes directly is a different operation and yields a visibly different
ramp — the first draft of the generator got this wrong, which is a fair
demonstration of why the policy is written down.

## 5. API / Protocol, Performance, Security

- **No FIDL, no manifests, no capabilities.** Pure policy + one pure module.
- **Performance:** `powf` per animated transform per frame — nanoseconds,
  amortized by D1's per-frame tween loop; zero allocations.
- **Security:** none (no inputs cross a trust boundary).

## 6. Automated testing instructions

Unit tests inline in `render/color.rs` — 8 cases, all green (2026-08-22):
`fx test camellia_wm_tests --test-filter '*color*'`.

1. **Endpoints exact** — `f(0) == 0`, `f(1) == 1` both directions. These are
   the visually critical points: a "fully transparent" fade landing at 0.0001
   shows as a faint ghost, and a "fully opaque" one at 0.9999 leaves a window
   subtly milky. The implementation special-cases them rather than trusting
   `powf`'s precision.
2. **Round-trip** — `|g(f(p)) - p| < 1e-4` across a 1000-step sweep.
3. **Monotonic and bounded** — strictly increasing over 1000 steps, always
   within `[0, 1]`. A non-monotonic curve would make a fade visibly reverse
   mid-flight.
4. **Hostile inputs** — negative, `>1`, `±inf` and `NaN` all clamp (`NaN → 0`).
   This is not defensive padding: `SetOpacity` outside `[0, 1]` is a Flatland
   *error*, which would tear down the session's Flatland channel.
5. **Midpoint pin** — `f(0.5) ≈ 0.2176`, and separately `f(0.5) < 0.5`. The
   inequality is the one that catches an inverted correction, which is the
   classic gamma bug and which a tolerance check alone would let through.
6. **The motivating asymmetry** — a naive time-linear alpha is still ~73 %
   opaque *perceptually* at the halfway point, while the policy curve is at
   50 %. This is decision 4's justification, executable.
7. **Channel order** (decision 7) — pure red must reach tiny-skia as
   `(0, 0, 255)`, pure blue mirrored, while **green and greys are invariant**.
   The invariants are the interesting assertion: they are why the swap survived
   undetected through B1–B5 and every chrome screenshot until colour emoji
   arrived.
8. **The reorder is an involution** — applying it twice is the identity, which
   is what makes a pre-C1 `camellia.toml` mechanically convertible.
9. **sRGB → linear** (decision 8) — endpoints exact (a "black" backdrop that
   renders at 3/255 is a visible haze on an OLED panel), monotonic across the
   range, and mid-grey lands near 0.22 rather than 0.5. The midpoint assertion
   pins the *direction*, which is the half that was wrong on device.

Golden/visual verification (deferred to first consumer, procedure fixed here):
when C4 lands, render both §4 ramps on FEMU, screenshot via
`fuchsia.ui.composition.Screenshot` (B8 harness when available, manual
`ffx target screenshot` until then), and check that the on-device
`SetOpacity` ramp matches `opacity_ramp_perceptual.png` against both
backdrops. Store the screenshots as the inaugural B8 goldens for translucency.

**Superseded (2026-08-26).** C4 was reversed — Camellia does no translucent
chrome and no inactive dim ([c4_translucency.md](c4_translucency.md) §8) — so
there is no translucency golden to store. B8's inaugural set pins C0 through
`blank_session/desktop` instead, which is the crop that would have caught
decision 8's sRGB-vs-linear error (`#808080` rendering at 188). Decisions 4 and
7 remain live and load-bearing: opacity is still animated perceptually (D1/D2
convert at one emission point) and the channel reorder still applies to every
chrome raster.

## 7. Close-out — what the verification pass changed (2026-08-22)

The document was written from doc comments; this pass checked each claim
against source. Three changes:

1. **The linear-compositing claim got much stronger evidence.** §2 previously
   cited "flatland.fidl / Scenic docs" for cross-surface blending. The real
   proof is in Scenic's renderer: `ConvertToVkFormat` maps our
   `PixelFormat.kB8G8R8A8` to `vk::Format::eB8G8R8A8Srgb`, and the render
   targets are `_SRGB` too. Vulkan `_SRGB` formats decode on sample and encode
   on write, with blending in between — so linear compositing is a property of
   the pipeline, and "content is authored sRGB" (decision 1) is what the
   platform *requires*, not a Camellia convention. This also tightens decision
   6 from a preference into a requirement for W3.
2. **Decision 7 (channel order) is new**, and is the reason this task was worth
   doing rather than filing. It was found while implementing C1 — colour emoji
   are the first pixels in the system that cannot be hand-tuned around a swap —
   and it now has one implementation, two tests, and explicit instructions for
   C2/C3's authored assets.
3. **`to_ts_color` moved from `chrome.rs` into `render/color.rs`** so all
   colour-domain conversion lives in the module this document names. `chrome.rs`
   and `title_text.rs` call it there.

Smaller corrections: the `SetOpacity` citation is `flatland.fidl:666`, not
`:671`; the two ramps are named `naive`/`perceptual` (the original
"`SetOpacity` ramp vs baked-sRGB ramp" framing conflated *which layer blends*
with *which alpha curve is used* — decision 3 already forbids implementing one
effect across both layers, so a ramp comparing the layers would depict
something the policy prohibits; comparing the two alpha curves is the question
D1 and C4 actually face).

**Acceptance (ROADMAP_WM.md C0):** this document merged ✅; `render/color.rs` +
tests green ✅ (8/8); reference ramps generated ✅; C1 already cites decisions 5
and 7 at its blend and reorder points ✅. Remaining by construction: C4/C5/D1/D4
cite decision numbers instead of re-deciding blend maths, and W3 inherits
decision 6.
