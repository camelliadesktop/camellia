// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The clock's one time source: local time, sent once per minute boundary.
//!
//! It runs on the runtime's fasync worker (`run_on_worker`, E2a's rule: tokio
//! can await a channel, not a Zircon handle), so both the `fuchsia.intl` FIDL
//! and the timer live there and only a [`Sample`] crosses to iced. One loop:
//! read the zone from `PropertyProvider`, then at every whole UTC minute ask
//! `TimeZones.GetTimeZoneInfo` for the offset **now** -- which is what makes a
//! DST change land on the minute it happens -- and send the sample. A zone
//! change (`OnChange`) sends a fresh one immediately. At rest the applet holds
//! exactly one timer, firing once a minute.
//!
//! Without either protocol the offset is zero and the clock shows UTC, said
//! once in the log.

use cosmic::iced::Subscription;
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{Stream, StreamExt};
use fidl_fuchsia_intl as fintl;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol;
use futures::{FutureExt, select};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// What the bar needs to draw a minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub utc_secs: i64,
    /// Seconds east of UTC, DST included.
    pub offset_secs: i64,
}

impl Sample {
    pub fn local_secs(&self) -> i64 {
        self.utc_secs + self.offset_secs
    }
}

const NANOS_PER_MINUTE: i64 = 60_000_000_000;
/// Fire a little after the boundary, never before it: a sample taken a
/// microsecond early would render the minute that is ending.
const BOUNDARY_SLACK_NS: i64 = 5_000_000;

pub fn utc_nanos() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0)
}

/// How long to sleep from `now` to just past the next whole minute.
pub fn until_next_minute(now_ns: i64) -> i64 {
    NANOS_PER_MINUTE - now_ns.rem_euclid(NANOS_PER_MINUTE) + BOUNDARY_SLACK_NS
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Sample>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Sample>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

/// The samples, for `iced::Subscription::run`. Borrows the receiver on each
/// poll (the runtime's own pattern), so iced recreating the subscription
/// loses nothing.
fn samples() -> impl Stream<Item = Sample> + Send {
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

pub fn subscription() -> Subscription<Sample> {
    Subscription::run(samples)
}

async fn read_zone(pp: &fintl::PropertyProviderProxy) -> Option<String> {
    match pp.get_profile().await {
        Ok(profile) => {
            let zone = profile.time_zones.and_then(|z| z.into_iter().next()).map(|z| z.id);
            log::info!("clock: time zone {}", zone.as_deref().unwrap_or("(none; UTC)"));
            zone
        }
        Err(e) => {
            log::warn!("clock: fuchsia.intl.PropertyProvider unavailable ({e:?}); showing UTC");
            None
        }
    }
}

async fn offset_secs(
    tz: &fintl::TimeZonesProxy,
    zone: &str,
    now_ns: i64,
    warned: &mut bool,
) -> i64 {
    let id = fintl::TimeZoneId { id: zone.to_string() };
    match tz.get_time_zone_info(&id, now_ns).await {
        Ok(Ok(info)) => {
            *warned = false;
            info.total_offset_at_time.unwrap_or(0) / 1_000_000_000
        }
        other => {
            if !*warned {
                log::warn!("clock: no offset for {zone} ({other:?}); showing UTC");
                *warned = true;
            }
            0
        }
    }
}

/// Start the loop. Called once from `init`; idempotent thereafter.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);

    let spawned = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let mut pp = connect_to_protocol::<fintl::PropertyProviderMarker>().ok();
        let mut tz = connect_to_protocol::<fintl::TimeZonesMarker>().ok();
        let mut zone = match &pp {
            Some(p) => read_zone(p).await,
            None => None,
        };
        let mut changes = pp.as_ref().map(|p| p.take_event_stream());
        let mut warned = false;
        loop {
            // Reconnect `PropertyProvider` / `TimeZones` on minute ticks if
            // `intl_services` previously restarted.
            if changes.is_none() {
                pp = connect_to_protocol::<fintl::PropertyProviderMarker>().ok();
                if let Some(p) = &pp {
                    zone = read_zone(p).await;
                    changes = Some(p.take_event_stream());
                }
            }
            if tz.is_none() {
                tz = connect_to_protocol::<fintl::TimeZonesMarker>().ok();
            }
            let now = utc_nanos();
            let offset = match (&tz, &zone) {
                (Some(t), Some(z)) => {
                    let prev_warned = warned;
                    let off = offset_secs(t, z, now, &mut warned).await;
                    // If `TimeZones` just failed, drop the stale proxy so the
                    // next tick reconnects to `intl_services`.
                    if warned && !prev_warned {
                        tz = None;
                    }
                    off
                }
                _ => 0,
            };
            if tx
                .unbounded_send(Sample {
                    utc_secs: now.div_euclid(1_000_000_000),
                    offset_secs: offset,
                })
                .is_err()
            {
                return;
            }
            // `Timer` is not `Unpin` (B11 met the same), so it is boxed.
            let mut timer = Box::pin(fasync::Timer::new(fasync::MonotonicDuration::from_nanos(
                until_next_minute(utc_nanos()),
            )))
            .fuse();
            // `None`: the minute passed. `Some(event)`: the provider spoke.
            let woke = {
                let change = async {
                    match changes.as_mut() {
                        Some(s) => s.next().await,
                        None => futures::future::pending().await,
                    }
                }
                .fuse();
                futures::pin_mut!(change);
                select! {
                    () = timer => None,
                    event = change => Some(event),
                }
            };
            match woke {
                None => {}
                Some(Some(Ok(fintl::PropertyProviderEvent::OnChange {}))) => {
                    if let Some(p) = &pp {
                        zone = read_zone(p).await;
                    }
                }
                // The provider went away: drop stale handles so the next tick
                // reconnects cleanly while the clock keeps ticking.
                Some(_) => {
                    changes = None;
                    pp = None;
                    tz = None;
                }
            }
        }
    });
    if let Err(e) = spawned {
        log::warn!("clock: could not start the time source: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_lands_just_after_the_next_whole_minute() {
        let minute = NANOS_PER_MINUTE;
        for now in [0, 1, minute - 1, minute, 5 * minute + 17_000_000_000] {
            let wake = now + until_next_minute(now);
            assert_eq!(wake.rem_euclid(minute), BOUNDARY_SLACK_NS, "now={now}");
            assert!(wake > now && wake - now <= minute + BOUNDARY_SLACK_NS);
        }
    }

    #[test]
    fn local_seconds_add_the_offset() {
        let s = Sample { utc_secs: 1000, offset_secs: -3600 };
        assert_eq!(s.local_secs(), -2600);
    }
}
