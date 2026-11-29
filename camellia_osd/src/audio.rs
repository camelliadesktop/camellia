// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F5: the OSD's side of audio, on the runtime's fasync worker: setui's
//! volume (`fuchsia.settings.Audio`, a hanging get), the volume keys
//! (media buttons, `fuchsia.ui.policy.DeviceListenerRegistry`), and setting
//! a new level. iced reads [`events`].

use camellia_volume::Volume;
use fidl_fuchsia_ui_policy as policy;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc;
use futures::{FutureExt, Stream, StreamExt, TryStreamExt};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The input pipeline replays the last media-buttons event to a new
/// listener, unordered with its registration's reply; nothing in the event
/// tells a replay from a press. A press this soon after the OSD started
/// would be lost to the start-up anyway, so anything in this window is the
/// replay (f5_audio_volume_osd.md §2.3).
const REPLAY_WINDOW: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// setui's system volume, now.
    Volume(Volume),
    /// A volume key: +1 or -1.
    Key(i8),
    /// The key listener is registered: keys from now on arrive.
    Listening,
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

/// Start the volume watch, the key listener and the writer, once.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    let levels = writes().1.lock().ok().and_then(|mut rx| rx.take());
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let write = async move {
            if let Some(levels) = levels {
                camellia_volume::client::write(levels).await;
            }
        };
        futures::join!(watch_volume(tx.clone()), listen_for_keys(tx), write);
    });
    if let Err(e) = started {
        log::warn!("F5: could not start the audio watch: {e}");
    }
}

async fn watch_volume(tx: mpsc::UnboundedSender<Event>) {
    camellia_volume::client::watch(|volume| tx.unbounded_send(Event::Volume(volume)).is_ok()).await;
}

async fn listen_for_keys(tx: mpsc::UnboundedSender<Event>) {
    let registry = match connect_to_protocol::<policy::DeviceListenerRegistryMarker>() {
        Ok(r) => r,
        Err(e) => return log::warn!("F5: no DeviceListenerRegistry ({e:?}); no volume keys"),
    };
    let (client, stream) =
        fidl::endpoints::create_request_stream::<policy::MediaButtonsListenerMarker>();
    if let Err(e) = registry.register_listener(client).await {
        return log::warn!("F5: RegisterListener failed ({e:?}); no volume keys");
    }
    // Wait out `REPLAY_WINDOW` while draining any replayed event before
    // advertising `Event::Listening`, so callers waiting on `osd/listening`
    // (such as `volume_keys`) never inject a key into the replay window.
    let mut stream = stream.fuse();
    let replay_done = winit_fuchsia_runtime::shell::delay(REPLAY_WINDOW).fuse();
    futures::pin_mut!(replay_done);
    loop {
        futures::select! {
            () = replay_done => break,
            req = stream.next() => match req {
                Some(Ok(policy::MediaButtonsListenerRequest::OnEvent { responder, .. })) => {
                    let _ = responder.send();
                    log::info!(
                        "F5: the last media-buttons event, replayed on registration; ignored"
                    );
                }
                Some(Ok(policy::MediaButtonsListenerRequest::OnMediaButtonsEvent { .. })) => {}
                Some(Err(_)) | None => return,
            }
        }
    }
    log::info!("F5: listening for volume keys");
    if tx.unbounded_send(Event::Listening).is_err() {
        return;
    }
    while let Ok(Some(request)) = stream.try_next().await {
        match request {
            policy::MediaButtonsListenerRequest::OnEvent { event, responder } => {
                let _ = responder.send();
                if let Some(direction) = event.volume.filter(|v| *v != 0) {
                    if tx.unbounded_send(Event::Key(direction.signum())).is_err() {
                        return;
                    }
                }
            }
            // The deprecated form; the pipeline sends `OnEvent`.
            policy::MediaButtonsListenerRequest::OnMediaButtonsEvent { .. } => {}
        }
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
