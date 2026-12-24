// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Window manager bring-up: Flatland scene setup, shared chrome textures,
//! input/event pumps, and initial settings/theme load.

use anyhow::{Context, Error};
use fidl_fuchsia_session_scene as scene;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_pointer as ui_pointer;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_scenic::ViewRefPair;
use fuchsia_scenic::flatland::{IdGenerator, ViewCreationTokenPair};
use futures::channel::mpsc::UnboundedSender;
use log::{error, info, warn};
use std::collections::HashMap;

use crate::grabs::Grab;
use crate::layout::WorkspaceSet;
use crate::listeners::{
    spawn_flatland_event_pump, spawn_focus_chain_listener, spawn_keyboard_listener,
};
use crate::snapshot::WindowIdRegistry;
use crate::window_service::Observers;
use crate::wm::*;
use crate::{ChromeConfig, chrome, pointer};

impl CamelliaWm {
    pub async fn new(
        internal_sender: UnboundedSender<MessageInternal>,
        inspect: WmInspect,
    ) -> Result<CamelliaWm, Error> {
        // Pattern copied from tiling_wm: the present_root_view future has to
        // be started before we await it, because scene_manager replies to
        // PresentRootView only after our ViewProvider responds to CreateView2.
        let scene_manager = connect_to_protocol::<scene::ManagerMarker>()
            .expect("failed to connect to fuchsia.session.scene.Manager");

        let ViewCreationTokenPair { view_creation_token, viewport_creation_token } =
            ViewCreationTokenPair::new()?;
        let fut = scene_manager.present_root_view(viewport_creation_token);
        let wm = Self::create_wm(view_creation_token, internal_sender, inspect).await?;
        let _ = fut.await?;
        Ok(wm)
    }

