# Contributing to Camellia

Thank you for your interest. Camellia is alpha software: expect rough edges and
changing interfaces, and talk to us in an issue before starting anything
large.

## Before you start

- **Set up a tree** with [README.md](README.md) sections 2-6: Fuchsia F33,
  Camellia and its patches, a build, the emulator.
- **Read** [CLAUDE.md](CLAUDE.md) (the engineering orientation and design
  rules) and the part of [SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md) your
  change touches.
- **For a feature,** open an issue first, then follow
  [DEVELOPMENT_RECIPE.md](DEVELOPMENT_RECIPE.md): a design document in
  `documentation/`, then the code, its test and a check on the emulator.
  Small fixes can go straight to a pull request.

## What a pull request needs

- **A test.** Every change lands with its scripted test: a scenario in
  `testing/golden/scenarios.toml`, an end-to-end case in
  `camellia_e2e_tests/`, or unit tests beside pure logic.
- **A green run** of `python3 src/camellia/testing/run_all.py` on the
  emulator, plus the opt-in stages your change touches (`--only matrix` for
  chrome, themes or scaling; `--only gpu` for the GPU path; `--only
  repository` for the Store). Say in the pull request what you ran.
- **Changes outside `src/camellia`** recorded in `third_party_patches/` in
  the same commit, and `third_party_patches/sync-submodules.sh
  --verify-only` passing
  ([third_party_patches/README.md](third_party_patches/README.md)).
- **Formatted** in Fuchsia's style, as [STYLE.md](STYLE.md) describes:
  `python3 src/camellia/tools/format.py`. The test run checks it.
- **Headers.** New files start with
  `// Copyright 2026 The Camellia Contributors. All rights reserved.` and
  the BSD-style licence line. Code taken from elsewhere keeps its own
  header and licence ([LICENSE](LICENSE)); never copy code from the COSMIC
  shell applications into Camellia's own components (they are GPL-3.0).
- **Commit messages** in Fuchsia's style
  ([commit message guide](https://fuchsia.dev/fuchsia-src/contribute/commit-message-style-guide)):
  a `[camellia]` tag, a short summary line, and a body that says why.
- **Your name in [CONTRIBUTORS.md](CONTRIBUTORS.md)** with your first
  contribution.

## Sign your work (DCO)

Camellia's code is copyright The Camellia Contributors and licensed under
the BSD-style licence in [LICENSE](LICENSE). Instead of a contributor
licence agreement, every commit is signed off under the
[Developer Certificate of Origin 1.1](https://developercertificate.org):
by adding the line

```
Signed-off-by: Your Name <you@example.com>
```

you certify that you wrote the change, or otherwise have the right to submit
it under the project's licence. `git commit -s` adds the line for you, with
the name and email from your git configuration. Pull requests whose commits
are not signed off cannot be merged.

## Reporting bugs and security issues

Open an issue for bugs and ideas, using the templates. For anything else,
write to **hello@camelliadesktop.org**. Report security
vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes, never in
a public issue.

## Conduct

Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).
