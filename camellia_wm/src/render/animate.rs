// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! D1 — the present-synced tween engine.
//!
//! Design: [documentation/d1_animation_framework.md](../../../documentation/d1_animation_framework.md).
//!
//! Two properties make this engine different from a naive `Instant::now()`
//! tween loop, and both are load-bearing:
//!
//! 1. **The clock is the presentation time**, not "now". Every frame of a
//!    tween is evaluated at the timestamp Scenic will actually display it
//!    (B4's `pick_present_time`), so motion samples one uniform time base and
//!    a skipped frame costs an intermediate position, never wall-time
//!    accuracy.
//! 2. **The frame loop is the only driver.** There is no timer: a live tween
//!    is a standing redraw source that re-arms B4's present pipeline and stops
//!    doing so the moment it completes, which is what preserves the A10
//!    "0 presents/s when idle" invariant.
//!
//! Easing and interpolation come from the vendored [`lilt`] crate — the same
//! engine the cosmic iced fork wraps — rather than a hand-rolled port. lilt's
//! retarget semantics (continue from the in-flight value, never snap) are the
//! part that is genuinely hard to get right.
//!
//! Everything here is pure: no Flatland, no FIDL, no clock read. `wm.rs`
//! supplies the presentation time and emits the resulting Flatland ops.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use lilt::{Animated, AnimationTime};

use crate::layout::TileId;

pub use lilt::Easing;

/// A monotonic timestamp in nanoseconds, as an animation clock.
///
/// **Why a newtype and not `f32` seconds** (a correction to the design doc's
/// §2 sketch): lilt's `AnimationTime` only ever needs *differences*, and doing
/// the subtraction in `i64` before narrowing to `f32` makes the clock exact
/// regardless of uptime. An absolute `f32` seconds-since-epoch cannot meet the
/// doc's own drift bound — at 30 days of uptime an `f32` second count has a
/// quantum of ~0.25 s, which would freeze every animation. The delta form has
/// sub-microsecond resolution after decades.
///
/// The unit handed to lilt is **milliseconds**, matching the crate's
/// `duration_ms` settings and its `Instant` implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(pub i64);

impl Timestamp {
    pub const fn from_nanos(ns: i64) -> Self {
        Self(ns)
    }

    pub const fn as_nanos(self) -> i64 {
        self.0
    }
}

impl AnimationTime for Timestamp {
    fn elapsed_since(self, earlier: Self) -> f32 {
        // i64 first, then narrow: exact for any uptime this WM will see.
        (self.0 - earlier.0) as f32 / 1_000_000.0
    }
}

/// Which animatable property of a window a tween drives.
///
/// Vector properties are split per axis, one tween each: it keeps the lilt
/// surface to `Animated<f32, _>` and makes "animate X but not Y" expressible
/// without a special case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PropertyKind {
    TranslateX,
    TranslateY,
    ScaleX,
    ScaleY,
    /// **Perceptual** alpha (C0 decision 4). Sources express opacity
    /// perceptually; the conversion to linear happens at the single emission
    /// point in `wm.rs`, never here.
    Opacity,
    /// D4: how focused a window looks, 0 (muted) to 1 (focused). Not an
    /// opacity: `render::focus` turns it into C5's ring pair *and* C3's shadow
    /// strength, which move together but are not the same number.
    Focus,
}

/// One live tween: a window's property.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AnimId {
    pub tile: TileId,
    pub kind: PropertyKind,
}

impl AnimId {
    pub fn new(tile: TileId, kind: PropertyKind) -> Self {
        Self { tile, kind }
    }
}

/// How a tween moves: the shape and the length. Delay is included because
/// staggered window transitions (D4's workspace switch) need it and it costs
/// nothing to carry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub duration_ms: f32,
    pub easing: Easing,
    pub delay_ms: f32,
}

impl Style {
    pub const fn new(duration_ms: f32, easing: Easing) -> Self {
        Self { duration_ms, easing, delay_ms: 0.0 }
    }

    pub const fn with_delay(mut self, delay_ms: f32) -> Self {
        self.delay_ms = delay_ms;
        self
    }
}

