// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Camellia web_view_app — a thin element that connects to
//! `fuchsia.web.ContextProvider`, creates a `Frame`, navigates it to
//! the configured URL, and hands the rendered surface to the session
//! via `fuchsia.ui.app.ViewProvider.CreateView2`.
//!
//! Layout sketch:
//!
//! ```text
//!  session (workbench)
//!      │  ViewProvider.CreateView2(ViewCreationToken)
//!      ▼
//!  camellia_web_view_app  ── connects to ── fuchsia.web.ContextProvider
//!      │                                          │ Create(svc=/svc, NETWORK|AUDIO)
//!      │                                          ▼
//!      │                                  fuchsia.web.Context (web_engine)
//!      │                                          │ CreateFrame
//!      │                                          ▼
//!      │                                  fuchsia.web.Frame
//!      │                                          │ GetNavigationController
//!      │                                          │ LoadUrl(<config.url>)
//!      └────────── Frame.CreateView2(token) ──────┘
//! ```
//!
//! Configuration comes from the bundled structured-config values (see
//! `web_view_app_config_default.json5`), and can be overridden at
//! `ffx component start` time with `--config 'url="..."'`.

use anyhow::{Context, Result};
use fidl::endpoints::{DiscoverableProtocolMarker, ServerEnd, create_proxy};
use fidl_fuchsia_io as fio;
use fidl_fuchsia_ui_app::{ViewProviderRequest, ViewProviderRequestStream};
use fidl_fuchsia_ui_views::ViewCreationToken;
use fidl_fuchsia_web as fweb;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::ServiceFs;
use futures::channel::mpsc::{self, UnboundedSender};
use futures::{StreamExt, TryStreamExt};

use camellia_web_view_app_config::Config;

#[fuchsia::main(logging_tags = ["camellia", "web_view_app"])]
async fn main() -> Result<()> {
    let config = Config::take_from_startup_handle();
    log::info!("camellia_web_view_app starting; url={}", config.url);

    // TEST: Connect to fuchsia.buildinfo.Provider
    log::info!("TEST: Connecting to fuchsia.buildinfo.Provider...");
    match connect_to_protocol::<fidl_fuchsia_buildinfo::ProviderMarker>() {
        Ok(buildinfo_provider) => match buildinfo_provider.get_build_info().await {
            Ok(info) => log::info!("TEST: Successfully got build info: {:?}", info),
            Err(e) => log::error!("TEST: Failed to get build info response: {:?}", e),
        },
        Err(e) => log::error!("TEST: Failed to connect to fuchsia.buildinfo.Provider: {:?}", e),
    }

    // 1. Connect to the web engine factory. This is routed in from the
    //    workbench session — see meta/web_view_app.cml.
    let context_provider = connect_to_protocol::<fweb::ContextProviderMarker>()
        .context("connect to fuchsia.web.ContextProvider")?;

    // 2. Clone our own `/svc` so the web Context can reach the services
    //    declared in the chromium shards (fonts, sysmem, Flatland, ...).
    //    CreateContextParams.service_directory expects a `ClientEnd`, so
    //    convert the Proxy returned by `clone_namespace_svc`.
    // Create custom directory proxy for the web engine.
    let (client_end, server_end) = fidl::endpoints::create_endpoints::<fio::DirectoryMarker>();
    spawn_custom_directory_server(server_end);
    let svc_dir = client_end;

    // 3. Host fuchsia.ui.app.ViewProvider. We expect exactly one
    //    CreateView2 call from the session and feed the token through
    //    an mpsc into the main task.
    let (view_tx, mut view_rx) = mpsc::unbounded::<ViewCreationToken>();
    spawn_view_provider_server(view_tx)?;

    // 4. Wait for the session's CreateView2.
    let view_creation_token =
        view_rx.next().await.context("ViewProvider channel closed before CreateView2")?;
    log::info!("got ViewCreationToken from session");

    // 5. Create a web Context. NETWORK is required for HTTPS; AUDIO is
    //    cheap to enable and lets media pages work.
    let (context, context_server) = create_proxy::<fweb::ContextMarker>();
    context_provider
        .create(
            fweb::CreateContextParams {
                service_directory: Some(svc_dir),
                features: Some(
                    fweb::ContextFeatureFlags::NETWORK
                        | fweb::ContextFeatureFlags::AUDIO
                        | fweb::ContextFeatureFlags::DISABLE_DYNAMIC_CODE_GENERATION,
                ),
                ..Default::default()
            },
            context_server,
        )
        .context("ContextProvider.Create")?;

    // 6. Create a Frame and navigate it to the configured URL.
    let (frame, frame_server) = create_proxy::<fweb::FrameMarker>();
    context.create_frame(frame_server).context("Context.CreateFrame")?;

    let (nav, nav_server) = create_proxy::<fweb::NavigationControllerMarker>();
    frame.get_navigation_controller(nav_server).context("Frame.GetNavigationController")?;

    nav.load_url(&config.url, fweb::LoadUrlParams::default())
        .await
        .context("NavigationController.LoadUrl FIDL call")?
        .map_err(|e| anyhow::anyhow!("LoadUrl failed: {e:?}"))?;
    log::info!("LoadUrl({}) accepted by NavigationController", config.url);

    // 7. Hand the Frame's view to the session via the token from step 4.
    frame
        .create_view2(fweb::CreateView2Args {
            view_creation_token: Some(view_creation_token),
            ..Default::default()
        })
        .context("Frame.CreateView2")?;
    log::info!("web_view bound to session view; rendering");

    // 8. Stay alive until something tears us down. Dropping `frame` or
    //    `context` would close the Channel and the web instance would
    //    exit; keep them in scope.
    let _keep_alive = (context, frame, nav);
    futures::future::pending::<()>().await;
    Ok(())
}

