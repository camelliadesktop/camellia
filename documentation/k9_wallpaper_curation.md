# K9 — Curating the wallpaper set

**Status: DONE — built, tested and QA'd on FEMU 2026-10-24.** Task: Epic K,
after K3 ([g5_k3_wallpaper.md](g5_k3_wallpaper.md)) and G5b. The operator
chose every file below. A Camellia wallpaper v2 is K10 (backlog).

## 1. Goals and non-goals

**Goals:**
- A small set of high-quality wallpapers, mostly as light/dark pairs, that
  the C11 theme retune can be judged against.
- Originals, under a licence that permits bundling, credited per file.
- A reproducible fetch pinned to release tags.

**Non-goals:**
- No new wallpaper art (that is K10).
- No Display P3 pipeline (§4).
- No change to the defaults: they stay `camellia-dark` / `camellia-light`.

## 2. Decisions

| Wallpaper | Decision | Files |
|---|---|---|
| Camellia (dark, light) | kept, the defaults | `camellia-shell-4k-{dark,light}.jpg` |
| Otherworldly Earth, Phytoplankton bloom (NASA) | kept, either mode | unchanged |
| The solar system's round moons, Tarantula Nebula (NASA) | **removed** | — |
| Curvy | added, light + dark | `curvaturingster-{l,d}` (GNOME renamed the file; the operator confirmed it is the one) |
| Series of Tubes | added, light + dark | `tubes-{l,d}` |
| Amber | added, dark only | `amber-d` |
| Blendpills | added, light + dark | `blendpills-{l,d}` |
| Drool | added, light only | `drool-l` (SVG original) |
| Fold | added, light + dark | `glass-chip-{l,d}` (three GNOME files are titled "Fold"; the operator chose Glass Chip) |
| Pixel Pusher | added, light + dark | `pixel-pusher-{l,d}` |
| Design is Rounded Rectangles | added, light + dark | `design-is-rounded-rectangles-{l,d}` (last shipped in GNOME 45.0) |

That is 18 entries: 10 per mode chooser, counting the two NASA images in
both.

## 3. Licence

