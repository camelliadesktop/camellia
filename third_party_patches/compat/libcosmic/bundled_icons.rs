// Camellia/Fuchsia: stand-in for the file libcosmic's build.rs would emit into
// OUT_DIR. The Fuchsia hermetic build runs no build scripts, so we hand-place
// the empty-icon-map output here and point OUT_DIR at this directory via the
// [gn.package.libcosmic."1.0.0"] env_vars in //third_party/rust_crates/Cargo.toml.
// Mirrors forks/libcosmic/build.rs's generate_empty_bundled_icons() exactly.
static ICONS: phf::Map<&'static str, &'static [u8]> = phf::phf_map!();
