// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The ArchiveAccessor selectors for exactly what [`crate::graphics`],
//! [`crate::disk`] and [`crate::network`] read: one snapshot request per
//! interval names every property, so archivist copies nothing else (§4.3).

use selectors::sanitize_moniker_for_selectors;

/// Fxfs, for the Disk card.
pub const FXFS_MONIKER: &str = "bootstrap/fshost/fxfs";

/// netstack3, for the Network card.
pub const NETSTACK_MONIKER: &str = "core/network/netstack";

pub const SYSMEM_MONIKER: &str = "bootstrap/sysmem";

/// Fxfs's usage, volumes and store counters.
pub fn fxfs() -> Vec<String> {
    let m = sanitize_moniker_for_selectors(FXFS_MONIKER);
    vec![
        format!("{m}:root/fs.usage:total_bytes"),
        format!("{m}:root/fs.usage:used_bytes"),
        format!("{m}:root/fs.volumes/*:used_bytes"),
        format!("{m}:root/stores/*:device_read_ops"),
        format!("{m}:root/stores/*:device_write_ops"),
    ]
}

/// netstack's device names and byte counters.
pub fn netstack() -> Vec<String> {
    let m = sanitize_moniker_for_selectors(NETSTACK_MONIKER);
    vec![
        format!("{m}:root/Devices/*:Name"),
        format!("{m}:root/Devices/*/Counters/Rx:TotalBytes"),
        format!("{m}:root/Devices/*/Counters/Tx:SentBytes"),
    ]
}

/// sysmem's collections: each one's size and buffer count, and its
/// clients' process koids.
pub fn sysmem() -> Vec<String> {
    let m = SYSMEM_MONIKER;
    vec![
        format!("{m}:root/sysmem/collections/*:size_bytes"),
        format!("{m}:root/sysmem/collections/*:vmo_count"),
        format!("{m}:root/sysmem/collections/*/*:debug_id"),
    ]
}

/// One app's presents and renderer, added to `out` (the Apps page asks
/// for every running app in one request).
pub fn app(moniker: &str, out: &mut Vec<String>) {
    let m = sanitize_moniker_for_selectors(moniker.strip_prefix('/').unwrap_or(moniker));
    out.push(format!("{m}:root/windows/*/present_pipeline:presents_total"));
    out.push(format!("{m}:root/render:backend"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_selector_parses_and_escapes_the_collections() {
        let mut all = fxfs();
        all.extend(netstack());
        all.extend(sysmem());
        app(
            "/core/session-manager/session:session/user:session/\
             elements:org.camelliadesktop.CosmicHello",
            &mut all,
        );
        assert_eq!(all.len(), 13);
        for s in &all {
            selectors::parse_verbose(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        }
        assert_eq!(
            all[11],
            "core/session-manager/session\\:session/user\\:session/\
             elements\\:org.camelliadesktop.CosmicHello:root/windows/*/present_pipeline:presents_total"
        );
        assert_eq!(all[0], "bootstrap/fshost/fxfs:root/fs.usage:total_bytes");
    }
}
