// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G8a: the one writer of setui's `fuchsia.settings.Intl`
//! (g8_n0_intl_design.md §4.3).
//!
//! One task, woken at startup, by every `ConfigManager.Set` / `Reset` and
//! by every account switch. Each wake computes [`intl::desired`] from the
//! state *as it is then* -- never a value captured at the wake -- and sends
//! it only when it differs from what setui last reported, since a `Set`
//! that changes nothing still publishes `OnChange` to every listener. A
//! lost connection is retried with backoff, with the latest value.

use crate::State;
use crate::intl::{self, Desired, HourCycle};
use camellia_relaunch::RelaunchPolicy;
use fidl_fuchsia_intl as fintl;
use fidl_fuchsia_settings as fsetui;
use fuchsia_inspect::NumericProperty;
use futures::channel::mpsc;
use futures::{FutureExt, StreamExt};
use std::cell::RefCell;
use std::rc::Rc;

/// The wake channel's sending end, kept in [`State`]. A full channel means
/// a wake is already pending, which reads the latest state anyway.
pub type Wake = mpsc::Sender<()>;

pub fn wake_channel() -> (Wake, mpsc::Receiver<()>) {
    mpsc::channel(1)
}

pub fn wake(tx: &Wake) {
    let _ = tx.clone().try_send(());
}

/// What setui should hold now.
fn current(state: &Rc<RefCell<State>>) -> Desired {
    let s = state.borrow();
    let section = intl::section(&s.store.effective()).unwrap_or_else(|e| {
        log::warn!("G8a: the intl section does not parse ({e}); using its defaults");
        intl::Section::default()
    });
    intl::desired(&section, s.account.is_some())
}

/// The logged-out value (the machine's): what setui must hold after a
/// logout (U8).
fn machine(state: &Rc<RefCell<State>>) -> Desired {
    let s = state.borrow();
    let section = intl::section(&s.store.machine_effective()).unwrap_or_default();
    intl::desired(&section, false)
}

fn to_fidl(d: &Desired) -> fsetui::IntlSettings {
    fsetui::IntlSettings {
        locales: Some(d.locales.iter().map(|id| fintl::LocaleId { id: id.clone() }).collect()),
        temperature_unit: Some(if d.fahrenheit {
            fintl::TemperatureUnit::Fahrenheit
        } else {
            fintl::TemperatureUnit::Celsius
        }),
        time_zone_id: Some(fintl::TimeZoneId { id: d.time_zone.clone() }),
        hour_cycle: Some(match d.hour_cycle {
            HourCycle::Auto => fsetui::HourCycle::Unknown,
            HourCycle::H12 => fsetui::HourCycle::H12,
            HourCycle::H23 => fsetui::HourCycle::H23,
        }),
        ..Default::default()
    }
}

/// setui's value in Camellia's terms; an hour cycle Camellia never writes
/// (H11, H24) reads as a difference, so the next wake replaces it.
fn from_fidl(s: &fsetui::IntlSettings) -> Option<Desired> {
    Some(Desired {
        locales: s.locales.as_ref()?.iter().map(|l| l.id.clone()).collect(),
        hour_cycle: match s.hour_cycle? {
            fsetui::HourCycle::Unknown => HourCycle::Auto,
            fsetui::HourCycle::H12 => HourCycle::H12,
            fsetui::HourCycle::H23 => HourCycle::H23,
            _ => return None,
        },
        time_zone: s.time_zone_id.as_ref()?.id.clone(),
        fahrenheit: s.temperature_unit? == fintl::TemperatureUnit::Fahrenheit,
    })
}

/// Inspect: `intl/` -- what setui holds, the writes, and U8's
/// `setui_is_machine` (1 when setui holds the logged-out value).
struct Gauges {
    locales: fuchsia_inspect::StringProperty,
    hour_cycle: fuchsia_inspect::StringProperty,
    time_zone: fuchsia_inspect::StringProperty,
    writes: fuchsia_inspect::UintProperty,
    failures: fuchsia_inspect::UintProperty,
    is_machine: fuchsia_inspect::UintProperty,
    _node: fuchsia_inspect::Node,
}

impl Gauges {
    fn new() -> Self {
        let node = fuchsia_inspect::component::inspector().root().create_child("intl");
        Self {
            locales: node.create_string("setui_locales", ""),
            hour_cycle: node.create_string("setui_hour_cycle", ""),
            time_zone: node.create_string("setui_time_zone", ""),
            writes: node.create_uint("writes", 0),
            failures: node.create_uint("failures", 0),
            is_machine: node.create_uint("setui_is_machine", 0),
            _node: node,
        }
    }

