// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Font-file bytes and the per-process dedup cache.
//!
//! `fuchsia.fonts/TypefaceResponse.buffer_id` is the FIDL's own identity key:
//! two responses that carry the same `buffer_id` are guaranteed to carry the
//! same bytes. That makes it the natural cache key — several plan entries can
//! legitimately resolve to the same file (Noto Sans CJK covers Han, Hiragana,
//! Katakana and Hangul in one collection), and Noto Sans CJK is ~19 MiB, so
//! reading it twice would be expensive for nothing.

use fuchsia_runtime::vmar_root_self;
use std::collections::HashMap;
use std::sync::Arc;

/// The bytes of one digital font file.
///
/// A newtype rather than a bare `Vec<u8>` so consumers pass `Arc<FontData>`
/// straight into `fontdb::Source::Binary`, which wants an
/// `Arc<dyn AsRef<[u8]> + Send + Sync>`.
///
/// The production representation is a read-only *mapping* of the provider's
/// VMO, not a copy of it. That matters: the open-fonts collection answers the
/// CJK probe with the ~19 MiB `NotoSansCJK-Regular.ttc` and the emoji probe
/// with the ~10 MiB `NotoColorEmoji.ttf`, so copying would cost every Camellia
/// process ~29 MiB of heap and, measured on FEMU, ~213 ms of `zx_vmo_read` at
/// start-up — over the 150 ms launch budget on its own. Mapped, the pages fault
/// in on demand (`fontdb` only touches each file's `name` tables at load time,
/// and glyph data only when something is shaped), and because the underlying
/// blob is shared the physical pages are shared across every process that maps
/// it. [`FontData::from_vec`] remains as the fallback for VMOs that cannot be
/// mapped, and for tests.
#[derive(Debug)]
pub struct FontData(Repr);

#[derive(Debug)]
enum Repr {
    Mapped(VmoMapping),
    Owned(Vec<u8>),
}

impl FontData {
    /// Wraps already-read bytes.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(Repr::Owned(bytes))
    }

    /// Maps the first `len` bytes of `vmo` read-only into this process.
    ///
    /// `len` is the `fuchsia.mem/Buffer.size`, not the VMO size: a VMO is
    /// page-rounded and font parsers should not see the trailing padding.
    pub fn map_vmo(vmo: &zx::Vmo, len: usize) -> Result<Self, zx::Status> {
        if len == 0 {
            return Ok(Self::from_vec(Vec::new()));
        }
        Ok(Self(Repr::Mapped(VmoMapping::new(vmo, len)?)))
    }

    /// Number of bytes in the font file.
    pub fn len(&self) -> usize {
        match &self.0 {
            Repr::Mapped(mapping) => mapping.len,
            Repr::Owned(bytes) => bytes.len(),
        }
    }

    /// Whether the font file is empty (never true for a face the provider
    /// actually matched).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether these bytes are a VMO mapping rather than a heap copy.
    /// Diagnostics only.
    pub fn is_mapped(&self) -> bool {
        matches!(self.0, Repr::Mapped(_))
    }
}

impl AsRef<[u8]> for FontData {
    fn as_ref(&self) -> &[u8] {
        match &self.0 {
            Repr::Mapped(mapping) => mapping.as_slice(),
            Repr::Owned(bytes) => bytes,
        }
    }
}

/// A read-only mapping of a font VMO, unmapped on drop.
///
/// `addr` is a `usize` rather than a pointer so the struct stays `Send` and
/// `Sync` without an `unsafe impl` — which it must be, because
/// `fontdb::Source::Binary` requires both.
#[derive(Debug)]
struct VmoMapping {
    addr: usize,
    len: usize,
}

impl VmoMapping {
    /// `ALLOW_FAULTS` is required because the provider's VMOs come from
    /// `File.GetBackingMemory` on a blob and are therefore pager-backed;
    /// without it `zx_vmar_map` returns `ZX_ERR_NOT_SUPPORTED`.
    /// `REQUIRE_NON_RESIZABLE` is part of the safety argument below — it
    /// rejects any VMO that could shrink out from under the mapping.
    fn new(vmo: &zx::Vmo, len: usize) -> Result<Self, zx::Status> {
        let flags = zx::VmarFlags::PERM_READ
            | zx::VmarFlags::ALLOW_FAULTS
            | zx::VmarFlags::REQUIRE_NON_RESIZABLE;
        let addr = vmar_root_self().map(0, vmo, 0, len, flags)?;
        Ok(Self { addr, len })
    }

    fn as_slice(&self) -> &[u8] {
        // SAFETY: `addr` is the base of a live, page-aligned mapping of at
        // least `len` bytes, created in `new` and unmapped only in `drop`, so
        // it outlives every borrow derived from `&self`. The mapping is
        // read-only (`PERM_READ` alone) and non-resizable, and it views a
        // blobfs blob, which is immutable once written -- so no one can mutate
        // the bytes while this shared reference exists.
        unsafe { std::slice::from_raw_parts(self.addr as *const u8, self.len) }
    }
}

