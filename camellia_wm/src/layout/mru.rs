// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Most-recently-used focus order — ROADMAP A13.
//!
//! The order every `Mod+Tab` cycle is drawn from: front is the window
//! focused most recently. Pure and Fuchsia-free, like the rest of
//! [`crate::layout`].
//!
//! Membership is deliberately **not** an invariant of this type. A window on
//! another workspace, a minimized one, or one being torn down may still hold a
//! slot; [`MruOrder::ring`] takes the eligibility predicate from its caller and
//! skips whatever fails it. That is what lets a window keep its place in the
//! order while it is minimized or parked on another workspace — and it means a
//! missed `remove` degrades to a skipped entry rather than a panic.

use super::tiling::TileId;

/// Focus order, most recent first.
#[derive(Clone, Debug, Default)]
pub struct MruOrder {
    order: Vec<TileId>,
}

impl MruOrder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Move `id` to the front, inserting it if it is not already known.
    ///
    /// Called from exactly one place in `wm.rs` (`sync_focus_mru`), which
    /// watches the *model* rather than the focus verbs — see the design doc
    /// §2.2 and D4 §11.2 for why that is the only sound hook site.
    pub fn bump(&mut self, id: &TileId) {
        if self.order.first() == Some(id) {
            return;
        }
        self.order.retain(|e| e != id);
        self.order.insert(0, id.clone());
    }

    /// Forget `id` entirely. Idempotent.
    pub fn remove(&mut self, id: &TileId) {
        self.order.retain(|e| e != id);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// The order itself, most recent first.
    #[cfg(test)]
    pub fn entries(&self) -> &[TileId] {
        &self.order
    }

    /// The cycle ring: MRU order, keeping only entries `is_candidate`
    /// accepts, rotated so `origin` sits at index 0.
    ///
    /// A rotation rather than a filter-and-prepend, so the ring's *order* is
    /// still the MRU order — stepping forward from the origin reaches the
    /// next-most-recent window, which is the whole point of the gesture. If
    /// `origin` is absent (nothing focused, or the focused window is not
    /// eligible) the filtered order is returned unrotated, and the caller's
    /// first step lands on the most recent window.
    pub fn ring(
        &self,
        is_candidate: impl Fn(&TileId) -> bool,
        origin: Option<&TileId>,
    ) -> Vec<TileId> {
        let mut ring: Vec<TileId> =
            self.order.iter().filter(|id| is_candidate(id)).cloned().collect();
        if let Some(origin) = origin {
            if let Some(pos) = ring.iter().position(|id| id == origin) {
                ring.rotate_left(pos);
            }
        }
        ring
    }
}