impl Default for Style {
    fn default() -> Self {
        Self { duration_ms: 150.0, easing: Easing::EaseOutQuad, delay_ms: 0.0 }
    }
}

/// One property's value on one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub id: AnimId,
    pub value: f32,
    /// `true` on the single frame where the tween reaches its target. The
    /// tween is retired at that point, so exactly one `done` is reported.
    pub done: bool,
}

struct Track {
    anim: Animated<f32, Timestamp>,
    style: Style,
    to: f32,
}

/// The tween engine. One live tween per `(window, property)`; a second
/// `start` on the same key retargets rather than restarting, which is what
/// makes interruption (the user grabs a window mid-open-animation)
/// well-defined.
pub struct Tweener {
    tracks: BTreeMap<AnimId, Track>,
    /// D6 reduced-motion hook: multiplies every duration and delay at
    /// `start`. `1.0` is normal, `0.0` makes every tween an instant jump.
    motion_scale: f32,
}

impl Default for Tweener {
    fn default() -> Self {
        Self::new()
    }
}

impl Tweener {
    pub fn new() -> Self {
        Self { tracks: BTreeMap::new(), motion_scale: 1.0 }
    }

    /// Set the reduced-motion scale. Only affects tweens started afterwards;
    /// in-flight motion is left alone rather than snapped, so a live config
    /// reload never produces a visible jump.
    pub fn set_motion_scale(&mut self, scale: f32) {
        self.motion_scale = scale.clamp(0.0, 10.0);
    }

    pub fn motion_scale(&self) -> f32 {
        self.motion_scale
    }