impl Drop for VmoMapping {
    fn drop(&mut self) {
        // SAFETY: this address range was mapped by `new` and, since `drop`
        // takes `&mut self`, no slice derived from it can still be borrowed.
        unsafe {
            let _ = vmar_root_self().unmap(self.addr, self.len);
        }
    }
}

/// Maps `buffer_id` to the single copy of that font file held by this process.
#[derive(Debug, Default)]
pub struct FontCache {
    entries: HashMap<u32, Arc<FontData>>,
}

impl FontCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of distinct font files held.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing has been cached yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total font-file bytes held across all distinct font files. Mostly
    /// mapped rather than resident (see [`FontData`]), so this is an upper
    /// bound on the memory cost, not the resident set.
    pub fn total_bytes(&self) -> usize {
        self.entries.values().map(|data| data.len()).sum()
    }

    /// The cached bytes for `buffer_id`, if this process has already read them.
    pub fn get(&self, buffer_id: u32) -> Option<Arc<FontData>> {
        self.entries.get(&buffer_id).cloned()
    }

    /// Returns the cached bytes for `buffer_id`, reading them with `read` on a
    /// miss.
    ///
    /// `read` is only invoked on a miss, which is the whole point: it is the
    /// VMO read. Its error is propagated unchanged so the caller can decide
    /// whether to warn and skip.
    pub fn get_or_try_insert_with<E>(
        &mut self,
        buffer_id: u32,
        read: impl FnOnce() -> Result<FontData, E>,
    ) -> Result<Arc<FontData>, E> {
        if let Some(hit) = self.entries.get(&buffer_id) {
            return Ok(hit.clone());
        }
        let data = Arc::new(read()?);
        self.entries.insert(buffer_id, data.clone());
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[fuchsia::test]
    fn same_buffer_id_yields_one_shared_allocation() {
        let mut cache = FontCache::new();
        let first = cache
            .get_or_try_insert_with::<()>(7, || Ok(FontData::from_vec(vec![1, 2, 3])))
            .unwrap();
        let second = cache
            .get_or_try_insert_with::<()>(7, || panic!("a buffer_id hit must not re-read the VMO"))
            .unwrap();

        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.total_bytes(), 3);
    }

    #[fuchsia::test]
    fn distinct_buffer_ids_are_kept_apart() {
        let mut cache = FontCache::new();
        let a = cache
            .get_or_try_insert_with::<()>(1, || Ok(FontData::from_vec(vec![0xAA; 4])))
            .unwrap();
        let b = cache
            .get_or_try_insert_with::<()>(2, || Ok(FontData::from_vec(vec![0xBB; 8])))
            .unwrap();

        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(a.as_ref().as_ref(), &[0xAA; 4][..]);
        assert_eq!(b.as_ref().as_ref(), &[0xBB; 8][..]);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 12);
    }

    #[fuchsia::test]
    fn a_mapped_vmo_reads_back_its_bytes_and_honours_the_buffer_size() {
        // A VMO is page-rounded, so this exercises the truncation to the
        // `fuchsia.mem/Buffer.size` the provider reports.
        let payload: Vec<u8> = (0u8..=255).cycle().take(5000).collect();
        let vmo = zx::Vmo::create(8192).unwrap();
        vmo.write(&payload, 0).unwrap();

        let data = FontData::map_vmo(&vmo, payload.len()).expect("mapping a plain VMO");
        assert!(data.is_mapped());
        assert_eq!(data.len(), payload.len());
        assert_eq!(data.as_ref(), &payload[..]);
    }

    #[fuchsia::test]
    fn an_empty_buffer_maps_to_empty_bytes() {
        let vmo = zx::Vmo::create(4096).unwrap();
        let data = FontData::map_vmo(&vmo, 0).unwrap();
        assert!(data.is_empty());
        assert!(!data.is_mapped());
        assert_eq!(data.as_ref(), &[] as &[u8]);
    }

    #[fuchsia::test]
    fn a_failed_read_caches_nothing_and_can_be_retried() {
        let mut cache = FontCache::new();
        let failed: Result<Arc<FontData>, &str> =
            cache.get_or_try_insert_with(3, || Err("vmo read failed"));
        assert_eq!(failed.unwrap_err(), "vmo read failed");
        assert!(cache.is_empty());
        assert!(cache.get(3).is_none());

        // A later success for the same id still lands.
        let ok = cache.get_or_try_insert_with::<()>(3, || Ok(FontData::from_vec(vec![9]))).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(cache.len(), 1);
    }
}
