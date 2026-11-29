// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_focus as ui_focus;
use fidl_fuchsia_ui_input3 as input3;
use fidl_fuchsia_ui_views as ui_views;
use fuchsia_component::client::connect_to_protocol;
use futures::TryStreamExt;
use futures::channel::mpsc::UnboundedSender;
use log::{error, warn};

use crate::wm::MessageInternal;

/// Forward Flatland `OnNextFrameBegin` events (which carry present
/// credits) into the main loop; log and ignore the rest. Mirrors
/// `iced_fuchsia::event_loop::spawn_flatland_event_pump`.
pub(crate) fn spawn_flatland_event_pump(
    stream: ui_comp::FlatlandEventStream,
    internal_sender: UnboundedSender<MessageInternal>,
) {
    crate::scope::input().spawn_local(async move {
        let _ = stream
            .try_for_each(move |event| {
                match event {
                    ui_comp::FlatlandEvent::OnNextFrameBegin { values } => {
                        let additional_credits = values.additional_present_credits.unwrap_or(0);
                        // Predicted future vsync times, for B4 vsync-paced
                        // presentation (mirrors winit_fuchsia_runtime).
                        let future_presentation_times = values
                            .future_presentation_infos
                            .as_ref()
                            .map(|infos| {
                                infos.iter().filter_map(|i| i.presentation_time).collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let _ = internal_sender.unbounded_send(
                            MessageInternal::FlatlandOnNextFrameBegin {
                                additional_credits,
                                future_presentation_times,
                            },
                        );
                    }
                    ui_comp::FlatlandEvent::OnFramePresented { .. } => {}
                    ui_comp::FlatlandEvent::OnError { error } => {
                        error!("Flatland error event: {error:?}");
                    }
                }
                futures::future::ready(Ok(()))
            })
            .await;
    });
}

pub(crate) fn spawn_keyboard_listener(
    view_ref: ui_views::ViewRef,
    internal_sender: UnboundedSender<MessageInternal>,
) {
    crate::scope::input().spawn_local(async move {
        let keyboard = match connect_to_protocol::<input3::KeyboardMarker>() {
            Ok(k) => k,
            Err(e) => {
                error!("Failed to connect to fuchsia.ui.input3.Keyboard: {e:?}");
                return;
            }
        };
        let (listener_client, mut listener_stream) =
            fidl::endpoints::create_request_stream::<input3::KeyboardListenerMarker>();
        if let Err(e) = keyboard.add_listener(view_ref, listener_client).await {
            warn!("Keyboard.add_listener failed: {e:?}");
            return;
        }
        while let Ok(Some(req)) = listener_stream.try_next().await {
            match req {
                input3::KeyboardListenerRequest::OnKeyEvent { event, responder } => {
                    if let Err(e) = internal_sender
                        .unbounded_send(MessageInternal::KeyEvent { event, responder })
                    {
                        error!("Failed to send KeyEvent to internal_sender: {e:?}");
                    }
                }
            }
        }
    });
}

pub(crate) fn spawn_focus_chain_listener(internal_sender: UnboundedSender<MessageInternal>) {
    crate::scope::input().spawn_local(async move {
        let registry = match connect_to_protocol::<ui_focus::FocusChainListenerRegistryMarker>() {
            Ok(r) => r,
            Err(e) => {
                error!("Failed to connect to FocusChainListenerRegistry: {e:?}");
                return;
            }
        };
        let (listener_client, mut listener_stream) =
            fidl::endpoints::create_request_stream::<ui_focus::FocusChainListenerMarker>();
        if let Err(e) = registry.register(listener_client) {
            error!("FocusChainListenerRegistry.register failed: {e:?}");
            return;
        }
        while let Ok(Some(req)) = listener_stream.try_next().await {
            match req {
                ui_focus::FocusChainListenerRequest::OnFocusChange { focus_chain, responder } => {
                    if let Err(e) = internal_sender
                        .unbounded_send(MessageInternal::FocusChanged { focus_chain, responder })
                    {
                        error!("Failed to send FocusChanged message to internal_sender: {e:?}");
                    }
                }
            }
        }
    });
}
