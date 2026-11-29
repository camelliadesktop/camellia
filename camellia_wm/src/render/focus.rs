// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! D4 — what a window's **focus level** means for the surfaces that show focus.
//!
//! C5 signals focus with two co-located ring sets (accent and muted) whose
//! opacities are flipped, and C3 with two shadow strengths. Before D4 both were
//! derived from a `bool` on every layout pass. A crossfade needs the values in
//! between, so the bool becomes a level in `[0, 1]` and this module is the one
//! place that turns a level into surface values.
//!
//! Pure, because it is arithmetic over a number and two config values — the
//! Flatland calls live in `viewport.rs` and the tween in `wm.rs`.

use crate::render::animate::{Easing, Style};

/// The catalog's focus style (§2): short, and **linear**. A crossfade has no
/// arrival to ease into, and an eased dissolve reads as a stall in the middle.
pub const FOCUS_MS: f32 = 120.0;

pub fn focus_style() -> Style {
    Style::new(FOCUS_MS, Easing::Linear)
}

/// The two shadow strengths, as written in `[theme]` — **perceptual** (C0
/// decision 4), converted to linear once, here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowLevels {
    pub perceptual_focused: f32,
    pub perceptual_unfocused: f32,
}

/// What the surfaces should be set to at a given focus level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusVisuals {
    /// Opacity of C5's accent ring set.
    pub ring_focused: f32,
    /// Opacity of C5's muted ring set.
    pub ring_muted: f32,
    /// C3's shadow opacity, already **linear** and ready for `SetOpacity`.
    pub shadow_linear: f32,
}

/// Map a focus level to surface values. `level` is 0 (muted) to 1 (focused).
///
/// The ring pair is `(level, 1 - level)`. C5 §9.3.5 made the two bands'
/// **alpha planes byte-identical** exactly so this would be well defined: the
/// pair is the same shape in two colours, so a crossfade dissolves one hue into
/// the other rather than sliding a shape.
///
/// The shadow interpolates the two *perceptual* strengths and converts once.
/// Interpolating the linear values instead would put the fade's midpoint
/// visibly darker than half, which is the C0 decision-4 trap in miniature.
pub fn visuals(level: f32, shadow: ShadowLevels) -> FocusVisuals {
    let l = if level.is_nan() { 0.0 } else { level.clamp(0.0, 1.0) };
    let perceptual =
        shadow.perceptual_unfocused + (shadow.perceptual_focused - shadow.perceptual_unfocused) * l;
    FocusVisuals {
        ring_focused: l,
        ring_muted: 1.0 - l,
        shadow_linear: crate::render::color::perceptual_to_linear_alpha(perceptual),
    }
}

