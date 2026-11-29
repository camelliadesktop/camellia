// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The Zircon half of a payload (documentation/b36_clipboard.md §4.3).
//!
//! A writer's VMO is hostile until proven plain: a pager-backed one whose
//! pager never supplies its pages would block a read, and the clipboard (and
//! every app's paste) with it. So a write is checked by `ZX_INFO_VMO` before
//! a byte is read, read with `vmo_read` for exactly its declared size (never
//! mapped), and copied into a VMO the clipboard makes and never writes again.
//! Readers get that VMO with reduced rights: no write, no resize.

use fidl_fuchsia_mem as fmem;
use fidl_fuchsia_ui_views as views;

use crate::store::{Bytes, MAX_ITEM_BYTES, Refusal};

/// A payload the clipboard owns.
pub struct Data {
    vmo: zx::Vmo,
    size: u64,
}

impl Bytes for Data {
    fn size(&self) -> u64 {
        self.size
    }
}

/// What a reader may do with a payload: read and map it, see its size, pass
/// it on.
const READER_RIGHTS: zx::Rights = zx::Rights::BASIC
    .union(zx::Rights::READ)
    .union(zx::Rights::MAP)
    .union(zx::Rights::GET_PROPERTY);

/// Flags a writer's VMO must not have: memory that a read could wait on (a
/// pager, or a copy-on-write child that reads through its parent's), that
/// is not ordinary memory, or that can vanish.
const HOSTILE: zx::VmoInfoFlags = zx::VmoInfoFlags::PAGER_BACKED
    .union(zx::VmoInfoFlags::IS_COW_CLONE)
    .union(zx::VmoInfoFlags::CONTIGUOUS)
    .union(zx::VmoInfoFlags::DISCARDABLE);

/// Take a writer's payload: checked, then copied (the writer's VMO is
/// dropped when this returns).
pub fn copy_in(buffer: fmem::Buffer) -> Result<Data, Refusal> {
    let size = buffer.size;
    if size > MAX_ITEM_BYTES {
        return Err(Refusal::Invalid);
    }
    let info = buffer.vmo.info().map_err(|_| Refusal::Invalid)?;
    if !info.flags.contains(zx::VmoInfoFlags::PAGED) || info.flags.intersects(HOSTILE) {
        return Err(Refusal::Invalid);
    }
    if size > info.size_bytes {
        return Err(Refusal::Invalid);
    }
    let mut bytes = vec![0u8; size as usize];
    buffer.vmo.read(&mut bytes, 0).map_err(|_| Refusal::Invalid)?;
    let vmo = zx::Vmo::create(size).map_err(|_| Refusal::Invalid)?;
    vmo.write(&bytes, 0).map_err(|_| Refusal::Invalid)?;
    Ok(Data { vmo, size })
}

/// A reader's view of a payload: the same VMO, read-only and fixed in size.
pub fn copy_out(data: &Data) -> Result<fmem::Buffer, zx::Status> {
    Ok(fmem::Buffer { vmo: data.vmo.duplicate_handle(READER_RIGHTS)?, size: data.size })
}

/// The caller's view, by the koid of the `ViewRef`'s handle (an event pair).
/// Anything else is not a view's handle.
pub fn view_koid(view_ref: &views::ViewRef) -> Option<u64> {
    let info = view_ref.reference.as_handle_ref().basic_info().ok()?;
    (info.object_type == zx::ObjectType::EVENTPAIR).then(|| info.koid.raw_koid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuchsia_scenic::ViewRefPair;

    fn buffer(bytes: &[u8]) -> fmem::Buffer {
        let vmo = zx::Vmo::create(bytes.len() as u64).unwrap();
        vmo.write(bytes, 0).unwrap();
        fmem::Buffer { vmo, size: bytes.len() as u64 }
    }

    fn read_back(b: &fmem::Buffer) -> Vec<u8> {
        let mut out = vec![0u8; b.size as usize];
        b.vmo.read(&mut out, 0).unwrap();
        out
    }

    #[test]
    fn a_plain_payload_is_copied_and_the_copy_is_read_only() {
        let data = copy_in(buffer(b"hello")).unwrap();
        assert_eq!(data.size(), 5);
        let out = copy_out(&data).unwrap();
        assert_eq!(read_back(&out), b"hello");
        let rights = out.vmo.basic_info().unwrap().rights;
        assert!(!rights.contains(zx::Rights::WRITE));
        assert!(!rights.contains(zx::Rights::SET_PROPERTY));
        assert_eq!(out.vmo.write(b"x", 0), Err(zx::Status::ACCESS_DENIED));
        assert!(out.vmo.set_size(1).is_err());
    }

    #[test]
    fn the_writers_vmo_is_not_kept() {
        let b = buffer(b"before");
        let writer = b.vmo.duplicate_handle(zx::Rights::SAME_RIGHTS).unwrap();
        let data = copy_in(b).unwrap();
        writer.write(b"AFTER!", 0).unwrap();
        assert_eq!(read_back(&copy_out(&data).unwrap()), b"before");
    }

    #[test]
    fn a_pager_backed_vmo_is_refused_without_reading_it() {
        // A pager nobody serves: a read would wait forever. The call must
        // return at once (this test would hang otherwise).
        let pager = zx::Pager::create(zx::PagerOptions::empty()).unwrap();
        let port = zx::Port::create();
        let vmo = pager.create_vmo(zx::VmoOptions::empty(), &port, 0, 4096).unwrap();
        let hostile = fmem::Buffer { vmo, size: 16 };
        assert!(matches!(copy_in(hostile), Err(Refusal::Invalid)));
    }

    #[test]
    fn a_size_past_the_vmo_or_the_cap_is_refused() {
        let mut b = buffer(b"short");
        b.size = 1 << 20; // more than the 4 KiB page the VMO has
        assert!(matches!(copy_in(b), Err(Refusal::Invalid)));
        let mut b = buffer(b"x");
        b.size = MAX_ITEM_BYTES + 1;
        assert!(matches!(copy_in(b), Err(Refusal::Invalid)));
    }

    #[test]
    fn a_copy_on_write_child_is_refused() {
        let parent = buffer(b"parent");
        let child = parent
            .vmo
            .create_child(zx::VmoChildOptions::SNAPSHOT_AT_LEAST_ON_WRITE, 0, 4096)
            .unwrap();
        assert!(matches!(copy_in(fmem::Buffer { vmo: child, size: 6 }), Err(Refusal::Invalid)));
    }

    #[test]
    fn a_view_is_named_by_its_view_ref_only() {
        let pair = ViewRefPair::new().unwrap();
        let koid = view_koid(&pair.view_ref).unwrap();
        assert_eq!(koid, pair.view_ref.reference.as_handle_ref().koid().unwrap().raw_koid());
        // A handle of another kind is not a view's.
        let (a, _b) = zx::EventPair::create();
        let not_a_view = views::ViewRef { reference: a };
        assert!(view_koid(&not_a_view).is_some(), "an event pair is the ViewRef's type");
        let event = zx::Event::create();
        let wrong =
            views::ViewRef { reference: zx::EventPair::from(zx::NullableHandle::from(event)) };
        assert_eq!(view_koid(&wrong), None);
    }
}
