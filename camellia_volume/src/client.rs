// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F5: the FIDL side, shared by the on-screen display and the audio applet:
//! watch setui's volume, write it, and watch the output's name. Plain futures;
//! each caller runs them on its own fasync executor (for a libcosmic app,
//! the runtime's worker: `winit_fuchsia_runtime::shell::run_on_worker`).

use crate::{Volume, output_name};
use fidl_fuchsia_media as media;
use fidl_fuchsia_settings as settings;
use fuchsia_component::client::connect_to_protocol;
use futures::{FutureExt as _, TryStreamExt};

/// setui's system volume, each time it changes (the first answer at once),
/// until `on_change` returns `false`. Reconnects with backoff if setui
/// restarts (stopping on `NOT_FOUND` when Audio is unrouted).
pub async fn watch(mut on_change: impl FnMut(Volume) -> bool) {
    let mut backoff = std::time::Duration::from_millis(500);
    let mut connected_once = false;
    loop {
        let audio = match connect_to_protocol::<settings::AudioMarker>() {
            Ok(a) => a,
            Err(e) if !connected_once => {
                return log::warn!("F5: no fuchsia.settings.Audio ({e:?})");
            }
            Err(e) => {
                log::warn!("F5: Audio reconnect failed ({e:?}); retrying");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        loop {
            match audio.watch2().await {
                Ok(current) => {
                    connected_once = true;
                    backoff = std::time::Duration::from_millis(500);
                    match crate::of(&current) {
                        Some(volume) => {
                            if !on_change(volume) {
                                return;
                            }
                        }
                        None => log::warn!("F5: setui reported no media stream"),
                    }
                }
                // NOT_FOUND here is setui without its Audio setting (f5 §2.1:
                // the product's interface configuration).
                Err(e) => {
                    if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                        return log::warn!("F5: fuchsia.settings.Audio not routed ({e:?})");
                    }
                    log::warn!("F5: fuchsia.settings.Audio ended ({e:?}); reconnecting");
                    break;
                }
            }
        }
        fuchsia_async::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}

/// Write the system volume (every stream at once, [`crate::request`]) for
/// each value `levels` yields, over **one** connection and in order, so two
/// quick changes cannot reach setui reversed. Values queued while a write is
/// in flight collapse to the newest: a key held down or a slider dragged
/// writes where it is now, not every point it passed. Reconnects if setui
/// restarts.
pub async fn write(mut levels: impl futures::Stream<Item = Volume> + Unpin) {
    use futures::StreamExt;
    let mut audio = connect_to_protocol::<settings::AudioMarker>().ok();
    while let Some(mut volume) = levels.next().await {
        // Whatever else is already queued: only the newest matters.
        while let Some(Some(newer)) = levels.next().now_or_never() {
            volume = newer;
        }
        if audio.is_none() {
            audio = connect_to_protocol::<settings::AudioMarker>().ok();
        }
        let Some(proxy) = audio.as_ref() else {
            log::warn!("F5: no fuchsia.settings.Audio to set");
            continue;
        };
        let muted = if volume.muted { " (muted)" } else { "" };
        match proxy.set2(&crate::request(volume)).await {
            Ok(Ok(())) => log::info!("F5: volume {}%{muted}", crate::percent(volume)),
            Ok(Err(e)) => log::warn!("F5: setui refused the volume ({e:?})"),
            Err(e) => {
                log::warn!("F5: Audio.Set2 failed ({e:?}); reconnecting for next write");
                audio = connect_to_protocol::<settings::AudioMarker>().ok();
                if let Some(retry) = audio.as_ref() {
                    if let Ok(Ok(())) = retry.set2(&crate::request(volume)).await {
                        log::info!("F5: volume {}%{muted}", crate::percent(volume));
                    }
                }
            }
        }
    }
}

/// The output's name ([`output_name`]), now and after every device change,
/// until `on_change` returns `false`. Read-only: no platform API chooses the
/// output (f5 §1). Reconnects with backoff if audio_core restarts.
pub async fn watch_output(mut on_change: impl FnMut(Option<String>) -> bool) {
    let mut backoff = std::time::Duration::from_millis(500);
    let mut connected_once = false;
    loop {
        let enumerator = match connect_to_protocol::<media::AudioDeviceEnumeratorMarker>() {
            Ok(e) => e,
            Err(e) if !connected_once => {
                return log::warn!("F5: no AudioDeviceEnumerator ({e:?}); the output is unnamed");
            }
            Err(e) => {
                log::warn!("F5: AudioDeviceEnumerator reconnect failed ({e:?}); retrying");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        let mut events = enumerator.take_event_stream();
        let mut disconnected = false;
        while !disconnected {
            match enumerator.get_devices().await {
                Ok(devices) => {
                    connected_once = true;
                    backoff = std::time::Duration::from_millis(500);
                    if !on_change(output_name(&devices)) {
                        return;
                    }
                }
                Err(e) => {
                    if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                        return log::warn!("F5: AudioDeviceEnumerator not routed ({e:?})");
                    }
                    log::warn!("F5: GetDevices failed ({e:?}); reconnecting");
                    break;
                }
            }
            // Any event may change which output is the default or its name: ask
            // again rather than track each kind. A gain change is the volume's
            // own echo and changes neither.
            loop {
                match events.try_next().await {
                    Ok(Some(media::AudioDeviceEnumeratorEvent::OnDeviceGainChanged { .. })) => {}
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        log::warn!("F5: AudioDeviceEnumerator closed; reconnecting");
                        disconnected = true;
                        break;
                    }
                    Err(e) => {
                        log::warn!("F5: AudioDeviceEnumerator events ended ({e:?}); reconnecting");
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        fuchsia_async::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}
