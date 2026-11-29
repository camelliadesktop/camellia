// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F4a: the read-only connections -- netstack's interfaces and the
//! platform's reachability check. Plain futures; a libcosmic app runs them on
//! the runtime's worker (`winit_fuchsia_runtime::shell::run_on_worker`).

use crate::{Interface, Kind};
use fidl_fuchsia_net as fnet;
use fidl_fuchsia_net_interfaces as fnet_interfaces;
use fidl_fuchsia_net_interfaces_ext as ext;
use fidl_fuchsia_net_reachability as freach;
use fuchsia_component::client::connect_to_protocol;
use futures::TryStreamExt;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

type Map = HashMap<u64, ext::PropertiesAndState<(), ext::DefaultInterest>>;

/// Netstack's interfaces, as a whole list: once the existing ones are known
/// (`Idle`), then after every change; until `on_change` returns `false`.
/// Reconnects with backoff if netstack restarts.
pub async fn watch_interfaces(mut on_change: impl FnMut(Vec<Interface>) -> bool) {
    let mut backoff = std::time::Duration::from_millis(500);
    let mut connected_once = false;
    loop {
        let state = match connect_to_protocol::<fnet_interfaces::StateMarker>() {
            Ok(s) => s,
            Err(e) if !connected_once => {
                return log::warn!("F4: no fuchsia.net.interfaces.State ({e:?})");
            }
            Err(e) => {
                log::warn!("F4: interfaces State reconnect failed ({e:?}); retrying");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        let stream = match ext::event_stream_from_state::<ext::DefaultInterest>(
            &state,
            Default::default(),
        ) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("F4: no interfaces watcher ({e:?}); retrying");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        futures::pin_mut!(stream);
        let mut map = Map::new();
        let mut idle = false;
        loop {
            let event = match stream.try_next().await {
                Ok(Some(e)) => {
                    connected_once = true;
                    backoff = std::time::Duration::from_millis(500);
                    e
                }
                Ok(None) => {
                    log::warn!("F4: the interfaces watcher ended; reconnecting");
                    break;
                }
                Err(e) => {
                    if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                        return log::warn!("F4: interfaces State not routed ({e:?})");
                    }
                    log::warn!("F4: the interfaces watcher failed ({e:?}); reconnecting");
                    break;
                }
            };
            let is_idle = matches!(event.inner(), fnet_interfaces::Event::Idle(_));
            if let Err(e) = ext::Update::update(&mut map, event) {
                log::warn!("F4: an inconsistent interfaces event ({e:?}); reconnecting");
                break;
            }
            idle |= is_idle;
            if idle && !on_change(interfaces(&map)) {
                return;
            }
        }
        fuchsia_async::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}

fn interfaces(map: &Map) -> Vec<Interface> {
    map.values().filter_map(|p| interface(&p.properties)).collect()
}

/// One of netstack's interfaces, as the panel shows it; `None` for loopback
/// and blackhole, which it never does.
fn interface(p: &ext::Properties<ext::DefaultInterest>) -> Option<Interface> {
    let kind = match p.port_class {
        ext::PortClass::Loopback | ext::PortClass::Blackhole => return None,
        ext::PortClass::Ethernet => Kind::Wired,
        ext::PortClass::WlanClient => Kind::Wireless,
        _ => Kind::Other,
    };
    Some(Interface {
        id: p.id.get(),
        name: p.name.clone(),
        kind,
        online: p.online,
        default_route: p.has_default_ipv4_route || p.has_default_ipv6_route,
        addresses: p.addresses.iter().map(|a| (ip(&a.addr.addr), a.addr.prefix_len)).collect(),
    })
}

fn ip(addr: &fnet::IpAddress) -> IpAddr {
    match addr {
        fnet::IpAddress::Ipv4(a) => IpAddr::V4(Ipv4Addr::from(a.addr)),
        fnet::IpAddress::Ipv6(a) => IpAddr::V6(Ipv6Addr::from(a.addr)),
    }
}

/// The platform's answer to "is the internet reachable?", each time it
/// changes, until `on_change` returns `false` or the monitor ends (logged).
///
/// Either of its two checks counts: `internet_available` is a ping, which a
/// network that blocks ICMP (and QEMU's user networking) never answers;
/// `http_active` is a fetch of a known 204 page, which a captive portal
/// answers otherwise. (f4 §9.)
pub async fn watch_reachability(mut on_change: impl FnMut(bool) -> bool) {
    let mut backoff = std::time::Duration::from_millis(500);
    let mut connected_once = false;
    loop {
        let monitor = match connect_to_protocol::<freach::MonitorMarker>() {
            Ok(m) => m,
            Err(e) if !connected_once => {
                return log::warn!("F4: no fuchsia.net.reachability.Monitor ({e:?})");
            }
            Err(e) => {
                log::warn!("F4: reachability Monitor reconnect failed ({e:?}); retrying");
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                continue;
            }
        };
        loop {
            match monitor.watch().await {
                Ok(snapshot) => {
                    connected_once = true;
                    backoff = std::time::Duration::from_millis(500);
                    let reachable = snapshot.internet_available.unwrap_or(false)
                        || snapshot.http_active.unwrap_or(false);
                    if !on_change(reachable) {
                        return;
                    }
                }
                Err(e) => {
                    if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                        return log::warn!("F4: reachability Monitor not routed ({e:?})");
                    }
                    log::warn!("F4: the reachability monitor ended ({e:?}); reconnecting");
                    break;
                }
            }
        }
        fuchsia_async::Timer::new(backoff).await;
        backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
    }
}
