# C1 — cosmic-text titlebar text

**Status: DONE — built, unit-tested, and QA'd on FEMU 2026-08-22.** §8 records
every delta from the pre-build design; two of them changed behaviour outside
this task's stated scope and are worth reading before C2/C3.

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic C, **C1**. Depends: B3 (per-window
title tiles — done), K2b (`ChromeFonts`,
[k2b_wm_chrome_font.md](k2b_wm_chrome_font.md)). Pairs with B6 (cache,
[b6_wm_glyph_cache.md](b6_wm_glyph_cache.md)) and B8 (goldens).

## 1. Goals & Non-Goals

**Goals**

- Window titles render in the title tile with anti-aliased cosmic-text:
  correct weight/size from the theme, middle-ellipsized to the available
  width, RTL-correct (cosmic-text shapes bidi for us), CJK/emoji via K2
  provider faces. Focused/unfocused variants differ only per C5/C4 (opacity),
  never by re-shaping.
- Re-raster **only** when the `chrome_diff` classifier says `Restyled` /
  `Resized` / `Appeared` — a focus flick or move must not touch text.

**Non-Goals**

- No glyph/shape caching policy here (B6 owns it; C1 calls through B6's
  seam). No title *content* protocol — the title source convention below
  rides existing annotations; a richer title feed is E0. No subpixel RGB AA
  (grayscale AA only: chrome composites over variable backgrounds).

## 2. Architecture & Topology

```
title source (§3.1)                    theme (G3a) / TOML: family, size px,
   │  String                           weight, padding
   ▼                                        │
chrome_tile.rs::redraw(...)                 ▼
   │   on Appeared/Resized/Restyled only (chrome_diff, B5 — verified)
   ▼
render/title_text.rs (NEW, pure-ish core)
   layout_title(&mut ChromeFonts, text, avail_px, style) -> ShapedTitle
     cosmic_text::Buffer (single line, Shaping::Advanced)
     middle-ellipsis: binary-search the split so head+…+tail fits avail_px
   raster_title(&mut ChromeFonts, &ShapedTitle, &mut PixmapMut, origin, color)
     SwashCache glyph alpha masks → premultiplied sRGB SrcOver into the
     title tile pixmap (C0 decision 5: premultiply at this one point)
   ▼
existing tile upload path (B1 ring buffer → damage-bounded VMO copy → image)
```

`avail_px` = tile width − close-button square − paddings (existing geometry).
Vertical centering by cap-height metrics from the shaped run. Text color from
theme; the *focused* visual difference stays opacity-based (B5) so text never
re-rasters on focus.

### 3.1 Title source (convention, recorded here)

Priority: (1) element annotation `camellia: title` if present; (2) the element
`name` annotation from `ffx session add --name`, **provided it was not
synthesized by `element_manager`** (see §8.2); (3) component URL basename.
Implemented in `wm::extract_title`, captured at `PresentView` and stored on
`ChildView::title`.

A title change re-rasters exactly that window's tile. It does **not** go
through `chrome_diff::diff`: a retitled window's `Placement` is byte-for-byte
identical, so the placement diff is correctly silent about it. The companion
pure function `chrome_diff::retitled` compares what each tile last drew
(`CamelliaWm::rendered_titles`) against what it should draw, and the caller
unions the two sets. Keeping it out of `Placement` keeps the layout types free
of presentation data.

