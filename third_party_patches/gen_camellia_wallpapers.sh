#!/usr/bin/env bash
# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.
#
# K3/K9: fetch the third-party half of Camellia's wallpaper set into
# //src/camellia/camellia_wallpapers/wallpapers/, then regenerate the 384x216
# thumbnails for *every* file there -- including Camellia's own wallpapers,
# which are authored, not fetched (their PNG masters live in ../masters/; see
# wallpapers/README.md for the JPEG encode).
#
# Two sources:
#   - pop-os/cosmic-wallpapers (K3): two NASA photographs, fetched unmodified.
#     The JPEGs are git-LFS objects: the raw GitHub URL returns a pointer
#     file, so they come from media.githubusercontent.com.
#   - GNOME/gnome-backgrounds (K9): 14 originals, pinned to release tags,
#     **transcoded only** -- JPEG XL / SVG to sRGB JPEG q95 4:4:4 at the
#     original 4096x4096, because camellia_bg's decoder reads JPEG and PNG and
#     Flatland composites sRGB. No crop, no resize, no edit: a format shift
#     plus the colour-space conversion the medium needs (CC BY-SA 3.0 s3,
#     "modifications as are technically necessary"). Originals are cached
#     under $CACHE so a re-run is offline.
#
# Needs curl, ImageMagick's `magick` (with JXL support) and rsvg-convert. Re-run
# after editing the lists below; then update index.ron, wallpaper_sources.gni,
# wallpapers/README.md and the top-level NOTICE by hand (credits are per file).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$HERE/../camellia_wallpapers/wallpapers"
CACHE="${CAMELLIA_WALLPAPER_CACHE:-${TMPDIR:-/tmp}/camellia-wallpaper-originals}"
REV="${COSMIC_WALLPAPERS_REV:-master}"
LFS="https://media.githubusercontent.com/media/pop-os/cosmic-wallpapers/$REV/original"
RAW="https://raw.githubusercontent.com/pop-os/cosmic-wallpapers/$REV"
GNOME="https://gitlab.gnome.org/GNOME/gnome-backgrounds/-/raw"

COSMIC_FILES=(
  otherworldly_earth_nasa_ISS064-E-29444.jpg
  phytoplankton_bloom_nasa_oli2_20240121.jpg
)

# tag:file. 52.0.1 is the newest release (2026-09-30); Design is Rounded
# Rectangles left the collection after 45.0, so it comes from that tag.
GNOME_FILES=(
  52.0.1:curvaturingster-l.jxl
  52.0.1:curvaturingster-d.jxl
  52.0.1:tubes-l.jxl
  52.0.1:tubes-d.jxl
  52.0.1:amber-d.jxl
  52.0.1:blendpills-l.jxl
  52.0.1:blendpills-d.jxl
  52.0.1:drool-l.svg
  52.0.1:glass-chip-l.jxl
  52.0.1:glass-chip-d.jxl
  52.0.1:pixel-pusher-l.jxl
  52.0.1:pixel-pusher-d.jxl
  45.0:design-is-rounded-rectangles-l.jpg
  45.0:design-is-rounded-rectangles-d.jpg
)

mkdir -p "$OUT/thumbs" "$CACHE"

for f in "${COSMIC_FILES[@]}"; do
  echo "fetch $f"
  curl -sSfL -o "$OUT/$f" "$LFS/$f"
  # A pointer file means LFS was not resolved; never ship one.
  if head -c 7 "$OUT/$f" | grep -q '^version'; then
    echo "  $f came back as an LFS pointer" >&2; exit 1
  fi
done
curl -sSfL -o "$OUT/LICENSE" "$RAW/LICENSE"

for spec in "${GNOME_FILES[@]}"; do
  tag="${spec%%:*}"
  f="${spec#*:}"
  src="$CACHE/$tag/$f"
  if [ ! -s "$src" ]; then
    echo "fetch gnome-backgrounds@$tag $f"
    mkdir -p "$CACHE/$tag"
    curl -sSfL -o "$src" "$GNOME/$tag/backgrounds/$f"
  fi
  dst="$OUT/${f%.*}.jpg"
  mid="$CACHE/$tag/${f%.*}.srgb.png"
  echo "transcode $f"
  case "$f" in
    # Most JXL originals are tagged Display P3 (Blendpills: Rec.2020
    # primaries). Flatland composites sRGB only (images2 has no P3), so
    # convert -- relative colorimetric, through 16 bits -- rather than drop
    # the profile, which reads P3 numbers as sRGB: duller, hue-shifted.
    # Perceptual intent is identical for these matrix profiles (measured).
    *.jxl) djxl "$src" "$mid" --color_space=RGB_D65_SRG_Rel_SRG --bits_per_sample=16 >/dev/null ;;
    # The SVG declares 4096x4096 and sRGB; render at that size.
    *.svg) rsvg-convert -w 4096 -h 4096 "$src" -o "$mid" ;;
    # An untagged (sRGB) JPEG ships byte for byte: re-encoding would only
    # cost a generation.
    *.jpg) cp "$src" "$dst"; continue ;;
    *) echo "  no rule for $f" >&2; exit 1 ;;
  esac
  # -strip drops the embedded EXIF/XMP credit and the (now sRGB) profile; the
  # credit is restated in README.md and NOTICE, which is where CC BY-SA
  # attribution is required to be, and camellia_bg assumes sRGB.
  magick "$mid" -strip -depth 8 -sampling-factor 1x1 -quality 95 "$dst"
done
curl -sSfL -o "$OUT/LICENSE-gnome-backgrounds" "$GNOME/52.0.1/COPYING"
curl -sSfL -o "$OUT/LICENSE-CC-BY-SA-3.0" \
  "https://creativecommons.org/licenses/by-sa/3.0/legalcode.txt"

# Thumbnails for everything, fetched or authored: the Settings application
# never decodes a 4K file for a chip.
for f in "$OUT"/*.jpg "$OUT"/*.png; do
  [ -e "$f" ] || continue
  b="$(basename "$f")"
  echo "thumb $b"
  magick "$f" -resize 384x216^ -gravity center -extent 384x216 \
    -strip -quality 85 "$OUT/thumbs/${b%.*}.jpg"
done
echo "done: $(du -sh "$OUT" | cut -f1) in $OUT"
