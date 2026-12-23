// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F4b: the Wi-Fi section's model (f4 §4). Pure: scan results, saved
//! networks and the client state in; the rows, the toggle and what a click
//! asks for out. Its own types, so it is tested without FIDL;
//! [`crate::wifi_client`] converts.

use camellia_l10n::fl;

/// A network's security, as wlancfg names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Security {
    None,
    Wep,
    Wpa,
    Wpa2,
    Wpa3,
}

impl Security {
    pub fn secured(self) -> bool {
        self != Security::None
    }
}

/// A network: its SSID and security, wlancfg's identity for it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetworkId {
    pub ssid: Vec<u8>,
    pub security: Security,
}

impl NetworkId {
    /// The SSID as text (lossy: an SSID is bytes).
    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.ssid).into_owned()
    }
}

/// One scan result: a network and its access points' signal strengths.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub id: NetworkId,
    /// One RSSI (dBm) per access point heard.
    pub rssi: Vec<i8>,
    /// wlancfg can join it (not a deprecated or unsupported security).
    pub supported: bool,
}

/// A network's connection, from wlancfg's client state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connected,
    Connecting,
    Disconnected,
    Failed,
}

/// wlancfg's client state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClientState {
    /// Client connections on (the toggle); `None` until wlancfg says.
    pub enabled: Option<bool>,
    pub networks: Vec<(NetworkId, Connection)>,
}

impl ClientState {
    pub fn connection(&self, id: &NetworkId) -> Option<Connection> {
        self.networks.iter().find(|(n, _)| n == id).map(|(_, c)| *c)
    }

    /// The network connected now, if any.
    pub fn connected(&self) -> Option<&NetworkId> {
        self.networks.iter().find(|(_, c)| *c == Connection::Connected).map(|(n, _)| n)
    }
}

/// A signal level, from an access point's RSSI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Signal {
    None,
    Weak,
    Ok,
    Good,
    Excellent,
}

impl Signal {
    /// The usual thresholds (dBm): -55 excellent, -67 good, -75 ok, -85 weak.
    pub fn of(rssi: i8) -> Signal {
        match rssi {
            r if r >= -55 => Signal::Excellent,
            r if r >= -67 => Signal::Good,
            r if r >= -75 => Signal::Ok,
            r if r >= -85 => Signal::Weak,
            _ => Signal::None,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Signal::None => "network-wireless-signal-none-symbolic",
            Signal::Weak => "network-wireless-signal-weak-symbolic",
            Signal::Ok => "network-wireless-signal-ok-symbolic",
            Signal::Good => "network-wireless-signal-good-symbolic",
            Signal::Excellent => "network-wireless-signal-excellent-symbolic",
        }
    }
}

/// What a row shows on its right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Connected,
    Connecting,
    /// Saved, not connected: a click connects.
    Saved,
    /// Neither: a click connects (open) or asks for a password (secured).
    Available,
    /// wlancfg cannot join it.
    Unsupported,
}

/// One row of the section.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: NetworkId,
    pub signal: Signal,
    pub state: RowState,
}

impl Row {
    pub fn label(&self) -> String {
        match self.state {
            RowState::Connected => fl!("network-connected"),
            RowState::Connecting => fl!("network-connecting"),
            RowState::Saved => fl!("network-saved"),
            RowState::Available if self.id.security.secured() => fl!("network-password"),
            RowState::Available => fl!("network-connect"),
            RowState::Unsupported => fl!("network-unsupported"),
        }
    }
}

/// The rows: one per named network (hidden SSIDs skipped; its strongest
/// access point's signal), ordered connected / connecting, saved, then by
/// signal, then by name.
pub fn rows(seen: &[Seen], saved: &[NetworkId], state: &ClientState) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for s in seen.iter().filter(|s| !s.id.ssid.is_empty()) {
        let best = s.rssi.iter().copied().max().map(Signal::of).unwrap_or(Signal::None);
        if let Some(row) = rows.iter_mut().find(|r| r.id == s.id) {
            row.signal = row.signal.max(best);
            continue;
        }
        let row_state = match state.connection(&s.id) {
            Some(Connection::Connected) => RowState::Connected,
            Some(Connection::Connecting) => RowState::Connecting,
            _ if !s.supported => RowState::Unsupported,
            _ if saved.contains(&s.id) => RowState::Saved,
            _ => RowState::Available,
        };
        rows.push(Row { id: s.id.clone(), signal: best, state: row_state });
    }
    let rank = |r: &Row| match r.state {
        RowState::Connected | RowState::Connecting => 0,
        RowState::Saved => 1,
        RowState::Available => 2,
        RowState::Unsupported => 3,
    };
    rows.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then(b.signal.cmp(&a.signal))
            .then_with(|| a.id.name().cmp(&b.id.name()))
    });
    rows
}

