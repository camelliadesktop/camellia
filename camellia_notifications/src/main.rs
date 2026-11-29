// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_notifications` (E5) -- the notification daemon.
//!
//! A static session child with no view. It serves `camellia.notifications`:
//! `Notifier` to every application (post, close, hear back) and
//! `Notifications` to the shell alone (what is showing, the history,
//! dismiss/act/hover, do-not-disturb). Routing is the privilege boundary.
//!
//! **It is a static child because it has to be.** Senders live in the
//! session's `#elements` collection and a protocol cannot be routed *from* a
//! collection, so the store cannot live in the applet that renders it. That
//! is also what makes the store outlive its renderer: the panel's applet can
//! crash and relaunch, and every timer here keeps running.
//!
//! Everything policy-shaped is in `store.rs` and pure. This file owns the FIDL
//! plumbing, the hanging gets (`camellia_settings`'s shape), and **one timer**
//! that exists only while something is timed -- an idle daemon holds no
//! wakeups at all.

mod store;

use anyhow::{Context, Error};
use camellia_hanging_get::{WatchOutcome, Watchers};
use fidl_camellia_notifications as fnotif;
use fuchsia_async as fasync;
use fuchsia_component::server::ServiceFs;
use futures::channel::mpsc;
use futures::{FutureExt, StreamExt, TryStreamExt, select};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use store::{ConnId, Nanos, Store};

fn now() -> Nanos {
    zx::MonotonicInstant::get().into_nanos()
}

struct State {
    store: Store,
    /// `WatchActive` / `WatchHistory` connections (E0's contract,
    /// `camellia_hanging_get`).
    active_watchers: Watchers<fnotif::NotificationsWatchActiveResponder>,
    history_watchers: Watchers<fnotif::NotificationsWatchHistoryResponder>,
    /// One parked `WatchEvents` per sender connection at most (a second call
    /// while one is parked closes the channel, so there is never two).
    events_parked: HashMap<ConnId, fnotif::NotifierWatchEventsResponder>,
    /// Wakes the expiry loop to re-read `next_deadline`.
    poke: mpsc::UnboundedSender<()>,
}

impl State {
    fn active_snapshot(&self) -> fnotif::ActiveSnapshot {
        fnotif::ActiveSnapshot {
            active: Some(
                self.store
                    .active()
                    .iter()
                    .map(|a| fnotif::ActiveNotification {
                        id: Some(a.id),
                        notification: Some(to_fidl_notification(&a.notification)),
                        posted_at: Some(a.posted_at),
                        ..Default::default()
                    })
                    .collect(),
            ),
            do_not_disturb: Some(self.store.do_not_disturb()),
            ..Default::default()
        }
    }

    fn history_snapshot(&self) -> fnotif::HistorySnapshot {
        fnotif::HistorySnapshot {
            entries: Some(
                self.store
                    .history()
                    .map(|e| fnotif::HistoryEntry {
                        id: Some(e.id),
                        notification: Some(to_fidl_notification(&e.notification)),
                        posted_at: Some(e.posted_at),
                        closed_at: Some(e.closed_at),
                        reason: Some(to_fidl_reason(e.reason)),
                        unread: Some(e.unread),
                        ..Default::default()
                    })
                    .collect(),
            ),
            unread: Some(self.store.unread()),
            do_not_disturb: Some(self.store.do_not_disturb()),
            ..Default::default()
        }
    }

    /// After any store mutation: answer every watcher whose generation moved,
    /// deliver to every sender with a parked `WatchEvents` and something to
    /// hear, and wake the timer to re-read the next deadline.
    fn after_mutation(&mut self) {
        record_counts(self.store.active().len(), self.store.history().count());
        let woken = self.active_watchers.changed(self.store.active_generation());
        if !woken.is_empty() {
            let snap = self.active_snapshot();
            for responder in woken {
                let _ = responder.send(&snap);
            }
        }
        let woken = self.history_watchers.changed(self.store.history_generation());
        if !woken.is_empty() {
            let snap = self.history_snapshot();
            for responder in woken {
                let _ = responder.send(&snap);
            }
        }
        let ready: Vec<ConnId> =
            self.events_parked.keys().copied().filter(|c| self.store.has_events(*c)).collect();
        for conn in ready {
            if let Some(responder) = self.events_parked.remove(&conn) {
                let events: Vec<_> =
                    self.store.take_events(conn).into_iter().map(to_fidl_event).collect();
                let _ = responder.send(&events);
            }
        }
        let _ = self.poke.unbounded_send(());
    }
}