*(The pre-build text said the runtime would publish the winit window title as
an annotation, "same pattern as `camellia:preferred_*`". That pattern is not
annotations — preferred geometry rides `camellia.window/WindowGeometryRegistry`
— and an already-launched element cannot add an annotation to itself: only
whoever calls `ProposeElement` supplies them. So `camellia: title` is honoured
if a launcher sets it, and a live client-driven title feed stays E0's, exactly
as §1's non-goal says. See §8.3.)*

## 3. Design decisions

1. **Grayscale AA only** — subpixel orientation/背景 assumptions don't hold on
   composited chrome; matches COSMIC.
2. **Middle ellipsis** (macOS convention) — keeps both app name head and
   document tail visible; pure function, unit-testable.
3. **HiDPI:** shape at `font_px × device_pixel_ratio` and raster 1:1 into the
   physical-pixel tile (G1 supplies the ratio; 1.0 until then). No scaling of
   rastered glyphs, ever.
4. **Baseline snapping:** glyph origins rounded to integer physical pixels —
   crisp text; the tile never subpixel-scrolls (it moves by whole-pixel
   `SetTranslation`).

## 4. API & Protocol design

No FIDL. One new annotation key (`camellia: title`) in the existing namespace
convention (SHELL_ARCHITECTURE §3g), honoured if an element proposer sets it.
No runtime-side publication — see §3.1 and §8.3 for why that is not possible
through annotations.

New theme keys in `camellia.toml` (`[theme]`), both live-reloadable:
`title_text_color` (hex, now true RGB — §8.1) and `title_font_px` (logical
size; G1 will multiply by the device pixel ratio).

Module surface (`camellia_wm/src/render/title_text.rs`):

```rust
pub const MAX_TITLE_BYTES: usize;                 // 4 KiB input cap (§6)
pub struct TitleStyle { pub font_px: f32, pub color: Rgba }
pub struct ShapedTitle { pub text: String, pub width_px: f32, /* Buffer */ }

// pure -- no FontSystem, unit-tested directly
pub fn clamp_title(raw: &str) -> &str;
pub fn fit_middle_ellipsis(text, avail_px, measure: impl FnMut(&str) -> f32) -> String;
pub fn blend_straight_over(dst, r, g, b, a) -> PremultipliedColorU8;  // the one
pub fn blend_mask_over(dst, color, coverage) -> PremultipliedColorU8; // premul point

// font-backed
pub fn layout_title(&mut ChromeFonts, raw, avail_px, TitleStyle) -> Option<ShapedTitle>;
pub fn raster_title(&mut ChromeFonts, &ShapedTitle, &mut PixmapMut, origin_x, box_h, color);
```

`measure` is injected into the fitting search so it is testable without a
`FontSystem` and so B6 can memoize it later; it is called O(log n) times.

## 5. Performance Impact Assessment

- Shaping+raster only on title/geometry/style change; steady-state cost 0
  (B6 makes even the change path mostly cache hits). One title raster
  (~display_w × title_h worst case) is well under a chrome full repaint and
  is damage-bounded by B2.
- No allocations on the frame path; `ShapedTitle` reuse via B6's cache.
- Budget: `raster_ns` histogram (B7) p95 must not grow >10% vs pre-C1 on the
  focus-flick scenario (H6 baseline). **No pre-C1 baseline was captured**, so
  the budget is unverified as a delta; what *was* verified on FEMU is the
  property it exists to protect — with three titled windows open,
  `chrome_redraws_total` sat at 3 (one per window) and did not move over 20 s
  of idle, so title comparison does not re-raster spontaneously. H6 should
  capture the real baseline.
- `SwashCache::get_image` (used by `raster_title`) already memoizes the
  rasterized glyph bitmap, so glyph raster is a hash lookup after first paint.
  That narrows B6's remaining job to caching the *shaped run* (the
  `ShapedTitle`), not the glyphs.

## 6. Security Threat Model & Sandboxing

Titles are client-controlled strings rendered by cosmic-text (memory-safe);
length-capped (truncate input at 4 KiB before shaping) to bound shaping cost
from a hostile client. No new capabilities; annotations already flow to the
WM.

## 7. Automated testing instructions

Unit — `fx test camellia_wm_tests` (207 cases total; 12 new). All green
(2026-08-22). Filter with `--test-filter '*title_text*'`.

1. **Ellipsis** (3): text that fits is returned unchanged, including at
   exactly the available width; overlong text yields head + `…` + tail within
   budget, keeps both ends, and is the *largest* such fit; degenerate widths
   (0, negative, narrower than `…`) and empty input return empty without
   panicking.
2. **Monotonicity** (1): sweeping the slot from 0 to 60 characters wide, the
   head never shrinks — a search that rounded the split the other way would
   make text visibly jitter during a resize.
3. **Input cap** (1): `clamp_title` cuts on a character boundary, never
   mid-UTF-8.
4. **Blending** (5, the C0-decision-5 point): full coverage reproduces the
   source colour exactly; zero coverage is a no-op; 50 % white over black is
   exactly `(128,128,128)`; blending over transparent gives the premultiplied
   source; and a sweep over coverage × destination alpha proves the
   premultiplied invariant (`channel <= alpha`) always holds, so the
   `unwrap_or(dst)` fallback is unreachable rather than load-bearing.
5. **Shaping against a real `FontSystem`** (4): Latin shapes and measures;
   a long title ellipsizes within the slot; empty/blank/zero-width/zero-size
   inputs decline cleanly; and CJK, Hebrew (RTL), emoji and a mixed string all
   shape without panicking (with the Latin floor these are `.notdef` boxes —
   *fallback* correctness is K2's provider test and B8's golden; what is
   pinned here is that exotic scripts reach the raster path at all instead of
   crashing the compositor). Plus rastering clips to the pixmap and paints
   nothing when pushed far off either edge.
