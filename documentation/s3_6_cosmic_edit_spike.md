# S3.6 — Spike: cosmic-edit on Fuchsia

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic S, **S3.6** (cosmic-files' dialog
as a `FileChooser` client, which lands with the cosmic-edit port);
[LIBCOSMIC_APPS_PLAN.md](../LIBCOSMIC_APPS_PLAN.md) step 5. Timeboxed
**spike**: answers with evidence, not a landed component. Feeds S3.6's design
(`s3_file_chooser.md` §4.14, next).

Status: **done (2026-11-06)**, type-check off-tree, as S3.1's spike
(`s3_cosmic_files_spike.md`) was.

## 1. The questions

- **Q1** Which cosmic-edit revision matches the tree's libcosmic and
  cosmic-files forks?
- **Q2** Does it compile for `x86_64-unknown-fuchsia` against them, and with
  what changes?
- **Q3** What does it add to `//third_party/rust_crates`?
- **Q4** What does it do to shared builds (feature unification)?
- **Q5** What platform assumptions does it make that a type-check cannot
  see?

## 2. Answer

**Yes, it compiles, with a small diff and three tree-level decisions.**
cosmic-edit epoch-1.11.0 type-checks for Fuchsia against the live libcosmic
and cosmic-files forks with about 25 changed lines of its own. What costs
more is around it:

1. **cosmic-text gains `syntect` and `vi`**, for every user of the one
   cosmic-text in the tree (the window manager included), and cosmic-text
   must be patched so syntect uses its pure-Rust regex: upstream's default
   is Oniguruma, a C library GN would have to build.
2. **There is no clipboard on Fuchsia.** window_clipboard falls to its no-op
   platform: copy and paste do nothing in the editor, even within a window.
   That is the apps plan's step 2 (`camellia.clipboard`), not built.
3. **About 30 new crates** (syntect and its loaders, two-face, the grep
   family for project search, cosmic-syntax-theme) and a few new major
   versions, all pure Rust once Oniguruma is out.

Opening and saving through the system picker needs the planned
`fuchsia-client` switch in the cosmic-files fork (§8); cosmic-edit's three
dialog call sites stay as they are.

## 3. Method

