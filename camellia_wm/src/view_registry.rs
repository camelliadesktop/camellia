// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A17 -- everything the window manager holds about a client view, by its
//! `ViewRef` koid, in one record with one lifetime. Pure: no FIDL.
//!
//! A client often speaks before the WM can match its koid to a surface (the
//! `ChildViewWatcher` race C1b first met), so its title, decorations,
//! preferred geometry and shell size have to be *parked* until the koid
//! resolves. Before A17 each of those was its own side table with its own
//! bound and removal code -- one uncapped, one capped but never pruned -- and
//! both a misattribution bug and two slow leaks came out of the drift between
//! them. Here a record is created on first contact, handed over once when the
//! view resolves ([`ViewRegistry::resolve`]) and removed once when it goes
//! ([`ViewRegistry::forget`]).
//!
//! Design: [documentation/a17_view_registry.md](../../../documentation/a17_view_registry.md).

use crate::layout::shell::ShellSize;
use crate::render::decorations::DecorationMode;
use std::collections::HashMap;

/// How many records may be held for koids that have not resolved yet. Live
/// views are not counted: their records last exactly as long as the view.
pub const MAX_UNRESOLVED: usize = 64;

/// Facts a client sent before its koid resolved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parked {
    /// A3: preferred size, already converted to device pixels.
    pub geometry: Option<(u32, u32)>,
    /// C1b: the raw title, sanitized when applied.
    pub title: Option<String>,
    /// C6: the application's decoration declaration.
    pub decorations: Option<DecorationMode>,
    /// E3: a shell surface's reported size.
    pub shell_size: Option<ShellSize>,
}

#[cfg(test)]
impl Parked {
    pub fn is_empty(&self) -> bool {
        *self == Parked::default()
    }
}

#[derive(Debug)]
struct Record {
    parked: Parked,
    scale_aware: bool,
    /// G4b: the cursor the view asked for over its own content. Like
    /// `scale_aware`, a standing fact that holds before and after the view
    /// resolves, and goes with the record.
    cursor: Option<crate::render::hover::AppCursor>,
    resolved: bool,
    /// First contact, for evicting the oldest unresolved record.
    seq: u64,
}

/// What [`ViewRegistry::park`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParkOutcome {
    Parked,
    /// Parking was full: the oldest unresolved record (this koid) was dropped
    /// to make room.
    Evicted(u64),
    /// The koid has already resolved; the caller must apply the fact to its
    /// surface directly rather than park it.
    AlreadyResolved,
}

#[derive(Debug, Default)]
pub struct ViewRegistry {
    records: HashMap<u64, Record>,
    next_seq: u64,
}