// --- conversions -----------------------------------------------------------

fn from_fidl_notification(n: fnotif::Notification) -> (store::Notification, Option<u32>) {
    let urgency = match n.urgency {
        Some(fnotif::Urgency::Low) => store::Urgency::Low,
        Some(fnotif::Urgency::Critical) => store::Urgency::Critical,
        _ => store::Urgency::Normal,
    };
    let actions = n
        .actions
        .unwrap_or_default()
        .into_iter()
        .map(|a| store::Action {
            key: a.key.unwrap_or_default(),
            label: a.label.unwrap_or_default(),
        })
        .collect();
    (
        store::Notification {
            summary: n.summary.unwrap_or_default(),
            body: n.body.unwrap_or_default(),
            app_name: n.app_name.unwrap_or_default(),
            app_icon: n.app_icon.unwrap_or_default(),
            urgency,
            actions,
            timeout_ms: n.timeout_ms,
            transient: n.transient.unwrap_or(false),
            resident: n.resident.unwrap_or(false),
        },
        n.replaces_id,
    )
}

fn to_fidl_notification(n: &store::Notification) -> fnotif::Notification {
    fnotif::Notification {
        summary: Some(n.summary.clone()),
        body: Some(n.body.clone()),
        app_name: Some(n.app_name.clone()),
        app_icon: Some(n.app_icon.clone()),
        urgency: Some(match n.urgency {
            store::Urgency::Low => fnotif::Urgency::Low,
            store::Urgency::Normal => fnotif::Urgency::Normal,
            store::Urgency::Critical => fnotif::Urgency::Critical,
        }),
        actions: Some(
            n.actions
                .iter()
                .map(|a| fnotif::Action {
                    key: Some(a.key.clone()),
                    label: Some(a.label.clone()),
                    ..Default::default()
                })
                .collect(),
        ),
        timeout_ms: n.timeout_ms,
        transient: Some(n.transient),
        resident: Some(n.resident),
        ..Default::default()
    }
}

fn to_fidl_reason(r: store::CloseReason) -> fnotif::CloseReason {
    match r {
        store::CloseReason::Expired => fnotif::CloseReason::Expired,
        store::CloseReason::Dismissed => fnotif::CloseReason::Dismissed,
        store::CloseReason::ClosedBySender => fnotif::CloseReason::ClosedBySender,
        store::CloseReason::ActionInvoked => fnotif::CloseReason::ActionInvoked,
        store::CloseReason::Evicted => fnotif::CloseReason::Evicted,
        store::CloseReason::Suppressed => fnotif::CloseReason::Suppressed,
    }
}

fn to_fidl_event(e: store::Event) -> fnotif::NotificationEvent {
    match e {
        store::Event::ActionInvoked { id, action_key } => {
            fnotif::NotificationEvent::ActionInvoked(fnotif::ActionInvoked { id, action_key })
        }
        store::Event::Closed { id, reason } => {
            fnotif::NotificationEvent::Closed(fnotif::Closed { id, reason: to_fidl_reason(reason) })
        }
    }
}

// --- serving ---------------------------------------------------------------

enum Incoming {
    Notifier(fnotif::NotifierRequestStream),
    Notifications(fnotif::NotificationsRequestStream),
}

