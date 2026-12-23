// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.4: network throughput, from netstack3's per-device counters
//! (`core/network/netstack`: `root/Devices/<id>/Name`,
//! `.../Counters/Rx/TotalBytes`, `.../Counters/Tx/SentBytes`). The
//! interfaces' names and online state are the F4 watcher's
//! (`fuchsia.net.interfaces.State`); this is only the bytes.

use crate::property::{string_at, uint_at};
use diagnostics_hierarchy::DiagnosticsHierarchy;

/// The loopback device, never shown.
pub const LOOPBACK: &str = "lo";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterfaceCounters {
    /// netstack's device id (the node's name).
    pub id: u64,
    pub name: String,
    /// Counters since boot.
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

/// Every device but loopback, by id.
pub fn read_netstack(root: &DiagnosticsHierarchy) -> Vec<InterfaceCounters> {
    let mut out: Vec<InterfaceCounters> = root
        .get_child("Devices")
        .map(|d| d.children.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|dev| {
            let name = string_at(dev, &["Name"])?;
            if name == LOOPBACK {
                return None;
            }
            Some(InterfaceCounters {
                id: dev.name.parse().ok()?,
                name: name.to_string(),
                rx_bytes: uint_at(dev, &["Counters", "Rx", "TotalBytes"]).unwrap_or_default(),
                tx_bytes: uint_at(dev, &["Counters", "Tx", "SentBytes"]).unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by_key(|i| i.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use diagnostics_hierarchy::hierarchy;

    #[test]
    fn devices_but_loopback_with_their_counters() {
        // FEMU's tree, 2026-12-18, plus a device with no counters yet.
        let netstack = hierarchy! {
            root: {
                Devices: {
                    "2": {
                        Name: "ethp0004",
                        Counters: { Rx: { TotalBytes: 287_128u64 }, Tx: { SentBytes: 2_018_084u64 } },
                    },
                    "1": {
                        Name: "lo",
                        Counters: { Rx: { TotalBytes: 0u64 }, Tx: { SentBytes: 576u64 } },
                    },
                    "3": { Name: "wlan0" },
                    "x": { Name: "not-a-device-id" },
                },
            }
        };
        assert_eq!(
            read_netstack(&netstack),
            [
                InterfaceCounters {
                    id: 2,
                    name: "ethp0004".into(),
                    rx_bytes: 287_128,
                    tx_bytes: 2_018_084
                },
                InterfaceCounters { id: 3, name: "wlan0".into(), rx_bytes: 0, tx_bytes: 0 },
            ]
        );
        assert!(read_netstack(&hierarchy! { root: {} }).is_empty());
    }
}