impl ViewRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The record for `koid`, created (unresolved) on first contact. Returns
    /// the koid evicted to make room, if any.
    fn entry(&mut self, koid: u64) -> (&mut Record, Option<u64>) {
        let mut evicted = None;
        if !self.records.contains_key(&koid) && self.unresolved_len() >= MAX_UNRESOLVED {
            evicted = self
                .records
                .iter()
                .filter(|(_, r)| !r.resolved)
                .min_by_key(|(_, r)| r.seq)
                .map(|(k, _)| *k);
            if let Some(k) = evicted {
                self.records.remove(&k);
            }
        }
        let seq = self.next_seq;
        let record = self.records.entry(koid).or_insert_with(|| Record {
            parked: Parked::default(),
            scale_aware: false,
            cursor: None,
            resolved: false,
            seq,
        });
        if record.seq == seq {
            self.next_seq += 1;
        }
        (record, evicted)
    }

    /// Park one fact for an unresolved koid via `set`.
    pub fn park(&mut self, koid: u64, set: impl FnOnce(&mut Parked)) -> ParkOutcome {
        if self.records.get(&koid).is_some_and(|r| r.resolved) {
            return ParkOutcome::AlreadyResolved;
        }
        let (record, evicted) = self.entry(koid);
        set(&mut record.parked);
        match evicted {
            Some(k) => ParkOutcome::Evicted(k),
            None => ParkOutcome::Parked,
        }
    }

    /// `koid` now names a live surface: mark it resolved and hand over every
    /// fact parked for it (once -- a second call returns nothing).
    pub fn resolve(&mut self, koid: u64) -> Parked {
        let (record, _) = self.entry(koid);
        record.resolved = true;
        std::mem::take(&mut record.parked)
    }

    /// G1: `koid` scales itself (it asked `WatchScale`). Recorded before or
    /// after the view resolves.
    pub fn declare_scale_aware(&mut self, koid: u64) -> Option<u64> {
        let (record, evicted) = self.entry(koid);
        record.scale_aware = true;
        evicted
    }

    /// G4b: `koid` wants `cursor` over its content (`WindowSelf.SetCursor`).
    /// Held whether or not the view has resolved. Unlike a parked fact, a
    /// cursor never evicts another view's record: for a koid with no record
    /// while the unresolved pool is full it is dropped (`false`), so a client
    /// minting views cannot push a launching window's title out. A view that
    /// has a record always updates.
    pub fn set_cursor(&mut self, koid: u64, cursor: crate::render::hover::AppCursor) -> bool {
        if !self.records.contains_key(&koid) && self.unresolved_len() >= MAX_UNRESOLVED {
            return false;
        }
        let (record, _) = self.entry(koid);
        record.cursor = Some(cursor);
        true
    }

    /// G4b: the cursor `koid` asked for, if any.
    pub fn cursor(&self, koid: u64) -> Option<crate::render::hover::AppCursor> {
        self.records.get(&koid).and_then(|r| r.cursor)
    }

    pub fn is_scale_aware(&self, koid: u64) -> bool {
        self.records.get(&koid).is_some_and(|r| r.scale_aware)
    }

    /// Whether `koid` is currently a live, resolved surface.
    pub fn is_resolved(&self, koid: u64) -> bool {
        self.records.get(&koid).is_some_and(|r| r.resolved)
    }

    /// The view is gone: drop everything held for it.
    pub fn forget(&mut self, koid: u64) {
        self.records.remove(&koid);
    }

    /// Records held, live and unresolved.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Records for koids that have not resolved.
    pub fn unresolved_len(&self) -> usize {
        self.records.values().filter(|r| !r.resolved).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(w: u32, h: u32) -> ShellSize {
        ShellSize { width: w, height: h }
    }

    #[test]
    fn parked_facts_are_handed_over_once_on_resolve() {
        let mut r = ViewRegistry::new();
        assert_eq!(r.park(7, |p| p.title = Some("Notes".into())), ParkOutcome::Parked);
        r.park(7, |p| p.geometry = Some((800, 600)));
        r.park(7, |p| p.decorations = Some(DecorationMode::Csd));
        let got = r.resolve(7);
        assert_eq!(got.title.as_deref(), Some("Notes"));
        assert_eq!(got.geometry, Some((800, 600)));
        assert_eq!(got.decorations, Some(DecorationMode::Csd));
        assert!(r.resolve(7).is_empty(), "handed over once");
        assert_eq!(r.unresolved_len(), 0);
    }

    #[test]
    fn resolving_with_nothing_parked_is_empty_and_marks_it_live() {
        let mut r = ViewRegistry::new();
        assert!(r.resolve(3).is_empty());
        assert_eq!(r.park(3, |p| p.shell_size = Some(size(1, 2))), ParkOutcome::AlreadyResolved);
    }

    /// The saturation bug: forgetting a view drops its scale-aware flag, so
    /// a thousand views in a session never fill anything up.
    #[test]
    fn scale_awareness_lives_and_dies_with_the_view() {
        let mut r = ViewRegistry::new();
        for koid in 0..1000u64 {
            assert_eq!(r.declare_scale_aware(koid), None, "no eviction while views come and go");
            r.resolve(koid);
            assert!(r.is_scale_aware(koid));
            r.forget(koid);
            assert!(!r.is_scale_aware(koid));
        }
        assert_eq!(r.len(), 0);
    }

    #[test]
    fn the_unresolved_cap_evicts_the_oldest() {
        let mut r = ViewRegistry::new();
        for koid in 0..MAX_UNRESOLVED as u64 {
            assert_eq!(r.park(koid, |p| p.geometry = Some((1, 1))), ParkOutcome::Parked);
        }
        assert_eq!(r.park(999, |p| p.geometry = Some((2, 2))), ParkOutcome::Evicted(0));
        assert_eq!(r.unresolved_len(), MAX_UNRESOLVED);
        assert!(r.resolve(0).is_empty(), "the evicted koid lost its facts");
    }

    /// Live views never count against the cap and are never evicted.
    #[test]
    fn a_resolved_record_is_never_evicted() {
        let mut r = ViewRegistry::new();
        r.declare_scale_aware(1);
        r.resolve(1);
        for koid in 100..(100 + 2 * MAX_UNRESOLVED as u64) {
            r.park(koid, |p| p.title = Some("x".into()));
        }
        assert!(r.is_scale_aware(1), "the live view kept its record");
        assert_eq!(r.unresolved_len(), MAX_UNRESOLVED);
    }

    #[test]
    fn updating_a_parked_koid_does_not_consume_a_slot() {
        let mut r = ViewRegistry::new();
        r.park(5, |p| p.title = Some("a".into()));
        r.park(5, |p| p.title = Some("b".into()));
        assert_eq!(r.len(), 1);
        assert_eq!(r.resolve(5).title.as_deref(), Some("b"), "the newest wins");
    }

    /// G4b: a view's cursor holds from before it resolves to after, survives
    /// re-sending only as the newest value, and goes with the view; and a
    /// flood of unresolved koids is bounded like any parked fact.
    #[test]
    fn a_cursor_lives_and_dies_with_the_view() {
        use crate::render::hover::{AppCursor, CursorShape};
        let mut r = ViewRegistry::new();
        assert_eq!(r.cursor(9), None);
        r.set_cursor(9, AppCursor::Shape(CursorShape::Text));
        let _ = r.resolve(9);
        assert_eq!(r.cursor(9), Some(AppCursor::Shape(CursorShape::Text)));
        r.set_cursor(9, AppCursor::Hidden);
        assert_eq!(r.cursor(9), Some(AppCursor::Hidden), "the newest wins");
        r.forget(9);
        assert_eq!(r.cursor(9), None);
        // A flood of unknown koids fills the pool but never evicts: the
        // first parked fact survives, and a known view still updates.
        assert_eq!(r.park(7, |p| p.title = Some("Notes".into())), ParkOutcome::Parked);
        for koid in 1000..(1000 + 2 * MAX_UNRESOLVED as u64) {
            r.set_cursor(koid, AppCursor::Shape(CursorShape::Pointer));
        }
        assert_eq!(r.unresolved_len(), MAX_UNRESOLVED);
        assert!(!r.set_cursor(5000, AppCursor::Hidden), "a new koid is dropped when full");
        assert!(r.set_cursor(7, AppCursor::Hidden), "a known view always updates");
        assert_eq!(r.cursor(7), Some(AppCursor::Hidden));
        assert_eq!(r.resolve(7).title.as_deref(), Some("Notes"), "not evicted");
    }
}
