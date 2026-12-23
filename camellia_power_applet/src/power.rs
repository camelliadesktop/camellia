// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F3: what the applet shows, from battery_manager's `BatteryInfo` (f3 §4.1).
//! Pure.

use camellia_l10n::fl;
use fidl_fuchsia_power_battery as battery;
use std::time::Duration;

/// Where the machine's power comes from, as the panel shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Power {
    /// No battery: the machine runs, so it is on mains.
    Mains,
    Battery(Battery),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    /// 0 to 100.
    pub level: f32,
    pub charge: Charge,
    pub remaining: Remaining,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Charging,
    Discharging,
    /// Full, or plugged in and not charging.
    Full,
    NotCharging,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remaining {
    ToEmpty(Duration),
    ToFull(Duration),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    AcAdapter,
    Usb,
    Wireless,
    /// On battery.
    None,
    Unknown,
}

/// The applet's state from a `BatteryInfo`; `None` (no answer yet) is mains.
pub fn of(info: Option<&battery::BatteryInfo>) -> Power {
    let Some(info) = info else { return Power::Mains };
    let (Some(battery::BatteryStatus::Ok), Some(level)) = (info.status, info.level_percent) else {
        return Power::Mains;
    };
    let charge = match info.charge_status {
        Some(battery::ChargeStatus::Charging) => Charge::Charging,
        Some(battery::ChargeStatus::Discharging) => Charge::Discharging,
        Some(battery::ChargeStatus::Full) => Charge::Full,
        Some(battery::ChargeStatus::NotCharging) => Charge::NotCharging,
        _ => Charge::Unknown,
    };
    let source = match info.charge_source {
        Some(battery::ChargeSource::AcAdapter) => Source::AcAdapter,
        Some(battery::ChargeSource::Usb) => Source::Usb,
        Some(battery::ChargeSource::Wireless) => Source::Wireless,
        Some(battery::ChargeSource::None) => Source::None,
        _ => Source::Unknown,
    };
    let positive = |d: i64| (d > 0).then(|| Duration::from_nanos(d as u64));
    let remaining = match &info.time_remaining {
        Some(battery::TimeRemaining::BatteryLife(d)) => {
            positive(*d).map_or(Remaining::Unknown, Remaining::ToEmpty)
        }
        Some(battery::TimeRemaining::FullCharge(d)) => {
            positive(*d).map_or(Remaining::Unknown, Remaining::ToFull)
        }
        _ => Remaining::Unknown,
    };
    Power::Battery(Battery { level: level.clamp(0.0, 100.0), charge, remaining, source })
}

impl Battery {
    /// At or below 10%, and not charging: the glyph turns red.
    pub fn low(&self) -> bool {
        self.level <= 10.0 && self.charge != Charge::Charging
    }

    pub fn percent(&self) -> u32 {
        self.level.round() as u32
    }

    /// The popup's second line.
    pub fn state_line(&self) -> String {
        let time = match (self.charge, self.remaining) {
            (Charge::Full, _) => return fl!("fully-charged"),
            (Charge::Charging, Remaining::ToFull(d)) => {
                return fl!("charging-until-full", time = duration(d));
            }
            (Charge::Charging, _) => return fl!("charging"),
            (_, Remaining::ToEmpty(d)) => Some(duration(d)),
            _ => None,
        };
        match (self.charge, time) {
            (Charge::NotCharging, _) => fl!("plugged-in"),
            (_, Some(t)) => fl!("time-left", time = t),
            _ => fl!("on-battery"),
        }
    }

    /// The popup's third line.
    pub fn source_line(&self) -> String {
        match self.source {
            Source::AcAdapter => fl!("source-ac-adapter"),
            Source::Usb => fl!("source-usb"),
            Source::Wireless => fl!("source-wireless"),
            Source::None => fl!("source-battery"),
            Source::Unknown => String::new(),
        }
    }
}

