// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F3: battery_manager's battery, on the runtime's fasync worker: the
//! current answer, then every change (`BatteryInfoWatcher`). iced reads
//! [`events`].

use fidl_fuchsia_power_battery as battery;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc;
use futures::{Stream, StreamExt, TryStreamExt};
use std::sync::{Mutex, OnceLock};

/// Made on first use by either side (the panel's F0 lesson).
fn channel() -> &'static (
    mpsc::UnboundedSender<battery::BatteryInfo>,
    Mutex<mpsc::UnboundedReceiver<battery::BatteryInfo>>,
) {
    static CHANNEL: OnceLock<(
        mpsc::UnboundedSender<battery::BatteryInfo>,
        Mutex<mpsc::UnboundedReceiver<battery::BatteryInfo>>,
    )> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(rx))
    })
}

pub fn events() -> impl Stream<Item = battery::BatteryInfo> {
    futures::stream::poll_fn(|cx| match channel().1.lock() {
        Ok(mut rx) => rx.poll_next_unpin(cx),
        Err(_) => std::task::Poll::Ready(None),
    })
}

/// Start the watch, once.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    if let Err(e) = winit_fuchsia_runtime::shell::run_on_worker(move || watch(tx)) {
        log::warn!("F3: could not start the battery watch: {e}");
    }
}

async fn watch(tx: mpsc::UnboundedSender<battery::BatteryInfo>) {
    let mut backoff = std::time::Duration::from_millis(500);
    let mut connected_once = false;
    loop {
        let manager = match connect_to_protocol::<battery::BatteryManagerMarker>() {
            Ok(m) => m,
            Err(e) if !connected_once => {
                return log::warn!(
                    "F3: no fuchsia.power.battery.BatteryManager ({e:?}); shown as mains"
                );
            }
            Err(e) => {
                log::warn!("F3: BatteryManager reconnect failed ({e:?}); retrying");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        match manager.get_battery_info().await {
            Ok(info) => {
                connected_once = true;
                backoff = std::time::Duration::from_millis(500);
                if tx.unbounded_send(info).is_err() {
                    return;
                }
            }
            Err(e) => {
                if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                    return log::warn!("F3: BatteryManager not routed ({e:?}); shown as mains");
                }
                log::warn!("F3: GetBatteryInfo failed ({e:?}); reconnecting");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        }
        let (client, mut stream) =
            fidl::endpoints::create_request_stream::<battery::BatteryInfoWatcherMarker>();
        if let Err(e) = manager.watch(client) {
            log::warn!("F3: BatteryManager.Watch failed ({e:?}); reconnecting");
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
            continue;
        }
        while let Ok(Some(battery::BatteryInfoWatcherRequest::OnChangeBatteryInfo {
            info,
            wake_lease,
            responder,
        })) = stream.try_next().await
        {
            backoff = std::time::Duration::from_millis(500);
            // The lease keeps a suspending system awake until the change is
            // handled; this applet only draws it, so it is released at once.
            drop(wake_lease);
            let _ = responder.send();
            if tx.unbounded_send(info).is_err() {
                return;
            }
        }
        if tx.is_closed() {
            return;
        }
        log::warn!("F3: the battery watch ended; reconnecting");
        fuchsia_async::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}
