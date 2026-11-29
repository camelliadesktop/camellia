// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Shared plumbing for the view's single dispatch loop (`program.rs`): the
//! `ViewProvider` server, the Flatland event and parent-viewport layout pumps,
//! and the [`Message`] funnel they all feed. Mirrors the message-funnel pattern
//! from `//src/lib/ui/carnelian/src/app.rs`: every async source pushes a
//! `Message` into one mpsc, and the loop dispatches them serially.
//!
//! B32 removed the second loop that used to live here (`run` / `App` /
//! `run_with_render_fn`): it had no caller and had already drifted from
//! `run_program` (no G1 scale), which is the only entry point.

use crate::error::{Error, Result};
use crate::input::InputMessage;
use fidl_fuchsia_ui_app::{CreateView2Args, ViewProviderRequest, ViewProviderRequestStream};
use fidl_fuchsia_ui_composition as flatland;
use fuchsia_component::server::ServiceFs;
use futures::channel::mpsc::{self, UnboundedSender};
use futures::{StreamExt, TryStreamExt};

/// Anything that needs to flow into the main loop.
#[derive(Debug)]
pub enum Message {
    /// Initial CreateView2 from a session — carries the ViewCreationToken.
    CreateView(CreateView2Args),
    /// Flatland delivered an `OnNextFrameBegin` event.
    OnNextFrameBegin(flatland::OnNextFrameBeginValues),
    /// Flatland delivered an `OnFramePresented` event. Not used today,
    /// but logging it helps when debugging present credit accounting.
    OnFramePresented,
    /// Flatland delivered an error.
    OnError(flatland::FlatlandError),
    /// Parent viewport reported a logical-size change.
    Resize { width: u32, height: u32 },
    /// One of the input pumps produced an event.
    Input(InputMessage),
    /// Scenic signalled a buffer's release fence — buffer is free again.
    BufferReleased { content_id: u64 },
    /// Internal: render a frame on the next event-loop turn.
    RequestRedraw,
}

pub(crate) fn host_view_provider(tx: UnboundedSender<Message>) -> Result<()> {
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
    fs.take_and_serve_directory_handle().map_err(Error::Connect)?;
    scope.spawn_local(async move {
        fs.collect::<()>().await;
    });
    Ok(())
}

async fn serve_view_provider(
    mut stream: ViewProviderRequestStream,
    tx: UnboundedSender<Message>,
) -> std::result::Result<(), fidl::Error> {
    while let Some(req) = stream.try_next().await? {
        #[allow(unreachable_patterns)]
        match req {
            ViewProviderRequest::CreateView2 { args, .. } => {
                let _ = tx.unbounded_send(Message::CreateView(args));
            }
            _ => {} // CreateView (legacy) etc. — ignore
        }
    }
    Ok(())
}

pub(crate) fn spawn_flatland_event_pump(
    stream: flatland::FlatlandEventStream,
    tx: UnboundedSender<Message>,
) {
    fuchsia_async::Scope::current().spawn_local(async move {
        let _ = stream
            .try_for_each(move |event| {
                let msg = match event {
                    flatland::FlatlandEvent::OnNextFrameBegin { values } => {
                        Message::OnNextFrameBegin(values)
                    }
                    flatland::FlatlandEvent::OnFramePresented { .. } => Message::OnFramePresented,
                    flatland::FlatlandEvent::OnError { error } => Message::OnError(error),
                };
                let _ = tx.unbounded_send(msg);
                futures::future::ready(Ok(()))
            })
            .await;
    });
}

pub(crate) fn spawn_layout_pump(
    watcher: flatland::ParentViewportWatcherProxy,
    tx: UnboundedSender<Message>,
) {
    fuchsia_async::Scope::current().spawn_local(async move {
        loop {
            match watcher.get_layout().await {
                Ok(info) => {
                    if let Some(size) = info.logical_size {
                        let _ = tx.unbounded_send(Message::Resize {
                            width: size.width,
                            height: size.height,
                        });
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => return,
                Err(e) => {
                    log::warn!("ParentViewportWatcher closed: {e:?}");
                    return;
                }
            }
        }
    });
}

/// Wrap a `UnboundedSender<Message>` as an `UnboundedSender<InputMessage>`
/// by forwarding through a per-call task.
pub(crate) fn forward_input(tx: UnboundedSender<Message>) -> UnboundedSender<InputMessage> {
    let (input_tx, mut input_rx) = mpsc::unbounded::<InputMessage>();
    fuchsia_async::Scope::current().spawn_local(async move {
        while let Some(msg) = input_rx.next().await {
            if tx.unbounded_send(Message::Input(msg)).is_err() {
                return;
            }
        }
    });
    input_tx
}
