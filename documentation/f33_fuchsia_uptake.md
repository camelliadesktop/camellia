# F33 — Fuchsia uptake to releases/f33

**Status:** done 2026-11-27. The tree is at `releases/f33` (fuchsia
`08effcaa`, 2026-10-22; integration `e469c5671bf5`), up from main `1aaa12ae`
(2026-09-20), 4,583 commits. The full build is green; `run_all.py` is green
(host, build, unit 63/63, golden 101 scenarios), and so are the opt-in `gpu`
(4) and `repository` (4) suites. The `matrix` suite has one open finding (§6).

## 1. Before the sync: the records were audited

Every record of Camellia's changes outside `//src/camellia` was checked
against the live tree before it was wiped:

- the 14 tracked-file patches, replayed onto `git show HEAD:<file>` in
  recipe order, gave the live files byte for byte;
- `sync-submodules.sh --verify-only` round-tripped the six fork patches;
- the 13 deployed forks, the compat shims, the empty stubs and `//local`
  matched their blessed copies;
- `crate_annotations.bzl` (modified, in no patch) is generated from
  `Cargo.toml` since upstream `1aaa12ae`; regenerating it reproduced it.

The instructions had drifted; fixed in `a6bc469`. The one real defect:
`sync-submodules.sh` did not deploy `recently-used-xbel-1.2.0` (S6b), so a
sync after a jiri reset would have left the stock crate in place.

The whole outside-the-tree state was backed up to
a backup directory outside the tree (the tracked diff, every untracked
file under `third_party`, `local/`, the jiri snapshot).

## 2. The sync

The public integration repo has release branches only to f31, so
`fx sync-to refs/heads/releases/f33` cannot work. `releases/f33` has no
cherry-picks: its head is a commit on main, and integration `e469c5671bf5`
pins exactly it, so `fx sync-to e469c5671bf5` is the release. Three traps:

- `fx sync-to` refuses while `fuchsia.git` has uncommitted changes, and
  `--force` does not discard them on this path: jiri then fails and cancels
  its package downloads. Discard explicitly (`git checkout --force
  JIRI_HEAD`, after the backup), then sync.
- It asks y/n even without `--force`; non-interactively, pipe `y`.
- Untracked vendored crates F33 tracks (`powerfmt-0.2.1`, `writeable-0.6.4`,
  37 files) block the checkout; back up and delete them first.

## 3. What F33 changed under Camellia

| Upstream change | Effect on Camellia | Done |
|---|---|---|
| `ddd2aaffc4e` pkg-cache's remote resolvers replace pkg-resolver's | P0 §4.5's patch did most of this already: bootstrap exposes `Resolver-full`/`PackageResolver-full`, root offers them to core, pkg-cache gets `Authority` and `http.Client`; core's `full_resolver` is pkg-cache's | `pkg-cache-full-resolver.patch` reduced to the `session_manager` offer; `camellia_store.core_shard.cml` renames upstream's names `as` the `-pkg-cache` ones (no code change) |
| same: both resolvers allowlisted in the eng policy | `camellia_store` would be refused at run time (policy checks the source capability; a rename does not escape it) | `camellia_store` added to both allowlists in `component-policy-package-cache.patch` |
| Bazel migration with closed visibility lists | nine targets Camellia uses: `fuchsia-scenic`, `fuchsia.fs.startup`, `fidl_fuchsia_net_interfaces_ext`, `fuchsia.power.battery`, `fuchsia-url`, `mapped-vmo`, `keymaps`, `fuchsia.update.installer`, `fs_management` | new `bazel-visibility.patch`: `//src/camellia:__subpackages__` in each `BUILD.bazel`, GN side by `fx bazel2gn -d` (chosen over copying the scenic helpers into Camellia) |
| `fd3ae6a3b98` intel-display to DML | the `.bind` is now dmlc output, checked in as a golden | `intel-display-nuc11.patch` edits the `.dml` and the golden |
| `156a23702ef` element_manager config as capabilities | Camellia's packaged values were ignored: Files launched into `#elements` (no `files/`, Trash or library); every Files scenario failed | `camellia_user_session.cml` declares `fuchsia.element.UrlToCollection` / `DefaultCollection` and offers them; packaged values removed |
| `6b0644d9e17` `codec_factory_test` renamed `codec_factory_for_test` | the media player's test package | renamed |
| fuchsia.io `Directory.GetToken` is `DeprecatedGetToken` at API 33; new `Node.GetToken` | the files service's rename | uses `Node.GetToken` (F33's Rust VFS serves it) |
| `7a15166d04b` `State::Complete` is `CompleteButNotActive` | the store's state names | renamed |

