// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use anyhow::Error;
use fidl_camellia_settings as fsettings;
use fidl_camellia_window as fwin;
use fidl_fuchsia_element as element;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_input3 as input3;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_scenic::flatland::IdGenerator;
use futures::channel::mpsc::UnboundedSender;
use log::{error, info};
use std::collections::HashMap;

pub(crate) use crate::config::*;
pub(crate) use crate::focus::CycleSession;
use crate::grabs::Grab;
pub(crate) use crate::inspect::WmInspect;
use crate::layout::{Rect, TileId, WindowState, WorkspaceSet};
pub use crate::messages::MessageInternal;
pub(crate) use crate::pointer_input::SnapZone;
#[cfg(test)]
pub(crate) use crate::pointer_input::{SNAP_EDGE_PX, SNAP_HYSTERESIS_PX, snap_zone_at};
use crate::snapshot::WindowIdRegistry;
pub(crate) use crate::window_ops::{
    SavedWindowState, extract_app_id, extract_component_url, extract_decorations,
    extract_element_name, extract_initial_window_state, extract_title, sanitize_client_title,
    window_meta,
};
use crate::window_service::Observers;
use crate::{ChromeConfig, chrome};

/// D2/A8: how long to wait for a new surface's first frame before showing it
/// anyway. A surface that never appears is worse than one that appears empty,
/// because it is in the layout and the hit list either way.
pub(crate) const CONTENT_DEADLINE_MS: i64 = 400;

/// D2: a transition in flight on one window.
///
/// `deadline_ns` is the hard cap from `transitions::COMPLETION_CAP`. Close
/// releases a viewport when it completes, so a `done` that never arrives would
/// leak one; the cap turns that from a leak into a stutter (design §8.4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActiveTransition {
    pub kind: crate::render::transitions::TransitionKind,
    pub deadline_ns: i64,
    /// Which property's `done` ends this transition. Fixed by the kind for
    /// D2's four; for D2b it depends on the geometry — a resize animates scale,
    /// a pure move animates translation — so it is recorded from the steps
    /// that were actually started.
    pub signal: crate::render::animate::PropertyKind,
    /// D2b: for a `Rescaling`, where the window visually came from. The
    /// animation offset is derived from it and the live scale on every frame,
    /// so scale and translation cannot drift apart under a retarget.
    pub geometry: Option<crate::render::transitions::GeometryEntry>,
    /// D2d: the rect the window occupied before a `Rescaling`. While it is
    /// *shrinking*, the client's viewport is pinned to this size so its old,
    /// larger buffer is downscaled rather than the new small one magnified.
    pub before: Option<Rect>,
    /// D3b: the rect this `Rescaling` was built to arrive at.
    ///
    /// The interpolated geometry is `after` scaled by `live_scale`, so it is
    /// only meaningful while the layout still agrees that `after` is where the
    /// window belongs. A workspace switch, another window opening, or any other
    /// relayout can move it underneath a running transition — and composing a
    /// **stale entry** with a **current** committed rect produces a rect that
    /// belongs to neither, which is what put a window's header at one size and
    /// its content at another.
    pub after: Option<Rect>,
    /// D3b: the live scale of a `Rescaling`, which used to be readable off the
    /// frame because that is where it was applied.
    ///
    /// It is not applied there any more — the frame would scale the header, the
    /// ring and the shadow along with the content, which is the whole defect
    /// D3b fixes — so the animation's own value has to live somewhere. Here,
    /// beside the entry it is measured against.
    pub live_scale: (f32, f32),
}

pub(crate) struct ChildView {
    pub(crate) viewport_transform_id: ui_comp::TransformId,
    pub(crate) viewport_content_id: ui_comp::ContentId,
    /// Filled in once `ChildViewWatcher.get_view_ref()` resolves —
    /// needed so we can `request_focus(view_ref)` later (e.g. when
    /// `fuchsia.session.window.Manager.Focus(position)` is called).
    pub(crate) view_ref: Option<ui_views::ViewRef>,
    /// If element_manager attached a ViewController, we hold its
    /// control_handle here. Shutting it down with `ZX_OK` signals
    /// element_manager that the view is dismissed (used by the
    /// close-button path in Phase 4).
    pub(crate) view_controller: Option<element::ViewControllerControlHandle>,
    pub(crate) component_url: Option<String>,
    /// P1a: the app this window belongs to, set once at `PresentView`
    /// ([`extract_app_id`]) and inherited by its extra toplevels. Reported as
    /// `WindowInfo.app_id`, so a dock matches a window to its library entry.
    pub(crate) app_id: Option<String>,
    /// New Window: the element this window belongs to, which is one instance
    /// of the app; set and inherited as `app_id` is.
    pub(crate) element: Option<String>,
    /// C1: the window title to draw in the chrome tile. `None` falls back to
    /// the component URL's basename at raster time.
    pub(crate) title: Option<String>,
    /// C6: who draws this window's titlebar. Set from the launcher's
    /// `camellia:decorations` annotation at `PresentView`, and overridden by
    /// the window's own `WindowSelf.SetDecorations` — the application knows,
    /// the launcher is guessing.
    pub(crate) decorations: crate::render::decorations::DecorationMode,
    /// C1b: the live title the *window itself* last set, through
    /// `camellia.window/WindowSelf.SetTitle`. Held separately from `title` so
    /// clearing it restores the launcher-supplied annotation title rather than
    /// blanking the chrome — an overwrite could not be undone.
    pub(crate) client_title: Option<String>,
    /// DEBT14: owns every async task tied to this window (view watcher,
    /// controller stream, deadlines, chrome release fences).
    pub(crate) scope: fuchsia_async::Scope,
}

/// Desktop backdrop, lock curtain fill, and screen-power fill.
pub(crate) struct BackdropState {
    /// The solid desktop backdrop, the first child of the root transform.
    pub(crate) desktop_background: crate::desktop::DesktopBackground,
    /// U5 fix 2: an opaque fill the curtain puts over the whole session --
    /// windows, shell surfaces, popups -- just below the greeter, or on top
    /// of everything while there is no greeter (it crashed). Its own
    /// infinite hit region, so nothing under it is touchable either.
    pub(crate) curtain_fill: crate::desktop::DesktopBackground,
    pub(crate) curtain_fill_attached: bool,
    /// F3: the screen is off (`screen_power`): `screen_fill` is the root's
    /// last child and the display has been asked to switch off.
    pub(crate) screen_off: bool,
    pub(crate) screen_fill: crate::desktop::DesktopBackground,
    /// F3: what swallows the input that woke the screen.
    pub(crate) screen_swallow: crate::screen_power::Swallow,
    /// The colour the backdrop should be, from `[theme] background_color`.
    /// Applied in `layout_tiles`, which is where the display size is known.
    pub(crate) desktop_color: crate::chrome::Rgba,
}

