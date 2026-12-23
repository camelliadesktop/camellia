// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! §4.1: the machine's memory, from the kernel's statistics
//! (`MemoryMonitor.GetSystemStatistics`, which carries
//! `fuchsia.kernel.MemoryStats`; `Stats.GetMemoryStats` is the same table).
//!
//! Every category the kernel reports is a disjoint subset of the total
//! (`zx_info_kmem_stats_t`), except reclaimable, which is part of the VMO
//! figure; the kernel warns they need not add up exactly, so nothing here
//! is derived by subtraction but `used`.

use fidl_fuchsia_kernel as fkernel;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryBreakdown {
    pub total: u64,
    /// Unallocated, for general use: free pages, loaned ones included
    /// (`free_bytes + free_loaned_bytes`).
    pub free: u64,
    /// `total - free`.
    pub used: u64,
    /// Committed to VMOs: what processes (apps, services, drivers) hold.
    pub vmo: u64,
    /// Of `vmo`, what the kernel can reclaim under pressure (pager-backed
    /// pages such as file contents).
    pub reclaimable: u64,
    /// The kernel's own: wired, heap, MMU tables, IPC, caches and slabs.
    pub kernel: u64,
    /// Compressed pages' storage (zram).
    pub compressed: u64,
    /// Non-free memory no other field accounts for.
    pub other: u64,
}

impl MemoryBreakdown {
    pub fn from_stats(stats: &fkernel::MemoryStats) -> Self {
        let n = |v: Option<u64>| v.unwrap_or(0);
        let total = n(stats.total_bytes);
        // Free loaned pages (lent from contiguous VMOs, sysmem's pools) are
        // free too, and not in `free_bytes`; nor in any field below.
        let free = n(stats.free_bytes).saturating_add(n(stats.free_loaned_bytes));
        Self {
            total,
            free,
            used: total.saturating_sub(free),
            vmo: n(stats.vmo_bytes),
            reclaimable: n(stats.vmo_reclaim_total_bytes),
            kernel: [
                stats.wired_bytes,
                stats.total_heap_bytes,
                stats.mmu_overhead_bytes,
                stats.ipc_bytes,
                stats.cache_bytes,
                stats.slab_bytes,
            ]
            .into_iter()
            .map(n)
            .fold(0u64, u64::saturating_add),
            compressed: n(stats.zram_bytes),
            other: n(stats.other_bytes),
        }
    }

    /// The used fraction, 0..=1, for the graph.
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.used as f64 / self.total as f64) as f32 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn the_kernel_is_its_own_categories_and_used_is_what_is_not_free() {
        let stats = fkernel::MemoryStats {
            total_bytes: Some(8190 * MIB),
            free_bytes: Some(7147 * MIB),
            wired_bytes: Some(40 * MIB),
            total_heap_bytes: Some(30 * MIB),
            free_heap_bytes: Some(10 * MIB),
            vmo_bytes: Some(904 * MIB),
            mmu_overhead_bytes: Some(20 * MIB),
            ipc_bytes: Some(MIB),
            cache_bytes: Some(2 * MIB),
            slab_bytes: Some(3 * MIB),
            zram_bytes: Some(4 * MIB),
            other_bytes: Some(5 * MIB),
            vmo_reclaim_total_bytes: Some(100 * MIB),
            ..Default::default()
        };
        let m = MemoryBreakdown::from_stats(&stats);
        assert_eq!(m.total, 8190 * MIB);
        assert_eq!(m.used, 1043 * MIB);
        assert_eq!(m.vmo, 904 * MIB);
        assert_eq!(m.reclaimable, 100 * MIB);
        // Free heap is inside the heap figure, never added again.
        assert_eq!(m.kernel, 96 * MIB);
        assert_eq!((m.compressed, m.other), (4 * MIB, 5 * MIB));
        assert!((m.used_fraction() - 1043.0 / 8190.0).abs() < 1e-6);
    }

    #[test]
    fn missing_fields_read_as_zero() {
        let m = MemoryBreakdown::from_stats(&fkernel::MemoryStats::default());
        assert_eq!(m, MemoryBreakdown::default());
        assert_eq!(m.used_fraction(), 0.0);
        // Free above total (a torn read) never underflows.
        let odd = fkernel::MemoryStats {
            total_bytes: Some(1),
            free_bytes: Some(2),
            ..Default::default()
        };
        assert_eq!(MemoryBreakdown::from_stats(&odd).used, 0);
    }

    #[test]
    fn free_loaned_pages_are_free_not_used() {
        let stats = fkernel::MemoryStats {
            total_bytes: Some(100 * MIB),
            free_bytes: Some(60 * MIB),
            free_loaned_bytes: Some(10 * MIB),
            ..Default::default()
        };
        let m = MemoryBreakdown::from_stats(&stats);
        assert_eq!((m.free, m.used), (70 * MIB, 30 * MIB));
    }
}
