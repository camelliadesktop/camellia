// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_clipboard` (B36, documentation/b36_clipboard.md): the clipboard.
//!
//! A static session child with no view, as the notifications store is: the
//! shell and Settings must reach it, and nothing can be routed from a member
//! of the dynamic user layer. It serves `camellia.clipboard.Clipboard`, and
//! allows a call only from the view the window manager reports focused
//! (`camellia.window.FocusObserver`), while the session is active
//! (`camellia.accounts.SessionObserver`). Whenever either is not known, it
//! refuses everything and holds nothing (failing closed).
//!
//! The policy is `store.rs`, pure; payload handling is `vmo.rs`. Nothing of
//! a payload is ever logged or published: only counts, sizes and types.

mod store;
mod vmo;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use anyhow::{Context, Error};
use fidl_camellia_accounts as faccounts;
use fidl_camellia_clipboard as fclip;
use fidl_camellia_window as fwin;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::ServiceFs;
use fuchsia_inspect::{NumericProperty, Property};
use futures::{StreamExt, TryStreamExt};

use store::{Entry, Refusal, Store};

/// How long to wait before reconnecting a feed that went away (the window
/// manager restarting, H7; the accounts daemon).
const RECONNECT: Duration = Duration::from_secs(1);

struct Counters {
    reads: fuchsia_inspect::UintProperty,
    writes: fuchsia_inspect::UintProperty,
    refused_unfocused: fuchsia_inspect::UintProperty,
    refused_invalid: fuchsia_inspect::UintProperty,
    cleared_on_lock: fuchsia_inspect::UintProperty,
    bytes: fuchsia_inspect::UintProperty,
    focus_known: fuchsia_inspect::BoolProperty,
    session_active: fuchsia_inspect::BoolProperty,
    /// S6d: bytes in the drag slot, and drops read.
    drag_bytes: fuchsia_inspect::UintProperty,
    drops: fuchsia_inspect::UintProperty,
}

impl Counters {
    fn new(root: &fuchsia_inspect::Node) -> Self {
        Self {
            reads: root.create_uint("reads", 0),
            writes: root.create_uint("writes", 0),
            refused_unfocused: root.create_uint("refused_unfocused", 0),
            refused_invalid: root.create_uint("refused_invalid", 0),
            cleared_on_lock: root.create_uint("cleared_on_lock", 0),
            bytes: root.create_uint("bytes", 0),
            focus_known: root.create_bool("focus_known", false),
            session_active: root.create_bool("session_active", false),
            drag_bytes: root.create_uint("drag_bytes", 0),
            drops: root.create_uint("drops", 0),
        }
    }

    fn refused(&self, r: Refusal) {
        match r {
            Refusal::Unauthorized => {
                self.refused_unfocused.add(1);
            }
            Refusal::Invalid => {
                self.refused_invalid.add(1);
            }
            Refusal::Empty => {}
        }
    }
}

struct State {
    store: Store<vmo::Data>,
    counters: Counters,
}

impl State {
    fn after(&self) {
        self.counters.bytes.set(self.store.bytes());
        self.counters.drag_bytes.set(self.store.drag_bytes());
    }
}

fn to_fidl(r: Refusal) -> fclip::ClipboardError {
    match r {
        Refusal::Unauthorized => fclip::ClipboardError::Unauthorized,
        Refusal::Empty => fclip::ClipboardError::Empty,
        Refusal::Invalid => fclip::ClipboardError::Invalid,
    }
}

/// The caller's koid, or the error for a handle that is not a view's.
fn caller(view_ref: &fidl_fuchsia_ui_views::ViewRef) -> Result<u64, fclip::ClipboardError> {
    vmo::view_koid(view_ref).ok_or(fclip::ClipboardError::InvalidViewRef)
}

