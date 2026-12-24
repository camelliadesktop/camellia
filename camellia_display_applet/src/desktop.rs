// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! What the popup shows, watched, and what it asks for, sent: one task on the
//! runtime's worker, with one connection to each service.

use fidl_camellia_settings as fsettings;
use fidl_camellia_window as fwin;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Mode(Mode),
    Desktop { tiling: bool, keep_screen_on: bool },
}

#[derive(Clone, Copy, Debug)]
pub enum Request {
    Mode(Mode),
    Tiling(bool),
    KeepScreenOn(bool),
}

type Channel<T> = (mpsc::UnboundedSender<T>, Mutex<Option<mpsc::UnboundedReceiver<T>>>);

fn channel<T>() -> Channel<T> {
    let (tx, rx) = mpsc::unbounded();
    (tx, Mutex::new(Some(rx)))
}

// Made on first use by either side: iced may poll `events` before `start`.
fn event_channel() -> &'static Channel<Event> {
    static CHANNEL: OnceLock<Channel<Event>> = OnceLock::new();
    CHANNEL.get_or_init(channel)
}

fn request_channel() -> &'static Channel<Request> {
    static CHANNEL: OnceLock<Channel<Request>> = OnceLock::new();
    CHANNEL.get_or_init(channel)
}

/// The changes, for iced's one subscription.
pub fn events() -> impl Stream<Item = Event> {
    let events = event_channel().1.lock().ok().and_then(|mut rx| rx.take());
    futures::stream::iter(events).flatten()
}

pub fn send(request: Request) {
    if request_channel().0.unbounded_send(request).is_err() {
        log::warn!("F10: {request:?} not sent: the worker has gone");
    }
}

/// Start the watches and the writer, once.
pub fn start() {
    let Some(requests) = request_channel().1.lock().ok().and_then(|mut rx| rx.take()) else {
        return;
    };
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        // The window manager outlives its panel; its end is this applet's
        // (H7: through the runtime's one door, never opened again).
        let desktop = winit_fuchsia_runtime::wm_link::connect::<fwin::DesktopControlMarker>()
            .inspect_err(|e| log::warn!("F10: no DesktopControl ({e})"))
            .ok();
        futures::join!(watch_mode(), watch_desktop(desktop.clone()), serve(requests, desktop));
    });
    if let Err(e) = started {
        log::warn!("F10: could not start the watches: {e}");
    }
}

fn emit(event: Event) {
    let _ = event_channel().0.unbounded_send(event);
}

async fn watch_mode() {
    let theme = match connect_to_protocol::<fsettings::ThemeMarker>() {
        Ok(theme) => theme,
        Err(e) => return log::warn!("F10: no Theme ({e:#})"),
    };
    loop {
        match theme.watch().await {
            Ok(snapshot) => emit(Event::Mode(mode_of(&snapshot))),
            Err(e) => return log::warn!("F10: Theme.Watch ended ({e})"),
        }
    }
}

fn mode_of(snapshot: &fsettings::ThemeSnapshot) -> Mode {
    let dark = snapshot.chrome.as_ref().and_then(|c| c.is_dark).unwrap_or(true);
    match (snapshot.auto_mode, dark) {
        (Some(true), _) => Mode::Auto,
        (_, true) => Mode::Dark,
        (_, false) => Mode::Light,
    }
}

async fn watch_desktop(desktop: Option<fwin::DesktopControlProxy>) {
    let Some(desktop) = desktop else { return };
    loop {
        match desktop.watch().await {
            Ok((tiling, keep_screen_on)) => emit(Event::Desktop { tiling, keep_screen_on }),
            Err(e) => {
                winit_fuchsia_runtime::wm_link::note_error("DesktopControl.Watch", &e);
                return log::warn!("F10: DesktopControl.Watch ended ({e})");
            }
        }
    }
}

/// The requests, in order.
async fn serve(
    mut requests: mpsc::UnboundedReceiver<Request>,
    desktop: Option<fwin::DesktopControlProxy>,
) {
    while let Some(request) = requests.next().await {
        let done = match (request, &desktop) {
            (Request::Mode(mode), _) => set_mode(mode).await,
            (Request::Tiling(on), Some(d)) => d.set_tiling(on).await.map_err(|e| e.to_string()),
            (Request::KeepScreenOn(on), Some(d)) => {
                d.set_keep_screen_on(on).await.map_err(|e| e.to_string())
            }
            (_, None) => Err("no DesktopControl".to_string()),
        };
        if let Err(e) = done {
            log::warn!("F10: {request:?} failed: {e}");
        }
    }
}

async fn set_mode(mode: Mode) -> Result<(), String> {
    let manager =
        connect_to_protocol::<fsettings::ModeManagerMarker>().map_err(|e| format!("{e:#}"))?;
    match mode {
        Mode::Light => manager.set_mode(false).await.map_err(|e| e.to_string()),
        Mode::Dark => manager.set_mode(true).await.map_err(|e| e.to_string()),
        // The schedule last chosen in Settings.
        Mode::Auto => manager
            .set_auto_mode(None)
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("{e:?}")),
    }
}
