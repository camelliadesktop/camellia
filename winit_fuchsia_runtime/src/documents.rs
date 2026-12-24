// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S2: Open With on the app side (s2_open_with.md §3.4).
//!
//! Serves `camellia.files.DocumentHandler` for every libcosmic app. Each
//! document's directory is bound into the namespace at `/open/<n>` and its file
//! handed to libcosmic as `dbus_activation::Details::Open { url }` through the
//! source this module installs (`cosmic::dbus_activation::set_open_source`),
//! so the app's `Application::dbus_activation` is the same code as on Linux.
//! The app reads and saves the file with `std::fs`; the files service makes a
//! temporary file + rename onto the name work. The app does not activate its
//! window: the app host asks the window manager.
//!
//! New Window (new_window.md): a new instance's place arrives the same way, as
//! the url the asking instance wrote.
//!
//! FIDL runs on the fasync worker; the urls cross to iced's executor on an
//! `mpsc` that is created before the subscription exists, so an app started
//! *for* a document still gets it (the `shell::events` shape).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{Stream, StreamExt, TryStreamExt};
use fidl_camellia_files as ffiles;
use url::Url;

type Batch = Vec<Url>;

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Batch>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Batch>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

static TX: OnceLock<mpsc::UnboundedSender<Batch>> = OnceLock::new();

/// Install the libcosmic source. Called once at bootstrap, before the
/// application runs.
pub(crate) fn install() {
    let (tx, rx) = mpsc::unbounded();
    if TX.set(tx).is_err() {
        return;
    }
    *inbox().lock().unwrap() = Some(rx);
    cosmic::dbus_activation::set_open_source(Box::new(|| Box::pin(opens())));
}

/// The batches as they arrive. Borrows the receiver on each poll so a
/// recreated subscription keeps the queue; no `await` across the lock.
fn opens() -> impl Stream<Item = Batch> + Send {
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

/// `file:///open/<n>/<name>`, the name percent-encoded as a path segment.
fn url_for(n: u64, name: &str) -> Option<Url> {
    let mut url = Url::parse(&format!("file:///open/{n}/")).ok()?;
    url.path_segments_mut().ok()?.pop_if_empty().push(name);
    Some(url)
}

/// Mounts each document and queues its url.
fn accept(documents: Vec<ffiles::Document>) -> Batch {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut urls = Vec::new();
    for document in documents {
        let (Some(name), Some(directory)) = (document.name, document.directory) else {
            log::warn!("S2: a document without a name or directory; skipped");
            continue;
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let mount = format!("/open/{n}");
        let bound = fdio::Namespace::installed().and_then(|ns| ns.bind(&mount, directory));
        if let Err(e) = bound {
            log::warn!("S2: mounting {name} at {mount}: {e:?}");
            continue;
        }
        match url_for(n, &name) {
            Some(url) => {
                log::info!(
                    "S2: opened {url} ({})",
                    if document.writable == Some(true) { "editable" } else { "read-only" }
                );
                urls.push(url);
            }
            None => log::warn!("S2: {name:?} makes no url"),
        }
    }
    urls
}

/// One `DocumentHandler` connection.
pub(crate) async fn serve(mut stream: ffiles::DocumentHandlerRequestStream) {
    while let Ok(Some(request)) = stream.try_next().await {
        match request {
            ffiles::DocumentHandlerRequest::Open { documents, responder } => {
                let urls = accept(documents);
                if !urls.is_empty() {
                    if let Some(tx) = TX.get() {
                        let _ = tx.unbounded_send(urls);
                    }
                }
                let _ = responder.send();
            }
            ffiles::DocumentHandlerRequest::OpenPlace { place, responder } => {
                match (Url::parse(&place), TX.get()) {
                    (Ok(url), Some(tx)) => {
                        let _ = tx.unbounded_send(vec![url]);
                    }
                    (Err(e), _) => log::warn!("New Window: a place that is no url: {e}"),
                    (_, None) => {}
                }
                let _ = responder.send();
            }
            ffiles::DocumentHandlerRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("S2: unknown camellia.files.DocumentHandler method {ordinal}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_name_the_mount_and_encode_the_name() {
        assert_eq!(url_for(0, "hello.txt").unwrap().as_str(), "file:///open/0/hello.txt");
        assert_eq!(url_for(3, "a b#1.txt").unwrap().as_str(), "file:///open/3/a%20b%231.txt");
    }
}
