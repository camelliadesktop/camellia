// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `power-ctl` (F3): a simulated battery through battery_manager's
//! `fuchsia.power.battery.test.BatterySimulator`, for the scenarios and for
//! QA on machines without a battery. The simulator reaches `toolbox`
//! only, so it runs there:
//!
//! ```sh
//! ffx component explore toolbox -l namespace \
//!   --tools fuchsia-pkg://fuchsia.com/camellia_power_ctl -c "power-ctl battery 54 discharging 185"
//! ```
//!
//! - `power-ctl battery <percent> <charging|discharging|full> [minutes]`:
//!   simulate a battery (minutes: to full when charging, left otherwise).
//! - `power-ctl real`: stop simulating (the real battery, or none).
//! - `power-ctl get`: print what battery_manager reports.

use anyhow::{Context as _, Error, bail};
use fidl_fuchsia_power_battery as battery;
use fidl_fuchsia_power_battery_test as test;
use fuchsia_component::client::connect_to_protocol;
use std::time::Duration;

const USAGE: &str =
    "usage: power-ctl battery <percent> <charging|discharging|full> [minutes] | real | get";

/// A simulated battery, parsed from the command line.
#[derive(Debug, PartialEq)]
struct Simulated {
    percent: f32,
    charge: battery::ChargeStatus,
    source: battery::ChargeSource,
    remaining: Option<Duration>,
}

fn parse_battery(args: &[String]) -> Result<Simulated, Error> {
    let [percent, state, rest @ ..] = args else { bail!(USAGE) };
    let percent: f32 = percent.parse().context("percent")?;
    if !(0.0..=100.0).contains(&percent) {
        bail!("percent must be 0 to 100");
    }
    let (charge, source) = match state.as_str() {
        "charging" => (battery::ChargeStatus::Charging, battery::ChargeSource::AcAdapter),
        "discharging" => (battery::ChargeStatus::Discharging, battery::ChargeSource::None),
        "full" => (battery::ChargeStatus::Full, battery::ChargeSource::AcAdapter),
        other => bail!("unknown state `{other}`; {USAGE}"),
    };
    let remaining = match rest {
        [] => None,
        [m] => Some(Duration::from_secs(m.parse::<u64>().context("minutes")? * 60)),
        _ => bail!(USAGE),
    };
    Ok(Simulated { percent, charge, source, remaining })
}

fn simulate(sim: &test::BatterySimulatorProxy, s: &Simulated) -> Result<(), Error> {
    sim.disconnect_real_battery()?;
    sim.set_battery_status(battery::BatteryStatus::Ok)?;
    sim.set_battery_percentage(s.percent)?;
    sim.set_charge_status(s.charge)?;
    sim.set_charge_source(s.source)?;
    if let Some(d) = s.remaining {
        sim.set_time_remaining(d.as_nanos() as i64)?;
    }
    Ok(())
}

#[fuchsia::main]
async fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sim = connect_to_protocol::<test::BatterySimulatorMarker>()
        .context("fuchsia.power.battery.test.BatterySimulator (run in toolbox)")?;
    match args.first().map(String::as_str) {
        Some("battery") => {
            let s = parse_battery(&args[1..])?;
            simulate(&sim, &s)?;
            // One-way calls: a round trip so they have landed before exit.
            let _ = sim.get_battery_info().await?;
            println!("simulating {s:?}");
        }
        Some("real") => {
            sim.reconnect_real_battery()?;
            let _ = sim.is_simulating().await?;
            println!("not simulating");
        }
        Some("get") => println!("{:#?}", sim.get_battery_info().await?),
        _ => bail!(USAGE),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn a_battery_parses() {
        assert_eq!(
            parse_battery(&args("54 discharging 185")).unwrap(),
            Simulated {
                percent: 54.0,
                charge: battery::ChargeStatus::Discharging,
                source: battery::ChargeSource::None,
                remaining: Some(Duration::from_secs(185 * 60)),
            }
        );
        let c = parse_battery(&args("80 charging")).unwrap();
        assert_eq!(
            (c.charge, c.source, c.remaining),
            (battery::ChargeStatus::Charging, battery::ChargeSource::AcAdapter, None)
        );
        assert!(parse_battery(&args("101 full")).is_err());
        assert!(parse_battery(&args("50 sideways")).is_err());
        assert!(parse_battery(&args("50")).is_err());
    }
}
