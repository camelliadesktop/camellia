# Bundled wallpapers

Camellia's default wallpaper set (K3, curated in K9): two Camellia-made
wallpapers, fourteen from [GNOME/gnome-backgrounds](https://gitlab.gnome.org/GNOME/gnome-backgrounds)
and two NASA photographs from [pop-os/cosmic-wallpapers](https://github.com/pop-os/cosmic-wallpapers).
The `thumbs/` directory holds 384x216 JPEG reductions of each file for the
Settings application's chooser; they are derivatives and carry the same
credit as their originals. `third_party_patches/gen_camellia_wallpapers.sh`
fetches and transcodes the third-party files and regenerates every thumbnail.

`index.ron` is the machine-readable list: the configuration names a
wallpaper by its `name`, `camellia_bg` and the Settings application resolve
the file through it. `variant` marks a wallpaper made for one mode and `pair`
names its other-mode sibling.

## Camellia's own

`camellia-strips-d.jpg` and `camellia-strips-l.jpg` were made for
Camellia by the Camellia Project contributors and are licensed
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) (text in
`LICENSE` here). They are the packaged defaults and the palette the
`camellia-dark` / `camellia-light` themes are drawn from. The lossless
masters are `../masters/*.png`; the packaged files are
those masters encoded as JPEG at quality 95 with 4:4:4 chroma, full
resolution. Re-encode with:

```sh
magick masters/camellia-strips-d.png -strip -sampling-factor 1x1 -quality 95 wallpapers/camellia-strips-d.jpg
```

## From gnome-backgrounds

Licensed [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/)
(the repository's `COPYING`, kept here as `LICENSE-gnome-backgrounds`, names
the 3.0 United States port; the files' own XMP metadata names 3.0, whose
legal code is `LICENSE-CC-BY-SA-3.0` here). Fetched from the release tags
below on 2026-10-24.

| File | Title | Author | Original (tag) |
|---|---|---|---|
| `curvaturingster-l.jpg`, `curvaturingster-d.jpg` | Curvy | Jakub Steiner | `backgrounds/curvaturingster-{l,d}.jxl` (52.0.1) |
| `tubes-l.jpg`, `tubes-d.jpg` | Series of Tubes | Jakub Steiner | `backgrounds/tubes-{l,d}.jxl` (52.0.1) |
| `amber-d.jpg` | Amber | David Lapshin | `backgrounds/amber-d.jxl` (52.0.1) |
| `blendpills-l.jpg`, `blendpills-d.jpg` | Blendpills | Jakub Steiner | `backgrounds/blendpills-{l,d}.jxl` (52.0.1) |
| `drool-l.jpg` | Drool | Jakub Steiner | `backgrounds/drool-l.svg` (52.0.1) |
| `glass-chip-l.jpg`, `glass-chip-d.jpg` | Fold | Jakub Steiner | `backgrounds/glass-chip-{l,d}.jxl` (52.0.1) |
| `pixel-pusher-l.jpg`, `pixel-pusher-d.jpg` | Pixel Pusher | Jakub Steiner | `backgrounds/pixel-pusher-{l,d}.jxl` (52.0.1) |
| `design-is-rounded-rectangles-l.jpg`, `-d.jpg` | Design is Rounded Rectangles | Jakub Steiner | `backgrounds/design-is-rounded-rectangles-{l,d}.jpg` (45.0) |

**What was done to them (technical modifications only, CC BY-SA 3.0 s3):**
none of the images is cropped, resized or edited. The Design is Rounded
Rectangles JPEGs ship byte for byte. The JPEG XL files are decoded and
re-encoded as JPEG (quality 95, 4:4:4) at their original 4096x4096 because
Camellia's decoder does not read JPEG XL; Drool's SVG is rendered at its
declared 4096x4096. Most of the JPEG XL originals are Display P3 (Blendpills
is Rec.2020 primaries) and Fuchsia's compositor shows only sRGB, so they are
converted to sRGB (relative colorimetric); colours outside sRGB are clipped
-- by the measure in `documentation/k9_wallpaper_curation.md`, a noticeable
share only in Pixel Pusher. The embedded author metadata is not carried over
and is restated here and in the top-level `NOTICE`.

## From cosmic-wallpapers

The repository's `LICENSE` is CC-BY-SA-4.0 (kept here as `LICENSE`), but
its README credits each image separately. Per file, fetched unmodified:

| File | Source | Licence |
|---|---|---|
| `otherworldly_earth_nasa_ISS064-E-29444.jpg` | [NASA Earth Observatory](https://earthobservatory.nasa.gov/images/149253/otherworldly-earth) | [NASA media guidelines](https://www.nasa.gov/nasa-brand-center/images-and-media/) |
| `phytoplankton_bloom_nasa_oli2_20240121.jpg` | [NASA Earth Observatory](https://earthobservatory.nasa.gov/images/152424/pace-makes-it-to-space) | [NASA media guidelines](https://www.nasa.gov/nasa-brand-center/images-and-media/) |
