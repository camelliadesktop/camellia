# DEBT5 + DEBT14 — `camellia_wm` Refactor and Structured Task Ownership

Status: **done** (2026-11-28); close-out in §7. Debt register:
[documentation/tech_debt.md](tech_debt.md) (DEBT5, DEBT14). Precedents: A21
([a20b_wm_exit_status.md](a20b_wm_exit_status.md) §3, §5) and F0
([f0_applet_groundwork.md](f0_applet_groundwork.md) §2.5).

---

## 1. Goals and non-goals

### Context

Since A21 split `camellia_wm/src/wm.rs` from 8,182 to 4,562 lines, Epics U, S,
F, and C grew it back to **5,048 lines** (~18% of `camellia_wm/src/*.rs`) with
**~125 flat fields** on `CamelliaWm`. Meanwhile, `camellia_wm` holds **42 of
the 82 remaining `Task::local(...).detach()` sites** in `//src/camellia`
(DEBT14), including per-window, per-popup, per-shell-surface, and per-drag
tasks whose lifetimes are currently unbound from the entities they serve.

### Goals

1. **Phase 1 — Pure moves out of `wm.rs` (DEBT5).** Carve every cohesive
   concern out of `wm.rs` into its own module (`messages.rs`, `bootstrap.rs`,
   `reconfig.rs`, `pointer_input.rs`, `present.rs`, `focus.rs`,
   `window_ops.rs`) as strictly behaviour-neutral moves, bringing `wm.rs` from
   ~5,048 lines down to ~800–900 lines.
2. **Phase 2 — Group `CamelliaWm`'s ~125 fields into cohesive sub-structs
   (DEBT5).** Replace the flat 480-line struct with ~11 domain sub-structs
   (`BackdropState`, `VisualsState`, `PointerState`, `DragState`,
   `KeyboardState`, `FocusState`, `MotionState`, `ShellState`, `PopupState`,
   `SessionState`, `LifecycleState`) in a dedicated mechanical step.
3. **Phase 3 — Eliminate all 42 `Task::...detach()` sites in `camellia_wm`
   (DEBT14).** Introduce `camellia_wm/src/scope.rs` following
   `winit_fuchsia_runtime/src/scope.rs`: one root `fasync::Scope` with named
   children for process-lifetime work (`services`, `feeds`, `input`, `jobs`,
   `windows`, `popups`, `shell`, `drag`) plus **per-entity child scopes** on
   `ChildView`, `PopupSurface`, `ShellSurface`, and `ActiveDrag` so removing an
   entity cancels its watchers, servers, and timers automatically.

### Non-goals

- No visual, behavioural, or FIDL changes (except that DEBT14 cancels orphaned
  tasks when their owner is destroyed instead of letting them run until a
  channel closes or timer fires).
- No restructuring of other large `camellia_wm` modules (`shell.rs`,
  `viewport.rs`, `window_service.rs`, `lifecycle.rs`), beyond mechanical field
  path updates (Phase 2) and `scope` wiring (Phase 3).
- No DEBT14 changes outside `camellia_wm` (other crates keep their own triggers
  in `tech_debt.md`).

---

## 2. Architecture and module map

### Phase 1: Pure moves out of `wm.rs`

