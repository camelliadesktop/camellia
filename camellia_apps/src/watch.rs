// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The `camellia.settings.Library` hanging-get pump for a libcosmic
//! application: FIDL on the runtime's fasync worker
//! (`shell::run_on_worker`), parsed documents across an `mpsc` into an
//! iced `Subscription::run` -- the dock's `settings.rs` shape, written once
//! for every reader.

use std::sync::{Mutex, OnceLock};

use futures::channel::mpsc;
use futures::{Stream, StreamExt};

use crate::Library;

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Library>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Library>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn outbox() -> &'static Mutex<Option<mpsc::UnboundedSender<Library>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<Library>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

/// Start the pump. Idempotent. `tag` prefixes the log lines (`"E3"`, `"E4"`).
pub fn start(tag: &'static str) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    *outbox().lock().unwrap() = Some(tx);
    let _ = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        use fidl_camellia_settings as fsettings;
        use fuchsia_component::client::connect_to_protocol;
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let proxy = match connect_to_protocol::<fsettings::LibraryMarker>() {
                Ok(p) => p,
                Err(e) if !connected_once => {
                    log::warn!(
                        "{tag}: camellia.settings.Library is not routed ({e:?}); an empty library"
                    );
                    return;
                }
                Err(e) => {
                    log::warn!("{tag}: Library reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match proxy.watch().await {
                    Ok(snapshot) => {
                        connected_once = true;
                        backoff = std::time::Duration::from_millis(500);
                        let text = match decode(snapshot) {
                            Ok(t) => t,
                            Err(e) => {
                                log::warn!("{tag}: a library snapshot could not be read ({e})");
                                continue;
                            }
                        };
                        let (mut library, warnings) = crate::parse(&text);
                        // N3: the names this process shows, in its language.
                        library.localize(&camellia_l10n::process_languages());
                        for w in warnings {
                            log::warn!("{tag}: library: {w}");
                        }
                        let guard = outbox().lock().unwrap();
                        if let Some(tx) = guard.as_ref() {
                            if tx.unbounded_send(library).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                            log::warn!("{tag}: Library is not routed ({e:?}); an empty library");
                            return;
                        }
                        log::warn!("{tag}: the settings provider went away ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
}

const MAX_LIBRARY_BYTES: u64 = 4 * 1024 * 1024;

fn decode(snapshot: fidl_camellia_settings::LibrarySnapshot) -> Result<String, String> {
    let buffer = snapshot.library.ok_or("snapshot carries no document")?;
    if buffer.size > MAX_LIBRARY_BYTES {
        return Err(format!("library of {} bytes exceeds {MAX_LIBRARY_BYTES} limit", buffer.size));
    }
    let len = usize::try_from(buffer.size)
        .map_err(|_| format!("invalid library size {}", buffer.size))?;
    let mut bytes = vec![0u8; len];
    buffer.vmo.read(&mut bytes, 0).map_err(|e| format!("read library vmo: {e:?}"))?;
    String::from_utf8(bytes).map_err(|e| format!("library is not UTF-8: {e}"))
}

/// The libraries as they arrive, for `Subscription::run`. Borrows the
/// receiver on each poll (the runtime's `shell::events` shape) so a
/// recreated subscription keeps the queue; no `await` across the lock.
pub fn events() -> impl Stream<Item = Library> {
    futures::stream::poll_fn(|cx| {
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
