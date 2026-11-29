# S3 — Spike: cosmic-files on Fuchsia

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic S, **S3** (= ROADMAP_LIBCOSMIC.md
**B35**), with **S5** in view. Timeboxed **spike**: the deliverable is answers
with evidence, not a landed component. Feeds the S3 design doc
(`s3_file_chooser.md`, next) and the S5 decision.

Status: **done (2026-11-02)**, phase 1 (type-check off-tree). Phase 2 (vendor,
GN build, run on FEMU) is the first step of S3's implementation, §9.

## 1. The question

S0 §4.3 planned an **in-app** dialog: libcosmic's `file_chooser` drawn inside
each app, listing only `/documents` and `/media/*`. Reviewing it (2026-11-02)
found three facts that change the picture:

- cosmic-edit does **not** use libcosmic's `file_chooser`. It links
  cosmic-files as a library and runs `cosmic_files::dialog::Dialog` in its own
  process as a second window (`main.rs`, `Dialog::new` / `view_window`).
  cosmic-player uses libcosmic's `xdg-portal` path. Real apps use both APIs.
- COSMIC's own answer for sandboxed apps is a **trusted picker in another
  process** plus a **document grant**: xdg-desktop-portal-cosmic is ~500 lines
  (`file_chooser.rs`) around cosmic-files' dialog mode, and hands the file to
  the app through the Documents portal (`documents.rs`, `add_full`). Camellia
  already has the second half: S2's `camellia.files.Document`.
- An in-app dialog can never reach the user's own folders or Save As anywhere
  (S0 §11.3 records this).

So the alternative is a **system picker** built from cosmic-files' dialog mode,
running as its own GPL-3.0 component (SHELL_ARCHITECTURE §7d.2), returning S2
Documents; and S5's Files app being cosmic-files itself. The spike answers
whether that is affordable:

- **Q1** Which cosmic-files revision matches our libcosmic fork?
- **Q2** Does it compile for `x86_64-unknown-fuchsia` against the fork, and
  with what changes?
- **Q3** What does it add to `//third_party/rust_crates`?
- **Q4** What does it do to the shared libcosmic build (feature unification)?
- **Q5** What platform assumptions does it make that a type-check cannot see?

## 2. Answer

**Yes, it is affordable.** With the right revision, cosmic-files' library
(dialog included) and binary **type-check for Fuchsia against our libcosmic
fork** with:

- **~13 changed lines** in cosmic-files plus a 20-line shim file (§5);
- **three one-line `cfg` gates** in compio (`compio-driver` x2,
  `compio-runtime` x1);
- a `Cargo.toml` trim (§5).

The costs are elsewhere: **about 92 crates new to the tree** (§6), **two
libcosmic features** every Camellia app would inherit (§7), and **three design
items** for S3 (§8). None is a blocker.

**Limits of the evidence**: this is `cargo check` off-tree, not a GN build.
Nothing was linked, vendored or run. Build scripts that compile C were avoided
by trimming (zstd). §9 is the phase that turns this into a build.

## 3. Method

Harness in the session scratchpad (not kept). A worktree of upstream
cosmic-files at the chosen tag, with:

- `[patch]` entries reproducing the tree's: libcosmic, cosmic-config,
  cosmic-theme, the inline iced crates, winit, softbuffer, window_clipboard,
  atomicwrites, raw-window-handle, tokio, walkdir, all as absolute paths into
  `//third_party/rust_crates/forks` (copied from its `Cargo.toml`);
- `softbuffer_cosmic` copied with its `build.rs` removed. GN never runs build
  scripts, so in the tree `cfg_aliases` sets nothing and the wayland/x11
  modules are never compiled. Under cargo they were;
- `iced_futures` with `tokio`, as the tree's consumer enables it.

