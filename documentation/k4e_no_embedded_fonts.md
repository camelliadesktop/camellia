# K4e — No embedded fonts on Fuchsia

**Status: DONE — built, tested and QA'd on FEMU 2026-10-23.** §5 is the close-out. Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic
K, **K4e**. Follows K4a (the font server), K4b (every client registers the
whole collection, lazily) and K4d.

## 1. Goals & Non-Goals

**Goals**

- **No libcosmic or iced binary carries text faces.** Today every libcosmic
  app embeds Open Sans in five weights and Noto Sans Mono in two
  (`libcosmic/src/app/mod.rs`, `EMBEDDED_FONTS`, about 2.1 MB), and every
  iced binary also embeds Fira Sans (`iced/graphics/src/text.rs`, 441 KB).
  Each app is a different blob, so these bytes are stored and paged once per
  application.
- **No pixel changes.** The same faces stay available under the same names,
  because they move into the shared collection served by
  `camellia_font_server`:
  - Open Sans is libcosmic's default interface family (`CosmicTk`) and
    cosmic-text's `SansSerif` default;
  - Noto Sans Mono is libcosmic's default monospace;
  - Fira Sans is `iced_fuchsia`'s explicit default font (`program.rs`).

  The files moved are byte-identical to the embedded ones, so shaping and
  rasterisation are identical.

**Non-goals**

- **Iced-Icons stays embedded.** It is 5.7 KB, holds iced's own widget glyphs
  (the checkbox mark, the pick-list arrow) behind `Renderer::ICON_FONT`, and
  is not a face anyone chooses.
- No change to which family anything uses; that is K6.

## 2. Changes

- **Collection:** the eight files are vendored into
  `camellia_font_server/fonts/`, copied from the fork's `res/` and
  `iced/graphics/fonts/`, with their OFL texts. They get catalog entries
  (`fallback: false`, so code-point fallback order, and therefore every
  golden, is unchanged).
- **Fork, libcosmic:** `EMBEDDED_FONTS` and the body of `preload_fonts()`
  are gated `cfg(not(target_os = "fuchsia"))`. On Fuchsia the system
  provides the same faces through `winit_fuchsia_runtime::fonts`, before
  `cosmic::app::run` would have preloaded them.
- **Fork, iced:** `FIRA_SANS_REGULAR` and its load into the global font
  system are gated `all(feature = "fira-sans", not(target_os = "fuchsia"))`.
- Both fork edits are blessed and the patch regenerated.

## 3. The degraded path

With no font server, an app now has only Iced-Icons, not the old Latin
floor. cosmic-text panics only on an **empty** database (K2b §8c), and
Iced-Icons keeps it non-empty, so the app still runs; its text is tofu.

That is acceptable here because:
- the font server is an eager static child of the session;
- an app without it is already in a broken session;
- the hermetic e2e tests (T4) run puppets in realms with no font provider at
  all, and stay green, which is the regression check that no panic path
  remains.

## 4. Measurement and acceptance

- **Pixels:**
  - each app captured alone before and after (`hello_world_app`,
    `cosmic_hello_app`, `cosmic_gallery_app`), and the diff below the panel
    is **zero pixels**;
  - B8's 26 scenarios pass unchanged.
- **Size:** the packaged binary of every libcosmic app shrinks by about
  2.1 MB, and of every iced binary by about 0.44 MB more. The total across
  the 11 client binaries is recorded.
- **Memory:** these faces were mapped from each binary's own blob. They now
  map from one shared blob, like the rest of the collection.

## 5. Close-out (2026-10-23)

**Shipped.**
- Eight files moved into `camellia_font_server/fonts/`, each byte-identical
  to its embedded copy (checked with `cmp`), with their OFL texts and
  `SHA256SUMS`; catalog entries `fallback: false`.
- The two fork gates, blessed, with the patch regenerated and round-trip
  verified.
- One stale comment in `cosmic_gallery_app` corrected.

**Pixels: zero change.** Each app was captured alone on an empty desktop, on
the K4d build and on this one, and diffed below the panel:

| App | Differing pixels |
|---|---|
| `hello_world_app` (iced; Fira Sans default) | **0** |
| `cosmic_hello_app` (libcosmic; Open Sans) | **0** |
| `cosmic_gallery_app` (weights, mono, CJK, emoji) | **0** |

B8: 26/26 scenarios green, no golden touched.

**Size** (stripped binaries as packaged):

| Binary | Before | After | Saved |
|---|---|---|---|
| every libcosmic app (cosmic_hello, gallery, multi-window, panel, dock, launcher, Settings, both applets, the test puppet) | 10.3-11.8 MB | 7.8-9.2 MB | **2.58 MB each (~25%)** |
| `hello_world_app` (iced only) | 6.15 MB | 5.71 MB | 0.44 MB |

That is about 26.3 MB less across these 11 binaries. The per-libcosmic-app
figure is 2.1 MB of libcosmic's faces **plus** iced's Fira Sans, which
libcosmic apps also carried (iced's `fira-sans` feature is on in the tree).

**The degraded path held.** `run_all.py` is GREEN, including the hermetic e2e
tests, whose puppets run in realms with no font provider at all. The device
log shows no panic and no "no default font"; Iced-Icons keeps an
unprovisioned app's database non-empty, as §3 predicted.

**Epic K's font chain from K4 to K4e is complete.** Every Camellia process now
gets every face from one server, with one VMO per file and lazy mapping;
nothing is compiled into any binary except iced's 5.7 KB icon font. The WM
keeps its Roboto floor (regular and bold), but as a package resource rather
than in its binary, because a WM must never face an empty font database. Next
is K5 (macOS-style rendering, and measuring the K6 shortlist).
