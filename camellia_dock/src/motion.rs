// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! In-surface motion (E3 design SS6.3): a press-down scale, the launch
//! pulse, and the slot length that slides neighbours apart on add/remove.
//!
//! Hand-rolled rather than `lilt`, on purpose: three properties, no
//! retargeting subtleties, and lilt's "a tween to where you already are is a
//! no-op" guard has cost the window manager three bugs (D2b SS14, D2e).
//! Everything here is a function of `now`; nothing ticks itself. The view
//! reads values, the subscription runs only while [`Motion::active`].

pub type Millis = i64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    OutQuad,
    OutCubic,
}

impl Easing {
    fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::OutQuad => 1.0 - (1.0 - t) * (1.0 - t),
            Easing::OutCubic => 1.0 - (1.0 - t).powi(3),
        }
    }
}

/// One value moving from `from` to `to`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Millis,
    duration: Millis,
    easing: Easing,
}

impl Tween {
    pub fn new(from: f32, to: f32, start: Millis, duration: Millis, easing: Easing) -> Self {
        Self { from, to, start, duration: duration.max(1), easing }
    }

    pub fn value(&self, now: Millis) -> f32 {
        let t = (now - self.start) as f32 / self.duration as f32;
        self.from + (self.to - self.from) * self.easing.apply(t)
    }

    pub fn done(&self, now: Millis) -> bool {
        now - self.start >= self.duration
    }
}

/// The press-down scale: 1.0 -> [`PRESS_SCALE`] on press, back to 1.0 on
/// release, ~120 ms each way.
pub const PRESS_SCALE: f32 = 0.88;
pub const PRESS_MS: Millis = 120;

/// The launch pulse: a sine between 1.0 and [`PULSE_SCALE`], one cycle per
/// [`PULSE_PERIOD_MS`], phase-locked to when the launch started.
pub const PULSE_SCALE: f32 = 1.08;
pub const PULSE_PERIOD_MS: Millis = 1_200;

/// A slot growing from 0 to its length, or shrinking to 0, ~200 ms.
pub const SLOT_MS: Millis = 200;

pub fn pulse_scale(since: Millis, now: Millis) -> f32 {
    let phase = ((now - since).rem_euclid(PULSE_PERIOD_MS)) as f32 / PULSE_PERIOD_MS as f32;
    1.0 + (PULSE_SCALE - 1.0) * (0.5 - 0.5 * (2.0 * std::f32::consts::PI * phase).cos())
}

/// One item's animated state: the icon's scale and its slot's length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemMotion {
    pub scale: Option<Tween>,
    pub length: Option<Tween>,
    /// The slot's resting length, what `length` tends to.
    pub rest_length: f32,
}

impl ItemMotion {
    pub fn resting(rest_length: f32) -> Self {
        Self { scale: None, length: None, rest_length }
    }

    /// A newly added item: slide open from nothing.
    pub fn arriving(rest_length: f32, now: Millis) -> Self {
        Self {
            scale: None,
            length: Some(Tween::new(0.0, rest_length, now, SLOT_MS, Easing::OutCubic)),
            rest_length,
        }
    }

    /// A removed item: slide closed, then leave.
    pub fn leaving(&mut self, now: Millis) {
        let from = self.length_at(now);
        self.length = Some(Tween::new(from, 0.0, now, SLOT_MS, Easing::OutCubic));
        self.rest_length = 0.0;
    }

    pub fn press(&mut self, now: Millis) {
        let from = self.scale_at(now, None);
        self.scale = Some(Tween::new(from, PRESS_SCALE, now, PRESS_MS, Easing::OutQuad));
    }

    pub fn release(&mut self, now: Millis) {
        let from = self.scale_at(now, None);
        self.scale = Some(Tween::new(from, 1.0, now, PRESS_MS, Easing::OutQuad));
    }