async fn serve_notifier(
    state: Rc<RefCell<State>>,
    conn: ConnId,
    mut stream: fnotif::NotifierRequestStream,
) {
    use fnotif::NotifierRequest as R;
    let mut watched_once = false;
    while let Ok(Some(request)) = stream.try_next().await {
        match request {
            R::Notify { notification, responder } => {
                let (n, replaces) = from_fidl_notification(notification);
                let mut s = state.borrow_mut();
                let result = s.store.notify(conn, n, replaces, now()).map_err(|e| match e {
                    store::NotifyError::Invalid => fnotif::NotifyError::Invalid,
                    store::NotifyError::TooMany => fnotif::NotifyError::TooMany,
                });
                match &result {
                    Ok(id) => log::info!("E5: notification {id} posted by connection {conn}"),
                    Err(e) => log::warn!("E5: Notify refused for connection {conn}: {e:?}"),
                }
                let _ = responder.send(result);
                s.after_mutation();
            }
            R::Close { id, responder } => {
                let mut s = state.borrow_mut();
                if s.store.close(conn, id, now()) {
                    log::info!("E5: notification {id} closed by its sender");
                }
                let _ = responder.send();
                s.after_mutation();
            }
            R::WatchEvents { responder } => {
                let mut s = state.borrow_mut();
                if s.events_parked.contains_key(&conn) {
                    log::warn!("E5: WatchEvents called while one was pending; closing");
                    break;
                }
                // The first call answers even when empty; later ones park
                // until there is something.
                if !watched_once || s.store.has_events(conn) {
                    watched_once = true;
                    let events: Vec<_> =
                        s.store.take_events(conn).into_iter().map(to_fidl_event).collect();
                    let _ = responder.send(&events);
                } else {
                    s.events_parked.insert(conn, responder);
                }
            }
        }
    }
    let mut s = state.borrow_mut();
    s.events_parked.remove(&conn);
    s.store.drop_conn(conn);
}

async fn serve_notifications(
    state: Rc<RefCell<State>>,
    mut stream: fnotif::NotificationsRequestStream,
) {
    use fnotif::NotificationsRequest as R;
    // The watchers (and anything parked in them) end with the connection.
    let (active, history) = {
        let mut s = state.borrow_mut();
        (s.active_watchers.connect(), s.history_watchers.connect())
    };
    while let Ok(Some(request)) = stream.try_next().await {
        let mut s = state.borrow_mut();
        match request {
            R::WatchActive { responder } => {
                match active.borrow_mut().watch(responder, &s.store.active_generation()) {
                    WatchOutcome::Respond(responder, _) => {
                        let _ = responder.send(&s.active_snapshot());
                    }
                    WatchOutcome::Parked => {}
                    WatchOutcome::AlreadyPending(_) => {
                        log::warn!("E5: WatchActive called while one was pending; closing");
                        break;
                    }
                }
            }
            R::WatchHistory { responder } => {
                match history.borrow_mut().watch(responder, &s.store.history_generation()) {
                    WatchOutcome::Respond(responder, _) => {
                        let _ = responder.send(&s.history_snapshot());
                    }
                    WatchOutcome::Parked => {}
                    WatchOutcome::AlreadyPending(_) => {
                        log::warn!("E5: WatchHistory called while one was pending; closing");
                        break;
                    }
                }
            }
            R::Dismiss { id, responder } => {
                s.store.dismiss(id, now());
                let _ = responder.send();
                s.after_mutation();
            }
            R::InvokeAction { id, action_key, responder } => {
                s.store.invoke_action(id, &action_key, now());
                let _ = responder.send();
                s.after_mutation();
            }
            R::MarkShown { id, responder } => {
                s.store.mark_shown(id, now());
                let _ = responder.send();
                s.after_mutation();
            }
            R::SetHovered { id, hovered, responder } => {
                s.store.set_hovered(id, hovered, now());
                let _ = responder.send();
                s.after_mutation();
            }
            R::RemoveFromHistory { id, responder } => {
                s.store.remove_from_history(id);
                let _ = responder.send();
                s.after_mutation();
            }
            R::ClearHistory { responder } => {
                s.store.clear_history();
                let _ = responder.send();
                s.after_mutation();
            }
            R::MarkHistoryRead { responder } => {
                s.store.mark_history_read();
                let _ = responder.send();
                s.after_mutation();
            }
            R::SetDoNotDisturb { enabled, responder } => {
                s.store.set_do_not_disturb(enabled);
                log::info!("E5: do-not-disturb {}", if enabled { "on" } else { "off" });
                let _ = responder.send();
                s.after_mutation();
            }
        }
    }
}

/// The one timer. Sleeps until the earliest deadline, or forever when nothing
/// is timed; every mutation pokes it so it re-reads the deadline. Ends when
/// the poke channel closes, which is never in practice.
async fn expiry_loop(state: Rc<RefCell<State>>, mut poke: mpsc::UnboundedReceiver<()>) {
    loop {
        let deadline = state.borrow().store.next_deadline();
        let Some(deadline) = deadline else {
            if poke.next().await.is_none() {
                return;
            }
            continue;
        };
        // `Timer` is not `Unpin` (B11 hit the same thing), so it is pinned.
        let mut timer =
            Box::pin(fasync::Timer::new(zx::MonotonicInstant::from_nanos(deadline))).fuse();
        select! {
            _ = timer => {
                let mut s = state.borrow_mut();
                let n = s.store.expire(now());
                if n > 0 {
                    log::info!("E5: {n} notification(s) expired");
                    s.after_mutation();
                }
            }
            p = poke.next() => {
                if p.is_none() {
                    return;
                }
            }
        }
    }
}