| New module | Lines | What moves |
|---|---:|---|
| `src/messages.rs` | ~610 | `MessageInternal`, `kind()`, `is_dirtying()` (re-exported from `wm`) |
| `src/bootstrap.rs` | ~630 | `CamelliaWm::new`, `create_wm`, `compensate_device_pixel_ratio`, `watch_layout` |
| `src/reconfig.rs` | ~380 | `apply_config_text`, `apply_theme`, `reapply_config`, keyboard-layout persistence and switching (`load_persisted_layout`, `persist_layout`, `layout_row`, `publish_layout`, `cycle_layout`, `set_layout`, `on_layout_switched`) |
| `src/pointer_input.rs` | ~990 | `handle_mouse_sample`, `on_pointer_button`, `on_pointer_move`, swap-drag / restore-drag helpers, `apply_grab_motion`, `begin_mod_drag`, `arm/disarm_grab_mode`, `reclassify_hover`, `refresh_cursor_shape`, `restore_under_cursor_for_drag`, `handle_start_grab`, `start_grab_on`, `grab_anchor`, `injection_view_refs`, `inject_now`, snap-zone helpers (`SnapZone`, `SNAP_*`, `snap_zone_at`, `detect/snap_zone_rect/apply_snap_zone`) |
| `src/present.rs` | ~225 | `queue_present`, `apply_present_decision`, `build_frame`, `apply_cursor_motion`, `apply_deferred_drag`, `maybe_inject_stall`, `check_liveness`, `shadow_shows`, `chip_style`, `place_chips` |
| `src/focus.rs` | ~250 | `CycleSession`, `sync_focus_mru`, `is_cycle_candidate`, `focus_and_raise`, `focus_cycle`, `end_cycle`, `focus_tile_by_id`, `apply_focus_change`, `request_scenic_focus_to_wm`, `focus_position` |
| `src/window_ops.rs` | ~650 | `SavedWindowState`, `window_meta`, `extract_*`, `sanitize_client_title`, `load/save_window_state`, `toggle_tiling_mode`, workspace switching (`switch_workspace*`, `move_focused_to_workspace`, `finish_state_change`), window verbs (`activate_tile`, `activate_app`, `minimize_tile`, `maximize_tile`, `handle_activate_self`, `handle_set_title`, `handle_set_decorations`, `apply_decorations`, `apply_client_title`, `handle_request_state`, `decorations_of`, `effective_decorations_of`, `panel_opacity`), observer publishing (`build_window_rows`, `observer_fingerprint`, `notify_observers`), legacy `window.Manager` helpers (`list_views`, `set_tile_order`, `cycle_tiles`) |

`wm.rs` retains: `CamelliaWm`, `ChildView`, `ActiveTransition`, `Drop for
CamelliaWm`, `handle_message`, `handle_message_inner`, and small core
accessors (`tile_for_koid`, `koid_of_tile`, `focused_koid`, `wire_state_of_koid`,
`content_scale`, `root_rect`, `display_rect`, `focused_floating_id`,
`detach_window`).

### Phase 2: `CamelliaWm` sub-structs

Core plumbing stays directly on `CamelliaWm` (`internal_sender`, `flatland`,
`id_generator`, `allocator`, `view_focuser`, `wm_view_ref`, `root_transform_id`,
`viewports_transform_id`, `layout_info`, `realm`, `model`, `tiles`, `views`,
`config`, `base_config`, `chrome`, `ui_scale`, `content_mode`, `window_store`,
`present_sched`, `metrics`, `liveness`, `inspect`).

The remaining fields group into 11 cohesive `pub(crate)` sub-structs:

- `backdrop: BackdropState` — `desktop_background`, `desktop_color`,
  `curtain_fill`, `curtain_fill_attached`, `screen_off`, `screen_fill`,
  `screen_swallow`, `background`, `panel_floor`.
- `visuals: VisualsState` — `chrome_layer`, `chrome_fonts`, `chrome_tiles`,
  `frames`, `shadows`, `rings`, `chips`, `rendered_titles`, `rendered_focus`,
  `rendered_caps`, `chrome_restyle_pending`, `corner_mask`, `shadow_texture`,
  `shadow_geometry`, `shadow_refresh_pending`, `ring_texture`, `ring_style`,
  `ring_refresh_pending`, `chip_texture`, `display_corners`, `prev_placements`,
  `theme_chrome`, `theme_fonts`.
- `pointer: PointerState` — `grab`, `grab_button`, `grab_armed`,
  `pending_restore_drag`, `pending_swap_drag`, `pending_snap`, `cursor`,
  `hover`, `router`, `interposer`, `infinite_hit_region`, `mouse_buttons`,
  `double_click`, `last_mouse_sample`, `pointer_ring`, `resample_cfg`,
  `drag_dirty`, `cursor_motion_pending`.
- `dnd: DragState` — `drag`, `drag_seq`, `drag_targets`, `drag_icon`,
  `drop_watch`.
