// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! camellia_wm — Camellia's full-featured (tiling + floating hybrid)
//! Hyprland/COSMIC-inspired window manager.

mod animation;
mod bootstrap;
mod chip_tile;
mod chrome;
mod chrome_fonts;
mod chrome_tile;
mod close_apps;
mod config;
mod cursor;
mod curtain;
mod desktop;
mod dispatch;
mod display_corners;
mod drag_icon;
mod drag_session;
mod focus;
mod frame;
mod grabs;
mod injector;
mod inspect;
mod intl;
mod keyboard;
mod layout;
mod layout_data;
mod lifecycle;
mod listeners;
mod messages;
mod pointer;
mod pointer_input;
mod popup;
mod present;
mod privileged;
mod reconfig;
mod render;
mod ring_tile;
mod scope;
mod screen_power;
mod self_requests;
mod settings;
mod shadow_tile;
mod shell;
mod snapshot;
#[cfg(test)]
mod tests;
mod user_state;
mod view_registry;
mod viewport;
mod window_inspect;
mod window_ops;
mod window_service;
mod window_store;
mod wm;

use anyhow::Error;
use fidl_camellia_window;
use fidl_fuchsia_element as element;
use fidl_fuchsia_session_window as window;
use fidl_fuchsia_ui_input3 as input3;
use fuchsia_async as fasync;
use fuchsia_component::server::{ServiceFs, ServiceObj};
use futures::channel::mpsc::{Sender, UnboundedSender};
use futures::{SinkExt, StreamExt, TryStreamExt};
use log::{error, info, warn};

pub(crate) use viewport::{ChromeConfig, ChromeHit};
pub(crate) use wm::{CamelliaWm, MessageInternal};

use crate::layout::TileId;

const NUM_CONCURRENT_REQUESTS: usize = 5;

enum ExposedServices {
    GraphicalPresenter(element::GraphicalPresenterRequestStream),
    WindowManager(window::ManagerRequestStream),
    Keyboard(input3::KeyboardRequestStream),
    WindowGeometryRegistry(fidl_camellia_window::WindowGeometryRegistryRequestStream),
    /// E0, privileged: observe and control *every* window. Routed to shell
    /// components only — `#elements` is never offered it.
    CamelliaWindowManager(fidl_camellia_window::WindowManagerRequestStream),
    /// E0, unprivileged: an application's requests about its own windows.
    CamelliaWindowSelf(fidl_camellia_window::WindowSelfRequestStream),
    /// P1a step 2: bring an app forward by app id. Routed to the app host
    /// only.
    AppActivator(fidl_camellia_window::AppActivatorRequestStream),
    /// F10: tiling and keep-the-screen-on, for the display applet alone.
    DesktopControl(fidl_camellia_window::DesktopControlRequestStream),
    /// B36: the keyboard's owner, for the clipboard alone.
    FocusObserver(fidl_camellia_window::FocusObserverRequestStream),
}

fn expose_services() -> Result<ServiceFs<ServiceObj<'static, ExposedServices>>, Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(ExposedServices::GraphicalPresenter);
    fs.dir("svc").add_fidl_service(ExposedServices::WindowManager);
    fs.dir("svc").add_fidl_service(ExposedServices::Keyboard);
    fs.dir("svc").add_fidl_service(ExposedServices::WindowGeometryRegistry);
    fs.dir("svc").add_fidl_service(ExposedServices::CamelliaWindowManager);
    fs.dir("svc").add_fidl_service(ExposedServices::CamelliaWindowSelf);
    fs.dir("svc").add_fidl_service(ExposedServices::AppActivator);
    fs.dir("svc").add_fidl_service(ExposedServices::DesktopControl);
    fs.dir("svc").add_fidl_service(ExposedServices::FocusObserver);
    fs.take_and_serve_directory_handle()?;
    Ok(fs)
}

/// Bounded capacity for untrusted client requests (`WindowSelf`,
/// `WindowGeometryRegistry`, `Keyboard`). Internal WM pumps (Scenic, input,
/// timers) use `internal_sender` and preempt this queue via `select_biased!`.
const CLIENT_CHANNEL_CAPACITY: usize = 256;

