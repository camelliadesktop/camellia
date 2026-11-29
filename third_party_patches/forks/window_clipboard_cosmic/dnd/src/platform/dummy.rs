// Camellia: no-op drag-and-drop platform module for targets with no backend,
// Fuchsia included. `dnd/src/lib.rs` points `#[path = "platform/dummy.rs"]` at
// this file, so it has to exist even though it defines nothing.
//
// It is deliberately not a zero-byte file. `diff -ruN` emits no hunks for an
// empty new file, so an empty version of this is silently absent from
// third_party_patches/patches/window-clipboard-fuchsia.patch and `patch` cannot
// recreate it -- leaving a dangling `#[path]` and a build failure on any
// recovery that rebuilds the forks from the submodules. This comment is what
// keeps the file representable.
