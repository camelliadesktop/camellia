// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.4: the disk, from Fxfs's Inspect (`bootstrap/fshost/fxfs`):
//! `root/fs.usage/{total_bytes, used_bytes}`,
//! `root/fs.volumes/<volume>/used_bytes` and
//! `root/stores/<store>/{device_read_ops, device_write_ops}`.
//!
//! Every account's volume is in the one Fxfs, so the space free to the
//! logged-in user is the disk's (until per-volume limits, the quota task).

use crate::property::uint_at;
use camellia_session_client::VOLUME_PREFIX;
use diagnostics_hierarchy::DiagnosticsHierarchy;

/// Fxfs's volume of every package (deduplicated blobs).
pub const BLOB_VOLUME: &str = "blob";
/// Fxfs's system data volume (components' `/data`, the machine settings).
pub const DATA_VOLUME: &str = "data";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskReading {
    pub total: u64,
    pub used: u64,
    /// `(volume, used bytes)`, as Fxfs lists them.
    pub volumes: Vec<(String, u64)>,
    /// Summed over the stores; counters (operations, not bytes).
    pub read_ops: u64,
    pub write_ops: u64,
}

/// Fxfs's reading, from its tree's `root`; `None` without `fs.usage`.
pub fn read_fxfs(root: &DiagnosticsHierarchy) -> Option<DiskReading> {
    let total = uint_at(root, &["fs.usage", "total_bytes"])?;
    let used = uint_at(root, &["fs.usage", "used_bytes"])?;
    let volumes = root
        .get_child("fs.volumes")
        .map(|v| {
            v.children
                .iter()
                .map(|vol| (vol.name.clone(), uint_at(vol, &["used_bytes"]).unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();
    let (mut read_ops, mut write_ops) = (0, 0);
    for store in root.get_child("stores").map(|s| s.children.as_slice()).unwrap_or_default() {
        read_ops =
            u64::saturating_add(read_ops, uint_at(store, &["device_read_ops"]).unwrap_or_default());
        write_ops = u64::saturating_add(
            write_ops,
            uint_at(store, &["device_write_ops"]).unwrap_or_default(),
        );
    }
    Some(DiskReading { total, used, volumes, read_ops, write_ops })
}

/// The Disk card (§4.4): free of total, and who holds the used part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskBreakdown {
    pub total: u64,
    pub free: u64,
    /// Every package: the image's and the installed apps' (`blob`).
    pub apps_and_system: u64,
    /// The system's own data (`data`).
    pub system_data: u64,
    /// The logged-in account's volume: `None` with nobody logged in, or
    /// before its volume shows in Fxfs's tree.
    pub you: Option<u64>,
    /// Every other account's volume, summed: never listed by name.
    pub other_accounts: u64,
    /// How many volumes `other_accounts` sums.
    pub other_account_count: usize,
    /// What the volumes do not account for (the filesystem's own metadata,
    /// its unencrypted store).
    pub other: u64,
}

/// `own_volume` is the logged-in account's volume name
/// (`camellia_session_client::volume_name`), `None` with nobody logged in.
pub fn breakdown(reading: &DiskReading, own_volume: Option<&str>) -> DiskBreakdown {
    let mut out = DiskBreakdown {
        total: reading.total,
        free: reading.total.saturating_sub(reading.used),
        ..Default::default()
    };
    let mut named = 0u64;
    for (name, used) in &reading.volumes {
        let slot = match name.as_str() {
            BLOB_VOLUME => &mut out.apps_and_system,
            DATA_VOLUME => &mut out.system_data,
            n if Some(n) == own_volume => out.you.get_or_insert(0),
            n if n.starts_with(VOLUME_PREFIX) => {
                out.other_account_count += 1;
                &mut out.other_accounts
            }
            _ => continue,
        };
        *slot = slot.saturating_add(*used);
        named = named.saturating_add(*used);
    }
    out.other = reading.used.saturating_sub(named);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use diagnostics_hierarchy::hierarchy;

    const ME: &str = "camellia-user-0df5a801d1bcb09c2d23165f5c9c3280";

    /// FEMU's tree, 2026-12-18, with a second account added.
    fn femu() -> DiagnosticsHierarchy {
        hierarchy! {
            root: {
                "fs.usage": {
                    total_bytes: 10_737_418_240u64,
                    total_nodes: 0u64,
                    used_bytes: 664_178_740u64,
                    used_nodes: 0u64,
                },
                "fs.volumes": {
                    blob: { used_bytes: 660_451_328u64 },
                    "camellia-user-0df5a801d1bcb09c2d23165f5c9c3280": { used_bytes: 4_096u64 },
                    "camellia-user-ffff": { used_bytes: 8_192u64 },
                    data: { used_bytes: 548_864u64 },
                },
                stores: {
                    __root: { device_read_ops: 11u64, device_write_ops: 3u64 },
                    blob: { device_read_ops: 2_925u64, device_write_ops: 1u64 },
                    data: { device_read_ops: 0u64, device_write_ops: 252u64 },
                },
            }
        }
    }

    #[test]
    fn fxfs_is_read_whole() {
        let r = read_fxfs(&femu()).unwrap();
        assert_eq!((r.total, r.used), (10_737_418_240, 664_178_740));
        assert_eq!(r.volumes.len(), 4);
        assert!(r.volumes.contains(&(ME.to_string(), 4_096)));
        assert_eq!((r.read_ops, r.write_ops), (2_936, 256));
        assert_eq!(read_fxfs(&hierarchy! { root: { stores: {} } }), None);
    }

    #[test]
    fn the_used_space_is_split_by_whose_it_is() {
        let r = read_fxfs(&femu()).unwrap();
        let b = breakdown(&r, Some(ME));
        assert_eq!(b.total, 10_737_418_240);
        assert_eq!(b.free, 10_737_418_240 - 664_178_740);
        assert_eq!(b.apps_and_system, 660_451_328);
        assert_eq!(b.system_data, 548_864);
        assert_eq!(b.you, Some(4_096));
        assert_eq!(b.other_account_count, 1);
        assert_eq!(b.other_accounts, 8_192);
        assert_eq!(b.other, 664_178_740 - 660_451_328 - 548_864 - 4_096 - 8_192);
        // Nobody logged in: every account is another's.
        let nobody = breakdown(&r, None);
        assert_eq!((nobody.you, nobody.other_accounts), (None, 12_288));
        assert_eq!(nobody.other_account_count, 2);
    }

    #[test]
    fn an_odd_reading_never_underflows() {
        let r = DiskReading {
            total: 10,
            used: 20,
            volumes: vec![("blob".into(), 30), ("unknown".into(), 5)],
            ..Default::default()
        };
        let b = breakdown(&r, None);
        assert_eq!((b.free, b.other, b.apps_and_system), (0, 0, 30));
    }
}