/// "1 h 20 min", "45 min", "less than a minute".
pub fn duration(d: Duration) -> String {
    let minutes = d.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => fl!("under-a-minute"),
        (0, m) => fl!("minutes", minutes = m.to_string()),
        (h, m) => fl!("hours-minutes", hours = h.to_string(), minutes = format!("{m:02}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camellia_l10n::plain;

    fn info(
        level: f32,
        charge: battery::ChargeStatus,
        source: battery::ChargeSource,
    ) -> battery::BatteryInfo {
        battery::BatteryInfo {
            status: Some(battery::BatteryStatus::Ok),
            level_percent: Some(level),
            charge_status: Some(charge),
            charge_source: Some(source),
            ..Default::default()
        }
    }

    #[test]
    fn no_battery_is_mains() {
        assert_eq!(of(None), Power::Mains, "no answer yet");
        for status in [
            battery::BatteryStatus::NotPresent,
            battery::BatteryStatus::NotAvailable,
            battery::BatteryStatus::Unknown,
        ] {
            let i = battery::BatteryInfo {
                status: Some(status),
                level_percent: Some(50.0),
                ..Default::default()
            };
            assert_eq!(of(Some(&i)), Power::Mains, "{status:?}");
        }
        let no_level =
            battery::BatteryInfo { status: Some(battery::BatteryStatus::Ok), ..Default::default() };
        assert_eq!(of(Some(&no_level)), Power::Mains);
    }

    #[test]
    fn a_battery_reads_its_level_charge_and_time() {
        let mut i = info(54.0, battery::ChargeStatus::Discharging, battery::ChargeSource::None);
        i.time_remaining = Some(battery::TimeRemaining::BatteryLife(
            Duration::from_secs(3 * 3600 + 5 * 60).as_nanos() as i64,
        ));
        let Power::Battery(b) = of(Some(&i)) else { panic!("a battery") };
        assert_eq!(b.percent(), 54);
        assert_eq!(plain(&b.state_line()), "3 h 05 min left");
        assert_eq!(b.source_line(), "Power source: battery");
        assert!(!b.low());

        let mut c = info(54.0, battery::ChargeStatus::Charging, battery::ChargeSource::AcAdapter);
        c.time_remaining = Some(battery::TimeRemaining::FullCharge(
            Duration::from_secs(80 * 60).as_nanos() as i64,
        ));
        let Power::Battery(b) = of(Some(&c)) else { panic!() };
        assert_eq!(plain(&b.state_line()), "Full in 1 h 20 min");
        assert_eq!(b.source_line(), "Power source: AC adapter");

        let Power::Battery(b) =
            of(Some(&info(100.0, battery::ChargeStatus::Full, battery::ChargeSource::AcAdapter)))
        else {
            panic!()
        };
        assert_eq!(plain(&b.state_line()), "Fully charged");
    }

    #[test]
    fn low_is_ten_percent_and_not_while_charging() {
        let Power::Battery(b) =
            of(Some(&info(9.6, battery::ChargeStatus::Discharging, battery::ChargeSource::None)))
        else {
            panic!()
        };
        assert!(b.low());
        let Power::Battery(b) =
            of(Some(&info(5.0, battery::ChargeStatus::Charging, battery::ChargeSource::Usb)))
        else {
            panic!()
        };
        assert!(!b.low(), "charging is never shown as low");
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(plain(&duration(Duration::from_secs(30))), "less than a minute");
        assert_eq!(plain(&duration(Duration::from_secs(45 * 60))), "45 min");
        assert_eq!(plain(&duration(Duration::from_secs(2 * 3600))), "2 h 00 min");
    }

    #[test]
    fn an_unknown_time_says_what_it_can() {
        let Power::Battery(b) =
            of(Some(&info(40.0, battery::ChargeStatus::Discharging, battery::ChargeSource::None)))
        else {
            panic!()
        };
        assert_eq!(plain(&b.state_line()), "On battery");
        let Power::Battery(b) = of(Some(&info(
            80.0,
            battery::ChargeStatus::NotCharging,
            battery::ChargeSource::AcAdapter,
        ))) else {
            panic!()
        };
        assert_eq!(plain(&b.state_line()), "Plugged in, not charging");
    }
}
