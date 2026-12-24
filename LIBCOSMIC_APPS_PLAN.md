# Porting upstream libcosmic apps onto Camellia

How upstream COSMIC applications are ported to Camellia, and what is open.
Two are ported: **cosmic-files** (the Files app and the system file chooser)
and **cosmic-edit** (the Text Editor); [ROADMAP.md](ROADMAP.md), "App
ports", indexes their design documents. The shell (panel, dock, launcher,
notifications, applets) is Camellia's own code on libcosmic, not ported:
see [SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md). A **new** app is not a port
either: it starts from [the template](templates/README.md), as the Calculator
did.

## How an app is ported

COSMIC applications are GPL-3.0, so each port is its own package and talks
to everything else over FIDL (SHELL_ARCHITECTURE.md §8).

1. **Pair by epoch.** Take the app's tag at the libcosmic fork's COSMIC
   epoch (epoch-1.11.0); a mismatched pair does not compile. Spike first
   (`documentation/s3_6_cosmic_edit_spike.md` is the template): type-check
   off-tree for `x86_64-unknown-fuchsia` against the live forks.
2. **Submodule, fork, patch.** `third_party_patches/submodules/<app>` at the
   tag, the fork in `third_party_patches/forks/<app>` (the live copy, built
   by GN from `//src/camellia`, never in `//third_party/rust_crates`),
   `patches/<app>-fuchsia.patch` regenerated with every edit and checked by
   `sync-submodules.sh --verify-only`.
3. **Small, gated diffs.** Camellia code in new files (`src/fuchsia.rs`);
   upstream lines get one-line `cfg(target_os = "fuchsia")` gates. Common
   offs: `fork::daemon`, `env_logger` (logs go through `#[fuchsia::main]`),
   `open` (no xdg-open), anything that runs a program. An app that quits with
   `process::exit` closes its window and returns `iced::exit()` instead: the
   event loop then waits for the window's fade.
4. **Vendor its crates** as consumer entries in the tree's `Cargo.toml`
   (blessed in `cargo-toml.patch`); a crate with a build script gets its
   output checked in under `compat/` or an empty `[gn.package]` section.
5. **Package.** A Camellia `main` (or the fork's own, under `cfg`) starts
   `winit_fuchsia_runtime` first; the manifest includes
   `intl.shard.cml` (the language and time zone, N1: its `i18n/` then works
   as on Linux),
   `user_files.shard.cml` (its folders and the file chooser) and, if it opens
   documents, `document_handler.shard.cml` with `Application::dbus_activation`
   handled; `/data` and `XDG_*` for its config; its own
   `app.ron` (name, categories, `mime_types`, permissions) and
   `icon.svg` through `camellia_app_package()`
   ([camellia_apps](camellia_apps/README.md)); `base_packages.gni`.
6. **Accept** with T3 scenarios on the real session.

## Open

- **The Text Editor's off features** (cosmic-edit, S3.6):
  - **Links** (`open::that_detached`): through the app host by URL, now
    that Demo: Camellia Browser can show one (BR1; it takes no URL at
    launch yet).
  - **Git** (the git pane runs the `git` program): needs a Rust git library
    (gitoxide) or nothing; no demand yet.
