// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F5: the applet's side of audio, on the runtime's fasync worker: setui's
//! volume and the output's name (`camellia_volume::client`), and setting
//! the volume. iced reads [`events`].

use camellia_volume::Volume;
use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// setui's system volume, now.
    Volume(Volume),
    /// The output's name; `None`: no output.
    Output(Option<String>),
}

/// Made on first use by either side (the panel's F0 lesson): iced may poll
/// [`events`] before [`start`] has run.
fn channel() -> &'static (mpsc::UnboundedSender<Event>, Mutex<mpsc::UnboundedReceiver<Event>>) {
    static CHANNEL: OnceLock<(
        mpsc::UnboundedSender<Event>,
        Mutex<mpsc::UnboundedReceiver<Event>>,
    )> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(rx))
    })
}

pub fn events() -> impl Stream<Item = Event> {
    futures::stream::poll_fn(|cx| match channel().1.lock() {
        Ok(mut rx) => rx.poll_next_unpin(cx),
        Err(_) => std::task::Poll::Ready(None),
    })
}

/// Start the volume and output watches and the writer, once.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    let levels = writes().1.lock().ok().and_then(|mut rx| rx.take());
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let volume =
            camellia_volume::client::watch(|v| tx.unbounded_send(Event::Volume(v)).is_ok());
        let output = camellia_volume::client::watch_output(|name| {
            tx.unbounded_send(Event::Output(name)).is_ok()
        });
        let write = async move {
            if let Some(levels) = levels {
                camellia_volume::client::write(levels).await;
            }
        };
        futures::join!(volume, output, write);
    });
    if let Err(e) = started {
        log::warn!("F5: could not start the audio watch: {e}");
    }
}

/// Set the system volume: queued for the one writer [`start`] runs
/// (`camellia_volume::client::write`: one connection, in order, the newest
/// queued value only).
pub fn set(volume: Volume) {
    if writes().0.unbounded_send(volume).is_err() {
        log::warn!("F5: the volume writer is gone; {}% not set", camellia_volume::percent(volume));
    }
}

/// The writer's queue, made on first use by either side.
fn writes()
-> &'static (mpsc::UnboundedSender<Volume>, Mutex<Option<mpsc::UnboundedReceiver<Volume>>>) {
    static WRITES: OnceLock<(
        mpsc::UnboundedSender<Volume>,
        Mutex<Option<mpsc::UnboundedReceiver<Volume>>>,
    )> = OnceLock::new();
    WRITES.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(Some(rx)))
    })
}
