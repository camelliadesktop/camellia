# Technical debt register

Structural work that is known and deliberately not done yet (numbered DEBTn,
apart from Epic D): what it is,
why it matters, and **when to do it** (the trigger). Recorded from the
architecture reviews of 2026-11-01 (after U6 and after U7). Done items move
to the bottom with their commit.

Each entry is behaviour-neutral unless it says otherwise, and lands like the
R-series: its own commit, the touched packages' tests, and a full `run_all`
(the goldens are the pixel diff).

## Pre-OSS Alpha Review (Option A)

Independent senior-engineer walkthrough of the codebase before the public Alpha
release, focused on high-impact security, reliability, `unsafe`/panic safety,
and open-source repo hygiene (no esoteric nitpicks; `userdebug` tooling and
`*_ctl` packages stay for Alpha).

- **OSS1 — Security-critical daemons** *(done)*: `camellia_accounts`,
  `camellia_store`, `camellia_files_service`, `camellia_clipboard`,
  `camellia_app_host`. Audited and fixed 16 high/medium findings (see Done).
- **OSS2 — Client runtime & supervisor** *(done)*: `winit_fuchsia_runtime`,
  `wgpu_fuchsia`, `camellia_supervisor`. Audited and fixed 15 high/medium
  findings (see Done).
- **OSS3 — Shell fleet & user-facing apps** *(done)*: `camellia_greeter`,
  `camellia_panel`, `camellia_dock`, `camellia_launcher`, `camellia_store_app`,
  `camellia_bg`, `camellia_notifications`, shared watch clients, and panel
  applets. Audited and fixed 16 high/medium findings (see Done).
- **OSS4 — Open-source repo hygiene** *(done)*: scanned for stray local paths,
  secrets/keys, and dev-only assumptions (all clean); verified `LICENSE`,
  `NOTICE`, `README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`;
  updated stale asset/shortcut/crate references across `LICENSE`, `NOTICE`,
  root `README.md`, and per-crate READMEs; added `camellia_about/README.md`;
  explicitly labelled experimental/probe crates (`web_view_app`, since
  BR1 Camellia Browser, `u0_volume_probe`, `shell_probe`, `shell_stub`).

## Open

### DEBT7 — The accounts daemon's own watch mechanism