6. **Re-raster gating** (1, in `chrome_diff`): `retitled` reports exactly the
   windows whose text changed — not unchanged ones, not newly appeared ones
   (that is `Appeared`'s job), not removed ones. The pre-existing
   `focus_flick_is_opacity_only_no_restyle` still holds, unchanged by C1.
7. **Title source** (1, in `tests.rs`): the §3.1 priority order, including
   that a synthesized 16-character `element_manager` name is ignored in favour
   of the component name (§8.2), that blank/whitespace values fall through,
   and that whitespace is trimmed.

**On-FEMU QA — run 2026-08-22.**

1. **Titles render.** Three windows: an unnamed gallery shows
   `cosmic_gallery_app` (URL basename, correctly *not* the random element
   name), and two named windows show their names. Text is anti-aliased,
   vertically centred, and in the theme colour.
2. **Middle ellipsis.** A 104-character name renders as
   `project_notes_2026_quarterly_…s_and_a_very_long_tail_marker` — both ends
   legible, stopping short of the close button.
3. **No spontaneous re-raster.** `ffx inspect` `chrome_redraws_total` = 3
   (one per window) and unchanged after 20 s idle.
4. **Not covered on device: CJK/emoji *titles*.** There is no CLI path to set
   `camellia: title`, and element names are restricted to the component-name
   charset, so a `--name` of `你好世界 😀` is rejected by `element_manager`
   before the WM ever sees it (it logs the launch, then creates no child —
   the screen simply stays empty). Script coverage is therefore unit-tested
   (§7.5) and the WM's font database is verified to hold the CJK and emoji
   faces (K2b QA), but the end-to-end pixels wait for a title producer — E0.
   Screenshots kept for B8's golden set.

## 8. Close-out — deltas from the pre-build design (2026-08-22)

### 8.1 The chrome renderer had its red and blue channels swapped

Not a C1 feature, but C1 could not be built correctly around it. tiny-skia
stores a pixel as `[r, g, b, a]` in memory order, and the chrome pixmaps are
memcpy'd straight into Flatland images allocated as
`fuchsia.images2/PixelFormat.B8G8R8A8`, whose byte 0 is **blue**. Every colour
the chrome drew was therefore channel-swapped on screen, and
`camellia.toml` had been hand-tuned around it: `focused_color = "#6e0000"`
(dark red) rendered as navy, which is what the pre-C1 screenshots show.

Flat fills survive that — you pick whatever hex makes the bar the colour you
want. Colour-emoji glyphs do not: swash hands back real RGBA that nobody can
hand-tune, so an emoji in a title would have rendered with red and blue
exchanged. Fixed with a single documented conversion, `chrome::to_ts_color`,
used by `fill_rect` and by the glyph blitter, and `camellia.toml`'s colours
restated as true RGB (`#00006e`, `#947269`, `#276e00`). Verified on device:
the chrome looks identical before and after, which is what a correct swap plus
a correspondingly swapped config must produce.

**Migration wart:** a `/data/camellia.toml` written before C1 keeps the old
pre-swap values and will now look wrong (navy becomes dark red). Delete it and
let the WM recopy from `/pkg/data`. Restarting the emulator does the same
thing by wiping component storage.

C2/C3 inherit this: author mask/shadow assets as true RGB and let
`to_ts_color` do the reordering.

### 8.2 `element_manager` synthesizes the `name` annotation

The design's priority-2 title source is "the element `name` annotation from
`ffx session add --name`". It is that — but `element_manager` also invents one
when the caller omits it (`Alphanumeric.sample_string(&mut rng(), 16)`,
lowercased) and pushes it under the *same key*, so nothing downstream can tell
a chosen name from a generated one. Taken literally, every unnamed window
would have shown a titlebar reading `eu0x1e69zcxxvfsh`.

`wm::is_generated_element_name` filters names matching the generator's exact
shape — sixteen lowercase ASCII alphanumerics, no separators — and falls
through to the component name. A human name that collides would have to be a
single sixteen-character lowercase word, and the only consequence is showing
the component name instead.

### 8.3 Nothing publishes `camellia: title` yet

§4 originally promised "runtime-side publication is a ~20-line change in
`winit_fuchsia_runtime`", citing the `camellia:preferred_*` pattern. Two
problems: preferred geometry does not ride annotations at all (it rides
`camellia.window/WindowGeometryRegistry`), and an element that is already
running cannot add an annotation to itself — annotations are supplied by
whoever calls `ProposeElement`. So the key is honoured when a launcher sets
it, and a client-driven, changing title needs a method on E0's `WindowSelf`.
That matches §1's non-goal ("a richer title feed is E0"); it is §4 that was
wrong. The practical cost today is the untested CJK/emoji title path (§7 QA
item 4).

### 8.4 Title changes are gated outside `chrome_diff::diff`

A retitled window's `Placement` is unchanged, so extending `diff` would have
meant putting presentation data into the layout types. Instead
`chrome_diff::retitled` is a pure companion over
`HashMap<TileId, String>`, and `reconcile_chrome_tiles` unions its result with
the placement deltas. Same "one changed thing, one re-rastered tile"
discipline, no layering violation.

### 8.5 Smaller notes

- **`SwashCache::get_image` already caches rasterized glyphs**, so B6's
  remaining work is caching the shaped run, not the glyph bitmaps (§5).
- **`ThemeConfig`/`AppConfig` lost their `Eq` derive** — `title_font_px` is an
  `f32`. `PartialEq` is what the live-reload change detection actually uses.
- **Vertical centering uses the line box**, not cap-height metrics as §2
  sketched: cosmic-text already hints the Y axis and reports `line_y` /
  `line_height` per run, and centering the line box gives a stable baseline
  across scripts with different cap heights (a CJK title and a Latin one must
  not sit at different heights).
- **`Family::SansSerif`, not a hardcoded family name.** K2b points the WM's
  `fontdb` generic families at the faces the plan fetched, so this resolves to
  Roboto with the provider and to the packaged floor without it.