fn run_services(
    fs: ServiceFs<ServiceObj<'static, ExposedServices>>,
    internal_sender: UnboundedSender<MessageInternal>,
    client_sender: Sender<MessageInternal>,
) {
    scope::services().spawn_local(async move {
        fs.for_each_concurrent(NUM_CONCURRENT_REQUESTS, |service: ExposedServices| async {
            match service {
                ExposedServices::GraphicalPresenter(stream) => {
                    run_graphical_presenter_service(stream, internal_sender.clone());
                }
                ExposedServices::WindowManager(stream) => {
                    run_window_manager_service(stream, internal_sender.clone());
                }
                ExposedServices::Keyboard(stream) => {
                    run_keyboard_service(stream, client_sender.clone());
                }
                ExposedServices::WindowGeometryRegistry(stream) => {
                    run_window_geometry_registry_service(stream, client_sender.clone());
                }
                ExposedServices::CamelliaWindowManager(stream) => {
                    window_service::run_window_manager_service(stream, internal_sender.clone());
                }
                ExposedServices::CamelliaWindowSelf(stream) => {
                    window_service::run_window_self_service(stream, client_sender.clone());
                }
                ExposedServices::AppActivator(stream) => {
                    window_service::run_app_activator_service(stream, internal_sender.clone());
                }
                ExposedServices::DesktopControl(stream) => {
                    window_service::run_desktop_control_service(stream, internal_sender.clone());
                }
                ExposedServices::FocusObserver(stream) => {
                    window_service::run_focus_observer_service(stream, internal_sender.clone());
                }
            }
        })
        .await;
    });
}

fn run_keyboard_service(
    mut request_stream: input3::KeyboardRequestStream,
    mut client_sender: Sender<MessageInternal>,
) {
    scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            match request {
                input3::KeyboardRequest::AddListener { view_ref, listener, responder } => {
                    let koid = match view_ref.reference.as_handle_ref().koid() {
                        Ok(k) => k,
                        Err(e) => {
                            error!(
                                "Failed to get koid from view_ref in run_keyboard_service: {:?}",
                                e
                            );
                            continue;
                        }
                    };
                    let listener_proxy = listener.into_proxy();
                    if let Err(e) = client_sender
                        .send(MessageInternal::RegisterKeyboardListener {
                            view_ref_koid: koid,
                            listener: listener_proxy,
                        })
                        .await
                    {
                        error!("Failed to send RegisterKeyboardListener to client_sender: {:?}", e);
                        break;
                    }
                    if let Err(e) = responder.send() {
                        error!("Failed to respond to AddListener: {:?}", e);
                    }
                }
            }
        }
    });
}

fn run_window_geometry_registry_service(
    mut request_stream: fidl_camellia_window::WindowGeometryRegistryRequestStream,
    mut client_sender: Sender<MessageInternal>,
) {
    scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            match request {
                fidl_camellia_window::WindowGeometryRegistryRequest::RegisterPreferredGeometry {
                    view_ref,
                    width,
                    height,
                    ..
                } => {
                    // SEC2: the caller's own view, by the `ViewRef` it holds.
                    let Some(view_ref_koid) = crate::window_service::view_ref_koid(&view_ref) else {
                        log::warn!("SEC2: RegisterPreferredGeometry with a handle that is not a ViewRef; closing");
                        break;
                    };
                    if let Err(e) = client_sender
                        .send(MessageInternal::RegisterPreferredGeometry {
                            view_ref_koid,
                            width,
                            height,
                        })
                        .await
                    {
                        error!(
                            "Failed to send RegisterPreferredGeometry to client_sender: {:?}",
                            e
                        );
                        break;
                    }
                }
            }
        }
    });
}

fn run_graphical_presenter_service(
    mut request_stream: element::GraphicalPresenterRequestStream,
    mut internal_sender: UnboundedSender<MessageInternal>,
) {
    scope::services().spawn_local(async move {
        loop {
            match request_stream.try_next().await {
                Ok(Some(request)) => {
                    internal_sender = handle_graphical_presenter_request(request, internal_sender);
                }
                Ok(None) => {
                    info!("GraphicalPresenter stream ended");
                    return;
                }
                Err(e) => {
                    error!("Error reading GraphicalPresenter request: {e}");
                    return;
                }
            }
        }
    });
}

