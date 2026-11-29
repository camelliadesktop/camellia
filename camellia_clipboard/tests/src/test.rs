// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B36 hermetic tests (documentation/b36_clipboard.md §6): the real
//! `camellia_clipboard`, with a focus feed and a session feed the test
//! drives.

use std::sync::Arc;
use std::time::Duration;

use diagnostics_reader::{ArchiveReader, DiagnosticsHierarchy};
use fidl_camellia_accounts as faccounts;
use fidl_camellia_clipboard as fclip;
use fidl_camellia_window as fwin;
use fidl_fuchsia_mem as fmem;
use fidl_fuchsia_ui_views as views;
use fuchsia_component::server::ServiceFs;
use fuchsia_component_test::{
    Capability, ChildOptions, LocalComponentHandles, RealmBuilder, RealmInstance, Ref, Route,
};
use fuchsia_scenic::ViewRefPair;
use futures::channel::mpsc;
use futures::{StreamExt, TryStreamExt};

const CLIPBOARD_URL: &str = "#meta/camellia_clipboard.cm";

/// What the test tells a fake feed: a new value, or "drop the connection".
#[derive(Clone, Copy)]
enum Feed<T> {
    Set(T),
    Hang,
}

type Inbox<T> = Arc<futures::lock::Mutex<mpsc::UnboundedReceiver<Feed<T>>>>;

/// A hanging get over `inbox`: the first call answers with `first`, later
/// calls with the next `Set`; a `Hang` closes the connection.
async fn next_value<T: Copy>(inbox: &Inbox<T>, first: &mut Option<T>) -> Option<T> {
    if let Some(v) = first.take() {
        return Some(v);
    }
    let next = inbox.lock().await.next().await;
    match next {
        Some(Feed::Set(v)) => Some(v),
        _ => None,
    }
}

async fn serve_focus(
    inbox: Inbox<u64>,
    drops: Inbox<(u64, u64)>,
    handles: LocalComponentHandles,
) -> Result<(), anyhow::Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|s: fwin::FocusObserverRequestStream| s);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |mut stream| {
        let (inbox, drops) = (inbox.clone(), drops.clone());
        async move {
            // Each connection starts from the latest value (0 until told).
            let mut first = Some(0);
            let mut no_drop = None;
            while let Ok(Some(request)) = stream.try_next().await {
                match request {
                    fwin::FocusObserverRequest::WatchFocused { responder } => {
                        match next_value(&inbox, &mut first).await {
                            Some(koid) => {
                                let _ = responder.send(koid);
                            }
                            None => return,
                        }
                    }
                    // S6d: a drop's grant, when the test makes one.
                    fwin::FocusObserverRequest::WatchDrop { responder } => {
                        match next_value(&drops, &mut no_drop).await {
                            Some((source, target)) => {
                                let _ = responder.send(source, target);
                            }
                            None => return,
                        }
                    }
                }
            }
        }
    })
    .await;
    Ok(())
}

async fn serve_session(
    inbox: Inbox<faccounts::SessionState>,
    handles: LocalComponentHandles,
) -> Result<(), anyhow::Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|s: faccounts::SessionObserverRequestStream| s);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |mut stream| {
        let inbox = inbox.clone();
        async move {
            let mut first = Some(faccounts::SessionState::Active);
            while let Ok(Some(request)) = stream.try_next().await {
                let faccounts::SessionObserverRequest::WatchState { responder } = request else {
                    continue;
                };
                match next_value(&inbox, &mut first).await {
                    Some(state) => {
                        let _ = responder.send(&faccounts::SessionStatus {
                            state: Some(state),
                            ..Default::default()
                        });
                    }
                    None => return,
                }
            }
        }
    })
    .await;
    Ok(())
}

struct Desk {
    realm: RealmInstance,
    clipboard: fclip::ClipboardProxy,
    focus: mpsc::UnboundedSender<Feed<u64>>,
    drops: mpsc::UnboundedSender<Feed<(u64, u64)>>,
    session: mpsc::UnboundedSender<Feed<faccounts::SessionState>>,
    a: ViewRefPair,
    b: ViewRefPair,
}

fn koid(pair: &ViewRefPair) -> u64 {
    pair.view_ref.reference.koid().unwrap().raw_koid()
}