Harness in the session scratchpad (not kept): upstream cosmic-edit at
**epoch-1.11.0** (`4ac1cc8`), the same COSMIC epoch as the libcosmic (S3.0)
and cosmic-files (S3.1) forks, with `[patch]` entries pointing at the live
forks (libcosmic and its inline iced crates, cosmic-config, cosmic-theme,
winit, softbuffer, window_clipboard, atomicwrites, raw-window-handle, tokio,
walkdir, notify, the compio forks) and at the cosmic-files fork in
`third_party_patches/forks/cosmic_files`. Then `cargo check
--no-default-features --target x86_64-unknown-fuchsia` with the tree's
prebuilt toolchain. Dependencies were diffed against
`//third_party/rust_crates/Cargo.lock` from `cargo tree` for the Fuchsia
target (not the lockfile, which lists every platform's optional crates).

## 4. Q1 — the revision

**epoch-1.11.0.** Its lock pins the same libcosmic and cosmic-files epoch
the forks are at, and nothing in its use of either failed to resolve. (S3.1's
rule held: pair by the fork's real base. The forks are both at
epoch-1.11.0, so the tag is the answer.)

## 5. Q2 — what it took to compile

| Error | Cause | Fix |
|---|---|---|
| `onig_sys` build script | syntect's default regex engine is Oniguruma (C); cosmic-edit, two-face **and cosmic-text** ask for syntect with default features | syntect and two-face with `default-fancy` / `syntect-default-fancy` in cosmic-edit; **cosmic-text's manifest patched** to the same (its dependency has default features, so nothing downstream can turn them off) |
| `open`: not supported on this platform | xdg-open | as cosmic-files: dependency off on Fuchsia, `src/fuchsia.rs` shim failing `Unsupported` (links: later, through the app host) |
| `fork` | `--daemonize` | `target_os = "fuchsia"` added to the existing `cfg` |
| libcosmic `executor` with no tokio runtime | cosmic-edit enables libcosmic's `tokio` feature | dropped, as in the cosmic-files fork: the tree builds one libcosmic with iced's tokio executor selected directly; cosmic-edit only uses `executor::Default` |
| `spawn_blocking`, `time::every` missing | harness only | the tree's tokio and iced executor features |

No error came from cosmic-edit's use of libcosmic or cosmic-files: their
APIs match.

## 6. Q3 — dependency footprint

Built for Fuchsia and not in the tree (34): **syntect** 5.3, **two-face**
0.4 (extra syntaxes), **cosmic-syntax-theme** (git), `cosmic_undo_2` and
`modit` (cosmic-text's `vi`), the **grep** family (`grep`, `-cli`,
`-matcher`, `-printer`, `-regex`, `-searcher`, with `encoding_rs`,
`encoding_rs_io`; project search), `plist`, `yaml-rust`, `time` (and
`deranged`, `num-conv`, `powerfmt`, `time-core`; plist's dates), `patch` and
`minimal-lexical`, `env_logger` and its `anstream` family,
`icu_locale_fallback`, `multiversion_no_op`, `core_detect`, `utf_types`.

New major versions: `fancy-regex` 0.16 (syntect; tree 0.11), `nom` 7 and
`nom_locate` 4 (`patch`; tree 8 and 5), `quick-xml` 0.42 and `base64` 0.23
(plist). Others the harness showed (skrifa, read-fonts, font-types,
miniz_oxide, icu_pattern, toml_edit) came from resolving afresh; the tree's
lock keeps its own versions.

What can be cut on Fuchsia: **git integration** (it runs the `git` binary,
§7), which takes `patch`, `nom` 7 and `nom_locate` with it; **`env_logger`**
(the component logs through `#[fuchsia::main]`). What cannot:
**plist-load** — cosmic-syntax-theme's themes are `.tmTheme` (plist XML).

`cosmic-syntax-theme` renders its two themes from handlebars templates in
`build.rs` into `OUT_DIR`. GN runs no build scripts, so the generated
`cosmic_dark.tmTheme` / `cosmic_light.tmTheme` are checked in under
`compat/` and `OUT_DIR` points there (as `palette` does).

## 7. Q4 — shared builds

- **cosmic-text `syntect` + `vi`.** The tree has one cosmic-text, used by
  libcosmic (every app) and by the window manager's title shaping (K2b).
  GN builds a crate with one feature set, so both features reach every user.
  Nothing else calls the syntax or vi code, so the linker drops it; the cost
  is compile time and a larger rlib. Measure the WM's and an ordinary app's
  stripped binaries before and after (S3.1's Q4 method).
- **libcosmic** keeps the tree's feature set (no `tokio`, no `a11y`;
  upstream's own TODO says a11y crashes the file chooser dialog).
- **tokio** needs nothing new once git is off (upstream asks for `process`
  only for git).

## 8. Q5 — platform assumptions (from the source)

1. **File dialogs** (`main.rs`: open files, open folders, save) run
   `cosmic_files::dialog::Dialog` in-process. On Fuchsia the cosmic-files
   fork must make `Dialog` a client of the system picker: `new` runs
   libcosmic's `file_chooser` (S3.5) in its task and maps the answer to
   `on_result`; `view` draws nothing. The picker itself needs the real
   dialog, so the fork is built twice: as now (Files, the picker) and with
   `feature = "fuchsia-client"` (cosmic-edit). Both GPL.
2. **Git integration** (`git.rs`) runs `git` with `tokio::process`. Off on
   Fuchsia; the git pane shows nothing.
3. **Save as root** (`tab.rs`) runs `pkexec`. Off on Fuchsia.
4. **New window** (`main.rs`) starts a second copy of the executable. On
   Fuchsia: the `New window` action hidden (or, later, `camellia.apps`).
5. **File watching** uses notify's `RecommendedWatcher`: on Fuchsia the
   polling watcher (as in Files; S3 §7 measures CPU on the NUC).
6. **Clipboard**: none (§2). Typing, undo, search and replace work; cut,
   copy and paste do not.
7. **Config and state** (`cosmic-config`) go under the app's `/data`, as for
   every libcosmic app.

## 9. Recommendation and next steps

Port cosmic-edit as **`camellia_edit`**, the shape of S3.1's
`camellia_files`: a GPL fork in `third_party_patches/forks/cosmic_edit`,
built by GN, an ordinary element with `user_files.shard.cml`, in the app
library. In order:

1. **cosmic-text**: patch its syntect dependency to `default-fancy` and
   enable `syntect` + `vi`; measure binary sizes (§7).
2. **Vendor** the crates of §6 (minus git's and `env_logger`), with
   cosmic-syntax-theme's generated themes in `compat/`.
3. **The cosmic-files fork's `fuchsia-client` dialog** and its second GN
   build (S3.6 proper: unit tests for the request mapping, a T4 case through
   the puppet if it can link the client, the acceptance below).
4. **The cosmic-edit fork**: the diff of §5, git, pkexec and new-window off,
   `#[fuchsia::main]` entry point.
5. **Acceptance** (S3 §9): cosmic-edit opens a file from Music and saves a
   new file into its folder, through the system picker; T3 goldens of the
   editor and of its dialog.

**Clipboard: decided 2026-11-06, S3.6 lands without it.** The editor cannot
cut, copy or paste until the clipboard exists; that is a protocol for every
app, tracked as ROADMAP_LIBCOSMIC.md **B36** (`camellia.clipboard` on
RFC-0179), not part of S3.6.

**Executor: unchanged.** cosmic-edit, like cosmic-files, calls tokio
directly (`tokio::fs`, `spawn_blocking`, `tokio::time`), so iced's tokio
executor stays: one worker, the time driver only. No I/O driver: there is no
epoll on Fuchsia, so `tokio::net` and `AsyncFd` are compiled in (unified
features) but fail at run time if called. Zircon handles stay on the
runtime's fasync worker (`run_on_worker`). Nothing in cosmic-edit with git off
needs either.
