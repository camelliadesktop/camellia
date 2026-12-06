// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! E1 — shell-surface embedding: the Flatland + component-framework half.
//!
//! The window manager's **second view class**. An app window is launched by
//! the session's element manager, lives in a [`crate::layout::Workspace`],
//! wears chrome, and is arranged by the layout engine. A *shell surface* is
//! launched by the WM itself into its own `shell` collection, is anchored to a
//! screen edge in a non-App stacking band (A7), reserves a strut that shrinks
//! the work area, and has no chrome, no state and no workspace at all.
//!
//! The decisions are pure and live in [`crate::layout::shell`]; this module
//! executes them:
//!
//! - **launch** — `CreateChild` into the collection, `OpenExposedDir`, then
//!   `fuchsia.ui.app.ViewProvider.CreateView2` with a token pair the WM mints.
//!   That is the contract every Camellia client already implements, so a shell
//!   surface needs nothing a window does not.
//! - **embed** — one Flatland transform carrying the anchored position, with
//!   one viewport under it. No frame, no title tile, no ring, no shadow.
//! - **death** — the `ChildViewWatcher` channel closing, pumped rather than
//!   awaited once (the B8 lesson), then a backoff relaunch.
//!
//! Design: [documentation/e1_shell_surface_embedding.md](../../documentation/e1_shell_surface_embedding.md) §7.

use anyhow::{Context, Error};
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_io as fio;
use fidl_fuchsia_ui_app as ui_app;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_scenic::flatland::ViewCreationTokenPair;
use futures::channel::mpsc::UnboundedSender;
use log::{error, info, warn};

use crate::layout::autohide::{self, Autohide, Millis, Visible};
use crate::layout::shell::{
    self, RelaunchPolicy, ShellSize, ShellSurfaceSpec, Struts, SurfaceAction,
};
use crate::layout::{Layer, Rect, TileId, WindowMode};
use crate::render::decorations::DecorationMode;
use crate::render::hover::HitWindow;
use crate::wm::{CamelliaWm, MessageInternal};

/// The collection in `camellia_wm.cml` that shell surfaces are created in.
/// WM-owned rather than session-owned on purpose: it is what makes E0's
/// privilege split (`WindowManager` reaches shell components only) a fact of
/// the component graph instead of a check inside the WM.
pub(crate) const SHELL_COLLECTION: &str = "shell";

/// The live shell surfaces as pointer targets, split by whether their band is
/// above or below the app windows (G5).
#[derive(Default)]
pub(crate) struct ShellHitWindows {
    /// `Top` and `Overlay`: consulted before the windows.
    pub(crate) above: Vec<HitWindow>,
    /// `Background` and `Bottom`: consulted after them.
    pub(crate) below: Vec<HitWindow>,
}

/// One embedded shell surface.
pub(crate) struct ShellSurface {
    /// What is in force: the configured entry with the surface's own
    /// accepted requests folded in (E6). Everything that places, stacks,
    /// routes or hit-tests the surface reads this.
    pub(crate) spec: ShellSurfaceSpec,
    /// E6: the machine's entry as configured -- what a reload compares, and
    /// whose [`ShellSurfaceSpec::ceiling`] bounds the surface's requests.
    pub(crate) configured: ShellSurfaceSpec,
    /// Name of the child component inside [`SHELL_COLLECTION`].
    pub(crate) child_name: String,
    /// Position-carrying transform; the viewport is its only child.
    pub(crate) transform_id: ui_comp::TransformId,
    pub(crate) viewport_transform_id: ui_comp::TransformId,
    pub(crate) viewport_content_id: ui_comp::ContentId,
    /// Resolved by the `ChildViewWatcher` pump. `None` means the surface is
    /// not live: it reserves no strut, is not a pointer target, and is not
    /// drawn.
    pub(crate) view_ref: Option<ui_views::ViewRef>,
    /// Monotonic nanoseconds at launch, for the backoff's healthy-uptime test.
    pub(crate) started_at_ns: i64,
    pub(crate) policy: RelaunchPolicy,
    /// The rect last pushed to Flatland, so a layout pass that changes nothing
    /// issues no calls.
    pub(crate) applied_rect: Option<Rect>,
    /// E2: the window-manager-painted background, a Flatland filled rect
    /// beneath the client's viewport. `None` when the spec asks for none.
    pub(crate) background: Option<ShellBackground>,
    /// E3: the size the client reported with `WindowSelf.SetShellSize`, in
    /// device pixels. `None` is E1's full-edge strip.
    pub(crate) reported: Option<ShellSize>,
    /// E3: the slide's contribution to the position. `applied_rect` is the
    /// layout's and this is the animation's; they sum to one translation
    /// (D2 SS8.1's separation, so a layout mid-slide cannot stomp the tween).
    pub(crate) anim_offset: (i32, i32),
    /// The translation last pushed to Flatland.
    pub(crate) applied_translation: Option<(i32, i32)>,
    /// E3: the auto-hide state machine. A no-op under `never`.
    pub(crate) autohide: Autohide,
    /// E4: a toggleable surface's logical state -- keys, the hit list, the
    /// injector ledger and `WatchShellVisible` all read it. A hidden
    /// toggleable surface stays **attached** (Flatland links a viewport only
    /// when it is reachable from the root, so a detached surface's view
    /// would never resolve) but sits parked at (-20000, -20000) at opacity 0,
    /// which no pointer sample can reach. A non-toggleable surface is always
    /// shown.
    pub(crate) shown: bool,
    /// E4: a fade-out is in flight: still placed, not yet parked.
    pub(crate) fading: bool,
    /// DEBT14: owns this surface's view watcher and autohide timer.
    pub(crate) scope: fasync::Scope,
}

impl ShellSurface {
    /// The rect the surface is drawn at right now: the layout's rect moved
    /// by the slide. What the hit list and the popup anchor must use.
    pub(crate) fn visual_rect(&self) -> Option<Rect> {
        let r = self.applied_rect?;
        Some(Rect { x: r.x + self.anim_offset.0, y: r.y + self.anim_offset.1, w: r.w, h: r.h })
    }

    /// The spec with the reported depth folded in -- what every
    /// depth-derived quantity must read.
    pub(crate) fn effective_spec(&self) -> ShellSurfaceSpec {
        self.spec.with_reported(self.reported)
    }

    fn reported_length(&self) -> Option<u32> {
        self.reported.map(|r| r.length(self.spec.anchor()))
    }
}

/// Monotonic milliseconds, the autohide machine's clock.
pub(crate) fn now_ms() -> Millis {
    zx::MonotonicInstant::get().into_nanos() / 1_000_000
}

/// How long the dock's slide takes, before `duration_scale`.
const SLIDE_MS: f32 = 200.0;

/// A shell surface's solid backdrop: `desktop.rs`'s mechanism, per surface.
///
/// A filled rect has no buffer, no VMO and no raster, so this costs one
/// transform and one `SetSolidFill` per colour or size change. It exists so
/// the colour can live in `camellia.toml`, which the client component cannot
/// read.
pub(crate) struct ShellBackground {
    pub(crate) transform_id: ui_comp::TransformId,
    content_id: ui_comp::ContentId,
    /// `SetSolidFill` carries colour *and* size, so both are cached together
    /// and one call re-applies whichever changed.
    applied: Option<(crate::chrome::Rgba, u32, u32)>,
}

impl ShellBackground {
    fn apply(
        &mut self,
        flatland: &ui_comp::FlatlandProxy,
        colour: crate::chrome::Rgba,
        width: u32,
        height: u32,
    ) -> Result<(), Error> {
        let want = (colour, width.max(1), height.max(1));
        if self.applied == Some(want) {
            return Ok(());
        }
        // C0 decision 8, exactly as `desktop.rs` states it: `SetSolidFill` has
        // no format attached and Scenic reads its floats as **linear**, unlike
        // an image buffer which is declared sRGB and decoded on sample.
        // Decision 7's byte reorder does *not* apply -- a `ColorRgba` has named
        // float fields and no byte order to get wrong.
        let lin = crate::render::color::srgb_to_linear;
        flatland
            .set_solid_fill(
                &self.content_id,
                &ui_comp::ColorRgba {
                    red: lin(colour.r),
                    green: lin(colour.g),
                    blue: lin(colour.b),
                    alpha: colour.a as f32 / 255.0,
                },
                &fidl_fuchsia_math::SizeU { width: want.1, height: want.2 },
            )
            .context("shell background SetSolidFill")?;
        self.applied = Some(want);
        Ok(())
    }
}

impl ShellSurface {
    /// The WM-wide id. Namespaced so a shell surface and a window can share one
    /// id type through the hover tracker, the pointer router and the injector
    /// without a second enum — and so it is unmistakable in a log or a trace.
    pub(crate) fn id_for(child_name: &str) -> TileId {
        TileId(format!("shell:{child_name}"))
    }

    pub(crate) fn id(&self) -> TileId {
        Self::id_for(&self.child_name)
    }

    pub(crate) fn is_live(&self) -> bool {
        self.view_ref.is_some()
    }

