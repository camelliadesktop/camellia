# B31 — Hygiene sweep

Status: **done 2026-09-26** -- unit tests + FEMU check green (see §4). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B31. No behaviour change except
item 1, which removes a per-redraw round trip. Forks touched: `libcosmic`,
`winit_cosmic`, `softbuffer_cosmic`, `raw-window-handle` — all blessed,
patches regenerated, `sync-submodules.sh --verify-only` OK.

## 1. What changed

| # | Item | Change |
|---|---|---|
| 1 | Autosize re-request | The iced fork's Fuchsia autosize drain now rounds the requested logical size **up** before scaling, matching the runtime's `round(ceil(logical) * scale)` (`popup::resize` + `Positioner::to_device`). It used `cast::<u32>()`, which **rounds** (the review said "truncates"; dpi's `Pixel::from_f64` rounds) — still a pixel off at a fractional scale, so an autosizing popup re-requested its size on every redraw. `popup::resize` deduplicated it, so the cost was a message and an `info` log per frame. The runtime's per-request log is now `debug`; the request that changes something is still logged at `info` by `popup::resize`. |
| 2 | Global lock per injected event | `winit-fuchsia`'s injection channel held its `Sender` in a `Mutex`. `std::sync::mpsc::Sender` is `Sync` since Rust 1.72, so the lock is gone. |
| 3 | Clip-mask comment | The compositor patch said the mask reallocates "once per size change, not per frame". Under B11 live resize the height changes every frame, so it reallocates every frame (one byte per pixel). The allocation cannot be kept: a tiny-skia mask must match its pixmap exactly. The comment now says so; the behaviour is unchanged. |
| 4 | `.vscode` / `.zed` in the libcosmic patch | **Not a defect.** The review read them as additions; they are *deletions*, a documented decision (`third_party_patches/README.md`: "editor/lint config, not build input", together with `iced/.cargo/config.toml`). Left as they are. |
| 5 | Stale "Carmine" names | Renamed to Camellia in `softbuffer_cosmic`, `winit_cosmic` and `raw-window-handle` (comments, READMEs, one crate `description`). Two references to a retired `ICED_FUCHSIA_PLAN.md` now point at `iced_fuchsia/` and the patches README. |
| 6 | Stale diagram | `ROADMAP_LIBCOSMIC.md`'s architecture box said "zero-copy when stride == width*4"; since B10.1 zero-copy is used at every width. |

## 2. Tests

Build clean, 0 clippy warnings on `winit_fuchsia_runtime`;
`fx test //src/camellia` 21/21. None of the items has logic worth a new unit
test (a comparison, a lock removal, comments).

## 3. FEMU check

Open an autosizing popup at the packaged fractional scale (1.35) — a panel
menu, or the notifications applet's history — and hover over its items for a
few seconds. `ffx log | grep "autosizes to"` should show one line per real size
change, not one per redraw.

## 4. Close-out (2026-09-26)

FEMU check green: an autosizing popup at the packaged 1.35 scale logs
`autosizes to` once per real size change and no longer re-requests on every
hover redraw. Build clean, `fx test //src/camellia` 22/22, fork patches
verified.