    /// The icon's scale. A launch pulse rides on top of the press tween,
    /// multiplicatively, so a click on a launching icon still dips.
    pub fn scale_at(&self, now: Millis, launching_since: Option<Millis>) -> f32 {
        let pressed = self.scale.map(|t| t.value(now)).unwrap_or(1.0);
        let pulse = launching_since.map(|s| pulse_scale(s, now)).unwrap_or(1.0);
        pressed * pulse
    }

    pub fn length_at(&self, now: Millis) -> f32 {
        self.length.map(|t| t.value(now)).unwrap_or(self.rest_length)
    }

    /// Whether anything is still moving. A retired tween is dropped here so
    /// the next call is cheaper and `active` can settle to false.
    pub fn settle(&mut self, now: Millis) -> bool {
        if self.scale.is_some_and(|t| t.done(now)) {
            self.scale = None;
        }
        if self.length.is_some_and(|t| t.done(now)) {
            self.length = None;
        }
        self.scale.is_some() || self.length.is_some()
    }

    /// Gone for good: a leaving item whose slide has landed.
    pub fn departed(&self, now: Millis) -> bool {
        self.rest_length == 0.0 && self.length.is_none_or(|t| t.done(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tween_runs_from_to_and_is_done_at_its_duration() {
        let t = Tween::new(0.0, 10.0, 100, 200, Easing::OutQuad);
        assert_eq!(t.value(100), 0.0);
        assert_eq!(t.value(200), 7.5);
        assert_eq!(t.value(300), 10.0);
        assert_eq!(t.value(1_000), 10.0, "clamped past the end");
        assert!(!t.done(299));
        assert!(t.done(300));
    }

    #[test]
    fn easings_start_at_zero_and_end_at_one_monotonically() {
        for e in [Easing::OutQuad, Easing::OutCubic] {
            let mut last = -1.0;
            for i in 0..=20 {
                let v = e.apply(i as f32 / 20.0);
                assert!(v >= last - 1e-6, "{e:?} not monotonic at {i}");
                last = v;
            }
            assert!((e.apply(0.0)).abs() < 1e-6);
            assert!((e.apply(1.0) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn press_dips_and_release_returns_and_settles() {
        let mut m = ItemMotion::resting(60.0);
        assert!(!m.settle(0));
        m.press(0);
        assert!(m.scale_at(0, None) > PRESS_SCALE);
        assert!((m.scale_at(PRESS_MS, None) - PRESS_SCALE).abs() < 1e-5);
        m.release(PRESS_MS);
        assert!((m.scale_at(2 * PRESS_MS, None) - 1.0).abs() < 1e-5);
        assert!(m.settle(PRESS_MS + 1), "still moving mid-release");
        assert!(!m.settle(2 * PRESS_MS), "settled");
    }

    #[test]
    fn the_pulse_is_periodic_and_bounded() {
        for now in (0..5_000).step_by(37) {
            let s = pulse_scale(0, now);
            assert!((1.0..=PULSE_SCALE + 1e-5).contains(&s));
        }
        assert!((pulse_scale(0, 0) - 1.0).abs() < 1e-5);
        assert!((pulse_scale(0, PULSE_PERIOD_MS / 2) - PULSE_SCALE).abs() < 1e-5);
        assert!((pulse_scale(0, PULSE_PERIOD_MS) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn arriving_grows_and_leaving_shrinks_to_departed() {
        let mut m = ItemMotion::arriving(60.0, 0);
        assert_eq!(m.length_at(0), 0.0);
        assert!((m.length_at(SLOT_MS) - 60.0).abs() < 1e-4);
        assert!(!m.departed(SLOT_MS));
        m.settle(SLOT_MS);
        m.leaving(SLOT_MS);
        assert!(m.length_at(SLOT_MS) > 59.0);
        assert!(m.length_at(2 * SLOT_MS) < 1e-4);
        assert!(!m.departed(SLOT_MS + 1));
        assert!(m.departed(2 * SLOT_MS));
    }
}
