// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F5: the applet's view-free state -- the wheel's steps and the slider's
//! write rate. Pure, unit-tested.

use std::time::{Duration, Instant};

/// A touchpad scrolls in pixels: this many make one 5% step. A wheel
/// scrolls in lines: one line, one step.
pub const PIXELS_PER_STEP: f32 = 40.0;

/// While the slider is dragged, setui is written at most this often; the
/// release always writes (f5 §2.3: "writes on release and throttled while
/// dragging").
pub const DRAG_WRITE_INTERVAL: Duration = Duration::from_millis(100);

/// One wheel event, in iced's terms: lines (a mouse wheel) or pixels (a
/// touchpad). Positive `y` is away from the user: louder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wheel {
    Lines(f32),
    Pixels(f32),
}

/// Turns wheel events into whole volume steps, keeping a touchpad's
/// remainder between events.
#[derive(Debug, Default)]
pub struct WheelSteps {
    pixels: f32,
}

impl WheelSteps {
    /// The steps this event makes: positive louder, negative quieter.
    pub fn feed(&mut self, wheel: Wheel) -> i32 {
        match wheel {
            Wheel::Lines(y) => {
                self.pixels = 0.0;
                if !y.is_finite() || y == 0.0 {
                    return 0;
                }
                // A fraction of a line (a high-resolution wheel) still moves
                // one step in its direction: a notch must never do nothing.
                let steps = y.signum() as i32 * (y.abs().round().clamp(1.0, 20.0) as i32);
                steps.clamp(-20, 20)
            }
            Wheel::Pixels(y) => {
                if !y.is_finite() {
                    return 0;
                }
                // A change of direction drops the remainder, so a reversal
                // answers at once.
                if self.pixels * y < 0.0 {
                    self.pixels = 0.0;
                }
                self.pixels += y;
                let steps = (self.pixels / PIXELS_PER_STEP).trunc();
                self.pixels -= steps * PIXELS_PER_STEP;
                if !self.pixels.is_finite() {
                    self.pixels = 0.0;
                }
                (steps.clamp(-20.0, 20.0)) as i32
            }
        }
    }
}

/// Whether a drag's value should be written now.
#[derive(Debug, Default)]
pub struct DragWrites {
    last: Option<Instant>,
}

impl DragWrites {
    /// A drag moved at `now`: write unless one was written within
    /// [`DRAG_WRITE_INTERVAL`].
    pub fn moved(&mut self, now: Instant) -> bool {
        match self.last {
            Some(last) if now.duration_since(last) < DRAG_WRITE_INTERVAL => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }

    /// The drag ended: the caller writes the final value; the next drag
    /// starts afresh.
    pub fn released(&mut self) {
        self.last = None;
    }
}

/// Apply `steps` key-sized steps to `volume`, one at a time, so each lands
/// on a 5% mark exactly as a key press does (an increase unmutes).
pub fn step_by(mut volume: camellia_volume::Volume, steps: i32) -> camellia_volume::Volume {
    let clamped = steps.clamp(-20, 20);
    for _ in 0..clamped.unsigned_abs() {
        volume = camellia_volume::step(volume, clamped.signum() as i8);
    }
    volume
}

#[cfg(test)]
mod tests {
    use super::*;
    use camellia_volume::Volume;

    #[test]
    fn a_wheel_notch_is_one_step_and_never_nothing() {
        let mut w = WheelSteps::default();
        assert_eq!(w.feed(Wheel::Lines(1.0)), 1);
        assert_eq!(w.feed(Wheel::Lines(-1.0)), -1);
        assert_eq!(w.feed(Wheel::Lines(0.25)), 1, "a high-resolution notch still moves");
        assert_eq!(w.feed(Wheel::Lines(3.0)), 3);
        assert_eq!(w.feed(Wheel::Lines(0.0)), 0);
    }

    #[test]
    fn touchpad_pixels_accumulate_and_a_reversal_answers_at_once() {
        let mut w = WheelSteps::default();
        assert_eq!(w.feed(Wheel::Pixels(30.0)), 0);
        assert_eq!(w.feed(Wheel::Pixels(30.0)), 1, "60 px: one step, 20 left over");
        assert_eq!(w.feed(Wheel::Pixels(60.0)), 2);
        assert_eq!(w.feed(Wheel::Pixels(-40.0)), -1, "the remainder does not delay a reversal");
    }

    #[test]
    fn a_drag_writes_at_most_every_interval_and_the_next_drag_at_once() {
        let t = Instant::now();
        let mut d = DragWrites::default();
        assert!(d.moved(t));
        assert!(!d.moved(t + Duration::from_millis(50)));
        assert!(d.moved(t + DRAG_WRITE_INTERVAL));
        d.released();
        assert!(d.moved(t + DRAG_WRITE_INTERVAL + Duration::from_millis(1)));
    }

    #[test]
    fn steps_land_on_key_marks() {
        let v = |level, muted| Volume { level, muted };
        assert_eq!(
            step_by(v(0.5, false), 2).level,
            camellia_volume::step(camellia_volume::step(v(0.5, false), 1), 1).level
        );
        assert_eq!(step_by(v(0.5, true), 1).muted, false, "louder unmutes");
        assert_eq!(step_by(v(0.5, true), -1).muted, true);
        assert_eq!(step_by(v(0.5, false), 0), v(0.5, false));
    }
}
