// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F0: the panel's slice of `camellia.settings.Config` -- the applet
//! layout (`panel.applets`), as the launcher's and the dock's
//! `settings.rs` read theirs: a hanging get on the fasync worker, parsed
//! there, and the answer handed to iced.
//!
//! F8: and `camellia.settings.Library`, for the installed apps' applets.
//! The layout depends on both (an app id in `panel.applets` is kept only if
//! its app declares an applet; one not mentioned is appended), so a change
//! of either is a new [`Applets`].

use crate::applets::{self, Installed, Layout};
use fidl_camellia_settings as fsettings;
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

/// The bar's applets: where each goes, and the installed ones' widths.
#[derive(Clone, Debug, PartialEq)]
pub struct Applets {
    pub layout: Layout,
    pub installed: Vec<Installed>,
}

fn channel() -> &'static (mpsc::UnboundedSender<Applets>, Mutex<mpsc::UnboundedReceiver<Applets>>) {
    static CHANNEL: OnceLock<(
        mpsc::UnboundedSender<Applets>,
        Mutex<mpsc::UnboundedReceiver<Applets>>,
    )> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(rx))
    })
}

/// What the worker knows, and what it last sent.
#[derive(Default)]
struct State {
    /// The configuration document; `None` before the first, or without one
    /// (the catalogue's defaults).
    document: Option<String>,
    installed: Vec<Installed>,
    sent: Option<Applets>,
}

impl State {
    /// The layout from what is known now; sent only if it changed.
    fn publish(&mut self, tx: &mpsc::UnboundedSender<Applets>) -> bool {
        let parsed = applets::parse(self.document.as_deref().unwrap_or("()"), &self.installed);
        if let Some(e) = &parsed.error {
            log::warn!("F0: the configuration does not parse ({e}); default applets");
        }
        let applets = Applets { layout: parsed.layout, installed: self.installed.clone() };
        // Only a change is news: the documents change for many reasons.
        if self.sent.as_ref() == Some(&applets) {
            return true;
        }
        if !parsed.dropped.is_empty() {
            log::warn!(
                "F0: panel.applets names no applet of this panel, or repeats: {:?}",
                parsed.dropped
            );
        }
        log::info!("F0: applet layout {:?}", applets.layout);
        self.sent = Some(applets.clone());
        tx.unbounded_send(applets).is_ok()
    }
}

const MAX_SNAPSHOT_BYTES: u64 = 4 * 1024 * 1024;

fn text_of(buffer: fidl_fuchsia_mem::Buffer, what: &str) -> Option<String> {
    if buffer.size > MAX_SNAPSHOT_BYTES {
        log::warn!("F0: the {what} is {} bytes, over the {MAX_SNAPSHOT_BYTES} limit", buffer.size);
        return None;
    }
    let len = usize::try_from(buffer.size).ok()?;
    let mut bytes = vec![0u8; len];
    if let Err(e) = buffer.vmo.read(&mut bytes, 0) {
        log::warn!("F0: could not read the {what} ({e:?})");
        return None;
    }
    String::from_utf8(bytes).map_err(|_| log::warn!("F0: the {what} is not UTF-8")).ok()
}

/// F8: the installed apps' applets in a library document.
fn installed_in(text: &str) -> Vec<Installed> {
    let (library, _warnings) = camellia_apps::parse(text);
    library
        .apps
        .iter()
        .filter_map(|app| {
            let applet = app.applet.as_ref()?;
            Some(Installed { name: applets::intern(&app.id), width: applet.width as f32 })
        })
        .collect()
}

pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        use fuchsia_component::client::connect_to_protocol;
        let state = Rc::new(RefCell::new(State::default()));
        let config = {
            let (state, tx) = (state.clone(), tx.clone());
            async move {
                let mut backoff = std::time::Duration::from_millis(500);
                let mut connected_once = false;
                loop {
                    let proxy = match connect_to_protocol::<fsettings::ConfigMarker>() {
                        Ok(p) => p,
                        Err(e) if !connected_once => {
                            log::warn!(
                                "F0: camellia.settings.Config is not routed ({e:?}); default applets"
                            );
                            state.borrow_mut().publish(&tx);
                            return;
                        }
                        Err(e) => {
                            log::warn!("F0: Config reconnect failed ({e:?}); retrying");
                            fuchsia_async::Timer::new(backoff).await;
                            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                            continue;
                        }
                    };
                    loop {
                        let snapshot = match proxy.watch().await {
                            Ok(s) => {
                                connected_once = true;
                                backoff = std::time::Duration::from_millis(500);
                                s
                            }
                            Err(e) => {
                                if state.borrow().sent.is_none() {
                                    state.borrow_mut().publish(&tx);
                                }
                                if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                                    log::warn!(
                                        "F0: Config is not routed ({e:?}); keeping default applets"
                                    );
                                    return;
                                }
                                log::warn!(
                                    "F0: the settings provider went away ({e:?}); reconnecting"
                                );
                                break;
                            }
                        };
                        let Some(text) = snapshot.config.and_then(|b| text_of(b, "configuration"))
                        else {
                            continue;
                        };
                        let mut s = state.borrow_mut();
                        s.document = Some(text);
                        if !s.publish(&tx) {
                            return;
                        }
                    }
                    if tx.is_closed() {
                        return;
                    }
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                }
            }
        };
        let library = async move {
            let mut backoff = std::time::Duration::from_millis(500);
            let mut connected_once = false;
            loop {
                let proxy = match connect_to_protocol::<fsettings::LibraryMarker>() {
                    Ok(p) => p,
                    Err(e) if !connected_once => {
                        return log::warn!(
                            "F8: camellia.settings.Library is not routed ({e:?}); no app applets"
                        );
                    }
                    Err(e) => {
                        log::warn!("F8: Library reconnect failed ({e:?}); retrying");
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
                            let Some(text) = snapshot.library.and_then(|b| text_of(b, "library"))
                            else {
                                continue;
                            };
                            let installed = installed_in(&text);
                            let mut s = state.borrow_mut();
                            if s.installed != installed {
                                s.installed = installed;
                                // Before the first configuration, the
                                // configuration's arrival publishes.
                                if s.document.is_some() && !s.publish(&tx) {
                                    return;
                                }
                            }
                        }
                        Err(e) => {
                            if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                                return log::warn!(
                                    "F8: Library is not routed ({e:?}); no app applets"
                                );
                            }
                            log::warn!("F8: the library went away ({e:?}); reconnecting");
                            break;
                        }
                    }
                }
                if tx.is_closed() {
                    return;
                }
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
            }
        };
        futures::join!(config, library);
    });
    if let Err(e) = started {
        log::warn!("F0: could not watch the configuration: {e}");
    }
}

pub fn events() -> impl Stream<Item = Applets> {
    futures::stream::poll_fn(|cx| match channel().1.lock() {
        Ok(mut rx) => rx.poll_next_unpin(cx),
        Err(_) => std::task::Poll::Ready(None),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_declares_the_installed_applets() {
        let text = r#"(apps: [
            (id: "org.example.Weather", url: "fuchsia-pkg://x/w#meta/w.cm",
             applet: (url: "fuchsia-pkg://x/w#meta/w_applet.cm", width: 96)),
            (id: "org.example.Plain", url: "fuchsia-pkg://x/p#meta/p.cm"),
        ])"#;
        let installed = installed_in(text);
        assert_eq!(installed, [Installed { name: "org.example.Weather", width: 96.0 }]);
    }
}
