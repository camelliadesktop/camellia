# camellia_fs_watch_tests

Device tests of the `notify` fork's Fuchsia backend (DEBT20): watching folders
through notify's public API, over `/tmp`, `/pkg` and a directory that refuses to
be watched.

    fx test camellia_fs_watch_tests

The code under test is `//third_party/rust_crates/forks/notify/src/fuchsia.rs`,
blessed as `third_party_patches/notify-fuchsia-backend.patch`.