    async fn create_wm(
        view_creation_token: ui_views::ViewCreationToken,
        internal_sender: UnboundedSender<MessageInternal>,
        inspect: WmInspect,
    ) -> Result<CamelliaWm, Error> {
        // G1: the UI scale, read before anything is allocated. The cursor
        // atlas is rasterized once, here, and a stretched cursor would be the
        // only blurry thing on the desktop. `load_config` reads the same file
        // again at the end of bring-up and is the one that reports on it.
        //
        // G3: the configuration is a hanging get on the settings provider, and
        // the first snapshot is awaited here, bounded, exactly as a client
        // awaits `WatchScale`. No provider means the compiled-in defaults.
        let (settings, first) = crate::settings::SettingsClient::connect_and_fetch().await;
        let config_text: String = match first {
            Some(doc) => doc.text,
            None => default_config_text().to_string(),
        };
        let (theme_client, first_theme, first_fonts) =
            crate::settings::ThemeClient::connect_and_fetch().await;
        let scale_cfg = read_scale_config(Some(&config_text));
        let ui_scale = scale_cfg.ui_scale();

        let flatland = connect_to_protocol::<ui_comp::FlatlandMarker>()
            .expect("failed to connect to fuchsia.ui.composition.Flatland");
        flatland.set_debug_name("CamelliaWM")?;

        let mut id_generator = IdGenerator::new();

        let root_transform_id = id_generator.next_transform_id();
        flatland.create_transform(&root_transform_id)?;
        flatland.set_root_transform(&root_transform_id)?;

        // The desktop backdrop, attached **first** so it sits below every
        // window, all chrome and the cursor. Flatland draws children in
        // attachment order, so "first child" is the whole of the z-order
        // statement.
        let desktop_background = crate::desktop::DesktopBackground::new(
            &flatland,
            &mut id_generator,
            parse_hex_color(&default_background_color())
                .unwrap_or(crate::chrome::Rgba::opaque(0x80, 0x80, 0x80)),
            1,
            1,
        )?;
        flatland.add_child(&root_transform_id, &desktop_background.transform_id)?;
        // U5 fix 2: created now, attached only under the curtain.
        let curtain_fill = crate::desktop::DesktopBackground::new(
            &flatland,
            &mut id_generator,
            crate::curtain::FILL,
            1,
            1,
        )?;
        flatland.set_infinite_hit_region(
            &curtain_fill.transform_id,
            ui_comp::HitTestInteraction::Default,
        )?;

        // F3: the screen-off fill, created now and attached (last under the
        // root, above everything) only while the screen is off.
        let screen_fill = crate::desktop::DesktopBackground::new(
            &flatland,
            &mut id_generator,
            crate::screen_power::FILL,
            1,
            1,
        )?;
        flatland.set_infinite_hit_region(
            &screen_fill.transform_id,
            ui_comp::HitTestInteraction::Default,
        )?;

        // Sub-tree for child viewports. Chrome will be attached as a
        // later sibling so it composites above viewports.
        let viewports_transform_id = id_generator.next_transform_id();
        flatland.create_transform(&viewports_transform_id)?;
        flatland.add_child(&root_transform_id, &viewports_transform_id)?;

        let (parent_viewport_watcher, parent_viewport_watcher_request) =
            fidl::endpoints::create_proxy::<ui_comp::ParentViewportWatcherMarker>();
        let (view_focuser, view_focuser_request) =
            fidl::endpoints::create_proxy::<ui_views::FocuserMarker>();
        let (mouse_source, mouse_source_request) =
            fidl::endpoints::create_proxy::<ui_pointer::MouseSourceMarker>();
        let (touch_source, touch_source_request) =
            fidl::endpoints::create_proxy::<ui_pointer::TouchSourceMarker>();

        let viewref_pair = ViewRefPair::new()?;
        let wm_view_ref = fuchsia_scenic::duplicate_view_ref(&viewref_pair.view_ref)?;
        let wm_view_ref_for_struct = fuchsia_scenic::duplicate_view_ref(&viewref_pair.view_ref)?;
        let view_identity = ui_views::ViewIdentityOnCreation::from(viewref_pair);

        let view_bound_protocols = ui_comp::ViewBoundProtocols {
            view_focuser: Some(view_focuser_request),
            mouse_source: Some(mouse_source_request),
            touch_source: Some(touch_source_request),
            ..Default::default()
        };
        flatland.create_view2(
            view_creation_token,
            view_identity,
            view_bound_protocols,
            parent_viewport_watcher_request,
        )?;

        // Pump events from the WM's own view into our message channel.
        // Scenic delivers events to the deepest view, so this stream
        // only carries events that hit chrome regions (outside child
        // viewports).
        pointer::spawn_mouse_pump(mouse_source, internal_sender.clone());
        pointer::spawn_touch_pump(touch_source, internal_sender.clone());

        spawn_keyboard_listener(wm_view_ref, internal_sender.clone());
        spawn_focus_chain_listener(internal_sender.clone());
        // Track present credits so drag-driven redraws don't over-present.
        spawn_flatland_event_pump(flatland.take_event_stream(), internal_sender.clone());

        // Inaugural present. This spends Scenic's implicit initial credit;
        // the struct starts at present_credits = 0 and refills via the
        // OnNextFrameBegin pump above.
        flatland.present(ui_comp::PresentArgs {
            requested_presentation_time: Some(0),
            ..Default::default()
        })?;

        let layout_info = parent_viewport_watcher.get_layout().await?;
        Self::watch_layout(parent_viewport_watcher, internal_sender.clone());

        let mut layout_info = layout_info;
        let logical =
            Self::compensate_device_pixel_ratio(&flatland, &root_transform_id, &mut layout_info)?;

        // K2b: fetch the chrome typefaces before the chrome surface exists, so
        // the font system is ready ahead of the first raster. Degrades to an
        // empty database (one WARN from camellia_fonts) if the capability is
        // unrouted; nothing below depends on it succeeding.
        let chrome_fonts = crate::chrome_fonts::ChromeFonts::load().await;
        // K4d: follow installs and removals. The handler re-fetches; the
        // listener only says that something changed.
        if chrome_fonts.follows_library() {
            let sender = internal_sender.clone();
            crate::scope::feeds().spawn_local(camellia_fonts::watch_font_set(move |change| {
                let _ = sender.unbounded_send(MessageInternal::FontSetChanged(change));
                std::future::ready(())
            }));
        }

        let allocator_proxy = connect_to_protocol::<ui_comp::AllocatorMarker>()
            .expect("failed to connect to fuchsia.ui.composition.Allocator");
        // B33: no buffer behind it any more -- a transform, the hit regions and
        // a filled-rect preview.
        let chrome_layer = chrome::ChromeLayer::new(&flatland, &mut id_generator)?;
        // Chrome composites on top of viewports: attach after viewports
        // are added (and we make sure to keep it as the last child of
        // root_transform when new tile transforms are appended below).
        flatland
            .add_child(&root_transform_id, &chrome_layer.transform_id)
            .context("attach chrome transform to root")?;

        let SharedTextures {
            drag_icon,
            cursor,
            shadow_geom,
            shadow_texture,
            popup_shadow_geom,
            popup_shadow_texture,
            ring_style,
            ring_texture,
            chip_texture,
            display_corners,
        } = init_shared_textures(
            &flatland,
            &allocator_proxy,
            &mut id_generator,
            &root_transform_id,
            &viewports_transform_id,
            ui_scale,
        )
        .await?;

        // G4.2: the pointer interposer. Optional capability — absent, this is a
        // no-op and pointer routing stays chrome-only (the documented G4
        // fallback).
        let mut interposer = crate::injector::Interposer::new();
        interposer.set_viewport(logical.width.max(1) as f32, logical.height.max(1) as f32);

        // Keyboard-first: claim Scenic focus for the WM root up front so we
        // receive key events immediately, and so a session-restart race (a
        // restored element grabbing focus before we have its view_ref) is
        // corrected from the very first focus change. Best-effort; the
        // FocusChanged handler maintains the invariant thereafter.
        if let Ok(dup) = fuchsia_scenic::duplicate_view_ref(&wm_view_ref_for_struct) {
            let result = view_focuser.request_focus(dup);
            crate::scope::jobs().spawn_local(async move {
                if let Err(e) = result.await {
                    warn!("initial request_focus to WM root failed: {e:?}");
                }
            });
        }

        let mut wm = CamelliaWm {
            internal_sender,
            flatland,
            id_generator,
            view_focuser,
            wm_view_ref: wm_view_ref_for_struct,
            root_transform_id,
            viewports_transform_id,
            layout_info,
            tiles: HashMap::new(),
            // A9: workspace count is applied from config in load_config below;
            // start with a single workspace so the WM is usable if config load
            // fails.
            model: WorkspaceSet::new(1),
            chrome: ChromeConfig::default(),
            window_store: std::cell::RefCell::new(crate::window_store::WindowStore::open()),
            views: crate::view_registry::ViewRegistry::new(),
            allocator: allocator_proxy,
            ui_scale,
            content_mode: scale_cfg.mode(),
            // The inaugural present in create_wm spent Scenic's initial
            // credit; the scheduler starts at 0 credits and refills via
            // OnNextFrameBegin.
            present_sched: crate::render::present::PresentScheduler::new(),
            config: AppConfig::default(),
            metrics: crate::render::metrics::WmMetrics::new(),
            liveness: crate::render::watchdog::LivenessWatchdog::new(),
            intl_inspect: crate::intl::IntlInspect::new(
                fuchsia_inspect::component::inspector().root(),
            ),
            inspect,
            base_config: AppConfig::default(),
            // E1: connected once at bring-up. Optional in the same sense as the
            // injector and the font provider: an unrouted capability costs the
            // shell fleet, not the desktop.
            realm: crate::shell::connect_realm(),
            backdrop: BackdropState {
                desktop_background,
                curtain_fill,
                curtain_fill_attached: false,
                screen_off: false,
                screen_fill,
                screen_swallow: Default::default(),
                desktop_color: parse_hex_color(&default_background_color())
                    .unwrap_or(crate::chrome::Rgba::opaque(0x80, 0x80, 0x80)),
            },
            visuals: VisualsState {
                chrome_layer,
                chrome_fonts,
                rendered_titles: HashMap::new(),
                rendered_focus: HashMap::new(),
                rendered_caps: HashMap::new(),
                chrome_restyle_pending: false,
                chrome_tiles: HashMap::new(),
                corner_mask: crate::render::corners::quadrant_mask(
                    crate::viewport::DEFAULT_CORNER_RADIUS,
                ),
                shadow_texture,
                shadows: HashMap::new(),
                shadow_geometry: shadow_geom,
                shadow_refresh_pending: false,
                ring_texture,
                rings: HashMap::new(),
                chip_texture,
                display_corners,
                chips: HashMap::new(),
                frames: HashMap::new(),
                ring_style,
                ring_refresh_pending: false,
                prev_placements: Vec::new(),
                theme_chrome: None,
                theme_fonts: None,
            },
            pointer: PointerState {
                grab: Grab::None,
                cursor,
                hover: crate::render::hover::HoverTracker::new(),
                router: crate::render::injection::Router::new(),
                interposer,
                mouse_buttons: 0,
                double_click: crate::render::clicks::DoubleClickTracker::new(),
                pending_restore_drag: None,
                pending_swap_drag: None,
                grab_button: None,
                last_mouse_sample: None,
                infinite_hit_region: false,
                pointer_ring: crate::render::resample::SampleRing::new(),
                resample_cfg: crate::render::resample::ResampleConfig::default(),
                drag_dirty: false,
                cursor_motion_pending: false,
                grab_armed: false,
                pending_snap: None,
                hidden_by_typing: false,
                cursor_source: crate::render::hover::CursorSource::Default,
                spinner_since_ns: None,
            },
            dnd: DragState {
                drag: None,
                drag_seq: 0,
                drag_targets: Default::default(),
                drag_icon,
                drop_watch: Default::default(),
            },
            kbd: KeyboardState {
                client_listeners: HashMap::new(),
                resize_mode: false,
                mod_pressed: false,
                layouts: crate::render::keyboard_layout::Selection::new(&[], None).0,
                compose: crate::render::keyboard_layout::Compose::default(),
                key_forward: crate::render::key_forward::ForwardLedger::new(),
            },
            focus: FocusState {
                focus_levels: HashMap::new(),
                focus_targets: HashMap::new(),
                minimize_stack: Vec::new(),
                mru: crate::layout::mru::MruOrder::new(),
                cycle: None,
                attention: std::collections::HashSet::new(),
            },
            motion: MotionState {
                swap_raise: None,
                relayout_after_transition: false,
                tweener: crate::render::animate::Tweener::new(),
                anim_ticks: Vec::new(),
                tiling_mode: false,
                pre_tile_states: HashMap::new(),
                pre_tile_z: Vec::new(),
                z_pin: HashMap::new(),
                laid_out_rects: HashMap::new(),
                laid_out_z: HashMap::new(),
                window_stack: Vec::new(),
                stack: Vec::new(),
                transitions: HashMap::new(),
            },
            shell: ShellState {
                surfaces: HashMap::new(),
                order: Vec::new(),
                keyboard: None,
                pending_properties: Vec::new(),
                pending: HashMap::new(),
                settings_tile: None,
                store_tile: None,
                about_tile: None,
                monitor_tile: None,
                sync_pending: false,
            },
            popups: PopupState {
                surfaces: HashMap::new(),
                tree: crate::layout::popup::PopupTree::new(),
                hosted: crate::layout::hosted::HostedSurfaces::new(),
                installed_hosted: std::collections::HashSet::new(),
                shadow_texture: popup_shadow_texture,
                shadow_geometry: popup_shadow_geom,
            },
            session: SessionState {
                close_apps: None,
                close_app_runs: Vec::new(),
                account: None,
                user_state_account: None,
                session_state: None,
                accounts_absent: false,
                accounts_gone_at: None,
                last_input: zx::MonotonicInstant::get(),
                idle_lock_sent: false,
                keep_screen_on: None,
                intl: Default::default(),
            },
            lifecycle: LifecycleState {
                pending_initial_state: HashMap::new(),
                window_ids: WindowIdRegistry::new(),
                observers: Observers::new(),
                published_fingerprint: None,
                toplevel_counts: HashMap::new(),
                toplevel_owner: HashMap::new(),
                pending_open: std::collections::HashSet::new(),
                content_presented: std::collections::HashSet::new(),
                pending_closes: HashMap::new(),
                pings: Default::default(),
                starting_another: Default::default(),
                close_replies: HashMap::new(),
                pending_shutdown: std::collections::HashSet::new(),
            },
        };

        // A12: the last layout the user chose, honoured by the first
        // `reapply_config` below if the configuration still installs it.
        if let Some(active) = Self::load_persisted_layout() {
            wm.kbd.layouts = crate::render::keyboard_layout::Selection::new(
                std::slice::from_ref(&active),
                Some(&active),
            )
            .0;
            info!("A12: persisted keyboard layout {active:?}");
        }

        // G3: the theme is overlaid at the first apply, so the desktop never
        // paints the fallback look and then flips.
        wm.visuals.theme_chrome = first_theme;
        wm.visuals.theme_fonts = first_fonts;
        if let Err(e) = wm.apply_config_text(&config_text) {
            error!("G3: the first configuration was rejected ({e:?}); applying the defaults");
            if let Err(e) = wm.apply_config_text(default_config_text()) {
                error!("G3: the compiled-in defaults do not apply either: {e:?}");
            }
        }
        // G8a: the gate's section, before the first launch waits on it.
        let _ = wm.session.intl.on_config(
            crate::layout::intl_gate::section(&config_text),
            crate::shell::now_ms() as u64,
        );
        // Every later snapshot arrives as a message.
        if let Some(settings) = settings {
            settings.start_pump(wm.internal_sender.clone());
        }
        if let Some(theme_client) = theme_client {
            theme_client.start_pump(wm.internal_sender.clone());
        }
        // G4b: the bring-up atlas, before any size change replaces it.
        if let Some(c) = wm.pointer.cursor.as_ref() {
            wm.inspect.set_cursor_atlas(c.size().name(), c.cell_px(), c.raster_ns());
        }

        Ok(wm)
    }