fn handle_graphical_presenter_request(
    request: element::GraphicalPresenterRequest,
    internal_sender: UnboundedSender<MessageInternal>,
) -> UnboundedSender<MessageInternal> {
    match request {
        element::GraphicalPresenterRequest::PresentView {
            view_spec,
            annotation_controller,
            view_controller_request,
            responder,
        } => {
            let annotation_controller = annotation_controller.map(|p| p.into_proxy());
            let view_controller_request_stream = view_controller_request.map(|r| r.into_stream());
            if let Err(e) =
                internal_sender.unbounded_send(MessageInternal::GraphicalPresenterPresentView {
                    view_spec,
                    annotation_controller,
                    view_controller_request_stream,
                    responder,
                })
            {
                error!("Failed to send GraphicalPresenterPresentView: {e:?}");
            }
        }
    }
    internal_sender
}

pub fn run_tile_controller_request_stream(
    tile_id: TileId,
    mut request_stream: element::ViewControllerRequestStream,
    internal_sender: UnboundedSender<MessageInternal>,
    scope: &fasync::ScopeHandle,
) {
    scope.spawn_local(async move {
        if let Some(Ok(element::ViewControllerRequest::Dismiss { control_handle })) =
            request_stream.next().await
        {
            if let Err(e) = internal_sender
                .unbounded_send(MessageInternal::DismissClient { tile_id, control_handle })
            {
                error!("Failed to send DismissClient: {e:?}");
            }
        }
    });
}

fn run_window_manager_service(
    mut request_stream: window::ManagerRequestStream,
    mut internal_sender: UnboundedSender<MessageInternal>,
) {
    scope::services().spawn_local(async move {
        loop {
            match request_stream.try_next().await {
                Ok(Some(request)) => {
                    internal_sender = handle_window_manager_request(request, internal_sender);
                }
                Ok(None) => {
                    info!("window.Manager stream ended");
                    return;
                }
                Err(e) => {
                    error!("Error reading window.Manager request: {e}");
                    return;
                }
            }
        }
    });
}

fn handle_window_manager_request(
    request: window::ManagerRequest,
    internal_sender: UnboundedSender<MessageInternal>,
) -> UnboundedSender<MessageInternal> {
    match request {
        window::ManagerRequest::List { responder } => {
            if let Err(e) = internal_sender
                .unbounded_send(MessageInternal::WindowManagerListViews { responder })
            {
                error!("Failed to send WindowManagerListViews: {e:?}");
            }
        }
        window::ManagerRequest::SetOrder { old_position, new_position, responder } => {
            if let Err(e) = internal_sender.unbounded_send(MessageInternal::WindowManagerSetOrder {
                old_position: old_position as usize,
                new_position: new_position as usize,
                responder,
            }) {
                error!("Failed to send WindowManagerSetOrder: {e:?}");
            }
        }
        window::ManagerRequest::Cycle { responder } => {
            if let Err(e) =
                internal_sender.unbounded_send(MessageInternal::WindowManagerCycle { responder })
            {
                error!("Failed to send WindowManagerCycle: {e:?}");
            }
        }
        window::ManagerRequest::Focus { position, responder } => {
            if let Err(e) =
                internal_sender.unbounded_send(MessageInternal::WindowManagerFocusView {
                    position: position as usize,
                    responder,
                })
            {
                error!("Failed to send WindowManagerFocusView: {e:?}");
            }
        }
        _ => {
            warn!("Unhandled window.Manager request");
        }
    }
    internal_sender
}

/// U4: report the logged-in account to the message loop, which relaunches
/// the shell when it changes. Without `camellia.accounts.Session` (a test
/// realm) the shell simply never relaunches.
fn watch_account(sender: UnboundedSender<MessageInternal>) {
    scope::feeds().spawn_local(async move {
        let session = match fuchsia_component::client::connect_to_protocol::<
            fidl_camellia_accounts::SessionMarker,
        >() {
            Ok(s) => s,
            Err(e) => {
                info!("U4: no camellia.accounts.Session ({e:?}); the shell will not follow logins");
                let _ = sender.unbounded_send(MessageInternal::AccountsAbsent);
                return;
            }
        };
        // U5 fix 1: whether the daemon has ever reported. Until it has, the
        // curtain is up; a failure before the first report means there is no
        // daemon (a test realm), one after it leaves the last state standing.
        let mut reported = false;
        loop {
            match session.watch_state().await {
                Ok(status) => {
                    let account = camellia_session_client::account_of(&status);
                    let state = status.state;
                    reported = true;
                    if sender
                        .unbounded_send(MessageInternal::AccountChanged { account, state })
                        .is_err()
                    {
                        return;
                    }
                }
                Err(e) => {
                    info!("U4: Session.WatchState ended ({e:?}); the shell will not follow logins");
                    let _ = sender.unbounded_send(if reported {
                        MessageInternal::AccountsGone
                    } else {
                        MessageInternal::AccountsAbsent
                    });
                    return;
                }
            }
        }
    });
}

