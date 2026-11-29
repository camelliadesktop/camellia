# Camellia style

Camellia follows **Fuchsia's style**: its code lives in the Fuchsia tree and
is formatted with the tree's own formatters and configuration. Formatting is
done by a tool and checked by the test run; nobody formats by hand.

## Formatting

```bash
python3 src/camellia/tools/format.py            # format everything
python3 src/camellia/tools/format.py FILE...    # just these (paths relative to src/camellia)
python3 src/camellia/tools/format.py --check    # what run_all.py's host stage runs
```

| Files | Formatter | Configuration |
|---|---|---|
| Rust (`.rs`) | rustfmt | `$FUCHSIA_DIR/rustfmt.toml`: edition 2024, `use_small_heuristics = "Max"`, `imports_granularity = "Module"`, 100 columns |
| C and C++ (`.cc`, `.h`) | clang-format | `$FUCHSIA_DIR/.clang-format` (Google-based), includes sorted |
| GN (`.gn`, `.gni`) | `gn format` | none |
| Component manifests (`.cml`) | `cmc format` | none (`cmc` comes from the build directory: build once first) |
| Python (`.py`) | autoflake, isort, black | `$FUCHSIA_DIR/pyproject.toml`: 80 columns |

These are exactly what `fx format-code` runs for the Fuchsia tree. Camellia
needs its own entry point because `fx format-code` only sees files that
`fuchsia.git` tracks, and `src/camellia` is its own repository.

**Never reformatted:**
- **The forks and everything under `third_party_patches/`.** Ported and
  forked code (libcosmic, cosmic-files, cosmic-edit, winit, ...) keeps its
  upstream style, so its patches stay small and upstream changes merge
  cleanly. A Camellia file that pulls in fork code through `#[path]` marks
  that module `#[rustfmt::skip]`.
- **Vendored code** (`camellia-media-player/third_party/`).
- **Generated files** (listed in `tools/format.py`): their generators own
  their format. A generated Rust module is also marked `#[rustfmt::skip]`
  where it is declared, because rustfmt formats a file's child modules.

## Beyond formatting

- **Headers.** A new file starts with
  `// Copyright 2026 The Camellia Contributors. All rights reserved.` and
  the BSD-style licence line (`#` comments in GN, Python and shell). Code
  derived from Fuchsia keeps "The Fuchsia Authors"; forked third-party code
  keeps its own header ([LICENSE](LICENSE)).
- **Rust:** edition 2024; `std::sync::LazyLock`, not `lazy_static`; `zx`
  directly (there is no `fuchsia_zircon`). Pure logic in its own module
  with unit tests beside it.
- **C++:** Fuchsia's C++ style; include guards spell the file's path from
  the source root (`SRC_CAMELLIA_..._H_`); includes are paths from the source
  root.
- **Comments say why**, not what the next line does. A module or file opens
  with a short comment saying what it is for and linking its design
  document.
- **Docs** (`README.md` files and the top-level documents) describe the
  current state, in plain English, for someone new to the project; history
  belongs in the design documents in `documentation/`. No emojis in code or
  docs.
- **Commit messages** follow Fuchsia's
  [commit message guide](https://fuchsia.dev/fuchsia-src/contribute/commit-message-style-guide):
  a `[camellia]` tag, a short summary line, and a body that says why.

The engineering rules that are about design rather than style (protocols,
routing, rendering, the patterns completed work established) are in
[CLAUDE.md](CLAUDE.md) and [DEVELOPMENT_RECIPE.md](DEVELOPMENT_RECIPE.md).
