# B6 — WM glyph & shaped-title caches

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic B remainder, **B6**. Depends:
C1 ([c1_titlebar_text.md](c1_titlebar_text.md)), K2b. Client-side note: apps
already have this (cosmic-text `SwashCache` inside iced — the B21 review
verdict); B6 is WM-only.

## 1. Goals & Non-Goals

**Goals**

- Steady-state chrome work performs **zero shaping and zero glyph
  rasterization**: title re-draws (resize re-raster, restyle) hit caches at
  both levels — per-glyph alpha masks and whole shaped lines.
- Cache behavior is observable (B7 counters) and bounded (no unbounded
  growth across long sessions with many transient windows).

**Non-Goals**

- No icon cache yet (chrome renders no icons until a close-glyph/app-icon
  lands — the seam is shaped to take one, scope deferred). No cross-process
  cache. No changes to app-side text.

## 2. Architecture — two cache levels in `ChromeFonts`

```
Level 2: ShapedTitleCache (NEW, render/title_cache.rs)
  key:   (title: Arc<str>, avail_px: u32, style_generation: u32)
  value: ShapedTitle (C1's output: positioned glyph ids + metrics)
  policy: LRU, cap = 2 × max windows seen (small; entries are KBs)
  invalidation: style_generation bumps on theme reload / scale change
                (one integer compare — no deep equality)
        │ miss → C1::layout_title (cosmic-text shaping)
        ▼
Level 1: cosmic_text::SwashCache (EXISTS — persist it)
  per-(glyph id, font, size) alpha masks; today C1 would create it
  per-ChromeFonts; B6 guarantees it lives for the WM's lifetime inside
  ChromeFonts (K2b already placed it there) and never resets on redraw
        │ miss → swash rasterization
        ▼
  tile raster (C1::raster_title) — blit cached masks
```

Counters (B7 `render/` tree): `title_shape_hits/misses_total`,
`glyph_raster_misses_total` (SwashCache misses observed at blit time),
`title_cache_evictions_total`. Steady-state acceptance reads these.

## 3. Design decisions

1. **Key on `avail_px`, not window width** — resizes that don't change the
   text's available space (e.g. vertical) must hit.
2. **`style_generation` integer** instead of hashing theme state — cheap,
   correct-by-construction with A4's reload path (which already knows when
   style changed).
3. **LRU over per-window ownership:** titles repeat across sessions
   (launch/close loops) and workspaces; a small shared LRU beats per-tile
   storage and survives window churn — the A5 rapid launch/close loop is the
   sizing scenario.
4. **SwashCache unbounded is fine** — bounded in practice by (faces ×
   glyphs-used × one size per scale); reset only on scale/theme-font change
   (same generation bump), matching cosmic-text's intended use.

## 4. API & Protocol / 6. Security

None / none. Pure in-process caching.

## 5. Performance Impact Assessment

- Target: focus flicks / moves — 0 shaping (already guaranteed by C1's
  gating); resize-drag of a titled window — shaping only if `avail_px`
  changed, glyph raster ~0 (all masks cached after first frame).
- Memory: LRU cap bounds level 2; level 1 measured in the K2b RSS check.
- The B7 `raster_ns` p95 on the resize scenario must drop vs C1-without-B6
  (recorded as the H6 baseline delta).

## 7. Automated testing instructions

Unit (`--test-filter title_cache`):

1. Hit/miss: same (title, avail, gen) twice → 1 shape call (count via a
   test-injected shaper fn); differing avail_px → miss; vertical-only
   resize scenario (same avail) → hit.
2. Generation bump invalidates everything logically (old entries
   unreachable) without clearing storage eagerly — and eviction counter
   moves as stale entries fall out.
3. LRU bound: insert 10× cap distinct titles → size ≤ cap, oldest evicted
   first.
4. Churn property test (A5-style): random launch/close/retitle/resize ops —
   cache size bounded, hits monotonically dominate after warmup, no panics.
