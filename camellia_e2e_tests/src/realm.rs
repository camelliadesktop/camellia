// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Hermetic RealmBuilder topology (`Desktop`) and local component shims.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Error, anyhow, bail};
use diagnostics_reader::{ArchiveReader, DiagnosticsHierarchy};
use fidl::endpoints::{ServerEnd, create_proxy};
use fidl_camellia_settings as fsettings;
use fidl_camellia_test_puppet as fpuppet;
use fidl_camellia_window as fwin;
use fidl_fuchsia_element as felement;
use fidl_fuchsia_input as input;
use fidl_fuchsia_intl as fintl;
use fidl_fuchsia_mem as fmem;
use fidl_fuchsia_scheduler::RoleManagerMarker;
use fidl_fuchsia_session_scene as scene;
use fidl_fuchsia_sys2 as fsys;
use fidl_fuchsia_sysmem as fsysmem;
use fidl_fuchsia_sysmem2 as fsysmem2;
use fidl_fuchsia_tracing_provider::RegistryMarker as TracingRegistryMarker;
use fidl_fuchsia_ui_app as ui_app;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_focus::FocusChainListenerRegistryMarker;
use fidl_fuchsia_ui_input3::KeyboardMarker;
use fidl_fuchsia_ui_pointerinjector as pi;
use fidl_fuchsia_ui_test_input as finput;
use fidl_fuchsia_ui_test_scene as test_scene;
use fidl_fuchsia_vulkan_loader::LoaderMarker;
use fuchsia_async as fasync;
use fuchsia_component::server::ServiceFs;
use fuchsia_component_test::{
    Capability, ChildOptions, ChildRef, LocalComponentHandles, RealmBuilder, RealmInstance, Ref,
    Route,
};
use fuchsia_scenic::flatland::ViewCreationTokenPair;
use futures::channel::mpsc;
use futures::{StreamExt, TryStreamExt};

use crate::helpers::{Window, int_at, windows, with_timeout};
use crate::store;

pub(crate) const UI: &str = "ui";

pub(crate) const WM: &str = "wm";

pub(crate) const ICONS: &str = "icons";

pub(crate) const SCENE: &str = "scene";

pub(crate) const SETTINGS: &str = "settings";

pub(crate) const COMMANDS: &str = "commands";

pub(crate) const PICKER: &str = "picker";

pub(crate) const INTL: &str = "intl";

pub(crate) const UI_URL: &str = "flatland-scene-manager-test-ui-stack#meta/test-ui-stack.cm";

pub(crate) const WM_URL: &str = "camellia_wm#meta/camellia_wm.cm";

pub(crate) const ICONS_URL: &str = "camellia_icons#meta/camellia_icons.cm";

pub(crate) const PUPPET_URL: &str = "camellia_test_puppet#meta/camellia_test_puppet.cm";

pub(crate) const PICKER_URL: &str = "camellia_file_chooser#meta/camellia_file_chooser.cm";

/// What a realm's WM runs on, over the shipped defaults (`scale` is 1.0
/// unless a case asks otherwise). B8's deltas, for the
/// same reasons: scale 1.0 (coordinates are device pixels), motion off (an
/// end state is exact the moment it is reached, D6), and no shell surface,
/// dock or launcher (their packages are not in this test, and a realm that
/// relaunched them on a backoff would be measuring that).
pub(crate) fn test_overrides(scale: f32) -> String {
    format!(
        "(
    scale: (factor: {scale:?}),
    animations: (duration_scale: 0.0),
    shell_surface: [],
    dock: (enabled: false),
    launcher: (enabled: false),
)"
    )
}

/// How long any one wait may take. Generous: a case pays for Scenic, the WM
/// and its puppets starting cold.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(30);

/// `scene`: `scene.Manager.PresentRootView` -> `GraphicalPresenter.PresentView`.
pub(crate) async fn scene_shim(handles: LocalComponentHandles) -> Result<(), Error> {
    let presenter = handles.connect_to_protocol::<felement::GraphicalPresenterProxy>()?;
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|stream: scene::ManagerRequestStream| stream);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |stream| serve_scene_manager(stream, presenter.clone())).await;
    Ok(())
}

