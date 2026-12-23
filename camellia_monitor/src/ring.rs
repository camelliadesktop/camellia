// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A graph's history: the last `capacity` samples, allocated once (§5.1).

#[derive(Clone, Debug)]
pub struct Ring {
    buf: Box<[f32]>,
    /// Where the next sample goes.
    head: usize,
    len: usize,
}

impl Ring {
    /// # Panics
    /// If `capacity` is 0: a graph with no history is a caller's bug.
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "a ring needs room for one sample");
        Self { buf: vec![0.0; capacity].into_boxed_slice(), head: 0, len: 0 }
    }

    pub fn push(&mut self, value: f32) {
        self.buf[self.head] = value;
        self.head = (self.head + 1) % self.buf.len();
        self.len = (self.len + 1).min(self.buf.len());
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// The newest sample.
    pub fn last(&self) -> Option<f32> {
        (self.len > 0).then(|| self.buf[(self.head + self.buf.len() - 1) % self.buf.len()])
    }

    /// The largest sample held, for a graph's scale.
    pub fn max(&self) -> Option<f32> {
        self.iter().reduce(f32::max)
    }

    /// Oldest first.
    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        let cap = self.buf.len();
        let start = (self.head + cap - self.len) % cap;
        (0..self.len).map(move |i| self.buf[(start + i) % cap])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_samples_oldest_first() {
        let mut ring = Ring::new(3);
        assert!(ring.is_empty());
        assert_eq!(ring.last(), None);
        assert_eq!(ring.max(), None);
        ring.push(1.0);
        ring.push(5.0);
        assert_eq!(ring.iter().collect::<Vec<_>>(), [1.0, 5.0]);
        ring.push(2.0);
        ring.push(3.0);
        assert_eq!(ring.iter().collect::<Vec<_>>(), [5.0, 2.0, 3.0]);
        assert_eq!((ring.len(), ring.capacity()), (3, 3));
        assert_eq!(ring.last(), Some(3.0));
        assert_eq!(ring.max(), Some(5.0));
        ring.push(0.0);
        assert_eq!(ring.max(), Some(3.0));
        ring.clear();
        assert!(ring.is_empty());
        ring.push(4.0);
        assert_eq!(ring.iter().collect::<Vec<_>>(), [4.0]);
    }
}
