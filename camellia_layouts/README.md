# camellia_layouts

The keyboard layouts Camellia ships, as the panel's layout list and Settings >
Keyboard show them: `LAYOUTS` (xkb name and indicator label) and `title`, the
layout's name in the reader's language.

`src/names.rs` is generated with the window manager's tables by
`third_party_patches/gen_camellia_layouts.py`. A new layout needs its name in
`i18n/` too; the crate's test fails until it has one. Catalogues:
`camellia_l10n/README.md`.