fn spawn_custom_directory_server(server_end: ServerEnd<fio::DirectoryMarker>) {
    fuchsia_async::Scope::current().spawn_local(async move {
        let mut stream = server_end.into_stream();
        while let Ok(Some(req)) = stream.try_next().await {
            match req {
                fio::DirectoryRequest::Clone { request, .. } => {
                    log::info!("custom_directory: Clone requested");
                    if let Err(e) = fdio::service_connect("/svc", request.into_channel()) {
                        log::error!("custom_directory: Clone failed: {:?}", e);
                    }
                }
                fio::DirectoryRequest::DeprecatedOpen { flags, mode: _, path, object, .. } => {
                    log::info!("custom_directory: DeprecatedOpen path={}, flags={:?}", path, flags);
                    let target_path = if path == "." || path.is_empty() {
                        "/svc".to_string()
                    } else {
                        format!("/svc/{}", path)
                    };
                    if let Err(e) = fdio::service_connect(&target_path, object.into_channel()) {
                        log::error!(
                            "custom_directory: service_connect failed for {}: {:?}",
                            target_path,
                            e
                        );
                    }
                }
                fio::DirectoryRequest::Open { path, flags, options: _, object, .. } => {
                    log::info!("custom_directory: Open path={}, flags={:?}", path, flags);
                    let target_path = if path == "." || path.is_empty() {
                        "/svc".to_string()
                    } else {
                        format!("/svc/{}", path)
                    };
                    if let Err(e) = fdio::open(&target_path, flags, object) {
                        log::error!(
                            "custom_directory: fdio::open failed for {}: {:?}",
                            target_path,
                            e
                        );
                    }
                }
                fio::DirectoryRequest::Query { responder } => {
                    let _ = responder.send(fio::DirectoryMarker::PROTOCOL_NAME.as_bytes());
                }
                other => {
                    log::warn!("custom_directory: Unhandled directory request: {:?}", other);
                }
            }
        }
    });
}

fn spawn_view_provider_server(tx: UnboundedSender<ViewCreationToken>) -> Result<()> {
    let scope = fuchsia_async::Scope::current();
    let vp_scope = scope.clone();
    let mut fs = ServiceFs::new_local();
    fs.dir("svc").add_fidl_service(move |stream: ViewProviderRequestStream| {
        let tx = tx.clone();
        vp_scope.spawn_local(async move {
            if let Err(e) = serve_view_provider(stream, tx).await {
                log::warn!("ViewProvider serve loop ended: {e:?}");
            }
        });
    });
    fs.take_and_serve_directory_handle().context("take_and_serve_directory_handle")?;
    scope.spawn_local(async move {
        fs.collect::<()>().await;
    });
    Ok(())
}

async fn serve_view_provider(
    mut stream: ViewProviderRequestStream,
    tx: UnboundedSender<ViewCreationToken>,
) -> std::result::Result<(), fidl::Error> {
    while let Some(req) = stream.try_next().await? {
        if let ViewProviderRequest::CreateView2 { args, .. } = req {
            if let Some(token) = args.view_creation_token {
                let _ = tx.unbounded_send(token);
            }
        }
        // Other ViewProvider variants (legacy CreateView, etc.) are
        // ignored — workbench always uses CreateView2.
    }
    Ok(())
}