    /// G1 — undo the platform's device pixel ratio, so the window manager
    /// always renders 1:1 with physical pixels.
    ///
    /// `LayoutInfo.device_pixel_ratio` is **not** a per-view number and never
    /// was: Scenic holds one global value taken from the display
    /// (`link_system.cc:32`, `:270-286`, with an in-tree TODO saying so) and
    /// applies it as a scale at the display root (`flatland_display.cc:176`).
    /// If it is 2, every pixel the WM draws is doubled by the compositor —
    /// which is precisely the blur G1 exists to prevent — and the WM is handed
    /// a *logical* size half the display's.
    ///
    /// So the WM scales its own root by `1/dpr` and works in the display's
    /// pixel grid, where chrome is baked at exactly the size it is scanned
    /// out. The operator's `[scale] factor` is then the only scale that shows
    /// (design D2), and a Camellia client must ignore `device_pixel_ratio`
    /// entirely, because after this it describes a transform that is no longer
    /// in its ancestry.
    ///
    /// A no-op at 1.0, which is what `workbench_eng.x64` reports today.
    fn compensate_device_pixel_ratio(
        flatland: &ui_comp::FlatlandProxy,
        root_transform_id: &ui_comp::TransformId,
        layout_info: &mut ui_comp::LayoutInfo,
    ) -> Result<fidl_fuchsia_math::SizeU, Error> {
        let logical =
            layout_info.logical_size.unwrap_or(fidl_fuchsia_math::SizeU { width: 1, height: 1 });
        let dpr =
            layout_info.device_pixel_ratio.unwrap_or(fidl_fuchsia_math::VecF { x: 1.0, y: 1.0 });
        let usable = |v: f32| v.is_finite() && v > 0.0;
        if !usable(dpr.x) || !usable(dpr.y) || (dpr.x == 1.0 && dpr.y == 1.0) {
            return Ok(logical);
        }
        let device = fidl_fuchsia_math::SizeU {
            width: (logical.width as f32 * dpr.x).round().max(1.0) as u32,
            height: (logical.height as f32 * dpr.y).round().max(1.0) as u32,
        };
        flatland.set_scale(
            root_transform_id,
            &fidl_fuchsia_math::VecF { x: 1.0 / dpr.x, y: 1.0 / dpr.y },
        )?;
        layout_info.logical_size = Some(device);
        info!(
            "G1: display device_pixel_ratio {}x{}; compensated on the WM root, working in \
             {}x{} device pixels",
            dpr.x, dpr.y, device.width, device.height
        );
        Ok(device)
    }