/// What a click on a row asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    /// `ClientController.Connect`: open or saved.
    Connect(NetworkId),
    /// A secured network not saved: the password dialog (f4 §4.3).
    AskPassword(NetworkId),
    /// Connected, connecting or unsupported: nothing.
    Nothing,
}

pub fn click(row: &Row) -> Click {
    match row.state {
        RowState::Saved => Click::Connect(row.id.clone()),
        RowState::Available if row.id.security.secured() => Click::AskPassword(row.id.clone()),
        RowState::Available => Click::Connect(row.id.clone()),
        RowState::Connected | RowState::Connecting | RowState::Unsupported => Click::Nothing,
    }
}

/// The connected network's signal, from the latest scan: the panel icon's
/// level (none until a scan has heard it).
pub fn connected_signal(seen: &[Seen], state: &ClientState) -> Option<Signal> {
    let id = state.connected()?;
    seen.iter().filter(|s| &s.id == id).flat_map(|s| s.rssi.iter().copied()).max().map(Signal::of)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(ssid: &str, security: Security) -> NetworkId {
        NetworkId { ssid: ssid.as_bytes().to_vec(), security }
    }

    fn seen(ssid: &str, security: Security, rssi: &[i8]) -> Seen {
        Seen { id: id(ssid, security), rssi: rssi.to_vec(), supported: true }
    }

    #[test]
    fn signal_levels() {
        assert_eq!(Signal::of(-40), Signal::Excellent);
        assert_eq!(Signal::of(-55), Signal::Excellent);
        assert_eq!(Signal::of(-60), Signal::Good);
        assert_eq!(Signal::of(-70), Signal::Ok);
        assert_eq!(Signal::of(-80), Signal::Weak);
        assert_eq!(Signal::of(-90), Signal::None);
    }

    #[test]
    fn rows_dedupe_skip_hidden_and_sort() {
        let home = id("Home", Security::Wpa2);
        let state = ClientState {
            enabled: Some(true),
            networks: vec![(home.clone(), Connection::Connected)],
        };
        let saved = vec![id("Office", Security::Wpa3)];
        let scan = [
            seen("Cafe", Security::None, &[-50]),
            seen("Home", Security::Wpa2, &[-80, -60]),
            seen("Office", Security::Wpa3, &[-82]),
            seen("", Security::Wpa2, &[-30]),
            seen("Cafe", Security::None, &[-45]),
            seen("Neighbour", Security::Wpa2, &[-70]),
        ];
        let r = rows(&scan, &saved, &state);
        let names: Vec<String> = r.iter().map(|r| r.id.name()).collect();
        assert_eq!(
            names,
            ["Home", "Office", "Cafe", "Neighbour"],
            "connected, saved, then by signal"
        );
        assert_eq!(r[0].signal, Signal::Good, "the strongest access point");
        assert_eq!(r[2].signal, Signal::Excellent, "a repeated SSID keeps its best");
        assert_eq!(r[0].label(), "Connected");
        assert_eq!(r[1].label(), "Saved");
        assert_eq!(r[2].label(), "Connect");
        assert_eq!(r[3].label(), "Password needed");
    }

    #[test]
    fn a_click_connects_asks_or_does_nothing() {
        let row =
            |ssid, security, state| Row { id: id(ssid, security), signal: Signal::Good, state };
        assert_eq!(
            click(&row("A", Security::None, RowState::Available)),
            Click::Connect(id("A", Security::None))
        );
        assert_eq!(
            click(&row("B", Security::Wpa2, RowState::Available)),
            Click::AskPassword(id("B", Security::Wpa2))
        );
        assert_eq!(
            click(&row("C", Security::Wpa2, RowState::Saved)),
            Click::Connect(id("C", Security::Wpa2))
        );
        assert_eq!(click(&row("D", Security::Wpa2, RowState::Connected)), Click::Nothing);
        assert_eq!(click(&row("E", Security::Wep, RowState::Unsupported)), Click::Nothing);
    }

    #[test]
    fn an_unsupported_network_is_listed_last_and_inert() {
        let mut wep = seen("Old", Security::Wep, &[-40]);
        wep.supported = false;
        let r = rows(&[wep, seen("New", Security::Wpa2, &[-80])], &[], &ClientState::default());
        assert_eq!(r[1].state, RowState::Unsupported);
        assert_eq!(r[1].label(), "Not supported");
    }

    #[test]
    fn the_connected_signal_comes_from_the_scan() {
        let home = id("Home", Security::Wpa2);
        let state =
            ClientState { enabled: Some(true), networks: vec![(home, Connection::Connected)] };
        assert_eq!(
            connected_signal(&[seen("Home", Security::Wpa2, &[-60, -50])], &state),
            Some(Signal::Excellent)
        );
        assert_eq!(connected_signal(&[], &state), None, "not heard yet");
        assert_eq!(
            connected_signal(&[seen("Home", Security::Wpa2, &[-60])], &ClientState::default()),
            None
        );
    }
}
