// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! When the clock must redraw, brought to iced as a [`Tick`]:
//! `camellia_l10n::format::follow_time` runs on the runtime's fasync worker
//! (`run_on_worker`, E2a's rule: tokio can await a channel, not a Zircon
//! handle). The time itself is read when drawing.

use cosmic::iced::Subscription;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{Stream, StreamExt};
use std::sync::{Mutex, OnceLock};

/// The time to show may have changed.
#[derive(Clone, Copy, Debug)]
pub struct Tick;

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Tick>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Tick>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

/// The ticks, for `iced::Subscription::run`. Borrows the receiver on each
/// poll (the runtime's own pattern), so iced recreating the subscription
/// loses nothing.
fn ticks() -> impl Stream<Item = Tick> + Send {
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

pub fn subscription() -> Subscription<Tick> {
    Subscription::run(ticks)
}

/// Start ticking. Called once from `init`; idempotent thereafter.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);

    let spawned = winit_fuchsia_runtime::shell::run_on_worker(move || {
        camellia_l10n::format::follow_time(move || {
            let _ = tx.unbounded_send(Tick);
        })
    });
    if let Err(e) = spawned {
        log::warn!("clock: could not start the time source: {e}");
    }
}