/// Per-window chrome frames/tiles/rings/shadows/chips and shared textures.
pub(crate) struct VisualsState {
    pub(crate) chrome_layer: chrome::ChromeLayer,
    /// K2b: cosmic-text font system for chrome text, populated from
    /// `fuchsia.fonts.Provider`. C1 shapes titlebar text through this.
    pub(crate) chrome_fonts: crate::chrome_fonts::ChromeFonts,
    /// C1: the title string each tile was last rastered with. The B5
    /// placement diff cannot see a title change — the geometry is identical —
    /// so this is what turns "the client renamed its window" into a re-raster
    /// of exactly that one tile.
    pub(crate) rendered_titles: HashMap<TileId, String>,
    /// The focus state each tile was last rastered with. Focus recolours the
    /// title and the control glyphs, so like `rendered_titles` this is what
    /// turns "focus moved" into a re-raster of exactly the two tiles involved.
    pub(crate) rendered_focus: HashMap<TileId, bool>,
    /// D3a: the corner rounding and maximize-glyph state each tile's **caps**
    /// were last rastered with.
    ///
    /// Before D3a these rode the geometry change that every A6 state
    /// transition also causes, because a geometry change re-rastered the whole
    /// strip. Now that a resize rasters nothing, they need a companion check of
    /// their own — the same shape as `rendered_titles` and `rendered_focus`,
    /// and the third instance of that pattern.
    pub(crate) rendered_caps: HashMap<TileId, (crate::render::corners::CornerRounding, bool)>,
    /// Set by a config reload (A4), consumed by the next
    /// `reconcile_chrome_tiles`: every titlebar must re-raster, because the
    /// theme changed its colours and its font size and neither is visible to
    /// the B3 placement diff (which sees only geometry) or to C1's retitle
    /// check (the text is unchanged).
    ///
    /// Found during B6's on-device QA: before this, a live theme reload
    /// repainted the chrome *surface* but left every titlebar drawn in the old
    /// style until something else happened to that window.
    pub(crate) chrome_restyle_pending: bool,
    /// B3: per-window title-bar chrome tiles (each its own Flatland transform +
    /// image). Keyed by tile id; lifecycle matches [`ChildView`]. Each tile's
    /// transform is attached to `viewports_transform` **right after its own
    /// window's viewport**, so a window's title composites above its own body but
    /// below any window stacked above it (flat per-window interleaving — this is
    /// what keeps a lower window's chrome from drawing over an upper window).
    pub(crate) chrome_tiles: HashMap<TileId, crate::chrome_tile::ChromeTile>,
    /// C2: the rounded-corner alpha mask for the current radius (and, with G1,
    /// the current scale). Generated once per theme reload and shared by every
    /// title tile — the masks are identical, so per-tile generation would be
    /// pure waste.
    pub(crate) corner_mask: crate::render::corners::CornerMask,
    /// C3: the one pre-blurred shadow texture, shared by every window's eight
    /// nine-patch slices. `None` only if its buffer allocation failed at
    /// bring-up — the desktop runs without shadows rather than refusing to
    /// start, the same policy as the cursor.
    pub(crate) shadow_texture: Option<crate::shadow_tile::ShadowTexture>,
    /// C3: per-window shadow objects. Keyed by tile id; lifecycle matches
    /// [`ChildView`] and `chrome_tiles`.
    pub(crate) shadows: HashMap<TileId, crate::shadow_tile::WindowShadow>,
    /// C5: the one four-band accent-ring texture, shared by every window's two
    /// co-located slice sets. `None` only if its buffer allocation failed at
    /// bring-up — the desktop runs without rings rather than refusing to start.
    pub(crate) ring_texture: Option<crate::ring_tile::RingTexture>,
    /// C5: per-window accent-ring objects.
    pub(crate) rings: HashMap<TileId, crate::ring_tile::WindowRing>,
    /// C8: the one hover-chip texture, shared by every window's three chips.
    /// `None` only if its allocation failed at bring-up -- the desktop runs
    /// without hover highlights rather than refusing to start.
    pub(crate) chip_texture: Option<crate::chip_tile::ChipTexture>,
    /// C21: the rounded display corners; `None` if bring-up failed.
    pub(crate) display_corners: Option<crate::display_corners::DisplayCorners>,
    /// C8: per-window chip objects. Only windows with a title tile have any.
    pub(crate) chips: HashMap<TileId, crate::chip_tile::WindowChips>,
    /// C5a: per-window frame transforms. Each carries its window's position
    /// and parents every one of its surfaces (shadow, body, title, ring), so a
    /// move is one `SetTranslation` and D1 has one animation target per
    /// window.
    pub(crate) frames: HashMap<TileId, crate::frame::WindowFrame>,
    /// C5: the style currently baked into [`Self::ring_texture`].
    pub(crate) ring_style: crate::render::ring::RingStyle,
    /// C5: set by a config reload, consumed by the next layout pass — the ring
    /// width or colours changed, which no placement diff can see (the C2
    /// `chrome_restyle_pending` pattern).
    pub(crate) ring_refresh_pending: bool,
    /// C3: the shape currently baked into [`Self::shadow_texture`]. Held
    /// beside the texture because the slice arithmetic needs it every layout
    /// pass and the texture is optional.
    pub(crate) shadow_geometry: crate::render::shadow::ShadowGeometry,
    /// C3: set by a config reload, consumed by the next layout pass — every
    /// window's slices must be re-applied because the geometry changed, which
    /// no placement diff can see (the C2 `chrome_restyle_pending` pattern).
    pub(crate) shadow_refresh_pending: bool,
    /// Previous arrangement, diffed against the new one each `layout_tiles` to
    /// decide which tiles need a raster (B3/B5 via `render::chrome_diff`).
    pub(crate) prev_placements: Vec<crate::layout::Placement>,
    /// G3: the last theme chrome table, overlaid on `base_config`'s `theme`
    /// section on every re-apply. `None` until the provider answers, and the
    /// configuration's own values are the look meanwhile.
    pub(crate) theme_chrome: Option<fsettings::Chrome>,
    /// K4c: the last font choices; `None` (or an absent interface choice)
    /// keeps Roboto for chrome text.
    pub(crate) theme_fonts: Option<fsettings::Fonts>,
}

