// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B14 -- who keeps a CPU-written sysmem buffer coherent, and the one call
//! that does it when it is us.
//!
//! Every Camellia pixel producer writes into sysmem VMOs with the CPU and
//! hands them to Scenic, which samples them with the GPU. sysmem negotiates a
//! [`Domain`] per collection (`fuchsia.sysmem2.CoherencyDomain`):
//!
//! * `CPU` -- the consumer can read without cache maintenance by us. Nothing
//!   to do.
//! * `RAM` -- "producers must ensure that the produced data is entirely present
//!   in RAM, without any dirty CPU cache lines" (`constraints.fidl`). A CPU
//!   writer must **clean** the data cache over what it wrote, before the
//!   present that hands the buffer over.
//! * `INACCESSIBLE` -- no CPU access at all; impossible for a CPU writer.
//!
//! Our allocations accept both CPU and RAM (`fuchsia-framebuffer`'s
//! `FrameUsage::Cpu` constraints), so which one we get is sysmem's decision
//! against Scenic's constraints on the board -- recorded at allocation
//! ([`Domain::from_primitive`], logged and published in Inspect) because it is
//! the fact B14 turns on.
//!
//! **The clean runs only on ARM.** x86 devices snoop the CPU caches, so even a
//! RAM-domain buffer is coherent for them without maintenance, and a cache
//! clean there (`clflush` per line) would be a real cost for nothing. The gate
//! is [`CLEAN_ON_THIS_ARCH`], a `cfg!` constant: on x64 the branch is folded
//! away at compile time and no instruction runs, while the ARM code is still
//! type-checked in every x64 build.
//!
//! Status: wired on every writer, **not yet verified on hardware** -- the
//! acceptance (the negotiated domain on VIM3, artifact-free rendering, and a
//! negative control with the clean disabled) waits for a VIM3 target. Design:
//! [documentation/b14_cache_coherency.md](../../documentation/b14_cache_coherency.md).

/// The negotiated [`Domain`] of an allocation, from a
/// `&fuchsia.sysmem2/SingleBufferSettings`. A macro so no writer needs a
/// direct `fuchsia.sysmem2` dependency just to name the type
/// (`fuchsia-framebuffer` already wraps it).
#[macro_export]
macro_rules! domain_of {
    ($settings:expr) => {
        $crate::Domain::from_primitive(
            $settings
                .buffer_settings
                .as_ref()
                .and_then(|b| b.coherency_domain)
                .map(|d| d.into_primitive()),
        )
    };
}

/// Whether this architecture's devices can read stale data from dirty CPU
/// cache lines, so that a RAM-domain buffer needs cleaning. A compile-time
/// constant so the whole clean path is dead code on x64.
pub const CLEAN_ON_THIS_ARCH: bool = cfg!(target_arch = "aarch64");

/// The negotiated coherency domain of a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    Cpu,
    Ram,
    Inaccessible,
    /// A value this build does not know (the FIDL enum is flexible), or none
    /// reported. Treated conservatively: cleaned where cleaning applies.
    Unknown(Option<u32>),
}

impl Domain {
    /// From `CoherencyDomain::into_primitive()` -- read that way so no writer
    /// needs a direct `fuchsia.sysmem2` dependency just to name the type.
    pub fn from_primitive(value: Option<u32>) -> Self {
        match value {
            Some(0) => Domain::Cpu,
            Some(1) => Domain::Ram,
            Some(2) => Domain::Inaccessible,
            other => Domain::Unknown(other),
        }
    }

    /// The name published in Inspect and the log.
    pub fn as_str(self) -> &'static str {
        match self {
            Domain::Cpu => "cpu",
            Domain::Ram => "ram",
            Domain::Inaccessible => "inaccessible",
            Domain::Unknown(_) => "unknown",
        }
    }
}

/// An architecture, for [`policy`]. A parameter rather than a `cfg` so every
/// row of the table is unit-tested on whichever architecture runs the tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    /// Devices snoop CPU caches (x86-64).
    Coherent,
    /// Devices may read RAM behind dirty cache lines (ARM).
    NonCoherent,
}

/// What a CPU writer must do after writing, before presenting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Clean,
}

/// The B14 policy table.
pub fn policy(domain: Domain, arch: Arch) -> Action {
    match (arch, domain) {
        (Arch::Coherent, _) => Action::Nothing,
        (Arch::NonCoherent, Domain::Cpu) => Action::Nothing,
        (Arch::NonCoherent, Domain::Ram) => Action::Clean,
        // A CPU writer cannot have an inaccessible buffer; the allocation
        // logs it as an error. There is nothing a clean could fix.
        (Arch::NonCoherent, Domain::Inaccessible) => Action::Nothing,
        // Unknown: cleaning is always safe, only slower.
        (Arch::NonCoherent, Domain::Unknown(_)) => Action::Clean,
    }
}

/// Whether a buffer in `domain` needs cleaning after CPU writes on the
/// architecture this was built for. `false` at compile time on x64.
#[inline]
pub fn needs_clean(domain: Domain) -> bool {
    CLEAN_ON_THIS_ARCH && policy(domain, Arch::NonCoherent) == Action::Clean
}

/// The byte range of rows `[y, y + rows)` in a buffer of `stride` bytes per
/// row and `height` rows, clamped to the buffer. `None` if empty.
pub fn row_range(stride: usize, height: u32, y: u32, rows: u32) -> Option<(u64, u64)> {
    let start = y.min(height) as u64;
    let end = (y.saturating_add(rows)).min(height) as u64;
    (end > start).then(|| (start * stride as u64, (end - start) * stride as u64))
}