`camellia_accounts` answers its `Watch*` calls with generations and parked
`oneshot` waiters inside the request (`changed_since`), not
`camellia_hanging_get`. It is a different model (the wait happens in the
request handler, under the daemon's operation lock), so the shared crate does
not fit as it is.

**Fix:** none needed unless a third watch with different needs appears; then
consider a waiter-based variant in `camellia_hanging_get`. **Trigger:** a new
daemon watch that the current helpers (`watch_state`, `watch_accounts`) do
not cover.

### DEBT10 — The Files app is tagged non-production (scoped-tls via compio)

**What.** cosmic-files does its file operations on compio, and
compio-runtime keeps its thread-local runtime handle in `scoped-tls`. The
tree allowlists `scoped-tls` only where its safety review is not needed, and
every user gets `//build/validate:non_production_tag`. S3.1 added
compio-runtime to that allowlist (`third_party_patches/cargo-toml.patch`), so
`camellia_files`, and the picker built on it (S3.4), carry the tag.

**Why it is debt, not a bug.** `workbench_eng` is not a production product,
and the tag is a build-time check, not a runtime one. It becomes a blocker
the day Camellia assembles a product that refuses non-production code.

**Fix.** One of: get `scoped-tls` reviewed for production (it is small); or
patch compio-runtime onto `std::thread_local!` with a `Cell` (its use is one
current-runtime slot); or, if cosmic-files ever offers it, move its operations
off compio onto tokio, which the tree already ships.

**Trigger:** the first production (user/userdebug) product configuration.

### DEBT11 — The window ring covers an app's outermost pixels

**What.** Since C11 a client window draws no border and no 1 px border
padding on Fuchsia: the window manager's ring is the only edge, and it is
drawn **inward**, over the window's content (`ring_width ==
floating_border`). An app whose view reaches its window's edge with no
padding of its own has its first columns under the ring. Seen in S3.5:
libcosmic's open-dialog example shows a file's text flush left, and the
ring covers the left edge of its first letter (golden
`open_dialog_example_read`, crop `contents`). Apps built on libcosmic's
standard layout (header, content container, nav bar) are not affected; they
pad their content.

**Why it is debt, not a bug.** No product app draws that way today. It
becomes visible with ported apps that use bare layouts.

**Fix.** One of: the runtime insets a CSD window's content by the ring width
(libcosmic's own 1 px border padding, sized to the ring), which costs every
app that already pads a little room; or the window manager draws the ring
outside the body (the frame grows by the ring width), which changes every
window's geometry and moves every golden. The second keeps app layout
exactly upstream's and is the cleaner model; decide with the matrix run.

**Trigger:** the first ported app (cosmic-edit, S3.6, or another) whose
content is visibly clipped by the ring.

## Done

| Item | What | Commit |
|---|---|---|
| R1 | `camellia_session_client`: account identity, `AccountWatch`, `bind_user_state` (six copies) | 6702151 |
| R1 | `curtain::Curtain`: every lock rule in one tested type | 6702151 |
| R1 | Settings service `main.rs` split (`account.rs`, `files.rs`, `convert.rs`) | 6702151 |
| R2 | `camellia_hanging_get`: one hanging-get state machine and `Watchers` (six copies) | e160b75 |
| R2 | A unit test holding `SYSTEM_STATE` to every manifest; a hermetic `UserState` test | e160b75 |
| R3 | One wording table for the daemon's refusals (`camellia_session_client::error_text`), used by the greeter and Settings | the R3 commit (after 70550d9) |
| R3 | The Settings client's `call` generic over its result; account requests use it | the R3 commit (after 70550d9) |
| DEBT1 | `flow::Form`: each greeter screen's focus ids, policy name and hold-while-busy in one descriptor, which the focus, policy check, Enter and session-following code reads; the recovery-key step shared (`show_key`). Setup, first passphrase and recovery checked by hand on FEMU | the DEBT1 commit |
| DEBT2 | Closed, not worth doing: the greeter and Settings build against different render stacks (cpu, cpu+gpu), so a shared libcosmic widget crate needs a build per stack, far more than the 15 duplicated lines it would save | -- |
| DEBT4 | The harness's step dispatcher is a table (`STEPS`, and `ACCOUNTS` / `ACCOUNTS_PREFIXED` for the `accounts` values), one documented handler each; the step-kind test reads the table and every scenario's `accounts` value is checked too | the DEBT4 commit |
| DEBT6 | Every Camellia source formatted in Fuchsia's style (STYLE.md) by `tools/format.py`, which runs the tree's formatters; its `--check` in `run_all.py`'s host stage; the forks, vendored and generated files excluded | the DEBT6 commit |
| DEBT8 | T3 `remove_account` (Settings' remove dialog, a wrong passphrase first); U8's logout audit | the U8 commit (after af8ce83) |
| DEBT9 | Not the test's disk. Fxfs answers `CANCELED` only from its key manager: a file's key unwrap (the first read after a mount, through the new `fxfs-crypt`) dropped because the object's keys were removed meanwhile (`KeyManager::remove`, from a handle's drop or a tombstone). It no longer happens on F33 (Fxfs at 2026-10-22; 40 runs, every read correct; the tree before was main of 2026-09-20, 67 Fxfs and crypt changes earlier; the fix was not bisected). `logout_closes_every_connection_into_the_volume` asserts the contents again | the DEBT9 commit |
| DEBT13 | The dock publishes `root/dock/items` (what it shows, the launcher button included); `dock_edge_reveal` waits for 4 before it presses the edge, so the crop cannot settle on the launcher button alone | the DEBT13 commit |
| DEBT15 | The greeter took no clicks after a second logout: hiding a shell surface (the greeter at login) dropped its injector device but not the router's open stream, so with the pointer unmoved until the greeter came back, its next click was a `Change` into a new device, which Scenic closes (`invalid-start`). `forget_pointer_target` now forgets hover, stream and device together at every site; `first_login` logs out again and picks the harness's account | the DEBT15 commit |
| DEBT5 | `camellia_wm/src/wm.rs` split from 5,048 lines to ~950 lines into `messages.rs`, `bootstrap.rs`, `reconfig.rs`, `pointer_input.rs`, `present.rs`, `focus.rs`, `window_ops.rs`; `CamelliaWm`'s ~125 flat fields grouped into 11 cohesive sub-structs (`BackdropState`, `VisualsState`, `PointerState`, `DragState`, `KeyboardState`, `FocusState`, `MotionState`, `ShellState`, `PopupState`, `SessionState`, `LifecycleState`); and DEBT14 completed for `camellia_wm` (`scope.rs`: all 42 detached tasks moved to named process scopes and per-entity scopes on `ChildView`, `PopupSurface`, `ShellSurface`, `ActiveDrag`). Design & close-out: `documentation/debt5_wm_refactor.md` | 981a342e |
| DEBT14 | Every `Task::...detach()` under `//src/camellia` replaced with structured `fuchsia_async::Scope` ownership across `winit_fuchsia_runtime` (F0), `camellia_wm` (`981a342e`), and the remaining 11 crates (`camellia_app_host`, `camellia_clipboard`, `camellia_file_chooser`, `camellia_settings`, `camellia_accounts`, `camellia_files_service`, `camellia_bg`, `camellia_play`, `web_view_app`, `shell_stub`, `iced_fuchsia`). Zero detached tasks remain in Camellia's own code (the 7 in `third_party_patches/` forks stay with upstream) | 79a9d168 |
| DEBT12 | Mechanical split of `camellia_e2e_tests/src/main.rs` (1,768 lines) into `realm.rs`, `helpers.rs`, `windows.rs`, `popups.rs`, `dialogs.rs`, `chooser.rs`, and a thin `main.rs`; all 45 test cases preserved and verified green | f2f8ffd8 |
| DEBT3 | Split `camellia_settings_app` pages into per-page modules (`appearance_page.rs`, `wallpaper_page.rs`, `dock_panel_page.rs`, `display_page.rs`, `fonts_page.rs`, `input_page.rs`, `keyboard_page.rs`, `page_common.rs`, thin `pages.rs`), added dedicated Wallpaper & Desktop page with GNOME-style split light/dark wallpaper cards, 5-group per-mode Keyboard shortcuts editor, visual Dock position cards, Display scale presets, Fonts live preview card, simplified macOS/GNOME-style copy, plus audit fixes (resets, watch reconnects, redacted/zeroized account secrets, `ThemeMsg`/`FontsMsg`/`KeyboardMsg`) | 4358204c, 61ffe001 |
| OSS1 | Pre-OSS Pass 1 security/reliability audit of 5 daemons: `camellia_accounts` (zeroize `Vec<char>` in `is_pattern`, NFC-normalize before temporary/new passphrase check, clean volume unmount on partial create/mount failure, bound FIDL concurrency to 16 + single-pending `WatchGuard` + prune cancelled waiters, power-button watch reconnect), `camellia_store` (fail-closed + reconnect `SessionObserver`, re-check active account across install/uninstall awaits, intersect catalogue-shown permissions at consent, preserve revoked permissions across updates, transition `Phase::Running` to `Phase::Failed` on unexpected monitor EOF), `camellia_files_service` (offload recursive `app_storage::remove` via `unblock`, clean up `DocumentDir` staging dirs on drop, atomic `create_new` trash IDs preventing clock-collision overwrites), `camellia_clipboard` (pre-validate focus/MIME/size caps before VMO copy, always clear `grant` on inactive session), `camellia_app_host` (reconnect `LibraryCache` watch, stop running applets on `stop_app`, close `remove_app` vs launch/applet TOCTOU races and generation checks) | 2ec7e149 |
| OSS2 | Pre-OSS Pass 2 runtime/GPU/supervisor audit: `camellia_supervisor` (uptime-based monotonic crash counter so backoff sleeps cannot self-cancel backoff or safe mode, race `follow` against `Binder.on_closed` with 10s per-app launch timeout so stalled launches cannot wedge WM restart, reconnect `WatchWindows` on transient drop, retry `WM_BINDER` connect instead of exiting, fix `launch_order` for bottom-to-top `WatchWindows`), `wgpu_fuchsia` (validate slot state before fence/submit + abandon on `AcquireFence::new` failure + store fence before `duplicate_handle` + poll outside state mutex in `GpuSwapchain::submit`, reject 0x0 extents and avoid leaking sysmem token handle on `vkCreateBufferCollectionFUCHSIA` error, serialize `add_signal_semaphore` + `queue.submit` via `submit_lock`), `winit_fuchsia_runtime` (prevent cross-generation `release_by_index` in `PresentFrame`/`pump`, track acquire-time generation in CPU zero-copy/copied present callbacks, checked/widened stride/VMO/envelope/damage arithmetic and ignore 0x0 layouts, validate `vmo_usable_start == 0` and VMO size before mapping, tear down window on Flatland `OnError`/EOF, cap IPC `fuchsia.mem.Buffer` allocations in clipboard/DnD/theme, bound `retired_surfaces` to 1, overflow-safe `abs_diff` input timestamps) | c4d8aee7 |
| OSS3 | Pre-OSS Pass 3 shell fleet & user-apps audit: `camellia_greeter` (zeroize all passphrases/recovery keys on clear/drop/transition + manual redacted `Debug` on `Screen`/`Command`/`Event`/`Message`, reconnect `Greeter`+`Session` watch/command/power loops with backoff, fix `Screen::RecoveryKey` login-failure deadlock and guard `Back`/`Forgot` while `busy`), `camellia_notifications` (fail-closed + reconnect `SessionObserver` preventing cross-user notification leak, clear `Active.owner` in `drop_conn` eliminating unbounded `Store.events` DoS leak, bound `ServiceFs` concurrency to 64), `camellia_store_app` (1 MiB cap on `GetListing` VMO read, `ListingState` enum so failed detail loads recover on Reload, lock `busy` across `ConsentListing` and mutating actions), shell chrome & applets (backoff reconnects across `camellia_panel`, `camellia_dock`, `camellia_launcher`, `camellia_bg`, `camellia_apps`, `winit_fuchsia_runtime::theme`, `camellia_notifications_applet`, `camellia_volume`, `camellia_network`, `camellia_power_applet`, `camellia_clock_applet`; 4 MiB VMO caps in 5 snapshot readers; `is_ascii()` guard in `parse_hex_colour` preventing UTF-8 panics; single latest-wins decode worker in `camellia_bg`; `PopupReady` double-open guards in 4 applets; `visible_bounds` fallback in `camellia_panel` `SessionRefused`; finite/clamped scroll deltas in `camellia_audio_applet`) | 0c7ee8bf |
| OSS4 | Pre-OSS Pass 4 open-source hygiene & documentation consistency: verified 0 personal/local paths and 0 secrets/credentials across tracked files; verified `LICENSE`, `NOTICE`, `README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`; updated `LICENSE`/`NOTICE` wallpaper names (`camellia-strips-d/-l`); synchronized keyboard shortcuts (`Mod+Left/Right/Up/Down`, `Mod+Shift+F`, `Mod+1..9`), app names, dock/settings/about docs across root and crate READMEs; added `camellia_about/README.md`; marked experimental/probe crates (`web_view_app`, `shell_probe`, `u0_volume_probe`, `shell_stub`) | the OSS4 commit |