    pub(crate) fn handle_parent_layout_changed(
        &mut self,
        mut layout_info: ui_comp::LayoutInfo,
    ) -> Result<(), Error> {
        let logical = Self::compensate_device_pixel_ratio(
            &self.flatland,
            &self.root_transform_id,
            &mut layout_info,
        )?;
        self.layout_info = layout_info;
        self.pointer
            .interposer
            .set_viewport(logical.width.max(1) as f32, logical.height.max(1) as f32);
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    pub(crate) fn watch_layout(
        watcher: ui_comp::ParentViewportWatcherProxy,
        internal_sender: UnboundedSender<MessageInternal>,
    ) {
        crate::scope::feeds().spawn_local(async move {
            while let Ok(layout) = watcher.get_layout().await {
                info!("Parent layout changed: {:?}", layout);
                if internal_sender
                    .unbounded_send(MessageInternal::ParentLayoutChanged(layout))
                    .is_err()
                {
                    break;
                }
            }
        });
    }
}

struct SharedTextures {
    drag_icon: Option<crate::drag_icon::DragIcon>,
    cursor: Option<crate::cursor::Cursor>,
    shadow_geom: crate::render::shadow::ShadowGeometry,
    shadow_texture: Option<crate::shadow_tile::ShadowTexture>,
    popup_shadow_geom: crate::render::shadow::ShadowGeometry,
    popup_shadow_texture: Option<crate::shadow_tile::ShadowTexture>,
    ring_style: crate::render::ring::RingStyle,
    ring_texture: Option<crate::ring_tile::RingTexture>,
    chip_texture: Option<crate::chip_tile::ChipTexture>,
    display_corners: Option<crate::display_corners::DisplayCorners>,
}

/// Allocate and attach the WM's shared textures (drag icon, cursor, window and
/// popup shadows, accent ring, hover chips, and rounded display corners). Each
/// texture degrades gracefully to `None` if its allocation fails.
async fn init_shared_textures(
    flatland: &ui_comp::FlatlandProxy,
    allocator_proxy: &ui_comp::AllocatorProxy,
    id_generator: &mut IdGenerator,
    root_transform_id: &ui_comp::TransformId,
    viewports_transform_id: &ui_comp::TransformId,
    ui_scale: crate::render::scale::UiScale,
) -> Result<SharedTextures, Error> {
    let drag_icon =
        match crate::drag_icon::DragIcon::new(flatland, allocator_proxy, id_generator).await {
            Ok(icon) => {
                flatland
                    .add_child(root_transform_id, icon.transform_id())
                    .context("attach drag icon transform to root")?;
                Some(icon)
            }
            Err(e) => {
                warn!("S6d: drag icon bring-up failed ({e:?}); drags show no icon");
                None
            }
        };

    // G4b: drawn at the packaged default size; the configuration's
    // `input.pointer_size` arrives with the first settings answer and redraws
    // it then if it differs.
    let cursor = match crate::cursor::Cursor::new(
        flatland,
        allocator_proxy,
        id_generator,
        crate::render::cursor_shapes::PointerSize::default(),
        ui_scale.get(),
    )
    .await
    {
        Ok(c) => {
            info!(
                "G4b: cursor atlas drawn from SVG in {:.2} ms ({} cells of {} px)",
                c.raster_ns() as f64 / 1.0e6,
                crate::render::cursor_shapes::atlas_keys().len(),
                c.cell_px()
            );
            flatland
                .add_child(root_transform_id, &c.transform_id)
                .context("attach cursor transform to root")?;
            Some(c)
        }
        Err(e) => {
            warn!("G4: cursor bring-up failed ({e:?}); running without a WM cursor");
            None
        }
    };

    let shadow_geom = crate::render::shadow::clamp_geometry(
        default_shadow_margin(),
        default_corner_radius(),
        default_shadow_offset_y(),
    );
    let shadow_texture = match crate::shadow_tile::ShadowTexture::new(
        allocator_proxy,
        crate::render::shadow::max_geometry(),
        shadow_geom,
        parse_hex_color(&default_shadow_color()).unwrap_or(crate::chrome::Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        }),
        default_shadow_offset_y(),
    )
    .await
    {
        Ok(t) => {
            info!(
                "C3: shadow texture blurred in {:.2} ms ({}x{} buffer, margin {})",
                t.raster_ns as f64 / 1.0e6,
                t.size(),
                t.size(),
                shadow_geom.margin()
            );
            Some(t)
        }
        Err(e) => {
            warn!("C3: shadow texture bring-up failed ({e:?}); running without shadows");
            None
        }
    };