    /// E4: on screen -- live and shown. What the hit list and the injector
    /// ledger read; a hidden toggleable surface is neither.
    pub(crate) fn on_scene(&self) -> bool {
        self.is_live() && self.shown
    }

    pub(crate) fn koid(&self) -> Option<u64> {
        let vr = self.view_ref.as_ref()?;
        vr.reference.as_handle_ref().koid().map(|k| k.raw_koid()).ok()
    }
}

impl CamelliaWm {
    /// The work-area struts actually in force: the TOML values combined with
    /// every **live** surface's exclusive zone, per edge, by MAX.
    ///
    /// Read by `root_rect()`, which every existing consumer already routes
    /// through — A6's maximize/snap rects, A2's clamp, the cascade placement
    /// and the BSP root all follow with no change of their own.
    pub(crate) fn effective_struts(&self) -> Struts {
        let base = Struts::new(
            self.config.struts.top,
            self.config.struts.bottom,
            self.config.struts.left,
            self.config.struts.right,
        );
        let live = self
            .shell
            .surfaces
            .values()
            // E6: a hidden surface reserves nothing (it is parked).
            .filter(|s| s.is_live() && s.shown)
            .map(|s| (s.spec.anchor(), s.effective_spec().reserve()))
            .collect::<Vec<_>>();
        shell::effective_struts(base, live)
    }

    /// The specs of the currently embedded surfaces, in config order, for the
    /// two-pass placement that gives top and bottom the corners.
    fn shell_specs_in_order(&self) -> Vec<ShellSurfaceSpec> {
        self.shell
            .order
            .iter()
            .filter_map(|name| self.shell.surfaces.get(name))
            // E6: the entries as configured, so a surface's own changes are
            // never mistaken for a configuration change.
            .map(|s| s.configured.clone())
            .collect()
    }

    /// E3: the placement inputs -- each surface's spec with its reported
    /// depth folded in, and its reported length beside it.
    fn shell_placement_inputs(&self) -> (Vec<ShellSurfaceSpec>, Vec<Option<u32>>) {
        self.shell
            .order
            .iter()
            .filter_map(|name| self.shell.surfaces.get(name))
            .map(|s| (s.effective_spec(), s.reported_length()))
            .unzip()
    }

    /// E3: `[[shell_surface]]` plus the surface the `dock` section stands
    /// for. The one place the synthesis happens, so the diff, the order and
    /// the launch all see the same list.
    pub(crate) fn configured_shell_specs(&self) -> Vec<ShellSurfaceSpec> {
        let mut specs = self.config.shell_surfaces.clone();
        if let Some(dock) = self.config.dock.shell_spec() {
            specs.push(dock);
        }
        if let Some(launcher) = self.config.launcher.shell_spec() {
            specs.push(launcher);
        }
        if let Some(greeter) = self.config.greeter.shell_spec() {
            specs.push(greeter);
        }
        specs
    }

    /// U4: stop and relaunch every running shell surface, because the
    /// logged-in account changed and a surface may hold per-user state (U6).
    pub(crate) async fn relaunch_shell_fleet(&mut self) {
        // U5: not the greeter -- the account changes through it.
        for spec in self.shell_specs_in_order().into_iter().filter(|s| !s.greeter) {
            let name = shell::child_name(&spec);
            self.stop_shell_surface(&name).await;
            self.launch_shell_surface(spec).await;
        }
    }

    /// Reconcile the running surfaces against `[[shell_surface]]`.
    ///
    /// Driven from the message-loop funnel via `shell_sync_pending`, so every
    /// config reload reaches it and no future reload path can forget to.
    pub(crate) async fn sync_shell_surfaces(&mut self) {
        let old = self.shell_specs_in_order();
        let new = self.configured_shell_specs();
        let actions = shell::diff(&old, &new);
        if actions.is_empty() {
            return;
        }
        for action in actions {
            match action {
                SurfaceAction::Stop(name) => self.stop_shell_surface_detached(&name),
                SurfaceAction::Launch(spec) => self.launch_shell_surface(spec).await,
                SurfaceAction::Relaunch(spec) => {
                    self.stop_shell_surface(&shell::child_name(&spec)).await;
                    self.launch_shell_surface(spec).await;
                }
                SurfaceAction::Reconfigure(spec) => {
                    // The component keeps running; only its placement changes.
                    // This is what makes "edit `exclusive_zone` and watch the
                    // work area move" a live reload rather than a restart.
                    let name = shell::child_name(&spec);
                    if let Some(surface) = self.shell.surfaces.get_mut(&name) {
                        info!("E1: reconfiguring shell surface {name}");
                        let policy_changed = surface.spec.autohide() != spec.autohide()
                            || surface.spec.anchor() != spec.anchor();
                        // E6: the admin changed the rules; the surface's own
                        // changes are dropped with the old entry.
                        surface.configured = spec.clone();
                        surface.spec = spec;
                        surface.applied_rect = None;
                        if policy_changed {
                            // D8: a position change snaps, so the slide
                            // state is rebuilt rather than animated across:
                            // the machine is re-evaluated, any in-flight
                            // slide is retired, and the offset is set to
                            // what the new state says.
                            let (policy, anchor) = (surface.spec.autohide(), surface.spec.anchor());
                            let _ = surface.autohide.set_policy(policy, anchor, now_ms());
                            let state = surface.autohide.state();
                            let id = surface.id();
                            for kind in [
                                crate::render::animate::PropertyKind::TranslateX,
                                crate::render::animate::PropertyKind::TranslateY,
                            ] {
                                self.motion
                                    .tweener
                                    .cancel(&crate::render::animate::AnimId::new(id.clone(), kind));
                            }
                            self.snap_autohide_offset(&name);
                            let _ = self.inspect_dock_visible(&name, state);
                            self.arm_autohide_timer(&name);
                        }
                    }
                }
            }
        }
        // Config order is placement order (§7.3's two passes), so it is
        // re-derived from the new config rather than from insertion history.
        self.shell.order = self.configured_shell_specs().iter().map(shell::child_name).collect();
        let _ = self.layout_tiles();
        // G4b: a surface's `cursor` may have changed under the pointer.
        self.update_cursor();
        self.queue_present();
    }

    /// Create the child component, open its exposed directory, and embed the
    /// view it makes for us.
    ///
    /// Every failure is logged and dropped: a shell surface that will not start
    /// must never take the desktop with it (§1, crash containment).
    async fn launch_shell_surface(&mut self, spec: ShellSurfaceSpec) {
        let child_name = shell::child_name(&spec);
        info!("E1: launching shell surface {child_name} ({})", spec.url);

        let realm = match self.realm.as_ref() {
            Some(r) => r.clone(),
            None => {
                warn!("E1: fuchsia.component.Realm unavailable; cannot launch {child_name}");
                return;
            }
        };

        // Destroy first, always. A child name left behind by a previous WM
        // instance (a crash, a session restart that outlived us) would make
        // every CreateChild fail with INSTANCE_ALREADY_EXISTS, and the backoff
        // would then hide it behind a slow retry loop.
        let collection = spec.collection().to_string();
        let _ = destroy_child(&realm, &collection, &child_name).await;

        let child = fdecl::Child {
            name: Some(child_name.clone()),
            url: Some(spec.url.clone()),
            startup: Some(fdecl::StartupMode::Lazy),
            ..Default::default()
        };
        let created = realm
            .create_child(
                &fdecl::CollectionRef { name: collection.clone() },
                &child,
                fcomponent::CreateChildArgs {
                    dynamic_offers: panel_offers(&child_name),
                    ..Default::default()
                },
            )
            .await;
        match created {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                warn!("E1: CreateChild({child_name}) refused: {e:?}");
                self.schedule_shell_relaunch(&child_name, 0);
                return;
            }
            Err(e) => {
                warn!("E1: CreateChild({child_name}) transport error: {e:?}");
                return;
            }
        }

        let (exposed_dir, exposed_server) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
        let opened = realm
            .open_exposed_dir(
                &fdecl::ChildRef { name: child_name.clone(), collection: Some(collection.clone()) },
                exposed_server,
            )
            .await;
        if !matches!(opened, Ok(Ok(()))) {
            warn!("E1: OpenExposedDir({child_name}) failed: {opened:?}");
            self.schedule_shell_relaunch(&child_name, 0);
            return;
        }

        let view_provider = match fuchsia_component::client::connect_to_protocol_at_dir_root::<
            ui_app::ViewProviderMarker,
        >(&exposed_dir)
        {
            Ok(p) => p,
            Err(e) => {
                warn!("E1: {child_name} does not expose fuchsia.ui.app.ViewProvider: {e:?}");
                self.schedule_shell_relaunch(&child_name, 0);
                return;
            }
        };

        // The WM mints both halves, exactly as E0's `CreateToplevel` does: the
        // client half goes to the surface over `CreateView2`, the parent half
        // becomes our viewport.
        let ViewCreationTokenPair { view_creation_token, viewport_creation_token } =
            match ViewCreationTokenPair::new() {
                Ok(pair) => pair,
                Err(e) => {
                    error!("E1: failed to mint a view token pair for {child_name}: {e:?}");
                    return;
                }
            };