pub(crate) async fn serve_scene_manager(
    mut stream: scene::ManagerRequestStream,
    presenter: felement::GraphicalPresenterProxy,
) {
    while let Ok(Some(request)) = stream.try_next().await {
        match request {
            scene::ManagerRequest::PresentRootView { viewport_creation_token, responder } => {
                // No `ViewController`: the stack's presenter treats that
                // channel closing as a dismissal, which it does not support.
                let result = presenter
                    .present_view(
                        felement::ViewSpec {
                            viewport_creation_token: Some(viewport_creation_token),
                            ..Default::default()
                        },
                        None,
                        None,
                    )
                    .await;
                let reply = match result {
                    Ok(Ok(())) => Ok(()),
                    other => {
                        log::error!("scene shim: PresentView failed: {other:?}");
                        Err(scene::PresentRootViewError::InternalError)
                    }
                };
                let _ = responder.send(reply);
            }
            other => log::warn!("scene shim: unsupported request {other:?}"),
        }
    }
}

/// `settings`: `camellia.settings.Config`, one snapshot and then silence
/// (the hanging get never answers again; the configuration never changes).
pub(crate) async fn settings_provider(
    handles: LocalComponentHandles,
    scale: f32,
) -> Result<(), Error> {
    let defaults = include_str!("../../camellia_settings/data/defaults.ron");
    let effective = store::Store::new(defaults)
        .with_overrides(&test_overrides(scale))
        .map_err(|e| anyhow!("test_overrides: {e:?}"))?
        .effective();
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|stream: fsettings::ConfigRequestStream| stream);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |stream| serve_config(stream, effective.clone())).await;
    Ok(())
}

pub(crate) async fn serve_config(mut stream: fsettings::ConfigRequestStream, document: String) {
    let mut answered = false;
    // Later watches are held, never answered: the configuration never
    // changes, and dropping a responder would close the WM's channel.
    let mut parked = Vec::new();
    while let Ok(Some(fsettings::ConfigRequest::Watch { responder })) = stream.try_next().await {
        if answered {
            parked.push(responder);
            continue;
        }
        answered = true;
        let reply = (|| -> Result<fsettings::ConfigSnapshot, Error> {
            let bytes = document.as_bytes();
            let vmo = zx::Vmo::create(bytes.len() as u64)?;
            vmo.write(bytes, 0)?;
            Ok(fsettings::ConfigSnapshot {
                generation: Some(1),
                config: Some(fmem::Buffer { vmo, size: bytes.len() as u64 }),
                ..Default::default()
            })
        })();
        match reply {
            Ok(snapshot) => {
                let _ = responder.send(snapshot);
            }
            Err(e) => log::error!("settings: could not build the snapshot: {e:?}"),
        }
    }
}

/// `intl`: `fuchsia.intl.PropertyProvider`, always answering `profile`.
pub(crate) async fn intl_provider(
    handles: LocalComponentHandles,
    profile: fintl::Profile,
) -> Result<(), Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|stream: fintl::PropertyProviderRequestStream| stream);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |mut stream| {
        let profile = profile.clone();
        async move {
            while let Ok(Some(fintl::PropertyProviderRequest::GetProfile { responder })) =
                stream.try_next().await
            {
                let _ = responder.send(&profile);
            }
        }
    })
    .await;
    Ok(())
}

/// The queue each puppet's `Controller` drains, by puppet name.
type CommandQueues = Arc<Mutex<HashMap<String, mpsc::UnboundedReceiver<fpuppet::Command>>>>;

pub(crate) fn controller_name(puppet: &str) -> String {
    format!("{puppet}.camellia.test.puppet.Controller")
}

/// `commands`: one `camellia.test.puppet.Controller` per puppet (T5a). The
/// puppet asks for its next command with a hanging get; the case's
/// [`Desktop::command`] answers it.
pub(crate) async fn command_server(
    handles: LocalComponentHandles,
    names: Vec<String>,
    queues: CommandQueues,
) -> Result<(), Error> {
    let mut fs = ServiceFs::new();
    for name in names {
        let n = name.clone();
        fs.dir("svc").add_fidl_service_at(
            controller_name(&name),
            move |stream: fpuppet::ControllerRequestStream| (n.clone(), stream),
        );
    }
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |(name, mut stream)| {
        let queues = queues.clone();
        async move {
            let Some(mut rx) = queues.lock().unwrap().remove(&name) else {
                log::warn!("commands: a second Controller connection from {name}");
                return;
            };
            while let Ok(Some(fpuppet::ControllerRequest::Next { responder })) =
                stream.try_next().await
            {
                let Some(command) = rx.next().await else { return };
                if responder.send(&command).is_err() {
                    return;
                }
            }
        }
    })
    .await;
    Ok(())
}