    let popup_shadow_geom = crate::render::shadow::clamp_geometry(
        default_shadow_margin(),
        default_popup_corner_radius(),
        default_shadow_offset_y(),
    );
    let popup_shadow_texture = match crate::shadow_tile::ShadowTexture::new(
        allocator_proxy,
        crate::render::shadow::max_geometry(),
        popup_shadow_geom,
        parse_hex_color(&default_shadow_color()).unwrap_or(crate::chrome::Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        }),
        default_shadow_offset_y(),
    )
    .await
    {
        Ok(t) => {
            info!(
                "A8: popup shadow texture blurred in {:.2} ms (radius {})",
                t.raster_ns as f64 / 1.0e6,
                default_popup_corner_radius()
            );
            Some(t)
        }
        Err(e) => {
            warn!("A8: popup shadow bring-up failed ({e:?}); popups will cast none");
            None
        }
    };

    let ring_style =
        crate::render::ring::RingStyle::new(default_ring_width(), default_corner_radius());
    let ring_texture = match crate::ring_tile::RingTexture::new(
        allocator_proxy,
        crate::render::ring::RingStyle::max(),
        ring_style,
        parse_hex_color(&default_ring_focused_color())
            .unwrap_or(crate::chrome::Rgba::opaque(0xcb, 0xa6, 0xf7)),
        parse_hex_color(&default_ring_muted_color())
            .unwrap_or(crate::chrome::Rgba::opaque(0x45, 0x47, 0x5a)),
    )
    .await
    {
        Ok(t) => {
            let (w, h) = t.size();
            info!(
                "C5: ring texture drawn in {:.2} ms ({w}x{h} buffer, width {})",
                t.raster_ns as f64 / 1.0e6,
                ring_style.width
            );
            Some(t)
        }
        Err(e) => {
            warn!("C5: ring texture bring-up failed ({e:?}); running without accent rings");
            None
        }
    };

    let chip_style =
        crate::render::chip::ChipStyle {
            size: default_close_button_size(),
            radius: default_control_radius(),
            colour: parse_hex_color(&default_control_hover_color())
                .unwrap_or(crate::chrome::Rgba { r: 0x8b, g: 0x8b, b: 0x8b, a: 0x33 }),
        };
    let chip_texture = match crate::chip_tile::ChipTexture::new(allocator_proxy, chip_style).await {
        Ok(t) => Some(t),
        Err(e) => {
            warn!("C8: chip texture bring-up failed ({e:?}); running without hover highlights");
            None
        }
    };

    let display_corners =
        match crate::display_corners::DisplayCorners::new(allocator_proxy, flatland, id_generator)
            .await
        {
            Ok(c) => {
                flatland.add_child(viewports_transform_id, &c.transform_id)?;
                Some(c)
            }
            Err(e) => {
                warn!("C21: display corners bring-up failed ({e:?}); square corners");
                None
            }
        };

    Ok(SharedTextures {
        drag_icon,
        cursor,
        shadow_geom,
        shadow_texture,
        popup_shadow_geom,
        popup_shadow_texture,
        ring_style,
        ring_texture,
        chip_texture,
        display_corners,
    })
}