5. `Arc<str>` key equality does not clone titles on lookup (no allocation in
   the hit path — assert via a counting allocator in the test or API shape:
   lookup takes `&str`).

On-FEMU QA: open 3 titled windows; 60 s of focus flicks + moves + one
resize-drag; `ffx inspect` shows `title_shape_misses_total` frozen after
warmup and `glyph_raster_misses_total` frozen; acceptance = miss counters
static during steady-state interaction (the ~100% hit-rate criterion).

---

## 8. Implementation design (2026-08-23)

The outline above survives contact with the code, with four concrete decisions
the sketch did not settle. They are recorded here before the build, per
[DEVELOPMENT_RECIPE.md](../DEVELOPMENT_RECIPE.md) phase 1.

### 8.1 `ShapedTitle` must stop owning a `cosmic_text::Buffer`

C1's `ShapedTitle` wraps a live `Buffer`, and a `Buffer` is neither `Clone` nor
independent of the `FontSystem` that shaped it. That makes it uncacheable in
two separate ways:

- **Borrow.** A cache living inside `ChromeFonts` hands out `&ShapedTitle`,
  which keeps `ChromeFonts` immutably borrowed; `raster_title` needs
  `&mut ChromeFonts` for the `SwashCache`. The two cannot coexist.
- **Lifetime.** A `Buffer` is a shaping *workspace* — it holds scratch state
  sized for the last text it saw. Retaining dozens of them across a session is
  the opposite of what a cache is for.

So B6 converts `ShapedTitle` into an owned, `FontSystem`-free value:

```rust
pub struct PlacedGlyph { cache_key: CacheKey, x: i32, y: i32 }
pub struct ShapedTitle { text: String, width_px: f32, line_height: f32,
                         glyphs: Vec<PlacedGlyph> }
```

`layout_title` walks the buffer's layout runs once, calls
`LayoutGlyph::physical((0.0, run.line_y), 1.0)` per glyph, and drops the
buffer. The cached value is then a plain `Arc<ShapedTitle>` — cheap to clone,
with no outstanding borrow of anything.

**The correctness question this raises** is whether pre-computing the physical
placement at origin `(0, 0)` and adding the raster origin afterwards produces
the same glyphs as C1's `physical((origin_x, dy + line_y))`. It does, because
both offsets the raster adds are **integers** (`origin_x` is an `i32`, `dy` is
`.round()`ed), and `SubpixelBin::new` bins on the fractional part alone:
`trunc(p + n) == trunc(p) + n` and `fract(p + n) == fract(p)` for integral `n`.
This holds across the sign boundary too — the binner's negative branch is
written to keep the floor-based binning continuous — so a title dragged off the
left edge of the screen is not a special case. This is not obvious, so it is
pinned by a unit test that sweeps offsets on both sides of zero against
`physical()` computed directly.

### 8.2 The key carries `font_px`, not only `style_generation`

The sketch (§3.2) keys on an integer `style_generation` bumped by A4's reload
path. That is kept — it is the only thing that can express "the font *database*
changed" or "the DPI scale changed", neither of which is visible in the style
struct. But the key also carries `font_px.to_bits()`.

The reason is failure mode, not cost: a missed generation bump after a font-size
change yields glyph positions computed for the old size, i.e. silently
mis-rendered chrome that no test would catch. One extra `u32` in the key makes
that class of bug unrepresentable. `color` is deliberately **not** in the key —
colour is applied at blit time from the coverage mask, so a re-themed titlebar
re-blits without re-shaping, which is exactly the behaviour B6 exists to
provide.

### 8.3 Two-level map, so the hit path allocates nothing

Test 5 in §7 asks that a lookup not clone the title. A single `HashMap` keyed on
a composite `(Arc<str>, u32, u32)` struct cannot be probed with a `&str`
(`Borrow` cannot synthesize the other fields), so a lookup would have to build
an owned key first — an allocation on the *hit* path, which is the path that
matters.

