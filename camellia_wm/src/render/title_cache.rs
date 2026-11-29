// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! B6 — the level-2 shaped-title cache.
//!
//! Level 1 (per-glyph alpha masks) is cosmic-text's own `SwashCache`, which
//! K2b already gave the WM's lifetime. This module is the level above it: a
//! bounded LRU from *what we were asked to draw* to *the finished shaping*, so
//! a titlebar that re-rasters for a reason unrelated to its text — a resize
//! that changed only the height, a theme colour change, a window re-appearing
//! on a workspace switch — does no shaping at all.
//!
//! Pure and Fuchsia-agnostic like the rest of `render/`: generic over the
//! cached value, with no `FontSystem` in sight, so the eviction and
//! invalidation logic is unit-tested off-device.
//!
//! Two shapes here are deliberate and worth not "simplifying" later:
//!
//! - **The map is two-level** (`title -> [entry]`) rather than one map keyed on
//!   a composite struct, because the outer probe can then borrow a `&str` and
//!   the **hit path allocates nothing**. A composite key would have to be built
//!   — i.e. the title cloned — before every lookup, on the path that is
//!   supposed to be free. See design doc B6 §8.3.
//! - **A stale generation is not cleared eagerly.** Bumping the generation
//!   makes every older entry permanently unreachable, and LRU then evicts them
//!   as ordinary cold entries. A live desktop bumps the generation on a config
//!   reload, i.e. approximately never, so paying an O(n) sweep to reclaim a few
//!   KiB a moment earlier buys nothing.

use std::collections::HashMap;
use std::sync::Arc;

/// Smallest capacity the cache will hold, whatever the window count. Two or
/// three windows still churn titles (a browser retitles per tab), so the floor
/// is set by title *turnover*, not by window count.
pub const MIN_CAPACITY: usize = 16;

/// Largest capacity, so a pathological session (hundreds of windows, or a
/// client retitling in a loop) cannot grow the cache without bound. Entries
/// are a few hundred bytes each, so this is tens of KiB.
pub const MAX_CAPACITY: usize = 256;

/// How many entries to keep per window. A window needs one entry for its
/// current width, and typically a second mid-resize.
pub const ENTRIES_PER_WINDOW: usize = 2;

/// Observability for the level-2 cache (B7 `render/` tree).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// The part of a lookup that varies for a *given* title.
///
/// `font_px_bits` is here as well as `generation` on purpose: the generation
/// alone would be correct only for as long as every style mutation remembers
/// to bump it, and the failure mode of forgetting is silently mis-placed
/// glyphs. See design doc B6 §8.2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Variant {
    avail_px: u32,
    generation: u32,
    font_px_bits: u32,
}

struct Entry<V> {
    variant: Variant,
    /// LRU stamp: the value of the cache's counter at the last access.
    seq: u64,
    value: V,
}

/// A bounded LRU from `(title, available width, style)` to a shaped value.
///
/// `V` is `Option<Arc<ShapedTitle>>` in the WM: `None` — "there is nothing to
/// draw in this slot" — is a real answer that costs a fitting search to reach,
/// so it is cached like any other.
pub struct ShapedTitleCache<V> {
    map: HashMap<Arc<str>, Vec<Entry<V>>>,
    len: usize,
    capacity: usize,
    seq: u64,
    stats: CacheStats,
}

