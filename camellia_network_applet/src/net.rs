// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F4: the applet's watches, on the runtime's fasync worker: netstack's
//! interfaces and the platform's reachability.
//! iced reads [`events`]; the Wi-Fi actions are [`wifi`].

use camellia_network::Interface;
use camellia_network::wifi_client::{Action, Outcome};
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Interfaces(Vec<Interface>),
    /// Whether the internet is reachable.
    Internet(bool),
}

/// Made on first use by either side (the panel's F0 lesson).
fn channel() -> &'static (mpsc::UnboundedSender<Event>, Mutex<mpsc::UnboundedReceiver<Event>>) {
    static CHANNEL: OnceLock<(
        mpsc::UnboundedSender<Event>,
        Mutex<mpsc::UnboundedReceiver<Event>>,
    )> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(rx))
    })
}

pub fn events() -> impl Stream<Item = Event> {
    futures::stream::poll_fn(|cx| match channel().1.lock() {
        Ok(mut rx) => rx.poll_next_unpin(cx),
        Err(_) => std::task::Poll::Ready(None),
    })
}

/// Start the watches, once. (F4b's Wi-Fi state arrives with each scan:
/// `wifi_client` module docs.)
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let interfaces = camellia_network::client::watch_interfaces(|v| {
            tx.unbounded_send(Event::Interfaces(v)).is_ok()
        });
        let internet = camellia_network::client::watch_reachability(|b| {
            tx.unbounded_send(Event::Internet(b)).is_ok()
        });
        futures::join!(interfaces, internet);
    });
    if let Err(e) = started {
        log::warn!("F4: could not start the network watches: {e}");
    }
}

/// One Wi-Fi action on the worker (`wifi_client::perform`: the controller
/// is held for it alone).
pub fn wifi(
    action: Action,
) -> impl std::future::Future<Output = Result<Outcome, String>> + Send + 'static {
    winit_fuchsia_runtime::shell::call_on_worker(move || async move {
        camellia_network::wifi_client::perform(action).await.map_err(|e| format!("{e:#}"))
    })
}
