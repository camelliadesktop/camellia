# Developing a Camellia feature

Every change to Camellia goes through four steps: **design, build, test,
check on the emulator**. This document is that process and the standards a
change is held to. Setting up a tree, building and running are in
[README.md](README.md); the engineering orientation and design rules are in
[CLAUDE.md](CLAUDE.md).

---

## 1. Design

Before writing code or adding targets, write a design document in
`documentation/`, named after the task (`<id>_<topic>.md`, e.g.
`f5_audio_volume_osd.md`). It contains:

1. **Goals and non-goals**, so the scope is explicit.
2. **Where it lives:** the window manager (`camellia_wm`), a shell component,
   a system service, the app runtime (`winit_fuchsia_runtime`), and how data
   flows between components.
3. **Protocols.**
   - **Shell to compositor.** Exactly four protocols carry that traffic:
     `camellia.window`, `camellia.notifications`, `camellia.clipboard` and
     `camellia.settings`. New capabilities ride them; do not add a fifth.
   - **System services** that have nothing to do with compositing have
     their own protocols: `camellia.accounts`, `camellia.files`,
     `camellia.apps`, `camellia.fonts`, `camellia.media.playback`. A new one
     needs the design to argue why it is not compositing, and must split a
     **privileged** half (routed only to the components that need it) from
     any half offered to apps.
   - **Never invent a FIDL method name.** Confirm every platform API against
     its `.fidl` source or the generated bindings.
4. **Performance:** allocations on hot paths, IPC frequency, what is
   rasterized and when.
5. **Security:** the capabilities each component uses, offers and exposes,
   under least privilege. Privilege is decided by routing, never by a
   run-time check.
6. **Test plan:** the scripted scenario or end-to-end case that will prove
   it.

When the task is done, the same document gets a close-out (what was built,
what was measured, what was found), and [ROADMAP.md](ROADMAP.md) gets a
one-line entry linking it.

---

## 2. Code standards

- **Style and formatting: [STYLE.md](STYLE.md).** Camellia uses Fuchsia's
  style; run `python3 src/camellia/tools/format.py` before committing. The
  test run's host stage checks it.
- **Headers.** A new file written for Camellia starts with
  `// Copyright 2026 The Camellia Contributors. All rights reserved.` and the
  BSD-style licence line (`#` comments for GN, Python and shell). Files
  derived from Fuchsia keep "The Fuchsia Authors"; forked third-party files
  keep their own headers. [LICENSE](LICENSE) has the rules.
- **Rust** uses edition 2024. Use `zx` directly (there is no
  `fuchsia_zircon`), `std::sync::LazyLock` rather than `lazy_static`, and
  `fuchsia_async::LocalExecutor::default()`; never create a second executor
  on the `#[fuchsia::main]` thread.
- **Match the code around you** rather than modernizing in passing.
- **Pure logic is unit-tested off-device.** In the window manager it lives
  in `src/layout/` and `src/render/`; the Flatland side stays thin.
- **Composite, don't repaint.** State changes (focus, move, minimize,
  show, fade) are Flatland transform, scale and opacity changes; rasterize
  only when content changes.
- **No allocation storms.** Input and render loops do not allocate per
  event or per frame; buffers are allocated once and reused; a resize
  commits at most once per frame or on release.
- **Cache what is read from storage** (icons, fonts) rather than reading it
  per frame.
- **Least privilege in manifests.** Route a component exactly the
  capabilities it uses.
- **Outside `src/camellia`:** every change to the Fuchsia tree is recorded
  in `third_party_patches/` in the same commit
  ([third_party_patches/README.md](third_party_patches/README.md)).

The design rules distilled from completed work, and the platform's
pitfalls, are in [CLAUDE.md](CLAUDE.md).

---

## 3. Build

Configure once (README section 5), then build with a bare `fx build`. It
also assembles the system image, which is the only way a change reaches the
emulator: Camellia is in the image, so a change needs `fx build` and an
emulator restart. A new package launched by an absolute `fuchsia-pkg://` URL
must be added to `base_packages.gni`.

Stop the emulator before a large build; the two together can exhaust 32 GB
of memory.

---

## 4. Test

Every task lands with its scripted test: a scenario in
`testing/golden/scenarios.toml` (scripted keys, clicks and drags on the
live desktop, with screenshot comparisons) or an end-to-end case in
`camellia_e2e_tests/` (the real window manager in a hermetic test UI
stack). Pure logic gets unit tests beside it.

```bash
python3 src/camellia/testing/run_all.py               # everything
python3 src/camellia/testing/run_all.py --only unit   # unit and end-to-end tests
fx test camellia_wm_tests                             # one package
fx test camellia_wm_tests --test-filter <pattern>     # one case
```

Run the opt-in stages when a change touches what they cover: `--only
matrix` for chrome, themes or scaling; `--only gpu` for the GPU path;
`--only repository` for the Store and app delivery. A screenshot change
that is intended is re-recorded with `golden_test.py --update <scenario>`
and reviewed image by image.

---

## 5. Check on the emulator

A state machine tested in every transition is not finished until its
effect is seen on the device. Run the feature on FEMU, and for anything
time-dependent (animation, input timing) look at it slowed down. The
emulator cannot judge smoothness at 4K; that is the NUC's job.

Diagnostics:

```bash
ffx log                                    # the system log
ffx inspect show <component>               # a component's Inspect tree
ffx debug symbolize < crash.txt            # symbolize a crash backtrace
```

Ask before anything destructive on a device: flashing, an OTA, or wiping
the build directory.