The cache is therefore `HashMap<Arc<str>, Vec<Entry>>`: the outer probe uses
`Arc<str>: Borrow<str>` and allocates nothing, and the inner `Vec` — one entry
per `(avail_px, generation, font_px)` a given title has been drawn at, in
practice one or two — is scanned linearly. `Arc<str>` is allocated only on a
miss.

LRU is a `seq` stamp per entry plus a linear scan for the minimum on eviction.
With a capacity in the tens this is cheaper than maintaining an intrusive list,
and it happens only on inserts past the cap.

### 8.4 Level-1 misses are counted by watching `SwashCache::image_cache.len()`

`SwashCache::get_image` gives no hit/miss signal, and wrapping every glyph in a
`contains_key` probe would duplicate the hash work B6 is trying to save.
Instead, `image_cache` is `pub` and only ever grows (nothing removes entries but
our own explicit reset), so the raster path samples `len()` before and after a
title and attributes the delta to `glyph_raster_misses_total`. Two samples per
title, zero per-glyph cost, exact.

Per §3.4 the swash cache is reset only on a generation bump (scale or font
change) — a size change invalidates every mask in it, and it is the one moment
where letting it grow would be a genuine leak.

### 8.5 Stats plumbing

`ChromeFonts` accumulates its own `TextCacheStats`; `wm.rs` mirrors them into
`WmMetrics` at the same point it mirrors everything else, and `WmInspect`
publishes them under `render/`. This keeps `ChromeTile::redraw`'s signature
unchanged — the tile does not learn about metrics.

Published counters: `title_shape_hits_total`, `title_shape_misses_total`,
`title_cache_evictions_total`, `title_cache_entries`,
`glyph_raster_misses_total`, `glyph_cache_entries`.

---

## 9. Close-out (2026-08-23) — built, unit-tested, QA'd on FEMU

Landed as designed, with the deviations recorded in §8 and three findings below.

### 9.1 What shipped

- `camellia_wm/src/render/title_cache.rs` — the pure level-2 LRU, generic over
  its value, 12 unit tests including the A5-style randomized churn property.
- `render/title_text.rs` — `ShapedTitle` flattened out of `cosmic_text::Buffer`
  into owned `PlacedGlyph`s; `layout_title`/`raster_title` now take
  `&mut FontSystem` (+ `&mut SwashCache`) rather than `&mut ChromeFonts`, which
  is what makes the cached value borrow-free.
- `chrome_fonts.rs` — `ChromeFonts::{shape_title, raster_title,
  on_style_changed, set_window_count, cache_stats}`. This is now the WM's text
  front door; `chrome_tile.rs` calls the cached pair and never touches
  `layout_title` directly.
- B7 counters `title_shape_{hits,misses}_total`, `title_cache_evictions_total`,
  `title_cache_entries`, `glyph_raster_misses_total`, `glyph_cache_entries`
  under `root/render/`.

### 9.2 Finding 1 — integral translation is invariant for the *mask*, not quite
### for the *position*

§8.1's soundness argument is right about the thing that matters and wrong at one
edge, which the test written to check it caught immediately.

`CacheKey` — the mask selector, and the only thing that can render visibly wrong
text — is invariant under any whole-pixel shift, in both axes and on both sides
of zero. The integer position is exact in X everywhere. In **Y below zero** the
baked-plus-offset value can differ from the directly-computed one by one pixel,
because cosmic-text hints the Y axis with `trunc`, which rounds *toward zero*
rather than down, so `trunc(v + n) != trunc(v) + n` across the sign change.

Unreachable in chrome (`origin_x` is a positive inset, `dy` centres a line
inside the bar) and, where reachable, it describes a glyph above the tile's top
edge, which the raster loop clips anyway. Pinned by
`placement_is_translation_invariant_for_integral_offsets`, which asserts the
mask invariant everywhere and the position invariant in its true domain, rather
than being weakened to hide the boundary.

### 9.3 Finding 2 — a live theme reload never re-rastered titlebars (fixed)