- `kbd: KeyboardState` — `client_listeners`, `mod_pressed`, `resize_mode`,
  `layouts`, `compose`, `key_forward`.
- `focus: FocusState` — `focus_levels`, `focus_targets`, `mru`, `cycle`,
  `attention`, `minimize_stack`.
- `motion: MotionState` — `tweener`, `anim_ticks`, `transitions`,
  `laid_out_rects`, `laid_out_z`, `relayout_after_transition`, `swap_raise`,
  `tiling_mode`, `pre_tile_states`, `pre_tile_z`, `z_pin`.
- `shell: ShellState` — `surfaces` (was `shell_surfaces`), `order`
  (`shell_order`), `keyboard` (`shell_keyboard`), `pending_properties`
  (`pending_shell_properties`), `pending` (`shell_pending`), `sync_pending`
  (`shell_sync_pending`), `settings_tile`, `store_tile`.
- `popups: PopupState` — `surfaces` (was `popups`), `tree` (`popup_tree`),
  `hosted`, `installed_hosted`, `shadow_texture` (`popup_shadow_texture`),
  `shadow_geometry` (`popup_shadow_geometry`).
- `session: SessionState` — `account`, `user_state_account`, `session_state`,
  `accounts_absent`, `last_input`, `idle_lock_sent`, `close_apps`,
  `close_app_runs`.
- `lifecycle: LifecycleState` — `window_ids`, `observers`,
  `published_fingerprint`, `toplevel_counts`, `toplevel_owner`,
  `pending_initial_state`, `pending_open`, `content_presented`,
  `pending_closes`, `close_replies`, `pending_shutdown`.

### Phase 3: Task ownership (`src/scope.rs`, DEBT14)

Mirrors `winit_fuchsia_runtime/src/scope.rs`:

- `main()` creates one root `fasync::Scope::new_with_name("camellia_wm")` and
  calls `scope::install(&root)`. The root lives for the duration of `main()`.
- Named child scopes detached into `root`:
  - `services` — `ServiceFs` and per-connection FIDL servers (`main.rs`: 6
    sites; `window_service.rs`: 4 sites).
  - `feeds` — long-lived watches (`watch_account`, `watch_font_set`,
    `watch_layout`, `settings.rs` ×2, `curtain::start_idle_tick`,
    `screen_power::serve`).
  - `input` — `listeners.rs` (flatland events, keyboard listener, focus chain)
    and `pointer.rs` (mouse pump, touch pump).
  - `jobs` — bounded one-shot FIDL calls and ticks (`keyboard.rs` ×2,
    `request_focus` ×3, `curtain::request_lock`,
    `privileged::destroy_privileged_child`, `close_apps` tick, shell relaunch
    timers when no surface exists).
  - `windows` — parent of per-window child scopes (`ChildView::scope`). Owns
    `watch_tile`, `run_tile_controller_request_stream`, open/close/default-tile
    deadlines, and `make_tile_release_fence`. Dropping `ChildView` in
    `remove_tile` cancels all of them.
  - `popups` — parent of per-popup child scopes (`PopupSurface::scope`). Owns
    `serve_popup`, `watch_popup`, and the content-presented deadline. Dropping
    `PopupSurface` cancels all of them.
  - `shell` — parent of per-shell-surface child scopes (`ShellSurface::scope`).
    Owns `watch_shell_surface` and `arm_autohide_timer`. Dropping `ShellSurface`
    on death or account switch cancels them; relaunch timers live on a
    `shell_relaunch` child or `jobs` (since `ShellSurface` is dropped while
    waiting to relaunch).
  - `drag` — parent of per-drag child scopes (`ActiveDrag::scope`). Owns
    `arm_drop_deadline` and `send_drag_call`. Ending or cancelling a drag drops
    `ActiveDrag`, immediately cancelling in-flight `DragTarget` calls and the
    drop timer.

---

## 3. Protocols

No FIDL protocol or manifest changes.

---

## 4. Performance