/// The level a window should rest at.
pub fn target_level(focused: bool) -> f32 {
    if focused { 1.0 } else { 0.0 }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::color::perceptual_to_linear_alpha;

    const SHADOW: ShadowLevels =
        ShadowLevels { perceptual_focused: 0.72, perceptual_unfocused: 0.55 };

    /// §11.6.1: the endpoints must reproduce exactly what C5 and C3 do today,
    /// or D4 with motion off (D6) is not byte-identical to the instant flip —
    /// which is the claim B8's goldens check.
    #[test]
    fn the_endpoints_are_exactly_todays_instant_values() {
        let focused = visuals(target_level(true), SHADOW);
        assert_eq!(
            (focused.ring_focused, focused.ring_muted),
            crate::render::ring::ring_opacity(true)
        );
        assert_eq!(
            focused.shadow_linear,
            crate::render::shadow::elevation_opacity(
                true,
                SHADOW.perceptual_focused,
                SHADOW.perceptual_unfocused
            )
        );

        let muted = visuals(target_level(false), SHADOW);
        assert_eq!(
            (muted.ring_focused, muted.ring_muted),
            crate::render::ring::ring_opacity(false)
        );
        assert_eq!(
            muted.shadow_linear,
            crate::render::shadow::elevation_opacity(
                false,
                SHADOW.perceptual_focused,
                SHADOW.perceptual_unfocused
            )
        );
    }

    /// §11.6.2: the pair moves monotonically and always sums to one, so no
    /// point in the fade leaves the ring dimmer than both endpoints.
    #[test]
    fn the_ring_pair_is_monotonic_and_sums_to_one() {
        let mut prev = visuals(0.0, SHADOW);
        for i in 1..=100 {
            let v = visuals(i as f32 / 100.0, SHADOW);
            assert!(v.ring_focused >= prev.ring_focused, "accent must not dip at {i}");
            assert!(v.ring_muted <= prev.ring_muted, "muted must not rise at {i}");
            assert!(
                (v.ring_focused + v.ring_muted - 1.0).abs() < 1e-6,
                "pair must sum to 1 at {i}"
            );
            prev = v;
        }
    }

    /// §11.6.3: the C0 decision-4 trap. The midpoint of the fade is the
    /// conversion of the *perceptual* midpoint — not the mean of the two
    /// linear values, which would be measurably darker.
    #[test]
    fn the_shadow_interpolates_perceptually_not_linearly() {
        let mid = visuals(0.5, SHADOW).shadow_linear;
        let perceptual_mid = perceptual_to_linear_alpha(
            (SHADOW.perceptual_focused + SHADOW.perceptual_unfocused) / 2.0,
        );
        assert!((mid - perceptual_mid).abs() < 1e-6);

        let linear_mid = (perceptual_to_linear_alpha(SHADOW.perceptual_focused)
            + perceptual_to_linear_alpha(SHADOW.perceptual_unfocused))
            / 2.0;
        assert!(
            (mid - linear_mid).abs() > 1e-4,
            "if these agree the test proves nothing; perceptual and linear must differ here"
        );
    }

    /// A level outside the range, or NaN, must not produce an opacity Flatland
    /// will reject — the tween is clamped at the engine but a config or a
    /// future caller need not be.
    #[test]
    fn out_of_range_levels_are_clamped() {
        for level in [-1.0, 2.0, f32::NAN] {
            let v = visuals(level, SHADOW);
            assert!((0.0..=1.0).contains(&v.ring_focused), "{level}");
            assert!((0.0..=1.0).contains(&v.ring_muted), "{level}");
            assert!((0.0..=1.0).contains(&v.shadow_linear), "{level}");
        }
    }

    #[test]
    fn the_style_is_short_and_linear() {
        let s = focus_style();
        assert_eq!(s.duration_ms, FOCUS_MS);
        assert_eq!(s.easing, Easing::Linear);
        assert_eq!(s.delay_ms, 0.0);
    }

    // --- the level's behaviour over the tweener ------------------------

    use crate::layout::TileId;
    use crate::render::animate::{AnimId, PropertyKind, Timestamp, Tweener};

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn at_ms(ms: i64) -> Timestamp {
        Timestamp::from_nanos(ms * 1_000_000)
    }

    /// §11.6.5, and the catalog's "no ring stuck half-faded" clause. Ten
    /// alternating focus changes must leave exactly one window heading for
    /// focused and the other for muted -- never both mid-fade, and never one
    /// stranded at a value it was interrupted at.
    ///
    /// This is really a statement about D1's retargeting: each flip restarts
    /// the same `(window, Focus)` track from its live value rather than
    /// queueing, so the terminal state depends only on the *last* flip.
    #[test]
    fn a_focus_ping_pong_settles_with_exactly_one_window_focused() {
        let mut tw = Tweener::new();
        let (a, b) = (tid("a"), tid("b"));
        let mut out = Vec::new();

        for i in 0..10 {
            // Alternate focus, 20 ms apart -- well inside the 120 ms fade, so
            // every flip interrupts the one before it.
            let (focused, unfocused) = if i % 2 == 0 { (&a, &b) } else { (&b, &a) };
            let t = at_ms(i * 20);
            tw.tick(t, &mut out);
            tw.start(AnimId::new(focused.clone(), PropertyKind::Focus), 0.5, 1.0, focus_style(), t);
            tw.start(
                AnimId::new(unfocused.clone(), PropertyKind::Focus),
                0.5,
                0.0,
                focus_style(),
                t,
            );
        }

        // Long after the last flip, both tracks have landed.
        let end = at_ms(10 * 20 + FOCUS_MS as i64 + 1);
        out.clear();
        tw.tick(end, &mut out);

        // The last flip (i = 9) focused b.
        let final_of = |id: &TileId| out.iter().find(|k| k.id.tile == *id).map(|k| k.value);
        assert_eq!(final_of(&b), Some(1.0), "the last-focused window ends fully focused");
        assert_eq!(final_of(&a), Some(0.0), "every other window ends fully muted");
        assert!(!tw.is_animating(&AnimId::new(a, PropertyKind::Focus)), "no track left running");
        assert!(!tw.is_animating(&AnimId::new(b, PropertyKind::Focus)));
    }

    /// A fade interrupted at its midpoint must continue from where it is, not
    /// jump. The visible symptom of getting this wrong is a ring that flashes
    /// to full accent before fading back out.
    #[test]
    fn an_interrupted_fade_continues_from_the_live_value() {
        let mut tw = Tweener::new();
        let id = AnimId::new(tid("a"), PropertyKind::Focus);
        let mut out = Vec::new();

        tw.start(id.clone(), 0.0, 1.0, focus_style(), at_ms(0));
        tw.tick(at_ms(FOCUS_MS as i64 / 2), &mut out);
        let midway = out[0].value;
        assert!(midway > 0.1 && midway < 0.9, "expected a genuine midpoint, got {midway}");

        // Reverse from the live value.
        tw.start(id.clone(), midway, 0.0, focus_style(), at_ms(FOCUS_MS as i64 / 2));
        out.clear();
        tw.tick(at_ms(FOCUS_MS as i64 / 2 + 1), &mut out);
        let next = out[0].value;
        assert!(
            (next - midway).abs() < 0.1,
            "a reversal must continue from {midway}, not jump to {next}"
        );
        assert!(next <= midway, "and it must be heading back down");
    }
}