    fn record(&self, known: &Option<Desired>, machine: &Desired) {
        use fuchsia_inspect::Property;
        let Some(k) = known else { return };
        self.locales.set(&k.locales.join(","));
        self.hour_cycle.set(match k.hour_cycle {
            HourCycle::Auto => "auto",
            HourCycle::H12 => "h12",
            HourCycle::H23 => "h23",
        });
        self.time_zone.set(&k.time_zone);
        self.is_machine.set(u64::from(k.locales == machine.locales));
    }
}

/// The reconciler. Ends if setui never answered (not routed: a test realm)
/// or the state is gone (the component is stopping); otherwise reconnects.
pub async fn reconcile(state: Rc<RefCell<State>>, mut wakes: mpsc::Receiver<()>) {
    let gauges = Gauges::new();
    let mut policy = RelaunchPolicy::new(500, 30_000, 60_000);
    // Whether setui has ever answered. An unrouted protocol still connects;
    // its absence shows only as the first call's `PEER_CLOSED`.
    let mut ever = false;
    loop {
        let started = fuchsia_async::MonotonicInstant::now();
        let proxy = match fuchsia_component::client::connect_to_protocol::<fsetui::IntlMarker>() {
            Ok(proxy) => proxy,
            Err(e) => {
                log::warn!("G8a: no fuchsia.settings.Intl ({e:#}); the profile is setui's own");
                return;
            }
        };
        match session(&state, &proxy, &mut wakes, &gauges, &mut ever).await {
            Ok(()) => return,
            Err(e) if !ever => {
                log::warn!(
                    "G8a: fuchsia.settings.Intl never answered ({e}); the profile is setui's own"
                );
                return;
            }
            Err(e) => log::warn!("G8a: setui's Intl failed ({e}); reconnecting"),
        }
        gauges.failures.add(1);
        let uptime = (fuchsia_async::MonotonicInstant::now() - started).into_millis() as u64;
        let delay = policy.on_exit(uptime).unwrap_or(30_000);
        fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(delay as i64))
            .await;
    }
}

/// One connection: learn setui's value, write the desired one, then follow
/// both setui's changes and the wakes until the channel fails.
async fn session(
    state: &Rc<RefCell<State>>,
    proxy: &fsetui::IntlProxy,
    wakes: &mut mpsc::Receiver<()>,
    gauges: &Gauges,
    ever: &mut bool,
) -> Result<(), fidl::Error> {
    let mut known = from_fidl(&proxy.watch().await?);
    *ever = true;
    gauges.record(&known, &machine(state));
    // A (re)connection is a wake: setui may hold anything, including a
    // value left by a power loss while someone else was logged in.
    let mut pending = true;
    let mut watch = proxy.watch().fuse();
    loop {
        if pending {
            pending = false;
            let desired = current(state);
            if known.as_ref() != Some(&desired) {
                match proxy.set(&to_fidl(&desired)).await? {
                    Ok(()) => {
                        log::info!(
                            "G8a: setui now {:?}, {:?}, {}",
                            desired.locales,
                            desired.hour_cycle,
                            desired.time_zone
                        );
                        gauges.writes.add(1);
                        known = Some(desired);
                    }
                    // Validation keeps this from happening; if setui still
                    // refuses, the next wake tries the latest value again.
                    Err(e) => log::warn!("G8a: setui refused {desired:?}: {e:?}"),
                }
            }
            // Every wake: the machine's value can change without setui's
            // (an admin's login language set to what setui already holds).
            gauges.record(&known, &machine(state));
        }
        futures::select! {
            settings = watch => {
                // Someone else's write (`ffx setui`) is not fought until
                // the next wake; Camellia's own comes back here as well.
                known = from_fidl(&settings?);
                gauges.record(&known, &machine(state));
                watch = proxy.watch().fuse();
            }
            wake = wakes.next() => match wake {
                Some(()) => pending = true,
                // The state is gone: the component is stopping.
                None => return Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidl_round_trip() {
        for hour_cycle in [HourCycle::Auto, HourCycle::H12, HourCycle::H23] {
            let d = Desired {
                locales: vec!["el".into(), "en-US".into()],
                hour_cycle,
                time_zone: "Europe/Athens".into(),
                fahrenheit: false,
            };
            assert_eq!(from_fidl(&to_fidl(&d)), Some(d));
        }
    }

    #[test]
    fn auto_is_sent_as_unknown() {
        let d = intl::desired(&intl::Section::default(), false);
        assert_eq!(to_fidl(&d).hour_cycle, Some(fsetui::HourCycle::Unknown));
    }

    #[test]
    fn an_hour_cycle_camellia_never_writes_is_a_difference() {
        let mut s = to_fidl(&intl::desired(&intl::Section::default(), false));
        s.hour_cycle = Some(fsetui::HourCycle::H24);
        assert_eq!(from_fidl(&s), None);
    }
}