async fn serve(state: Rc<RefCell<State>>, mut stream: fclip::ClipboardRequestStream) {
    while let Ok(Some(request)) = stream.try_next().await {
        let mut s = state.borrow_mut();
        let sent = match request {
            fclip::ClipboardRequest::Write { view_ref, payloads, responder } => {
                let result = caller(&view_ref).and_then(|koid| {
                    s.store
                        .precheck_payloads(
                            koid,
                            payloads.iter().map(|p| (p.mime_type.as_str(), p.data.size)),
                        )
                        .map_err(|r| {
                            s.counters.refused(r);
                            to_fidl(r)
                        })?;
                    let entries = payloads
                        .into_iter()
                        .map(|p| {
                            vmo::copy_in(p.data).map(|data| Entry { mime_type: p.mime_type, data })
                        })
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|r| {
                            s.counters.refused(r);
                            to_fidl(r)
                        })?;
                    s.store.write(koid, entries).map_err(|r| {
                        s.counters.refused(r);
                        to_fidl(r)
                    })
                });
                if result.is_ok() {
                    s.counters.writes.add(1);
                    s.after();
                }
                responder.send(result)
            }
            fclip::ClipboardRequest::Read { view_ref, accepted, responder } => {
                let result = caller(&view_ref).and_then(|koid| {
                    let entry = s.store.read(koid, &accepted).map_err(|r| {
                        s.counters.refused(r);
                        to_fidl(r)
                    })?;
                    let data = vmo::copy_out(&entry.data).map_err(|e| {
                        log::warn!("B36: duplicating a payload failed: {e:?}");
                        fclip::ClipboardError::Invalid
                    })?;
                    Ok((entry.mime_type.clone(), data))
                });
                if result.is_ok() {
                    s.counters.reads.add(1);
                }
                match result {
                    Ok((mime_type, data)) => responder.send(Ok((&mime_type, data))),
                    Err(e) => responder.send(Err(e)),
                }
            }
            fclip::ClipboardRequest::Types { view_ref, responder } => {
                let result = caller(&view_ref).and_then(|koid| {
                    s.store.types(koid).map_err(|r| {
                        s.counters.refused(r);
                        to_fidl(r)
                    })
                });
                responder.send(result.as_deref().map_err(|e| *e))
            }
            fclip::ClipboardRequest::OfferDrag { view_ref, payloads, responder } => {
                let result = caller(&view_ref).and_then(|koid| {
                    s.store
                        .precheck_payloads(
                            koid,
                            payloads.iter().map(|p| (p.mime_type.as_str(), p.data.size)),
                        )
                        .map_err(|r| {
                            s.counters.refused(r);
                            to_fidl(r)
                        })?;
                    let entries = payloads
                        .into_iter()
                        .map(|p| {
                            vmo::copy_in(p.data).map(|data| Entry { mime_type: p.mime_type, data })
                        })
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|r| {
                            s.counters.refused(r);
                            to_fidl(r)
                        })?;
                    s.store.offer_drag(koid, entries).map_err(|r| {
                        s.counters.refused(r);
                        to_fidl(r)
                    })
                });
                s.after();
                responder.send(result)
            }
            fclip::ClipboardRequest::ReadDrop { view_ref, accepted, responder } => {
                let result = caller(&view_ref).and_then(|koid| {
                    let entry = s.store.read_drop(koid, &accepted).map_err(|r| {
                        s.counters.refused(r);
                        to_fidl(r)
                    })?;
                    let data = vmo::copy_out(&entry.data).map_err(|e| {
                        log::warn!("S6d: duplicating a drop's payload failed: {e:?}");
                        fclip::ClipboardError::Invalid
                    })?;
                    Ok((entry.mime_type, data))
                });
                if result.is_ok() {
                    s.counters.drops.add(1);
                }
                s.after();
                match result {
                    Ok((mime_type, data)) => responder.send(Ok((&mime_type, data))),
                    Err(e) => responder.send(Err(e)),
                }
            }
            fclip::ClipboardRequest::Clear { view_ref, responder } => {
                let result = caller(&view_ref).and_then(|koid| {
                    s.store.clear(koid).map_err(|r| {
                        s.counters.refused(r);
                        to_fidl(r)
                    })
                });
                s.after();
                responder.send(result)
            }
        };
        if let Err(e) = sent {
            log::debug!("B36: a caller left before its answer: {e:?}");
        }
    }
}