/// One byte range covering every row any of `spans` (`(y, rows)` pairs)
/// touches: the smallest single clean that covers a frame's writes. One call
/// rather than one per span, because a cache clean is per line and the gaps
/// between a frame's damage rects are small next to a syscall each.
pub fn covering_range(
    stride: usize,
    height: u32,
    spans: impl IntoIterator<Item = (u32, u32)>,
) -> Option<(u64, u64)> {
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    for (y, rows) in spans {
        if rows == 0 {
            continue;
        }
        lo = lo.min(y);
        hi = hi.max(y.saturating_add(rows));
    }
    if lo >= hi {
        return None;
    }
    row_range(stride, height, lo, hi - lo)
}

/// A writer's handle on one buffer's coherency: its VMO and its domain.
///
/// Holds the VMO handle because `op_range` needs it (a mapping alone cannot
/// issue a VMO cache op); writers used to drop it once mapped.
#[derive(Debug)]
pub struct Cleaner {
    vmo: zx::Vmo,
    domain: Domain,
}

impl Cleaner {
    pub fn new(vmo: zx::Vmo, domain: Domain) -> Self {
        Self { vmo, domain }
    }

    pub fn domain(&self) -> Domain {
        self.domain
    }

    /// Clean `len` bytes at `offset` if this buffer needs it on this
    /// architecture. Call after the CPU has finished writing and before the
    /// present that hands the buffer to Scenic. On x64 this compiles to
    /// nothing.
    #[inline]
    pub fn clean(&self, offset: u64, len: u64) {
        if needs_clean(self.domain) && len > 0 {
            if let Err(e) = self.vmo.op_range(zx::VmoOp::CACHE_CLEAN, offset, len) {
                log::warn!("B14: cache clean of {len} bytes at {offset} failed: {e}");
            }
        }
    }

    /// Clean a `(offset, len)` range from [`row_range`] / [`covering_range`].
    #[inline]
    pub fn clean_range(&self, range: Option<(u64, u64)>) {
        if let Some((offset, len)) = range {
            self.clean(offset, len);
        }
    }
}

/// Log a collection's negotiated domain once, at allocation. `what` names the
/// writer ("client surface", "chrome tile", ...).
pub fn log_domain(what: &str, domain: Domain) {
    match domain {
        Domain::Inaccessible => {
            log::error!("B14: {what}: sysmem negotiated INACCESSIBLE for a CPU-written buffer")
        }
        _ => log::info!(
            "B14: {what}: coherency domain {} (clean after writes: {})",
            domain.as_str(),
            needs_clean(domain)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_domain_reads_from_the_fidl_primitive() {
        assert_eq!(Domain::from_primitive(Some(0)), Domain::Cpu);
        assert_eq!(Domain::from_primitive(Some(1)), Domain::Ram);
        assert_eq!(Domain::from_primitive(Some(2)), Domain::Inaccessible);
        assert_eq!(Domain::from_primitive(Some(9)), Domain::Unknown(Some(9)));
        assert_eq!(Domain::from_primitive(None), Domain::Unknown(None));
    }

    /// The whole policy, every row, on any test architecture.
    #[test]
    fn the_policy_table() {
        use Action::*;
        use Arch::*;
        for d in [Domain::Cpu, Domain::Ram, Domain::Inaccessible, Domain::Unknown(None)] {
            assert_eq!(policy(d, Coherent), Nothing, "x86 never cleans ({d:?})");
        }
        assert_eq!(policy(Domain::Cpu, NonCoherent), Nothing);
        assert_eq!(policy(Domain::Ram, NonCoherent), Clean);
        assert_eq!(policy(Domain::Inaccessible, NonCoherent), Nothing);
        assert_eq!(policy(Domain::Unknown(Some(7)), NonCoherent), Clean);
    }

    /// The Intel guarantee: on the architecture this test runs on (x64 on
    /// FEMU), nothing is ever cleaned. On an ARM build this asserts the
    /// opposite for RAM, so the test is right on both.
    #[test]
    fn this_architecture_cleans_only_if_it_is_arm() {
        assert_eq!(needs_clean(Domain::Ram), cfg!(target_arch = "aarch64"));
        assert!(!needs_clean(Domain::Cpu));
    }

    #[test]
    fn row_ranges_clamp_to_the_buffer() {
        assert_eq!(row_range(4096, 100, 10, 5), Some((40960, 20480)));
        assert_eq!(row_range(4096, 100, 98, 5), Some((401408, 8192)), "clamped at the bottom");
        assert_eq!(row_range(4096, 100, 100, 5), None, "entirely below");
        assert_eq!(row_range(4096, 100, 10, 0), None, "empty");
    }

    #[test]
    fn one_range_covers_every_damaged_row() {
        let r = covering_range(1600, 400, [(10, 4), (50, 2), (30, 1)]);
        assert_eq!(r, row_range(1600, 400, 10, 42));
        assert_eq!(covering_range(1600, 400, std::iter::empty()), None);
        assert_eq!(covering_range(1600, 400, [(5, 0)]), None, "zero-row spans ignored");
    }

    /// `Cleaner::clean` on a real VMO: a no-op on x64 by construction, and a
    /// successful syscall on ARM. Either way it must not fail or panic.
    #[test]
    fn a_cleaner_on_a_real_vmo_does_not_fail() {
        let vmo = zx::Vmo::create(8192).expect("vmo");
        let c = Cleaner::new(vmo, Domain::Ram);
        c.clean(0, 8192);
        c.clean_range(row_range(4096, 2, 0, 2));
        c.clean(0, 0);
        assert_eq!(c.domain(), Domain::Ram);
    }
}