/// Pointer routing, hover, cursor, resampling, and move/resize/swap grabs.
pub(crate) struct PointerState {
    /// Active interactive pointer grab (move/resize a floating window).
    pub(crate) grab: Grab,
    /// G4.1: the WM-composited mouse cursor, at the top of the overlay band.
    /// `None` only if its buffer allocation failed at bring-up — the desktop
    /// stays usable without a cursor rather than refusing to start.
    pub(crate) cursor: Option<crate::cursor::Cursor>,
    /// C7: what the pointer is over, with hysteresis and grab pinning. Drives
    /// the cursor shape and (once C5 lands) the affordance highlight.
    pub(crate) hover: crate::render::hover::HoverTracker,
    /// G4.2: routes each mouse sample to WM chrome or a child view, holding the
    /// press-drag latch.
    pub(crate) router: crate::render::injection::Router,
    /// G4.2: the `fuchsia.ui.pointerinjector` client half.
    pub(crate) interposer: crate::injector::Interposer,
    /// G4.2: `true` once the infinite hit region has been published, so the
    /// (idempotent) call is issued once rather than per layout.
    pub(crate) infinite_hit_region: bool,
    /// G4: pressed-button mask as of the previous mouse sample, for press and
    /// release edges. A bitmask rather than a set, per the no-allocation-storms
    /// standard for input pumps.
    pub(crate) mouse_buttons: u64,
    /// Double-click detection for WM-owned title bars and CSD drag bands.
    pub(crate) double_click: crate::render::clicks::DoubleClickTracker,
    /// A press on the title bar of a *managed* (maximized/snapped) window, held
    /// until the pointer travels far enough to be a drag. A6's "drag a
    /// maximized window off its anchor to restore it" must not fire on a bare
    /// click, or double-click-to-restore is impossible: the first click would
    /// already have restored the window. Carries the tile and the press point.
    pub(crate) pending_restore_drag: Option<(TileId, i32, i32)>,
    /// A14: a press on a **tiled** window's title bar, held until the pointer
    /// moves far enough to be a drag.
    ///
    /// Sibling of `pending_restore_drag`, and deferred for the same A6 reason:
    /// a titlebar press is ambiguous until the pointer moves, so starting the
    /// grab on the press would make a plain click a zero-length drag and would
    /// consume the first half of a double-click.
    pub(crate) pending_swap_drag: Option<(TileId, i32, i32)>,
    /// C6a: which button the active grab was started with, so the *matching*
    /// release ends it. Before C6a every grab began on button 1 and the button
    /// handler could return early for anything else; `Mod`+right-drag resize
    /// makes the ending button a property of the grab rather than a constant.
    pub(crate) grab_button: Option<u8>,
    /// C6a: the most recent mouse sample, kept so a `StartMove` arriving on the
    /// FIDL channel — not on the input path — has a sample to build its CANCEL
    /// event from. The pointer position it carries is not used for the grab
    /// anchor; that comes from D7's resampler.
    pub(crate) last_mouse_sample: Option<crate::pointer::MouseSample>,
    /// D7: recent pointer positions, resampled to presentation time at frame
    /// build. Fed by both pointer pumps.
    pub(crate) pointer_ring: crate::render::resample::SampleRing,
    pub(crate) resample_cfg: crate::render::resample::ResampleConfig,
    /// D7: a grab has unapplied motion. Set by the input path, consumed once
    /// per frame -- this is what turns N events per frame into one model
    /// update.
    pub(crate) drag_dirty: bool,
    /// G4a: the cursor has unapplied motion. Set by the input path, consumed
    /// once per frame by `apply_cursor_motion`, and *held* for one more frame
    /// whenever the applied position was a prediction, so a pointer that stops
    /// mid-extrapolation still settles on its true final position
    /// (g4_wm_cursor.md §9.2 rule 3).
    pub(crate) cursor_motion_pending: bool,
    /// C6b: the grab gesture is latched, waiting for a mouse press. Armed by
    /// `Mod+G`, disarmed by the press it consumes, by `Escape`, or by pressing
    /// the chord again. It exists because a *held* modifier is not observable
    /// on FEMU (see `documentation/c6a_moving_csd_windows.md` §12), so the
    /// same gesture keeps its state here instead of on the keyboard.
    pub(crate) grab_armed: bool,
    /// A6: the active drag-to-edge snap candidate during a move grab.
    pub(crate) pending_snap: Option<SnapZone>,
    /// G4b: a key reached an application since the pointer last moved, and
    /// `input.hide_pointer_while_typing` is on: the cursor is hidden.
    pub(crate) hidden_by_typing: bool,
    /// G4b: who chose the cursor on screen (Inspect).
    pub(crate) cursor_source: crate::render::hover::CursorSource,
    /// G4b: when the spinner now showing started, for its frame clock; `None`
    /// when no spinner shows, which is what lets an idle desktop present
    /// nothing.
    pub(crate) spinner_since_ns: Option<i64>,
}

/// Cross-application drag-and-drop session state (S6d/S6e).
pub(crate) struct DragState {
    /// S6d: the drag under way, the windows' drop targets, the drag icon
    /// (just under the cursor) and the clipboard's `WatchDrop`.
    pub(crate) drag: Option<crate::drag_session::ActiveDrag>,
    pub(crate) drag_seq: u64,
    pub(crate) drag_targets: crate::drag_session::DragTargets,
    pub(crate) drag_icon: Option<crate::drag_icon::DragIcon>,
    pub(crate) drop_watch: crate::drag_session::DropWatch,
}

/// Keyboard listeners, layouts, compose, modifier/resize modes, and key forwarding.
pub(crate) struct KeyboardState {
    /// Keyboard listeners by view koid. Dropped in [`Self::forget_view`]
    /// with the rest of a view's state (A17), so a relaunched shell surface
    /// no longer leaves a dead proxy behind.
    pub(crate) client_listeners: HashMap<zx::Koid, input3::KeyboardListenerProxy>,
    /// Keyboard resize sub-mode: while true, h/j/k/l and arrows resize
    /// the focused window instead of walking focus. Entered with Mod+R,
    /// left with Escape/Enter/Mod+R.
    pub(crate) resize_mode: bool,
    pub(crate) mod_pressed: bool,
    /// A12: the desktop's keyboard layouts -- the configured order and the
    /// active one -- and the dead-key state of the interposer.
    pub(crate) layouts: crate::render::keyboard_layout::Selection,
    pub(crate) compose: crate::render::keyboard_layout::Compose,
    /// B25: the listener keys were last forwarded to and the keys it holds,
    /// so a target change can `CANCEL` them to the old one and `SYNC` them to
    /// the new one.
    pub(crate) key_forward: crate::render::key_forward::ForwardLedger,
}

/// Focus crossfade levels, MRU order, Alt-Tab cycle, attention, and minimize stack.
pub(crate) struct FocusState {
    /// D4: how focused each window currently *looks*, 0 (muted) to 1 (focused).
    /// The single owner of every focus-derived visual — C5's ring pair and C3's
    /// shadow strength both read it instead of a bool, so a layout landing
    /// mid-crossfade re-applies the same value the animation would have and the
    /// two authorities cannot disagree (the D2 §8.1 pattern, in a second
    /// property).
    pub(crate) focus_levels: HashMap<TileId, f32>,
    /// D4: the level each window is animating *toward*. Compared against the
    /// model on every layout pass, which is what lets D4 have no call sites.
    pub(crate) focus_targets: HashMap<TileId, f32>,
    /// A6: most-recently-minimized windows (top = last minimized), so
    /// `Mod+Shift+M` can un-minimize the last one without a taskbar/dock.
    pub(crate) minimize_stack: Vec<TileId>,
    /// A13: the most-recently-used focus order `Mod+Tab` cycles through.
    ///
    /// Global rather than per-workspace, like `minimize_stack` above and for
    /// the same reason: the eligibility filter is applied where the order is
    /// *used*, so a window keeps its slot while it is parked on another
    /// workspace instead of losing it and coming back at the bottom.
    pub(crate) mru: crate::layout::mru::MruOrder,
    /// A13: the live `Mod+Tab` cycle, if one is running. `Some` also means the
    /// MRU order is **frozen** (design §2.2): a preview focus must not reorder
    /// the ring the user is currently walking.
    pub(crate) cycle: Option<CycleSession>,
    /// E0: windows whose `ActivateSelf` the WM declined, surfaced as
    /// `WindowInfo.attention` so a shell can highlight them instead of focus
    /// moving under the user's hands. Cleared when the window is focused.
    pub(crate) attention: std::collections::HashSet<TileId>,
}

