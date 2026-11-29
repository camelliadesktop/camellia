# B33 — The snap preview as a filled rect; retire the shared chrome surface

Status: **done 2026-09-27** -- unit tests + operator hand pass (§5). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) B33.

## 1. Why

`chrome.rs` allocates a **display-sized** BGRA sysmem collection of
`CHROME_BUFFER_COUNT = 3` buffers plus a display-sized CPU `Pixmap`: four full
frames, ~33 MB at 1080p and ~130 MB at 4K. B3 moved every window's chrome into
its own tile and C2 stopped building damage for them, so since C2 the surface
draws exactly one thing: the translucent drag-to-edge / swap-drag **snap
preview** rectangle. The rest of the machinery -- the buffer ring, the damage
tracker, the stride-aware copies, the release-fence plumbing, the
`ChromeBufferReleased` message and B14's cache clean -- exists for one
rectangle.

The chrome transform itself does two other jobs and both stay: it is the z
position above the windows, and it carries the WM's hit regions (G4's infinite
region, or the fallback per-chrome regions). Hit regions belong to a transform,
not to its content (`flatland.fidl` `SetHitRegions`: "each hit region is
placed in the coordinate space of the owning Transform"), so the transform
keeps working with no image on it.

## 2. Design

- `chrome::Chrome` becomes `chrome::ChromeLayer`: the transform, the
  `ChromePalette` (still read by the header tiles) and the preview. Construction
  is synchronous and allocates nothing.
- The preview is a **child transform** of the layer carrying a Flatland
  **filled rect** (`CreateFilledRect` + `SetSolidFill`), `desktop.rs`'s
  mechanism. A child, not the layer's own content, so moving the preview never
  moves the fallback hit regions. `SetTranslation` places it, `SetSolidFill`
  sizes and colours it, and hiding is `SetContent(.., 0)` (clears the content,
  per `SetContent`'s contract); the applied state is cached so an unchanged
  preview issues no calls.
- **Blend:** a filled rect defaults to `SRC` (`SetImageBlendingFunction`
  doc), which would punch an opaque hole; it is set to `SrcOver` once.
- **Colour, C0 decision 8 plus one step.** The old path painted
  `resize_handle` at alpha `0x66` with tiny-skia, which stores
  **premultiplied sRGB bytes**; Scenic decoded those per channel and blended in
  linear light, so the on-screen source term was `lin(c * a)`. `SetSolidFill`
  takes a **non-premultiplied linear** colour, contributing `L * a`. To keep
  the preview pixel-identical in intent, `L = lin(round(c * a)) / a`. Because
  `lin` is convex with `lin(0) = 0`, `lin(c*a) <= a * lin(c)`, so `L` stays in
  `[0, 1]` (a Flatland requirement: out-of-range closes the channel). This is a
  pure function (`render::color::premultiplied_fill`) with tests.
- `ChromeLayer::apply(flatland)` replaces `Chrome::redraw`. The three callers
  (`redraw_chrome`, `layout_tiles`, the A14 swap drag) keep their shape.
- **Deleted:** the buffer allocation, the pixmap, `copy_*`, the ring and
  release-fence plumbing, `MessageInternal::ChromeBufferReleased`,
  `mark_full_damage`, `render/damage.rs` (its only user), `fill_rect` /
  `clear_rect`, and the Inspect counters that measured the surface:
  `chrome_bytes_written_total`, `chrome_full_repaints_total`,
  `chrome_buffer_high_water` and the `raster_ns` histogram.
  `chrome_redraws_total` stays (D7's redraws-per-present ratio is measured with
  it). `BufferRing` stays: the header tiles use it.
- The `SNAP_HYSTERESIS_PX` rationale (a preview flip damaged half the screen)
  no longer holds in cost terms -- a flip is now two Flatland calls -- but the
  hysteresis still stops the preview flickering at a band boundary, so it stays
  and its comment is corrected.

## 3. Tests

- `premultiplied_fill`: opaque colours equal `srgb_to_linear`; every channel
  stays in `[0, 1]` for every `(c, a)`; alpha passes through; the packaged
  preview colour at `0x66` matches the old decode of tiny-skia's premultiplied
  byte.
- The existing metrics tests lose their `on_raster` cases and gain one for the
  redraw counter.

## 4. FEMU acceptance

1. B8 goldens unchanged (no golden shows a preview).
2. Hand pass: drag a floating window to the left, right and top edges and
   release; in tiling mode drag a header over another cell. The preview shows
   where it did, in the same colour and translucency, with the windows visible
   through it, and disappears on release.
3. Clicks and drags on window chrome still work (the hit regions survived).
4. `ffx profile memory --process-names camellia_wm`, before and after the
   session restart that loads the new build: the `CamelliaChrome` VMOs are
   gone and the WM's total drops by about four display frames (4 x 8.3 MB at
   1920x1080 -- the pixmap is private heap, the three buffers are sysmem).

## 5. Close-out (2026-09-27)

- **Build:** clean, 0 clippy warnings; `camellia_wm_tests` green, with three
  new `premultiplied_fill` tests.
- **Hand pass (operator, FEMU):** the edge-snap and tiling swap-drag previews
  look as before -- same colour and translucency, with the windows visible
  through them -- and every hit region still routes (chrome clicks, drags,
  resizes, app bodies, CSD headers). This confirms the two assumptions the
  design rests on: a filled rect blends when set to `SrcOver`, and hit regions
  keep working on a transform that has no content.
- **Not run:** the B8 goldens (the operator judged them unnecessary: no golden
  shows a preview, and the resting scene has no chrome-layer pixels to
  change); and the memory measurement. `ffx profile memory --process-names`
  is refused by this build's default backend (`--process-names argument not
  supported by memory_monitor_2 backend`). The saving is therefore **by
  construction**, not measured: the WM no longer allocates the
  `CamelliaChrome` collection (three display-sized buffers) or the
  display-sized pixmap. To measure it later, try `--backend memory_monitor_1`,
  or find the WM's koid and use `--process-koids`.