Then `cargo check --no-default-features --target x86_64-unknown-fuchsia` with
the tree's prebuilt toolchain (`prebuilt/third_party/rust/linux-x64`).
Dependencies were diffed against `//third_party/rust_crates/Cargo.lock` by name
and semver-compatible version.

## 4. Q1 — the revision: epoch-1.9.0, and the fork is newer than it says

The tree's records disagree with each other and with the fork's code:

- `//third_party/rust_crates/Cargo.toml` pins libcosmic
  `rev = c1897c01` (dated 2026-08-18) under a "cosmic-epoch 1.0.13" comment.
- `third_party_patches/README.md` says "libcosmic 1.1 (cosmic-epoch 1.1.0)".
- **The fork's source is newer than both.** It contains upstream's
  2026-09-10 refactor `a8fe59f` "type surface actions on the message they
  carry" (`surface::Action<M>`). The closest upstream commit by `src/` diff is
  **`87ab8179` (2026-09-15)**; the remaining 567 diff lines are Camellia's
  patches.

The first attempt paired the fork with cosmic-files epoch-1.6.0, whose lock
pins exactly `c1897c01`. That attempt failed on `surface::Action` (no generic
argument) and `cosmic::app::Action::Surface`. **epoch-1.9.0** (lock: libcosmic
of 2026-09-22) matches the fork's API, and is the revision to fork.

The stale comment and README line are recorded for correction with S3's
blessed changes. **Rule for any COSMIC app port: pair by the fork's real base
(the `src/` diff), not by the recorded rev.**

## 5. Q2 — what it took to compile

Errors met, in order, with their fixes:

| Error | Cause | Fix |
|---|---|---|
| `uzers`: no `UserExtras` in `os` | Rust counts Fuchsia as `unix`; no passwd database | fork: `cfg` the dep off; shim returns no owner/group names |
| `open`: "not supported on this platform" | the `open` crate (xdg-open etc.) | fork: dep off; shim fails `Unsupported`. Launching goes through the app host anyway (S4) |
| `fork` | `fork(2)`, for `--daemonize` | fork: add `target_os = "fuchsia"` to the existing `cfg` |
| `compio-driver`: no `as_raw_fd` on `&Poller` | `polling`'s Fuchsia backend is `poll(2)`, with no single fd | gate `impl AsRawFd` for `Driver` and `Proactor`, and `Runtime` in `compio-runtime` |
| non-exhaustive `cosmic::Action::DbusActivation` | **our** S2 patch compiles `DbusActivation` on Fuchsia, so an exhaustive match in an app breaks | fork: one `#[cfg(target_os = "fuchsia")]` arm. Every ported COSMIC app that matches `cosmic::Action` exhaustively will need the same |
| `zstd-sys` build script | C, via `zip`'s default codecs | `zip` with `deflate`, `time`, `aes-crypto` only |
| `time::every` missing | the fork maps iced's `tokio` feature to `thread-pool`; `every` comes from `iced_futures/tokio` | harness only: the tree's consumer already enables it |

The cosmic-files diff, in full:

```diff
--- src/lib.rs
 pub mod app;
+// Camellia: no `open` or `uzers` on Fuchsia; apps are launched by app id.
+#[cfg(target_os = "fuchsia")]
+mod fuchsia_shims;
+#[cfg(target_os = "fuchsia")]
+pub(crate) use fuchsia_shims::{open, uzers};
 ...
-        #[cfg(all(unix, not(any(target_os = "macos", target_os = "redox"))))]
+        #[cfg(all(unix, not(any(target_os = "macos", target_os = "redox", target_os = "fuchsia"))))]
         match fork::daemon(true, true) {
--- src/app.rs
+#[cfg(target_os = "fuchsia")]
+use crate::open;
 ...
                     cosmic::Action::Surface(action) => Message::Surface(action),
+                    #[cfg(target_os = "fuchsia")]
+                    cosmic::Action::DbusActivation(_) => Message::None,
                     cosmic::Action::None => Message::None,
--- src/tab.rs
+#[cfg(target_os = "fuchsia")]
+use crate::uzers;
```