/// Tween engine, active transitions, tiling-toggle memory, and layout snapshots.
pub(crate) struct MotionState {
    /// D2e: `(raised, over)` — a request from `walk_swap` that the next layout
    /// attach `raised` **after** `over`, so the window the user is carrying
    /// draws on top of the one it is displacing while the two cross.
    ///
    /// Signalled out of band and **taken** by `layout_tiles`, the same shape as
    /// `chrome_restyle_pending`, so it applies exactly once and cannot leak into
    /// a later pass. Not cleared afterwards and not needing to be: Flatland's
    /// child order is sticky, tiled cells do not overlap at rest, and the next
    /// reorder re-derives everything from `placements`.
    pub(crate) swap_raise: Option<(TileId, TileId)>,
    /// D2d: a shrinking transition finished this frame and its viewport pin
    /// must be dropped. Set by `complete_transition`, consumed once per frame
    /// by `tick_animations`, so N windows completing together cost one layout.
    pub(crate) relayout_after_transition: bool,
    /// D1: the present-synced tween engine. Every live tween is a standing
    /// redraw source that re-arms the present pipeline until it completes,
    /// which is why an idle WM still presents nothing.
    pub(crate) tweener: crate::render::animate::Tweener,
    /// D1: reusable tick output, so an animating frame allocates nothing.
    pub(crate) anim_ticks: Vec<crate::render::animate::Tick>,
    pub(crate) tiling_mode: bool,
    pub(crate) pre_tile_states: HashMap<TileId, Rect>,
    /// D2c: the floating stack order as it was when the global tiling toggle
    /// was turned **on**, so leaving tiling mode can put it back rather than
    /// inventing one. Companion to `pre_tile_states`, which does the same for
    /// each window's rect.
    pub(crate) pre_tile_z: Vec<TileId>,
    /// D2c: hold the scene's bottom-to-top order while a tiling-toggle
    /// animation runs, so the windows travel in the z-order the user was
    /// looking at. Empty when nothing is pinned. See
    /// [`crate::layout::stacking::apply_z_pin`].
    pub(crate) z_pin: HashMap<TileId, usize>,
    /// D2: the rect `layout_tiles` last gave each window.
    ///
    /// Anchored scale needs the window's size, and a *minimizing* window has
    /// already left `placements` (that is what minimizing means), so the last
    /// visible rect is the only correct source for its travel.
    pub(crate) laid_out_rects: HashMap<TileId, crate::layout::tiling::Rect>,
    /// D2: each window's slot in the last bottom-to-top order, so a window
    /// animating out of the layout can be re-attached where it was rather than
    /// falling to the back of the stack.
    pub(crate) laid_out_z: HashMap<TileId, usize>,
    /// The windows' bottom-to-top order on screen, from the last
    /// `layout_tiles` (z-pin, park splice and swap raise applied): the input
    /// `restack` gives `shell::stack_order`.
    pub(crate) window_stack: Vec<TileId>,
    /// Everything attached to the viewports parent, bottom to top, by id: the
    /// scene's z-order as `restack` last derived it. The pointer hit list is
    /// this, read front to back, so what takes a press is what is drawn.
    pub(crate) stack: Vec<TileId>,
    /// D2: the transition each animating window is playing, if any.
    ///
    /// Consulted by `layout_tiles` (a minimizing window must survive the park
    /// sweep) and by the dismiss path (a closing window must survive teardown).
    pub(crate) transitions: HashMap<TileId, ActiveTransition>,
}

/// Embedded shell surfaces, shell keyboard focus, and privileged app tiles.
pub(crate) struct ShellState {
    /// E1: the embedded shell surfaces, keyed by their collection child name.
    ///
    /// Deliberately **not** in `tiles` and **not** in a `Workspace`: a panel is
    /// on every workspace, must not appear in E0's window snapshot, and has
    /// none of a window's chrome, state or geometry machinery.
    pub(crate) surfaces: HashMap<String, crate::shell::ShellSurface>,
    /// E1: child names in **config order**, which is placement order.
    pub(crate) order: Vec<String>,
    /// E6: the `on_demand` shell surface holding the keyboard, by name.
    pub(crate) keyboard: Option<String>,
    /// E6: `SetShellProperties` from a view not resolved yet, by koid.
    pub(crate) pending_properties: Vec<(
        u64,
        crate::layout::shell::PropertyRequest,
        fidl_camellia_window::WindowSelfSetShellPropertiesResponder,
    )>,
    /// E1: the spec and backoff state of a surface that has died and is waiting
    /// for its relaunch timer. Held here because the surface object itself is
    /// released the moment it dies (that is how its strut is freed).
    pub(crate) pending: HashMap<
        String,
        (crate::layout::shell::ShellSurfaceSpec, crate::layout::shell::RelaunchPolicy),
    >,
    /// G6: the Settings application's window while it is open. One at a
    /// time: `OpenSettings` raises it rather than launching a second.
    pub(crate) settings_tile: Option<TileId>,
    /// P5: the Store window, as `settings_tile` is Settings'.
    pub(crate) store_tile: Option<TileId>,
    pub(crate) about_tile: Option<TileId>,
    /// M1: the System Monitor's window.
    pub(crate) monitor_tile: Option<TileId>,
    /// E1: a config load changed `[[shell_surface]]`; the message-loop funnel
    /// reconciles on its way out. Set unconditionally by `load_config` — the
    /// diff is what decides whether anything happens, and the funnel is the one
    /// place guaranteed to run after every mutation (E0's `notify_observers`
    /// pattern).
    pub(crate) sync_pending: bool,
}

