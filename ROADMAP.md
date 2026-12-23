# Camellia — completed work

The index of every completed task: what it built, where it lives, and the
design doc that holds its full design, measurements and close-out. Open work
is in [ROADMAP_WM.md](ROADMAP_WM.md) (WM + shell),
[ROADMAP_LIBCOSMIC.md](ROADMAP_LIBCOSMIC.md) (client runtime, GPU,
internationalisation) and
[LIBCOSMIC_APPS_PLAN.md](LIBCOSMIC_APPS_PLAN.md) (porting upstream apps);
task IDs are shared across them. Architecture is in
[SHELL_ARCHITECTURE.md](SHELL_ARCHITECTURE.md) and [CLAUDE.md](CLAUDE.md).
Design documents are in `documentation/`.

## Epic A — Foundations (floating-first core)

| ID | What | Doc |
|---|---|---|
| A1 | Deferred interactive resize: the viewport is pinned to its start size and scaled during a drag, real size committed on release (no per-move realloc). | a1_interactive_resize |
| A2 | Floating-first placement, cascade, clamp to work area; `Mod+Space` global BSP tiling toggle that restores floating rects. | a2_floating_first |
| A3 / A3.5 | Preferred geometry via `WindowGeometryRegistry`; persisted window rects (per account since U6, `/user_state/window_states.json`) override it. | a3_preferred_geometry |
| A4 | The window manager's configuration model (served by `camellia.settings` since G3). | a4_toml_config |
| A5 / A5b | Lifecycle robustness: `ChildViewWatcher.GetStatus` is **pumped** so a dead client never leaves a ghost frame; an empty desktop lays out and presents once at bring-up. | a5_window_lifecycle_robustness |
| A6 | Window-state machine (`layout/states.rs`): normal/minimized/maximized/fullscreen/snapped(edge, fraction) with exact restore rects; `Mod+Up/Down/Left/Right/F/M`, drag-to-edge snap with preview, drag-off-maximized restore (after `drag_slop_px`), double-click title toggles maximize (`render/clicks.rs`). | a6_window_state_model |
| A7 | Stacking bands `Layer { Background, Bottom, App, Top, Overlay }` with band-scoped raise (`layout/stacking.rs`). | a7_stacking_and_raise |
| A8 | Multi-window (per-window `WindowRuntime`), close arbitration (`WatchCloseRequested`/`CancelClose`, refusal inferred client-side), the **popup view class** (`layout/popup.rs`), the FIDL-to-iced bridge (E2a), the applet host (F1), pointer input to applets (`applet_input.rs`), applet popups via `RegisterHostedSurface`; tokio as iced's executor. Closing fades need `Popup.Dismiss`/`DismissSelf` + an exit barrier. | a8_multi_window_popups_applets |
| A9 | `WorkspaceSet` of N workspaces; `Mod+1..N`, `Mod+Shift+N` moves the window and follows it. | a9_workspaces_model |
| A10 | Client liveness invariants + Inspect slice: `PoolAccounting`, `PresentLoopModel` tests, soak driver (`camellia_liveness_soak`). | a10_liveness_and_b7_inspect_slice |
| A11 | IME spike: text entry through the input3 interposer is sound; defect (apps never told of focus) fixed by `WatchFocused`. | a11_ime_text_manager_spike |
| A12 | Keyboard layouts: WM-side `key_meaning` translation through 25 xkb-generated layouts with compose; `Ctrl`/`Meta` stay Latin; `Mod+Shift+Space` cycles; panel slot + Settings editor. | a12_keyboard_layouts |
| A13 | MRU focus cycling (`Mod+Tab`, FEMU `Mod+A`); commits on the next action, not on Mod release; directional focus stays tiling-only by decision. | a13_focus_navigation |
| A14 | Swap tiled windows by dragging a header (third offset channel on the frame; no layout or raster during the drag; both WM-band and `StartMove` entry points). | a14_tiling_swap_drag |
| A15 | The WM never hands Scenic focus to a child; focus reaches clients only via `WatchFocused`. | — |
| A17 | One per-koid `view_registry` replacing per-fact pending maps; `forget_view` is the single removal point. | a17_view_registry |
| A18 | Observer snapshots published only when a fingerprint of their inputs changes. | a18_observer_snapshot_skip |
| A19 | Window-state persistence on a writer thread, debounced, fsync + rename. | a19_window_state_persistence |
| A20 / A20a / A20b | Hygiene; clock applet redesign (formats, calendar popup, local time via `fuchsia.intl`, minute-boundary wakeups); non-zero WM exit on fatal error. | a20a_clock_applet, a20b_wm_exit_status |
| A21 | `wm.rs` split by pure moves into `config.rs`, `inspect.rs`, `lifecycle.rs`, `animation.rs`, `dispatch.rs`. | a20b_wm_exit_status §3 |

## Epic B — Rendering engine and efficiency

WM side:

| ID | What | Doc |
|---|---|---|
| B1-B5 | Chrome engine: triple-buffered surfaces with release fences (B1), damage-bounded copies (B2), per-window chrome tiles (B3), the credit-gated coalescing present scheduler with a one-present-per-frame gate (B4), transform-only move/hide (B5). | b1_b5_chrome_render_engine, b3_b5_per_window_chrome_tiles, b4_present_scheduler_closeout |
| B6 | Two-level title cache (`render/title_cache.rs` over `SwashCache`); hit path allocates nothing. | b6_wm_glyph_cache |
| B7 | WM Inspect tree + `camellia` trace category; `FrameTimeline`, histograms (`render/metrics.rs`). | b7_wm_instrumentation |
| B8 | Golden screenshot harness (`testing/golden/`, stdlib-only python, own PNG codec, three-tier comparator, settles by comparing frames). | b8_golden_screenshots |
| B12a | Parked windows detached from the scene graph (`render/parking.rs`, `detach_parked`); windows awaiting first layout stay attached. | b12a_parked_window_detach |
| B23a | WM present-liveness watchdog (`render/watchdog.rs`), report-only. | b23a_wm_liveness_watchdog |
| B33 | Snap preview as a filled rect; the display-sized shared chrome surface retired (~33 MB at 1080p). | b33_snap_preview_filled_rect |

Client side (`winit_fuchsia_runtime` unless noted):

