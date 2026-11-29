// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! `camellia.files.FileChooser`, served on the client runtime's FIDL worker
//! (s3_file_chooser.md section 4.12). Everything a request owns outside the
//! dialog -- its namespace binds, its claim on the parent window, the
//! dialog's window token -- is taken and released here, so a request is
//! cleaned up whatever the dialog does.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use fidl_camellia_files as ffiles;
use fidl_fuchsia_ui_views as views;
use fuchsia_inspect::{NumericProperty as _, Property as _, UintProperty};
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};

use crate::request::{self, Bound, Offered};

/// The dialog's size, in logical units (the window manager scales it, G1),
/// asked of the window manager and given to the dialog's window. Smaller
/// than cosmic-files' 1024x640, which at the shipped scale of 1.35 would
/// cover three quarters of a 1080p screen; with the details pane closed it
/// still fits the sidebar and a list (section 4.13).
pub const DIALOG_SIZE: (u32, u32) = (720, 480);

/// What the dialog is for.
#[derive(Clone, Debug)]
pub enum Kind {
    Open(ffiles::OpenKind),
    Save { name: String },
}

pub type Answer = Result<Vec<ffiles::Picked>, ffiles::ChooserError>;

/// One request, checked and bound, handed to the app to show.
pub struct Job {
    pub n: u64,
    pub places: Vec<Bound>,
    pub kind: Kind,
    pub title: Option<String>,
    pub accept_label: Option<String>,
    pub filters: Vec<ffiles::FileFilter>,
    pub current_filter: Option<u32>,
    pub start: PathBuf,
    pub token: views::ViewCreationToken,
    pub reply: oneshot::Sender<Answer>,
}

fn jobs() -> &'static (mpsc::UnboundedSender<Job>, Mutex<Option<mpsc::UnboundedReceiver<Job>>>) {
    static JOBS: OnceLock<(
        mpsc::UnboundedSender<Job>,
        Mutex<Option<mpsc::UnboundedReceiver<Job>>>,
    )> = OnceLock::new();
    JOBS.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}

/// The app's end of the queue. Taken once, by its subscription.
pub fn take_jobs() -> Option<mpsc::UnboundedReceiver<Job>> {
    jobs().1.lock().unwrap().take()
}

/// `root/file_chooser`.
struct Metrics {
    _node: fuchsia_inspect::Node,
    requests_total: UintProperty,
    /// Requests holding a window: from the claim to the answer.
    open_dialogs: UintProperty,
    /// Dialogs whose window is up (the app's count; see `set_shown_dialogs`).
    shown_dialogs: UintProperty,
    picked_total: UintProperty,
    cancelled_total: UintProperty,
    busy_total: UintProperty,
    invalid_total: UintProperty,
    failed_total: UintProperty,
}

fn metrics() -> &'static Metrics {
    static M: OnceLock<Metrics> = OnceLock::new();
    M.get_or_init(|| {
        let node = fuchsia_inspect::component::inspector().root().create_child("file_chooser");
        Metrics {
            requests_total: node.create_uint("requests_total", 0),
            open_dialogs: node.create_uint("open_dialogs", 0),
            shown_dialogs: node.create_uint("shown_dialogs", 0),
            picked_total: node.create_uint("picked_total", 0),
            cancelled_total: node.create_uint("cancelled_total", 0),
            busy_total: node.create_uint("busy_total", 0),
            invalid_total: node.create_uint("invalid_total", 0),
            failed_total: node.create_uint("failed_total", 0),
            _node: node,
        }
    })
}

/// How many dialogs have their window up: a dialog is usable (it takes keys)
/// only once its window has opened, which is after the window manager has
/// placed and focused the transient it made for it.
pub fn set_shown_dialogs(n: usize) {
    metrics().shown_dialogs.set(n as u64);
}

fn count(answer: &Answer) {
    let m = metrics();
    match answer {
        Ok(_) => m.picked_total.add(1),
        Err(ffiles::ChooserError::Cancelled) => m.cancelled_total.add(1),
        Err(ffiles::ChooserError::Busy) => m.busy_total.add(1),
        Err(ffiles::ChooserError::Invalid) => m.invalid_total.add(1),
        Err(_) => m.failed_total.add(1),
    };
}