/// Live popups, popup tree, hosted applet views, and popup shadow texture.
pub(crate) struct PopupState {
    /// A8 phase 3: live popups, by their own `TileId`. Not `tiles`: a popup
    /// has no workspace, no state machine and no chrome.
    pub(crate) surfaces: HashMap<TileId, crate::popup::PopupSurface>,
    /// The popup chain shape -- who hangs off whom, and where each one is.
    pub(crate) tree: crate::layout::popup::PopupTree,
    /// A8 phase 4d: views a surface hosts inside its own (a panel's applets),
    /// so `CreatePopup` can resolve one as a parent.
    pub(crate) hosted: crate::layout::hosted::HostedSurfaces<TileId>,
    /// SEC3 §4: hosted views that are installed apps' applets (F8), whose
    /// popups are bounded.
    pub(crate) installed_hosted: std::collections::HashSet<u64>,
    /// A8 phase 3: a **second** pre-blurred shadow, cut to
    /// `[theme] popup_corner_radius`.
    ///
    /// Not the window texture. The window manager draws no pixels inside a
    /// popup, so the shadow's inner arc has to agree with whatever the
    /// *client* rounds to -- libcosmic's `radius_m` (16) for a menu, against
    /// the 12 its windows use -- and a shadow cut at the wrong radius shows
    /// C6 SS10's crescent of desktop at each corner.
    pub(crate) shadow_texture: Option<crate::shadow_tile::ShadowTexture>,
    pub(crate) shadow_geometry: crate::render::shadow::ShadowGeometry,
}

/// Logged-in account, session/curtain state, idle lock, and CloseApps runs.
pub(crate) struct SessionState {
    /// U4: the `CloseApps` under way, if any.
    pub(crate) close_apps:
        Option<crate::close_apps::CloseAppsRun<fwin::WindowManagerCloseAppsResponder>>,
    /// P3b: `AppActivator.CloseApp` runs, one per app being closed.
    pub(crate) close_app_runs:
        Vec<crate::close_apps::CloseAppsRun<fwin::AppActivatorCloseAppResponder>>,
    /// U4: the logged-in account as last reported (`None`: nobody, or not
    /// yet known); a change relaunches the shell.
    pub(crate) account: Option<Option<String>>,
    /// U6: the account whose directory is bound at `user_state::DIR`
    /// (`None` until the first report; `Some(None)` while logged out).
    pub(crate) user_state_account: Option<Option<String>>,
    /// U5: the session state as last reported; `None` until the first
    /// report (and in a test realm without the accounts daemon).
    pub(crate) session_state: Option<fidl_camellia_accounts::SessionState>,
    /// U5 fix 1: no accounts daemon answered before its first report, so
    /// the curtain (up until one does) comes down. Never set once a state
    /// has been reported: a daemon that dies later leaves the last state.
    pub(crate) accounts_absent: bool,
    /// When the accounts daemon went away, if it has (`shell::launch_hold`).
    pub(crate) accounts_gone_at: Option<zx::MonotonicInstant>,
    /// U5: the last key or pointer event, for the idle lock.
    pub(crate) last_input: zx::MonotonicInstant,
    /// U5: an idle lock has been asked for and the state has not changed
    /// since; ask once.
    pub(crate) idle_lock_sent: bool,
    /// F10: the connection that asked that an active session not go idle; off
    /// when it closes and at every account change.
    pub(crate) keep_screen_on: Option<crate::window_service::ConnectionId>,
    /// G8a: when the shell fleet (re)launches for the interface language.
    pub(crate) intl: crate::layout::intl_gate::IntlGate,
}

/// Window id registry, observers, toplevel quotas, and close/open/shutdown tracking.
pub(crate) struct LifecycleState {
    /// A6: an app-suggested initial window state (`camellia:window_state`
    /// annotation), applied once the tile is inserted into the model.
    pub(crate) pending_initial_state: HashMap<TileId, WindowState>,
    /// E0: stable `uint64` window ids for `camellia.window`. The layout model
    /// keys windows by an opaque string; shells want a compact handle.
    pub(crate) window_ids: WindowIdRegistry,
    /// E0: parked hanging-get responders (`WatchWindows`/`WatchWorkspaces`/
    /// `WatchFocused`). Empty until a client connects, and checked before any
    /// snapshot is built, so E0 costs an idle system nothing.
    pub(crate) observers: Observers,
    /// A18: the [`Self::observer_fingerprint`] of the state last published,
    /// or `None` when nobody was watching.
    pub(crate) published_fingerprint: Option<u64>,
    /// E0: how many toplevels each application (keyed by the koid it
    /// identifies itself with) has spawned through `CreateToplevel`, so a
    /// window fork-bomb hits `LIMIT_EXCEEDED` instead of the display.
    pub(crate) toplevel_counts: HashMap<u64, u32>,
    /// E0: which application each `CreateToplevel`-spawned window belongs to,
    /// so its slot is returned when the window goes away.
    pub(crate) toplevel_owner: HashMap<TileId, u64>,
    /// A8 phase 2b: windows whose client has been asked to close and has not
    /// yet answered. Empty on an ordinary desktop, so the sweep costs nothing.
    /// D2: windows whose open transition is waiting for their client's first
    /// frame. See [`Self::on_tile_content_presented`].
    pub(crate) pending_open: std::collections::HashSet<TileId>,
    /// D2: windows whose client has already presented its first frame.
    ///
    /// The two halves of the open transition are armed and signalled by
    /// **independent** async paths -- `insert_tile_to_model` arms it, and
    /// `watch_tile`'s first `GetStatus` reply signals it -- and neither
    /// orders the other. A window whose geometry comes from saved state
    /// spends ~100 ms outside the model waiting for `MaybeInsertDefaultTile`,
    /// which is long enough for the client's first frame to land first, so
    /// the signal used to be discarded and the fade left to the deadline.
    /// Remembering the arrival makes the two orders equivalent.
    pub(crate) content_presented: std::collections::HashSet<TileId>,
    pub(crate) pending_closes: HashMap<TileId, crate::layout::closing::PendingClose>,
    /// G4c: which windows have stopped answering.
    pub(crate) pings: crate::render::responsive::Pings<fwin::WindowSelfWatchPingResponder>,
    /// New Window: the apps whose last request the app host has not answered.
    pub(crate) starting_another: std::rc::Rc<std::cell::RefCell<std::collections::HashSet<String>>>,
    /// A8 phase 2b: clients waiting to be told their window has left the
    /// screen, so they can drop its view. Answered from `remove_tile`, which is
    /// the one place a window actually goes away -- so a close that skips the
    /// fade, a crash and a forced teardown all answer too.
    pub(crate) close_replies: HashMap<TileId, Vec<fwin::WindowSelfDismissSelfResponder>>,
    /// Components to shut down once their last window's closing fade has
    /// landed. The epitaph kills the component, and with it the view we are
    /// fading, so it cannot be sent when the close is *decided*.
    pub(crate) pending_shutdown: std::collections::HashSet<TileId>,
}

