# S3.0 — libcosmic to COSMIC Epoch 1.11

Status: **done** (2026-11-02). Step S3.0 of `s3_file_chooser.md` §6.
A tidy-up: bring the libcosmic fork (and its inline iced) to the latest COSMIC
release, so that S3.1 forks cosmic-files at the same epoch instead of forking
an older one and redoing it.

## 1. Goals and non-goals

Goals:
- The libcosmic fork's upstream base moves from `87ab8179` (2026-09-15,
  between Epochs 1.8 and 1.9) to **`430f3d48`**, the libcosmic pinned by
  **COSMIC Epoch 1.11.0** (released 2026-10-20), with iced `5fc4372d` ->
  `229186b5`.
- Every Camellia patch survives unchanged in meaning.
- The tree's records say what the fork really is (the recorded rev and
  epoch were stale, `s3_cosmic_files_spike.md` §4).
- Visual changes from upstream are reviewed and re-blessed, never blessed
  blind.

Non-goals:
- Any feature change in Camellia. Any new libcosmic feature in the tree
  (cosmic-files' features are S3.1's decision, spike §7).
- Bumping the other forks. winit's upstream moved one commit (`9567503`,
  Wayland touch only), which does not reach the Fuchsia backend;
  softbuffer, window_clipboard and atomicwrites did not move.

## 2. The upstream delta

| | Commits | Source | Touches Camellia patches |
|---|---|---|---|
| libcosmic `87ab8179..430f3d48` | 27 | 17 files in `src/`, +314/-84 | merged cleanly |
| iced `5fc4372d..229186b5` | 14 | ~600 lines | `winit/src/lib.rs`, `application/drag_resize.rs`: merged cleanly |
| winit `cosmic-0.14..9567503` | 1 | 2 Wayland files | no |

No dependency is added or removed. iced's manifest moves its winit pin from
`tag = "cosmic-0.14"` to `rev = "9567503"`; the tree's
`[patch."https://github.com/pop-os/winit.git"]` matches by URL and still
redirects it to `forks/winit_cosmic`.

Upstream changes that can move pixels, for the golden review:
- menu bars default to dynamic item height (`fcb3865`);
- ListItem button style (`60ad2cc`), container transparent style
  (`d880804`), disabled toggler colour (`f6be7b5`);
- scrollable padding (`021cb93f` in iced, `430f3d4`);
- tiny-skia text damage uses each item's own transformation (`229186b5`).

Fixes Camellia gains:
- a maximized window no longer ignores the mouse (`836bc1e9`, `03d7dcb`);
- a drag-resize border restores the UI's cursor when the pointer leaves it
  (`b2419520`);
- Escape closes menus, dropdowns and context menus;
- slider drag ends when the pointer leaves the window.

## 3. Method

The submodule-plus-patch record (`third_party_patches/README.md`) is the
upgrade path:

1. Bump `submodules/libcosmic` to `430f3d48`; its `iced` submodule follows
   to `229186b5` (`cosmic-icons` is unchanged).
2. Three-way merge the blessed fork: base = old upstream, ours = blessed
   fork, theirs = new upstream.
3. Regenerate `patches/libcosmic-fuchsia.patch`, dropping pure-addition
   licence files, and prove it with `sync-submodules.sh --verify-only`.
4. Deploy the blessed fork to `//third_party/rust_crates/forks/libcosmic`;
   correct the recorded rev in `Cargo.toml`; regenerate the lock and
   `BUILD.gn` with `fx update-rustc-third-party`.
5. Bare `fx build`, emulator restart, `run_all.py` with the scale matrix;
   review every golden diff against §2 before re-blessing.

Before any of it, a baseline `run_all.py` (with the matrix) on the
unchanged tree, so a failure afterwards can be told from one that was
already there.

## 4. Results

### 4.1 The merge

- **One conflict**, `iced/accessibility/Cargo.toml`: upstream bumped its
  accesskit git pins (`tag = "cosmic-0.14"` -> `rev = "6c20249"`); the fork
  already uses crates.io accesskit 0.22 with `accesskit_winit` gated behind
  `a11y`. Resolved to ours.
- Every other file merged automatically, including both iced files Camellia
  patches. T5a's guard (`DRAG_RESIZE_SUPPORTED && border_size > 0.0`) still
  wraps upstream's restructured `event_func`, which now takes the UI's
  `mouse::Interaction` to restore the cursor.
- The regenerated patch is the same size as before (2307 lines, 48 files):
  Camellia's delta did not change, only its base. `--verify-only` passes for
  all four patched forks.
- Before touching the tree, the merged fork was type-checked off-tree for
  `x86_64-unknown-fuchsia` with cosmic-files epoch-1.11.0 (the spike's
  harness): no errors.

### 4.2 The tree

- `fx update-rustc-third-party --no-min-publish-age`: `Cargo.lock` and
  `BUILD.gn` came out **byte-identical**. No dependency moved, and the
  libcosmic rev is not recorded in the lock (the crate is patched to a
  path), so correcting it in `Cargo.toml` is a records change only.
- Bare `fx build`: passes; libcosmic, cosmic-config, cosmic-theme and every
  dependent rebuilt. No Camellia crate needed a change: the APIs upstream
  removed (iced's `Scrollbar::scrollbar_width` / `scroller_width` /
  `scrollbar_padding`) and the one made generic (`LocalState`) are unused
  here.

### 4.3 Tests

| Run | build | unit | golden (47) | matrix (42) |
|---|---|---|---|---|
| Baseline, old fork | PASS | 42/42 | PASS | PASS |
| New fork, old goldens | PASS | 42/42 | 6 fail | 18 fail |
| New fork, re-blessed | PASS | 42/42 | PASS | PASS |

**Every golden failure had one cause, reviewed crop by crop before
re-blessing:** upstream `d880804` "fix: container transparent style".
libcosmic's default container class, `Container::Transparent`, used to
apply the container component's foreground (`component.on`, a dimmed grey)
to everything inside it. Now it returns `Style::default()` and applies
nothing, so text and symbolic icons in a plain `container()` take the
window's own text colour, which is brighter. The old behaviour is the new opt-in
`Container::TransparentComponent`, which upstream applies to list columns
and settings items.

What moved (worst delta 37-39 of 255 everywhere; geometry identical):

- dock pill (the launcher's grid glyph), at every scale and theme;
- the toast card's title, body and icons;
- the launcher's search glyph;
- the Accounts page's section heading (its settings rows did not move,
  being `TransparentComponent` upstream);
- Hello's counter text (`rapid_keys`), and the dock again in
  `dock_edge_reveal`.

Accepted as COSMIC 1.11's look: tracking upstream is the purpose of S3.0,
and the commit is upstream's own fix. A shell surface that should keep the
dimmer foreground opts in with `.class(Container::TransparentComponent)` in
Camellia's code; no fork edit is needed. Re-blessed: 6 base crops and the
toast, dock and launcher crops of all six matrix variants (only the crops
that failed changed on disk).

Not measured: smoothness (FEMU), and pixels in states the goldens do not
visit. Upstream's other visual changes (menu item heights, ListItem
buttons, the disabled toggler, scrollbar padding) reach no golden today.

## 5. Records corrected

- `//third_party/rust_crates/Cargo.toml`: the libcosmic and cosmic-theme
  `rev` and the comment above them (said `c1897c01`, "cosmic-epoch 1.0.13").
- `third_party_patches/README.md`: the layout line ("libcosmic 1.1
  (cosmic-epoch 1.1.0)"), §5's upstream line, and the assessment "don't bump
  the libcosmic git rev", which now says how to bump it (this document's
  §3).