// ---------------------------------------------------------------------------
// The realm
// ---------------------------------------------------------------------------

/// One test desktop: the UI stack, the WM, and puppet apps that exist but
/// are not yet windows (see [`Desktop::present`]).
pub(crate) struct Desktop {
    pub(crate) realm: RealmInstance,
    keyboard: Option<finput::KeyboardProxy>,
    mouse: Option<finput::MouseProxy>,
    /// What the virtual keyboard currently holds and the mouse has pressed.
    held: Vec<input::Key>,
    buttons: Vec<finput::MouseButton>,
    /// T5a: the sending end of each puppet's command queue.
    commands: HashMap<String, mpsc::UnboundedSender<fpuppet::Command>>,
}

impl Desktop {
    pub(crate) async fn new(puppets: &[&str]) -> Result<Self, Error> {
        Self::with_scale(puppets, 1.0).await
    }

    pub(crate) async fn with_scale(puppets: &[&str], scale: f32) -> Result<Self, Error> {
        Self::build(puppets, scale, false, None).await
    }

    /// S3.4: a realm with the system file chooser, routed as the user layer
    /// routes it, and its `FileChooser` offered to every puppet.
    pub(crate) async fn with_picker(puppets: &[&str]) -> Result<Self, Error> {
        Self::build(puppets, 1.0, true, None).await
    }

    /// N1: a realm whose puppets read `profile` before `main`. The WM does
    /// not: its gate is G8a's, unit-tested.
    pub(crate) async fn with_profile(
        puppets: &[&str],
        profile: fintl::Profile,
    ) -> Result<Self, Error> {
        Self::build(puppets, 1.0, false, Some(profile)).await
    }