pub struct CamelliaWm {
    pub(crate) internal_sender: UnboundedSender<MessageInternal>,
    pub(crate) flatland: ui_comp::FlatlandProxy,
    pub(crate) id_generator: IdGenerator,
    pub(crate) view_focuser: ui_views::FocuserProxy,
    pub(crate) wm_view_ref: ui_views::ViewRef,
    #[allow(dead_code)] // kept for future resize handling
    pub(crate) root_transform_id: ui_comp::TransformId,
    /// Parent of all tile viewport transforms. Lives as the first
    /// child of `root_transform_id`. Drawing children later in the
    /// list (`chrome_layer.transform_id`) composes on top.
    pub(crate) viewports_transform_id: ui_comp::TransformId,
    pub(crate) layout_info: ui_comp::LayoutInfo,
    pub(crate) tiles: HashMap<TileId, ChildView>,
    /// The set of workspaces (A9). Derefs to the active workspace, so most
    /// code treats `self.model` as a single `Workspace`; switching/moving
    /// windows between workspaces uses the `WorkspaceSet`-specific methods.
    pub(crate) model: WorkspaceSet,
    pub(crate) chrome: ChromeConfig,
    /// A19: `/data/window_states.json`, in memory, written behind off-thread.
    /// A `RefCell` because the lookups sit inside chains that already borrow
    /// `self.tiles`.
    pub(crate) window_store: std::cell::RefCell<crate::window_store::WindowStore>,
    /// A17: everything held about a client view by its `ViewRef` koid --
    /// facts parked before the koid resolved (C1b titles, C6 decorations, A3
    /// geometry, E3 shell sizes) and G1's scale awareness -- in one record per
    /// koid, created on first contact and removed by [`Self::forget_view`].
    /// Replaces five side tables whose bounds and lifetimes had drifted apart.
    pub(crate) views: crate::view_registry::ViewRegistry,
    /// Flatland allocator, retained so per-window chrome tiles can allocate their
    /// sysmem image at window-insert time (B3).
    pub(crate) allocator: ui_comp::AllocatorProxy,
    /// G1: the desktop's UI scale, fixed at bring-up (design D4). Every
    /// length in `self.config` has already been multiplied by it, so this is
    /// needed only for the things that are not in the config: the cursor
    /// atlas, the DPR compensation, and the content scale below.
    pub(crate) ui_scale: crate::render::scale::UiScale,
    /// G1: what to do about a client that does not scale itself.
    pub(crate) content_mode: crate::render::scale::ContentMode,
    /// Unified present scheduler (ROADMAP B4): credit-gated, coalescing, and
    /// vsync-paced. Scenic grants the first credit implicitly (spent by the
    /// inaugural present in `create_wm`) and replenishes via `OnNextFrameBegin`.
    /// Presenting without a credit makes Scenic close the session, so all
    /// redraws funnel through [`Self::queue_present`] → this scheduler. It
    /// also coalesces a pointer-drag's present burst to ≤1/frame and latches
    /// the present time to the predicted next vsync.
    pub(crate) present_sched: crate::render::present::PresentScheduler,
    pub(crate) config: AppConfig,
    /// B7: pure WM performance counters (present pipeline, render/allocation,
    /// frame timing). The single source of truth mirrored into [`Self::inspect`].
    pub(crate) metrics: crate::render::metrics::WmMetrics,
    /// B23a: the present-liveness watchdog. Observed from the message-loop
    /// funnel ([`Self::handle_message`]) — no timers, so idle stays wake-free.
    pub(crate) liveness: crate::render::watchdog::LivenessWatchdog,
    /// B7: the Inspect adapter that publishes [`Self::metrics`] under the
    /// component's `out/diagnostics` for `ffx inspect`.
    pub(crate) inspect: WmInspect,
    /// G8a: `intl/`.
    pub(crate) intl_inspect: crate::intl::IntlInspect,
    /// G3: the last configuration document as parsed (design units, no theme
    /// applied), so a theme change can be re-derived from it.
    pub(crate) base_config: AppConfig,
    /// E1: the WM's own realm, for `CreateChild` into the `shell` collection.
    /// `None` when `fuchsia.component.Realm` is unrouted — the desktop runs
    /// without shell surfaces rather than refusing to start.
    pub(crate) realm: Option<fidl_fuchsia_component::RealmProxy>,
    /// Desktop backdrop, lock curtain fill, and screen-power fill.
    pub(crate) backdrop: BackdropState,
    /// Per-window chrome frames/tiles/rings/shadows/chips and shared textures.
    pub(crate) visuals: VisualsState,
    /// Pointer routing, hover, cursor, resampling, and move/resize/swap grabs.
    pub(crate) pointer: PointerState,
    /// Cross-application drag-and-drop session state (S6d/S6e).
    pub(crate) dnd: DragState,
    /// Keyboard listeners, layouts, compose, modifier/resize modes, and key forwarding.
    pub(crate) kbd: KeyboardState,
    /// Focus crossfade levels, MRU order, Alt-Tab cycle, attention, and minimize stack.
    pub(crate) focus: FocusState,
    /// Tween engine, active transitions, tiling-toggle memory, and layout snapshots.
    pub(crate) motion: MotionState,
    /// Embedded shell surfaces, shell keyboard focus, and privileged app tiles.
    pub(crate) shell: ShellState,
    /// Live popups, popup tree, hosted applet views, and popup shadow texture.
    pub(crate) popups: PopupState,
    /// Logged-in account, session/curtain state, idle lock, and CloseApps runs.
    pub(crate) session: SessionState,
    /// Window id registry, observers, toplevel quotas, and close/open/shutdown tracking.
    pub(crate) lifecycle: LifecycleState,
}

/// E0: the most toplevels one application may hold open at once via
/// `WindowSelf.CreateToplevel`.
pub(crate) const MAX_TOPLEVELS_PER_APP: u32 = 16;

/// S3.3: how many dialogs may stack on one window (a dialog opened from a
/// dialog). One per window is what modal means; the bound is on the chain.
pub(crate) const MAX_TRANSIENT_DEPTH: usize = 4;

impl Drop for CamelliaWm {
    fn drop(&mut self) {
        info!("dropping CamelliaWm");
        let flatland = &self.flatland;
        let tiles = &mut self.tiles;
        tiles.retain(|key, tile| {
            if let Err(e) = Self::release_tile_resources(flatland, &*tile) {
                error!("Error releasing resources for tile {key}: {e}");
            }
            false
        });
        if let Err(e) = flatland.clear() {
            error!("Error clearing Flatland: {e}");
        }
        // One-shot teardown present (not credit-gated; the session is
        // going away).
        let _ = flatland.present(ui_comp::PresentArgs {
            requested_presentation_time: Some(0),
            ..Default::default()
        });
    }
}