fn dup(pair: &ViewRefPair) -> views::ViewRef {
    fuchsia_scenic::duplicate_view_ref(&pair.view_ref).unwrap()
}

async fn desk() -> Desk {
    let (focus_tx, focus_rx) = mpsc::unbounded();
    let (drops_tx, drops_rx) = mpsc::unbounded();
    let drops_inbox: Inbox<(u64, u64)> = Arc::new(futures::lock::Mutex::new(drops_rx));
    let (session_tx, session_rx) = mpsc::unbounded();
    let focus_inbox: Inbox<u64> = Arc::new(futures::lock::Mutex::new(focus_rx));
    let session_inbox: Inbox<faccounts::SessionState> =
        Arc::new(futures::lock::Mutex::new(session_rx));
    let builder = RealmBuilder::new().await.unwrap();
    let focus = builder
        .add_local_child(
            "focus",
            move |h| Box::pin(serve_focus(focus_inbox.clone(), drops_inbox.clone(), h)),
            ChildOptions::new(),
        )
        .await
        .unwrap();
    let session = builder
        .add_local_child(
            "session",
            move |h| Box::pin(serve_session(session_inbox.clone(), h)),
            ChildOptions::new(),
        )
        .await
        .unwrap();
    let clipboard =
        builder.add_child("clipboard", CLIPBOARD_URL, ChildOptions::new().eager()).await.unwrap();
    for (capability, from) in [
        (Capability::protocol::<fwin::FocusObserverMarker>(), &focus),
        (Capability::protocol::<faccounts::SessionObserverMarker>(), &session),
    ] {
        builder
            .add_route(Route::new().capability(capability).from(from).to(&clipboard))
            .await
            .unwrap();
    }
    builder
        .add_route(
            Route::new()
                .capability(Capability::protocol::<fclip::ClipboardMarker>())
                .from(&clipboard)
                .to(Ref::parent()),
        )
        .await
        .unwrap();
    let realm = builder.build().await.unwrap();
    let proxy = realm.root.connect_to_protocol_at_exposed_dir::<fclip::ClipboardProxy>().unwrap();
    Desk {
        realm,
        clipboard: proxy,
        focus: focus_tx,
        drops: drops_tx,
        session: session_tx,
        a: ViewRefPair::new().unwrap(),
        b: ViewRefPair::new().unwrap(),
    }
}

fn buffer(bytes: &[u8]) -> fmem::Buffer {
    let vmo = zx::Vmo::create(bytes.len() as u64).unwrap();
    vmo.write(bytes, 0).unwrap();
    fmem::Buffer { vmo, size: bytes.len() as u64 }
}

fn text(bytes: &[u8]) -> Vec<fclip::Payload> {
    vec![fclip::Payload { mime_type: "text/plain;charset=utf-8".into(), data: buffer(bytes) }]
}

impl Desk {
    async fn write(&self, who: &ViewRefPair, bytes: &[u8]) -> Result<(), fclip::ClipboardError> {
        self.clipboard.write(dup(who), text(bytes)).await.unwrap()
    }

    async fn read(&self, who: &ViewRefPair) -> Result<Vec<u8>, fclip::ClipboardError> {
        let (_, data) = self.clipboard.read(dup(who), &[]).await.unwrap()?;
        let mut out = vec![0u8; data.size as usize];
        data.vmo.read(&mut out, 0).unwrap();
        Ok(out)
    }