/// U8: `store/active` and `store/history` -- what the daemon holds, read by
/// the logout audit (both 0 once an account has gone).
fn record_counts(active: usize, history: usize) {
    use fuchsia_inspect::Property;
    static COUNTS: std::sync::OnceLock<(
        fuchsia_inspect::UintProperty,
        fuchsia_inspect::UintProperty,
    )> = std::sync::OnceLock::new();
    let (a, h) = COUNTS.get_or_init(|| {
        let root = fuchsia_inspect::component::inspector().root();
        let node = root.create_child("store");
        let counts = (node.create_uint("active", 0), node.create_uint("history", 0));
        root.record(node);
        counts
    });
    a.set(active as u64);
    h.set(history as u64);
}

/// U6: empty the store whenever the account changes (login, logout,
/// another account), so no one reads another's notifications. A lock and an
/// unlock are not a change. Without `SessionObserver` (a test realm) the
/// store is session-scoped, as before U6. If `SessionObserver` disconnects
/// after having connected, fail closed (clear the store) and reconnect with
/// backoff.
async fn follow_account(state: Rc<RefCell<State>>) {
    let mut backoff = std::time::Duration::from_millis(500);
    let mut connected_once = false;
    loop {
        let mut watch = match camellia_session_client::AccountWatch::connect() {
            Ok(w) => w,
            Err(e) if !connected_once => {
                log::warn!("U6: no SessionObserver ({e:#}); notifications are session-scoped");
                return;
            }
            Err(e) => {
                log::warn!("U6: SessionObserver reconnect failed ({e:#}); retrying");
                fasync::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        // The first report on the initial connection is the account at
        // start-up: nothing to forget yet. On reconnect, clear immediately so
        // an account switch during the disconnect cannot leak notifications.
        if !connected_once {
            if watch.next().await.is_none() {
                log::warn!("U6: SessionObserver unavailable; notifications are session-scoped");
                return;
            }
            connected_once = true;
            backoff = std::time::Duration::from_millis(500);
        }
        while watch.next().await.is_some() {
            backoff = std::time::Duration::from_millis(500);
            log::info!("U6: the account changed; notifications and history cleared");
            let mut s = state.borrow_mut();
            s.store.forget_account();
            s.after_mutation();
        }
        log::warn!("U6: SessionObserver closed; clearing notifications and reconnecting");
        {
            let mut s = state.borrow_mut();
            s.store.forget_account();
            s.after_mutation();
        }
        fasync::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_notifications"])]
async fn main() -> Result<(), Error> {
    log::info!("camellia_notifications starting");
    let _inspect = inspect_runtime::publish(
        fuchsia_inspect::component::inspector(),
        inspect_runtime::PublishOptions::default(),
    );
    record_counts(0, 0);
    let (poke_tx, poke_rx) = mpsc::unbounded();
    let state = Rc::new(RefCell::new(State {
        store: Store::new(),
        active_watchers: Watchers::default(),
        history_watchers: Watchers::default(),
        events_parked: HashMap::new(),
        poke: poke_tx,
    }));
    let next_conn = Rc::new(Cell::new(1u64));

    let mut fs = ServiceFs::new_local();
    fs.dir("svc").add_fidl_service(Incoming::Notifier).add_fidl_service(Incoming::Notifications);
    fs.take_and_serve_directory_handle().context("serve directory")?;
    let serve = fs.for_each_concurrent(Some(64), |incoming| {
        let state = state.clone();
        let next_conn = next_conn.clone();
        async move {
            match incoming {
                Incoming::Notifier(stream) => {
                    let conn = next_conn.get();
                    next_conn.set(conn + 1);
                    serve_notifier(state, conn, stream).await
                }
                Incoming::Notifications(stream) => serve_notifications(state, stream).await,
            }
        }
    });
    let expiry = expiry_loop(state.clone(), poke_rx);
    let account = follow_account(state.clone());
    futures::join!(serve, expiry, account);
    Ok(())
}