#[fuchsia::main(logging = true)]
async fn main() -> Result<(), Error> {
    info!("CamelliaWM starting (build: credit-gated presents + grabs)");

    // DEBT14: every task the WM spawns belongs to this root scope (or a
    // per-entity child of it) and is cancelled when `main` exits.
    let root_scope = fasync::Scope::new_with_name("camellia_wm");
    scope::install(&root_scope);

    // B7: publish the WM's per-frame timing / allocation / present-pipeline
    // Inspect tree (readable with `ffx inspect`) and register a trace provider
    // so `ffx trace --categories camellia` sees the input -> layout -> raster ->
    // present flow. Both degrade gracefully if their capability is unrouted.
    // The publish guard must outlive the message loop, so it is bound here.
    let inspector = fuchsia_inspect::component::inspector();
    let _inspect_publish =
        inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
    fuchsia_trace_provider::trace_provider_create_with_fdio();
    let inspect = wm::WmInspect::new(inspector.root());

    let (internal_sender, mut internal_receiver) =
        futures::channel::mpsc::unbounded::<MessageInternal>();
    let (client_sender, mut client_receiver) =
        futures::channel::mpsc::channel::<MessageInternal>(CLIENT_CHANNEL_CAPACITY);

    let fs = expose_services()?;

    let mut wm = Box::new(Box::pin(CamelliaWm::new(internal_sender.clone(), inspect)).await?);

    // Lay out and present once at bring-up, before any event arrives.
    //
    // Without this an **empty desktop renders nothing at all**: the backdrop is
    // created at 1x1 and only sized inside `layout_tiles`, which until now was
    // reached solely from an event -- a window launch, a keypress, a config
    // reload. So a freshly started session showed an unpainted screen (captured
    // as literally `(0, 0, 0, 0)`) instead of `[theme] background_color`, until
    // the user launched something. It went unnoticed because launching
    // something is the first thing anyone does. Found by B8's golden harness,
    // whose `blank_session` scenario is the only thing that ever looked at an
    // empty desktop straight after start.
    wm.layout_tiles()?;
    wm.queue_present();

    // G8a: the first launch -- the greeter's too -- waits until the profile
    // holds the language the settings service writes (§5.4), behind the
    // curtain's fill; at most `intl_gate::WAIT_MS`.
    let section = wm.session.intl.section().clone();
    if let Some(locales) = intl::boot_profile(&section).await {
        wm.on_intl_profile(locales).await;
    }

    // E1: launch and embed the configured shell surfaces. After the first
    // layout, so the strut a surface reserves lands on a scene that already
    // exists; the embed relayouts again when each view resolves.
    wm.sync_shell_surfaces().await;
    wm.session.intl.launched();
    wm.record_intl();
    intl::watch_profile(internal_sender.clone());

    run_services(fs, internal_sender.clone(), client_sender);
    watch_account(internal_sender.clone());
    curtain::start_idle_tick(internal_sender.clone());

    // A20: an error here is fatal -- in practice every one is a closed
    // Flatland channel, after which nothing the WM owns can be drawn -- so
    // stopping is right. But it must *look* like a failure: returning the error
    // makes `#[fuchsia::main]` log it and exit non-zero, so the component
    // framework and the session see a crash rather than a clean exit (which is
    // what H7's restart resilience will key on).
    //
    // `select_biased!` always drains internal pumps (Scenic, input, timers,
    // lifecycle) ahead of untrusted client requests so client traffic cannot
    // starve input or frame pacing.
    loop {
        let message = futures::select_biased! {
            msg = internal_receiver.next() => match msg {
                Some(m) => m,
                None => break,
            },
            msg = client_receiver.next() => match msg {
                Some(m) => m,
                None => continue,
            },
        };
        if let Err(e) = wm.handle_message(message).await {
            error!("Fatal error handling message; the window manager is exiting: {e:#}");
            return Err(e.context("camellia_wm message loop"));
        }
    }

    // Unreachable while `wm` holds a sender, which it does for its lifetime;
    // kept honest rather than `unreachable!()` because a clean end of the
    // channel is still an orderly shutdown.
    Ok(())
}
