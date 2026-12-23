// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The applet's readings, on the runtime's fasync worker: machine CPU and
//! memory from `fuchsia.kernel.Stats` once a second while the applet is
//! shown (the runtime's park signal stops it), and memory pressure pushed by
//! one `fuchsia.memorypressure` watcher. iced reads [`events`]. A source
//! that fails after answering is tried again (`camellia_monitor::health`).

use crate::readings::Update;
use camellia_l10n::fl;
use camellia_monitor::cpu::{CpuSample, CpuUsage, system_usage};
use camellia_monitor::health::{Failure, Health};
use camellia_monitor::memory::MemoryBreakdown;
use camellia_monitor::pressure::Pressure;
use fidl_fuchsia_kernel as fkernel;
use fidl_fuchsia_memorypressure as fpressure;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol;
use futures::channel::mpsc;
use futures::{FutureExt, Stream, StreamExt, select};
use std::sync::{Mutex, OnceLock};

/// Made on first use by either side (the panel's F0 lesson).
fn channel() -> &'static (mpsc::UnboundedSender<Update>, Mutex<mpsc::UnboundedReceiver<Update>>) {
    static CHANNEL: OnceLock<(
        mpsc::UnboundedSender<Update>,
        Mutex<mpsc::UnboundedReceiver<Update>>,
    )> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded();
        (tx, Mutex::new(rx))
    })
}

pub fn events() -> impl Stream<Item = Update> {
    futures::stream::poll_fn(|cx| match channel().1.lock() {
        Ok(mut rx) => rx.poll_next_unpin(cx),
        Err(_) => std::task::Poll::Ready(None),
    })
}

/// Start sampling, once.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let tx = channel().0.clone();
    if let Err(e) = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        futures::join!(sample(tx.clone()), watch_pressure(tx));
    }) {
        log::warn!("M1: the monitor applet could not start sampling: {e}");
    }
}

fn now_ns() -> i64 {
    zx::MonotonicInstant::get().into_nanos()
}

async fn sample(tx: mpsc::UnboundedSender<Update>) {
    // The watch answers with the state now before any change: take it, so
    // it does not end the first second's wait early. A closed watch (never,
    // while the runtime lives) leaves the applet shown.
    let mut shown_rx = winit_fuchsia_runtime::visibility::watch_main_window().fuse();
    let mut shown = shown_rx.next().await.unwrap_or(true);
    let mut stats: Option<fkernel::StatsProxy> = None;
    let mut health = Health::default();
    let mut prev: Option<CpuSample> = None;
    let mut usage = CpuUsage::default();
    loop {
        if !shown {
            // Parked (the panel hidden): no timer. The next interval starts
            // afresh rather than spanning the pause.
            // A closed watch (never, while the runtime lives) leaves the
            // applet shown, as at the start: never a spin on a closed stream.
            shown = shown_rx.next().await.unwrap_or(true);
            prev = None;
            continue;
        }
        if health.ready(now_ns()) {
            if read(&tx, &mut stats, &mut health, &mut prev, &mut usage).await.is_err() {
                return;
            }
        }
        let deadline = fasync::MonotonicInstant::after(fasync::MonotonicDuration::from_seconds(1));
        loop {
            let timer = fasync::Timer::new(deadline).fuse();
            futures::pin_mut!(timer);
            select! {
                _ = timer => break,
                s = shown_rx.next() => if s == Some(false) {
                    shown = false;
                    break;
                },
            }
        }
    }
}

/// One reading. `Err` when the applet is gone (nobody reads the channel)
/// or the source is given up for good.
async fn read(
    tx: &mpsc::UnboundedSender<Update>,
    stats: &mut Option<fkernel::StatsProxy>,
    health: &mut Health,
    prev: &mut Option<CpuSample>,
    usage: &mut CpuUsage,
) -> Result<(), ()> {
    let now = now_ns();
    let proxy = match stats {
        Some(s) => s.clone(),
        None => match connect_to_protocol::<fkernel::StatsMarker>() {
            Ok(s) => stats.insert(s).clone(),
            // Given up only if it never answered, as for a failed call.
            Err(e) => {
                return match health.failed(now, true) {
                    Failure::Gone => give_up(tx, &format!("{e:#}")),
                    Failure::Retry(after_s) => {
                        log::warn!("M1: reconnecting failed ({e:#}); again in {after_s} s");
                        Ok(())
                    }
                };
            }
        },
    };
    let (cpu, memory) = futures::join!(proxy.get_cpu_stats(), proxy.get_memory_stats());
    let cpu = match cpu {
        Ok(c) => {
            health.ok();
            c
        }
        Err(e) => {
            // Reconnect on the next try.
            *stats = None;
            *prev = None;
            return match health.failed(now, true) {
                Failure::Gone => give_up(tx, &e.to_string()),
                Failure::Retry(after_s) => {
                    log::warn!("M1: GetCpuStats failed ({e}); again in {after_s} s");
                    Ok(())
                }
            };
        }
    };
    let sample = CpuSample::from_stats(now_ns(), &cpu);
    let compared = prev.as_ref().is_some_and(|p| system_usage(p, &sample, usage));
    *prev = Some(sample);
    let memory = match memory {
        Ok(m) => Some(MemoryBreakdown::from_stats(&m)),
        Err(e) => {
            log::warn!("M1: GetMemoryStats failed: {e}");
            None
        }
    };
    if !compared && memory.is_none() {
        return Ok(());
    }
    let cpu = compared.then_some(usage.total);
    tx.unbounded_send(Update::Machine { cpu, memory }).map_err(|_| ())
}

fn give_up(tx: &mpsc::UnboundedSender<Update>, why: &str) -> Result<(), ()> {
    log::warn!("M1: no fuchsia.kernel.Stats ({why}); the applet shows no figures");
    let _ = tx.unbounded_send(Update::Unavailable(fl!("reading-machine")));
    Err(())
}

/// One `fuchsia.memorypressure` watcher: the level now, then each change. A
/// provider that goes after answering leaves the level unknown, not stale,
/// and is registered with again; one that never answered is not routed.
async fn watch_pressure(tx: mpsc::UnboundedSender<Update>) {
    let mut health = Health::default();
    loop {
        let heard = watch_pressure_once(&tx).await;
        if heard {
            health.ok();
            if tx.unbounded_send(Update::Pressure(None)).is_err() {
                return;
            }
        }
        match health.failed(now_ns(), true) {
            Failure::Gone => {
                log::warn!("M1: the applet's memory pressure is unavailable: never answered");
                let _ = tx.unbounded_send(Update::Unavailable(fl!("reading-pressure")));
                return;
            }
            Failure::Retry(after_s) => {
                log::warn!("M1: the memory pressure watcher closed; again in {after_s} s");
                fasync::Timer::new(fasync::MonotonicDuration::from_seconds(after_s as i64)).await;
            }
        }
    }
}

/// One registration, until the watcher closes: whether it heard a level.
async fn watch_pressure_once(tx: &mpsc::UnboundedSender<Update>) -> bool {
    let Ok(provider) = connect_to_protocol::<fpressure::ProviderMarker>() else { return false };
    let (client, mut stream) = fidl::endpoints::create_request_stream::<fpressure::WatcherMarker>();
    if provider.register_watcher(client).is_err() {
        return false;
    }
    let mut heard = false;
    while let Some(Ok(fpressure::WatcherRequest::OnLevelChanged { level, responder })) =
        stream.next().await
    {
        heard = true;
        let _ = responder.send();
        if tx.unbounded_send(Update::Pressure(Some(Pressure::from(level)))).is_err() {
            break;
        }
    }
    heard
}
