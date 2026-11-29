# camellia_wallpapers

The bundled wallpaper set (ROADMAP K3, curated in K9): eighteen images,
their thumbnails and an index, served as a read-only `wallpapers` directory,
plus a small Rust library both of its readers share. Two of the wallpapers
are Camellia's own (3840x2160) and are the defaults; fourteen are from
GNOME's `gnome-backgrounds` (4096x4096, light/dark pairs) and two are NASA
photographs from `pop-os/cosmic-wallpapers`.

## What is here

| Path | What |
|---|---|
| `masters/` | the lossless PNG masters of Camellia's two wallpapers. **Not packaged.** |
| `wallpapers/` | what ships: the JPEGs, `thumbs/` (384x216), `index.ron`, `LICENSE`, and a `README.md` with the per-file credits |
| `wallpaper_sources.gni` | the GN resource lists (originals and thumbnails) |
| `src/lib.rs` | the library: the index schema, the `background` config slice, and the `zoom` / `fit` / `stretch` placement arithmetic (pure, unit-tested) |
| `src/main.rs`, `meta/` | the asset component: forwards `/pkg/data/wallpapers` as `wallpapers` |

## How it is used

- `camellia_session` runs the asset component as a static child. A dynamic
  child (a `#shell` member) could not route a directory to the Settings app,
  which is why it is not part of `camellia_bg`. The session offers
  `wallpapers` to the window manager, which offers it to `#shell` and
  `#privileged`. The window manager never reads a wallpaper itself.
- `camellia_bg` (the wallpaper layer) resolves the active mode's choice
  through `index.ron` and draws the file.
- The Settings application lists `index.ron` and shows `thumbs/`.
- The configuration names a wallpaper **per mode**
  (`background.wallpaper_dark` / `wallpaper_light`, G5b) by its `name` in
  `index.ron` (`camellia-dark`, `camellia-light`, ...). An empty name means no
  image, and the solid desktop colour shows through. Toggling the mode
  switches between the two.

## The Camellia wallpapers and the themes

`camellia-strips-d` and `camellia-strips-l` are CC BY-SA 4.0
(Camellia Project contributors). The `camellia-dark` / `camellia-light` themes
(`camellia_settings/data/themes/`) are tuned to them:

- **Dark:** a near-black ground with a rose bloom. The surfaces are its
  complement rather than more rose -- a deep slate-teal black app surface,
  `#0d1011`, over a neutral grey `#1c1c1c` container -- with a `#f8acbc`
  soft pink accent.
- **Light:** a near-white ground (`#eceae8`) with a raspberry bloom. The
  surfaces are matched to it, `#f6f5f4` and `#eceae8`, with near-black
  neutral text and a `#ec84a0` soft pink accent.

**A change to a wallpaper is a reason to revisit its theme**, since the
theme's surfaces are chosen to sit on it.

## Regenerating

After editing a master, re-encode it (JPEG q95, 4:4:4 chroma, full size) and
its thumbnail:

```sh
cd camellia_wallpapers
for v in d l; do
  magick masters/camellia-strips-$v.png -strip -sampling-factor 1x1 -quality 95 \
    wallpapers/camellia-strips-$v.jpg
  magick wallpapers/camellia-strips-$v.jpg -resize 384x216^ -gravity center \
    -extent 384x216 -strip -quality 85 wallpapers/thumbs/camellia-strips-$v.jpg
done
```

Each entry's `panel_strip` (C14, the luminance range under the panel) is
measured by `fx test camellia_bg_tests`, which fails with the measured
values for any entry that is new or changed; paste them into `index.ron`.

`third_party_patches/gen_camellia_wallpapers.sh` re-fetches (and converts)
the third-party files and regenerates **every** thumbnail. Adding or renaming a wallpaper also
means editing `index.ron`, `wallpaper_sources.gni`, `wallpapers/README.md`
and the top-level `NOTICE` by hand, because the credits are per file.

## Tests

```sh
fx test camellia_wallpapers_tests
```

They hold `index.ron` to `wallpaper_sources.gni`: every entry has a packaged
file and a thumbnail, variants are spelled and pairs are mutual (K9), and the
packaged default wallpapers exist and suit their mode.
