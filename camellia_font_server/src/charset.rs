// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A face's character coverage as sorted, disjoint, inclusive ranges.
//!
//! A CJK face maps ~65k code points but only a few thousand runs, so ranges
//! keep the whole collection's coverage well under a megabyte and a lookup is
//! one binary search.

use std::cell::{OnceCell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

/// Sorted, disjoint, non-adjacent inclusive ranges of code points.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CharSet {
    ranges: Vec<(u32, u32)>,
}

impl CharSet {
    /// Builds a set from code points in any order, duplicates allowed.
    pub fn from_code_points(points: impl IntoIterator<Item = u32>) -> Self {
        let mut points: Vec<u32> = points.into_iter().collect();
        points.sort_unstable();
        points.dedup();
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for p in points {
            match ranges.last_mut() {
                Some((_, end)) if *end + 1 == p => *end = p,
                _ => ranges.push((p, p)),
            }
        }
        Self { ranges }
    }

    pub fn contains(&self, point: u32) -> bool {
        // The first range whose end is >= point is the only candidate.
        let i = self.ranges.partition_point(|&(_, end)| end < point);
        self.ranges.get(i).is_some_and(|&(start, _)| start <= point)
    }

    pub fn contains_all(&self, points: &[u32]) -> bool {
        points.iter().all(|&p| self.contains(p))
    }

    /// Number of code points covered.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.ranges.iter().map(|&(s, e)| (e - s + 1) as usize).sum()
    }

    /// Number of stored ranges (the memory cost).
    pub fn range_count(&self) -> usize {
        self.ranges.len()
    }
}

/// Identical sets shared by content. The regional faces of a CJK collection
/// each carry their own `cmap` table but cover the same code points, so a face's
/// coverage is stored once however many faces have it.
#[derive(Default)]
pub struct Interner(RefCell<HashSet<Rc<CharSet>>>);

impl Interner {
    pub fn intern(&self, set: CharSet) -> Rc<CharSet> {
        let mut sets = self.0.borrow_mut();
        if let Some(existing) = sets.get(&set) {
            return existing.clone();
        }
        let set = Rc::new(set);
        sets.insert(set.clone());
        set
    }

    /// Distinct sets computed so far, and their total ranges.
    pub fn stats(&self) -> (usize, usize) {
        let sets = self.0.borrow();
        (sets.len(), sets.iter().map(|s| s.range_count()).sum())
    }
}

/// A face's coverage, computed the first time a query needs it.
///
/// Walking a `cmap` is most of the cost of indexing a collection (the CJK
/// files map ~65k code points per face), and most faces are never asked about
/// a code point at all: a query by family and style needs no coverage. So
/// start-up indexes names and styles only, and a code-point query pays for the
/// faces it actually walks past.
#[derive(Clone)]
pub struct Coverage {
    cell: Rc<OnceCell<Rc<CharSet>>>,
    compute: Rc<dyn Fn() -> Rc<CharSet>>,
}

impl std::fmt::Debug for Coverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Coverage").field("computed", &self.cell.get().is_some()).finish()
    }
}

impl Coverage {
    pub fn lazy(compute: impl Fn() -> Rc<CharSet> + 'static) -> Self {
        Self { cell: Rc::new(OnceCell::new()), compute: Rc::new(compute) }
    }

    #[cfg(test)]
    pub fn ready(set: CharSet) -> Self {
        let set = Rc::new(set);
        Self::lazy(move || set.clone())
    }

    pub fn get(&self) -> &CharSet {
        self.cell.get_or_init(|| (self.compute)())
    }

    pub fn is_computed(&self) -> bool {
        self.cell.get().is_some()
    }

    /// Never computes anything for an empty query.
    pub fn contains_all(&self, points: &[u32]) -> bool {
        points.is_empty() || self.get().contains_all(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_runs_and_ignores_order_and_duplicates() {
        let set = CharSet::from_code_points([5, 3, 4, 4, 10, 12, 11, 20]);
        assert_eq!(set.range_count(), 3);
        assert_eq!(set.len(), 7);
    }

    #[test]
    fn contains_is_exact_at_range_edges() {
        let set = CharSet::from_code_points([3, 4, 5, 10, 11, 12]);
        for p in [3, 4, 5, 10, 12] {
            assert!(set.contains(p), "{p}");
        }
        for p in [0, 2, 6, 9, 13, u32::MAX] {
            assert!(!set.contains(p), "{p}");
        }
    }

    #[test]
    fn contains_all_needs_every_point_and_accepts_none() {
        let set = CharSet::from_code_points([65, 66, 67]);
        assert!(set.contains_all(&[65, 67]));
        assert!(!set.contains_all(&[65, 68]));
        assert!(set.contains_all(&[]));
        assert_eq!(CharSet::default().len(), 0);
    }

    #[test]
    fn interning_shares_equal_sets() {
        let interner = Interner::default();
        let a = interner.intern(CharSet::from_code_points([1, 2, 3]));
        let b = interner.intern(CharSet::from_code_points([3, 2, 1]));
        let c = interner.intern(CharSet::from_code_points([9]));
        assert!(Rc::ptr_eq(&a, &b) && !Rc::ptr_eq(&a, &c));
        assert_eq!(interner.stats(), (2, 2));
    }

    #[test]
    fn coverage_is_computed_once_and_only_when_needed() {
        let calls = Rc::new(std::cell::Cell::new(0));
        let counter = calls.clone();
        let coverage = Coverage::lazy(move || {
            counter.set(counter.get() + 1);
            Rc::new(CharSet::from_code_points([65]))
        });
        assert!(coverage.contains_all(&[]));
        assert!(!coverage.is_computed(), "an empty query must not walk the cmap");
        assert!(coverage.contains_all(&[65]));
        assert!(!coverage.contains_all(&[66]));
        assert_eq!(calls.get(), 1);
    }
}
