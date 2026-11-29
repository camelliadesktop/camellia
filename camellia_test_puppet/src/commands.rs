// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T5a: the puppet's command channel, `camellia.test.puppet.Controller`.
//!
//! The runtime owns the component's outgoing directory, so the puppet cannot
//! serve a protocol; it is the **client** instead and asks the test for its
//! next command with a hanging get. The proxy lives on the runtime's fasync
//! worker (`run_on_worker`: tokio cannot await a Zircon handle) and only the
//! commands cross, through one `mpsc` drained by a `Subscription` -- the
//! Settings app's `client.rs` pattern, borrowing the receiver per poll so
//! iced recreating the subscription loses nothing.

use cosmic::iced::Subscription;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{Stream, StreamExt};
use fidl_camellia_test_puppet as fpuppet;
use fuchsia_component::client::connect_to_protocol;
use std::sync::{Mutex, OnceLock};

pub use fpuppet::Command;

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Command>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Command>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

/// Start pulling commands. Called once, from `init`. A puppet whose realm
/// routes no `Controller` (or whose test sends nothing) just never gets one.
pub fn start() {
    let (tx, rx) = mpsc::unbounded();
    if let Ok(mut guard) = inbox().lock() {
        *guard = Some(rx);
    }
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let controller = match connect_to_protocol::<fpuppet::ControllerMarker>() {
            Ok(c) => c,
            Err(e) => {
                log::info!("T5a: no Controller ({e:?}); the puppet takes no commands");
                return;
            }
        };
        loop {
            match controller.next().await {
                Ok(command) => {
                    if tx.unbounded_send(command).is_err() {
                        return;
                    }
                }
                // Unrouted, or the realm is being torn down.
                Err(e) => {
                    log::info!("T5a: the command channel ended ({e:?})");
                    return;
                }
            }
        }
    });
    if let Err(e) = started {
        log::warn!("T5a: could not start the command loop: {e}");
    }
}

fn commands() -> impl Stream<Item = Command> + Send {
    cosmic::iced::futures::stream::poll_fn(|cx| {
        let mut guard = match inbox().lock() {
            Ok(g) => g,
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

pub fn subscription() -> Subscription<Command> {
    Subscription::run(commands)
}
