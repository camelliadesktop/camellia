// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G7 -- a slider's value while it is being dragged. Pure.
//!
//! A slider publishes a message per drag step, and each used to be one
//! manager call, one provider write and one republish to every client. Here a
//! step only updates the draft the page shows; the value is committed when
//! the slider is released ([`Drafts::commit`]) or, for a change that has no
//! release (a keyboard nudge), once it has been still for [`SETTLE_MS`]
//! ([`Drafts::flush`], polled only while an uncommitted draft exists). A
//! continuous drag therefore sends nothing until it is released or paused. A committed draft stays on screen
//! until the provider publishes the document it produced, so the slider does
//! not snap back to the old value for the length of the round trip.
//!
//! Design: [documentation/g7_settings_edit_storm.md](../../documentation/g7_settings_edit_storm.md).

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How often outstanding drafts are checked for having settled.
pub const FLUSH_MS: u64 = 250;
/// How long a draft must be unchanged before a flush sends it.
pub const SETTLE_MS: u64 = 750;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DraftKey {
    /// A `Kind::F32` configuration row, by schema path.
    Config(&'static str),
    /// A theme shadow strength: `true` is the focused one.
    ShadowOpacity(bool),
}

impl DraftKey {
    fn is_config(self) -> bool {
        matches!(self, DraftKey::Config(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Draft {
    value: f32,
    committed: bool,
    /// The last change.
    at: Instant,
}

#[derive(Debug, Default)]
pub struct Drafts {
    drafts: HashMap<DraftKey, Draft>,
}

impl Drafts {
    /// A drag step: the value to show, not yet sent.
    pub fn set(&mut self, key: DraftKey, value: f32, now: Instant) {
        self.drafts.insert(key, Draft { value, committed: false, at: now });
    }

    /// What the page shows for `key`, if a draft is held.
    pub fn get(&self, key: DraftKey) -> Option<f32> {
        self.drafts.get(&key).map(|d| d.value)
    }

    /// The slider was released: the value to send, if one is outstanding.
    pub fn commit(&mut self, key: DraftKey) -> Option<f32> {
        let d = self.drafts.get_mut(&key).filter(|d| !d.committed)?;
        d.committed = true;
        Some(d.value)
    }

    /// Commit every outstanding draft that has been still for
    /// [`SETTLE_MS`].
    pub fn flush(&mut self, now: Instant) -> Vec<(DraftKey, f32)> {
        let settle = Duration::from_millis(SETTLE_MS);
        self.drafts
            .iter_mut()
            .filter(|(_, d)| !d.committed && now.duration_since(d.at) >= settle)
            .map(|(k, d)| {
                d.committed = true;
                (*k, d.value)
            })
            .collect()
    }

    /// Whether the flush timer is needed.
    pub fn has_outstanding(&self) -> bool {
        self.drafts.values().any(|d| !d.committed)
    }

    /// The provider published a document (`config` true for the
    /// configuration, false for the theme): committed drafts of that kind are
    /// now reflected in it. An outstanding one -- the drag went on after a
    /// flush -- is kept.
    pub fn published(&mut self, config: bool) {
        self.drafts.retain(|k, d| k.is_config() != config || !d.committed);
    }

    /// C20: drop `key`'s draft -- the value is going back to a calculated one,
    /// which the next publication shows.
    pub fn clear(&mut self, key: DraftKey) {
        self.drafts.remove(&key);
    }

    /// A manager call failed: no publication will retire the committed
    /// drafts, so show the provider's values again.
    pub fn failed(&mut self) {
        self.drafts.retain(|_, d| !d.committed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: DraftKey = DraftKey::Config("animations.duration_scale");
    const S: DraftKey = DraftKey::ShadowOpacity(true);

    fn t0() -> Instant {
        Instant::now()
    }

    fn ms(base: Instant, n: u64) -> Instant {
        base + Duration::from_millis(n)
    }

    /// The storm: a hundred drag steps send one value.
    #[test]
    fn a_drag_commits_once_on_release() {
        let mut d = Drafts::default();
        let t = t0();
        for i in 0..100 {
            d.set(A, i as f32 / 100.0, ms(t, i * 16));
            assert!(d.flush(ms(t, i * 16)).is_empty(), "a moving slider is never flushed");
        }
        assert_eq!(d.commit(A), Some(0.99));
        assert_eq!(d.commit(A), None, "a second release sends nothing");
        assert_eq!(d.get(A), Some(0.99), "shown until published");
        assert!(!d.has_outstanding());
    }

    #[test]
    fn a_keyboard_nudge_has_no_release_and_is_flushed() {
        let mut d = Drafts::default();
        let t = t0();
        d.set(S, 0.5, t);
        assert!(d.has_outstanding());
        assert!(d.flush(ms(t, SETTLE_MS - 1)).is_empty(), "not settled yet");
        assert_eq!(d.flush(ms(t, SETTLE_MS)), vec![(S, 0.5)]);
        assert!(d.flush(ms(t, 2 * SETTLE_MS)).is_empty());
        assert_eq!(d.commit(S), None, "a late release after a flush sends nothing new");
    }

    #[test]
    fn publication_retires_only_its_own_kind_of_committed_draft() {
        let mut d = Drafts::default();
        d.set(A, 1.0, t0());
        d.set(S, 0.3, t0());
        d.commit(A);
        d.commit(S);
        d.published(false);
        assert_eq!(d.get(S), None);
        assert_eq!(d.get(A), Some(1.0), "a theme publication does not answer a config draft");
        d.published(true);
        assert_eq!(d.get(A), None);
    }

    /// A publication from an earlier flush must not snap a slider that is
    /// still moving.
    #[test]
    fn an_outstanding_draft_survives_publication() {
        let mut d = Drafts::default();
        let t = t0();
        d.set(A, 1.0, t);
        d.flush(ms(t, SETTLE_MS));
        d.set(A, 1.5, ms(t, SETTLE_MS + 10));
        d.published(true);
        assert_eq!(d.get(A), Some(1.5));
        assert_eq!(d.commit(A), Some(1.5));
    }

    #[test]
    fn a_failure_drops_committed_drafts_only() {
        let mut d = Drafts::default();
        d.set(A, 1.0, t0());
        d.commit(A);
        d.set(S, 0.2, t0());
        d.failed();
        assert_eq!(d.get(A), None);
        assert_eq!(d.get(S), Some(0.2));
    }
}
