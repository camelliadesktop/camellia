// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The FIDL bridge: `camellia.notifications.Notifications` from an iced
//! application. G6's `client.rs` shape exactly.
//!
//! E2a's rule -- tokio can await a channel, it cannot await a Zircon handle
//! -- so the proxy lives on the runtime's fasync worker
//! (`winit_fuchsia_runtime::shell::run_on_worker`) and only answers cross:
//! two watch loops push snapshots into one `mpsc` drained by a
//! `Subscription`, and every verb is a fire-and-forget job (its effect comes
//! back as the next snapshot, so there is nothing to await). The subscription
//! borrows the receiver per poll (the runtime's own pattern) so iced
//! recreating it loses nothing.
//!
//! The runtime knows nothing about notifications; this is the applet's own
//! protocol, carried on the general bridge, which is why the runtime needed no
//! change for phase 3.

use crate::history::Entry;
use crate::stack::{Notice, Urgency};
use cosmic::iced::Subscription;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{Stream, StreamExt};
use fidl_camellia_notifications as fnotif;
use fuchsia_component::client::connect_to_protocol;
use std::sync::{Mutex, OnceLock};

/// What a watch loop learned.
#[derive(Clone, Debug)]
pub enum Event {
    /// The daemon's active set, newest first, and the DND flag.
    Active { notices: Vec<Notice>, do_not_disturb: bool },
    /// The history, newest first, with its unread count and the DND flag.
    History { entries: Vec<Entry>, unread: u32, do_not_disturb: bool },
    /// The daemon went away; the applet should show nothing.
    Lost,
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Event>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Event>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn outbox() -> &'static Mutex<Option<mpsc::UnboundedSender<Event>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<Event>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

fn emit(event: Event) {
    if let Ok(guard) = outbox().lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.unbounded_send(event);
        }
    }
}

fn events() -> impl Stream<Item = Event> + Send {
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

pub fn subscription() -> Subscription<Event> {
    Subscription::run(events)
}

fn to_notice(a: fnotif::ActiveNotification) -> Option<Notice> {
    flatten(a.id?, a.notification.unwrap_or_default())
}

fn to_entry(e: fnotif::HistoryEntry) -> Option<Entry> {
    Some(Entry {
        notice: flatten(e.id?, e.notification.unwrap_or_default())?,
        closed_at: e.closed_at.unwrap_or(0),
        unread: e.unread.unwrap_or(false),
    })
}

fn flatten(id: u32, n: fnotif::Notification) -> Option<Notice> {
    Some(Notice {
        id,
        summary: n.summary.unwrap_or_default(),
        body: n.body.unwrap_or_default(),
        app_name: n.app_name.unwrap_or_default(),
        app_icon: n.app_icon.unwrap_or_default(),
        urgency: match n.urgency {
            Some(fnotif::Urgency::Low) => Urgency::Low,
            Some(fnotif::Urgency::Critical) => Urgency::Critical,
            _ => Urgency::Normal,
        },
        actions: n
            .actions
            .unwrap_or_default()
            .into_iter()
            .map(|a| (a.key.unwrap_or_default(), a.label.unwrap_or_default()))
            .collect(),
    })
}

/// Start both watch loops. Called once from `init`; idempotent thereafter.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    *outbox().lock().unwrap() = Some(tx);

    // N4: the zone and the 24-hour setting, for the history's times (read when
    // it opens).
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| camellia_l10n::format::follow(|| {}));
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let proxy = match connect_to_protocol::<fnotif::NotificationsMarker>() {
                Ok(p) => p,
                Err(e) if !connected_once => {
                    log::warn!("E5: camellia.notifications.Notifications is not routed: {e:?}");
                    return;
                }
                Err(e) => {
                    log::warn!("E5: Notifications reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match proxy.watch_active().await {
                    Ok(snap) => {
                        connected_once = true;
                        backoff = std::time::Duration::from_millis(500);
                        let notices = snap
                            .active
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(to_notice)
                            .collect();
                        emit(Event::Active {
                            notices,
                            do_not_disturb: snap.do_not_disturb.unwrap_or(false),
                        });
                    }
                    Err(e) => {
                        emit(Event::Lost);
                        if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                            log::warn!("E5: WatchActive not routed ({e:?}); stopping");
                            return;
                        }
                        log::warn!("E5: WatchActive ended ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let proxy = match connect_to_protocol::<fnotif::NotificationsMarker>() {
                Ok(p) => p,
                Err(_) if !connected_once => return,
                Err(e) => {
                    log::warn!("E5: WatchHistory reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match proxy.watch_history().await {
                    Ok(snap) => {
                        connected_once = true;
                        backoff = std::time::Duration::from_millis(500);
                        emit(Event::History {
                            entries: snap
                                .entries
                                .unwrap_or_default()
                                .into_iter()
                                .filter_map(to_entry)
                                .collect(),
                            unread: snap.unread.unwrap_or(0),
                            do_not_disturb: snap.do_not_disturb.unwrap_or(false),
                        });
                    }
                    Err(e) => {
                        if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                            return;
                        }
                        log::warn!("E5: WatchHistory ended ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
}

/// A shell verb. Fire and forget: the answer is the next snapshot.
fn verb<F, Fut>(what: &'static str, f: F)
where
    F: FnOnce(fnotif::NotificationsProxy) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), fidl::Error>> + 'static,
{
    let _ = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        match connect_to_protocol::<fnotif::NotificationsMarker>() {
            Ok(proxy) => {
                if let Err(e) = f(proxy).await {
                    log::warn!("E5: {what} failed: {e:?}");
                }
            }
            Err(e) => log::warn!("E5: {what}: not routed: {e:?}"),
        }
    });
}

pub fn dismiss(id: u32) {
    verb("Dismiss", move |p| async move { p.dismiss(id).await });
}

pub fn invoke_action(id: u32, key: String) {
    verb("InvokeAction", move |p| async move { p.invoke_action(id, &key).await });
}

/// The card is on screen: start its expiry timer.
pub fn mark_shown(id: u32) {
    verb("MarkShown", move |p| async move { p.mark_shown(id).await });
}

pub fn set_hovered(id: u32, hovered: bool) {
    verb("SetHovered", move |p| async move { p.set_hovered(id, hovered).await });
}

// --- the history popup's verbs (phase 4) -----------------------------------

pub fn remove_from_history(id: u32) {
    verb("RemoveFromHistory", move |p| async move { p.remove_from_history(id).await });
}

pub fn clear_history() {
    verb("ClearHistory", |p| async move { p.clear_history().await });
}

pub fn mark_history_read() {
    verb("MarkHistoryRead", |p| async move { p.mark_history_read().await });
}

pub fn set_do_not_disturb(enabled: bool) {
    verb("SetDoNotDisturb", move |p| async move { p.set_do_not_disturb(enabled).await });
}
