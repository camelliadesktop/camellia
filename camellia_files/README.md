# camellia_files — the Files app (cosmic-files)

**Licence: GPL-3.0-only.** This package links the cosmic-files fork
(`third_party_patches/forks/cosmic_files`, GPL-3.0), so the `camellia_files`
binary and package are GPL-3.0. It is an isolated component: everything else
talks to it over FIDL and keeps its own licence (SHELL_ARCHITECTURE.md §8,
`documentation/s3_file_chooser.md` §5). Distributing a binary of it means
offering this source and the fork's.

## What it is

COSMIC's file manager, unmodified apart from a small Fuchsia patch
(`third_party_patches/patches/cosmic-files-fuchsia.patch`), started the
Camellia way: `src/main.rs` runs `winit_fuchsia_runtime::bootstrap()` and then
`cosmic_files::fuchsia::run()`, the fork's Fuchsia entry point.

## Build

- `rustc_library("cosmic_files")` builds the fork from
  `third_party_patches/forks/cosmic_files`, not from
  `//third_party/rust_crates` (GPL stays out of Fuchsia's third-party tree;
  `s3_file_chooser.md` §5.1). Its sources are listed in
  `cosmic_files_sources.gni`: **re-run `gen_cosmic_files_sources.sh` after a
  fork bump or any edit that adds or removes a file.**
- Its dependencies are `//third_party/rust_crates` groups, declared in the
  tree's `Cargo.toml` consumer block (`third_party_patches/README.md` §7a).
- It no longer carries `non_production_tag`: compio-runtime's fork keeps its
  current runtime in a std `thread_local!` instead of `scoped-tls`, and
  `//src/camellia:camellia` asserts no Camellia package depends on the tag
  (DEBT10, `documentation/debt10_compio_scoped_tls.md`).

## Run (S3.2)

From the launcher ("Files"), or by app id. `element_manager` (Camellia's
config, `session/BUILD.gn`) launches it into the user layer's `#files_app`
collection, which alone is offered the whole of the user's files read/write
at `/files`. Home is the user's files: Music, Pictures, Videos, Application
Data (each app's folder by its name, from the app library; on disk
`AppData/<app id>`, S3.2a) and the user's own folders. Its config, state and
cache go to its hidden `/data`. Application Data and the app folders in it
cannot be renamed, moved or deleted, and nothing is added to Application Data
itself (S3.2b, `fuchsia::protected` in the fork); inside an app's folder
everything is editable.

```
ffx session add --name org.camelliadesktop.Files \
    fuchsia-pkg://camelliadesktop.org/camellia_files#meta/camellia_files.cm
```

Opening a file with another app is Open With (S4); `xdg-open` is a stub that
fails. Dragging files onto another app's window or its dock icon opens them
there too (S6d, S6e).

Fuchsia differences, all in the fork's patch:
- **Trash** is the files service's (`camellia.files.Trash`, S6a): kept on
  the user's volume outside `files/`, viewed read-only at `/trash`.
- **Recents** is Files' own list, by location, in its `/data` (S6b).
- **New Window** and **Open in New Window** start a second instance through the
  app host, not the executable (`documentation/new_window.md`).
- **Closing during a copy** (or other work with a progress bar) asks first:
  the desktop ends an app with its last window, which left a cut-off file
  under its real name. Keep open, or Stop and close, which waits until the
  half-copied file is removed. An archive being created or extracted is left
  as it is, as with the progress bar's own stop button. A logout is declined
  the same way; Force Quit does not ask.
- A cancelled copy is cancelled, not "Failed operations" (upstream's bug).
