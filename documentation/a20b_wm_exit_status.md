# A20b — A fatal WM error exits as a failure; the rest of A20

Status: **done 2026-09-27** -- A20's last three items, and A21's `wm.rs` split (§5). Roadmap:
[ROADMAP_WM.md](../ROADMAP_WM.md) A20, second to fourth items.

## 1. Exit status (fixed)

`main.rs`'s message loop `break`s on the first error from `handle_message` and
`main` then returned `Ok(())`, so the component framework and the session saw
a **normal exit**. Every error on that path is in practice a closed Flatland
channel, after which nothing the WM owns can be drawn, so stopping is right;
only the status was wrong.

Now the loop returns `Err(e.context("camellia_wm message loop"))`, logged at
error level first. `#[fuchsia::main]` logs the returned error and exits
non-zero, so `ffx component show` and the session see a crash. The session
declares no `on_terminate` policy for `camellia_wm`, so nothing reboots; the
status is what **H7** (WM restart resilience) will key on. The `Ok(())` after
the loop stays: the channel ending is unreachable while the WM holds a sender,
and an orderly end would not be a failure anyway.

## 2. Single-buffered ring / shadow / chip textures (accepted)

They are re-rastered in place only on a theme change, and can briefly tear
then. Accepted by the operator (2026-09-27): not worth a second buffer each.

## 3. Should `wm.rs` be refactored?

**Size today:** `wm.rs` is 8,182 lines of a 22,194-line crate. Roughly:

| lines | what |
|---|---|
| 1-530 | `MessageInternal` and its `kind` / `is_dirtying` |
| 548-1535 | configuration: ~15 serde structs, ~70 default functions, `overlay_theme`, `scale_config_in_place`, `parse_hex_color` |
| 1537-1770 | element metadata helpers (`extract_*`, `sanitize_client_title`), snap-zone geometry |
| 1771-1950 | `WmInspect` |
| 1951-2386 | the `CamelliaWm` struct: ~100 fields |
| 2387-8182 | one `impl CamelliaWm`: 151 methods, the largest being `handle_message_inner` (770 lines), `create_wm` (467), `reapply_config` (239), `handle_mouse_sample` (221), `create_toplevel` (187), `on_pointer_button` (180), `create_child_tile` (162) and `remove_tile` (139) |

The crate already splits `impl CamelliaWm` across files by concern --
`viewport.rs`, `keyboard.rs`, `shell.rs`, `popup.rs`, `privileged.rs` -- and
every pure policy lives under `layout/` and `render/` with its tests. So the
pattern exists; `wm.rs` is simply where everything else landed.

**Recommendation: yes, as its own task, as pure moves only.** The cost of the
size is real but specific: finding things, review diffs, and merge conflicts
in one file. It is not a correctness problem, and a refactor that also
changes behaviour would hide a regression inside a 5,000-line diff (C5a's
lesson: keep a topology change and a visual one separately attributable). In
order of value over risk:

1. **`config.rs`** -- the configuration types, defaults and
   `overlay_theme` / `scale_config_in_place` / `parse_hex_color` (~1,000
   lines, all pure). `wm` re-exports them, so no call site changes.
   Near-zero risk.
2. **`inspect.rs`** -- `WmInspect` (~180 lines). Near-zero risk.
3. **`lifecycle.rs`** -- the window lifecycle methods: `create_child_tile`,
   `create_toplevel`, `watch_tile`, `insert_tile_*`, `remove_tile`,
   `close_tile_now`, `dismiss_tile_by_id` (~900 lines), another
   `impl CamelliaWm` block like `shell.rs`.
4. **`transitions.rs` wiring** -- `start_transition`, `complete_transition`,
   `tick_animations`, `emit_animated_property`, `sync_focus_levels`,
   `prepare_geometry_transition`, `apply_anchored_offset` (~700 lines); the
   pure catalog already lives in `render/transitions.rs`.
5. **`handle_message_inner`** -- split its 770-line `match` into one method per
   message family (element lifecycle, `WindowSelf` requests, `WindowManager`
   requests, frame and buffer events), dispatched from a short match. The
   only step that edits code rather than moving it, so it goes last.

Steps 1-4 would take `wm.rs` to about 4,500 lines, step 5 further. Each step
is one commit whose acceptance is "nothing changes": a clean build, 0 clippy
warnings, the unit suite, and **B8's goldens bit-exact** -- the same bar C5a
set for a pure refactor. The ~100 fields are left alone: grouping them into
sub-structs would touch every method and is where a pure move stops being
pure.

## 4. FEMU check (exit status)

Destructive -- it takes the desktop down until FEMU restarts. Optional:

1. `ffx component stop core/ui/scenic` (closes the WM's Flatland channel).
2. `ffx log --filter camellia_wm | grep -i fatal` shows
   `Fatal error handling message; the window manager is exiting: ...`.
3. `ffx component show camellia_wm` reports it stopped **with a non-zero
   exit status** rather than a clean exit.
4. Restart FEMU.

## 5. Close-out (2026-09-27)

- **Exit status:** built, clippy clean; the destructive FEMU check (§4) was
  not run -- the change is two lines whose effect is the documented contract of
  `#[fuchsia::main]`.
- **A21 -- the `wm.rs` split, all five steps done** in five commits:
  `config.rs`, `inspect.rs`, `lifecycle.rs`, `animation.rs`, `dispatch.rs`.
  `wm.rs` 8,182 -> 4,562 lines. Each step: a clean build, 0 clippy warnings,
  green unit tests, and a line-multiset check that the old file's lines equal
  the new files' lines apart from headers, imports and visibility.
- **Goldens on the combined result (after a full `fx build` and an emulator
  reboot): pass.** 13 of 14 crops bit-exact (`worst=0`). The launcher's `top`
  crop differed only in the search field's text caret, drawn in the golden
  and not in the capture. It is not A21: the pre-A21 build, rebuilt from a
  reverse-applied diff, failed the same crop two runs in three. The operator
  checked the live launcher and **the caret blinks normally**, so the
  difference is which blink phase a still frame lands in, and it is recorded
  as a pass. (The harness's three-identical-frames rule finds a still frame
  between repaints; the comparator has no mask, so the crop stays
  phase-sensitive.)