/// The focused view, from the window manager, for as long as it runs; while
/// it does not, focus is unknown and everything is refused.
async fn follow_focus(state: Rc<RefCell<State>>) {
    loop {
        match connect_to_protocol::<fwin::FocusObserverMarker>() {
            Ok(observer) => loop {
                match observer.watch_focused().await {
                    Ok(koid) => {
                        let mut s = state.borrow_mut();
                        s.store.set_focused(Some(koid));
                        s.counters.focus_known.set(true);
                    }
                    Err(e) => {
                        log::warn!(
                            "B36: the focus feed went away ({e:?}); refusing until it is back"
                        );
                        break;
                    }
                }
            },
            Err(e) => log::warn!("B36: no FocusObserver ({e:?}); refusing everything"),
        }
        {
            let mut s = state.borrow_mut();
            s.store.set_focused(None);
            s.counters.focus_known.set(false);
        }
        fuchsia_async::Timer::new(RECONNECT).await;
    }
}

/// S6d: the window manager's word on each data drop: which view may read
/// the drag slot. Asking again acknowledges the last grant, so the window
/// manager calls the target's `Drop` only once the grant is held here.
async fn follow_drops(state: Rc<RefCell<State>>) {
    loop {
        match connect_to_protocol::<fwin::FocusObserverMarker>() {
            Ok(observer) => loop {
                match observer.watch_drop().await {
                    Ok((source, target)) => {
                        state.borrow_mut().store.grant_drop(source, target);
                        log::info!("S6d: drop of {source}'s offer granted to {target}");
                    }
                    Err(e) => {
                        log::warn!("S6d: the drop feed went away ({e:?})");
                        break;
                    }
                }
            },
            Err(e) => log::warn!("S6d: no FocusObserver for drops ({e:?})"),
        }
        fuchsia_async::Timer::new(RECONNECT).await;
    }
}

/// The session's state: anything but active empties the clipboard; an
/// unknown state does too, and refuses everything until known.
async fn follow_session(state: Rc<RefCell<State>>) {
    loop {
        match connect_to_protocol::<faccounts::SessionObserverMarker>() {
            Ok(observer) => loop {
                match observer.watch_state().await {
                    Ok(status) => {
                        let active = status.state == Some(faccounts::SessionState::Active);
                        set_active(&state, Some(active));
                    }
                    Err(e) => {
                        log::warn!("B36: the session feed went away ({e:?}); clipboard emptied");
                        break;
                    }
                }
            },
            Err(e) => log::warn!("B36: no SessionObserver ({e:?}); refusing everything"),
        }
        set_active(&state, None);
        fuchsia_async::Timer::new(RECONNECT).await;
    }
}

fn set_active(state: &Rc<RefCell<State>>, active: Option<bool>) {
    let mut s = state.borrow_mut();
    if s.store.set_active(active) {
        s.counters.cleared_on_lock.add(1);
        log::info!("B36: the session is not active; clipboard emptied");
    }
    s.counters.session_active.set(active == Some(true));
    s.after();
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_clipboard"])]
async fn main() -> Result<(), Error> {
    log::info!("camellia_clipboard starting");
    let _inspect = inspect_runtime::publish(
        fuchsia_inspect::component::inspector(),
        inspect_runtime::PublishOptions::default(),
    );
    let state = Rc::new(RefCell::new(State {
        store: Store::default(),
        counters: Counters::new(fuchsia_inspect::component::inspector().root()),
    }));
    let scope = fuchsia_async::Scope::new_with_name("camellia_clipboard");
    scope.spawn_local(follow_focus(state.clone()));
    scope.spawn_local(follow_session(state.clone()));
    scope.spawn_local(follow_drops(state.clone()));

    let mut fs = ServiceFs::new_local();
    fs.dir("svc").add_fidl_service(|stream: fclip::ClipboardRequestStream| stream);
    fs.take_and_serve_directory_handle().context("serve directory")?;
    fs.for_each_concurrent(None, |stream| serve(state.clone(), stream)).await;
    Ok(())
}