/// One step around a ring of `len` entries, wrapping in either direction.
///
/// Returns 0 for an empty ring rather than panicking: a ring can be emptied by
/// a window dying mid-session, and the caller's guard (`len < 2`) is about
/// whether cycling is *useful*, not about whether this is safe.
pub fn step(len: usize, ix: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward { (ix + 1) % len } else { (ix + len - 1) % len }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn ids(v: &[TileId]) -> Vec<&str> {
        v.iter().map(|TileId(s)| s.as_str()).collect()
    }

    #[test]
    fn bump_moves_to_front_and_never_duplicates() {
        let mut mru = MruOrder::new();
        for id in ["a", "b", "c"] {
            mru.bump(&t(id));
        }
        assert_eq!(ids(mru.entries()), ["c", "b", "a"]);
        mru.bump(&t("a"));
        assert_eq!(ids(mru.entries()), ["a", "c", "b"]);
        // Re-bumping the front is a no-op, which is the common case: every
        // layout pass calls this with the same focused window.
        mru.bump(&t("a"));
        assert_eq!(ids(mru.entries()), ["a", "c", "b"]);
        assert_eq!(mru.len(), 3);
    }

    #[test]
    fn remove_is_idempotent() {
        let mut mru = MruOrder::new();
        mru.bump(&t("a"));
        mru.bump(&t("b"));
        mru.remove(&t("a"));
        mru.remove(&t("a"));
        mru.remove(&t("zzz"));
        assert_eq!(ids(mru.entries()), ["b"]);
    }

    #[test]
    fn ring_filters_and_rotates_origin_to_front() {
        let mut mru = MruOrder::new();
        for id in ["a", "b", "c", "d"] {
            mru.bump(&t(id));
        }
        // MRU is d, c, b, a. Focus is on b: the ring starts at b and keeps
        // walking *down* the MRU order from there, wrapping.
        let ring = mru.ring(|_| true, Some(&t("b")));
        assert_eq!(ids(&ring), ["b", "a", "d", "c"]);
    }

    #[test]
    fn ring_without_an_eligible_origin_is_unrotated() {
        let mut mru = MruOrder::new();
        for id in ["a", "b"] {
            mru.bump(&t(id));
        }
        // Nothing focused: the first forward step must land on the most
        // recent window, which is ring[1] from an unrotated ring... so the
        // caller steps from index 0 and the ring reads most-recent-first.
        let ring = mru.ring(|_| true, None);
        assert_eq!(ids(&ring), ["b", "a"]);
        // An origin that is not a candidate behaves the same way.
        let ring = mru.ring(|id| id != &t("b"), Some(&t("b")));
        assert_eq!(ids(&ring), ["a"]);
    }

    #[test]
    fn a_skipped_window_keeps_its_slot() {
        let mut mru = MruOrder::new();
        for id in ["a", "b", "c"] {
            mru.bump(&t(id));
        }
        // b is minimized: absent from the ring...
        let minimized = t("b");
        let ring = mru.ring(|id| id != &minimized, Some(&t("c")));
        assert_eq!(ids(&ring), ["c", "a"]);
        // ...but still in the order, so un-minimizing restores its position
        // rather than sending it to the back.
        assert_eq!(ids(mru.entries()), ["c", "b", "a"]);
        let ring = mru.ring(|_| true, Some(&t("c")));
        assert_eq!(ids(&ring), ["c", "b", "a"]);
    }

    #[test]
    fn quick_switch_alternates_between_two_windows() {
        // The case a user notices first: press, press, press = A, B, A.
        let ring = ["a", "b"];
        let mut ix = 0;
        let mut visited = Vec::new();
        for _ in 0..3 {
            ix = step(ring.len(), ix, true);
            visited.push(ring[ix]);
        }
        assert_eq!(visited, ["b", "a", "b"]);
    }

    #[test]
    fn repeated_steps_walk_deeper_and_wrap() {
        let len = 4;
        let mut ix = 0;
        let mut visited = Vec::new();
        for _ in 0..4 {
            ix = step(len, ix, true);
            visited.push(ix);
        }
        assert_eq!(visited, [1, 2, 3, 0]);
        // Backwards from the origin lands on the least-recent window.
        assert_eq!(step(len, 0, false), 3);
        assert_eq!(step(len, 3, false), 2);
    }

    #[test]
    fn step_never_panics_on_degenerate_rings() {
        assert_eq!(step(0, 0, true), 0);
        assert_eq!(step(0, 7, false), 0);
        assert_eq!(step(1, 0, true), 0);
        assert_eq!(step(1, 0, false), 0);
    }

    #[test]
    fn the_ring_is_a_snapshot_so_stepping_cannot_reorder_it() {
        let mut mru = MruOrder::new();
        for id in ["a", "b", "c"] {
            mru.bump(&t(id));
        }
        let ring = mru.ring(|_| true, Some(&t("c")));
        assert_eq!(ids(&ring), ["c", "b", "a"]);
        // What the freeze prevents: had the preview focus bumped, the order
        // the user is walking would change under their fingers.
        let mut unfrozen = mru.clone();
        unfrozen.bump(&t("b"));
        assert_ne!(ids(&unfrozen.ring(|_| true, Some(&t("b")))), ids(&ring));
        assert_eq!(ids(&mru.ring(|_| true, Some(&t("c")))), ids(&ring));
    }
}