        if let Err(e) = view_provider.create_view2(ui_app::CreateView2Args {
            view_creation_token: Some(view_creation_token),
            ..Default::default()
        }) {
            warn!("E1: CreateView2({child_name}) failed: {e:?}");
            self.schedule_shell_relaunch(&child_name, 0);
            return;
        }

        match self.embed_shell_view(spec, child_name.clone(), viewport_creation_token) {
            Ok(()) => {}
            Err(e) => error!("E1: failed to embed {child_name}: {e:?}"),
        }
    }

    /// Flatland side of a launch: viewport, position transform, and the
    /// `ChildViewWatcher` pump.
    fn embed_shell_view(
        &mut self,
        spec: ShellSurfaceSpec,
        child_name: String,
        viewport_creation_token: ui_views::ViewportCreationToken,
    ) -> Result<(), Error> {
        let (watcher, watcher_request) =
            fidl::endpoints::create_proxy::<ui_comp::ChildViewWatcherMarker>();
        let viewport_content_id = self.id_generator.next_content_id();
        // Created at the size it will be placed at, not 1x1. The placement is
        // pure and every input to it is known here (the display, the
        // configured surfaces, this one appended in order), so the client's
        // first `GetLayout` answers with the real size and its first layout
        // is right. Before this the panel's `Settings::size` had to guess --
        // `1920` -- because the honest number, asked at bootstrap, was 1x1.
        // The transform is still parked until `layout_shell_surfaces` places
        // it (E1's rule), so nothing flashes at the origin.
        let initial = {
            let display = self.display_rect();
            let work = self.root_rect();
            let (mut specs, mut lengths) = self.shell_placement_inputs();
            specs.push(spec.clone());
            lengths.push(None);
            shell::place_all(display, work, &specs, &lengths)
                .last()
                .copied()
                .map(|r| (r.w.max(1), r.h.max(1)))
                .unwrap_or((1, 1))
        };
        let props = ui_comp::ViewportProperties {
            logical_size: Some(fidl_fuchsia_math::SizeU { width: initial.0, height: initial.1 }),
            ..Default::default()
        };
        self.flatland
            .create_viewport(&viewport_content_id, viewport_creation_token, &props, watcher_request)
            .context("shell create_viewport")?;

        let viewport_transform_id = self.id_generator.next_transform_id();
        self.flatland
            .create_transform(&viewport_transform_id)
            .context("shell viewport transform")?;
        self.flatland
            .set_content(&viewport_transform_id, &viewport_content_id)
            .context("shell set_content")?;

        let transform_id = self.id_generator.next_transform_id();
        self.flatland.create_transform(&transform_id).context("shell root transform")?;

        // E2: the background, attached **before** the viewport so it draws
        // beneath it. C5a SS(2) made child order load bearing the hard way; it
        // is stated here rather than relied on.
        let background = if crate::wm::shell_backdrop(&spec.background, &self.config.theme)
            .is_some()
        {
            let content_id = self.id_generator.next_content_id();
            self.flatland
                .create_filled_rect(&content_id)
                .context("shell background CreateFilledRect")?;
            let bg_transform = self.id_generator.next_transform_id();
            self.flatland.create_transform(&bg_transform).context("shell background transform")?;
            self.flatland
                .set_content(&bg_transform, &content_id)
                .context("shell background SetContent")?;
            self.flatland
                .add_child(&transform_id, &bg_transform)
                .context("shell background attach")?;
            Some(ShellBackground { transform_id: bg_transform, content_id, applied: None })
        } else {
            None
        };

        self.flatland
            .add_child(&transform_id, &viewport_transform_id)
            .context("shell add_child")?;
        self.flatland
            .add_child(&self.viewports_transform_id, &transform_id)
            .context("shell attach")?;
        // E4: a toggleable surface starts hidden -- parked (below) at
        // opacity 0, attached so its view can link. E6: so does any surface
        // whose entry says it starts hidden (an on-screen display).
        if !spec.starts_shown() {
            self.flatland.set_opacity(&transform_id, 0.0).context("hidden SetOpacity")?;
        }
        if spec.toggle {
            // C17: the launcher's content is translucent like a popup's,
            // under the root's fade. U5: never the greeter's -- nothing of
            // the session may show through the curtain.
            let content = if spec.greeter { 1.0 } else { self.popup_opacity() };
            self.flatland
                .set_opacity(&viewport_transform_id, content)
                .context("toggle content opacity")?;
        }
        // Parked until the surface's view resolves, so it never flashes at the
        // origin at 1x1 before it is placed.
        self.flatland
            .set_translation(&transform_id, &fidl_fuchsia_math::Vec_ { x: -20000, y: -20000 })
            .context("shell park")?;

        let (spec_autohide, spec_anchor, spec_shown) =
            (spec.autohide(), spec.anchor(), spec.starts_shown());
        let scope = crate::scope::new_shell(&child_name);
        let surface_scope = scope.to_handle();
        let surface = ShellSurface {
            configured: spec.clone(),
            spec,
            child_name: child_name.clone(),
            transform_id,
            viewport_transform_id,
            viewport_content_id,
            view_ref: None,
            started_at_ns: zx::MonotonicInstant::get().into_nanos(),
            policy: self
                .shell
                .surfaces
                .get(&child_name)
                .map(|s| s.policy.clone())
                .unwrap_or_default(),
            applied_rect: None,
            background,
            reported: None,
            anim_offset: (0, 0),
            applied_translation: None,
            autohide: Autohide::new(spec_autohide, spec_anchor),
            shown: spec_shown,
            fading: false,
            scope,
        };
        self.shell.surfaces.insert(child_name.clone(), surface);
        if !self.shell.order.iter().any(|n| n == &child_name) {
            self.shell.order.push(child_name.clone());
        }
        watch_shell_surface(child_name, watcher, self.internal_sender.clone(), &surface_scope);
        Ok(())
    }

    /// Tear a surface down without awaiting `Realm::DestroyChild` on the main
    /// loop (used when a surface is removed permanently and nothing is about
    /// to re-create a child of the same name).
    fn stop_shell_surface_detached(&mut self, child_name: &str) {
        info!("E1: stopping shell surface {child_name}");
        let collection = self
            .shell
            .surfaces
            .get(child_name)
            .map(|s| s.spec.collection().to_string())
            .unwrap_or_else(|| SHELL_COLLECTION.to_string());
        self.release_shell_surface(child_name);
        self.shell.order.retain(|n| n != child_name);
        if let Some(realm) = self.realm.clone() {
            let name = child_name.to_string();
            crate::scope::jobs().spawn_local(async move {
                if let Err(e) = destroy_child(&realm, &collection, &name).await {
                    warn!("E1: destroying shell surface {name}: {e:?}");
                }
            });
        }
    }

    /// Tear a surface down: Flatland resources, then the child component.
    async fn stop_shell_surface(&mut self, child_name: &str) {
        info!("E1: stopping shell surface {child_name}");
        let collection = self
            .shell
            .surfaces
            .get(child_name)
            .map(|s| s.spec.collection().to_string())
            .unwrap_or_else(|| SHELL_COLLECTION.to_string());
        self.release_shell_surface(child_name);
        self.shell.order.retain(|n| n != child_name);
        if let Some(realm) = self.realm.as_ref() {
            let _ = destroy_child(realm, &collection, child_name).await;
        }
    }

    /// Drop a surface's Flatland resources and every WM-side reference to it.
    /// Shared by the stop path and the death path.
    fn release_shell_surface(&mut self, child_name: &str) {
        // E6: a surface that goes gives the keyboard back.
        if self.shell.keyboard.as_deref() == Some(child_name) {
            self.set_shell_keyboard(None);
        }
        let Some(surface) = self.shell.surfaces.remove(child_name) else {
            return;
        };
        let id = surface.id();
        // A17: the surface's view is gone; so is everything held for it --
        // and for every view it hosted (a panel's applets). A host that dies
        // never sends `UnregisterHostedSurface`, so without this its applets'
        // hosted entries and registry records outlived it.
        if let Some(koid) = surface.koid() {
            self.forget_view(koid);
        }
        for hosted in self.popups.hosted.remove_host(&id) {
            self.forget_view(hosted);
        }
        // C6's lesson, stated as code: **detach before releasing**. A released
        // transform is only destroyed once nothing references it, so a surface
        // that is released while still attached stays on screen forever,
        // frozen at its last frame.
        let _ = self.flatland.remove_child(&self.viewports_transform_id, &surface.transform_id);
        let _ = self.flatland.remove_child(&surface.transform_id, &surface.viewport_transform_id);
        if let Some(bg) = surface.background.as_ref() {
            let _ = self.flatland.remove_child(&surface.transform_id, &bg.transform_id);
            let _ = self.flatland.release_transform(&bg.transform_id);
            let _ = self.flatland.release_filled_rect(&bg.content_id);
        }
        let _ = self.flatland.release_transform(&surface.viewport_transform_id);
        let _ = self.flatland.release_transform(&surface.transform_id);
        let _ = self.flatland.release_viewport(&surface.viewport_content_id);
        self.forget_pointer_target(&id);
    }

    /// A surface's view resolved: it is now live, so it reserves its strut and
    /// becomes a pointer target.
    pub(crate) fn on_shell_view_ref(&mut self, child_name: String, view_ref: ui_views::ViewRef) {
        if let Some(surface) = self.shell.surfaces.get_mut(&child_name) {
            info!("E1: shell surface {child_name} view resolved");
            // E3: a size that arrived before the view did (C1b's race, the
            // same remedy).
            let koid = view_ref.reference.as_handle_ref().koid().map(|k| k.raw_koid()).ok();
            // A17: resolving hands over whatever was parked; a shell surface
            // takes only its size (a geometry or title parked for it is
            // discarded -- it is not a window).
            if let Some(size) = koid.and_then(|k| self.views.resolve(k).shell_size) {
                info!("E3: applying the size {child_name} reported before its view resolved");
                surface.reported = Some(size);
            }
            surface.view_ref = Some(view_ref);
            surface.applied_rect = None;
            // E6: and any properties it asked for before then.
            if let Some(koid) = koid {
                self.apply_held_properties(&child_name, koid);
            }
            self.record_shell_inspect(&child_name);
        }
        let _ = self.layout_tiles();
        // U5: a curtain raised before the greeter could be shown.
        let _ = self.sync_greeter();
        self.publish_shell_visible();
        self.queue_present();
    }

    /// E3: `WindowSelf.SetShellSize`. Finds the surface by its view's koid;
    /// parks the size if no surface has resolved to that koid yet.
    pub(crate) fn handle_shell_set_size(
        &mut self,
        koid: u64,
        size: ShellSize,
    ) -> Result<(), Error> {
        let name = self.shell.surfaces.iter().find_map(|(name, s)| {
            let vr = s.view_ref.as_ref()?;
            (vr.reference.as_handle_ref().koid().map(|k| k.raw_koid()) == Ok(koid))
                .then(|| name.clone())
        });
        let Some(name) = name else {
            match self.views.park(koid, |p| p.shell_size = Some(size)) {
                crate::view_registry::ParkOutcome::AlreadyResolved => {
                    warn!(
                        "E3: SetShellSize from koid {koid}, which is not a shell surface; ignored"
                    )
                }
                crate::view_registry::ParkOutcome::Evicted(old) => warn!(
                    "E3: SetShellSize from koid {koid} held; parking full, dropped koid {old}"
                ),
                crate::view_registry::ParkOutcome::Parked => {
                    info!("E3: SetShellSize from koid {koid} before its view resolved; holding")
                }
            }
            return Ok(());
        };
        let Some(surface) = self.shell.surfaces.get_mut(&name) else { return Ok(()) };
        if surface.spec.fills_display() {
            warn!("E3: SetShellSize ignored for the fill surface {name}");
            return Ok(());
        }
        if surface.reported == Some(size) {
            return Ok(());
        }
        info!("E3: shell surface {name} reports {}x{}", size.width, size.height);
        surface.reported = Some(size);
        surface.applied_rect = None;
        self.layout_tiles()?;
        self.queue_present();
        Ok(())
    }

    // --- E6: a surface's own properties -------------------------------------

    /// The live shell surface whose view has `koid`.
    fn shell_name_for_koid(&self, koid: u64) -> Option<String> {
        self.shell
            .surfaces
            .iter()
            .find(|(_, s)| s.koid() == Some(koid))
            .map(|(name, _)| name.clone())
    }

    /// E6: `WindowSelf.SetShellProperties`, from the surface itself (SEC2:
    /// `koid` is the `ViewRef`'s it sent). A koid that is a window or a popup
    /// is refused; one not resolved yet is held until its view resolves
    /// (the koid race), as `SetShellSize` holds a size.
    pub(crate) fn handle_shell_set_properties(
        &mut self,
        koid: u64,
        request: crate::layout::shell::PropertyRequest,
        responder: fidl_camellia_window::WindowSelfSetShellPropertiesResponder,
    ) -> Result<(), Error> {
        if let Some(name) = self.shell_name_for_koid(koid) {
            let result = self.apply_shell_properties(&name, &request);
            let _ = responder.send(result);
            return Ok(());
        }
        match self.views.park(koid, |_| {}) {
            crate::view_registry::ParkOutcome::AlreadyResolved => {
                warn!(
                    "E6: SetShellProperties from koid {koid}, which is not a shell surface; refused"
                );
                let _ = responder
                    .send(Err(fidl_camellia_window::ShellPropertiesError::NotAShellSurface));
            }
            _ => {
                info!("E6: SetShellProperties from koid {koid} before its view resolved; holding");
                if self.shell.pending_properties.len() >= PENDING_PROPERTIES_CAP {
                    let (old, _, responder) = self.shell.pending_properties.remove(0);
                    warn!("E6: too many held property requests; refusing koid {old}'s");
                    let _ = responder
                        .send(Err(fidl_camellia_window::ShellPropertiesError::NotAShellSurface));
                }
                self.shell.pending_properties.push((koid, request, responder));
            }
        }
        Ok(())
    }

    /// E6: apply a request to the surface `name`, within its entry's grants.
    /// All or nothing; a refusal is logged, counted and answered.
    fn apply_shell_properties(
        &mut self,
        name: &str,
        request: &crate::layout::shell::PropertyRequest,
    ) -> Result<(), fidl_camellia_window::ShellPropertiesError> {
        use crate::layout::shell::{Anchor, KeyboardMode, Refusal};
        use fidl_camellia_window::ShellPropertiesError as E;
        let display = self.display_rect();
        let Some(surface) = self.shell.surfaces.get_mut(name) else {
            return Err(E::NotAShellSurface);
        };
        let ceiling = surface.configured.ceiling();
        let axis = |anchor: Anchor| match anchor {
            Anchor::Left | Anchor::Right => display.w,
            _ => display.h,
        };
        let accepted = match shell::apply(&surface.spec, &ceiling, axis, surface.shown, request) {
            Ok(accepted) => accepted,
            Err(refusal) => {
                warn!("E6: shell surface {name} asked for {request:?}; refused ({refusal:?})");
                self.inspect.record_shell_refusal(name);
                return Err(match refusal {
                    Refusal::NotGranted(_) => E::NotGranted,
                    Refusal::Invalid(_) => E::Invalid,
                    Refusal::NotSelfShown => E::NotSelfShown,
                });
            }
        };
        let anchor_changed = surface.spec.anchor() != accepted.spec.anchor();
        surface.spec = accepted.spec;
        surface.applied_rect = None;
        if anchor_changed {
            let (policy, anchor) = (surface.spec.autohide(), surface.spec.anchor());
            let _ = surface.autohide.set_policy(policy, anchor, now_ms());
        }
        let keeps_keyboard = surface.spec.keyboard_mode() == KeyboardMode::OnDemand;
        info!("E6: shell surface {name} now {}", describe(&surface.spec));
        if !keeps_keyboard && self.shell.keyboard.as_deref() == Some(name) {
            self.set_shell_keyboard(None);
        }
        if let Some(visible) = accepted.visible {
            let _ = self.set_surface_shown(name, visible);
        }
        self.record_shell_inspect(name);
        let _ = self.layout_tiles();
        self.queue_present();
        Ok(())
    }

    /// E6: requests held for `koid` before its view resolved, now applied.
    fn apply_held_properties(&mut self, name: &str, koid: u64) {
        let (held, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.shell.pending_properties)
            .into_iter()
            .partition(|(k, _, _)| *k == koid);
        self.shell.pending_properties = rest;
        for (_, request, responder) in held {
            info!("E6: applying the properties {name} asked for before its view resolved");
            let result = self.apply_shell_properties(name, &request);
            let _ = responder.send(result);
        }
    }

    /// E6: publish one surface's effective properties.
    pub(crate) fn record_shell_inspect(&self, name: &str) {
        if let Some(s) = self.shell.surfaces.get(name) {
            self.inspect.record_shell_surface(name, &describe(&s.spec), s.shown);
        }
    }

    /// E6: the surface that holds the keyboard on demand, if any.
    pub(crate) fn shell_keyboard_koid(&self) -> Option<u64> {
        let name = self.shell.keyboard.as_deref()?;
        self.shell.surfaces.get(name).filter(|s| s.on_scene()).and_then(|s| s.koid())
    }

    /// E6: hand the on-demand keyboard to `name`, or back (`None`).
    pub(crate) fn set_shell_keyboard(&mut self, name: Option<String>) {
        if self.shell.keyboard == name {
            return;
        }
        info!("E6: on-demand keyboard {}", name.as_deref().unwrap_or("released"));
        self.inspect.record_shell_keyboard(name.as_deref());
        self.shell.keyboard = name;
    }

    /// E6: a press landed on `target`. On a shown `on_demand` surface (or a
    /// popup of one) it takes the keyboard; anywhere else gives it back.
    pub(crate) fn shell_keyboard_on_press(&mut self, target: &crate::render::hover::HoverTarget) {
        use crate::layout::shell::KeyboardMode;
        let pressed = target.tile().cloned();
        let owner =
            pressed.as_ref().map(|t| self.popups.tree.root_of(t).unwrap_or_else(|| t.clone()));
        let on_demand = owner
            .as_ref()
            .and_then(|o| self.shell_child_name_of(o))
            .filter(|n| {
                self.shell.surfaces.get(*n).is_some_and(|s| {
                    s.on_scene() && s.spec.keyboard_mode() == KeyboardMode::OnDemand
                })
            })
            .map(str::to_string);
        self.set_shell_keyboard(on_demand);
    }

    /// A surface died. Its strut is released immediately — the desktop reclaims
    /// the space for the length of the downtime rather than reserving a gap in
    /// front of nothing — and a relaunch is scheduled with backoff.
    pub(crate) fn on_shell_surface_died(&mut self, child_name: String) {
        let Some(surface) = self.shell.surfaces.get_mut(&child_name) else {
            return;
        };
        let uptime_ms = (zx::MonotonicInstant::get().into_nanos() - surface.started_at_ns).max(0)
            as u64
            / 1_000_000;
        // A shell surface's policy has no limit (`RelaunchPolicy::default`):
        // always a delay. The cap stands in should that ever change.
        let delay_ms = surface.policy.on_exit(uptime_ms).unwrap_or(30_000);
        let failures = surface.policy.failures();
        let spec = surface.spec.clone();
        let policy = surface.policy.clone();
        warn!(
            "E1: shell surface {child_name} exited after {uptime_ms} ms \
             (failure {failures}); relaunching in {delay_ms} ms"
        );
        self.release_shell_surface(&child_name);
        // The spec and the backoff survive the surface object, so the relaunch
        // has something to launch and does not restart the backoff at zero.
        self.shell.pending.insert(child_name.clone(), (spec, policy));
        let _ = self.layout_tiles();
        self.queue_present();
        self.schedule_shell_relaunch(&child_name, delay_ms);
    }

    /// Arm the delayed relaunch message. `delay_ms == 0` still goes through a
    /// timer, so a launch that fails synchronously cannot become a hot loop
    /// inside the message handler.
    fn schedule_shell_relaunch(&mut self, child_name: &str, delay_ms: u64) {
        let name = child_name.to_string();
        let sender = self.internal_sender.clone();
        let delay = delay_ms.max(1_000);
        crate::scope::jobs().spawn_local(async move {
            fasync::Timer::new(fasync::MonotonicDuration::from_millis(delay as i64)).await;
            if let Err(e) =
                sender.unbounded_send(MessageInternal::ShellSurfaceRelaunch { child_name: name })
            {
                error!("E1: failed to send ShellSurfaceRelaunch: {e:?}");
            }
        });
    }

    /// The backoff timer fired.
    pub(crate) async fn relaunch_shell_surface(&mut self, child_name: String) {
        // Only relaunch what the *current* config still asks for: a reload that
        // removed the entry while the timer was running must win. U5: every
        // configured surface, the synthesised dock, launcher and greeter too.
        let Some(spec) =
            self.configured_shell_specs().into_iter().find(|s| shell::child_name(s) == child_name)
        else {
            self.shell.pending.remove(&child_name);
            return;
        };
        if self.shell.surfaces.contains_key(&child_name) {
            return;
        }
        if let Some((_, policy)) = self.shell.pending.remove(&child_name) {
            self.launch_shell_surface(spec).await;
            if let Some(surface) = self.shell.surfaces.get_mut(&child_name) {
                surface.policy = policy;
            }
        } else {
            self.launch_shell_surface(spec).await;
        }
        let _ = self.layout_tiles();
        self.queue_present();
    }

    /// Place every live surface. Called from `layout_tiles`, after the window
    /// pass — a no-op for a surface whose rect has not changed, so this costs
    /// nothing on an ordinary frame.
    pub(crate) fn layout_shell_surfaces(&mut self) -> Result<(), Error> {
        if self.shell.surfaces.is_empty() {
            return Ok(());
        }
        let display = self.display_rect();
        let work = self.root_rect();
        let names: Vec<String> = self.shell.order.clone();
        let (specs, lengths) = self.shell_placement_inputs();
        let rects = shell::place_all(display, work, &specs, &lengths);
        let mut snap: Vec<String> = Vec::new();
        // C20: read before the loop's mutable borrow of a surface.
        let (panel_alpha, panel_auto) = self.panel_opacity();
        for ((name, spec), rect) in names.iter().zip(specs.iter()).zip(rects) {
            let Some(surface) = self.shell.surfaces.get_mut(name) else { continue };
            if !surface.is_live() {
                continue;
            }
            // E3: a surface sized by its client stays parked until it says
            // how big it is -- a full-width flash of an empty pill is worse
            // than a late one.
            // U5: not a `fill` surface (the greeter): its size is the
            // display's, whatever it reports.
            if spec.size == 0
                && surface.reported.is_none()
                && (spec.autohide().hides() || spec.toggle)
                && !spec.fills_display()
            {
                continue;
            }
            if surface.applied_rect != Some(rect) {
                surface.autohide.set_placement(rect, display);
                snap.push(name.clone());
            }
            // E2: the background is applied first and on its own cached
            // state, so a colour change from a live config reload lands even
            // though the rect did not move.
            if let Some(bg) = surface.background.as_mut() {
                if let Some(mut colour) =
                    crate::wm::shell_backdrop(&spec.background, &self.config.theme)
                {
                    // The panel's opacity is a setting of its own
                    // (`panel.opacity`): the bar's background is painted
                    // here, so this is where it can be dimmed. C20: Auto is
                    // C14's readability floor, rounded up so the text clears
                    // it; a pinned value is the user's, as is.
                    if name == crate::wm::PANEL_NAME {
                        let a = colour.a as f32 * panel_alpha;
                        colour.a = if panel_auto { a.ceil() } else { a.round() } as u8;
                    }
                    bg.apply(&self.flatland, colour, rect.w, rect.h)?;
                }
            }
            if surface.applied_rect == Some(rect) {
                continue;
            }
            let props = ui_comp::ViewportProperties {
                logical_size: Some(fidl_fuchsia_math::SizeU {
                    width: rect.w.max(1),
                    height: rect.h.max(1),
                }),
                ..Default::default()
            };
            self.flatland.set_viewport_properties(&surface.viewport_content_id, &props)?;
            surface.applied_rect = Some(rect);
        }
        // E3: a hidden surface that was re-placed (its depth changed, the
        // display did) sits at a new hidden offset; a slide in flight keeps
        // its tween, which retargets from the live value.
        for name in snap {
            self.snap_autohide_offset(&name);
        }
        for name in &names {
            self.apply_shell_translation(name)?;
        }
        Ok(())
    }

    /// E3: push `applied_rect + anim_offset` as the one translation, when it
    /// changed. The single emission point for a shell surface's position.
    fn apply_shell_translation(&mut self, name: &str) -> Result<(), Error> {
        let Some(surface) = self.shell.surfaces.get_mut(name) else { return Ok(()) };
        let Some(rect) = surface.applied_rect else { return Ok(()) };
        // E4: a hidden surface is parked where no sample reaches (E6: any
        // surface, since one may hide itself).
        let want = if !surface.shown && !surface.fading {
            (-20000, -20000)
        } else {
            (rect.x + surface.anim_offset.0, rect.y + surface.anim_offset.1)
        };
        if surface.applied_translation == Some(want) {
            return Ok(());
        }
        self.flatland.set_translation(
            &surface.transform_id,
            &fidl_fuchsia_math::Vec_ { x: want.0, y: want.1 },
        )?;
        surface.applied_translation = Some(want);
        Ok(())
    }

    /// E3: with no slide in flight, put the surface where its state says --
    /// fully hidden or fully shown -- without animating.
    fn snap_autohide_offset(&mut self, name: &str) {
        let id = ShellSurface::id_for(name);
        let in_flight =
            self.motion.tweener.is_animating(&crate::render::animate::AnimId::new(
                id.clone(),
                crate::render::animate::PropertyKind::TranslateX,
            )) || self.motion.tweener.is_animating(&crate::render::animate::AnimId::new(
                id,
                crate::render::animate::PropertyKind::TranslateY,
            ));
        if in_flight {
            return;
        }
        let state = match self.shell.surfaces.get_mut(name) {
            Some(surface) => {
                surface.anim_offset = match surface.autohide.state() {
                    Visible::Shown => (0, 0),
                    Visible::Hidden => surface.autohide.hidden_offset(),
                };
                surface.autohide.state()
            }
            None => return,
        };
        let _ = self.inspect_dock_visible(name, state);
    }

    /// E3: one tween tick for a shell surface's slide. `true` if `tick`
    /// named one (the caller then has nothing else to drive).
    pub(crate) fn emit_shell_animated(
        &mut self,
        tick: &crate::render::animate::Tick,
    ) -> Result<bool, Error> {
        use crate::render::animate::PropertyKind;
        let Some(name) = self.shell_child_name_of(&tick.id.tile).map(str::to_string) else {
            return Ok(false);
        };
        let Some(surface) = self.shell.surfaces.get_mut(&name) else { return Ok(true) };
        match tick.id.kind {
            PropertyKind::TranslateX => surface.anim_offset.0 = tick.value.round() as i32,
            PropertyKind::TranslateY => surface.anim_offset.1 = tick.value.round() as i32,
            PropertyKind::Opacity => {
                // E4: a toggleable surface's fade. Perceptual in, linear
                // out (C0 decision 4), as `frame.rs` does.
                let alpha =
                    crate::render::color::perceptual_to_linear_alpha(tick.value.clamp(0.0, 1.0));
                let transform_id = surface.transform_id;
                self.flatland.set_opacity(&transform_id, alpha).context("toggle SetOpacity")?;
                if tick.done {
                    self.park_toggled_surface(&name)?;
                }
                return Ok(true);
            }
            _ => return Ok(true),
        }
        self.apply_shell_translation(&name)?;
        Ok(true)
    }

    /// E3: act on an autohide transition -- start the slide, and re-arm the
    /// machine's timer.
    fn apply_autohide_transition(&mut self, name: &str, to: Visible) {
        let Some(surface) = self.shell.surfaces.get(name) else { return };
        let (tx, ty) = match to {
            Visible::Shown => (0, 0),
            Visible::Hidden => surface.autohide.hidden_offset(),
        };
        let (fx, fy) = surface.anim_offset;
        let id = surface.id();
        info!(
            "E3: {name} {:?} -> {to:?} (offset ({fx}, {fy}) -> ({tx}, {ty}), rect {:?})",
            if to == Visible::Shown { Visible::Hidden } else { Visible::Shown },
            surface.applied_rect
        );
        let style = crate::render::animate::Style::new(
            SLIDE_MS,
            match to {
                Visible::Shown => crate::render::animate::Easing::EaseOutCubic,
                Visible::Hidden => crate::render::animate::Easing::EaseInQuad,
            },
        );
        use crate::render::animate::PropertyKind;
        if fx != tx {
            self.animate_property(
                id.clone(),
                PropertyKind::TranslateX,
                fx as f32,
                tx as f32,
                style,
            );
        }
        if fy != ty {
            self.animate_property(id, PropertyKind::TranslateY, fy as f32, ty as f32, style);
        }
        let _ = self.inspect_dock_visible(name, to);
    }

    fn inspect_dock_visible(&mut self, name: &str, to: Visible) -> Option<()> {
        if name == "dock" {
            use fuchsia_inspect::Property;
            self.inspect.dock_visible.set(if to == Visible::Shown { 1 } else { 0 });
        }
        Some(())
    }

    /// E3: arm one timer at the machine's next deadline. A stale timer (the
    /// deadline moved) is ignored when it fires, by comparing deadlines.
    fn arm_autohide_timer(&mut self, name: &str) {
        let Some(surface) = self.shell.surfaces.get(name) else { return };
        let Some(deadline) = surface.autohide.next_deadline() else { return };
        let delay = (deadline - now_ms()).max(0);
        let sender = self.internal_sender.clone();
        let scope = self
            .shell
            .surfaces
            .get(name)
            .map(|s| s.scope.to_handle())
            .unwrap_or_else(crate::scope::jobs);
        let name = name.to_string();
        scope.spawn_local(async move {
            fasync::Timer::new(fasync::MonotonicDuration::from_millis(delay)).await;
            let _ = sender
                .unbounded_send(MessageInternal::AutohideTick { name, deadline_ms: deadline });
        });
    }

    /// E3: the timer fired. Only acted on if it is still the current
    /// deadline; a pointer sample in between may have moved or cleared it.
    pub(crate) fn on_autohide_tick(&mut self, name: &str, deadline_ms: Millis) {
        let Some(surface) = self.shell.surfaces.get_mut(name) else { return };
        if surface.autohide.next_deadline() != Some(deadline_ms) {
            return;
        }
        let transition = surface.autohide.tick(now_ms());
        self.finish_autohide_observation(name, transition);
    }

    fn finish_autohide_observation(&mut self, name: &str, transition: Option<Visible>) {
        if let Some(to) = transition {
            self.apply_autohide_transition(name, to);
        }
        self.arm_autohide_timer(name);
    }

    /// E3: every pointer sample, before routing. A few comparisons per
    /// surface; `never` surfaces return at once.
    pub(crate) fn observe_autohide_pointer(&mut self, x: i32, y: i32) {
        let now = now_ms();
        let names: Vec<String> = self
            .shell
            .surfaces
            .iter()
            .filter(|(_, s)| s.spec.autohide().hides() && s.is_live())
            .map(|(n, _)| n.clone())
            .collect();
        for name in names {
            let transition = match self.shell.surfaces.get_mut(&name) {
                Some(s) => s.autohide.observe_pointer(x, y, now),
                None => continue,
            };
            self.finish_autohide_observation(&name, transition);
        }
    }

    /// E3: once per layout pass, after placements are final: the `dodge`
    /// overlap, whether a popup hangs off the surface, and whether the
    /// focused window is fullscreen. Watching the model from inside the
    /// layout, D4's shape, so no verb has to remember to call it.
    pub(crate) fn observe_autohide_layout(&mut self, window_rects: &[Rect]) {
        let now = now_ms();
        let names: Vec<String> = self
            .shell
            .surfaces
            .iter()
            .filter(|(_, s)| s.spec.autohide().hides() && s.is_live())
            .map(|(n, _)| n.clone())
            .collect();
        if names.is_empty() {
            return;
        }
        let fullscreen = self.model.focused().is_some_and(|id| {
            matches!(self.model.state_of(id), crate::layout::WindowState::Fullscreen)
        });
        for name in names {
            let id = ShellSurface::id_for(&name);
            let popup_open = self
                .popups
                .tree
                .iter()
                .any(|(pid, _)| self.popups.tree.root_of(pid).as_ref() == Some(&id));
            let Some(surface) = self.shell.surfaces.get_mut(&name) else { continue };
            let overlapped = surface
                .applied_rect
                .is_some_and(|dock| autohide::overlaps(dock, window_rects.iter().copied()));
            let mut transition = surface.autohide.observe_fullscreen(fullscreen, now);
            transition = surface.autohide.observe_popups(popup_open, now).or(transition);
            transition = surface.autohide.observe_overlap(overlapped, now).or(transition);
            // Three observations may produce at most one net transition; the
            // machine's state is what counts, so re-read it.
            let state = surface.autohide.state();
            let transition = transition.map(|_| state);
            self.finish_autohide_observation(&name, transition);
        }
    }

    /// Every shell surface's band and transform, for
    /// [`crate::layout::shell::attach_order`].
    ///
    /// `layout_tiles`'s reorder interleaves these with the window frames, which
    /// is how A7's bands become a real child order without giving shell
    /// surfaces a `Placement` or a workspace entry.
    pub(crate) fn shell_band_transforms(&self) -> Vec<(Layer, ui_comp::TransformId)> {
        let surfaces: Vec<(Layer, ui_comp::TransformId, bool)> = self
            .shell
            .order
            .iter()
            .filter_map(|name| {
                let surface = self.shell.surfaces.get(name)?;
                Some((surface.spec.layer(), surface.transform_id, surface.spec.greeter))
            })
            .collect();
        // SEC2 §5: the greeter last, so nothing is ever drawn over the lock
        // screen, however the surfaces were relaunched.
        let mut bands: Vec<(Layer, ui_comp::TransformId)> =
            crate::curtain::greeter_last(surfaces, |s| s.2)
                .into_iter()
                .map(|(layer, transform, _)| (layer, transform))
                .collect();
        // C21: the display corners are the last `top` entry (the band sort
        // is stable): over the panel and every window, under a fullscreen
        // window, which covers them square, and under `overlay`.
        if let Some(corners) = self.visuals.display_corners.as_ref() {
            bands.push((Layer::Top, corners.transform_id));
        }
        bands
    }

    /// The live shell surfaces as pointer hit targets.
    ///
    /// `Tiled` + `DecorationMode::None` is the encoding of "the WM owns no
    /// pixels in this rect": no controls (the title strip is empty), no resize
    /// bands (those are floating-only), no move band (`None` gives 0). So
    /// `classify_window` can only answer `Body`, which is exactly the case G4
    /// re-injects into the child — no new branch in `hover.rs` (§7.1).
    ///
    /// G5 split this by band. E1 prepended every surface to the hit list --
    /// right for `Top`/`Overlay`, which draw over the windows, and wrong for
    /// `Background`/`Bottom`, which draw under them: a display-sized surface
    /// listed first would take every press on the desktop away from the
    /// window beneath it. `above` goes before the windows and `below` after,
    /// the hit-test twin of `attach_order`.
    ///
    /// A `fill` surface (the wallpaper) is in neither: it is not a pointer
    /// target at all, so a press on the desktop stays `HoverTarget::Desktop`
    /// and routes to the WM exactly as it did before G5 (`Mod`+drag's desktop
    /// route, popup dismissal, the C6a latch). A desktop menu, when wanted,
    /// is a `Bottom`-band surface in `below` plus an injector entry.
    pub(crate) fn shell_hit_windows(&self) -> ShellHitWindows {
        // The rect is the one `layout_shell_surfaces` actually pushed, not a
        // re-derived one: this runs per mouse sample, and a hit rect that can
        // disagree with what is on screen is the C7 `hit_chrome`/`hover`
        // divergence in a second place.
        let mut out = ShellHitWindows::default();
        // U5: behind the curtain the greeter is the only thing a pointer can
        // reach -- not the panel, the dock or the launcher under it.
        let curtain = self.curtain();
        for name in &self.shell.order {
            let Some(surface) = self.shell.surfaces.get(name) else { continue };
            if !curtain.pointer_reaches(surface.spec.greeter) {
                continue;
            }
            // E3: the *visual* rect, so a sliding surface is hit where it is
            // drawn and a hidden one is never hit.
            let Some(rect) = surface.visual_rect() else { continue };
            // A fill surface is the wallpaper, never a target -- except the
            // greeter, which is the only target while it is up.
            // E6: pointer mode `none` -- the wallpaper by default, an
            // on-screen display by grant -- is never a target.
            if !surface.on_scene()
                || (surface.spec.pointer_mode() == crate::layout::shell::PointerMode::None
                    && !surface.spec.greeter)
            {
                continue;
            }
            // E3: a surface with no pixel on the display is no target. A
            // hidden dock sits exactly one display height down, so its rect
            // *starts* on the far edge -- and FEMU reports the pointer on
            // that edge (`y = 1080`), which routed every bottom-of-screen
            // sample into a dock nobody could see.
            let display = self.display_rect();
            if !crate::layout::autohide::overlaps(display, [rect]) {
                continue;
            }
            let hit = HitWindow::new(surface.id(), rect, WindowMode::Tiled, DecorationMode::None);
            if surface.spec.layer().is_above_windows() {
                out.above.push(hit);
            } else {
                out.below.push(hit);
            }
        }
        out
    }

    /// The collection child name behind a shell id, if `id` is one.
    pub(crate) fn shell_child_name_of<'a>(&self, id: &'a TileId) -> Option<&'a str> {
        id.0.strip_prefix("shell:")
    }

    /// `true` if `id` names a shell surface rather than a window. Used to
    /// refuse the verbs that only make sense for windows (raise, focus).
    /// A8 phase 3: a shell surface's placed rectangle, for a popup anchored
    /// to it. `None` before its view resolves, which is also when it has no
    /// coordinates to anchor against.
    pub(crate) fn shell_surface_rect(&self, id: &TileId) -> Option<Rect> {
        let name = self.shell_child_name_of(id)?;
        self.shell.surfaces.get(name)?.applied_rect
    }

    /// A8 phase 3: a shell surface's root transform, for the popup stacking
    /// splice.
    pub(crate) fn shell_transform_id(&self, id: &TileId) -> Option<ui_comp::TransformId> {
        let name = self.shell_child_name_of(id)?;
        Some(self.shell.surfaces.get(name)?.transform_id)
    }

    pub(crate) fn is_shell_surface(&self, id: &TileId) -> bool {
        self.shell_child_name_of(id).is_some_and(|name| self.shell.surfaces.contains_key(name))
    }

    /// A live surface's `ViewRef`, duplicated for the pointer injector.
    pub(crate) fn shell_view_ref(&self, id: &TileId) -> Option<ui_views::ViewRef> {
        let surface = self.shell.surfaces.get(self.shell_child_name_of(id)?)?;
        let vr = surface.view_ref.as_ref()?;
        fuchsia_scenic::duplicate_view_ref(vr).ok()
    }

    /// Every live shell id, so the injector's device ledger keeps their devices
    /// instead of tearing them down on the next layout pass.
    pub(crate) fn live_shell_ids(&self) -> Vec<TileId> {
        self.shell.surfaces.values().filter(|s| s.on_scene()).map(|s| s.id()).collect()
    }

    // --- E4: toggleable surfaces ----------------------------------------

    /// The shown toggleable surface's view koid, if any: the keyboard's
    /// forward target while it is up (design SS5.3).
    pub(crate) fn shown_toggle_koid(&self) -> Option<u64> {
        // U5: the greeter first; while the curtain is up nothing else may
        // take keys (keyboard.rs routes to `greeter_koid` alone then).
        // E6: by keyboard mode, which `toggle` defaults (the launcher).
        self.shell
            .surfaces
            .values()
            .filter(|s| {
                s.spec.keyboard_mode() == crate::layout::shell::KeyboardMode::Exclusive
                    && s.shown
                    && s.is_live()
            })
            .max_by_key(|s| s.spec.greeter)
            .and_then(|s| s.koid())
    }

    /// U5: the greeter's view, once it has one.
    pub(crate) fn greeter_koid(&self) -> Option<u64> {
        self.shell.surfaces.values().find(|s| s.spec.greeter && s.is_live()).and_then(|s| s.koid())
    }

    /// U5: show the greeter while the curtain is up, hide it when it is
    /// down. Called on every state change and when the greeter's view
    /// resolves (it cannot be shown before).
    /// U5 fix 2: the greeter's transform, while it is live and shown.
    pub(crate) fn greeter_transform(&self) -> Option<fidl_fuchsia_ui_composition::TransformId> {
        self.shell
            .surfaces
            .values()
            .find(|s| s.spec.greeter && s.is_live() && s.shown)
            .map(|s| s.transform_id.clone())
    }

    pub(crate) fn sync_greeter(&mut self) -> Result<(), Error> {
        let up = self.curtain().shows_greeter();
        // E6: behind the curtain the greeter alone has the keyboard; an
        // on-demand surface's hold ends there.
        if up {
            self.set_shell_keyboard(None);
        }
        let names: Vec<String> = self
            .shell
            .surfaces
            .iter()
            .filter(|(_, s)| s.spec.greeter && s.is_live() && s.shown != up)
            .map(|(n, _)| n.clone())
            .collect();
        for name in names {
            info!("U5: {} the greeter", if up { "showing" } else { "hiding" });
            self.set_shell_surface_visible(&name, up)?;
        }
        Ok(())
    }

    pub(crate) fn any_toggle_shown(&self) -> bool {
        self.shell.surfaces.values().any(|s| s.spec.toggle && s.shown && !s.spec.greeter)
    }

    /// The toggleable surface a koid belongs to, for `WatchShellVisible`.
    pub(crate) fn toggle_surface_visible(&self, koid: u64) -> Option<bool> {
        self.shell
            .surfaces
            .values()
            .find(|s| s.spec.toggle && s.koid() == Some(koid))
            .map(|s| s.shown)
    }

    /// E4: show or hide a toggleable surface. Show attaches and fades in;
    /// hide fades out and detaches on the tween's landing. Idempotent.
    pub(crate) fn set_shell_surface_visible(
        &mut self,
        name: &str,
        visible: bool,
    ) -> Result<(), Error> {
        let Some(surface) = self.shell.surfaces.get(name) else {
            warn!("E4: no shell surface {name:?} to {}", if visible { "show" } else { "hide" });
            return Ok(());
        };
        if !surface.spec.toggle {
            warn!("E4: shell surface {name} is not toggleable");
            return Ok(());
        }
        self.set_surface_shown(name, visible)
    }

    /// E4/E6: show (attach, fade in) or hide (fade out, park) a surface,
    /// toggleable or not -- the shell's buttons above, or the surface itself
    /// (`SetShellProperties`). Idempotent.
    pub(crate) fn set_surface_shown(&mut self, name: &str, visible: bool) -> Result<(), Error> {
        use crate::render::animate::{Easing, PropertyKind, Style};
        let Some(surface) = self.shell.surfaces.get_mut(name) else { return Ok(()) };
        if !surface.is_live() {
            warn!(
                "E4: shell surface {name} has no view yet; not {}",
                if visible { "showing" } else { "hiding" }
            );
            return Ok(());
        }
        if surface.shown == visible {
            return Ok(());
        }
        surface.shown = visible;
        surface.fading = !visible;
        // F5: the entry's own fade (the OSD: on at once, out over 1 s), else
        // the launcher's.
        let fade_ms = surface.spec.fade_ms(visible) as f32;
        let id = surface.id();
        let from = self.tweener_value_or(&id, if visible { 0.0 } else { 1.0 });
        if visible {
            info!("E4: showing {name}");
        } else {
            info!("E4: hiding {name}");
            // Un-interactive at once: the hit list reads `shown`, and the
            // pointer state forgets it so an open stream ends now (DEBT15:
            // a stream left open here broke the greeter's clicks).
            self.forget_pointer_target(&id);
            // E6: a hidden surface gives the keyboard back.
            if self.shell.keyboard.as_deref() == Some(name) {
                self.set_shell_keyboard(None);
            }
        }
        self.animate_property(
            id,
            PropertyKind::Opacity,
            from,
            if visible { 1.0 } else { 0.0 },
            Style::new(fade_ms, Easing::EaseOutQuad),
        );
        self.layout_tiles()?;
        self.publish_shell_visible();
        self.queue_present();
        Ok(())
    }

    pub(crate) fn toggle_shell_surface(&mut self, name: &str) -> Result<(), Error> {
        let shown = self.shell.surfaces.get(name).is_some_and(|s| s.shown);
        self.set_shell_surface_visible(name, !shown)
    }

    /// Hide every shown toggleable surface (Escape, an outside press, a
    /// workspace switch). `true` if one was.
    pub(crate) fn hide_toggled_surfaces(&mut self) -> Result<bool, Error> {
        let names: Vec<String> = self
            .shell
            .surfaces
            .iter()
            // U5: the greeter is the curtain's, not Escape's.
            .filter(|(_, s)| s.spec.toggle && s.shown && !s.spec.greeter)
            .map(|(n, _)| n.clone())
            .collect();
        for name in &names {
            self.set_shell_surface_visible(name, false)?;
        }
        Ok(!names.is_empty())
    }

    /// E4: a press landed on `target`; a shown toggleable surface that is
    /// neither the target nor the root of the popup pressed is dismissed --
    /// the popup rule (`popup.rs`) applied to a surface.
    pub(crate) fn dismiss_toggled_on_press(
        &mut self,
        target: &crate::render::hover::HoverTarget,
    ) -> Result<(), Error> {
        if !self.any_toggle_shown() {
            return Ok(());
        }
        let pressed = target.tile().cloned();
        let owner =
            pressed.as_ref().map(|t| self.popups.tree.root_of(t).unwrap_or_else(|| t.clone()));
        let inside = owner.is_some_and(|o| {
            self.shell_child_name_of(&o)
                .and_then(|n| self.shell.surfaces.get(n))
                .is_some_and(|s| s.spec.toggle && s.shown)
        });
        if !inside {
            self.hide_toggled_surfaces()?;
        }
        Ok(())
    }

    /// The live value of a tween on `id`'s opacity, or `fallback`.
    fn tweener_value_or(&self, id: &TileId, fallback: f32) -> f32 {
        let key = crate::render::animate::AnimId::new(
            id.clone(),
            crate::render::animate::PropertyKind::Opacity,
        );
        let at =
            crate::render::animate::Timestamp::from_nanos(zx::MonotonicInstant::get().into_nanos());
        self.motion.tweener.value_at(&key, at).unwrap_or(fallback)
    }

    /// E4: the fade landed on a hidden surface: park it off screen.
    fn park_toggled_surface(&mut self, name: &str) -> Result<(), Error> {
        let Some(surface) = self.shell.surfaces.get_mut(name) else { return Ok(()) };
        if surface.shown {
            return Ok(());
        }
        surface.fading = false;
        self.apply_shell_translation(name)?;
        info!("E4: {name} parked");
        self.queue_present();
        Ok(())
    }

    /// E4: wake `WatchShellVisible` watchers.
    pub(crate) fn publish_shell_visible(&mut self) {
        let visible: Vec<(u64, bool)> = self
            .shell
            .surfaces
            .values()
            .filter(|s| s.spec.toggle)
            .filter_map(|s| Some((s.koid()?, s.shown)))
            .collect();
        self.lifecycle.observers.publish_shell_visible(|koid| {
            visible.iter().find(|(k, _)| *k == koid).map(|(_, v)| *v)
        });
    }
}

