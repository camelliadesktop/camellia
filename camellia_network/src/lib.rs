// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F4: the machine's network, as the panel presents it
//! (documentation/f4_network_applet.md).
//!
//! Pure: the interfaces and the platform's reachability answer in, the
//! status, the primary interface, the icon and the popup's rows out. The
//! connections themselves are [`client`] (F4a) and [`wifi_client`] (F4b);
//! the Wi-Fi model is [`wifi`].

camellia_l10n::catalogue!();

pub mod client;
pub mod wifi;
pub mod wifi_client;

use camellia_l10n::fl;
use std::net::IpAddr;

/// What an interface is, as the panel shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Wired,
    Wireless,
    /// A virtual, bridge, PPP or other device: listed, never preferred.
    Other,
}

/// One interface the panel may show (loopback and blackhole never are; the
/// client drops them).
#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub id: u64,
    pub name: String,
    pub kind: Kind,
    /// Enabled and physically up.
    pub online: bool,
    /// A default route (IPv4 or IPv6) goes through it.
    pub default_route: bool,
    /// Assigned addresses, with their prefix lengths.
    pub addresses: Vec<(IpAddr, u8)>,
}

/// The machine's connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// A link, and the platform says the internet is reachable.
    Online,
    /// A link, but no internet (or no answer from the platform yet).
    Limited,
    /// No interface is up.
    Offline,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Online => "online",
            Status::Limited => "limited",
            Status::Offline => "offline",
        }
    }

    /// The popup's "Internet" line.
    pub fn label(self) -> String {
        match self {
            Status::Online => fl!("status-online"),
            Status::Limited => fl!("status-limited"),
            Status::Offline => fl!("status-offline"),
        }
    }
}

/// The status from the interfaces and the latest reachability answer
/// (`None`: none yet). See f4 §3.1's table.
pub fn status(interfaces: &[Interface], internet: Option<bool>) -> Status {
    if !interfaces.iter().any(|i| i.online) {
        Status::Offline
    } else if internet == Some(true) {
        Status::Online
    } else {
        Status::Limited
    }
}

/// The interfaces in the order the popup lists them, the first being the
/// primary: online with a default route, then online, then the rest; wired
/// before wireless before others; then by id.
pub fn ordered(interfaces: &[Interface]) -> Vec<&Interface> {
    let mut v: Vec<&Interface> = interfaces.iter().collect();
    v.sort_by_key(|i| (!(i.online && i.default_route), !i.online, i.kind, i.id));
    v
}

/// The interface the icon shows; `None` when there is none.
pub fn primary(interfaces: &[Interface]) -> Option<&Interface> {
    ordered(interfaces).into_iter().next()
}

/// The panel's icon for the primary interface's kind and the status. A
/// wireless signal level (F4b) replaces the online / limited glyph's
/// generic one when known.
pub fn icon(primary: Option<Kind>, status: Status, signal: Option<wifi::Signal>) -> &'static str {
    match (primary, status) {
        (None, _) => "network-disconnected-symbolic",
        (Some(Kind::Wireless), Status::Offline) => "network-wireless-disconnected-symbolic",
        (Some(Kind::Wireless), Status::Limited) => "network-wireless-no-route-symbolic",
        (Some(Kind::Wireless), Status::Online) => match signal {
            Some(s) => s.icon(),
            None => "network-wireless-connected-symbolic",
        },
        (Some(_), Status::Offline) => "network-wired-disconnected-symbolic",
        (Some(_), Status::Limited) => "network-wired-no-route-symbolic",
        (Some(_), Status::Online) => "network-wired-symbolic",
    }
}

/// The icon beside an interface's row in the popup.
pub fn row_icon(interface: &Interface) -> &'static str {
    match (interface.kind, interface.online) {
        (Kind::Wireless, true) => "network-wireless-connected-symbolic",
        (Kind::Wireless, false) => "network-wireless-disconnected-symbolic",
        (_, true) => "network-wired-symbolic",
        (_, false) => "network-wired-disconnected-symbolic",
    }
}

/// "Wired, connected" -- the row's description.
pub fn describe(interface: &Interface) -> String {
    match (interface.kind, interface.online) {
        (Kind::Wired, true) => fl!("wired-connected"),
        (Kind::Wired, false) => fl!("wired-disconnected"),
        (Kind::Wireless, true) => fl!("wifi-connected"),
        (Kind::Wireless, false) => fl!("wifi-disconnected"),
        (Kind::Other, true) => fl!("virtual-connected"),
        (Kind::Other, false) => fl!("virtual-disconnected"),
    }
}

/// One address line: the text, and whether it is dimmed (link-local).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressLine {
    pub text: String,
    pub dim: bool,
}