Found by the on-device invalidation test: after a config reload that changed
`title_font_px`, the glyph cache emptied (correct) but no titlebar redrew, so
chrome kept its old style until something else happened to that window.

The cause predates B6: `chrome_diff` sees only geometry, and C1's `retitled`
check sees only text, so a theme change is invisible to both. `Restyled` covers
a floating/tiled **mode** change, not a style change. Fixed with
`CamelliaWm::chrome_restyle_pending`, set by `load_config` and consumed once by
the next `reconcile_chrome_tiles` — the same out-of-band idiom
`chrome_surface.mark_full_damage()` already uses for the surface. Without it
B6's generation bump would clear level 1 for no visible benefit.

### 9.4 Finding 3 — titlebar text had red and blue swapped (fixed)

C0 decision 7 reorders channels because tiny-skia writes `[r, g, b, a]` and
Scenic reads `B8G8R8A8`. `chrome::fill_rect` applies it and the colour-emoji
branch of `raster_title` applies it — but the **grayscale coverage** branch,
which draws every ordinary title, did not. Titlebar text and titlebar fills
therefore disagreed about what a colour meant.

It survived all of C1 because the default `title_text_color` is `#cdd6f4`, a
near-grey whose red and blue channels differ by 0x27 — the swap was simply not
visible. It became obvious the moment B6's QA set a saturated colour: pure red
titles rendered blue. Fixed at the top of `raster_title` (one reorder per title,
not per pixel) and pinned by
`title_pixels_reach_the_buffer_in_the_display_channel_order`, which asserts
against `fill_rect` so the two paths cannot drift apart again.

Note for anyone reading a `camellia.toml`: the packaged palette is **not**
affected and was already correct. Post-C1 the displayed colour equals the file
value, so the packaged navy/dark theme is what it says it is.

### 9.5 FEMU acceptance (2026-08-23)

`workbench_eng.x64`, 3 windows (`cosmic_gallery_app`, `cosmic_hello_app`,
`hello_world_app`), counters read with
`ffx inspect show core/session-manager/session:session/camellia_wm`.

| Scenario | Result |
|---|---|
| Warm-up: 3 windows launched | 4 shapes, 41 glyph masks |
| 30 s idle | every counter frozen |
| `input text` x5 into the focused window | every counter frozen |
| **4th window, title already seen** | **+1 hit, +0 shapes, +0 glyph rasters** |
| Theme reload (`title_font_px` 13 -> 18) | +3 shapes (one per window), level 1 dropped to 0 and refilled at the new size (38 masks); the 4 stale level-2 entries stayed resident for LRU, per §8.3 |
| Whole session | `liveness_violations_total = 0` (B23a clean) |

The fourth row is the acceptance: a titlebar reached the screen with **zero
shaping and zero glyph rasterization**. Miss counters were static across every
steady-state interaction that could be driven headlessly.

**Not covered on device:** focus flicks, title-bar moves and a resize-drag, all
of which need mouse input. `ffx`'s `input` tool injects only touch and
modifier-less keys (the B4 close-out §7.5 / B8 prerequisite), and G4
deliberately does not interpose touch, so no drag can be staged headlessly.
Those paths are covered off-device instead — `a_vertical_only_resize_hits` is
the resize case and `glyph_masks_are_rasterized_once_per_title_however_often_it_is_drawn`
runs 60 frames of redraw — and they are worth an eyeball pass whenever a human
is next in front of FEMU. B8's golden screenshots are the real fix.

### 9.6 Left open deliberately

- **No icon cache.** Chrome still renders no icons; the seam takes one when a
  close-glyph or app icon lands (§1 non-goal, unchanged).
- **The H6 `raster_ns` p95 delta** against a C1-without-B6 baseline is not
  recorded: FEMU's ~11 Hz frame signal makes the comparison meaningless (H0),
  and the win is anyway visible in the miss counters, which is the acceptance
  the roadmap asked for.