impl<V> ShapedTitleCache<V> {
    pub fn new(capacity: usize) -> Self {
        Self {
            map: HashMap::new(),
            len: 0,
            capacity: capacity.clamp(MIN_CAPACITY, MAX_CAPACITY),
            seq: 0,
            stats: CacheStats::default(),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of cached entries (not distinct titles).
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// Size the cache to the current window count, per design §3.3. Called
    /// whenever the WM's window set changes; growing is free, shrinking evicts
    /// immediately so the bound is never merely aspirational.
    pub fn set_window_count(&mut self, windows: usize) {
        self.capacity =
            windows.saturating_mul(ENTRIES_PER_WINDOW).clamp(MIN_CAPACITY, MAX_CAPACITY);
        while self.len > self.capacity {
            if !self.evict_one() {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.len = 0;
    }

    /// Look the entry up, shaping with `make` on a miss.
    ///
    /// `title` is a `&str` — the hit path performs one hash and one linear scan
    /// of a one- or two-element `Vec`, and allocates nothing. The `Arc<str>` is
    /// built only when an entry is actually inserted.
    pub fn get_or_insert<F>(
        &mut self,
        title: &str,
        avail_px: u32,
        generation: u32,
        font_px: f32,
        make: F,
    ) -> V
    where
        V: Clone,
        F: FnOnce() -> V,
    {
        let variant = Variant { avail_px, generation, font_px_bits: font_px.to_bits() };
        self.seq += 1;
        let seq = self.seq;

        if let Some(entries) = self.map.get_mut(title) {
            if let Some(entry) = entries.iter_mut().find(|e| e.variant == variant) {
                entry.seq = seq;
                self.stats.hits += 1;
                return entry.value.clone();
            }
        }

        self.stats.misses += 1;
        let value = make();

        // Evict *before* inserting, so the cache never transiently exceeds its
        // bound (and so the entry just inserted is never the one evicted).
        while self.len >= self.capacity {
            if !self.evict_one() {
                break;
            }
        }

        let entry = Entry { variant, seq, value: value.clone() };
        match self.map.get_mut(title) {
            Some(entries) => entries.push(entry),
            None => {
                self.map.insert(Arc::from(title), vec![entry]);
            }
        }
        self.len += 1;
        value
    }

    /// Drop the least-recently-used entry. Returns `false` if the cache is
    /// already empty.
    ///
    /// A linear scan rather than an intrusive list: with a capacity in the tens
    /// this is a handful of comparisons, it runs only on an insert past the
    /// cap, and it keeps the whole structure safe code with no back-pointers.
    fn evict_one(&mut self) -> bool {
        let mut victim: Option<(Arc<str>, usize, u64)> = None;
        for (title, entries) in &self.map {
            for (i, entry) in entries.iter().enumerate() {
                if victim.as_ref().is_none_or(|(_, _, seq)| entry.seq < *seq) {
                    victim = Some((title.clone(), i, entry.seq));
                }
            }
        }
        let Some((title, index, _)) = victim else { return false };
        if let Some(entries) = self.map.get_mut(&title) {
            entries.swap_remove(index);
            if entries.is_empty() {
                self.map.remove(&title);
            }
        }
        self.len -= 1;
        self.stats.evictions += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A cache whose "shaping" is a counter bump, so a test can assert on the
    /// number of *shape calls* rather than on cache bookkeeping — which is the
    /// property B6 actually promises.
    struct Harness {
        cache: ShapedTitleCache<u32>,
        shapes: Cell<u32>,
    }

    impl Harness {
        fn new(capacity: usize) -> Self {
            Self { cache: ShapedTitleCache::new(capacity), shapes: Cell::new(0) }
        }

        fn get(&mut self, title: &str, avail_px: u32, generation: u32) -> u32 {
            let shapes = &self.shapes;
            self.cache.get_or_insert(title, avail_px, generation, 13.0, || {
                shapes.set(shapes.get() + 1);
                shapes.get()
            })
        }
    }

    #[fuchsia::test]
    fn the_same_request_shapes_once() {
        let mut h = Harness::new(MIN_CAPACITY);
        assert_eq!(h.get("Camellia", 200, 0), 1);
        assert_eq!(h.get("Camellia", 200, 0), 1);
        assert_eq!(h.get("Camellia", 200, 0), 1);
        assert_eq!(h.shapes.get(), 1, "a repeated request re-shaped");
        assert_eq!(h.cache.stats(), CacheStats { hits: 2, misses: 1, evictions: 0 });
    }

    #[fuchsia::test]
    fn a_different_available_width_is_a_miss() {
        let mut h = Harness::new(MIN_CAPACITY);
        h.get("Camellia", 200, 0);
        h.get("Camellia", 201, 0);
        assert_eq!(h.shapes.get(), 2);
        // ...and both survive, so oscillating between two widths still hits.
        h.get("Camellia", 200, 0);
        h.get("Camellia", 201, 0);
        assert_eq!(h.shapes.get(), 2);
    }

    /// Design §3.1: the key is the text's *available space*, not the window
    /// size. A drag of the bottom edge changes neither, so it must not shape.
    #[fuchsia::test]
    fn a_vertical_only_resize_hits() {
        let mut h = Harness::new(MIN_CAPACITY);
        // 40 frames of a vertical resize drag: the title slot never changes.
        for _ in 0..40 {
            h.get("Camellia — Notes", 320, 0);
        }
        assert_eq!(h.shapes.get(), 1, "a vertical resize re-shaped the title");
    }

    #[fuchsia::test]
    fn a_font_size_change_is_a_miss_even_without_a_generation_bump() {
        // Design §8.2: the belt to the generation's braces. A style mutation
        // that forgot to bump must still not reuse placements from another
        // size.
        let mut cache: ShapedTitleCache<u32> = ShapedTitleCache::new(MIN_CAPACITY);
        assert_eq!(cache.get_or_insert("Camellia", 200, 0, 13.0, || 1), 1);
        assert_eq!(cache.get_or_insert("Camellia", 200, 0, 13.0, || 2), 1);
        assert_eq!(cache.get_or_insert("Camellia", 200, 0, 26.0, || 3), 3);
    }

    /// Design §7.2: a generation bump invalidates everything *logically*
    /// without an eager sweep, and the stale entries then leave through the
    /// ordinary eviction path.
    #[fuchsia::test]
    fn a_generation_bump_invalidates_without_clearing_eagerly() {
        let mut h = Harness::new(MIN_CAPACITY);
        for i in 0..MIN_CAPACITY {
            h.get(&format!("window {i}"), 200, 0);
        }
        assert_eq!(h.cache.len(), MIN_CAPACITY);
        assert_eq!(h.cache.stats().evictions, 0, "nothing should have been evicted yet");

        // The theme reloaded. Every old entry is now unreachable...
        for i in 0..MIN_CAPACITY {
            h.get(&format!("window {i}"), 200, 1);
        }
        assert_eq!(h.shapes.get(), 2 * MIN_CAPACITY as u32, "stale entries were served");
        // ...storage never exceeded the bound, and the stale entries left as
        // ordinary evictions rather than through a special-cased sweep.
        assert_eq!(h.cache.len(), MIN_CAPACITY);
        assert_eq!(h.cache.stats().evictions, MIN_CAPACITY as u64);
        // The new generation is now fully resident.
        let before = h.shapes.get();
        for i in 0..MIN_CAPACITY {
            h.get(&format!("window {i}"), 200, 1);
        }
        assert_eq!(h.shapes.get(), before, "the current generation should be all hits");
    }

    /// Design §7.3.
    #[fuchsia::test]
    fn the_cache_is_bounded_and_evicts_the_oldest_first() {
        let mut h = Harness::new(MIN_CAPACITY);
        for i in 0..10 * MIN_CAPACITY {
            h.get(&format!("title {i}"), 200, 0);
            assert!(h.cache.len() <= MIN_CAPACITY, "cache exceeded its bound at {i}");
        }
        assert_eq!(h.cache.len(), MIN_CAPACITY);
        assert_eq!(h.cache.stats().evictions, (10 * MIN_CAPACITY - MIN_CAPACITY) as u64);

        // The most recent MIN_CAPACITY titles are the survivors.
        let before = h.shapes.get();
        for i in (10 * MIN_CAPACITY - MIN_CAPACITY)..(10 * MIN_CAPACITY) {
            h.get(&format!("title {i}"), 200, 0);
        }
        assert_eq!(h.shapes.get(), before, "the newest entries were evicted first");
    }

    /// Recency, not insertion order: a title that keeps being drawn must
    /// outlive newer one-shot titles. This is the whole reason for LRU over a
    /// ring — a focused window's title is redrawn constantly while background
    /// windows come and go.
    #[fuchsia::test]
    fn a_repeatedly_used_entry_survives_churn() {
        let mut h = Harness::new(MIN_CAPACITY);
        h.get("the pinned one", 200, 0);
        for i in 0..(MIN_CAPACITY - 1) {
            h.get(&format!("transient {i}"), 200, 0);
            h.get("the pinned one", 200, 0);
        }
        let before = h.shapes.get();
        h.get("the pinned one", 200, 0);
        assert_eq!(h.shapes.get(), before, "the hot entry was evicted");
    }

    #[fuchsia::test]
    fn the_capacity_tracks_the_window_count_within_bounds() {
        let mut cache: ShapedTitleCache<u32> = ShapedTitleCache::new(MIN_CAPACITY);
        cache.set_window_count(100);
        assert_eq!(cache.capacity(), 200);
        cache.set_window_count(0);
        assert_eq!(cache.capacity(), MIN_CAPACITY, "an empty desktop still keeps a floor");
        cache.set_window_count(100_000);
        assert_eq!(cache.capacity(), MAX_CAPACITY, "capacity must stay bounded");
    }

    #[fuchsia::test]
    fn shrinking_the_capacity_evicts_down_to_it_immediately() {
        let mut h = Harness::new(MAX_CAPACITY);
        h.cache.set_window_count(64); // capacity 128
        for i in 0..128 {
            h.get(&format!("title {i}"), 200, 0);
        }
        assert_eq!(h.cache.len(), 128);
        h.cache.set_window_count(1); // capacity MIN_CAPACITY
        assert_eq!(h.cache.len(), MIN_CAPACITY);
        assert!(h.cache.capacity() >= h.cache.len());
    }

    /// Design §7.4 — the A5 rapid launch/close/retitle/resize loop. The
    /// invariants that must survive arbitrary interleavings: the bound holds
    /// at every step, nothing panics, and once the working set fits, hits
    /// dominate.
    #[fuchsia::test]
    fn random_churn_stays_bounded_and_mostly_hits() {
        let mut h = Harness::new(MIN_CAPACITY);
        h.cache.set_window_count(8); // capacity 16

        // A tiny deterministic LCG: reproducible, and no dev-dependency.
        let mut state = 0x2545_f491u32;
        let mut next = |n: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) % n
        };

        // Warm up on a working set that fits inside the capacity.
        let titles: Vec<String> = (0..4).map(|i| format!("app {i}")).collect();
        let widths = [180u32, 240, 320];
        let mut generation = 0u32;
        for _ in 0..64 {
            h.get(&titles[next(4) as usize], widths[next(3) as usize], generation);
        }
        let warm_shapes = h.shapes.get();

        let mut lookups = 0u64;
        for step in 0..2_000 {
            match next(100) {
                // A window is retitled to something never seen before.
                0..=4 => {
                    h.get(&format!("fresh {step}"), widths[next(3) as usize], generation);
                }
                // A config reload.
                5 => {
                    generation += 1;
                }
                // The window set changed, so the cache is resized.
                6..=9 => {
                    h.cache.set_window_count(next(20) as usize);
                }
                // The common case: an existing window re-rasters.
                _ => {
                    h.get(&titles[next(4) as usize], widths[next(3) as usize], generation);
                }
            }
            lookups += 1;
            assert!(
                h.cache.len() <= h.cache.capacity(),
                "bound broken at step {step}: {} > {}",
                h.cache.len(),
                h.cache.capacity()
            );
        }

        let stats = h.cache.stats();
        assert!(stats.hits > stats.misses, "misses dominated: {stats:?}");
        // Every shape call after warm-up came from a miss, and misses are a
        // minority of a churning session.
        assert!(
            (h.shapes.get() - warm_shapes) as u64 * 3 < lookups,
            "too much re-shaping: {} shapes over {lookups} lookups",
            h.shapes.get() - warm_shapes
        );
    }

    /// Design §7.5: the hit path takes a `&str` and must not clone the title.
    /// Rust has no stable per-test allocator hook, so this is asserted the way
    /// the design suggests as the alternative — on the API shape, mechanically.
    #[fuchsia::test]
    fn the_hit_path_takes_a_borrowed_title() {
        let mut cache: ShapedTitleCache<u32> = ShapedTitleCache::new(MIN_CAPACITY);
        let owned = String::from("Camellia");
        cache.get_or_insert(&owned, 200, 0, 13.0, || 1);
        // A borrowed slice with no owner of its own: if `get_or_insert` needed
        // an owned key to probe with, this would not compile without a clone.
        let borrowed: &str = &owned[..];
        assert_eq!(cache.get_or_insert(borrowed, 200, 0, 13.0, || 2), 1);
        assert_eq!(cache.stats().hits, 1);
    }

    #[fuchsia::test]
    fn a_none_result_is_cached_like_any_other() {
        // "Nothing fits in this slot" costs a fitting search to discover, so
        // it must not be rediscovered on every frame of a narrow drag.
        let mut cache: ShapedTitleCache<Option<u32>> = ShapedTitleCache::new(MIN_CAPACITY);
        let mut calls = 0;
        for _ in 0..10 {
            let out = cache.get_or_insert("Camellia", 2, 0, 13.0, || {
                calls += 1;
                None
            });
            assert_eq!(out, None);
        }
        assert_eq!(calls, 1);
    }
}
