# K11 — Stem darkening and gamma, then Regular

**Status: DONE — built, tested and accepted on FEMU by the operator.** Not yet
seen on a real GPU (§8). Follows
[K5](k5_smooth_text.md) (unhinted text) and
[C24](c24_interface_weight.md) (Medium).

## 1. Goal

Text drawn a little heavier at small sizes, as macOS does, so the interface
can return from IBM Plex Sans Medium to Regular and stay easy to read, in the
dark and the light theme alike.

## 2. The two effects

- **Stem darkening** changes the *shape*: outlines grow by a fraction of a
  pixel at small sizes, where a stem is one or two pixels wide and
  antialiasing turns it grey.
- **Gamma correction** changes the *blending*. A glyph's edge pixel that is
  half covered should give half the light. Pixel values are not
  proportional to light (sRGB), so mixing the values directly, as Camellia
  does, comes out too dark: light text on dark loses weight, dark text on
  light gains it.

FreeType's own account says the two belong together
(<https://freetype.org/freetype2/docs/hinting/text-rendering-general.html>).

## 3. Measured

Off the device: the real cosmic-text 0.19 and swash 0.2.10 over the shipped
fonts, unhinted, blended as `iced_tiny_skia` blends. A pangram with digits.

**Weight.** Medium has 30% more ink than Regular at every size.

**Darkening alone.** FreeType's default curve gives a total stem growth of
0.4 px for stems up to 0.5 px, 0.275 px from 1 to 1.667 px, and none from
2.333 px. Ink against undarkened Regular:

| Text size, device px | Standard | Strong (1.5x) | Medium |
|---|---|---|---|
| 14 (scale 1.0) | +27% | +41% | +31% |
| 19 (scale 1.35) | +20% | +30% | +30% |
| 24 | +8% | +12% | +30% |
| 28 (scale 2.0) | 0 | 0 | +30% |

SemiBold headings gain 2% at 17 px and Bold titles nothing: their stems are
already past the curve.

**Light.** The change in light, per em squared, at 19 px. A perfect blend of
Medium gives 6.2 on either background.

| | Light on dark | Dark on light |
|---|---|---|
| Medium, today | 5.1 | 7.2 |
| Regular, standard | 4.6 | 6.8 |
| Regular, standard, mild correction (exponent 1.4) | 5.0 | 6.4 |
| Regular, strong, mild correction | 5.5 | 6.9 |
| Regular, standard, full correction (2.2) | 5.7 | 5.8 |

So today the same text is about 40% heavier in the light theme. Correcting
both directions fully evens out the light, but on the samples it looks too
heavy on dark and too thin on light.

**macOS** (Safari on a MacBook Pro, pixel ratio 2, the operator's capture at
full resolution, 2026-12-23): Plex Regular and Medium, black on white and
white on black, with and without font smoothing. Ink added by smoothing, for
Regular:

| Text size, device px | Dark on light | Light on dark |
|---|---|---|
| 14 | +18% | +46% |
| 16 | +17% | +43% |
| 19 | +19% | +51% |
| 24 | +19% | +41% |
| 28 | +19% | +35% |
| 40 | +19% | +25% |

- Unsmoothed, the ink is the same in both colours and Medium has 1.30 times
  Regular's, as here: the capture and the off-device measurement agree.
- **Dark text grows by a fixed share of its size**: 1.3% of an em in all,
  which reproduces macOS's ink within 1% from 19 px up (4-5% less at 14 and
  16). Medium gains the same absolute amount, so the weight does not matter.
- **Light text gets a correction on top**, fading with size, as an edge
  effect does. The colour table (§4) with exponent 2.0 for light text alone
  is within about 5% of it at every size measured.

**swash's emboldening is not centred.** It is a port of FreeType's, without
FreeType's halving of the strength: a strength of `s` grows a stem by `2s`
and moves the glyph by `s` right and up. At 19 px a lower-case `o` moved
0.12 px across and 0.14 px up. Passing half the growth and moving the outline
back by the same amount leaves it within 0.02 px.

## 4. Design

**One flag per glyph.** `CacheKeyFlags::STEM_DARKENING`, a new flag in
cosmic-text's glyph cache key, turns on both effects. Without it every glyph
is upstream's. `CacheKeyFlags::for_rendering(hinting, stem_darkening)` is the
one place that combines the two settings: hinted text is never darkened,
since its stems are already snapped to whole pixels.

**Darkening: one place.** `swash_image` in the cosmic-text fork rasterises
every glyph of the WM's titles, the CPU apps and the GPU apps.

- **The rule is macOS's: 1.3% of the text size**, at every size and weight.
  One constant, so no curve and no stem widths; and the effect is the same at
  every display scale.
- Colour glyphs (emoji) are rendered first, on their own: swash does not
  embolden them, but would still move them back with the outline.
- The outline is moved back before a synthesised italic slants it, so the
  slant does not turn the move into a sideways one.
- The outline text iced draws on a canvas (`swash_outline_commands`) does the
  same.
- **Advances do not change**, so darkening moves no text. The change to
  Regular does: its text is about 2% narrower.

**Gamma: one formula, for light text only.** By Skia's method: the coverage
which, blended the ordinary way, gives what a blend with exponent `g` would
over the opposite background. With `t` the text's luminance (Rec. 709 weights
on the sRGB values, 0-1), `b = 1 - t`, `g = 1.4`, and coverage `c`:

```text
out(c) = (t^g * c + b^g * (1 - c))^(1/g)
result = (out(c) - b) / (t - b)
```

The assumed background is the text's opposite, not black, so the lift shrinks
to nothing as the text nears mid-grey: secondary text does not jump in weight.
Text with a luminance of 130 of 255 or less is left alone.

| Path | Where it applies |
|---|---|
| CPU apps | `iced_tiny_skia`'s `GlyphCache::allocate`, already keyed by colour: once per cached glyph |
| Window titles | `title_text::raster_title`, from the colour before its red and blue are exchanged |
| Text drawn pixel by pixel (the Text Editor's line numbers) | `SwashCache::with_pixels` |
| GPU apps | `cryoglyph`'s fragment shader: the same formula, as a third content type, only for sRGB-blended targets |

The CPU paths read a 256-entry table per luminance, made once
(`light_text_coverage`). Every path corrects the mask before the text's own
opacity, so fading text matches between CPU and GPU.

**The setting.** `Fonts.stem_darkening` (`camellia.settings`), on by default,
stored with the fonts, live, and per account. Settings > Fonts has a "Stem
darkening" switch, inert while hinting is on; `settings-ctl theme fonts
darkening on|off`.

**The interface weight.** Regular, so what C24 added for Medium goes:

- `font::regular_weight()` in the libcosmic fork: buttons are upstream's again.
- The Weight choosers in Settings. A family is used at Regular, or at the
  nearest weight it has: cosmic-text leaves a family that lacks the weight
  asked for. `settings-ctl` still takes a weight.

**The Text Editor** built its own attributes, without K5's flag, so its text
was still hinted. It takes `rendering_flags()` now; an open document takes a
change of the setting when it is next opened.

**Not chosen.**

- *Blending all of Camellia's drawing in linear light.* It is the textbook
  answer, but tiny-skia has no such mode, it would change every translucent
  surface, and it breaks the colour policy (C0). Flatland already composites
  whole surfaces in linear light; text is mixed before that, inside each
  app's buffer.
- *FreeType's curve.* It stops at 28 px, so Regular at scale 2.0 would have
  lost 30% of Medium's ink; macOS darkens there too.
- *A strength slider, or per-theme strengths.* One tuned value; the formula
  follows the text's own colour, so it is right for light text on a coloured
  button too.

**Not covered.** Camellia Browser's pages: Chromium draws its own text, with
its own correction. The iced-0.14 fixture (`hello_world_app`).

## 5. Side effect: headings and titles

The rule applies to every weight, so SemiBold headings and Bold window titles
get a little heavier too, as they do on macOS.

## 6. Choosing the strength

The operator picks from the second sample sheet, in both themes: today's
Medium (A), the FreeType curve (C), and macOS's darkening with the full (M),
a mild (N) and no (P) correction of light text. In the light theme M, N and P
are the same.

**The operator prefers N**: growth 1.3% of the text size, exponent 1.4 for
light text, none for dark. Confirmed on FEMU before any golden moved.

The capture page used only IBM Plex (SIL Open Font License) and a common
pangram. The capture stays out of the repository; only the numbers above are
recorded.

## 7. Rollout

Built and tested in two steps, so that a changed picture had one cause.

1. **Mechanism and setting, off**: both effects behind the flag, the setting
   with its default off, and no Weight choosers in Settings. No golden moves,
   so the libcosmic button patch stays: without it buttons would be Regular
   beside Medium text.
2. **On, with Regular**: `DEFAULT_STEM_DARKENING` (`camellia_fonts`, and the
   iced fork's copy for clients that watch no settings),
   `DEFAULT_INTERFACE_WEIGHT = 400`, the button patch reverted, and the Text
   Editor on `rendering_flags()`. The text crops are re-blessed once, after the
   operator has accepted the result on FEMU.

An account that chose a font before this keeps the weight stored with it;
choosing the font again, or Reset fonts, gives Regular.

## 8. Testing

- **Unit, in the font server's tests** (they draw with the real fonts): ink
  grows by 15-21% at 14, 19, 28 and 40 px; the centre of `o` moves less than
  0.05 px; advances are equal; an emoji is the same picture in the same place.
- **Unit, the table:** 0 and 255 are fixed, it never decreases, dark text is
  left alone, and neighbouring greys never jump.
- **Unit, the WM and the runtime:** hinted titles are identical with the
  setting on or off; darkened ones gain ink and stay in place; each setting
  falls back to its own default.
- **T3 `stem_darkening_off`:** the switch redraws an open window's title at
  once, as it was before K11.
- **CPU against GPU:** the text crops of `gallery_cpu_gpu` and `gallery_gpu`
  differ by at most 1 of 255.
- **Goldens:** with both effects off no picture moved. With them on only text
  did, and what is sized by it.
- **Cost:** none measurable. Rasterising a glyph takes 1-2.5 us on the
  development machine, before and after, and each is cached.

**Open:** the GPU shader on a real GPU. FEMU draws with software Vulkan, which
would hide a driver's `pow(0, x)`; the shader avoids it. Look at white text in
a GPU-drawn app on the NUC or on an Intel host's GPU.