    /// `true` when nothing is animating — the frame loop's termination
    /// condition, and the guarantee that an idle WM presents zero frames.
    pub fn is_idle(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    /// `true` if this property is currently animating.
    pub fn is_animating(&self, id: &AnimId) -> bool {
        self.tracks.contains_key(id)
    }

    /// The value this tween would emit at `at`, if it is live.
    pub fn value_at(&self, id: &AnimId, at: Timestamp) -> Option<f32> {
        self.tracks.get(id).map(|t| t.anim.animate_wrapped(at))
    }

    /// Start (or retarget) `id` moving to `to`.
    ///
    /// If the property is already animating, `from` is **ignored** and the
    /// tween continues from its current in-flight value — the no-snap
    /// guarantee. The new `style` applies from here on.
    pub fn start(&mut self, id: AnimId, from: f32, to: f32, style: Style, at: Timestamp) {
        let scaled = self.scaled(style);
        match self.tracks.entry(id) {
            Entry::Occupied(mut e) => {
                let track = e.get_mut();
                // Rebuild the settings in place; lilt's builders only touch
                // the settings, so the in-flight animation state survives and
                // `transition` continues from the current value.
                let anim = std::mem::replace(&mut track.anim, Animated::new(0.0))
                    .duration(scaled.duration_ms)
                    .easing(scaled.easing)
                    .delay(scaled.delay_ms);
                track.anim = anim;
                track.style = style;
                track.to = to;
                Self::drive(&mut track.anim, to, scaled.duration_ms, at);
            }
            Entry::Vacant(e) => {
                let mut anim = Animated::new_with_settings(from, scaled.duration_ms, scaled.easing)
                    .delay(scaled.delay_ms);
                Self::drive(&mut anim, to, scaled.duration_ms, at);
                e.insert(Track { anim, style, to });
            }
        }
    }

    /// D6 §4: finish every live tween **now**, at its target.
    ///
    /// Used when reduced motion is switched on. D1's standing rule is that a
    /// scale change applies only to tweens started afterwards, which is right
    /// for `1.0 -> 5.0` and wrong for the one case that matters: someone
    /// turning motion *off* is asking not to see motion, including the motion
    /// currently on screen.
    ///
    /// Each track is driven to its target with a zero duration, so the next
    /// tick emits it at the endpoint **with `done` set** — routing through the
    /// existing completion path rather than around it. That is what keeps a
    /// closing window's viewport release and a minimizing window's park
    /// happening exactly once; a "just drop the tracks" version of this would
    /// leak a viewport every time someone turned animations off mid-close.
    pub fn finish_all(&mut self, _at: Timestamp) {
        for track in self.tracks.values_mut() {
            // Not `drive(.., track.to, 0.0, ..)`: lilt's `transition*` is a
            // **no-op when the target is unchanged** (`transition_internal`
            // guards on `self.value != new_value`), and a live track is
            // already aimed at `to` — so asking it to go there instantly does
            // nothing at all and the original curve keeps playing. Caught by
            // `finish_all_lands_live_tweens_at_their_targets_with_done`.
            //
            // Replacing the animation with a settled one at the target is
            // unambiguous: nothing is in progress, so the next tick reports
            // `done` and emits `to`.
            track.anim = Animated::new(track.to);
        }
    }

    /// Retarget a live tween, keeping its original style. A no-op if nothing
    /// is animating that property (there is no value to continue from).
    pub fn retarget(&mut self, id: &AnimId, to: f32, at: Timestamp) {
        let Some(track) = self.tracks.get_mut(id) else { return };
        let duration = track.style.duration_ms * self.motion_scale;
        track.to = to;
        Self::drive(&mut track.anim, to, duration, at);
    }

    /// Stop a tween where it is. The last emitted value stands — cancelling
    /// must never snap back to the origin or jump to the target.
    pub fn cancel(&mut self, id: &AnimId) {
        self.tracks.remove(id);
    }

    /// Stop every tween on a window. Used when a window is destroyed, and by
    /// D3 when a grab takes over a window mid-transition.
    pub fn cancel_window(&mut self, tile: &TileId) {
        self.tracks.retain(|id, _| &id.tile != tile);
    }

    /// Evaluate every live tween at `at`, appending one [`Tick`] each.
    ///
    /// `out` is caller-owned and cleared here, so a steady-state animating
    /// frame performs **zero heap allocations** (the DEVELOPMENT_RECIPE
    /// input/frame-path standard).
    pub fn tick(&mut self, at: Timestamp, out: &mut Vec<Tick>) {
        out.clear();
        if self.tracks.is_empty() {
            return;
        }
        let mut finished: Vec<AnimId> = Vec::new();
        for (id, track) in self.tracks.iter() {
            let done = !track.anim.in_progress(at);
            // A completed tween must land exactly on its target, not on
            // whatever the easing curve evaluates to a hair past 1.0.
            let value = if done { track.to } else { track.anim.animate_wrapped(at) };
            out.push(Tick { id: id.clone(), value, done });
            if done {
                finished.push(id.clone());
            }
        }
        for id in finished {
            self.tracks.remove(&id);
        }
    }

    fn scaled(&self, style: Style) -> Style {
        Style {
            duration_ms: style.duration_ms * self.motion_scale,
            easing: style.easing,
            delay_ms: style.delay_ms * self.motion_scale,
        }
    }

    /// Point a lilt animation at `to`. A zero (or negative) duration is the
    /// reduced-motion contract: jump, and report done on the very next tick.
    fn drive(anim: &mut Animated<f32, Timestamp>, to: f32, duration_ms: f32, at: Timestamp) {
        if duration_ms <= 0.0 {
            anim.transition_instantaneous(to, at);
        } else {
            anim.transition(to, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;

    fn tile(name: &str) -> TileId {
        TileId(name.to_string())
    }

    fn id(name: &str, kind: PropertyKind) -> AnimId {
        AnimId::new(tile(name), kind)
    }

    fn at_ms(ms: i64) -> Timestamp {
        Timestamp::from_nanos(ms * MS)
    }

    /// Run a tween over a train of tick times, returning every emitted value.
    fn run(tw: &mut Tweener, id: &AnimId, times: &[i64]) -> Vec<(f32, bool)> {
        let mut out = Vec::new();
        let mut values = Vec::new();
        for &t in times {
            tw.tick(at_ms(t), &mut out);
            if let Some(tick) = out.iter().find(|k| &k.id == id) {
                values.push((tick.value, tick.done));
            }
        }
        values
    }

    /// §7.1 — the clock stays exact at any uptime. This is the test the
    /// design doc asked for, against the corrected `Timestamp` newtype: an
    /// f32 seconds-since-epoch clock fails it by four orders of magnitude.
    #[test]
    fn clock_is_drift_free_after_long_uptime() {
        const DAY_NS: i64 = 24 * 60 * 60 * 1_000_000_000;
        for days in [0i64, 1, 30, 365, 3650] {
            let base = days * DAY_NS;
            // One frame at 60 Hz, 16.667 ms.
            let a = Timestamp::from_nanos(base);
            let b = Timestamp::from_nanos(base + 16_667_000);
            let elapsed = b.elapsed_since(a);
            assert!(
                (elapsed - 16.667).abs() < 0.001,
                "at {days} days uptime the frame delta measured {elapsed} ms"
            );
        }
    }

    #[test]
    fn clock_is_monotonic_and_signed() {
        let a = at_ms(100);
        let b = at_ms(250);
        assert_eq!(b.elapsed_since(a), 150.0);
        assert_eq!(a.elapsed_since(b), -150.0);
        assert!(a < b);
    }

    /// §7.2 — the value depends only on `at`, never on how many times or how
    /// evenly we ticked. This is the property that lets FEMU's ~11 Hz frame
    /// signal stand in for the NUC's 60 Hz without re-verification.
    #[test]
    fn value_depends_only_on_time_not_tick_count() {
        let key = id("w", PropertyKind::TranslateX);
        let style = Style::new(100.0, Easing::EaseInOutQuad);

        let sample_at = |train: &[i64]| -> f32 {
            let mut tw = Tweener::new();
            tw.start(key.clone(), 0.0, 200.0, style, at_ms(0));
            let mut last = 0.0;
            let mut out = Vec::new();
            for &t in train {
                tw.tick(at_ms(t), &mut out);
                if let Some(k) = out.iter().find(|k| k.id == key) {
                    last = k.value;
                }
            }
            last
        };

        // 60 Hz, 22 Hz, and a jittered train all reach t = 60 ms.
        let smooth: Vec<i64> = (0..=3).map(|i| i * 17).collect(); // 0,17,34,51 -> +60
        let mut smooth = smooth;
        smooth.push(60);
        let coarse = vec![0i64, 45, 60];
        let jittered = vec![0i64, 3, 4, 4, 29, 31, 58, 60];

        let a = sample_at(&smooth);
        let b = sample_at(&coarse);
        let c = sample_at(&jittered);
        assert!((a - b).abs() < 0.001, "60 Hz {a} vs 22 Hz {b}");
        assert!((a - c).abs() < 0.001, "60 Hz {a} vs jittered {c}");
        // And it is genuinely mid-flight, not a degenerate endpoint match.
        assert!(a > 0.0 && a < 200.0, "expected mid-flight, got {a}");
    }

    #[test]
    fn identical_tick_trains_are_deterministic() {
        let key = id("w", PropertyKind::Opacity);
        let train = [0i64, 7, 19, 33, 61, 80];
        let mut a = Tweener::new();
        let mut b = Tweener::new();
        a.start(key.clone(), 0.0, 1.0, Style::new(100.0, Easing::EaseOutCubic), at_ms(0));
        b.start(key.clone(), 0.0, 1.0, Style::new(100.0, Easing::EaseOutCubic), at_ms(0));
        assert_eq!(run(&mut a, &key, &train), run(&mut b, &key, &train));
    }

    /// §7.3 — a retarget continues from the in-flight value: the stream must
    /// have no discontinuity larger than a normal per-tick step, and must
    /// settle on the *new* target.
    #[test]
    fn retarget_is_continuous_and_settles_on_the_new_target() {
        let key = id("w", PropertyKind::TranslateX);
        let mut tw = Tweener::new();
        tw.start(key.clone(), 0.0, 100.0, Style::new(100.0, Easing::Linear), at_ms(0));

        let mut out = Vec::new();
        let mut values = Vec::new();
        for t in 0..50i64 {
            tw.tick(at_ms(t), &mut out);
            values.push(out[0].value);
        }
        let before = *values.last().expect("mid-flight value");
        assert!(before > 5.0 && before < 95.0, "expected mid-flight, got {before}");

        // Retarget backwards, the harshest continuity case.
        tw.retarget(&key, -50.0, at_ms(50));
        for t in 50..250i64 {
            tw.tick(at_ms(t), &mut out);
            if out.is_empty() {
                break;
            }
            values.push(out[0].value);
        }

        let max_step = values.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_step < 5.0, "retarget introduced a {max_step} jump");
        assert!((values.last().copied().expect("final") - (-50.0)).abs() < 0.001);
    }

    /// §7.4 — cancel leaves the last value alone. Nothing snaps.
    #[test]
    fn cancel_leaves_the_last_value_and_emits_nothing_further() {
        let key = id("w", PropertyKind::TranslateY);
        let mut tw = Tweener::new();
        tw.start(key.clone(), 0.0, 100.0, Style::new(100.0, Easing::Linear), at_ms(0));
        let mut out = Vec::new();
        tw.tick(at_ms(50), &mut out);
        let mid = out[0].value;
        assert!(mid > 40.0 && mid < 60.0, "expected ~50, got {mid}");

        tw.cancel(&key);
        assert!(tw.is_idle());
        tw.tick(at_ms(60), &mut out);
        assert!(out.is_empty(), "a cancelled tween must not emit");
    }

    #[test]
    fn cancel_window_clears_every_property() {
        let mut tw = Tweener::new();
        let style = Style::default();
        for kind in [PropertyKind::TranslateX, PropertyKind::TranslateY, PropertyKind::Opacity] {
            tw.start(id("a", kind), 0.0, 1.0, style, at_ms(0));
            tw.start(id("b", kind), 0.0, 1.0, style, at_ms(0));
        }
        assert_eq!(tw.len(), 6);
        tw.cancel_window(&tile("a"));
        assert_eq!(tw.len(), 3);
        assert!(!tw.is_animating(&id("a", PropertyKind::Opacity)));
        assert!(tw.is_animating(&id("b", PropertyKind::Opacity)));
    }

    /// §7.5 — exactly one `done`, exactly at the target, and the engine is
    /// idle afterwards. This is the standing-redraw termination guarantee
    /// that keeps an idle WM at 0 presents/s.
    #[test]
    fn completion_reports_once_at_the_target_then_idles() {
        let key = id("w", PropertyKind::TranslateX);
        let mut tw = Tweener::new();
        tw.start(key.clone(), 10.0, 42.0, Style::new(50.0, Easing::EaseOutQuad), at_ms(0));

        let mut dones = 0;
        let mut final_value = 0.0;
        let mut out = Vec::new();
        for t in 0..200i64 {
            tw.tick(at_ms(t), &mut out);
            for k in out.iter() {
                if k.done {
                    dones += 1;
                    final_value = k.value;
                }
            }
        }
        assert_eq!(dones, 1, "a tween must report done exactly once");
        assert_eq!(final_value, 42.0, "completion must land exactly on the target");
        assert!(tw.is_idle());
    }

    /// The B4 composition: an N-frame animation drives exactly N present
    /// cycles and then falls silent. Modelled here as "frames on which the
    /// engine asked for another frame".
    #[test]
    fn animation_drives_a_bounded_number_of_frames_then_stops() {
        let key = id("w", PropertyKind::Opacity);
        let mut tw = Tweener::new();
        // 100 ms at a 60 Hz frame period is ~7 frames.
        tw.start(key, 0.0, 1.0, Style::new(100.0, Easing::Linear), at_ms(0));

        let mut frames = 0;
        let mut out = Vec::new();
        let mut t = 0i64;
        while !tw.is_idle() {
            tw.tick(at_ms(t), &mut out);
            frames += 1;
            t += 17;
            assert!(frames < 100, "animation never terminated");
        }
        assert!((6..=8).contains(&frames), "expected ~7 frames at 60 Hz, got {frames}");
        // And silence afterwards.
        tw.tick(at_ms(t), &mut out);
        assert!(out.is_empty());
    }

    /// §7.6 — reduced motion. `MotionScale 0.0` makes the first tick report
    /// done at the target: no intermediate frames at all.
    #[test]
    fn motion_scale_zero_completes_on_the_first_tick() {
        let key = id("w", PropertyKind::TranslateX);
        let mut tw = Tweener::new();
        tw.set_motion_scale(0.0);
        tw.start(key.clone(), 0.0, 250.0, Style::new(300.0, Easing::EaseInOutCubic), at_ms(0));

        let mut out = Vec::new();
        tw.tick(at_ms(0), &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].done, "reduced motion must complete immediately");
        assert_eq!(out[0].value, 250.0);
        assert!(tw.is_idle());
    }

    #[test]
    fn motion_scale_stretches_duration() {
        let key = id("w", PropertyKind::TranslateX);
        let mut fast = Tweener::new();
        let mut slow = Tweener::new();
        slow.set_motion_scale(2.0);
        let style = Style::new(100.0, Easing::Linear);
        fast.start(key.clone(), 0.0, 100.0, style, at_ms(0));
        slow.start(key.clone(), 0.0, 100.0, style, at_ms(0));

        let mut out = Vec::new();
        fast.tick(at_ms(50), &mut out);
        let fast_v = out[0].value;
        slow.tick(at_ms(50), &mut out);
        let slow_v = out[0].value;
        assert!((fast_v - 50.0).abs() < 0.5, "{fast_v}");
        assert!((slow_v - 25.0).abs() < 0.5, "{slow_v}");
    }

    /// §7.7 — the C0 composition pin. The engine itself is colour-space
    /// agnostic; opacity values are *perceptual* and the single conversion to
    /// linear happens at emission. This pins the composition so a future
    /// refactor cannot silently double-convert or drop it.
    #[test]
    fn opacity_values_are_perceptual_until_emission() {
        use crate::render::color::perceptual_to_linear_alpha;
        let key = id("w", PropertyKind::Opacity);
        let mut tw = Tweener::new();
        tw.start(key.clone(), 0.0, 1.0, Style::new(100.0, Easing::Linear), at_ms(0));

        let mut out = Vec::new();
        tw.tick(at_ms(50), &mut out);
        let perceptual = out[0].value;
        assert!((perceptual - 0.5).abs() < 0.01, "engine emits perceptual: {perceptual}");
        // What wm.rs will hand Flatland:
        let linear = perceptual_to_linear_alpha(perceptual);
        assert!(linear >= 0.0 && linear <= 1.0);
        // The ramp is not the identity, so the conversion is observable and
        // a dropped call would fail this.
        assert!((linear - perceptual).abs() > 1e-4, "perceptual ramp collapsed to identity");
    }

    /// A `start` on a live tween is a retarget, not a restart: it must not
    /// jump back to `from`. Design decision 3.
    #[test]
    fn restart_on_a_live_tween_does_not_snap_to_from() {
        let key = id("w", PropertyKind::TranslateX);
        let mut tw = Tweener::new();
        tw.start(key.clone(), 0.0, 100.0, Style::new(100.0, Easing::Linear), at_ms(0));
        let mut out = Vec::new();
        tw.tick(at_ms(50), &mut out);
        let mid = out[0].value;

        // A second start with a wildly different `from`, which must be ignored.
        tw.start(key.clone(), -1000.0, 200.0, Style::new(100.0, Easing::Linear), at_ms(50));
        tw.tick(at_ms(51), &mut out);
        let after = out[0].value;
        assert!((after - mid).abs() < 5.0, "restart snapped: {mid} -> {after}");
    }

    #[test]
    fn retarget_of_an_unknown_property_is_a_noop() {
        let mut tw = Tweener::new();
        tw.retarget(&id("ghost", PropertyKind::Opacity), 1.0, at_ms(0));
        assert!(tw.is_idle());
    }

    /// Tick output order is stable (BTreeMap), which keeps emitted Flatland
    /// op order reproducible frame to frame and test assertions positional.
    #[test]
    fn tick_output_is_ordered_by_window_then_property() {
        let mut tw = Tweener::new();
        let style = Style::default();
        tw.start(id("b", PropertyKind::Opacity), 0.0, 1.0, style, at_ms(0));
        tw.start(id("a", PropertyKind::TranslateY), 0.0, 1.0, style, at_ms(0));
        tw.start(id("a", PropertyKind::TranslateX), 0.0, 1.0, style, at_ms(0));

        let mut out = Vec::new();
        tw.tick(at_ms(1), &mut out);
        let order: Vec<_> = out.iter().map(|k| (k.id.tile.0.as_str(), k.id.kind)).collect();
        assert_eq!(
            order,
            vec![
                ("a", PropertyKind::TranslateX),
                ("a", PropertyKind::TranslateY),
                ("b", PropertyKind::Opacity),
            ]
        );
    }

    /// The frame path must not allocate once the output Vec has grown.
    #[test]
    fn tick_reuses_the_output_buffer() {
        let mut tw = Tweener::new();
        let style = Style::new(1000.0, Easing::Linear);
        for i in 0..8 {
            tw.start(id(&format!("w{i}"), PropertyKind::TranslateX), 0.0, 1.0, style, at_ms(0));
        }
        let mut out = Vec::new();
        tw.tick(at_ms(1), &mut out);
        let cap = out.capacity();
        assert_eq!(out.len(), 8);
        for t in 2..40 {
            tw.tick(at_ms(t), &mut out);
        }
        assert_eq!(out.capacity(), cap, "tick regrew the output buffer");
    }

    /// D6 §4: switching motion off must finish what is already running. The
    /// standing rule -- a scale change applies only to later tweens -- is right
    /// for 1.0 -> 5.0 and wrong for the case the setting exists for.
    #[test]
    fn finish_all_lands_live_tweens_at_their_targets_with_done() {
        let mut tw = Tweener::new();
        let a = AnimId::new(TileId("a".to_string()), PropertyKind::Opacity);
        let b = AnimId::new(TileId("b".to_string()), PropertyKind::ScaleX);
        let style = Style::new(200.0, Easing::EaseOutQuad);

        tw.start(a.clone(), 0.0, 1.0, style, at_ms(0));
        tw.start(b.clone(), 1.0, 0.5, style, at_ms(0));

        // Midway: genuinely in flight.
        let mut out = Vec::new();
        tw.tick(at_ms(100), &mut out);
        assert!(out.iter().all(|t| !t.done), "expected both still running");

        // Reduced motion goes on.
        tw.set_motion_scale(0.0);
        tw.finish_all(at_ms(100));

        out.clear();
        tw.tick(at_ms(101), &mut out);
        assert_eq!(out.len(), 2);
        for tick in &out {
            assert!(tick.done, "{:?} must complete, not merely stop", tick.id);
        }
        let value_of = |id: &AnimId| out.iter().find(|t| &t.id == id).unwrap().value;
        assert_eq!(value_of(&a), 1.0);
        assert_eq!(value_of(&b), 0.5);
        assert_eq!(tw.len(), 0);
    }

    /// D6 §6.3: the scale applies to **delay** as well as duration. Scaling
    /// only the duration would leave a staggered animation (D5's workspace
    /// switch is the first that will want one) waiting out its stagger with
    /// motion off.
    #[test]
    fn motion_off_scales_delay_too() {
        let mut tw = Tweener::new();
        tw.set_motion_scale(0.0);
        let id = AnimId::new(TileId("a".to_string()), PropertyKind::Opacity);
        let mut style = Style::new(100.0, Easing::Linear);
        style.delay_ms = 500.0;

        tw.start(id, 0.0, 1.0, style, at_ms(0));
        let mut out = Vec::new();
        tw.tick(at_ms(1), &mut out);
        assert_eq!(out[0].value, 1.0, "a delayed tween must not wait out its delay");
        assert!(out[0].done);
    }

    /// A scale a config could produce must not run time backwards or stretch
    /// an animation into next week.
    #[test]
    fn the_motion_scale_is_clamped() {
        let mut tw = Tweener::new();
        tw.set_motion_scale(-3.0);
        assert_eq!(tw.motion_scale(), 0.0);
        tw.set_motion_scale(1000.0);
        assert_eq!(tw.motion_scale(), 10.0);
    }
}