    pub(crate) async fn build(
        puppets: &[&str],
        scale: f32,
        with_picker: bool,
        profile: Option<fintl::Profile>,
    ) -> Result<Self, Error> {
        let builder = RealmBuilder::new().await?;
        let ui = builder.add_child(UI, UI_URL, ChildOptions::new()).await?;
        let wm = builder.add_child(WM, WM_URL, ChildOptions::new().eager()).await?;
        let icons = builder.add_child(ICONS, ICONS_URL, ChildOptions::new()).await?;
        let shim = builder
            .add_local_child(SCENE, |h| Box::pin(scene_shim(h)), ChildOptions::new())
            .await?;
        let settings = builder
            .add_local_child(
                SETTINGS,
                move |h| Box::pin(settings_provider(h, scale)),
                ChildOptions::new(),
            )
            .await?;
        let mut senders = HashMap::new();
        let queues: CommandQueues = Arc::new(Mutex::new(HashMap::new()));
        for name in puppets {
            let (tx, rx) = mpsc::unbounded();
            senders.insert(name.to_string(), tx);
            queues.lock().unwrap().insert(name.to_string(), rx);
        }
        let names: Vec<String> = puppets.iter().map(|n| n.to_string()).collect();
        let command_names = names.clone();
        let commands = builder
            .add_local_child(
                COMMANDS,
                move |h| Box::pin(command_server(h, command_names.clone(), queues.clone())),
                ChildOptions::new(),
            )
            .await?;
        let mut children: Vec<ChildRef> = Vec::new();
        for name in puppets {
            children.push(builder.add_child(*name, PUPPET_URL, ChildOptions::new()).await?);
        }
        let picker = match with_picker {
            true => Some(builder.add_child(PICKER, PICKER_URL, ChildOptions::new()).await?),
            false => None,
        };
        // What a client draws with, routed to every puppet and to the picker.
        let clients: Vec<&ChildRef> = children.iter().chain(picker.iter()).collect();

        let mut diagnostics = Route::new()
            .capability(Capability::dictionary("diagnostics"))
            .from(Ref::parent())
            .to(&ui)
            .to(&wm)
            .to(&icons)
            .to(&shim)
            .to(&settings)
            .to(&commands);
        for p in &clients {
            diagnostics = diagnostics.to(*p);
        }
        builder.add_route(diagnostics).await?;

        // The stack's Scenic, as //src/ui/testing/context routes it.
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<RoleManagerMarker>())
                    .capability(Capability::protocol::<LoaderMarker>())
                    .capability(Capability::storage("tmp"))
                    .from(Ref::parent())
                    .to(&ui),
            )
            .await?;
        let mut sysmem = Route::new()
            .capability(Capability::protocol::<fsysmem::AllocatorMarker>())
            .capability(Capability::protocol::<fsysmem2::AllocatorMarker>())
            .capability(Capability::protocol::<TracingRegistryMarker>())
            .from(Ref::parent())
            .to(&ui)
            .to(&wm);
        for p in &clients {
            sysmem = sysmem.to(*p);
        }
        builder.add_route(sysmem).await?;
        // The WM's `/data` (window_states.json); a fresh realm has none.
        builder
            .add_route(
                Route::new().capability(Capability::storage("data")).from(Ref::parent()).to(&wm),
            )
            .await?;

        // What a session's WM gets from the platform.
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<FocusChainListenerRegistryMarker>())
                    .capability(Capability::protocol::<KeyboardMarker>())
                    .capability(Capability::protocol::<pi::RegistryMarker>())
                    .from(&ui)
                    .to(&wm),
            )
            .await?;
        let mut composition = Route::new()
            .capability(Capability::protocol::<ui_comp::FlatlandMarker>())
            .capability(Capability::protocol::<ui_comp::AllocatorMarker>())
            .from(&ui)
            .to(&wm);
        for p in &clients {
            composition = composition.to(*p);
        }
        builder.add_route(composition).await?;
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<felement::GraphicalPresenterMarker>())
                    .from(&ui)
                    .to(&shim),
            )
            .await?;
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<scene::ManagerMarker>())
                    .from(&shim)
                    .to(&wm),
            )
            .await?;
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<fsettings::ConfigMarker>())
                    .from(&settings)
                    .to(&wm),
            )
            .await?;
        let mut icons_route =
            Route::new().capability(Capability::directory("icons")).from(&icons).to(&wm);
        for p in &clients {
            icons_route = icons_route.to(*p);
        }
        builder.add_route(icons_route).await?;

        // S3.4: the picker gets what the user layer gives it.
        if let Some(picker) = &picker {
            builder
                .add_route(
                    Route::new()
                        .capability(Capability::protocol::<KeyboardMarker>())
                        .capability(Capability::protocol_by_name("camellia.window.WindowSelf"))
                        .capability(Capability::protocol_by_name(
                            "camellia.window.WindowGeometryRegistry",
                        ))
                        .from(&wm)
                        .to(picker),
                )
                .await?;
            builder
                .add_route(
                    Route::new()
                        .capability(Capability::storage("tmp"))
                        .from(Ref::parent())
                        .to(picker),
                )
                .await?;
            for p in &children {
                builder
                    .add_route(
                        Route::new()
                            .capability(Capability::protocol_by_name("camellia.files.FileChooser"))
                            .from(picker)
                            .to(p),
                    )
                    .await?;
            }
            // S3.5: so a case can stop the picker under its open dialogs.
            builder
                .add_route(
                    Route::new()
                        .capability(Capability::protocol::<fsys::LifecycleControllerMarker>())
                        .from(Ref::framework())
                        .to(Ref::parent()),
                )
                .await?;
        }

        if let Some(profile) = profile {
            let intl = builder
                .add_local_child(
                    INTL,
                    move |h| Box::pin(intl_provider(h, profile.clone())),
                    ChildOptions::new(),
                )
                .await?;
            let mut route = Route::new()
                .capability(Capability::protocol::<fintl::PropertyProviderMarker>())
                .from(&intl);
            for p in &children {
                route = route.to(p);
            }
            builder.add_route(route).await?;
        }

        // What an element gets from the WM, as `camellia_session` routes it
        // to `#elements`: the interposed keyboard and the self-request
        // surface.
        for (p, name) in children.iter().zip(puppets) {
            builder
                .add_route(
                    Route::new()
                        .capability(Capability::protocol::<KeyboardMarker>())
                        .capability(Capability::protocol_by_name("camellia.window.WindowSelf"))
                        .capability(Capability::protocol_by_name(
                            "camellia.window.WindowGeometryRegistry",
                        ))
                        .from(&wm)
                        .to(p),
                )
                .await?;
            // S3.4: the folder it offers the chooser as its own.
            builder
                .add_route(
                    Route::new().capability(Capability::storage("tmp")).from(Ref::parent()).to(p),
                )
                .await?;
            // T5a: its own command queue, under the protocol's real name.
            builder
                .add_route(
                    Route::new()
                        .capability(
                            Capability::protocol_by_name(controller_name(name))
                                .as_("camellia.test.puppet.Controller"),
                        )
                        .from(&commands)
                        .to(p),
                )
                .await?;
            // Each puppet's `ViewProvider`, exposed under its own name.
            builder
                .add_route(
                    Route::new()
                        .capability(
                            Capability::protocol::<ui_app::ViewProviderMarker>()
                                .as_(view_provider_name(name)),
                        )
                        .from(p)
                        .to(Ref::parent()),
                )
                .await?;
        }

        // What the test drives the realm with.
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<finput::RegistryMarker>())
                    .capability(Capability::protocol::<test_scene::ControllerMarker>())
                    .from(&ui)
                    .to(Ref::parent()),
            )
            .await?;
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<felement::GraphicalPresenterMarker>())
                    // E0's shell surface: what the WM tells a dock about
                    // each window, titles included.
                    .capability(Capability::protocol::<fwin::WindowManagerMarker>())
                    .from(&wm)
                    .to(Ref::parent()),
            )
            .await?;

        let realm = builder.build().await?;
        let desktop = Self {
            realm,
            keyboard: None,
            mouse: None,
            held: vec![],
            buttons: vec![],
            commands: senders,
        };
        desktop.wait_presented().await?;
        Ok(desktop)
    }

    /// Wait until the WM's root view has been presented into the scene.
    pub(crate) async fn wait_presented(&self) -> Result<(), Error> {
        let controller =
            self.realm.root.connect_to_protocol_at_exposed_dir::<test_scene::ControllerProxy>()?;
        with_timeout("the WM's root view to be presented", controller.watch_view_presentation())
            .await?
            .context("Controller.WatchViewPresentation")?;
        Ok(())
    }

    /// Present puppet `name` as a window, the way `element_manager` does,
    /// and return its WM window id once the WM has placed it.
    pub(crate) async fn present(&self, name: &str) -> Result<u64, Error> {
        self.present_with(name, None).await
    }

    /// `present`, handing the WM a `ViewController` as `element_manager`
    /// does: the WM closing it is what destroys the element.
    pub(crate) async fn present_with(
        &self,
        name: &str,
        view_controller: Option<ServerEnd<felement::ViewControllerMarker>>,
    ) -> Result<u64, Error> {
        let before: Vec<u64> =
            windows(&self.wm_tree_now().await?).into_iter().map(|w| w.id).collect();
        let view_provider = self
            .realm
            .root
            .connect_to_named_protocol_at_exposed_dir::<ui_app::ViewProviderMarker>(
                &view_provider_name(name),
            )?;
        let ViewCreationTokenPair { view_creation_token, viewport_creation_token } =
            ViewCreationTokenPair::new()?;
        view_provider.create_view2(ui_app::CreateView2Args {
            view_creation_token: Some(view_creation_token),
            ..Default::default()
        })?;
        let presenter = self
            .realm
            .root
            .connect_to_protocol_at_exposed_dir::<felement::GraphicalPresenterProxy>()?;
        presenter
            .present_view(
                felement::ViewSpec {
                    viewport_creation_token: Some(viewport_creation_token),
                    annotations: Some(vec![felement::Annotation {
                        key: felement::AnnotationKey {
                            namespace: "element_manager".to_string(),
                            value: "url".to_string(),
                        },
                        value: felement::AnnotationValue::Text(PUPPET_URL.to_string()),
                    }]),
                    ..Default::default()
                },
                None,
                view_controller,
            )
            .await?
            .map_err(|e| anyhow!("GraphicalPresenter.PresentView: {e:?}"))?;
        let tree = self
            .wait_wm(&format!("puppet {name} to become a placed window"), |t| {
                windows(t).iter().any(|w| !before.contains(&w.id) && w.visible)
            })
            .await?;
        windows(&tree)
            .into_iter()
            .find(|w| !before.contains(&w.id))
            .map(|w| w.id)
            .ok_or_else(|| anyhow!("no new window"))
    }

    /// T5a: send `puppet` a command. It applies it asynchronously; wait on
    /// its `commands_done_total` or, better, on the effect.
    pub(crate) fn command(&self, puppet: &str, command: fpuppet::Command) -> Result<(), Error> {
        self.commands
            .get(puppet)
            .ok_or_else(|| anyhow!("no puppet {puppet}"))?
            .unbounded_send(command)
            .map_err(|e| anyhow!("puppet {puppet}'s queue is gone: {e}"))
    }

    pub(crate) fn window_manager(&self) -> Result<fwin::WindowManagerProxy, Error> {
        self.realm.root.connect_to_protocol_at_exposed_dir::<fwin::WindowManagerProxy>()
    }

    // -- reading facts ------------------------------------------------------

    pub(crate) async fn tree_of(&self, child: &str) -> Option<DiagnosticsHierarchy> {
        let selector = format!("realm_builder\\:{}/{child}:root", self.realm.root.child_name());
        ArchiveReader::inspect()
            .add_selector(selector)
            .snapshot()
            .await
            .ok()?
            .into_iter()
            .next()?
            .payload
    }

    pub(crate) async fn wm_tree_now(&self) -> Result<DiagnosticsHierarchy, Error> {
        self.wait_wm("the WM's Inspect tree", |_| true).await
    }

    /// Poll a child's Inspect tree until `pred` holds (T2: wait on handled
    /// facts, never on time).
    pub(crate) async fn wait_on(
        &self,
        child: &str,
        what: &str,
        pred: impl Fn(&DiagnosticsHierarchy) -> bool,
    ) -> Result<DiagnosticsHierarchy, Error> {
        let deadline = fasync::MonotonicInstant::after(TIMEOUT.into());
        let mut last = None;
        loop {
            if let Some(tree) = self.tree_of(child).await {
                if pred(&tree) {
                    return Ok(tree);
                }
                last = Some(tree);
            }
            if fasync::MonotonicInstant::now() > deadline {
                bail!("timed out waiting for {what}; last {child} tree: {last:#?}");
            }
            // Pacing for the poll, not a wait for the condition.
            fasync::Timer::new(Duration::from_millis(50)).await;
        }
    }

    pub(crate) async fn wait_wm(
        &self,
        what: &str,
        pred: impl Fn(&DiagnosticsHierarchy) -> bool,
    ) -> Result<DiagnosticsHierarchy, Error> {
        self.wait_on(WM, what, pred).await
    }

    pub(crate) async fn wait_puppet(
        &self,
        name: &str,
        what: &str,
        pred: impl Fn(&DiagnosticsHierarchy) -> bool,
    ) -> Result<DiagnosticsHierarchy, Error> {
        self.wait_on(name, &format!("puppet {name}: {what}"), pred).await
    }

    pub(crate) async fn window(&self, id: u64) -> Result<Window, Error> {
        windows(&self.wm_tree_now().await?)
            .into_iter()
            .find(|w| w.id == id)
            .ok_or_else(|| anyhow!("window {id} is not listed"))
    }

    // -- driving input --------------------------------------------------------

    pub(crate) async fn keyboard(&mut self) -> Result<finput::KeyboardProxy, Error> {
        if self.keyboard.is_none() {
            let (proxy, server) = create_proxy::<finput::KeyboardMarker>();
            self.registry()?
                .register_keyboard(finput::RegistryRegisterKeyboardRequest {
                    device: Some(server),
                    ..Default::default()
                })
                .await?;
            self.keyboard = Some(proxy);
        }
        Ok(self.keyboard.clone().unwrap())
    }

    pub(crate) async fn mouse(&mut self) -> Result<finput::MouseProxy, Error> {
        if self.mouse.is_none() {
            let (proxy, server) = create_proxy::<finput::MouseMarker>();
            self.registry()?
                .register_mouse(finput::RegistryRegisterMouseRequest {
                    device: Some(server),
                    ..Default::default()
                })
                .await?;
            self.mouse = Some(proxy);
        }
        Ok(self.mouse.clone().unwrap())
    }

    pub(crate) fn registry(&self) -> Result<finput::RegistryProxy, Error> {
        self.realm.root.connect_to_protocol_at_exposed_dir::<finput::RegistryProxy>()
    }

    /// Send one keyboard report: everything held plus `extra`.
    pub(crate) async fn report_keys(&mut self, extra: &[input::Key]) -> Result<(), Error> {
        let mut keys = self.held.clone();
        keys.extend_from_slice(extra);
        self.keyboard()
            .await?
            .simulate_key_event(&finput::KeyboardSimulateKeyEventRequest {
                pressed_keys: Some(keys),
                ..Default::default()
            })
            .await?;
        Ok(())
    }

    /// Hold `key` down until [`Desktop::release`] (T1 fact 1: a report that
    /// keeps a key in the pressed set holds it).
    pub(crate) async fn hold(&mut self, key: input::Key) -> Result<(), Error> {
        self.held.push(key);
        self.report_keys(&[]).await
    }

    pub(crate) async fn release(&mut self, key: input::Key) -> Result<(), Error> {
        self.held.retain(|k| *k != key);
        self.report_keys(&[]).await
    }

    /// Press and release `key` with whatever is held.
    pub(crate) async fn tap(&mut self, key: input::Key) -> Result<(), Error> {
        self.report_keys(&[key]).await?;
        self.report_keys(&[]).await
    }

    pub(crate) async fn mouse_report(&mut self, dx: i64, dy: i64) -> Result<(), Error> {
        let buttons = self.buttons.clone();
        self.mouse()
            .await?
            .simulate_mouse_event(&finput::MouseSimulateMouseEventRequest {
                pressed_buttons: Some(buttons),
                movement_x: Some(dx),
                movement_y: Some(dy),
                ..Default::default()
            })
            .await?;
        Ok(())
    }

    /// Put the pointer at `(x, y)` and wait until the WM has handled it.
    /// Open-loop after homing, as `wm-ctl input` does (T1): motion is applied
    /// 1:1 and the cursor clamps at the display's edges.
    pub(crate) async fn move_to(&mut self, x: i64, y: i64) -> Result<(), Error> {
        for _ in 0..3 {
            self.mouse_report(-1000, -1000).await?;
        }
        let (mut rx, mut ry) = (x, y);
        while rx != 0 || ry != 0 {
            let (sx, sy) = (rx.clamp(-1000, 1000), ry.clamp(-1000, 1000));
            self.mouse_report(sx, sy).await?;
            rx -= sx;
            ry -= sy;
        }
        self.wait_wm(&format!("the pointer to reach ({x}, {y})"), |t| {
            int_at(t, &["input", "mouse_x"]) == Some(x)
                && int_at(t, &["input", "mouse_y"]) == Some(y)
        })
        .await?;
        Ok(())
    }

    /// Click the primary button at `(x, y)`, waiting for the WM to handle
    /// the press and the release.
    pub(crate) async fn click(&mut self, x: i64, y: i64) -> Result<(), Error> {
        self.move_to(x, y).await?;
        for buttons in [vec![finput::MouseButton::First], vec![]] {
            self.buttons = buttons;
            self.mouse_report(0, 0).await?;
            // T1: the WM's canonical mask, bit N for button N, primary = 1.
            let want = if self.buttons.is_empty() { 0 } else { 1 << 1 };
            self.wait_wm("the button change to be handled", |t| {
                int_at(t, &["input", "mouse_buttons"]) == Some(want)
            })
            .await?;
        }
        Ok(())
    }

    /// G4b: press the primary button at `(x, y)`, move by `(dx, dy)` and
    /// release, waiting for the WM to handle each step.
    pub(crate) async fn drag(&mut self, x: i64, y: i64, dx: i64, dy: i64) -> Result<(), Error> {
        self.move_to(x, y).await?;
        self.buttons = vec![finput::MouseButton::First];
        self.mouse_report(0, 0).await?;
        self.wait_wm("the drag's press", |t| {
            int_at(t, &["input", "mouse_buttons"]) == Some(1 << 1)
        })
        .await?;
        self.mouse_report(dx, dy).await?;
        let (tx, ty) = (x + dx, y + dy);
        self.wait_wm("the drag's motion", |t| {
            int_at(t, &["input", "mouse_x"]) == Some(tx)
                && int_at(t, &["input", "mouse_y"]) == Some(ty)
        })
        .await?;
        self.buttons = vec![];
        self.mouse_report(0, 0).await?;
        self.wait_wm("the drag's release", |t| int_at(t, &["input", "mouse_buttons"]) == Some(0))
            .await?;
        Ok(())
    }
}

pub(crate) fn view_provider_name(puppet: &str) -> String {
    format!("{puppet}.fuchsia.ui.app.ViewProvider")
}

// ---------------------------------------------------------------------------
// Reading Inspect
// ---------------------------------------------------------------------------
