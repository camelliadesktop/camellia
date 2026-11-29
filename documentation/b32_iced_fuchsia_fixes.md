# B32 — `iced_fuchsia`: correctness fixes and zero-copy rendering

Status: **done 2026-09-26** -- unit tests, FEMU pass and B8 goldens green (see §5). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B32.

`iced_fuchsia` is the iced-0.14 path (`hello_world_app`, a B8 golden fixture).
It does not use softbuffer at run time: `program.rs` drives the vendored
`iced_tiny_skia::Renderer` directly. So almost none of the libcosmic path's
B9–B17 work reached it, and several defects fixed there were never ported.

## 1. Defects

1. **The sysmem stride was ignored.** `surface.rs` set
   `stride_bytes = width * 4` and wrote the tightly packed pixmap at offset 0.
   Sysmem pads rows to `bytes_per_row_divisor` (64 on FEMU), so any width that
   is not a multiple of 16 sheared. B8 passed only because hello_world's golden
   crop rests at an aligned width.
2. **Images were never released on resize.** `surface = FuchsiaSurface::new(..)`
   dropped the old surface without `ReleaseImage`, so Scenic kept every
   generation — two images and their collection per resize, and one per launch,
   because the first layout always resizes away from the hard-coded 1280x800.
3. **A frame was lost when no buffer was free.** `compositor.present` returned
   `Ok(false)` with no free buffer, the result was ignored, and the loop cleared
   `needs_render` anyway (B16a's edge-lost redraw): the last state of an
   interaction could stay off screen until the next input. Two buffers made it
   likely (the B10 write-up records why two starves).
4. **Focus came from `ViewRefFocused`,** which A11 measured never fires for a
   window-manager child, so the app never learned it was focused.

Inefficiencies:

5. **A full-frame pixmap and a full-frame `memcpy` per frame.** iced rendered
   into a private `tiny_skia::Pixmap` that was then copied into the VMO.
6. **The UI tree was built twice every frame**, even when the update produced
   no messages.
7. **Presents requested "now"** instead of Scenic's predicted vsync.
8. **A second, unused event loop** (`event_loop::run` / `App` /
   `run_with_render_fn` / `run_pixmap`), with no caller, which had already
   drifted (no G1 scale).

## 2. Design

### 2.1 Render straight into the VMO at the stride's width (1, 5)

B10.1's rule, which needs no fork here because this crate owns the pixmap: a
tiny-skia pixmap has no stride, so render at **`stride / 4`** pixels wide
directly into the mapped buffer. The extra columns sit in the row padding,
which the image (declared at the window's width) never samples.

- `FuchsiaSurface::new` reads `min_bytes_per_row` and `bytes_per_row_divisor`
  from the allocation and derives the stride with the same arithmetic as
  `winit_fuchsia_runtime::render_size::stride_bytes_for` (duplicated as one
  small pure function: that crate is not, and should not become, a dependency
  of this one). A stride that is not a whole number of pixels is refused as an
  error rather than sheared — it has never been observed.
- A frame acquires a free buffer **first**, wraps its mapping in a `PixmapMut`
  at the render width, and iced draws into it; `present` then shows that
  buffer. The clip mask is kept at the render width and reallocated only when
  the surface changes.
- The separate pixmap and the copy are gone. This path repaints the whole
  surface every frame (there is no damage tracking here, per this roadmap's
  B17 note), so a buffer's previous contents never matter.

Rendering on the same thread that owns the mapping (this path has a single
executor) means no pointer outlives its buffer — B29's hazard does not exist
here.

### 2.2 Release a replaced surface's images (2)

`FuchsiaSurface::release_images` releases every image of the old generation
when it is replaced. Flatland collects a released image once nothing shows it,
and the present that follows the resize sets the new generation's content.

### 2.3 Render only when a frame can be presented; never drop the request (3)

The loop renders when something is owed **and** a present credit **and** a
free buffer are in hand, and clears `needs_render` only after the present has
been issued. A buffer release and a credit grant are ordinary loop wake-ups, so
an owed frame is retried the moment either arrives. The pool is three buffers.

### 2.4 Focus from `WindowSelf.WatchFocused` (4)

The same hanging get, with the same bounded retry, as the libcosmic runtime
(E0): the window manager rejects the koid until its `ChildViewWatcher` has
resolved the view. `ViewRefFocused` is no longer bound.

### 2.5 Build the UI once when nothing changed (6)

Build, update; only if the update produced messages is the program updated and
the tree rebuilt. The layout `Cache` is no longer reset on resize —
`UserInterface::build` already relayouts when the bounds differ.

### 2.6 Pace to the predicted vsync (7)

`OnNextFrameBegin.future_presentation_infos` records the next presentation
time and presents request it when it is still in the future, as the libcosmic
runtime does.

### 2.7 One loop (8)

`event_loop.rs` keeps the shared plumbing (ViewProvider, the Flatland and
layout pumps, the `Message` type); the unused `App` loop and its entry points
are deleted.

### 2.8 Not done

- **Damage / buffer age**: needs an `iced_tiny_skia` fork (B17 note).
- **Client-side B25 focus-loss reset**: the window manager's `CANCEL` (B25
  half b) already clears held keys here, since this path honours `Cancel`.

## 3. Tests

`iced_fuchsia` had no test package; it now has `iced_fuchsia_tests` in
`//src/camellia:tests`: stride arithmetic and render width (aligned, padded,
`min_bytes_per_row`, non-pixel stride refused), and the render gate.

## 4. FEMU acceptance

- hello_world at an **unaligned** width (resize it by hand, or
  `[scale] factor = 1.1`): straight edges, no shear.
- Resize repeatedly: no growth in Scenic's image count; the app keeps
  presenting.
- Rapid clicks on the counter: the final value is on screen without a nudge.
- B8's hello_world goldens still pass.

## 5. Close-out (2026-09-26)

- **Build:** clean, 0 clippy warnings.
- **Unit tests:** new `iced_fuchsia_tests` package (6 tests: stride
  arithmetic, render width, non-pixel stride refused, render gate, vsync
  pacing), added to `//src/camellia:tests`; `fx test //src/camellia` 22/22.
- **FEMU:** hello_world renders straight at arbitrary widths, rapid clicks
  land their final value, focus is reported, repeated resizes keep
  presenting; **B8 goldens green**, including `floating_ssd` and `focus_pair`,
  which run hello_world.
- **Docs:** new `iced_fuchsia/README.md` and `hello_world_app/README.md`.

### 5.1 Follow-on done with the close-out: the multi-window fixture's popup

With autosize working (E4 §14), `cosmic_multi_window_app`'s popup moved from
the two-statement `popup::open` + `window::open` pairing and a fixed 360x180
to the libcosmic-shaped `popup::get_popup` (E4 §15) wrapped in `autosize`
(`auto_width(false)`, `max_height(1000)`, content `Shrink` in height).
`MENU_HEIGHT` (now 140, close to the measured content) is only the opening
size. The panel's and dock's menus already worked this way; the gallery's
`dropdown` and `tooltip` are in-surface overlays and needed nothing.
**Built, not yet hand-checked on FEMU** -- it landed after the pass above:
open the popup and confirm it sits under its button and logs
`A8: popup <koid> autosizes to 360xH` once.