## 4. Rust third-party crates

The rule (operator, 2026-11-26): where Fuchsia and Camellia want
semver-compatible versions of a crate, the newer one wins.

- **ICU:** Camellia's `icu = "~2.2"` (S3.1) pulled F33's own ICU, which moved
  to 2.3, back down. Now `~2.3`; the ICU data `[gn.package]` sections follow
  (and 2.3's new `icu_locale_fallback_data` gets one). ICU 2.3.1 raised
  `yoke` to 0.8.4 and `zerovec` to 0.11.9, one patch above F33's.
- **Camellia's own crates** re-resolved from scratch (F33's lock has none of
  them): 329 versions, all semver-compatible and past the 14-day bake time
  (e.g. `rust-embed` 8.14, `trash` 5.3, `ron` 0.12.3, `jiff` 0.2.43).
- **`portable-atomic`:** F33 replaces it and `portable-atomic-util`
  tree-wide with empty stubs (`empty/portable-atomic`, `pub use
  core::sync::atomic::*`, labelled 1.14.0 / 0.2.4). The real 1.15.0 / 0.2.8
  Camellia had would mean removing upstream's `[patch]` for the whole
  platform; the operator chose the stub. The sections carry the stub's labels.
- `defmt` left the graph; its sections are gone. `--no-min-publish-age` was
  needed again, for upstream's `clap_lex` and `notify-types` only.

## 5. Results

`run_all.py` on FEMU: host PASS, build PASS, unit 63/63, golden 101
scenarios PASS (every Files scenario pixel-exact once §3's element_manager
fix landed). Opt-in: `gpu` 4 PASS, `repository` 4 PASS (installs through the
re-routed resolver).

## 6. The scale matrix (C12)

Its goldens dated from 2026-11-06, 82 commits before the uptake.

- **Launcher `rows`, every variant:** a scrollbar, which the base golden
  already gained on 2026-11-23 (W3a, the library grew). Stale, pre-F33;
  re-recorded.
- **Toast `card` at 1.35, both themes:** the card one pixel to the right,
  identical every run, 1.0 and 2.0 unaffected. F33 or the Camellia work
  since 11-06 (E6, the panel applets, SEC3); not bisected (it needs the
  pre-F33 tree rebuilt). Re-recorded at the operator's choice.
- **Open: the launcher at 2.0 in sequence.** In a full matrix run,
  `field_left` (24-28 px over a 15 px budget) and `rows` (314 over 309) fail
  by edge antialiasing only -- the field's corner arc, glyph and icon
  outlines -- with identical counts every run; run alone, the same scene
  passes 3/3 at worst=0. A launcher drawn after the previous scale variants
  lands a fraction of a pixel differently from one on a clean start. It was
  present in the first matrix run, before any golden changed. Not hidden
  by a tolerance or an in-sequence golden; to be found (the scale change
  between variants is the suspect: scale is the one setting that does not
  apply live).

## 7. Follow-ups

- The default `fuchsia-pkg` resolver now honours the upgradable pins, so
  `camellia_app_resolver` (the store serving pkg-cache's resolver to the app
  collections) may be redundant.
- §6's order-dependent 2.0 launcher.
