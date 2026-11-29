// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F3: the power button (critical-services' `fuchsia.power.button.Monitor`).
//!
//! Its action is machine-wide and sticky: one value for every client,
//! `SHUTDOWN` by default, left as set when a client goes. The daemon takes
//! it ([`Button::take`]: `IGNORE`) so a press asks instead of powering off,
//! publishes each press (`Session.WatchPowerButton`), and puts `SHUTDOWN`
//! back on a clean stop ([`Button::release`]). If the daemon dies instead,
//! a long press -- which PC firmware turns into a forced power-off -- still
//! works. See //src/camellia/documentation/f3_power.md section 5.

use fidl_fuchsia_power_button as fpb;
use fuchsia_component::client::connect_to_protocol;
use futures::{Stream, StreamExt};

pub struct Button {
    monitor: fpb::MonitorProxy,
}

impl Button {
    /// Connect and set the action to `IGNORE`; `None` (logged) where the
    /// platform offers no button.
    pub async fn take() -> Option<Button> {
        let monitor = match connect_to_protocol::<fpb::MonitorMarker>() {
            Ok(m) => m,
            Err(e) => {
                log::info!(
                    "F3: no fuchsia.power.button.Monitor ({e:?}); the button does what the platform says"
                );
                return None;
            }
        };
        match monitor.set_action(fpb::Action::Ignore).await {
            Ok(()) => {
                log::info!("F3: the power button asks (its action is now IGNORE)");
                Some(Button { monitor })
            }
            Err(e) => {
                log::warn!(
                    "F3: Monitor.SetAction failed ({e:?}); the button does what the platform says"
                );
                None
            }
        }
    }

    /// A press, each time one comes; ends with the connection.
    pub fn presses(&self) -> impl Stream<Item = ()> + use<> {
        self.monitor.take_event_stream().filter_map(|event| {
            futures::future::ready(match event {
                Ok(fpb::MonitorEvent::OnButtonEvent { event: fpb::PowerButtonEvent::Press }) => {
                    Some(())
                }
                Ok(_) => None,
                Err(e) => {
                    log::warn!("F3: the power button's events failed ({e:?})");
                    None
                }
            })
        })
    }

    /// Put the platform's default back (`SHUTDOWN`), on a clean stop.
    pub async fn release(&self) {
        match self.monitor.set_action(fpb::Action::Shutdown).await {
            Ok(()) => log::info!("F3: the power button powers off again"),
            Err(e) => log::warn!("F3: could not restore the power button's action ({e:?})"),
        }
    }
}