Source: [GNOME/gnome-backgrounds](https://gitlab.gnome.org/GNOME/gnome-backgrounds),
tag `52.0.1` (2026-09-30), and `45.0` for Rounded Rectangles. Checked three
ways:
- the repository `COPYING`: CC BY-SA 3.0, naming the United States port;
- each JXL's embedded EXIF/XMP: author, plus `cc:License` / `WebStatement`
  set to `by-sa/3.0` where present;
- `AUTHORS` at 45.0/46.0, for the files that carry no metadata:
  `design*`, `drool*` by Jakub Steiner, `amber*` by David Lapshin, all CC BY-SA
  3.0.

The `icc:copyright: CC0` seen in `identify` output is the colour profile's
own notice, not the image's licence.

**Obligations, and where they are met:**

| Obligation | Where |
|---|---|
| Credit the author and title | `wallpapers/README.md`, `NOTICE`, the `credit` shown in the Settings chooser |
| Licence text and URI | `wallpapers/LICENSE-CC-BY-SA-3.0`, `wallpapers/LICENSE-gnome-backgrounds` (the repository's `COPYING`), and `third_party_patches/vendor-licenses/` |
| Share-alike on adaptations | there are none (§4); the thumbnails are reductions carrying the same credit, as in K3 |

Share-alike binds these assets only, never Camellia's code (LICENSE §4).

## 4. Converting the originals

The GNOME originals are 4096x4096 JPEG XL (one SVG, two JPEG). `camellia_bg`
decodes with the `image` crate, which reads JPEG and PNG but not JPEG XL.

**Packaging (operator's choice):** full frame, not cropped to 16:9. The
`zoom` placement crops at run time. Format: JPEG, quality 95, 4:4:4 chroma.
- The two Rounded Rectangles files are already JPEG (q92, untagged sRGB) and
  ship byte for byte; re-encoding them would only cost a generation.
- Drool's SVG is rendered at its declared 4096x4096 with `rsvg-convert`.

**Colour space.** Most JXL originals are tagged **Display P3**; Blendpills is
**Rec.2020 primaries** with the 709 transfer. Flatland cannot show either:
- `fuchsia.images2.ColorSpace` has no P3 at all;
- Flatland hard-codes `kSrgb` for BGRA/RGBA images
  (`src/ui/scenic/lib/flatland/buffers/util.cc:141-145`);
- the composited output is sRGB.

Dropping the profile would read P3 numbers as sRGB, which is visibly duller
and hue-shifted (orange goes salmon). So the files are **converted** with
`djxl --color_space=RGB_D65_SRG_Rel_SRG` through a 16-bit intermediate.
Perceptual intent gives identical output for these matrix profiles (PSNR 120
dB against relative), so clipping is the only mapping available.

**Out-of-gamut measurement.** Each file was decoded to unclamped linear sRGB
and counted for pixels with any channel outside [0, 1]:

| File | > 0.004 out | > 0.03 out | Linear range |
|---|---|---|---|
| amber-d | 0.00% | 0.00% | -0.006 .. 0.91 |
| tubes-l / tubes-d | 0.04% / 0.06% | 0 / 0 | -0.06 .. 0.87 / -0.03 .. 0.53 |
| glass-chip-l / -d | 1.8% / 0.1% | 0.06% / 0.04% | -0.21 .. 1.19 / -0.20 .. 1.30 |
| blendpills-l / -d | 1.3% / 1.0% | 0.65% / 0.69% | -0.02 .. 1.18 / -0.02 .. 1.30 |
| curvaturingster-l / -d | 4.6% / 8.1% | 0.72% / 0.06% | -0.06 .. 1.11 / -0.08 .. 1.13 |
| pixel-pusher-l / -d | **47% / 30%** | **23% / 17%** | -0.26 .. 1.84 / -0.23 .. 1.78 |

Only Pixel Pusher is substantially wide-gamut. A side-by-side of the clipped
conversion against the profile-dropped reading kept the dot texture and the
gradation in both; clipping costs some saturation headroom in the brightest
yellows and reds, not visible detail. Kept.

I take the conversion to be a modification technically necessary for the
medium, which CC BY-SA 3.0 §3 permits, not an adaptation; the README and
NOTICE state it anyway.

**Size.** The package's wallpapers go from 7.2 MB to 64 MB. Pixel Pusher is
the largest pair (10.6 + 8.5 MB); the rest are 0.5-7.7 MB. Product assembly
and size checks pass on `workbench_eng.x64`. The camellia repository stores
the files in plain git, so they add about 57 MB to its history.

## 5. Index and chooser

`index.ron` gains two optional fields, read by `camellia_wallpapers::Entry`:
- `variant`: `"dark"`, `"light"`, or absent for both modes;
- `pair`: the `name` of the other mode's sibling.

Names are `<title>-<mode>` (`fold-dark`), the file stem is GNOME's
(`glass-chip-d.jpg`) so each file stays traceable to its original, and a
pair shares its title.

The Settings chooser for each mode lists only entries that suit it
(`Entry::suits`). Choosing a paired wallpaper writes **both** modes' keys in
one `ConfigManager.Set` (`wallpaper_fragment`), as GNOME's chooser does.
Choosing an unpaired one, or None, leaves the other mode alone. Nothing changes
for `camellia_bg`: it resolves a name per mode as before (G5b).

## 6. Tests

| Test | Holds |
|---|---|
| `camellia_wallpapers_tests` | index vs `.gni` (files and thumbnails); variants spelled; pairs mutual, opposite-mode, same title; both choosers non-empty; the packaged defaults exist and suit their mode |
| `camellia_settings_app_tests` | a paired choice sets both modes in one fragment; an unpaired one or None sets only its own |
| `camellia_bg_tests` (new) | every packaged wallpaper decodes with the shipped decoder and places at 1920x1080 |
| T3 `wallpaper_largest` | the heaviest dark file reaches the screen: `camellia_bg`'s new Inspect `wallpaper/shown` (set only after upload) equals `pixel-pusher-dark`, no failures. The harness's `value` step gains `shell = "<child>"` to read a shell surface's tree |

## 7. Performance and security

- **Performance:** decode and resize stay on `camellia_bg`'s worker thread
  (G5), once per change. A 4096x4096 RGB decode needs about 50 MB transiently
  (3840x2160 needed 25 MB), released after the resize. On FEMU a
  4096x4096 file decodes in about 250 ms (`fold-light`: 244 ms; the
  3840x2160 `camellia-dark`: 136 ms), on the worker thread.
- **Security:** no routing change. The `wallpapers` directory is still
  read-only and offered only to `#shell` and `#privileged`.

## 8. QA (FEMU, 2026-10-24)

- **`run_all.py`: GREEN.** Build check, 29/29 unit packages (with the new
  `camellia_bg_tests`), 27 scenarios (with `wallpaper_largest`).
- **Choosers:** each lists exactly its 10 plus None, the current choice
  ringed, and the credit caption reads "Fold -- Jakub Steiner / GNOME,
  CC BY-SA 3.0".
- **Pairing:** one click on Fold in the dark chooser set both keys,
  `wallpaper_dark: "fold-dark"` and `wallpaper_light: "fold-light"`
  (`settings-ctl config show`).
- **Mode switch:** `settings-ctl theme mode light` swapped the desktop to
  Fold light, and `camellia_bg`'s Inspect `shown` followed.
- **Worth knowing:** GNOME's Series of Tubes *light* is itself mostly black,
  so its thumbnail looks dark in the light chooser. That is the original,
  not a conversion fault.
- **Seen in light mode, already on the roadmap:** the desktop colour swatch
  stays camellia-dark's slate (C13), and the panel's text is low-contrast
  over a light wallpaper (C14).

The operator's wallpapers and mode were put back afterwards
(`camellia-dark` / `camellia-light`, dark).