/// Connect to the realm this component was created in, so the WM can manage its
/// own `shell` collection. `None` (an unrouted `fuchsia.component.Realm`) leaves
/// shell surfaces unavailable and the rest of the desktop working, the same
/// degrade-don't-die policy the cursor and the injector use.
pub(crate) fn connect_realm() -> Option<fcomponent::RealmProxy> {
    match connect_to_protocol::<fcomponent::RealmMarker>() {
        Ok(p) => {
            info!("E1: fuchsia.component.Realm connected; shell collection available");
            Some(p)
        }
        Err(e) => {
            warn!("E1: fuchsia.component.Realm unavailable ({e:?}); no shell surfaces");
            None
        }
    }
}

async fn destroy_child(
    realm: &fcomponent::RealmProxy,
    collection: &str,
    child_name: &str,
) -> Result<(), Error> {
    realm
        .destroy_child(&fdecl::ChildRef {
            name: child_name.to_string(),
            collection: Some(collection.to_string()),
        })
        .await
        .context("DestroyChild transport")?
        .map_err(|e| anyhow::anyhow!("DestroyChild refused: {e:?}"))
}

/// Resolve the surface's `ViewRef`, then park on `GetStatus` as a death watch.
///
/// `GetStatus` is a hanging get with exactly one variant, so the *second* call
/// never returns and its error is the client's death. Awaiting it once — which
/// is what `watch_tile` did until B8 caught it — means a surface that dies after
/// its first status leaves a ghost on screen forever.
fn watch_shell_surface(
    child_name: String,
    watcher: ui_comp::ChildViewWatcherProxy,
    internal_sender: UnboundedSender<MessageInternal>,
    scope: &fasync::ScopeHandle,
) {
    scope.spawn_local(async move {
        match watcher.get_view_ref().await {
            Ok(view_ref) => {
                if let Err(e) =
                    internal_sender.unbounded_send(MessageInternal::ShellSurfaceViewRef {
                        child_name: child_name.clone(),
                        view_ref,
                    })
                {
                    error!("E1: failed to send ShellSurfaceViewRef for {child_name}: {e:?}");
                }
            }
            Err(e) => {
                warn!("E1: get_view_ref failed for shell surface {child_name}: {e:?}");
            }
        }
        loop {
            match watcher.get_status().await {
                Ok(status) => info!("E1: shell surface {child_name} status {status:?}"),
                Err(e) => {
                    info!("E1: shell surface {child_name} died (channel closed): {e:?}");
                    if let Err(send_err) = internal_sender
                        .unbounded_send(MessageInternal::ShellSurfaceDied { child_name })
                    {
                        error!("E1: failed to send ShellSurfaceDied: {send_err:?}");
                    }
                    break;
                }
            }
        }
    });
}

