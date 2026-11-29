# K5 — Smooth (macOS-style) text rendering

**Status: DONE — QA'd on FEMU 2026-10-24.** §5 is the close-out. Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic
K, **K5**. The scope was **narrowed by the operator** (2026-10-24): no
coverage curves or stem darkening tuned to match a macOS capture. The aim is
the one difference that matters: turn off the Windows-style grid-fitting and
keep the grayscale antialiasing, as a personal-preference setting with
macOS-style as the default.

## 1. What "Windows-like" versus "macOS-like" is here

- **Hinting.** The font's outline is snapped to the pixel grid before
  rasterising, so stems land on whole pixels: sharper, but each glyph is
  distorted away from its designed shape, and weights and spacing look
  uneven. This is FreeType's and DirectWrite's default. **cosmic-text hints
  by default** (`swash.rs:37`:
  `.hint(!flags.contains(CacheKeyFlags::DISABLE_HINTING))`), so every
  Camellia surface has been hinted.
- **macOS** does not hint: outlines keep their designed shapes at fractional
  positions, with grayscale antialiasing. Camellia already has the other two
  ingredients: grayscale coverage (swash `Format::Alpha`, no LCD subpixel
  colour fringes) and fractional glyph positioning (cosmic-text's subpixel
  bins).

So the whole change is **one flag**: `CacheKeyFlags::DISABLE_HINTING` on
every glyph, in both places that rasterise glyphs.

## 2. Design

- **Setting.** `camellia.settings.Fonts` gains `4: hinting bool`; **absent
  or false means unhinted**. It sits beside K4c's font choices, reaches
  everything that draws through `ThemeSnapshot`, applies live, and is set
  with `ThemeManager.SetFonts`.
  - The provider stores it in the theme extension, with a serde default.
  - `settings-ctl theme fonts hinting on|off`.
  - Settings Fonts page: a "Hinting" toggle.
- **WM.** `ChromeFonts::set_hinting`, applied in `reapply_config` before the
  style bump. `title_text::raster_title` takes the extra `CacheKeyFlags` and
  ORs them into each glyph's key before the swash lookup. Hinting changes
  rasterisation only, not advances, so the cached shaping stays valid.
- **Apps (fork edit, iced).**
  - `iced_graphics::text` gains a process-wide `HINTING` flag, read by
    `to_attributes`, the single point every paragraph, editor and canvas
    text builds its `Attrs` from.
  - Its default is `!cfg!(target_os = "fuchsia")`: upstream behaviour
    elsewhere, smooth on Fuchsia. That also covers iced-only clients
    (`hello_world_app`), which watch no settings.
  - `set_hinting` reports a change; the runtime then bumps the font-system
    version, so laid-out paragraphs re-shape and pick up the flag.
- **Live switch.** The snapshot that carries the change re-runs `view()`, as
  K4c established.

## 3. Rollout (two commits, D3a's rule)

1. The mechanism and the setting, with the provider's default set to
   **hinted**. No pixel moves, and B8 stays bit-exact.
2. Flip the default to **unhinted** and re-bless the text goldens, in a
   commit containing only that.

## 4. Testing

- **Unit:**
  - provider round-trip of `hinting`;
  - a WM test that the flag reaches the cache key and changes the raster
    (hinted and unhinted masks differ for the same glyph);
  - the iced default is unhinted on Fuchsia.
- **FEMU:**
  - `settings-ctl theme fonts hinting on` / `off` switches an SSD title and
    a libcosmic app live;
  - the A/B crops are shown side by side for the operator to judge;
  - `run_all.py` is GREEN after the re-bless.

## 5. Close-out (2026-10-24)

**Commit 1 (`5ff042f`): the mechanism, default hinted.**
- Code changed:
  - `Fonts.hinting` in FIDL, the provider, `settings-ctl` and the Settings
    page (a "Hinting" switch);
  - `ChromeFonts::set_hinting` plus a `flags` parameter on
    `title_text::raster_title`;
  - the iced fork's `HINTING` and `set_hinting`;
  - the runtime applying it from each snapshot.
- New WM unit test: hinted and unhinted masks differ, and switching back
  reproduces the hinted raster exactly.
- On FEMU the switch is live: 225 px of an SSD title and 30,546 px of the
  gallery change on the next frame, and switching back reproduces the hinted
  frame byte-for-byte.
- `run_all` GREEN; no golden moved.

**Commit 2: the default flips to smooth.**
- Provider `DEFAULT_HINTING = false`, WM likewise.
- The iced fork defaults to unhinted on Fuchsia, so iced-only clients that
  watch no settings get it too.
- B8: exactly the 8 text crops moved (in floating_ssd, focus_pair, toast,
  launcher ×2, dock_label, dock_menu and rapid_keys) and were re-blessed.
  Every non-text crop stayed bit-exact.
- Per app, against the K4e captures: `hello_world_app` 2,782 px,
  `cosmic_hello_app` 600 px, `cosmic_gallery_app` 31,077 px. All three now
  render smooth with no setting touched.
- `run_all` GREEN.

**What was deliberately not done:** coverage curves, stem darkening and
matching against a macOS capture. The operator's call: the hinting switch is
what changes the character of the text, and is a preference, not a target.
Anyone who prefers the old crisp look sets `Hinting` on.