impl CamelliaWm {
    /// B7: instrumentation wrapper around the message handler. Opens a frame in
    /// the [`FrameTimeline`] when a **dirtying** input arrives (so the eventual
    /// present can be attributed an input→present latency), wraps the whole
    /// handler in a `camellia`-category trace duration tagged with the message
    /// kind, and mirrors the updated counters into Inspect once the handler
    /// returns. Pure-plumbing messages (credit replenishment, buffer-release
    /// fences) are **not** treated as dirtying — they do not originate a frame.
    pub(crate) async fn handle_message(&mut self, message: MessageInternal) -> Result<(), Error> {
        let kind = message.kind();
        fuchsia_trace::duration!("camellia", "handle_message", "kind" => kind);
        if message.is_dirtying() {
            let now = zx::MonotonicInstant::get().into_nanos();
            let seq = self.metrics.on_input(now);
            fuchsia_trace::flow_begin!("camellia", "frame", seq.into());
        }
        // B23a: observe the present pipeline on both sides of the handler. The
        // *pre* observation is what actually reports a wedge — it sees the
        // pipeline as this event found it, so a present issued by the handler
        // below cannot retroactively excuse a stall that has already been
        // pending for N frame periods. The *post* observation re-arms (or
        // clears) the machine against the state the handler left behind, which
        // is what makes the arm timestamp date from the moment the pipeline
        // became dirty-funded-ungated rather than from the next event.
        self.check_liveness();
        let result = self.handle_message_inner(message).await;
        // E1: reconcile shell surfaces after any handler that reloaded the
        // config. Here rather than at the reload site because `load_config` is
        // reached from several paths and this is the one that runs after all of
        // them -- the same argument as `notify_observers` below.
        if std::mem::take(&mut self.shell.sync_pending) {
            self.sync_shell_surfaces().await;
        }
        // E0: one notification point for every parked `Watch*` responder.
        // The message loop is the only place guaranteed to run after each
        // mutation, so no future change can forget to notify.
        self.notify_observers();
        self.check_liveness();
        // B12a: the detached-window gauge, recomputed here for exactly the
        // reason `notify_observers` is -- **this is the one place guaranteed to
        // run after every mutation**, so no future detach path can forget it.
        //
        // Its first version lived in `layout_tiles`, which is wrong in a way
        // the first FEMU pass showed immediately: a window that `defers_park`
        // (D2's minimize, D5's `WorkspaceLeave`) detaches in
        // `complete_transition`, and **no layout follows that**. The client
        // correctly reported itself parked and released while the window
        // manager's gauge still read 0. D2 SS10.1's lesson in a fourth property.
        self.metrics.windows_detached =
            self.visuals.frames.values().filter(|f| !f.is_attached()).count() as u64;
        // A17: the registry's size, which must track the live views.
        self.metrics.views_tracked = self.views.len() as u64;
        self.metrics.views_unresolved = self.views.unresolved_len() as u64;
        self.inspect.sync(&self.metrics);
        {
            use fuchsia_inspect::Property;
            self.inspect.transitions_active.set(self.motion.transitions.len() as u64);
            self.inspect.popups_open.set(self.popups.surfaces.len() as u64);
        }
        result
    }

    async fn handle_message_inner(&mut self, message: MessageInternal) -> Result<(), Error> {
        // A21 step 5: route by family; each family's arms live in `dispatch.rs`.
        match message {
            MessageInternal::FocusObserverWatch { conn, responder } => {
                let current = self.keyboard_owner_koid().unwrap_or(0);
                self.lifecycle.observers.watch_keyboard_owner(conn, responder, current);
                Ok(())
            }
            // S6d: drags (drag_session.rs).
            MessageInternal::WindowStartDrag { payload, responder } => {
                self.start_drag(payload, responder).await
            }
            MessageInternal::WindowRegisterDragTarget { view_ref_koid, target } => {
                self.register_drag_target(view_ref_koid, target);
                Ok(())
            }
            MessageInternal::DragAnswer { seq, generation, acceptance } => {
                self.drag_answer(seq, generation, acceptance)
            }
            MessageInternal::DragDropped { seq, taken } => {
                self.drag_dropped(seq, taken);
                Ok(())
            }
            MessageInternal::FocusObserverWatchDrop { responder } => {
                self.watch_drop(responder);
                Ok(())
            }
            m @ (MessageInternal::GraphicalPresenterPresentView { .. }
            | MessageInternal::DismissClient { .. }
            | MessageInternal::ClientDied { .. }
            | MessageInternal::ReceivedClientViewRef { .. }
            | MessageInternal::MaybeInsertDefaultTile { .. }
            | MessageInternal::RegisterPreferredGeometry { .. }
            | MessageInternal::RegisterKeyboardListener { .. }
            | MessageInternal::TileContentPresented { .. }) => self.handle_views(m).await,
            m @ (MessageInternal::WindowManagerListViews { .. }
            | MessageInternal::WindowManagerSetOrder { .. }
            | MessageInternal::WindowManagerCycle { .. }
            | MessageInternal::WindowManagerFocusView { .. }) => {
                self.handle_legacy_manager(m).await
            }
            m @ (MessageInternal::PointerMove { .. }
            | MessageInternal::PointerButton { .. }
            | MessageInternal::MouseSample { .. }
            | MessageInternal::MouseDeviceInfo { .. }
            | MessageInternal::KeyEvent { .. }
            | MessageInternal::FocusChanged { .. }) => self.handle_input(m).await,
            m @ (MessageInternal::FlatlandOnNextFrameBegin { .. }
            | MessageInternal::ChromeTileBufferReleased { .. }
            | MessageInternal::AutohideTick { .. }) => self.handle_frame(m).await,
            m @ (MessageInternal::WindowWatchWindows { .. }
            | MessageInternal::WindowWatchWorkspaces { .. }
            | MessageInternal::WindowActivate { .. }
            | MessageInternal::AppActivate { .. }
            | MessageInternal::AppClose { .. }
            | MessageInternal::WindowClose { .. }
            | MessageInternal::WindowCloseApps { .. }
            | MessageInternal::CloseAppsTick
            | MessageInternal::WindowMinimize { .. }
            | MessageInternal::WindowSwitchWorkspace { .. }
            | MessageInternal::WindowRegisterHostedSurface { .. }
            | MessageInternal::WindowUnregisterHostedSurface { .. }
            | MessageInternal::WindowWatchLayout { .. }
            | MessageInternal::WindowSetLayout { .. }
            | MessageInternal::DesktopWatch { .. }
            | MessageInternal::DesktopSetTiling { .. }
            | MessageInternal::DesktopSetKeepScreenOn { .. }
            | MessageInternal::WindowOpenSettings { .. }
            | MessageInternal::WindowOpenStore { .. }
            | MessageInternal::WindowOpenAbout { .. }
            | MessageInternal::WindowOpenMonitor { .. }
            | MessageInternal::ShellSetVisible { .. }
            | MessageInternal::WindowObserverDisconnected { .. }) => {
                self.handle_shell_verbs(m).await
            }
            m @ (MessageInternal::WindowActivateSelf { .. }
            | MessageInternal::WindowRequestState { .. }
            | MessageInternal::WindowSetDecorations { .. }
            | MessageInternal::ShellSetSize { .. }
            | MessageInternal::ShellSetProperties { .. }
            | MessageInternal::WindowSetTitle { .. }
            | MessageInternal::WindowNewWindow { .. }
            | MessageInternal::WindowSetCursor { .. }
            | MessageInternal::CursorAtlasReady { .. }
            | MessageInternal::WindowStartMove { .. }
            | MessageInternal::WindowStartResize { .. }
            | MessageInternal::WindowWatchState { .. }
            | MessageInternal::WindowWatchCloseRequested { .. }
            | MessageInternal::WindowWatchPing { .. }
            | MessageInternal::PingExpired { .. }
            | MessageInternal::CloseDeadlineExpired { .. }
            | MessageInternal::WindowDismissSelf { .. }
            | MessageInternal::WindowCancelClose { .. }
            | MessageInternal::WindowWatchShellVisible { .. }
            | MessageInternal::WindowWatchScale { .. }
            | MessageInternal::WindowWatchFocused { .. }
            | MessageInternal::WindowCreateToplevel { .. }
            | MessageInternal::WindowCreateTransient { .. }
            | MessageInternal::WindowCreatePopup { .. }) => self.handle_window_self(m).await,
            m @ (MessageInternal::PopupViewRef { .. }
            | MessageInternal::PopupContentPresented { .. }
            | MessageInternal::PopupReposition { .. }
            | MessageInternal::PopupClosed { .. }
            | MessageInternal::PopupDismissRequested { .. }) => self.handle_popups(m).await,
            m @ (MessageInternal::ShellSurfaceViewRef { .. }
            | MessageInternal::ShellSurfaceDied { .. }
            | MessageInternal::ShellSurfaceRelaunch { .. }
            | MessageInternal::AccountChanged { .. }
            | MessageInternal::AccountsAbsent
            | MessageInternal::AccountsGone
            | MessageInternal::IntlProfile { .. }
            | MessageInternal::IntlDeadline
            | MessageInternal::IdleTick
            | MessageInternal::DisplayPower(_)) => self.handle_shell_surfaces(m).await,
            MessageInternal::ParentLayoutChanged(layout) => {
                self.handle_parent_layout_changed(layout)
            }
            m @ (MessageInternal::ConfigUpdated { .. }
            | MessageInternal::ThemeUpdated { .. }
            | MessageInternal::FontSetChanged(_)) => self.handle_config(m).await,
        }
    }