- Phases 1 and 2 are compile-time structural refactors with zero runtime cost.
- Phase 3 (`fasync::Scope::spawn_local`) has the same cost as
  `fasync::Task::local(...).detach()` (verified in F0 §5) and *reduces* wasted
  work by cancelling timers and FIDL calls when a window, popup, shell surface,
  or drag ends early.

---

## 5. Security

No capability routing changes. Cancelling per-entity tasks on teardown tightens
resource hygiene (e.g. a closed client's `Popup` or `ViewController` stream
cannot linger past its surface's removal).

---

## 6. Test plan

- **Per commit:** `fx build //src/camellia/camellia_wm:tests`,
  `fx test camellia_wm_tests`, and `python3 src/camellia/tools/format.py --check`.
- **Phase 3 unit tests:** verify `scope::new_window` / `new_popup` /
  `new_shell` / `new_drag` cancel spawned local tasks when dropped, and confirm
  zero `Task::...detach()` calls remain in `camellia_wm/src/`.
- **End-to-end verification on FEMU:** bare `fx build`, restart emulator, run
  `python3 src/camellia/testing/run_all.py` (host + build + unit + T4 hermetic
  e2e + T3 goldens).

---

## 7. Close-out (2026-11-28)

### What was built

- **Phase 1 (DEBT5 pure moves):** Split `camellia_wm/src/wm.rs` from 5,048
  lines down to ~950 lines by extracting 7 cohesive modules:
  - `src/messages.rs` (~625 L): `MessageInternal`, `kind()`, `is_dirtying()`.
  - `src/bootstrap.rs` (~700 L): `new`, `create_wm`, `compensate_device_pixel_ratio`, `watch_layout`.
  - `src/reconfig.rs` (~410 L): `apply_config_text`, `apply_theme`, `reapply_config`, keyboard-layout persistence/switching.
  - `src/pointer_input.rs` (~1,100 L): `handle_mouse_sample`, `on_pointer_button`, `on_pointer_move`, grab/swap/restore drags, snap zones, injection.
  - `src/present.rs` (~290 L): `queue_present`, `apply_present_decision`, `build_frame`, resampled cursor/drag, liveness, chips.
  - `src/focus.rs` (~285 L): `CycleSession`, MRU sync, `focus_and_raise`, `focus_cycle`, `end_cycle`, Scenic root-focus invariant.
  - `src/window_ops.rs` (~980 L): metadata extraction, `SavedWindowState`, tiling toggle, workspaces, window verbs, observer snapshots.
- **Phase 2 (DEBT5 struct grouping):** Grouped `CamelliaWm`'s ~125 flat fields
  into 11 domain sub-structs (`BackdropState`, `VisualsState`, `PointerState`,
  `DragState`, `KeyboardState`, `FocusState`, `MotionState`, `ShellState`,
  `PopupState`, `SessionState`, `LifecycleState`).
- **Phase 3 (DEBT14 for `camellia_wm`):** Added `src/scope.rs` (mirroring
  `winit_fuchsia_runtime/src/scope.rs`) with a root `fasync::Scope` owned by
  `main()`, named child scopes (`services`, `feeds`, `input`, `jobs`, `windows`,
  `popups`, `shell`, `drag`), and per-entity child scopes on `ChildView`,
  `PopupSurface`, `ShellSurface`, and `ActiveDrag`. All 42 `Task::...detach()`
  sites in `camellia_wm` were migrated; `grep '\.detach(' camellia_wm/src/`
  now matches only Flatland `frame.detach` and `scope.rs`'s child-into-root
  `scope.detach()`. Added `scope::tests::dropping_entity_scope_cancels_pending_local_task`.
- Updated `documentation/tech_debt.md`: moved DEBT5 to Done and updated DEBT14
  (82 → 40 remaining across `//src/camellia`).

### Verification

- **Formatting:** `tools/format.py --check` — `707/707 files formatted`.
- **Build:** Full `fx build` (with clippy) — 0 errors, 0 new warnings.
- **Tests (`run_all.py` on FEMU):**
  - `host`: PASS (47 + 14 + 6 + 5 host tests, 707/707 formatted)
  - `build`: PASS (running WM matches build)
  - `unit`: PASS (63/63 packages, including `camellia_wm_tests` and hermetic T4 `camellia_e2e_tests`)
  - `golden`: all scenarios passed on the main run except `workspace_indicator` (step 7 hover popup timeout); isolated re-run `golden_test.py --reset workspace_indicator` passed (`19 step(s), no crops`).

---

## 8. Post-refactor audit fixes

Following the DEBT5 + DEBT14 commit (`981a342e`), an audit of `camellia_wm`
identified the following concrete bugs, DoS vectors, and responsiveness/hygiene
issues to fix in a follow-up commit:

1. **`dnd.drag_targets` leak and unbounded growth (`drag_session.rs`, `lifecycle.rs`).**
   `RegisterDragTarget` inserted into `self.dnd.drag_targets` but `forget_view`
   never removed it, leaking one `DragTargetProxy` per closed window and allowing
   unprivileged clients to grow the map without bound. **Fix:** remove `koid` in
   `forget_view` and cap unresolved entries at `view_registry::MAX_UNRESOLVED` (64).
2. **`watch_layout` live display resize (`bootstrap.rs`, `messages.rs`, `dispatch.rs`).**
   `ParentViewportWatcher.GetLayout` updates were logged and discarded. **Fix:**
   emit `MessageInternal::ParentLayoutChanged(layout)` to update `layout_info`,
   re-apply DPR compensation, update `interposer.set_viewport`, and re-run
   `layout_tiles()` + `queue_present()`.
3. **Unbounded `kbd.client_listeners` (`dispatch.rs`).**
   Unprivileged `Keyboard.AddListener` calls with non-WM `ViewRef`s could grow
   `client_listeners` without bound. **Fix:** cap unresolved entries at
   `view_registry::MAX_UNRESOLVED` (64), evicting an unresolved entry when full.
4. **Client backpressure and input priority (`main.rs`, `window_service.rs`).**
   Untrusted `WindowSelf`, `WindowGeometryRegistry`, and `Keyboard` connections
   pushed into the same unbounded MPSC channel as Scenic/input pumps. **Fix:**
   give untrusted client FIDL servers a bounded `mpsc::channel(256)` (`client_sender`)
   and drain `internal_receiver` ahead of `client_receiver` via `select_biased!`
   in `main()`.
5. **`.expect(...)` panics on `internal_sender.unbounded_send` (`main.rs`).**
   Six `.expect(...)` calls in `GraphicalPresenter`, `ViewController`, and
   `fuchsia.session.window.Manager` handlers could panic during teardown/H7
   restart. **Fix:** log and return cleanly on send failure.
6. **Synchronous Fxfs write on compositor thread (`reconfig.rs`).**
   `persist_layout` called `std::fs::write` synchronously on the main loop.
   **Fix:** write atomically (temp file + rename) on a background thread.
7. **Non-blocking shell teardown where safe (`shell.rs`).**
   Keep synchronous destroy-before-create in `relaunch_shell_surfaces` (to avoid
   `InstanceAlreadyExists` on same-name relaunch), while offloading one-way
   teardown in `sync_shell_surfaces` when a surface is removed permanently.
8. **Maintainability and zero warnings (`bootstrap.rs`, `window_service.rs`).**
   Extract `init_shared_textures` from `create_wm` and replace the deprecated
   `rx.try_next()` in `window_service.rs` with `rx.try_recv()`.

### Verification (audit follow-up)

- `tools/format.py --check`: `715/715 files formatted`.
- Full `fx build`: **0 errors, 0 warnings** in `camellia_wm`.
- `run_all.py --only host,build,unit` on FEMU: **GREEN** (`host` 72 tests,
  `build` matched, `unit` 63/63 packages including `camellia_wm_tests` and
  hermetic T4 `camellia_e2e_tests`).
- Targeted T3 goldens on FEMU: `floating_ssd`, `floating_csd`, `wm_restart`,
  `logout`, `csd_header_drag`, `launcher_keyboard`, and `workspace_indicator`
  all passed.