/// SEC3 §6: installed apps' panel applets, offered to the panel's child and
/// to no other shell surface.
pub(crate) const APPLET_HOST: &str = "camellia.apps.AppletHost";

/// SEC3 §6: the dynamic offers a shell surface's child is created with:
/// `camellia.apps.AppletHost` for the panel, nothing for any other.
pub(crate) fn panel_offers(child_name: &str) -> Option<Vec<fdecl::Offer>> {
    (child_name == crate::wm::PANEL_NAME).then(|| {
        vec![fdecl::Offer::Protocol(fdecl::OfferProtocol {
            source: Some(fdecl::Ref::Parent(fdecl::ParentRef {})),
            source_name: Some(APPLET_HOST.to_string()),
            target_name: Some(APPLET_HOST.to_string()),
            dependency_type: Some(fdecl::DependencyType::Strong),
            availability: Some(fdecl::Availability::Required),
            ..Default::default()
        })]
    })
}

/// E6: how many property requests may wait for their views at once.
const PENDING_PROPERTIES_CAP: usize = 8;

/// E6: a surface's effective properties, for the log and Inspect.
fn describe(spec: &ShellSurfaceSpec) -> String {
    format!(
        "anchor={} layer={} margin={} zone={} keyboard={:?} pointer={:?}",
        spec.anchor().name(),
        spec.layer().name(),
        spec.margin,
        spec.reserve(),
        spec.keyboard_mode(),
        spec.pointer_mode(),
    )
}