| ID | What | Doc |
|---|---|---|
| B9 | Zero-copy rendering into sysmem VMOs. | b9_direct_vmo_rendering |
| B10, B10.2, B10.4-6 | Present pipeline: buffer-starvation deadlock fixed, triple buffering, vsync pacing, idle to 0 fps, single-copy fallback, `surface_needs_present`, render one frame ahead of credits, initial `SurfaceResized`. | b10_present_pipeline_deadlock |
| B10.1 | Render width derived from the sysmem stride: zero-copy at every width (fork edit in iced's tiny-skia compositor). | b10_1_b11_render_size_seam, b10_1_stride_zero_copy |
| B11 | Grow-only buffer envelope; fits-resize costs no allocation and no Flatland calls; debounced trim; WM `live_resize`. | b11_resize_envelope |
| B12b | Client visibility parking + sysmem release (`visibility.rs`); `ReleaseImage` now called. | b12b_client_parking |
| B14 | Cache coherency policy crate `camellia_coherency` (clean only on ARM + RAM domain); VIM3 acceptance open. | b14_cache_coherency |
| B16a / B23b | Redraw ledger discharged at present (`RedrawLedger`, `FrameDropped`); client liveness watchdog. | b16a_edge_preserving_redraw, b23b_client_liveness_watchdog |
| B16c | Render only with a free buffer; stale-size frames presented stretched. | b16c_stale_frame_presentation |
| B17 | Buffer age + damage-bounded raster and copy (`damage.rs`; fork edit to call `present_with_damage`). | b17_buffer_age_damage |
| B25 | Held keys follow focus changes (WM `key_forward.rs` CANCEL/SYNC ledger; client `keys.rs`). | b25_held_key_focus_change |
| B26 | Present-path fixes: no release fence over shown content, typed `PresentedFrame`, one inject path. | b26_present_path_correctness |
| B27 | Per-window fault isolation; no lock held across surface rebuild `.await`. | b27_runtime_fault_isolation |
| B28 | Blocking 33 ms buffer acquire (backpressure); pool stays at three. | b28_blocking_buffer_acquire |
| B29 | Render pointer lifetime: mapping `Arc` travels with the pointer (`keep_alive`). | b29_render_pointer_lifetime |
| B30 | Per-window Inspect nodes `root/windows/<koid>/`. | b30_per_window_inspect |
| B31 | Hygiene sweep (autosize rounding, renames). | b31_hygiene_sweep |
| B32 | `iced_fuchsia`: stride-correct zero-copy, image release, focus via `WatchFocused`, vsync pacing. | b32_iced_fuchsia_fixes |
| B34 | Test puppet — see T5. | |
| B35 | `cosmic::dialog::file_chooser` on Fuchsia: the libcosmic half of Open With (S2: `dbus_activation` without zbus) and the dialog (S3.5: a transport-free back end, answered through the runtime's `chooser.rs` by the system picker); cosmic-files' own dialog as a client (S3.6). Libcosmic's unmodified `open-dialog` example opens a file. | s2_open_with, s3_file_chooser |
| B36 | The clipboard: `camellia_clipboard` (a static session child) holds MIME-typed items in VMOs for the view that has the keyboard, told by the WM's new `FocusObserver`; one answer (`Curtain::keyboard_owner`) now routes keys too. Emptied whenever the session is not active; everything refused while focus or session state is unknown; hostile VMOs (pager-backed, copy-on-write, lying sizes) refused unread; no content in logs or Inspect. Apps unchanged: `window_clipboard`'s new Fuchsia platform calls a backend the runtime installs, synchronously from the focused window. Found: FIDL itself refuses a non-event-pair `ViewRef`. | b36_clipboard |

Parked/rejected client items (B10.3, B15, B20, B21, B22) are listed with
reasons in ROADMAP_LIBCOSMIC.md.

## Epic C — Window chrome

| ID | What | Doc |
|---|---|---|
| C0 | Colour and blend-space policy (premultiply once; BGRA channel order; `SetSolidFill` is linear). | c0_color_blend_policy |
| C1 / C1b | Titlebar text via cosmic-text (middle ellipsis, bold centred); live titles via `WindowSelf.SetTitle` (libcosmic `set_header_title` flows through). | c1_titlebar_text, c1b_live_window_titles |
| C2 | Rounded corners (alpha mask, `corners::rounding_for`; only fullscreen square) + libcosmic-matched window controls (`control_layout` drives draw, hit-test and title width). | c2_rounded_corners |
| C3 | Drop shadows: one pre-blurred texture, nine-sliced per window; three box-blur passes. | c3_drop_shadows |
| C4 | No translucency: focus is signalled by ring colour, never opacity. | c4_translucency |
| C5 / C5a | Accent ring drawn inward, two slice sets per window, focus = two `SetOpacity`; per-window frame transform. | c5_accent_border_ring, c5a_window_frame_transform |
| C6 / C6a / C6b / C6c | CSD detection (`SetDecorations` / annotation), no WM title for CSD, CSD fills its cell, `DecorationMode::None` for fullscreen; moving/resizing CSD windows via `StartMove`/`StartResize` validated against the WM's press latch; `Mod`+drag and `Mod+G` grab mode; CSD minimize/maximize via `RequestState` + `WatchState`. | c6_csd_detection, c6a_moving_csd_windows, c6c_csd_window_controls |
| C7 | Hover classification (`render/hover.rs`, the single hit truth), cursor shapes, grab margin. | c7_resize_affordances |
| C8 | Control hover chip (shared texture, theme colour). | c8_control_hover_highlight |
| C9 | Client corner agreement: libcosmic windows round themselves, square only when `WatchState` says fullscreen. | c9_client_corner_agreement |
| C10 | Theme spec sheet (generated, checked against its doc) and theme lint over every bundled theme at 1.0-2.0: SSD/CSD geometry, WCAG contrast, ring distinguishability, fallback agreement; a ratchet of 9 known failures owned by C11/C13; WM fallback colours now camellia-dark's. | c10_theme_spec_and_lint |
| C13 | Per-mode theme extension: desktop colour and shadow for each mode (light desktop `#c8c6c3`), pre-C13 stores migrated (the old default slate reads as unchosen); `prefer_dark` on `SetShadow` / `SetDesktopBackground`; WM Inspect `theme/`; harness `theme` step and T3 `theme_per_mode`. | c13_per_mode_extension |
| C14 | Shell surfaces follow the theme: `background: "theme"` (no hex in the shipped entries); the transparent panel's backdrop is raised only as far as its text needs for 4.5:1 over the active wallpaper's measured top strip (`panel_strip` in the index, measured by `camellia_bg_tests`); WM Inspect `theme/panel_backdrop_*`; T3 `panel_readable_*`. | c14_shell_follows_theme |
| C11 | camellia-dark / -light retuned to macOS neutrals with Curvy's greens (`#4FBF97` / `#08906C`), 1 px accent ring and divider hairline, pill controls, 10 px corners, large soft shadows, Curvy default wallpapers; libcosmic draws no window border on Fuchsia (the WM owns the edge, SSD/CSD headers identical); `unfocused_text` and `control_spacing` in `Chrome`; control pitch rounded once. | c11_camellia_retune |
| C17 | Translucent popups: `popup.opacity` (linear, 0.92) on every popup's and the launcher's client viewport, under the WM's fade so the shadow keeps its strength; C3's caster-subtracted shadow already leaves nothing under the shape; C10 `C-popup` rule (worst backdrop, 4.5:1); popup goldens re-blessed. | c17_translucent_popups |
| C12 | Scale-matrix goldens: the Camellia themes at 1.0 / 1.35 / 2.0, crops anchored to a window or the display in scaled design units (`matrix.toml`, `golden_test.py --matrix`), opt-in `run_all.py --only matrix`; 252 comparisons `worst=0` over three runs. | c12_scale_matrix_goldens |
| C19 | Stronger chrome defaults: shadows 0.80 / 0.55 in both modes; a 2 px focus ring (`active_hint` 2, gutter with it); the operator's SSD bar 43 and `grab_margin` 7 made official (CSD band 9 follows); C10 `G-bar` a deliberate ratchet entry. | c19_defaults_round_2 |
| C20 | The panel's legibility opacity becomes the setting: `panel.opacity` `"auto"` or a pin honoured even below the floor; the provider publishes `Chrome.panel_auto_opacity` (C14's math moved to `camellia_wallpapers`); Settings `AutoF32` slider with an Auto button; T3 `panel_opacity_pinned`. | c19_defaults_round_2 |
| C21 | Rounded display corners: 12 design px, black, one inverted-C2-mask atlas in four images as the last `top`-band entry (over the panel, under fullscreen); `display.corner_radius` in Settings; matrix display crops. | c19_defaults_round_2 |
| C22 | The dock's hover label wears the popup surface (theme base, divider, `radius_m`, under `popup.opacity`), like notifications and menus. | c19_defaults_round_2 |
| C23 | Multi-window corners: the fixture's full-window `Container::Background` (`radius_s`, tighter than the window) poked past the WM's arc; removed; T3 `multi_window_corners`. | c19_defaults_round_2 |
| C24 | Interface weight: IBM Plex Sans Medium (500) by default (`camellia_fonts::DEFAULT_INTERFACE_WEIGHT`); libcosmic fork `font::regular_weight()` so button labels follow the interface weight instead of a hard-coded 400; `camellia.fonts.FamilyGroup.weights` and a Settings weight picker offering only weights the family has. | c24_interface_weight |
| C18 | Shadows, corners and text: two C3 nine-slice bugs fixed (bottom corners now absorb the offset, so no bare strip outside a window's bottom arc; corners reach `radius + margin` inward, so every seam is where the blur has converged, pinned by a composed-shadow continuity test); SSD windows' ring square at the bottom (their content is); shadows 40 px / 12 px down (light 0.65/0.40, dark 0.75/0.50), cap raised to 96; light-mode text 90% black via `ModeExtension.text`; hint 3% in both modes; matrix re-blessed. | c18_shadow_corners_text |
| C16 | Calculated wallpaper hint: each wallpaper's chroma-weighted OKLab colour measured into the index; the theme's surfaces take its hue (lightness kept, so contrast cannot move) at 3% (light 4% until C18), on by default, only with a wallpaper layer; `Hint` per mode (toggle, strength, override) in Settings, `settings-ctl` and FIDL; C10 lint at full strength; T3 `wallpaper_hint`. Operator verdict: adequate, phase C not needed. | c16_wallpaper_hint |

## Epic D — Motion

| ID | What | Doc |
|---|---|---|
| D1 | Tween engine (`render/animate.rs`, `lilt`), `Timestamp(i64 ns)` clock, `build_frame` at present time. | d1_animation_framework |
| D2, D2b-D2d, D4 | Open/close/minimize/restore, maximize/snap (state commits first, tween runs backwards), tiling toggle, sharp shrink (viewport pinned to *before* size), focus crossfade via `focus_levels`. | d2_d4_window_transitions |
| D2e | Animated tiling swap with relative raise. | d2e_tiling_swap |
| D3 / D3a / D3b | Resize smoothing = A1 + D7; sliced title bar (no raster on resize); chrome drawn true through geometry transitions. | d3a_sliced_title_bar, d3b_true_chrome_transitions |
| D5 | Workspace swipe. | d5_workspace_transitions |
| D6 | Reduced motion: `duration_scale = 0` completes tweens. | d6_reduced_motion |
| D7 | Pointer resampling at presentation time (`render/resample.rs`); removed per-event raster. | d7_pointer_resampling |

## Epic E — Shell surfaces

Complete.

| ID | What | Doc |
|---|---|---|
| E0 / E0a | `camellia.window` (`WindowManager`, `WindowSelf`, geometry registry), `camellia_shell_probe`; E0a (CSD window stuck unfocused) fixed by starting pumps after the winit window exists. | e0_camellia_window_fidl |
| E1 | Shell-surface embedding: the `#shell` collection, anchors, struts, relaunch backoff, layer-shell z rule with fullscreen above `top`. | e1_shell_surface_embedding |
| E2 / E2a | `camellia_panel`; the fasync-worker/tokio bridge and `SurfaceRole`. | e2_camellia_panel, a8 §19 |
| E3 | `camellia_dock`: content-sized pill, WM-owned auto-hide (`layout/autohide.rs`), `SetShellSize`. | e3_camellia_dock |
| E4 | `camellia_launcher` (toggleable overlay, shell keyboard grab) + the app library (`camellia.settings.Library`, `camellia_apps`). | e4_camellia_launcher |
| E5 | `camellia.notifications`, the store daemon, applet with sticky-popup toasts, `notify-ctl`. | e5_notifications |
| E6 | Shell surfaces set their own properties (`WindowSelf.SetShellProperties`, by their own `ViewRef`): anchor, layer, margin, exclusive zone, keyboard (`none` / `on_demand` / `exclusive`), pointer (`normal` / `none`), visibility -- within what the machine's entry grants (`grants`: overlay, keyboard level, max zone, pointer-through; a starting value is itself a grant; zones capped at 25% of the display). Click-through and the keyboard grab are properties now, defaulting to today's rules. Fixture: `camellia_shell_stub`'s E6 manifests. | e6_shell_surface_properties |

## Epic F — Applets

Complete but F4b's finishing on the NUC (ROADMAP_WM.md).

| ID | What | Doc |
|---|---|---|
| F0 | Applet groundwork: each first-party applet a static child of the panel with exactly its own offers (the clock reads no notifications); the bar's applets per account from `panel.applets` (start / center / end, by name; a setting never names a component); the panel starts, stops and relaunches each (`Controller`, `camellia_relaunch`, shared with the WM), and publishes them in Inspect; DEBT14 done for `winit_fuchsia_runtime` (`scope.rs`). Found: a subscription that returned `Pending` with no waker. | f0_applet_groundwork |
| F1 | Applet host in the panel (`applets` collection, child viewports, one-hop re-injection, hosted-surface popups). Applets are ordinary libcosmic apps. (F0 replaced the collection with static children; F8 added installed apps' applets in the user layer.) | a8 §7, §20, §24-25 |
| F2 | `camellia_clock_applet` — the template for new applets. | a20a_clock_applet |
| F3 | Power: the panel's power applet (a drawn battery glyph from battery_manager, or the mains plug on a machine without one; the x64 board's fake battery driver, which bound on FEMU and the NUC, removed from the board); the power button asks (the accounts daemon takes critical-services' button, `Session.WatchPowerButton` to the panel's Shut Down confirmation or the greeter's); the screen off after `power.screen_off_minutes` (10; the WM's fill and Scenic's `DisplayPower`; the waking input swallowed); `power-ctl` and the harness's `power` step simulate a battery. | f3_power |
| F3b | The power key: x64 Fuchsia has had no ACPI power button driver since December 2023, so a keyboard's `fuchsia.input.Key.POWER` is the button; the WM swallows it and hands each press to the accounts daemon (`camellia.accounts.PowerKey`, the WM's alone), which publishes it on `Session.WatchPowerButton` like the platform's; golden `power_key` (wm-ctl's `key Power`). The H0d appliance's route for the host's power key. | f3_power |
| F4a / F4b skeleton | Network: the panel's network applet (`camellia_network` + `camellia_network_applet`): wired or Wi-Fi, online / limited / offline by the platform's reachability (ping or its HTTP probe), a popup of each interface and its addresses; F4b's Wi-Fi section (toggle, scan, connect, forget) over `fuchsia.wlan.policy`, shown only with a Wi-Fi interface, the controller taken per action. Found: `ClientListener` is not offered to sessions (state comes with each scan); FEMU answers no ping. | f4_network_applet |
| F5 | Volume: setui owns it (Audio enabled through `//local`'s `platform.setui`); `camellia_volume` (one level for every stream, 5% steps, an ordered coalescing writer, `Echo` against stale reports); the audio applet (icon, wheel, popup with slider, mute and the output's name, read-only); `camellia_osd`, E6's first client (centred overlay card, instant on, 1 s hold, a notification's 150 ms fade from the entry's new `show_fade_ms` / `hide_fade_ms`); `wm-ctl input 'media ...'`; applets get the wheel. Found: libcosmic's `mouse_area` published `on_scroll` twice (fixed in the fork); every wheel event reaches the WM twice on FEMU (open, doc §9.2). | f5_audio_volume_osd |
| F6 | The workspace indicator: one numbered rectangle per workspace in the panel (accent fill: current; tint: has a visible window; dimmed: empty; minimized windows do not count), a click switches, the wheel steps, a hover labels it with its window count. The app list is not required (the dock is it). Found: a press in the fork's `mouse_area` deafens a surrounding one, so the hover and the wheel come from the window's own pointer events. | f6_workspace_indicator |
| F7 | Power and session actions: `Session.Shutdown` (the accounts daemon, the session's only `statecontrol.Admin` holder, ends the session first); the menu's Restart... / Shut Down... (confirmed), Lock Screen, Log Out, "Some apps did not close"; the greeter's Restart / Shut Down; the store's update restart through the same verb. FEMU QA passed, the UEFI update restart deferred (doc §10); with it, the greeter's Continue enabled only for a complete form. | f7_power_session_actions |
| F8 | Third-party applets: an app may declare an applet in `app.ron`, behind the `panel.applet` permission (installing is consent; granting places it: an unplaced applet comes first in the right group, before the keyboard layout). It runs in the user layer's new `#applets`, created by the app host (`Launcher.EmbedApplet`, an `AppletController` whose channel is its lifetime) with its app's grants, and the panel embeds its view. One 10 s deadline covers any applet's view and first frame; a crash or hang relaunches with F0's backoff. The opt-in `--only repository` harness mode serves a throwaway test repository for Store installs. Placement: content-sized slots and 4 px apart, about 16 px between icons, macOS-style, and the bell always last. | f8_third_party_applets |
| F9 | Settings > Dock & Panel > Panel applets: each applet of the bar (the panel's own and installed apps') with a switch and, while on, move up / down within its group; the bell pinned last. One new key, `panel.applets.off`, keeps an installed app's applet off (one no group names is otherwise shown); the page reset restores the packaged layout. | f9_applets_page |

## Epic G — Platform polish and scale

| ID | What | Doc |
|---|---|---|
| G1 / G1a | HiDPI scale (`scale.factor`, multiplied once; DPR compensated; `WatchScale`; `content_mode`); logical-size conversion fixed. | g1_hidpi_scaling |
| G3 | `camellia_settings`: `Config` + `Theme` by hanging get, `ThemeManager`, `settings-ctl`; `camellia.toml` deleted (closes H8). | g3_settings_and_theming |
| G3a | **The theme feed is the only one**: libcosmic's cosmic-config feeds (theme, mode, toolkit) are off while the runtime's is installed -- live once an app sets `XDG_CONFIG_HOME`, they put COSMIC's stock dark over the served theme (the Text Editor launched dark in light mode); a late first theme is kept and applies; the editor's syntax theme follows a switch. | g3a_theme_feed |
| G4 / G4a | WM-composited cursor, infinite hit region, pointerinjector re-injection, universal click-to-raise; cursor placed at presentation time. | g4_wm_cursor |
| G4b | App cursor shapes (`WindowSelf.SetCursor`, Wayland's 36 shapes plus hidden) drawn from GNOME's Adwaita SVGs with resvg, animated spinners, drag cursors; hide while typing and pointer size as settings; shell surfaces show the arrow; resize bands mostly outside the window with a top edge and L corners. | g4b_app_cursor_shapes |
| G5 / G5b | Wallpaper layer `camellia_bg` (`fill` anchor, off-thread decode); per-mode wallpapers. | g5_k3_wallpaper, g5b_per_mode_wallpaper |
| G6 / G6a | `camellia_settings_app` in `#privileged` (P7c: its own `#settings`); typed theme patches; schema tested for bijection with `defaults.ron`; display names and extra themes. | g6_settings_app, g6a_display_names_and_themes |
| G7 | Settings edits: drafts commit on release, one ordered connection, write-behind persistence. | g7_settings_edit_storm |

## Platform services (Epics U, S, P)

| ID | What | Doc |
|---|---|---|
| U0 | Spike: the session reaches the data Fxfs container's `Volumes` (`//local` core shard + `session-manager-volumes.patch`). Per-user encrypted volumes are created, locked, remounted, read across a reboot and refused with a wrong key from the session. Crypt is a child component, because an in-process crypt deadlocks on its own volume's I/O. A dynamic user session receives the volume by dynamic offer and backs `#elements` storage with it, and that state survives logout. The initial release is password-only (fTPM is U3). Found: element launches are randomly named, so `/data` is fresh on every launch. | u0_encrypted_volumes_spike |
| P1a (step 1) | One identity per app: `org.camelliadesktop.<Name>` is the `apps.ron` id, the libcosmic `APP_ID`, the element's name (so `/data` is the app's on every launch) and the WM's `app_id`. The launcher and dock name and title their launches; titles never fall back to the element name. Step 2: `camellia_app_host` is the one launch path (`camellia.apps.Launcher`): it proposes to `element_manager` by app id, or brings a running app forward through the WM's `AppActivator` (switching workspace), coalescing launches of one id within Dt. Found: `element_manager` leaves a broken child after a launch whose URL does not resolve. | p1a_app_identity |
| P0 | Spike: software delivery. `camellia_store` pins installed and preinstalled apps (pkg-cache's upgradable packages), serves the app collections' resolver (pkg-cache's full resolver), installs and updates from a TUF repository through `store-ctl` (staging name, only changed blobs, offline after reboot, GC on uninstall), and is the update checker ("Restart to update"). The applications are cache packages under `camelliadesktop.org`. Found: only pkg-cache's full resolver reads the pins, and upstream gives it no repository access (`pkg-cache-full-resolver.patch`); FEMU takes an OTA only from a UEFI boot. | p0_software_delivery_spike |
| P1 | Every app package carries `data/app.ron` (an app store's listing, after AppStream: summary, description, release notes, developer, links, OARS rating, permissions with reasons, privacy label, lowest system) and its own `data/icon.svg`, via `camellia_app_package()`. The store reads them from the pinned version (`camellia.apps.PackagedApps`) and copies the icons (`app_icons`); settings composes the library from them and the system part of `apps.ron`; the launcher and dock draw each app's own icon. Nothing visible moved (the composed library equals the old one; goldens unchanged). | p1_app_metadata |
| P2 | The catalogue: `fuchsia-pkg://camelliadesktop.org/catalog`, built from the app packages (`make_catalog.py`: each app's pinned URL, listing and icon), signed like everything else. The store refreshes it at boot and on request, keeps the last good copy, lists what it offers against what is pinned (updates), installs by package name and takes the system release from it. Acceptance: a tampered catalogue blob is refused and the last good one kept. | p2_catalogue |
| P3 | The store per account: each account's library is the image's apps plus its own installed apps (pins and updates stay system-wide); `Installer` acts for the logged-in account; `camellia.apps.Catalog` browses (`Refresh`, `List`, `GetListing`). Uninstall stops the app and removes its folders through the app host and the files service (S0 §4.6: documents kept under the app's name, or deleted). "Sample" is the repository-only app. | p3_store_per_account |
| P3b | Hardening after review: one id, one package (an install claiming another package's id is refused; the listing keeps the image app); kept documents in `AppData/Uninstalled/<name>` (never an app's storage, deletable in Files); uninstall checks the account against the user layer it acts on, asks the app to close (`AppActivator.CloseApp`; a decline stops it), removes it through `element_manager`, and refuses launches meanwhile; `List` shows only the account's own; `AppDocuments` enum, `AppRemover`, one id validator. | p3b_store_hardening |
| P4 | Folded into other tasks: the launcher and dock already listed each account's apps with their own icons (P1, P3); Files' Open With icons went to P5, Settings > Apps to P7/P7b. | p5_store_app §1 |
| P5 | The Store app (`org.camelliadesktop.Store`, base): launched by the WM into `#privileged` (since P7c its own `#store`; `WindowManager.OpenStore`, verb `camellia:store`, and since then the system menu's Application Store), the only place `Catalog` reaches (P6b: with `StoreInstaller`, never `Installer`); Explore / Installed / Updates, an app page with the whole listing, install, open, update (one or all), uninstall asking to keep or delete the files, remove an image app's update, the system update; `Catalog.GetIcon` from icons kept with the last good catalogue; Files' Open With draws each app's own icon (P4 folded in). | p5_store_app |
| P6 | Automatic updates: the store checks on an armed timer (after boot, after a login, every 6 h, backing off offline), installs the logged-in account's app updates at strictly newer versions (applied on next launch; one notification) and starts a newer system release (by `fuchsia.buildinfo`; never a developer build); `Installer.CheckForUpdates`. Same-version rebuilds stay manual: taken automatically they downgraded a newer image's apps. | p6_updates |
| P6b | Review fixes: an update is a strictly newer version everywhere (the Store's Update all downgraded too); the Store gets `StoreInstaller` (catalogue installs, the offered system update) and never the URL-taking `Installer`, held to it by a manifest test; icons capped at 64 KiB and checked as SVG at publish, copy and draw; one worker owns a running system update; the check's decisions are a pure, tested `plan`. | p6b_store_review |
| P7 | Permissions and consent: an app reads Music, Pictures or Videos only if granted (`files.music`/`.pictures`/`.videos`, read-only), routed to that one app as a dynamic offer when the app host launches it, through a small generic patch to the platform `element_manager` (a reserved annotation becomes `CreateChildArgs.dynamic_offers`); the store decides per account (image apps keep what their image version declares, a Store install is consent, an update's new permission is not granted); the Store shows and asks before Install; Settings > Apps switches each permission; `ffx session add` grants nothing. Ends S0 §9's "every app reads all media". | p7_permissions |
| P7b | No ambient authority for apps (Paver, the update Installer, net.stack, Wlanix, Bluetooth and battery do not reach `#elements`); a `network` permission (sockets, name lookup, certificates; the privacy label must agree) and read-write media permissions (`files.<folder>.write`), all as dynamic offers; Settings > Apps lists every app with its details, file types and defaults (Make default), permission switches, Restart (new `AppRestarter`) and Uninstall / Remove update. | p7b_apps_and_grants |
| P7c | Review fixes: one collection per privileged app (`#settings`, `#store`), each offered only its protocols; each account's permission decisions on its own volume (`UserState.store`, in `logout_audit`); `camellia.apps.Apps` replaces `Permissions`, `RestartError`; the element_manager patch caps its annotation; routing tests parse manifests (`camellia_cml`); the store daemon split by responsibility; one worker-call helper; bundled apps' media shards held to their declarations; consent to the installed version. | p7c_review_fixes |
| S0 | Design: where a file is decides access. Shared Music, Pictures and Videos (read-only to apps, written by Files); each app a hidden `/data` and a visible `/documents` (Application Data), both per-app CF storage; Open With (a one-file document) the only grant; saving is the app's job, a document only makes temporary + rename work; an app's file dialog lists only what it can see. | s0_files_design |
| S1 | `camellia_files_service` holds the user root (`/data/users/default` until U2) and lays it out: `apps/`, `files/{Music,Pictures,Videos,AppData}`, `state/`. The session routes each app's hidden (`/data`) and visible (`/documents`) folders as CF storage keyed by its app id, and the media folders read-only; library apps include `user_files.shard.cml`. Found: an optional storage use is not served in the session, and opening it hangs; `documents` is required. | s1_files_service |
| S2 | Open With: `camellia.files` (`OpenWith`, `Document`, `DocumentHandler`). The files service gives one file as a document (a one-entry directory; opens go straight to Fxfs, temporaries go to `state/staging/`, a rename onto the name commits); the app host starts or brings forward the app and hands it over; the runtime mounts it and feeds libcosmic's own `Details::Open` (the fork's zbus-free `dbus_activation`, B35's activation half). Hello opens and saves through it; `files-ctl` drives it. Found: fdio resolves `..` on the client; iced's text editor inserts Ctrl+letter as text, so shortcuts must be editor bindings. | s2_open_with |
| S3.0 | libcosmic (and its inline iced) moved to **COSMIC Epoch 1.11.0** (`430f3d48`, iced `229186b5`), upgraded through the submodule + patch record: one conflict (accesskit pins, kept ours), Camellia's patch unchanged in size, `--verify-only` green, lock and `BUILD.gn` byte-identical. Found: upstream's default `Container::Transparent` no longer applies the component foreground, so plain-container text and symbolic icons are brighter (6 goldens, 18 matrix crops, re-blessed after review). Rule: bump by epoch, and pair a COSMIC app port by the fork's real base. | s3_0_cosmic_epoch_1_11 |
| S3.1 | **cosmic-files runs on Fuchsia** as the Files app (`camellia_files`, GPL-3.0): epoch-1.11.0 as submodule + fork + patch (304 lines, Camellia code in `src/fuchsia.rs`), built by GN from `//src/camellia`, its 74 new crates vendored and blessed (compio forks, empty Windows stubs, regex allowlist). Opens in Home; New Folder and copy/paste work through compio. Found: `dirs` 5 ignores XDG on Fuchsia (recents off, saved through cosmic-config); a hyphenated-crate alias needs `group_name`; compio's scoped-tls tags the package non-production (DEBT10). | s3_cosmic_files_spike, s3_file_chooser |
| S3.2 | **The Files app in the user layer** (was S5): Camellia's own `element_manager` config sends `camellia_files` to a new `#files_app` collection, the only one offered the whole of `files/` read/write; the app host finds apps in both collections; Files is in the launcher. Home shows Music, Pictures, Videos and Application Data, each app's folder under its library name and opened at its contents (Home › Application Data › Hello). Found: `url_to_collection` gives one app different offers with no new launcher; the harness's `--reset` must clear `files_app:` too. | s3_file_chooser |
| S3.2a | **App folders on disk are `AppData/<app id>`**: the files service serves the backing directories of the apps' storage and maps CF's `elements:<id>:0/data` onto `<id>`, so the layout is Camellia's, not one CF calls temporary; old folders move once at start. Found: CF reaches storage only through the backing directory, one fresh open per access, so owning the name costs no extra hop. | s3_file_chooser |
| S3.2b | **Application Data protected in Files**: app folders cannot be renamed, moved or deleted and nothing is added to Application Data itself, enforced where every file operation starts and shown greyed in the context menu and menu bar; inside an app's folder everything stays editable. Context menus work over `camellia.window` popups. | s3_file_chooser |
| S3.3 | **Dialogs in the window manager**: `WindowSelf.CreateTransient` (by the parent's `ViewRef`); a dialog opens centred and focused, stays above its window, minimizes, restores and changes workspace with it, closes with it, and is modal (a click on the window focuses the dialog and reaches nothing). The relation is pure model (`layout/transients.rs`); the runtime's `set_next_transient_parent` turns the next `window::open` into a dialog. Found: focus is set in eleven places in the model, so modality is one redirect at the end of each; a closing window leaves the relation at the start of its fade. | s3_file_chooser |
| S3.4 | **The system file chooser**: `camellia_file_chooser` (GPL), cosmic-files' own dialog drawn for any app over the folders the app hands over, as a modal dialog of its window, in the user layer; `camellia.files.FileChooser`; the runtime gains a windowless start, `serve::<P>()` and pre-made dialog tokens; the fork confines each dialog to its request's folders in `Tab::change_location`. Found: a transient is focused before its client draws; the WM could not close a window whose view had not resolved; a stale buffer size panicked tiny-skia (now `Outdated`); a window's `Closed` can precede the dialog's result. | s3_file_chooser |
| S3.5 | **File dialogs for apps**: libcosmic's `cosmic::dialog::file_chooser` works on Fuchsia (a transport-free back end in the fork; the runtime's `chooser.rs` sends the focused window, the app's own folders and a fresh connection, and turns picks into `file://` URLs); libcosmic's unmodified `open-dialog` example opens a file through the picker; the app's folder carries the app's launch name, answered by the WM with the dialog; window and dialog sizes are logical (G1) and the dialog is 720x480. Found: spawned windows ignored the UI scale; a late size grew a dialog off-centre; a dialog focused before its subscription ran drew unfocused. | s3_file_chooser |
| S3.6 | **cosmic-edit, and cosmic-files' dialog as a client**: the cosmic-files fork's second build (`fuchsia-client`) makes its in-process `Dialog` a client of the system picker; cosmic-edit is forked and runs as `camellia_edit` (Text Editor), opening from Music and saving into its folder through the picker; cosmic-text gains syntect (fancy-regex, no Oniguruma) and vi for every user at no measurable size; no clipboard yet (B36). Found: the cosmic-files fork's unit tests had never been built; the golden harness's step-kind test had not passed since H7. | s3_file_chooser |
| S4 | **File associations and Open With in Files**: apps declare `mime_types` in the app library; a file's type by extension, else by content (`camellia_mime`: magic bytes, then UTF-8 text); the user's default per type in their library overrides through a narrow `camellia.settings.AssociationsManager` (Files and settings-ctl only); cosmic-files' double-click, Open With dialog and details-pane default work through Open With; the Text Editor takes Open With documents and saves back. Found: apps without documents were offered; a double-click on an unknown type did nothing. | s4_file_associations |
| S6 | **Trash, Recents, drag-and-drop within an app**: the files service keeps the Trash on the user's volume outside `files/` (`camellia.files.Trash` and a read-only view, Files alone), Files' Trash moves, lists, restores and empties through it (before, the freedesktop backend reported success and moved nothing); Recents by location in each app's own storage (`recently-used-xbel` forked to honour `$XDG_DATA_HOME`; the Text Editor drops Open With documents); drag-and-drop inside one window made by `window_clipboard`'s Fuchsia platform from the window's pointer. Found: the toolkit's drop targets are not ordered outer first; Files waited up to 30 s (its polling watcher) to show a move; crates.io yanks forced `--no-min-publish-age`. Across apps followed as S6d; the share sheet stays open. | s6_trash_recents_dnd |
| S6d | **Drag-and-drop across apps**: the WM owns every drag from a real press (`WindowSelf.StartDrag`), draws the source's image or a type glyph, and calls the window under the pointer (`DragTarget`, served by the runtime); data crosses once through a drag slot in the clipboard, readable by the drop's view alone; files dropped on another app open there through Open With; a drag over its own window keeps its data in-process; libcosmic's text input drags on Fuchsia. Found: deciding a drop on the last answer refused drops the target takes; `wm-ctl drag` moved before its press settled; every activation (Open With, a second launch) un-snapped the app's window, because the runtime turned libcosmic's precautionary un-minimize into a request for NORMAL (now only for a minimized window). | s6d_cross_app_dnd |
| S6e | **Drops on the dock**: a file dragged onto an app's dock icon opens in that app, if it opens the type (Files' hint), the icon lit as on hover. The dock's icons are drop targets that name their app (`DragAcceptance.app_id`); the WM ends the drag as a drop on that app and Files calls Open With, as for a drop on the app's window. An auto-hidden dock reveals at its edge during a drag. | s6e_drops_on_the_dock |
| U1 | Design: a random volume master key wrapped (AES-256-GCM-SIV) in a passphrase slot (Argon2id, versioned, re-wrapped at login) and a recovery-key slot; the AEAD tag is the passphrase check. Admin and standard roles with no escrow, 12+ character passphrases with a blocklist, persisted throttling, `camellia.accounts` (`Greeter`, `Session`, `AccountManager`), threat model. | u1_accounts_design |
| U2 | `camellia_accounts`: the daemon of U1, the only holder of `Volumes`, one `fxfs-crypt` child per unlocked account (the daemon keeps no key while a session runs), `user_root` exposed while logged in; `accounts-ctl` drives it. Hermetic tests on a real Fxfs on a VMO block device; on FEMU two accounts each see only their own files, and a login costs ~0.55 s of Argon2id at 256 MiB. Found: the tree's `zeroize` is a no-op fork (secrets are wiped by Camellia's own `secret.rs`); vendoring needs `--no-min-publish-age` on this checkout. | u2_accounts_daemon |
| H7 | `camellia_supervisor` restarts the window manager when it dies (its `Binder` closes on any stop; rate limited, safe mode on a quick second crash) and relaunches the apps that were open through the app host; the WM's own bring-up restores the scene and the shell. FEMU: back in about 2 s with Hello relaunched. Found and fixed: the WM's stop deadlocked whenever the panel's clock applet was up (a WM descendant opened a WM protocol during the stop, `wm_link.rs`); the clock's and font server's optional storage was never served. | h7_wm_restart |
| H0d | **The appliance image, a very early alpha**: Camellia in AEMU on the host GPU, on the workstation (`run_femu_gpu_host.sh`: a host Vulkan layer that hides Lunar Lake's write-combined memory and `protectedMemory` from AEMU, the goldfish vsync fix for 60 fps, host audio through FEMU's HDA card) and on a USB stick (`appliance/`: Debian trixie with backports' kernel and Mesa, Secure Boot, a bare Xorg, AEMU fullscreen 1:1; a boot menu with Try Camellia and Developer mode; the live disk on a growing data partition; Wi-Fi at a console prompt; the keyboard sent over QMP, since AEMU's window passes only text). One command builds it and a four-boot QEMU test checks it; on an Intel Lunar Lake laptop everything works, but GPU-rendered apps are slow through the emulator. For trying Camellia, not the direction: native Fuchsia on hardware is (H0a). Found: KVM before Linux 6.13 cannot map AEMU's GPU memory; x64 Fuchsia has no ACPI power button driver; SOF sound cards need ALSA's UCM profiles. Upstreaming open as H0u. | h0d_appliance_live_image |
| U4 | The user layer: `user:session` (element_manager, `#elements` with their storage on the user's volume, the files service, files-ctl) is created by `camellia_accounts` at login with the volume root as a dynamic offer, and destroyed at logout after `WindowManager.CloseApps` asks every app to close (a decline stops the logout unless forced). The app host is the run-time gate (`NOT_LOGGED_IN`; it forwards `ffx session add`); the WM relaunches the shell when the account changes. Found: a session stop left the volume bound in Fxfs until a reboot; the daemon now stops before its crypt children and locks on `Lifecycle.Stop`. | u4_user_layer |
| U5 | `camellia_greeter`, a libcosmic overlay surface in its own `#greeter` collection (the only holder of `Greeter`): first-boot setup with the recovery key shown once, the account list, login, recovery, unlock, throttle countdown. The WM's curtain while logged out or locked: every window detached, popups refused, every key and the pointer to the greeter, no hotkey. `Mod+Escape` and an idle lock (Settings > Display, default 5 minutes). Measured: keys typed behind the lock reach no app. Found: libcosmic's iced carries widget state by `Id` across views (a shared focus id panicked a secure input); synthesised shell surfaces were never relaunched after a crash; `Recover` does not log in; the mouse did not count as activity for the idle lock. | u5_greeter_lock |
| U6 | Per-user state: everything the system layer keeps for a person moves to their volume (`state/system/<component>/`): settings, theme and app-library overrides, window positions, the keyboard layout, installed fonts, the clock's preferences; the notification history is cleared on an account change. Settings are three layers (`defaults < machine < user`); the display keys are machine-wide and admin-only, and the greeter draws with the machine theme. New `camellia.accounts.SessionObserver` and `UserState` (one capability name per component). Found: a routed directory is cached for its client's lifetime and dies at the first logout; RON `()` is unit, not an empty struct. | u6_per_user_state |
| U7 | Settings > Accounts: your name, passphrase and recovery key; for admins the account list, add, remove (crypto-shred) and role, each re-confirmed with the admin's passphrase. No escrow for added accounts: `Create` returns no key, `Login` answers `MUST_CHANGE_PASSPHRASE`, and `Greeter.SetFirstPassphrase` (a first-passphrase screen) makes the person's own passphrase and recovery key. Initials avatars in Settings and the greeter (`camellia_session_client::avatar`); `AccountManager.WatchAccounts`; routed to `#privileged` only (P7c: `#settings`). | u7_accounts_in_settings |
| U8 | Logout audit: a hermetic test that logout closes every connection into the volume (the user root, `UserState` directories, an open file) and leaves it free to mount again; Inspect gauges for what each system component holds (`session/volume_mounted`, `account/loaded`, `user_state/bound`, `store/*`, `installed_files`) and T3 `logout_audit` in `run_all` reading them before and after a forced logout. Also T3 `remove_account` (DEBT8). Found: a hermetic re-mount cannot read file contents back, while the device can (DEBT9). | u8_logout_audit |
| SEC1 | What the WM launches with privilege is the machine's setting: `shell_surface` (into `#shell`: `WindowManager`, `Session`) and `greeter` (into `#greeter`: `Greeter`, every key behind the curtain) join the display keys as machine-only, admin-written keys (`PRIVILEGED_KEYS`). An account's own layer could replace both; a saved one is stripped as it loads. | sec1_privileged_settings_keys |
| SEC2 | A window is acted on only by whoever holds its `ViewRef`: all 18 `WindowSelf` methods (and `RegisterPreferredGeometry`) took a caller-supplied koid, so any app could close, retitle, pop up over, focus or watch another's window. Now each carries the view's `ViewRef` and the WM acts on that handle's koid (`views.rs` in the runtime). With it: the greeter is always the last shell surface, so nothing can draw over the lock screen after a shell relaunch. | sec2_window_self_ownership |
| SEC2b | The last view named by a number: `WindowManager.RegisterHostedSurface` / `UnregisterHostedSurface` (shell only) take `ViewRef`s, not caller-supplied koids; the panel's runtime keeps each applet's. An audit (sec2 §9) found no other. | sec2_window_self_ownership §9 |
| SEC3 | The E6-F9 review's fixes: the app host's applet embeddings carry a generation, so an old one never destroys a newer one's child; shell-surface margins are capped (a quarter of the display) and their sums saturate; a surface moves to any edge but never to fill or centre; an installed applet's popups are at most a third of the display and never sticky; `DisplayPower` requests go through one queue, last wins; the screen's waking-key latch ends on `CANCEL`; `EmbedApplet` moves to `camellia.apps.AppletHost`, offered by the WM to the panel's child alone; installed applets share a third of the bar, the rest behind a `<<` popup that starts them while open; Settings edits build on what was last written. A revoke or a grant takes effect at the next login, as Settings now says. | sec3_ef_review_fixes |

## Epic M — System monitor

| ID | What | Doc |
|---|---|---|
| M1 | The System Monitor in its own privileged `#monitor` (`Mod+Shift+Escape`, `OpenMonitor`, the launcher): Resources (CPU, memory and pressure, disk, network), Apps (memory, CPU, graphics buffers, presents per second) and Processes (the component tree), sampled only while open, no daemon; Quit and Force Quit by app id through the app host's `AppControl`, routed to `#monitor` alone; `RootJobForInspect` and memory_monitor2's `MemoryMonitor` routed to the session (eng patches); the panel's monitor applet (off by default); each app's package, shared, data and documents sizes in Settings > Apps (`Apps.GetStorage` -> `AppRemover.StorageUsage` -> `AppStorage.Usage`, no new route); the store's low-space notification and `NO_SPACE` below 500 MiB; privileged windows close at an account change. | m1_system_monitor |

## Epic K — Bundled assets

The text features live in the libcosmic fork's iced (`iced/graphics/src/text.rs`):
the process-wide `HINTING` flag (K5), `FontSystem::set_fallback` for
companion fallback (K6a) and `FontSystem::bump_version` (K4d), each changed
together with the WM's `ChromeFonts` so SSD and CSD text cannot diverge.

| ID | What | Doc |
|---|---|---|
| K1 | `camellia_icons`: COSMIC symbolic set routed as `/icons`, read at runtime. | — |
| K2 / K2b | `camellia_fonts` provider client (VMOs mapped, not copied); WM `ChromeFonts`. | k2_font_provider_stack, k2b_wm_chrome_font |
| K3 | Bundled wallpapers (`camellia_wallpapers`). | g5_k3_wallpaper |
| K4, K4a-K4e | Font architecture; `camellia_font_server`; whole collection registered lazily; font choice in settings; user-installed fonts (`camellia.fonts.Manager`); no embedded fonts. | k4_font_architecture, k4a…k4e |
| K5 | Unhinted (smooth) text, hinting is a setting. | k5_smooth_text |
| K6, K6a-K6c | IBM Plex identity, companion script fallback, complete weight sets, Inter variable, Noto Sans complete. | k6_plex_identity |
| K7 / K8 | Default library (JetBrains Mono default monospace), families shown as groups with measured scripts; curated collection and app-side aliases. | k7_font_library, k8_font_curation |
| K9 | Curated wallpaper set: 14 GNOME originals (CC BY-SA 3.0, converted to sRGB JPEG at full 4096x4096, gamut measured), two NASA images dropped; `variant`/`pair` in the index, per-mode choosers, a paired choice sets both modes; every file decode-tested; `camellia_bg` Inspect `shown`. | k9_wallpaper_curation |
| K10 | Camellia's own wallpapers v2: `camellia-strips-d` / `-l` (3840x2160, CC BY-SA 4.0, masters in `camellia_wallpapers/masters/`) replace `camellia-shell-4k-dark/light` as the `camellia-dark` / `camellia-light` defaults. C11's themes kept: they suit the new wallpapers. | camellia_wallpapers/README.md |

## Epic W — GPU rendering (wgpu)

One design doc for the epic: `documentation/w0_w3a_wgpu_backend.md`
(sections per task; W1 folded into W0). Open: **W6** (the Intel Vulkan
driver and the NUC leg), after H0 (ROADMAP_LIBCOSMIC.md).

| ID | What | Doc |
|---|---|---|
| W0 | Feasibility on FEMU: `testing/vk_probe` (raw ash, then wgpu) -- the six Fuchsia Vulkan extensions present, sysmem images imported through `VK_FUCHSIA_buffer_collection`, a submit signalling a `zx::Event`, a wgpu triangle into a sysmem image read back exact. wgpu 28, naga, iced_wgpu and a new cryoglyph fork vendored with no wgpu fork (Vulkan cfgs set by hand in `[gn.package.wgpu*]`). Found: `InstanceFlags::DEBUG` aborts FEMU; the NUC has no Intel Vulkan driver (Mesa's ANV lost its Magma backend; W6). | w0_w3a_wgpu_backend §2, §11 |
| W2 | `wgpu_fuchsia`: the process's device (first adapter with the extensions), per-window swapchains of sysmem images shared with Flatland, acquire fences (semaphores imported from zircon events), FOREIGN queue-ownership transfers through raw-only command encoders, a pure slot state machine. | w0_w3a_wgpu_backend §4, §11 |
| W3 | The Gallery draws on the GPU on screen: iced_wgpu's FIDL-free Fuchsia compositor (fork) fed by the runtime, a GPU arm of `FuchsiaSurface` reusing the whole present loop (credits, fences, generations, parking), one image format per context. | w0_w3a_wgpu_backend §4.3, §11 |
| W3a | The backend chosen at compile time: a generator writes the gpu and cpu+gpu builds of iced_renderer/iced_widget/iced/libcosmic (`//src/camellia/render`), the runtime is a template per backend, apps name `camellia_cosmic_stack()`; cpu binaries `assert_no_deps` the wgpu stack. The Vulkan loader reaches an app only by `render` in its app.ron (a dynamic grant; the offer to every app removed). CPU vs GPU measured: icons one pixel apart (iced_wgpu rounded, tiny-skia truncates; fixed in the fork). | w0_w3a_wgpu_backend §4.7, §5, §11 |
| W4 | GPU windows resize inside an envelope (a viewport of the image's size; a rebuild was 4-24 ms per live-resize step); every window and popup has its own swapchain (the multi-window fixture's GPU build). The harness gained `remove`. | w0_w3a_wgpu_backend §12 |
| W5 | Defaults by operator decision (no measurement before an accelerated GPU): Files, Text Editor, Settings, Store and the file chooser are cpu+gpu; Gallery and Windows ship cpu and cpu+gpu apps; the shell stays cpu. cpu+gpu takes hardware GPUs only (SwiftShader and lavapipe skipped, logged, in Inspect); GPU scenarios opt-in (`run_all.py --only gpu`). Found with host core dumps and a validation-layer build (`camellia_gpu_validation`): an acquire-fence semaphore destroyed before its batch completed, which aborted FEMU's host renderer on window close; fixed. | w0_w3a_wgpu_backend §13 |

## Epic N — Internationalisation (with G8 and A12b)

One design doc: `documentation/g8_n0_intl_design.md`. What is left is
translation review and later work (ROADMAP_LIBCOSMIC.md, Epic N).

| ID | What | Doc |
|---|---|---|
| N0 / G8a | Intl spike (pre-main locale shim, jiff over Fuchsia's TZif, ICU4X; formats follow the first language) and the `intl` setting: per-account languages, admin zone and login language, validated and written to setui's `Intl` by one reconciler (`Unknown` for auto 24-hour); the WM's `IntlGate` starts the shell, and the greeter at boot, in the profile's language and relaunches it on a language change only; `settings-ctl intl`. | g8_n0_intl_design §18-§19 |
| G8c | Network time: timekeeper samples at boot and hourly (workbench: a day later), so a wrong clock is right seconds after the network is up; `//local` settings only. | g8_n0_intl_design §20 |
| N1 | Ported apps start in the desktop's language and time zone unchanged: `camellia_posix_locale` sets the POSIX locale environment before `main`, `intl.shard.cml`, the zone files (`camellia_zoneinfo`), all of libcosmic's translations. | g8_n0_intl_design §21 |
| N2 | `camellia_l10n` (`catalogue!`, `fl!`) and `camellia_intl` (the live profile): Camellia's own strings translated like a ported app's; the catalogue check. | g8_n0_intl_design §22 |
| G8b | Settings > Region & Language and Date & Time: ordered languages, the login screen's language, the time zone and the 24-hour clock, picked in a searchable drawer. | g8_n0_intl_design §23 |
| N3 | Camellia's own text in eleven languages: the shell, Settings, the Store and its service, the System Monitor, About, the greeter; app names, summaries and permission reasons (`camellia_apps::translate`), and `camellia_app_text`. | g8_n0_intl_design §24 |
| N4 | `camellia_l10n::format`: dates, times and numbers as the first language writes them, live with the time zone and the 24-hour setting; the clock's six styles and calendar, notification times, sizes and percentages, Settings previews. | g8_n0_intl_design §25 |
| A12b | The keyboard-layout indicator: every label is the layout's code (`GR`, `SI`), small; a click lists the installed layouts by name, in the reader's language, and switches; `camellia_layouts` holds the names for the panel and Settings. | g8_n0_intl_design §26 |
| N5 | Every offered language drawn in its own font at every weight: Noto Gurmukhi and Ol Chiki (Punjabi and Santali offered), CJK headings in Plex rather than a serif, Traditional shapes for `zh-Hant`, window titles in the user's Han shapes; a test over the Settings table. | g8_n0_intl_design §27 |

## App ports (LIBCOSMIC_APPS_PLAN.md)

| ID | What | Doc |
|---|---|---|
| Step 0 | Text entry under the WM's input3 interposer is sound; apps were never told they were focused, fixed by `WatchFocused` (E0). | a11_ime_text_manager_spike |
| Step 1 | `cosmic_gallery_app`, the widget probe: libcosmic widgets render and take pointer and keyboard input; dropdowns and tooltips are in-window overlays. | — |
| Step 1b | `camellia_settings_app`, Camellia's own multi-page libcosmic app; left the `run_on_worker` FIDL bridge a port uses. | g6_settings_app |
| Step 3 | Apps follow the system theme and fonts live (G3's theme feed, K4's fonts). | g3_settings_and_theming |
| Files | cosmic-files as the Files app (S3.1, S3.2) and as the system file chooser (S3.4). New Window and Open in New Window open a tab until a second instance exists. | s3_file_chooser |
| Step 5 | cosmic-edit as the Text Editor (S3.6): opens and saves through the system picker, takes Open With documents (S4); git, save as root and New window off; copy and paste since B36. | s3_file_chooser, s3_6_cosmic_edit_spike |
| BR0 / BR1 | **Camellia Browser** (`org.camelliadesktop.Browser`): a libcosmic toolbar (address bar with Google search, back, forward, reload) over Chromium's WebEngine, the page an interactive child viewport (pointer re-injected; keys through the app's own `input3.Keyboard` and the runtime's `key_sink`); `web.content` (VmexResource, pointer injection) as a P7 grant, the policy line on every build type; `web_engine` in base. BR0 found the web view's "V8 process OOM" was the security policy refusing VmexResource to an app, not memory and not upstream. | br0_web_engine_v8_oom, br1_camellia_browser |
| BR2 / BR3 | Camellia Browser: the page **under the window** (the runtime moves the window's picture above an opt-in child view; the app's menus draw over the page and hold its clicks while open; the header drawn with the toolbar on one background, no fractional-scale seam); a **connection badge** by scheme (padlock / "Not secure"; WebEngine refuses an unverified certificate outright, measured) and a message over the engine's blank error page; a **web profile** in the app's storage with "Clear browsing data and quit". Measured: this WebEngine keeps cookies in memory whatever the profile, so cookie logins end with the browser; site storage persists. | br2_page_under_window, br3_browser_security_profile |
| BR5 | Camellia Browser is "Demo: Camellia Browser", and ships a second time as "Demo: Camellia Browser (GPU)" (its own app id; the page drawn with Vulkan, the toolbar cpu+gpu) for CPU / GPU comparison on the NUC; measured on FEMU: Vulkan page with WebGL on SwiftShader. Fixed: the address bar's menu items did nothing (the item's release went to the page; the runtime's router now keeps a window press's release with the window) and the browser never used the clipboard. | br5_browser_gpu |
| BR6 | Camellia Browser review (`br_backlog.md`: 22 findings, fixed or accepted): a bundled home page (`fuchsia-dir://`, no network at start) saying what the demo can and cannot do and that the engine is a frozen prebuilt without Safe Browsing; the engine handed only its shards' protocols (unit-tested against them); network URLs and titles kept out of logs and Inspect; `user:password@` never shown; the window title "page — app"; abandoned address edits dropped; a notice covers the page's input; a stuck Ctrl latch that ate `l` after `Ctrl+L`; held keys released across the page/toolbar switch; a failed clear retried. | br6_browser_review_fixes, br_backlog |
| BR8 | Camellia Browser & runtime hardening: all 8 WebEngine protocols scoped to `web.content` (none static to `#elements`), WHATWG URL parsing (`url` crate), pending-navigation badge fix, runtime `SetTitle` 512-byte truncation / closed-channel-only WM-gone handling / title log privacy, immediate browsing-data deletion with 2 s quit timeout, no engine without `network` (measured: WebEngine aborts without the interfaces watcher) and a notice saying so, live dark/light theme sync (`ContentAreaSettings.theme`, via `system_theme_update`), event-driven child pointer-injector wakeup + `REMOVE` on cover, and per-`koid` multi-window child viewports / pointer routing / `key_sink` with worker-serialized Flatland placement/removal. | br8_browser_hardening |
| BR9 | Camellia Browser window chrome: the toolbar in libcosmic's own header (`header_start/center/end`: one rounded row, no fractional-scale seam), the address bar showing the site, then the page's title, until clicked, the page under the window grown to whole device pixels, a status bar in libcosmic's `footer` rounding the bottom corners the page cannot, header right presses no longer cover the page, a theme-coloured backdrop under the page (`shell::set_child_viewport_backdrop`), and a home page with explicit light and dark colours. | br9_browser_window_chrome |

## Epic T — Test automation

| ID | What | Doc |
|---|---|---|
| T0 / T1 | Synthetic input devices (`with_synthetic_device_support`); `wm-ctl input` script language. | t0_t1_scripted_input |
| T2 / T3 | Inspect-published handled facts and `waits.py` (no sleeps); scenario steps over **marked windows**. | t2_t3_waits_and_scenarios |
| T4 / T5 (B34) | Hermetic e2e tests (`camellia_e2e_tests`, real WM in the test UI stack); `camellia_test_puppet` recording into Inspect. | t4_t5_hermetic_e2e |
| T5a / T6 / T7 | Puppet commands; `testing/run_all.py`; hand-verify debt retired (remaining gaps listed in ROADMAP_WM.md). | t5a_t6_t7_commands_one_command_debt |

## Platform uptakes

| ID | What | Doc |
|---|---|---|
| F33 | Fuchsia `releases/f33`: records audited first; pkg-cache's resolver now upstream's (patch reduced, policy allowlists); a Bazel visibility patch; element_manager's config as capabilities; ICU 2.3; build and `run_all.py` green, matrix re-recorded with one order-dependent 2.0 finding open. | f33_fuchsia_uptake |

## Technical debt and reviews

Structural debt and review passes, from [tech_debt.md](documentation/tech_debt.md),
which holds each item's full record; open items (DEBT7, DEBT11) are there
with their triggers.

| ID | What | Doc |
|---|---|---|
| R1-R3 | Shared helpers after the U6/U7 reviews: `camellia_session_client`, `curtain::Curtain`, `camellia_hanging_get`, one refusal-wording table. | tech_debt |
| DEBT1 | The greeter's screens as `flow::Form` descriptors. | tech_debt |
| DEBT2 | Closed, not worth doing (a widget crate shared across render stacks). | tech_debt |
| DEBT3 | Settings app pages split into per-page modules; the Wallpaper & Desktop page. | tech_debt |
| DEBT4 | The harness's step dispatcher is a table. | tech_debt |
| DEBT5 | `wm.rs` split (5,048 to ~950 lines) and `CamelliaWm`'s fields grouped. | debt5_wm_refactor |
| DEBT6 | Every Camellia source formatted (`tools/format.py`, checked by `run_all.py`). | tech_debt |
| DEBT8 | T3 `remove_account`. | u8_logout_audit |
| DEBT9 | The hermetic re-mount read failure: Fxfs's key manager, gone on F33. | tech_debt |
| DEBT10 | No Camellia package carries the non-production tag (compio-runtime without scoped-tls). | debt10_compio_scoped_tls |
| DEBT12 | `camellia_e2e_tests` split by area. | tech_debt |
| DEBT13 | The dock publishes its items; `dock_edge_reveal` waits on them. | tech_debt |
| DEBT14 | No detached tasks in Camellia's own code (`fuchsia_async::Scope`). | tech_debt |
| DEBT15 | The greeter's clicks after a second logout (pointer stream forgotten with its device). | tech_debt |
| DEBT16 | compio's `WouldBlock` crash; superseded by DEBT19. | tech_debt |
| DEBT17 | Accepted, not fixed: the panel and applets stay live under fullscreen. | tech_debt |
| DEBT18 | `AppRemover`'s `NOT_LOGGED_IN` and `WRONG_ACCOUNT` tested, with positive controls. | debt18_app_host_account_checks |
| DEBT19 | Idle Files no longer spins a core: polling waits on a Zircon port; `files_idle_cpu`. | debt19_polling_zx_port |
| DEBT20 | Folder watching over `fuchsia.io/Directory.Watch` (notify's Fuchsia backend). | debt20_native_folder_watching |
| DEBT21 | `apps_idle_cpu`: every app, the shell and the services at most 2% while idle. | debt21_idle_cpu_all_apps |
| DEBT22 | tokio's I/O driver on Fuchsia measured for ports; libc's `EFD_CLOEXEC` backported. | debt22_tokio_io_driver |
| OSS1-OSS4 | Pre-release audits: the security-critical daemons, the client runtime and supervisor, the shell fleet and apps (47 findings fixed), and open-source hygiene. | tech_debt |

## Lessons these tasks established

The distilled rules are in CLAUDE.md ("Design rules"). The meta-lesson worth
keeping here: **each stronger visual and each new harness surfaced an older,
quieter defect** (B6, C5, B8, C6a-c, B12a/b, T1, T5a each found bugs that
predated them), and none were visible in any counter. Each needed a different
kind of evidence — a pixel diff against a pre-change capture, a log line at
the exact decision point, a crash read for its fault type, a test that reads
the shipped artifact. Budget a diagnostic log, not a metric, for anything
whose failure mode is "nothing happens", and prefer a mechanical check to an
eyeball wherever one exists.

Epic P added three of its own:
- **A rule that is right for a button can be wrong when automatic.** P3
  counted another build at the same version as an update, which suits a
  user pressing Update; the automatic check (P6) turned it into silent
  downgrades of the image's apps, found only on device. Anything a timer
  does on the user's behalf needs its own, stricter rule.
- **Ambient authority hides in inherited lists.** The workbench offer list
  gave every app Paver and the system-update installer for months (P7b);
  no bundled app used them, so nothing failed. Privilege by routing holds
  only if every offer is read, and is held by a test that names what must
  never be offered.
- **A shared collection is a shared privilege.** Offers to a collection
  reach every member (P7c): per-app privilege needs a collection per app.

Epic M added these:
- **A concurrency fix at one hop is no fix if the next serves one call at
  a time.** Settings asked the store for every app's size at once, and the
  store answered them in turn (M1 §10.8): each hop's serving loop is part
  of the fix.
- **Record a state only after the effect it stands for.** The low-space
  check moved its level before its notification went out, so a failed
  send was never retried (M1 §10.9).

Epic W added these:
- **A signalled event is not a completed batch.** The acquire-fence
  semaphore was destroyed once its zircon event looked signalled; only a
  queue wait proves the GPU is done with it. FEMU's host renderer turned
  the violation into an emulator abort that looked like FEMU's own bug.
  Run the Khronos validation layer (`camellia_gpu_validation = true`)
  before blaming a driver, and read the host's core dumps (`coredumpctl`).
- **A build graph has one feature set per crate.** Restoring a weak
  `dep?/feature` put wgpu into every CPU app's graph (W0b); choices that
  must differ per app are separate builds, guarded both ways by
  `assert_no_deps`.
- **A new grant can break a launch.** Files' first dynamic offer failed its
  creation in a collection that allowed only static offers, while every
  by-URL scenario passed; a capability route needs a test that launches the
  way users do.