    // --- E0 helpers -----------------------------------------------------

    /// The tile owning `koid`, i.e. the window whose `ViewRef` has that koid.
    /// This is the whole of `WindowSelf`'s access control: a koid that does
    /// not resolve to a live window is not a window the caller may act on.
    pub(crate) fn tile_for_koid(&self, koid: u64) -> Option<TileId> {
        self.tiles.iter().find_map(|(id, tile)| {
            let vr = tile.view_ref.as_ref()?;
            let tile_koid = vr.reference.as_handle_ref().koid().ok()?;
            (tile_koid.raw_koid() == koid).then(|| id.clone())
        })
    }

    /// C6c: the wire-form state of the window owning `koid`, or `None` if the
    /// koid does not name a live window.
    pub(crate) fn wire_state_of_koid(&self, koid: u64) -> Option<fwin::WindowState> {
        let id = self.tile_for_koid(koid)?;
        Some(crate::window_service::window_state_to_fidl(self.model.state_of(&id)))
    }

    /// G1 — the Flatland content scale for one window, or `None` for "hand it
    /// the device rect unchanged".
    ///
    /// `None` for a client that scales itself (it called
    /// `WindowSelf.WatchScale`), for a unit desktop scale, and for
    /// `content_mode = "none"` — which is the default, so this answers `None`
    /// for everything until an operator asks otherwise (design D3).
    pub(crate) fn content_scale(&self, id: &TileId) -> Option<f32> {
        let aware = self.koid_of_tile(id).map(|k| self.views.is_scale_aware(k)).unwrap_or(false);
        crate::render::scale::content_scale_for(self.content_mode, self.ui_scale, aware)
    }

    /// The koid of `id`'s `ViewRef`, once it has resolved.
    pub(crate) fn koid_of_tile(&self, id: &TileId) -> Option<u64> {
        let vr = self.tiles.get(id)?.view_ref.as_ref()?;
        Some(vr.reference.as_handle_ref().koid().ok()?.raw_koid())
    }

    /// The koid of the window that currently holds focus, if any.
    pub(crate) fn focused_koid(&self) -> Option<u64> {
        let focused = self.model.focused()?;
        let vr = self.tiles.get(focused)?.view_ref.as_ref()?;
        Some(vr.reference.as_handle_ref().koid().ok()?.raw_koid())
    }

    /// B12a: take a window out of the scene graph -- **and out of everything
    /// that describes a window in the scene graph**.
    ///
    /// The one owner, because there are two detach sites and they are not the
    /// same kind of place. `layout_tiles` parks a window the layout has stopped
    /// listing; `complete_transition` parks one that `defers_park`, at the end
    /// of its animation, **with no layout following it**. The first FEMU passes
    /// found two separate symptoms of that asymmetry -- a stale
    /// `windows_detached` gauge, and an illegal `Inject()` fifteen seconds after
    /// a minimize -- and both were the layout doing follow-up work that the
    /// transition path did not.
    ///
    /// The follow-up is not optional. A detached view is outside the pointer
    /// injector's context hierarchy, so an `Inject()` naming it is a protocol
    /// error Scenic answers by closing the device channel -- and the router
    /// emits exactly that call, as the farewell `Remove` for a window the
    /// pointer was resting on. `Router::forget`'s returned action is therefore
    /// **discarded** here: its "must still be attempted" contract was written
    /// when a parked window was still in the tree.
    ///
    /// C6c's rule as construction: when two paths drive one verb, they call one
    /// function rather than each repeating its body.
    pub(crate) fn detach_window(&mut self, id: &TileId) {
        let parent = self.viewports_transform_id;
        match self.visuals.frames.get_mut(id) {
            Some(frame) if frame.is_attached() => frame.detach(&self.flatland, &parent),
            _ => return,
        }
        self.forget_pointer_target(id);
    }

    pub(crate) fn root_rect(&self) -> Rect {
        let size = self
            .layout_info
            .logical_size
            .unwrap_or(fidl_fuchsia_math::SizeU { width: 0, height: 0 });
        // E1: the TOML struts combined with every live shell surface's
        // exclusive zone, per edge, by MAX. Every A6/A2 consumer routes through
        // here, so a panel appearing or dying moves the maximize rect, the snap
        // rects, the cascade origin and the BSP root with no change of theirs.
        let struts = self.effective_struts();
        struts.apply(Rect { x: 0, y: 0, w: size.width, h: size.height })
    }

    /// The full display rect (ignoring struts) — used for fullscreen and
    /// as the reference for drag-to-edge snap detection.
    pub(crate) fn display_rect(&self) -> Rect {
        let size = self
            .layout_info
            .logical_size
            .unwrap_or(fidl_fuchsia_math::SizeU { width: 0, height: 0 });
        Rect { x: 0, y: 0, w: size.width, h: size.height }
    }

    /// The focused window, if it exists and is floating (A6 state
    /// transitions only apply to floating windows; in the opt-in global
    /// tiling mode they are no-ops).
    pub(crate) fn focused_floating_id(&self) -> Option<TileId> {
        let id = self.model.focused()?.clone();
        if self.model.is_floating(&id) { Some(id) } else { None }
    }
}
