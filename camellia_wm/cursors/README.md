# Cursors

The mouse cursors the window manager draws (G4b,
[documentation/g4b_app_cursor_shapes.md](../../documentation/g4b_app_cursor_shapes.md)).

## Credit

**Cursor artwork: GNOME Project, <https://www.gnome.org>.** These are GNOME's
Adwaita cursors, from the `adwaita-icon-theme-legacy` repository
(<https://gitlab.gnome.org/GNOME/adwaita-icon-theme-legacy>), commit
`700a078648fca62ba2452c50429ff89723457235`, file `src/cursors/adwaita.svg`.

Licence: **Creative Commons Attribution-ShareAlike 3.0** (CC BY-SA 3.0),
<https://creativecommons.org/licenses/by-sa/3.0/>; GNOME also offers them
under the GNU LGPL v3. The repository's notice is in
[LICENSE-adwaita-icon-theme](LICENSE-adwaita-icon-theme) and the licence text
in [LICENSE-CC-BY-SA-3.0](LICENSE-CC-BY-SA-3.0). The share-alike applies to
these files only, never to Camellia's code. Each SVG repeats the credit in a
comment, and the top-level [NOTICE](../../NOTICE) lists it.

## What is here

GNOME draws every cursor on one sheet. Each file here is one 24 x 24 slice of
it, cut out unchanged: the elements that reach the slice, and the gradients
and blur filters they use. Nothing is redrawn or recoloured.

- `<name>.svg`: one per shape, named as in CSS and Wayland's
  `cursor-shape-v1` (34 files). Wayland's `move` and `dnd_ask` have no file of
  their own; as in GNOME's build they use `default` and `context-menu`.
- `wait_0002.svg` ... `wait_0060.svg`, and the same for `progress`: the
  spinner frames (frame 1 is `wait.svg` / `progress.svg`), 16 ms each.
- `hotspots.txt`: each shape's hotspot, in the slice's 24 units, read from
  GNOME's own built cursors.
- `cursors.gni`: the file list the window manager's package uses.

The window manager draws them with resvg at the display scale and the chosen
pointer size, and packages them under `/pkg/data/cursors/`.

## Regenerating

```
python3 src/camellia/third_party_patches/gen_camellia_cursors.py
```

It fetches the pinned commit, cuts the files, reads the hotspots and checks
every file against the same area of GNOME's sheet, rendered with
`rsvg-convert` (needs git, rsvg-convert and ImageMagick). Do not edit the files
by hand.