fn is_link_local(addr: &IpAddr) -> bool {
    match addr {
        IpAddr::V4(a) => a.is_link_local(),
        IpAddr::V6(a) => (a.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// An interface's addresses as the popup lists them: IPv4, then IPv6, then
/// link-local ones dimmed; without prefix lengths.
pub fn address_lines(interface: &Interface) -> Vec<AddressLine> {
    let mut v: Vec<&(IpAddr, u8)> = interface.addresses.iter().collect();
    v.sort_by_key(|(a, _)| (is_link_local(a), a.is_ipv6(), *a));
    v.into_iter().map(|(a, _)| AddressLine { text: a.to_string(), dim: is_link_local(a) }).collect()
}

/// Whether a Wi-Fi client interface exists: the popup's Wi-Fi section (F4b)
/// shows only then.
pub fn has_wifi(interfaces: &[Interface]) -> bool {
    interfaces.iter().any(|i| i.kind == Kind::Wireless)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(id: u64, kind: Kind, online: bool, default_route: bool) -> Interface {
        Interface { id, name: format!("if{id}"), kind, online, default_route, addresses: vec![] }
    }

    #[test]
    fn the_status_table() {
        let up = [iface(1, Kind::Wired, true, true)];
        let down = [iface(1, Kind::Wired, false, false)];
        assert_eq!(status(&[], Some(true)), Status::Offline, "no interface");
        assert_eq!(
            status(&down, Some(true)),
            Status::Offline,
            "no link, whatever reachability says"
        );
        assert_eq!(status(&up, Some(true)), Status::Online);
        assert_eq!(status(&up, Some(false)), Status::Limited);
        assert_eq!(status(&up, None), Status::Limited, "no answer yet");
    }

    #[test]
    fn the_primary_is_up_with_a_route_wired_first() {
        let v = [
            iface(1, Kind::Wireless, true, true),
            iface(2, Kind::Wired, true, true),
            iface(3, Kind::Wired, true, false),
            iface(4, Kind::Wired, false, false),
        ];
        assert_eq!(primary(&v).unwrap().id, 2, "wired before wireless, both routed");
        assert_eq!(ordered(&v).iter().map(|i| i.id).collect::<Vec<_>>(), [2, 1, 3, 4]);
        let unplugged =
            [iface(7, Kind::Wireless, false, false), iface(5, Kind::Wired, false, false)];
        assert_eq!(
            primary(&unplugged).unwrap().id,
            5,
            "nothing up: still a wired icon, disconnected"
        );
        assert!(primary(&[]).is_none());
        let routed_wifi =
            [iface(1, Kind::Wired, true, false), iface(2, Kind::Wireless, true, true)];
        assert_eq!(primary(&routed_wifi).unwrap().id, 2, "the route decides before the kind");
    }

    #[test]
    fn icons_by_kind_and_status() {
        assert_eq!(icon(None, Status::Offline, None), "network-disconnected-symbolic");
        assert_eq!(icon(Some(Kind::Wired), Status::Online, None), "network-wired-symbolic");
        assert_eq!(
            icon(Some(Kind::Wired), Status::Limited, None),
            "network-wired-no-route-symbolic"
        );
        assert_eq!(
            icon(Some(Kind::Other), Status::Offline, None),
            "network-wired-disconnected-symbolic"
        );
        assert_eq!(
            icon(Some(Kind::Wireless), Status::Online, None),
            "network-wireless-connected-symbolic"
        );
        assert_eq!(
            icon(Some(Kind::Wireless), Status::Online, Some(wifi::Signal::Good)),
            "network-wireless-signal-good-symbolic"
        );
        assert_eq!(
            icon(Some(Kind::Wireless), Status::Limited, Some(wifi::Signal::Good)),
            "network-wireless-no-route-symbolic"
        );
    }

    #[test]
    fn addresses_ipv4_first_link_local_last_and_dimmed() {
        let mut i = iface(1, Kind::Wired, true, true);
        i.addresses = vec![
            ("fe80::1".parse().unwrap(), 64),
            ("fec0::5054:ff:fe12:3456".parse().unwrap(), 64),
            ("10.0.2.15".parse().unwrap(), 24),
        ];
        let lines = address_lines(&i);
        assert_eq!(
            lines,
            [
                AddressLine { text: "10.0.2.15".into(), dim: false },
                AddressLine { text: "fec0::5054:ff:fe12:3456".into(), dim: false },
                AddressLine { text: "fe80::1".into(), dim: true },
            ]
        );
        assert_eq!(describe(&i), "Wired, connected");
        assert_eq!(describe(&iface(2, Kind::Wireless, false, false)), "Wi-Fi, disconnected");
    }

    #[test]
    fn wifi_shows_only_with_a_wireless_interface() {
        assert!(!has_wifi(&[iface(1, Kind::Wired, true, true)]));
        assert!(has_wifi(&[
            iface(1, Kind::Wired, true, true),
            iface(2, Kind::Wireless, false, false)
        ]));
    }
}
