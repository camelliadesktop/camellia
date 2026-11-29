// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F3: the power button, as `camellia.accounts.Session.WatchPowerButton`
//! publishes it (the accounts daemon holds the platform's button). On the
//! runtime's worker; iced reads [`presses`]. The panel answers a press made
//! while the session is active -- the greeter answers the others (f3 §5).

use fidl_camellia_accounts as fa;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::sync::{Mutex, OnceLock};

/// Made on first use by either side (the F0 lesson).
fn channel() -> &'static (mpsc::UnboundedSender<()>, Mutex<mpsc::UnboundedReceiver<()>>) {
    static CHANNEL: OnceLock<(mpsc::UnboundedSender<()>, Mutex<mpsc::UnboundedReceiver<()>>)> =
        OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(rx))
    })
}

/// A press the panel answers: each one made while the session was active.
pub fn presses() -> impl Stream<Item = ()> {
    futures::stream::poll_fn(|cx| match channel().1.lock() {
        Ok(mut rx) => rx.poll_next_unpin(cx),
        Err(_) => std::task::Poll::Ready(None),
    })
}

/// Whether a press the daemon published is the panel's to answer: a new one
/// (after the first answer's count) made while the session was active.
pub fn answers(seen: Option<u64>, presses: u64, state: fa::SessionState) -> bool {
    seen.is_some_and(|s| presses > s) && state == fa::SessionState::Active
}

/// Start the watch, once.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let mut seen = None;
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let session = match connect_to_protocol::<fa::SessionMarker>() {
                Ok(s) => s,
                Err(e) if !connected_once => {
                    return log::info!("F3: no camellia.accounts.Session ({e:?}); no power button");
                }
                Err(e) => {
                    log::warn!("F3: Session reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match session.watch_power_button().await {
                    Ok((presses, state)) => {
                        connected_once = true;
                        backoff = std::time::Duration::from_millis(500);
                        if answers(seen, presses, state) && tx.unbounded_send(()).is_err() {
                            return;
                        }
                        seen = Some(presses);
                    }
                    Err(e) => {
                        if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                            return log::info!(
                                "F3: Session.WatchPowerButton not routed ({e:?}); stopping"
                            );
                        }
                        log::warn!("F3: Session.WatchPowerButton ended ({e:?}); reconnecting");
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
    });
    if let Err(e) = started {
        log::warn!("F3: could not start the power-button watch: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_new_presses_while_active() {
        use fa::SessionState::*;
        assert!(!answers(None, 3, Active), "the first answer is the count so far, not a press");
        assert!(answers(Some(3), 4, Active));
        assert!(!answers(Some(4), 4, Active), "no new press");
        assert!(!answers(Some(4), 5, LoggedOut), "the greeter's");
        assert!(!answers(Some(5), 6, Locked), "nobody's: the lock screen never powers off");
    }
}
