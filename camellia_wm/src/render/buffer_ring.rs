// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B1 — triple-buffered chrome surface: the pure buffer-rotation state
//! machine.
//!
//! A [`BufferRing`] tracks which of `N` sysmem buffers (in one
//! `BufferCollection`) are free vs. held by Scenic. The CPU only ever draws
//! into a *free* buffer, so it never writes pixels Scenic is currently
//! scanning out — that is what kills the single-buffer tearing the old
//! `chrome.rs` admitted to (SHELL_ARCHITECTURE.md §2).
//!
//! The Flatland side (in `chrome.rs`) arms one `zx::Event` release fence per
//! present, tied to the buffer index that present submitted, and a small
//! `fasync` task marks that buffer free (`release`) when the fence signals —
//! the same rotation `iced_fuchsia/src/compositor.rs` uses. This module owns
//! only the pure index bookkeeping so the invariants are unit-testable.
//!
//! Invariants (asserted by tests, incl. a randomized sweep):
//! - never hand out a buffer that is already in use;
//! - never report more than `N` buffers in use;
//! - `acquire_next` returns `None` exactly when all buffers are held — the
//!   caller then coalesces (defers the present) rather than tearing.

/// Triple buffering: on-screen + one awaiting its release fence + one free to
/// draw. Same headroom argument as the client path (ROADMAP B10).
pub const CHROME_BUFFER_COUNT: usize = 3;

/// Pure ring of `n` buffers with in-use tracking. Index-based so it composes
/// with a sysmem `BufferCollectionAllocator` of the same count.
#[derive(Debug, Clone)]
pub struct BufferRing {
    /// `in_use[i]` is true while Scenic may still be reading buffer `i`
    /// (between its present and its release fence firing).
    in_use: Vec<bool>,
    /// Round-robin cursor so successive acquires spread across buffers
    /// (least-recently-acquired first), maximizing the chance the one we pick
    /// has already been released.
    next: usize,
    /// High-water mark of simultaneously in-use buffers, for the leak/soak
    /// sentinel (B7): must never exceed `len`.
    in_use_high_water: usize,
}

impl BufferRing {
    pub fn new(n: usize) -> Self {
        assert!(n >= 1, "BufferRing needs at least one buffer");
        Self { in_use: vec![false; n], next: 0, in_use_high_water: 0 }
    }

    pub fn len(&self) -> usize {
        self.in_use.len()
    }

    /// Number of buffers currently held by Scenic.
    pub fn in_use_count(&self) -> usize {
        self.in_use.iter().filter(|b| **b).count()
    }

    pub fn in_use_high_water(&self) -> usize {
        self.in_use_high_water
    }

    /// Reserve the next free buffer for drawing, or `None` if all are held.
    /// Marks it in-use; the caller must eventually [`release`](Self::release)
    /// it when Scenic signals its fence.
    pub fn acquire_next(&mut self) -> Option<usize> {
        let n = self.in_use.len();
        for offset in 0..n {
            let idx = (self.next + offset) % n;
            if !self.in_use[idx] {
                self.in_use[idx] = true;
                self.next = (idx + 1) % n;
                let hw = self.in_use_count();
                if hw > self.in_use_high_water {
                    self.in_use_high_water = hw;
                }
                return Some(idx);
            }
        }
        None
    }

    /// Mark buffer `idx` free again (its release fence fired). Idempotent and
    /// bounds-checked so a duplicate/late fence signal cannot corrupt state.
    pub fn release(&mut self, idx: usize) {
        if let Some(slot) = self.in_use.get_mut(idx) {
            *slot = false;
        }
    }

    /// True when no buffer is free — the present must be deferred/coalesced.
    pub fn is_exhausted(&self) -> bool {
        self.in_use.iter().all(|b| *b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_cycles_and_exhausts() {
        let mut ring = BufferRing::new(3);
        let a = ring.acquire_next().unwrap();
        let b = ring.acquire_next().unwrap();
        let c = ring.acquire_next().unwrap();
        assert_eq!([a, b, c], [0, 1, 2]);
        assert!(ring.is_exhausted());
        assert_eq!(ring.acquire_next(), None);
        assert_eq!(ring.in_use_count(), 3);
    }

    #[test]
    fn release_frees_exactly_one() {
        let mut ring = BufferRing::new(3);
        ring.acquire_next();
        ring.acquire_next();
        ring.acquire_next();
        ring.release(1);
        assert_eq!(ring.in_use_count(), 2);
        // The freed buffer is the one handed back next.
        assert_eq!(ring.acquire_next(), Some(1));
    }

    #[test]
    fn release_is_idempotent_and_bounds_checked() {
        let mut ring = BufferRing::new(2);
        let a = ring.acquire_next().unwrap();
        ring.release(a);
        ring.release(a); // duplicate fence
        ring.release(99); // out of range
        assert_eq!(ring.in_use_count(), 0);
    }

    #[test]
    fn steady_state_double_buffer_never_starves() {
        // With triple buffering and a one-frame release latency (release the
        // frame before last each acquire), a buffer is always free.
        let mut ring = BufferRing::new(CHROME_BUFFER_COUNT);
        let mut prev: Option<usize> = None;
        for _ in 0..1000 {
            let idx = ring.acquire_next().expect("triple buffer must never starve");
            if let Some(p) = prev.replace(idx) {
                ring.release(p);
            }
        }
        assert!(ring.in_use_high_water() <= CHROME_BUFFER_COUNT);
    }

    #[test]
    fn randomized_sweep_upholds_invariants() {
        // Deterministic LCG so the test is reproducible without a rand dep.
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let mut rng = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let mut ring = BufferRing::new(CHROME_BUFFER_COUNT);
        let mut held: Vec<usize> = Vec::new();
        for _ in 0..100_000 {
            if rng() % 2 == 0 {
                if let Some(idx) = ring.acquire_next() {
                    assert!(!held.contains(&idx), "double-acquired buffer {idx}");
                    held.push(idx);
                }
            } else if !held.is_empty() {
                let pick = (rng() as usize) % held.len();
                let idx = held.remove(pick);
                ring.release(idx);
            }
            assert!(ring.in_use_count() <= CHROME_BUFFER_COUNT);
            assert_eq!(ring.in_use_count(), held.len());
        }
        assert!(ring.in_use_high_water() <= CHROME_BUFFER_COUNT);
    }
}