#[cfg(test)]
mod sec3_tests {
    use super::*;

    /// SEC3 §6: the panel's child, and no other, is offered `AppletHost`.
    #[test]
    fn only_the_panel_is_offered_the_applet_host() {
        let offers = panel_offers(crate::wm::PANEL_NAME).expect("the panel");
        match &offers[..] {
            [fdecl::Offer::Protocol(p)] => {
                assert_eq!(p.source_name.as_deref(), Some(APPLET_HOST));
                assert_eq!(p.source, Some(fdecl::Ref::Parent(fdecl::ParentRef {})));
            }
            other => panic!("expected one protocol offer, got {other:?}"),
        }
        for other in
            ["camellia_dock", "camellia_launcher", "camellia_bg", "camellia_osd", "greeter"]
        {
            assert!(panel_offers(other).is_none(), "{other}");
        }
    }

    /// The manifests agree: the WM's collection takes dynamic offers, the
    /// session routes the protocol to the WM, and the panel uses it.
    #[test]
    fn the_route_is_declared() {
        let wm = include_str!("../meta/camellia_wm.cml");
        assert!(wm.contains("allowed_offers: \"static_and_dynamic\""));
        let session = include_str!("../../session/meta/camellia_session.cml");
        assert!(session.contains("protocol: \"camellia.apps.AppletHost\""));
        let panel = include_str!("../../camellia_panel/meta/camellia_panel.cml");
        assert!(panel.contains("\"camellia.apps.AppletHost\""));
    }
}