`src/fuchsia_shims.rs` (new) holds `open::that_detached` returning
`ErrorKind::Unsupported`, and `uzers::get_user_by_uid` / `get_group_by_gid`
returning `None`. In `Cargo.toml`: `fork` and `uzers` move under
`cfg(all(unix, not(target_os = "fuchsia")))`; `open` under
`cfg(not(target_os = "fuchsia"))`; `zip` and `image` lose default features
(§6); `tokio` gains `rt`, `rt-multi-thread`, `time`, `macros`.

The result: `cargo check --lib` and `--bin cosmic-files` both finish, with 18
warnings and no errors.

## 6. Q3 — dependency footprint

The full graph for Fuchsia is 444 packages. Diffed against the tree's lock:

- **~92 crates new to the tree** after trimming. The groups:
  - **ICU4X, 19 crates**: `icu` with `compiled_data`, collator, datetime,
    plurals, segmenter, and their `_data` crates. Real uses: name sorting and
    date formatting (`jiff-icu`). The tree has ICU4X 2.2 core crates and
    cosmic-files asks for 2.3; resolving down to 2.2 should work and must be
    tried. `compiled_data` costs binary size (several MB; measure in §9).
  - **JPEG XL, 14 crates** (`jxl-oxide`): thumbnails only. They can be gated off
    in the fork with one `cfg`, if size matters.
  - compio (7), notify-debouncer-full, xdg-mime, recently-used-xbel, trash,
    ignore, globset, ordermap, infer, quick-xml, xmltree, polling, flume,
    num_enum and their helpers.
- **About 6 real new-major duplicates**: `dirs` 5 (via recently-used-xbel; the
  tree has 6), `nom` 7 (xdg-mime; tree 8), `md-5` 0.10 (tree 0.11), `gif` 0.14,
  `miniz_oxide` 0.9 and `toml_edit` 0.25 (via compio-macros). The `skrifa`,
  `read-fonts` and `font-types` majors in a fresh resolution are artifacts:
  the tree's lock keeps swash on its own versions.
- **Trimmed before counting**: `image` without defaults (no `avif`, so no
  `rav1e` AV1 encoder, `exr`, `qoi` and their ~40 crates: 136 new before the
  trim) and `zip` without zstd/bzip2/lzma/ppmd.

Every new crate passes `fx update-rustc-third-party`'s license gate (memory:
the gate aborts before regenerating BUILD.gn and looks like success) and is
blessed in `third_party_patches/README.md`. This is the single largest cost of
the port.

## 7. Q4 — what it does to every other app

cargo-gnaw builds **one** libcosmic for the whole tree with the union of every
consumer's features. cosmic-files asks for four features the tree does not
enable today:

| Feature | Effect on every Camellia app | Verdict |
|---|---|---|
| `surface-message` | none on Fuchsia beyond compiling surface messages | accept |
| `advanced-shaping` | `Shaping::default()` becomes **Advanced** (`iced/core/src/text.rs:173`): HarfBuzz-style shaping for all text | **decide**: Epic N needs it for Arabic and Indic anyway, but it can change pixels (goldens, scale matrix) and costs CPU. Measure, or keep it out by patching cosmic-files to request Advanced only where it lays out text |
| `tokio` | `cosmic::executor::Default` becomes libcosmic's **single-threaded** tokio executor instead of iced's default | **avoid**: it would change every app's executor. cosmic-files uses `cosmic::app::run` and spawns on tokio and compio, not on libcosmic's executor type, so the fork drops `libcosmic/tokio` and relies on the tree's `iced_futures/tokio`. Confirm in §9 |
| `autosize`, `multi-window`, `winit`, `about` | already enabled | none |

## 8. Q5 — platform assumptions (from the source, unverified on device)

These compile but behave differently on Fuchsia. Each is a design item for
S3/S5, not a porting task:

1. **The picker's first window (S3's main design item).**
   `WindowSelf.CreateToplevel` requires a `parent_view_ref_koid` that is a live
   window **owned by the caller** (`CreateToplevelError.NOT_A_WINDOW`). A
   windowless picker daemon, which is what xdg-desktop-portal-cosmic is,
   therefore cannot open a dialog. Options for the design doc:
   - (a) the picker is **launched per request** like an app, and its first
     view, through `ViewProvider`, is the dialog;
   - (b) the WM **presents** the picker, as it does Settings
     (`WindowManager.OpenSettings` into `#privileged`);
   - (c) `CreateToplevel` gains a parent in **another** process (the caller's
     `ViewRef`, passed in the `FileChooser` request), which is also what
     modality needs.

   (c) composes with (a) or (b).
2. **Display names (S0 §4.1).** cosmic-files shows on-disk names, so
   `AppData/elements:<app id>:0/data` would appear raw. Either a fork patch
   (a name hook in `Location`/the sidebar) or the files service serving a
   **view** of `files/` with display names. The view needs no fork patch and
   serves the Files app and the picker alike.
3. **MIME data.** `mime_for_path` on `unix` asks xdg-mime's shared-mime-info
   database (`/usr/share/mime`), which does not exist; it falls back to
   `mime_guess` by extension. Ship the database in the component (GPL-2.0
   data, inside a GPL component), or patch to `mime_guess` first. Matters for
   S4's associations.
4. **Home and config directories.** `home_dir()` comes from `dirs` (`$HOME`),
   with a fallback to `/`. cosmic-config writes under `$XDG_CONFIG_HOME`.
   `program.environ` must point the home at the files root and config at
   `/data`, never at the user's files.
5. **File watching.** notify has no Fuchsia backend, so it uses `PollWatcher`
   (periodic rescans). Acceptable for one open folder; measure CPU on the NUC.
6. **I/O.** compio without io_uring or aio runs file operations as `Blocking`
   on its thread pool (`sys/poll/op.rs`), with `polling`'s `poll(2)` backend
   only waking it. This should work over fdio; verify copy and move with
   progress on device.
7. **Absent features, to switch off rather than port**: trash (freedesktop
   layout; S6 designs Camellia's), recents (`recently-used.xbel`; S6),
   thumbnailer subprocesses (no `std::process` spawning), mounters (gvfs is
   off), `open` (S4 replaces it with Open With), owner and group names.
8. **Integration**: a Fuchsia `main` calls `winit_fuchsia_runtime::bootstrap()`
   and then cosmic-files' own `cosmic::app::run`, as `cosmic_hello_app` does.

## 9. Recommendation and next steps

The system-picker architecture is affordable, and cosmic-files is the right
source for both the picker and the S5 Files app:

- the dialog costs little once the Files app is ported;
- the port's Rust changes are small;
- the real costs are the crates (§6) and two feature decisions (§7).

Next, in order:

1. **S3 design doc** (`s3_file_chooser.md`), revising S0 §1, §4.3, §9 and §11.3:
   - `camellia.files.FileChooser` and its two callers (libcosmic's
     `file_chooser` back end; a `cosmic_files::dialog` client in the fork, so
     cosmic-edit stays unmodified);
   - Documents for open and for save (a new file);
   - the picker process model (§8.1) and modality;
   - display names (§8.2);
   - what the GPL component may and may not hold.
2. **Phase 2 of this spike, as the first S3 step**:
   - fork cosmic-files epoch-1.9.0 into `third_party_patches/forks/`;
   - vendor the crates;
   - GN-build a `camellia_files` package that runs on FEMU as an ordinary app
     (browse `files/`);
   - measure binary size and the `advanced-shaping` pixel diff (goldens and
     scale matrix).
3. Correct the stale libcosmic rev comment and README line (§4) in the same
   blessed change.
