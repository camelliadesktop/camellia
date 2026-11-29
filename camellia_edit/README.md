# camellia_edit — the text editor (cosmic-edit)

**Licence: GPL-3.0-only.** This package is the cosmic-edit fork
(`third_party_patches/forks/cosmic_edit`, GPL-3.0) linked with the
cosmic-files fork, so the `camellia_edit` binary and package are GPL-3.0.
Everything else talks to it over FIDL and keeps its own licence
(SHELL_ARCHITECTURE.md §7d). Distributing a binary of it means offering this
source and the forks'.

## What it is

COSMIC's text editor, with a small Fuchsia patch
(`third_party_patches/patches/cosmic-edit-fuchsia.patch`;
`documentation/s3_file_chooser.md` §4.14). Its own `main.rs` is the crate
root; on Fuchsia its `main` starts `winit_fuchsia_runtime` and then runs the
editor as on Linux.

- **Files** open and save through the system file chooser: cosmic-edit's
  `cosmic_files::dialog::Dialog` is the client build of the cosmic-files fork
  (`camellia_files:cosmic_files_client`, `fuchsia-client`), so the dialog is
  `camellia_file_chooser`'s, over the editor's own folder (`/documents`,
  shown under its name) and the shared Music, Pictures and Videos
  (read-only).
- **Off on Fuchsia:** git (no `git` program; the git pane stays empty),
  save as root (`pkexec`), New window (it starts a second copy of the
  executable; waits on a second instance, LIBCOSMIC_APPS_PLAN.md), links
  (`open`).
- **Cut, copy and paste** go through `camellia.clipboard` (B36), within the
  editor and with every other app. A file dropped on its window or dock icon
  opens in a tab (S6d, S6e); Open Recent keeps only files it can reopen
  (S6b).
- Config and state go to its hidden `/data` (`XDG_*` in the manifest).

## Build

- `rustc_binary("bin")` builds the fork from
  `third_party_patches/forks/cosmic_edit`. Its sources and the files it reads
  at compile time (i18n, embedded icons) are listed in
  `cosmic_edit_sources.gni`: **re-run `gen_cosmic_edit_sources.sh` after a
  fork bump or any edit that adds or removes a file.**
- Its dependencies are `//third_party/rust_crates` groups
  (`third_party_patches/README.md` §7c-7e).

## Run

From the launcher ("Text Editor", app id `org.camelliadesktop.Edit`), or
`ffx session add fuchsia-pkg://camelliadesktop.org/camellia_edit#meta/camellia_edit.cm`.