thread_local! {
    /// Koids of the windows with a request in flight (section 4.9: one
    /// dialog per window). The worker is one thread.
    static PARENTS: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

/// A window's claim, released on drop.
struct Claim(u64);

impl Claim {
    fn take(koid: u64) -> Option<Self> {
        let claimed = PARENTS.with(|p| p.borrow_mut().insert(koid));
        if claimed {
            metrics().open_dialogs.set(PARENTS.with(|p| p.borrow().len()) as u64);
        }
        // Lazily: a `Claim` built and dropped here would release the claim
        // of the request that holds the window.
        claimed.then(|| Self(koid))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        PARENTS.with(|p| p.borrow_mut().remove(&self.0));
        metrics().open_dialogs.set(PARENTS.with(|p| p.borrow().len()) as u64);
    }
}

/// A request's places in the namespace, unbound on drop.
struct Binds(Vec<PathBuf>);

impl Drop for Binds {
    fn drop(&mut self) {
        let Ok(ns) = fdio::Namespace::installed() else { return };
        for path in &self.0 {
            if let Err(e) = ns.unbind(path.to_str().unwrap_or_default()) {
                log::warn!("S3.4: unbinding a place: {e:?}");
            }
        }
    }
}

static NEXT: AtomicU64 = AtomicU64::new(1);

/// The parts of `Open` and `Save` that are handled alike.
struct Ask {
    parent: Option<views::ViewRef>,
    places: Option<Vec<ffiles::Place>>,
    kind: Kind,
    title: Option<String>,
    accept_label: Option<String>,
    filters: Option<Vec<ffiles::FileFilter>>,
    current_filter: Option<u32>,
    directory: Option<ffiles::Picked>,
}

/// Serves one connection. Each request runs on its own task, so a
/// connection's requests are independent (the runtime opens one per request
/// anyway, section 4.6).
pub async fn serve(mut stream: ffiles::FileChooserRequestStream) {
    // Spawn each request onto the runtime's `services` scope rather than a
    // per-connection child scope: if the client closes its channel while a
    // dialog is open, `handle(ask)` must stay alive long enough to see the
    // dialog close and unbind its places cleanly.
    let scope = fuchsia_async::Scope::current();
    while let Some(request) = stream.next().await {
        match request {
            Ok(ffiles::FileChooserRequest::Open { payload, responder }) => {
                let kind = Kind::Open(payload.kind.unwrap_or(ffiles::OpenKind::File));
                let ask = Ask {
                    parent: payload.parent,
                    places: payload.places,
                    kind,
                    title: payload.title,
                    accept_label: payload.accept_label,
                    filters: payload.filters,
                    current_filter: payload.current_filter,
                    directory: payload.directory,
                };
                scope.spawn_local(async move {
                    let answer = handle(ask).await;
                    if let Err(e) = responder.send(answer.as_deref().map_err(|e| *e)) {
                        log::info!("S3.4: the app left before its answer: {e:?}");
                    }
                });
            }
            Ok(ffiles::FileChooserRequest::Save { payload, responder }) => {
                let kind = Kind::Save { name: payload.suggested_name.unwrap_or_default() };
                let ask = Ask {
                    parent: payload.parent,
                    places: payload.places,
                    kind,
                    title: payload.title,
                    accept_label: payload.accept_label,
                    filters: payload.filters,
                    current_filter: payload.current_filter,
                    directory: payload.directory,
                };
                scope.spawn_local(async move {
                    let answer = handle(ask).await.and_then(|mut picked| {
                        if picked.len() == 1 {
                            Ok(picked.remove(0))
                        } else {
                            Err(ffiles::ChooserError::Failed)
                        }
                    });
                    if let Err(e) = responder.send(answer.as_ref().map_err(|e| *e)) {
                        log::info!("S3.4: the app left before its answer: {e:?}");
                    }
                });
            }
            Ok(ffiles::FileChooserRequest::_UnknownMethod { ordinal, .. }) => {
                log::warn!("S3.4: unknown FileChooser method {ordinal}");
            }
            Err(e) => {
                log::info!("S3.4: FileChooser connection error: {e:?}");
                return;
            }
        }
    }
}

async fn handle(ask: Ask) -> Answer {
    metrics().requests_total.add(1);
    let answer = run(ask).await;
    count(&answer);
    match &answer {
        Ok(picked) => log::info!("S3.4: answered with {} pick(s)", picked.len()),
        Err(e) => log::info!("S3.4: answered {e:?}"),
    }
    answer
}

async fn run(ask: Ask) -> Answer {
    let save = matches!(ask.kind, Kind::Save { .. });
    let parent = ask.parent.ok_or(ffiles::ChooserError::Invalid)?;
    let koid = parent
        .reference
        .as_handle_ref()
        .koid()
        .map_err(|_| ffiles::ChooserError::Invalid)?
        .raw_koid();
    let Some(_claim) = Claim::take(koid) else {
        return Err(ffiles::ChooserError::Busy);
    };

    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let offered = ask
        .places
        .unwrap_or_default()
        .into_iter()
        .map(|p| Offered { id: p.id, label: p.label, writable: p.writable, directory: p.directory })
        .collect();
    let places = request::places(n, offered, save)?;

    let ns = fdio::Namespace::installed().map_err(|e| {
        log::warn!("S3.4: no namespace: {e:?}");
        ffiles::ChooserError::Failed
    })?;
    let mut binds = Binds(Vec::new());
    let mut bound = Vec::new();
    for (place, directory) in places {
        let path = place.path.to_str().ok_or(ffiles::ChooserError::Invalid)?.to_string();
        ns.bind(&path, directory).map_err(|e| {
            log::warn!("S3.4: binding a place: {e:?}");
            ffiles::ChooserError::Failed
        })?;
        binds.0.push(place.path.clone());
        bound.push(place);
    }

    // Before anything is drawn: a parent that is not a live window is this
    // request's error, not a failed window (section 4.12).
    let (token, app_name) =
        winit_fuchsia_runtime::create_transient(parent, DIALOG_SIZE).await.map_err(|e| {
            log::info!("S3.4: no dialog for that window: {e:#}");
            ffiles::ChooserError::Invalid
        })?;
    // S3.5: the app's own folder under the app's name (the window manager's
    // answer); the label the app sent otherwise.
    if let Some(name) = app_name {
        request::name_app_folder(&mut bound, &name);
    }

    let start = request::start(&bound, ask.directory.as_ref());
    let (reply, answer) = oneshot::channel();
    let job = Job {
        n,
        places: bound,
        kind: ask.kind,
        title: ask.title.filter(|t| !t.is_empty()),
        accept_label: ask.accept_label.filter(|a| !a.is_empty()),
        filters: ask.filters.unwrap_or_default(),
        current_filter: ask.current_filter,
        start,
        token,
        reply,
    };
    jobs().0.unbounded_send(job).map_err(|_| ffiles::ChooserError::Failed)?;
    let answer = answer.await.unwrap_or_else(|_| {
        log::warn!("S3.4: request {n} was dropped without an answer");
        Err(ffiles::ChooserError::Failed)
    });
    drop(binds);
    answer
}