    /// Wait until the clipboard has taken in a feed change: `check` passes.
    async fn until<F, Fut>(&self, what: &str, check: F)
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        for _ in 0..100 {
            if check().await {
                return;
            }
            fuchsia_async::Timer::new(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {what}");
    }

    /// The clipboard's Inspect tree, once it has published.
    async fn tree(&self) -> DiagnosticsHierarchy {
        let selector = format!("realm_builder\\:{}/clipboard:root", self.realm.root.child_name());
        loop {
            let data = ArchiveReader::inspect().add_selector(selector.clone()).snapshot().await;
            if let Some(tree) = data.ok().and_then(|d| d.into_iter().next()).and_then(|d| d.payload)
            {
                return tree;
            }
            fuchsia_async::Timer::new(Duration::from_millis(50)).await;
        }
    }

    async fn focus(&self, who: &ViewRefPair) {
        self.focus.unbounded_send(Feed::Set(koid(who))).unwrap();
        self.until("focus", || async { self.clipboard.types(dup(who)).await.unwrap().is_ok() })
            .await;
    }
}

#[fuchsia::test]
async fn reads_follow_focus() {
    let d = desk().await;
    d.focus(&d.a).await;
    d.write(&d.a, b"hello").await.unwrap();
    assert_eq!(d.read(&d.b).await, Err(fclip::ClipboardError::Unauthorized));
    assert_eq!(d.write(&d.b, b"x").await, Err(fclip::ClipboardError::Unauthorized));
    d.focus(&d.b).await;
    assert_eq!(d.read(&d.b).await.unwrap(), b"hello");
    assert_eq!(d.read(&d.a).await, Err(fclip::ClipboardError::Unauthorized));
}

#[fuchsia::test]
async fn a_large_text_round_trips() {
    let d = desk().await;
    d.focus(&d.a).await;
    let big: Vec<u8> = (0..1 << 20).map(|i| b'a' + (i % 26) as u8).collect();
    d.write(&d.a, &big).await.unwrap();
    assert_eq!(d.read(&d.a).await.unwrap(), big);
}

#[fuchsia::test]
async fn a_lock_empties_it() {
    let d = desk().await;
    d.focus(&d.a).await;
    d.write(&d.a, b"secret").await.unwrap();
    d.session.unbounded_send(Feed::Set(faccounts::SessionState::Locked)).unwrap();
    d.until("the lock", || async {
        d.read(&d.a).await == Err(fclip::ClipboardError::Unauthorized)
    })
    .await;
    d.session.unbounded_send(Feed::Set(faccounts::SessionState::Active)).unwrap();
    d.until("the unlock", || async { d.read(&d.a).await == Err(fclip::ClipboardError::Empty) })
        .await;
}

#[fuchsia::test]
async fn a_lost_session_feed_empties_it_and_refuses() {
    let d = desk().await;
    d.focus(&d.a).await;
    d.write(&d.a, b"secret").await.unwrap();
    // The accounts daemon goes away: the state is unknown.
    d.session.unbounded_send(Feed::Hang).unwrap();
    d.until("the lost feed", || async {
        d.read(&d.a).await == Err(fclip::ClipboardError::Unauthorized)
    })
    .await;
    // It reconnects (the fake answers active again): the content is gone.
    d.until("the reconnect", || async { d.read(&d.a).await == Err(fclip::ClipboardError::Empty) })
        .await;
}

#[fuchsia::test]
async fn a_handle_that_is_not_a_view_is_refused() {
    let d = desk().await;
    d.focus(&d.a).await;
    // A `ViewRef` is declared as an event pair: FIDL refuses any other
    // handle type before the message leaves (`WRONG_TYPE`), so a caller
    // cannot even present one; the server checks again (vmo.rs's tests).
    let not_a_view = views::ViewRef {
        reference: zx::EventPair::from(zx::NullableHandle::from(zx::Event::create())),
    };
    let sent = d.clipboard.read(not_a_view, &[]).await;
    assert!(format!("{sent:?}").contains("WRONG_TYPE"), "{sent:?}");
    // The clipboard is unaffected.
    d.write(&d.a, b"still here").await.unwrap();
    assert_eq!(d.read(&d.a).await.unwrap(), b"still here");
}

#[fuchsia::test]
async fn a_hostile_vmo_is_refused_and_the_clipboard_keeps_serving() {
    let d = desk().await;
    d.focus(&d.a).await;
    let pager = zx::Pager::create(zx::PagerOptions::empty()).unwrap();
    let port = zx::Port::create();
    let vmo = pager.create_vmo(zx::VmoOptions::empty(), &port, 0, 4096).unwrap();
    let hostile = vec![fclip::Payload {
        mime_type: "text/plain".into(),
        data: fmem::Buffer { vmo, size: 64 },
    }];
    let result = d.clipboard.write(dup(&d.a), hostile).await.unwrap();
    assert_eq!(result, Err(fclip::ClipboardError::Invalid));
    d.write(&d.a, b"after").await.unwrap();
    assert_eq!(d.read(&d.a).await.unwrap(), b"after");
}

/// §4.3: nothing of the content leaves the store. Inspect carries counts,
/// sizes and flags; the payload appears nowhere in it. (Log lines name only
/// types and sizes by construction: `Entry`'s `Debug`, unit-tested.)
#[fuchsia::test]
async fn inspect_counts_the_content_and_never_shows_it() {
    let d = desk().await;
    d.focus(&d.a).await;
    let payload = b"PAYLOAD-7f3a9c-secret";
    d.write(&d.a, payload).await.unwrap();
    d.read(&d.a).await.unwrap();
    let tree = d.tree().await;
    let shown = format!("{tree:?}");
    assert!(!shown.contains("PAYLOAD-7f3a9c"), "{shown}");
    let uint = |name: &str| tree.get_property(name).and_then(|p| p.uint()).unwrap();
    assert_eq!(uint("bytes"), payload.len() as u64, "{shown}");
    assert_eq!(uint("writes"), 1);
    assert!(uint("reads") >= 1);
    // A lock empties it: the gauge the logout audit reads goes to 0.
    d.session.unbounded_send(Feed::Set(faccounts::SessionState::Locked)).unwrap();
    d.until("the gauge", || async {
        d.tree().await.get_property("bytes").and_then(|p| p.uint()) == Some(0)
    })
    .await;
}

/// B36 follow-up: a paste asking for many types, some of them X11 target
/// names, as cosmic-files does, finds the text.
#[fuchsia::test]
async fn a_long_accepted_list_with_x11_names_reads_text() {
    let d = desk().await;
    d.focus(&d.a).await;
    d.write(&d.a, b"from files").await.unwrap();
    let mut accepted: Vec<String> = (0..18).map(|i| format!("image/x-{i}")).collect();
    accepted.extend(["UTF8_STRING", "STRING", "TEXT", "text/plain"].map(String::from));
    let (mime, data) = d.clipboard.read(dup(&d.a), &accepted).await.unwrap().unwrap();
    assert_eq!(mime, "text/plain;charset=utf-8");
    let mut out = vec![0u8; data.size as usize];
    data.vmo.read(&mut out, 0).unwrap();
    assert_eq!(out, b"from files");
}

/// S6d: a drag's offer is read by the view the window manager names, once,
/// and never by the source or anyone else; the clipboard is untouched.
#[fuchsia::test]
async fn a_drop_is_read_by_the_named_view_alone() {
    let d = desk().await;
    d.focus(&d.a).await;
    d.write(&d.a, b"copied").await.unwrap();
    d.clipboard.offer_drag(dup(&d.a), text(b"dragged")).await.unwrap().unwrap();
    // Before any grant, nobody reads it.
    assert_eq!(
        d.clipboard.read_drop(dup(&d.b), &[]).await.unwrap().map(|_| ()),
        Err(fclip::ClipboardError::Unauthorized)
    );
    d.drops.unbounded_send(Feed::Set((koid(&d.a), koid(&d.b)))).unwrap();
    // The source is not the target.
    let mut read = None;
    for _ in 0..50 {
        assert_eq!(
            d.clipboard.read_drop(dup(&d.a), &[]).await.unwrap().map(|_| ()),
            Err(fclip::ClipboardError::Unauthorized)
        );
        if let Ok(payload) = d.clipboard.read_drop(dup(&d.b), &[]).await.unwrap() {
            read = Some(payload);
            break;
        }
        fuchsia_async::Timer::new(std::time::Duration::from_millis(100)).await;
    }
    let (_, data) = read.expect("the granted view reads the drop");
    let mut out = vec![0u8; data.size as usize];
    data.vmo.read(&mut out, 0).unwrap();
    assert_eq!(out, b"dragged");
    // Once.
    assert_eq!(
        d.clipboard.read_drop(dup(&d.b), &[]).await.unwrap().map(|_| ()),
        Err(fclip::ClipboardError::Unauthorized)
    );
    // The clipboard itself still holds the copy.
    let (_, data) = d.clipboard.read(dup(&d.a), &[]).await.unwrap().unwrap();
    assert_eq!(data.size, 6);
}
