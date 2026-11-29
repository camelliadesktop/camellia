# cosmic-syntax-theme

`cosmic_dark.tmTheme` and `cosmic_light.tmTheme` are the output of
cosmic-syntax-theme's `build.rs` at git b1e1eb0 (handlebars over its
`templates/` and `themes/`), which GN does not run. The crate's
`[gn.package]` section in `../../Cargo.toml` sets `OUT_DIR` here. Camellia
S3.6; see `forks/cosmic-syntax-theme/README.fuchsia`.
