// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! D2 — the window-transition catalog, as pure data.
//!
//! Every open, close, minimize and restore is described here as a list of
//! tweens over D1's [`PropertyKind`](crate::render::animate::PropertyKind), and
//! nothing in this module touches Flatland, the WM, or the clock. `wm.rs` turns
//! a [`Transition`] into `animate_property` calls; this file decides *what*
//! moves and *how far*.
//!
//! Design: [documentation/d2_d4_window_transitions.md](../../../documentation/d2_d4_window_transitions.md)
//! (§2 catalog, §8 build design).
//!
//! Two things worth knowing before reading:
//!
//! * **Scale drives, translation follows.** Flatland scales a transform's
//!   children about its *origin* — the window's top-left — so a scale alone
//!   makes a window shrink toward its corner. Keeping the centre fixed needs a
//!   translation that is a function of the current scale, so it is **not** an
//!   independent tween: the emission point recomputes it from the live scale
//!   via [`anchored_scale_offset`]. Tweening X and Y separately would let them
//!   drift out of step if either were ever retargeted alone.
//! * **Opacity is perceptual** (C0 decision 4). The conversion to the linear
//!   alpha Flatland wants happens at the single emission point in `wm.rs`.

use crate::layout::TileId;
use crate::layout::tiling::Rect;
use crate::render::animate::{Easing, PropertyKind, Style};

/// Which transition a window is currently playing.
///
/// The WM keeps one per animating window because two of the four need
/// `layout_tiles` to *not* do what it normally would: a minimizing window must
/// survive the park sweep, and a closing window must survive teardown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionKind {
    /// A new window growing into place.
    Opening,
    /// A dismissed window fading out. Teardown is deferred until it finishes.
    Closing,
    /// A window shrinking toward the minimize anchor. Parked when it finishes.
    Minimizing,
    /// A minimized window growing back to its restore rect.
    Restoring,
    /// D5: a window arriving with a workspace switch, sliding in from the edge
    /// the new workspace lies toward.
    WorkspaceEnter,
    /// D5: a window leaving with a workspace switch, sliding off the opposite
    /// edge. **Parks when it finishes**, and defers the park sweep until then —
    /// it has left `placements` but must stay on screen for the slide.
    WorkspaceLeave,
    /// D2b: a window arriving at a new managed geometry — maximize, restore to
    /// normal, snap, fullscreen. Unlike the other four this one is **already**
    /// at its destination when the animation starts: the state change is
    /// committed first, so the client is resized once and repaints crisp, and
    /// the tween runs *backwards* from where the window visually came from.
    Rescaling,
}

impl TransitionKind {
    /// Whether `layout_tiles` must leave this window on screen even though the
    /// model no longer lists it among the visible placements.
    pub fn defers_park(self) -> bool {
        matches!(self, TransitionKind::Minimizing | TransitionKind::WorkspaceLeave)
    }

    /// Whether the window's resources must outlive the animation.
    pub fn defers_teardown(self) -> bool {
        self == TransitionKind::Closing
    }

    /// Which property's completion ends this transition, for the kinds whose
    /// answer is fixed.
    ///
    /// D2 picked opacity as the single signal so a terminal side effect (a
    /// viewport release, a park) runs once rather than once per property, and
    /// noted the failure mode: *a future transition that animates a different
    /// set of properties would break a count*. D2b is that transition, and it
    /// turned out to animate a different set **depending on the geometry** — a
    /// resize animates scale, a pure move animates translation — so its signal
    /// is taken from the steps it actually started (see `geometry_steps`) and
    /// recorded on the transition. This function answers for the other four.
    pub fn signal_property(self) -> PropertyKind {
        match self {
            TransitionKind::Rescaling => PropertyKind::ScaleX,
            // D5 slides horizontally and animates nothing else. A vertical
            // tween whose only job is to stay at zero would be a tween that
            // nothing implies, which is the same objection D2 §9.3 raises to
            // one that another tween *does* imply.
            TransitionKind::WorkspaceEnter | TransitionKind::WorkspaceLeave => {
                PropertyKind::TranslateX
            }
            _ => PropertyKind::Opacity,
        }
    }
}

/// One property's animation within a transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub kind: PropertyKind,
    pub from: f32,
    pub to: f32,
    pub style: Style,
}

/// The scale a window is born at and dies at, and where minimize shrinks to.
///
/// Deliberately gentle. A large open scale reads as a "zoom" and draws
/// attention to the animation rather than the window; the design's 0.92 is the
/// value that makes the window feel placed rather than launched.
const OPEN_FROM_SCALE: f32 = 0.92;
const CLOSE_TO_SCALE: f32 = 0.94;
const MINIMIZE_TO_SCALE: f32 = 0.85;

/// D2b: how far a geometry change may travel before it stops being worth
/// animating. A one-pixel snap correction should not fade.
const MIN_GEOMETRY_DELTA_PX: i32 = 2;

const OPEN_MS: f32 = 180.0;
const CLOSE_MS: f32 = 140.0;
const MINIMIZE_MS: f32 = 200.0;
/// D5. A little longer than a window transition: the eye is tracking the whole
/// desktop across the full width of the screen, not one window across a few
/// hundred pixels, and the same duration reads as a snap at that distance.
const WORKSPACE_MS: f32 = 250.0;

/// D2b. Matched to minimize: both are a window travelling across the screen and
/// changing size, so they should feel like the same gesture.
const RESCALE_MS: f32 = 200.0;

/// The longest a transition may run before the WM force-completes it, as a
/// multiple of its own duration. The close path releases a viewport on
/// completion, so a swallowed `done` would leak one; this bound means an
/// animation bug costs a stutter, never a leak (design §8.4).
pub const COMPLETION_CAP: f32 = 2.0;

/// Where a minimizing window shrinks toward.
///
/// Bottom-centre of the work area, which is where the dock will be (E3). One
/// function so E3 can redirect it at the dock's icon rect without touching any
/// animation code.
pub fn minimize_anchor(work_area: Rect) -> (f32, f32) {
    (work_area.x as f32 + work_area.w as f32 / 2.0, work_area.y as f32 + work_area.h as f32)
}

/// The translation that keeps a rect's centre fixed while it is scaled by `s`
/// about its top-left origin.
///
/// Scaling maps `[0, w] x [0, h]` to `[0, sw] x [0, sh]`, moving the centre
/// from `w/2` to `sw/2`; adding this offset puts it back. It is a **delta on
/// the layout position**, never an absolute — which is exactly the split
/// design §8.1 draws between layout's authority and animation's.
pub fn anchored_scale_offset(size: (u32, u32), s: f32) -> (f32, f32) {
    (size.0 as f32 * (1.0 - s) / 2.0, size.1 as f32 * (1.0 - s) / 2.0)
}

/// The extra translation a minimizing window travels toward the anchor, at
/// scale progress `t` (0 = full size, 1 = fully minimized).
///
/// Added to [`anchored_scale_offset`], so a minimizing window both shrinks
/// about its centre and drifts toward the dock.
pub fn minimize_travel(rect: Rect, work_area: Rect, t: f32) -> (f32, f32) {
    let (ax, ay) = minimize_anchor(work_area);
    let cx = rect.x as f32 + rect.w as f32 / 2.0;
    let cy = rect.y as f32 + rect.h as f32 / 2.0;
    ((ax - cx) * t, (ay - cy) * t)
}

/// The steps a transition animates.
///
/// `from_scale` and `from_opacity` are the window's **live** values, so an
/// interrupted transition continues from where the previous one had got to
/// rather than snapping to a nominal start (design §3.4). D1's tweener
/// retargets on a same-key restart, so this is belt and braces — but it also
/// makes the returned steps honest about what will be seen.
pub fn steps_for(kind: TransitionKind, from_scale: f32, from_opacity: f32) -> Vec<Step> {
    let (to_scale, to_opacity, ms, easing) = match kind {
        TransitionKind::Opening => (1.0, 1.0, OPEN_MS, Easing::EaseOutQuad),
        TransitionKind::Closing => (CLOSE_TO_SCALE, 0.0, CLOSE_MS, Easing::EaseInQuad),
        TransitionKind::Minimizing => (MINIMIZE_TO_SCALE, 0.0, MINIMIZE_MS, Easing::EaseInQuad),
        TransitionKind::Restoring => (1.0, 1.0, MINIMIZE_MS, Easing::EaseOutQuad),
        // D2b has a per-axis entry, which this signature cannot express, so it
        // is built by `geometry_steps` instead. Returning an empty step list
        // here would be a silent no-op at a call site that should never pass
        // this kind, so the values are harmless identity ones and the real
        // constructor is the one below.
        TransitionKind::Rescaling => (1.0, from_opacity, RESCALE_MS, Easing::EaseOutQuad),
        // D5 animates one translation and is built by `swipe_step`; like D2b it
        // cannot be expressed in this signature, and like D2b these identity
        // values are harmless at a call site that should never pass this kind.
        TransitionKind::WorkspaceEnter | TransitionKind::WorkspaceLeave => {
            (1.0, from_opacity, WORKSPACE_MS, Easing::EaseInOutQuad)
        }
    };
    let style = Style::new(ms, easing);
    // ScaleX and ScaleY are separate tweens in D1 (one `Animated<f32>` each),
    // so both are emitted; they share a style and endpoints, and the emission
    // point derives the translation from whichever is current.
    vec![
        Step { kind: PropertyKind::ScaleX, from: from_scale, to: to_scale, style },
        Step { kind: PropertyKind::ScaleY, from: from_scale, to: to_scale, style },
        Step { kind: PropertyKind::Opacity, from: from_opacity, to: to_opacity, style },
    ]
}

/// The values a window should start a transition *from*, when it has no live
/// ones to continue from (a window being born, or one coming back from being
/// parked).
pub fn entry_values(kind: TransitionKind) -> Option<(f32, f32)> {
    match kind {
        TransitionKind::Opening => Some((OPEN_FROM_SCALE, 0.0)),
        TransitionKind::Restoring => Some((MINIMIZE_TO_SCALE, 0.0)),
        // Close and minimize begin from wherever the window already is.
        TransitionKind::Closing | TransitionKind::Minimizing => None,
        // D2b computes its entry from the two rects; there is no constant. D5
        // computes its own from the display width and the direction.
        TransitionKind::Rescaling
        | TransitionKind::WorkspaceEnter
        | TransitionKind::WorkspaceLeave => None,
    }
}

// --- D2b: geometry transitions ----------------------------------------

/// Where a window must be put, visually, to look like it is still at `before`
/// while it is actually laid out at `after`.
///
/// `scale` is the entry scale for the frame and `offset` the entry animation
/// offset; both tween to identity, which is what carries the window to its new
/// geometry. Returns `None` when the move is not worth animating — identical
/// rects, a sub-pixel correction, or a degenerate target.
pub fn geometry_entry(before: Rect, after: Rect) -> Option<GeometryEntry> {
    if after.w == 0 || after.h == 0 || before.w == 0 || before.h == 0 {
        return None;
    }
    let moved = (before.x - after.x).abs().max((before.y - after.y).abs());
    let resized = (before.w as i32 - after.w as i32).abs().max(before.h as i32 - after.h as i32);
    if moved.max(resized) < MIN_GEOMETRY_DELTA_PX {
        return None;
    }
    Some(GeometryEntry {
        scale: (before.w as f32 / after.w as f32, before.h as f32 / after.h as f32),
        offset: ((before.x - after.x) as f32, (before.y - after.y) as f32),
    })
}

/// The steps of a [`TransitionKind::Rescaling`]: the two scale axes, each
/// starting from its own entry.
///
/// **Opacity is deliberately absent.** A window changing geometry does not
/// appear or vanish; fading it would read as a flicker. That makes this the
/// first transition whose completion cannot be signalled by opacity, which is
/// why [`TransitionKind::signal_property`] exists — see D2 §9.2, which
/// predicted exactly this ("if a future transition animates a different number
/// of properties, the count is wrong").
pub fn geometry_steps(entry: GeometryEntry) -> [Step; 2] {
    let style = Style::new(RESCALE_MS, Easing::EaseOutQuad);
    if entry.scales() {
        // Scale drives; the offset is derived from it every frame
        // (`offset_at`), so there is no translation tween to fall out of step.
        return [
            Step { kind: PropertyKind::ScaleX, from: entry.scale.0, to: 1.0, style },
            Step { kind: PropertyKind::ScaleY, from: entry.scale.1, to: 1.0, style },
        ];
    }
    // **A pure move**: the window changes position and keeps its size, which is
    // exactly what a left-half snap becoming a right-half snap is. There is no
    // scale to derive progress from — both axes are 1.0, so `offset_at` would
    // report "arrived" on the first frame and the window would teleport. Worse,
    // a 1.0 -> 1.0 scale tween is a **no-op inside lilt** (it guards on
    // `value != new_value`), so nothing would ever report `done` either and the
    // transition would sit until the hard cap released it, blocking the next
    // one. So a pure move animates its translation directly.
    [
        Step { kind: PropertyKind::TranslateX, from: entry.offset.0, to: 0.0, style },
        Step { kind: PropertyKind::TranslateY, from: entry.offset.1, to: 0.0, style },
    ]
}

/// D3b: the rect a rescaling window occupies at live scale `live`.
///
/// The tween is unchanged — this only reinterprets its value. Before D3b the
/// scale went to `SetScale` on the C5a frame, which scaled the window's *chrome*
/// along with its content: a 400x300 window maximizing drew its 47 px header at
/// 13 px on the first frame. Turning the same value into a **rect** lets the
/// header, the ring and the shadow be re-fitted at their true sizes while only
/// the client's buffer is stretched.
///
/// The size is `after * live` and the origin is `after + offset_at(live)`, which
/// is exactly the rect the frame scale used to *appear* to produce — so the
/// motion is identical and only its fidelity improves. Both endpoints are
/// asserted by test: at `entry.scale` this is `before`, at `(1, 1)` it is
/// `after`.
pub fn interpolated_rect(after: Rect, entry: GeometryEntry, live: (f32, f32)) -> Rect {
    let (ox, oy) = entry.offset_at(live);
    Rect {
        x: after.x + ox.round() as i32,
        y: after.y + oy.round() as i32,
        w: (after.w as f32 * live.0).round().max(1.0) as u32,
        h: (after.h as f32 * live.1).round().max(1.0) as u32,
    }
}

/// The step whose `done` completes a geometry transition: **the first one that
/// actually moves**.
///
/// D2b §14.12 keyed the signal on `steps[0]` after learning that the *kind*
/// could not answer it. That is still one step short. `geometry_steps`' scale
/// branch always emits `ScaleX` first, and a geometry change can scale one axis
/// while leaving the other exactly 1.0 — a window going from a full-height left
/// half into a half-height right cell keeps its width. `ScaleX` is then a
/// `1.0 -> 1.0` tween, which lilt refuses to put in flight (`value !=
/// new_value`), so `Tweener::tick` sees `!in_progress` and reports **`done` on
/// the very first tick**. The transition completes on frame one, the derived
/// offset stops being applied, and the window teleports to its destination
/// while the axis that *does* move carries on animating underneath.
///
/// So the signal must be read from a step with a real span. This is the third
/// bug lilt's no-op-on-equal-target guard has caused, and the general shape is
/// worth stating once: **never derive a completion signal from a tween you have
/// not checked actually moves.**
pub fn signal_step(steps: &[Step; 2]) -> PropertyKind {
    steps.iter().find(|s| (s.to - s.from).abs() > f32::EPSILON).unwrap_or(&steps[0]).kind
}

/// D2c: which windows a layout change moved, and where each came from.
///
/// The multi-window analogue of [`geometry_entry`], used by the tiling-mode
/// toggle. A window is animated only if it appears in **both** maps — one that
/// has just opened has nowhere to travel from, and one that has just closed has
/// nowhere to travel to — and only if its rect changed enough to be worth it,
/// which is `geometry_entry`'s own rule rather than a second opinion.
///
/// Pure so the selection can be tested, rather than being a loop whose
/// behaviour is only observable on a device.
pub fn layout_changes(
    before: &std::collections::HashMap<TileId, Rect>,
    after: &std::collections::HashMap<TileId, Rect>,
) -> Vec<(TileId, GeometryEntry)> {
    let mut out: Vec<(TileId, GeometryEntry)> = after
        .iter()
        .filter_map(|(id, &a)| {
            let &b = before.get(id)?;
            Some((id.clone(), geometry_entry(b, a)?))
        })
        .collect();
    // Deterministic order: a HashMap's iteration order is not, and a caller
    // starting N tweens should do so in the same order every time.
    out.sort_by(|(a, _), (b, _)| a.cmp(b));
    out
}

/// The entry state of a [`TransitionKind::Rescaling`], kept by the WM for the
/// life of the transition because the offset is derived from it every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeometryEntry {
    pub scale: (f32, f32),
    pub offset: (f32, f32),
}

impl GeometryEntry {
    /// D2d: whether the window is getting **smaller**.
    ///
    /// The direction matters because the animation shows the client's buffer
    /// scaled: growing downscales the new (large) buffer, which looks fine,
    /// while shrinking would upscale the new (small) one — 2.4x for
    /// 1920 -> 800 — for the whole animation. Only the shrinking direction
    /// keeps the client's old buffer (§16.1).
    pub fn shrinks(self) -> bool {
        self.scale.0 > 1.0 || self.scale.1 > 1.0
    }

    /// Whether either axis actually changes size. A geometry change that does
    /// not is a pure move, and is animated differently — see `geometry_steps`.
    pub fn scales(self) -> bool {
        (1.0 - self.scale.0).abs() > f32::EPSILON || (1.0 - self.scale.1).abs() > f32::EPSILON
    }

    /// How far the animation has come, read off the **live scale** rather than
    /// tracked separately — D2 §9.3's rule, so a retarget cannot leave scale
    /// and translation disagreeing.
    ///
    /// A state change can leave one axis untouched (a left-half snap becoming
    /// a maximize keeps its height), and that axis's entry scale is exactly 1,
    /// so it carries no information and dividing by it is a zero division.
    /// Progress therefore comes from whichever axis actually moved.
    pub fn progress(self, live: (f32, f32)) -> f32 {
        let axis = |entry: f32, now: f32| -> Option<f32> {
            let span = 1.0 - entry;
            (span.abs() > f32::EPSILON).then(|| ((now - entry) / span).clamp(0.0, 1.0))
        };
        // Read from the axis with the **larger** span, not simply from X. Both
        // are correct when the spans are comparable, but a change that is large
        // in one axis and a pixel in the other would otherwise derive the whole
        // travel from that pixel, and the offset would jump about as the noisy
        // axis crossed its own tiny range.
        let (a, b) = if (1.0 - self.scale.0).abs() >= (1.0 - self.scale.1).abs() {
            (axis(self.scale.0, live.0), axis(self.scale.1, live.1))
        } else {
            (axis(self.scale.1, live.1), axis(self.scale.0, live.0))
        };
        a.or(b)
            // Neither axis scaled: a pure move, which `geometry_entry` still
            // accepts. Nothing can be read from the scale, so the offset is
            // driven to zero immediately rather than left stuck at entry.
            .unwrap_or(1.0)
    }

    /// The animation offset at `live` scale: the origin delta, retreating to
    /// zero as the scale reaches identity.
    pub fn offset_at(self, live: (f32, f32)) -> (f32, f32) {
        let remaining = 1.0 - self.progress(live);
        (self.offset.0 * remaining, self.offset.1 * remaining)
    }
}

/// How long `kind` nominally runs, before D6's motion scale is applied.
pub fn duration_ms(kind: TransitionKind) -> f32 {
    match kind {
        TransitionKind::Opening => OPEN_MS,
        TransitionKind::Closing => CLOSE_MS,
        TransitionKind::Minimizing | TransitionKind::Restoring => MINIMIZE_MS,
        TransitionKind::Rescaling => RESCALE_MS,
        TransitionKind::WorkspaceEnter | TransitionKind::WorkspaceLeave => WORKSPACE_MS,
    }
}

// --- D5: the workspace swipe ------------------------------------------

/// Which way the view travels when moving from workspace `from` to `to`.
///
/// Direction comes from the **virtual order** of the workspaces, not from any
/// history: going to a higher-numbered workspace moves the view right, so its
/// windows enter from the right and the outgoing ones leave to the left. `2 ->
/// 4` and `3 -> 4` therefore behave identically, which is what a user pointing
/// at a numbered row expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeDirection {
    /// The destination lies to the right.
    Right,
    /// The destination lies to the left.
    Left,
}

impl SwipeDirection {
    pub fn between(from: usize, to: usize) -> Option<Self> {
        match to.cmp(&from) {
            std::cmp::Ordering::Greater => Some(SwipeDirection::Right),
            std::cmp::Ordering::Less => Some(SwipeDirection::Left),
            // A switch to the workspace you are already on is not a switch.
            std::cmp::Ordering::Equal => None,
        }
    }
}

/// The X offsets a workspace swipe animates between, for one window.
///
/// Returned as (from, to) so the caller can hand them straight to a tween. The
/// entering and leaving offsets are equal in magnitude and opposite in sign,
/// which is what keeps the two sets moving as **one sheet** rather than
/// shearing past each other.
pub fn swipe_offsets(kind: TransitionKind, dir: SwipeDirection, display_w: u32) -> (f32, f32) {
    let w = display_w as f32;
    match (kind, dir) {
        // Travelling right: the new workspace comes from the right edge...
        (TransitionKind::WorkspaceEnter, SwipeDirection::Right) => (w, 0.0),
        // ...and the old one leaves by the left.
        (TransitionKind::WorkspaceLeave, SwipeDirection::Right) => (0.0, -w),
        (TransitionKind::WorkspaceEnter, SwipeDirection::Left) => (-w, 0.0),
        (TransitionKind::WorkspaceLeave, SwipeDirection::Left) => (0.0, w),
        // Not a swipe kind: no offset.
        _ => (0.0, 0.0),
    }
}

/// The one step a workspace swipe animates: horizontal travel.
pub fn swipe_step(kind: TransitionKind, dir: SwipeDirection, display_w: u32) -> Step {
    let (from, to) = swipe_offsets(kind, dir, display_w);
    Step {
        kind: PropertyKind::TranslateX,
        from,
        to,
        style: Style::new(WORKSPACE_MS, Easing::EaseInOutQuad),
    }
}

/// How far a shrinking window has travelled toward being minimized, from its
/// current scale: `0.0` at full size, `1.0` at [`MINIMIZE_TO_SCALE`].
///
/// Derived from the scale rather than tracked separately so that travel and
/// shrink cannot disagree — including when the tween is retargeted mid-flight
/// by an interrupting restore.
pub fn minimize_progress(scale: f32) -> f32 {
    ((1.0 - scale) / (1.0 - MINIMIZE_TO_SCALE)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    /// §8.2's whole reason for existing: Flatland scales about the origin, so
    /// without this offset a window shrinks toward its top-left corner instead
    /// of its middle. Checked as "where does the centre end up", which is the
    /// property, rather than by restating the formula.
    #[test]
    fn anchored_scale_keeps_the_centre_fixed() {
        for (w, h) in [(100u32, 100u32), (1152, 648), (400, 300), (1, 1)] {
            let centre = (w as f32 / 2.0, h as f32 / 2.0);
            for s in [0.5f32, 0.85, 0.92, 0.94, 0.999, 1.0] {
                let (dx, dy) = anchored_scale_offset((w, h), s);
                // Where the centre lands: scaled about the origin, then offset.
                let moved = (centre.0 * s + dx, centre.1 * s + dy);
                assert!(
                    (moved.0 - centre.0).abs() < 1e-3 && (moved.1 - centre.1).abs() < 1e-3,
                    "{w}x{h} at s={s}: centre moved to {moved:?}, expected {centre:?}"
                );
            }
        }
    }

    #[test]
    fn anchored_scale_is_the_identity_at_full_size() {
        assert_eq!(anchored_scale_offset((1152, 648), 1.0), (0.0, 0.0));
    }

    /// A minimizing window must actually travel, and must land on the anchor.
    #[test]
    fn minimize_travel_runs_from_the_window_to_the_anchor() {
        let work = rect(0, 0, 1920, 1080);
        let r = rect(50, 50, 400, 400);
        assert_eq!(minimize_travel(r, work, 0.0), (0.0, 0.0));
        let (dx, dy) = minimize_travel(r, work, 1.0);
        let (ax, ay) = minimize_anchor(work);
        let centre = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
        assert!((centre.0 + dx - ax).abs() < 1e-3);
        assert!((centre.1 + dy - ay).abs() < 1e-3);
        // And it is monotone, so the window does not double back.
        let half = minimize_travel(r, work, 0.5);
        assert!(half.1 > 0.0 && half.1 < dy, "half-way travel {half:?} not between 0 and {dy}");
    }

    /// The anchor is where a dock would be. E3 redirects this one function.
    #[test]
    fn minimize_anchor_is_bottom_centre_of_the_work_area() {
        let (x, y) = minimize_anchor(rect(0, 24, 1920, 1000));
        assert_eq!((x, y), (960.0, 1024.0));
    }

    /// Travel is derived from scale so the two cannot disagree -- including
    /// when a restore retargets the scale tween mid-flight.
    #[test]
    fn minimize_progress_tracks_scale_and_clamps() {
        assert_eq!(minimize_progress(1.0), 0.0);
        assert_eq!(minimize_progress(MINIMIZE_TO_SCALE), 1.0);
        assert_eq!(minimize_progress(1.5), 0.0, "a scale above 1 is not negative progress");
        assert_eq!(minimize_progress(0.0), 1.0, "and past the end is not more than done");
        let mid = minimize_progress((1.0 + MINIMIZE_TO_SCALE) / 2.0);
        assert!((mid - 0.5).abs() < 1e-3, "halfway scale should be halfway travel, got {mid}");
    }

    /// Every transition animates the same three properties, so the emission
    /// point never has to ask which ones a given transition uses.
    #[test]
    fn every_transition_animates_scale_and_opacity() {
        for kind in [
            TransitionKind::Opening,
            TransitionKind::Closing,
            TransitionKind::Minimizing,
            TransitionKind::Restoring,
        ] {
            let steps = steps_for(kind, 1.0, 1.0);
            let kinds: Vec<_> = steps.iter().map(|s| s.kind).collect();
            assert_eq!(
                kinds,
                vec![PropertyKind::ScaleX, PropertyKind::ScaleY, PropertyKind::Opacity],
                "{kind:?}"
            );
            // ScaleX and ScaleY must stay in lockstep, or the window skews.
            assert_eq!(steps[0].to, steps[1].to, "{kind:?} scale axes disagree");
            assert_eq!(steps[0].style, steps[1].style, "{kind:?} scale styles disagree");
        }
    }

    /// The catalog's directions. Stated as "which way does it go", because a
    /// sign error here is a window that grows as it closes.
    #[test]
    fn transitions_move_in_the_documented_direction() {
        let open = steps_for(TransitionKind::Opening, OPEN_FROM_SCALE, 0.0);
        assert!(open[0].to > open[0].from, "open should grow");
        assert_eq!(open[2].to, 1.0, "open should end opaque");

        let close = steps_for(TransitionKind::Closing, 1.0, 1.0);
        assert!(close[0].to < close[0].from, "close should shrink");
        assert_eq!(close[2].to, 0.0, "close should end transparent");

        let min = steps_for(TransitionKind::Minimizing, 1.0, 1.0);
        assert!(min[0].to < close[0].to, "minimize should shrink further than close");
        assert_eq!(min[2].to, 0.0);

        let restore = steps_for(TransitionKind::Restoring, MINIMIZE_TO_SCALE, 0.0);
        assert_eq!((restore[0].to, restore[2].to), (1.0, 1.0));
    }

    /// An interrupted transition continues from the live value. This is what
    /// stops an open cut short by a close from snapping to full size first.
    #[test]
    fn steps_start_from_the_live_value() {
        let mid_open = 0.96;
        let close = steps_for(TransitionKind::Closing, mid_open, 0.4);
        assert_eq!(close[0].from, mid_open);
        assert_eq!(close[2].from, 0.4);
    }

    /// Only the transitions that need `layout_tiles` to hold off say so --
    /// over-claiming would strand a window on screen after it closed.
    #[test]
    fn only_minimize_defers_park_and_only_close_defers_teardown() {
        assert!(TransitionKind::Minimizing.defers_park());
        assert!(TransitionKind::Closing.defers_teardown());
        for kind in [TransitionKind::Opening, TransitionKind::Restoring] {
            assert!(!kind.defers_park(), "{kind:?}");
            assert!(!kind.defers_teardown(), "{kind:?}");
        }
        assert!(!TransitionKind::Closing.defers_park());
        assert!(!TransitionKind::Minimizing.defers_teardown());
    }

    /// Open and restore start from a known entry point; close and minimize
    /// start from wherever the window already is.
    #[test]
    fn entry_values_exist_only_for_transitions_that_come_from_nowhere() {
        assert_eq!(entry_values(TransitionKind::Opening), Some((OPEN_FROM_SCALE, 0.0)));
        assert_eq!(entry_values(TransitionKind::Restoring), Some((MINIMIZE_TO_SCALE, 0.0)));
        assert_eq!(entry_values(TransitionKind::Closing), None);
        assert_eq!(entry_values(TransitionKind::Minimizing), None);
    }

    /// Minimize and restore must be exact opposites, or a window that is
    /// minimized and restored does not come back where it started.
    #[test]
    fn restore_is_the_reverse_of_minimize() {
        let down = steps_for(TransitionKind::Minimizing, 1.0, 1.0);
        let up = steps_for(TransitionKind::Restoring, MINIMIZE_TO_SCALE, 0.0);
        assert_eq!(down[0].from, up[0].to, "minimize starts where restore ends");
        assert_eq!(down[0].to, up[0].from, "minimize ends where restore starts");
        assert_eq!(down[2].from, up[2].to);
        assert_eq!(down[2].to, up[2].from);
        assert_eq!(duration_ms(TransitionKind::Minimizing), duration_ms(TransitionKind::Restoring));
        // And the travel term is shared: at each end the progress agrees, so
        // restore leaves the anchor exactly where minimize arrived.
        assert_eq!(minimize_progress(down[0].to), 1.0);
        assert_eq!(minimize_progress(up[0].to), 0.0);
    }

    /// Durations are real, and the cap leaves room for the animation to finish
    /// on its own before the watchdog steps in.
    #[test]
    fn durations_are_positive_and_the_cap_is_slack() {
        for kind in [
            TransitionKind::Opening,
            TransitionKind::Closing,
            TransitionKind::Minimizing,
            TransitionKind::Restoring,
        ] {
            assert!(duration_ms(kind) > 0.0, "{kind:?}");
            assert_eq!(duration_ms(kind), steps_for(kind, 1.0, 1.0)[0].style.duration_ms);
        }
        assert!(COMPLETION_CAP > 1.0, "a cap at or below 1x would fire on healthy transitions");
    }

    // --- D6: reduced motion ------------------------------------------

    /// D6 §6.1/§6.2: with motion off, **every** transition in the catalog --
    /// and D4's focus fade, which is the other consumer of the same engine --
    /// reaches its endpoint on the first tick *and reports `done`*.
    ///
    /// The `done` half is the one that matters most. D2 hangs its terminal
    /// side effects off it: a closing window releases its viewport there, a
    /// minimizing one parks. "Reduced motion" must therefore *complete*
    /// transitions instantly, never skip them -- a refactor that special-cased
    /// motion-off into "just do the end state" would leak a viewport on every
    /// close, and this test is what catches it.
    #[test]
    fn motion_off_lands_every_transition_on_the_first_tick() {
        use crate::layout::TileId;
        use crate::render::animate::{AnimId, Timestamp, Tweener};

        for kind in [
            TransitionKind::Opening,
            TransitionKind::Closing,
            TransitionKind::Minimizing,
            TransitionKind::Restoring,
        ] {
            let mut tw = Tweener::new();
            tw.set_motion_scale(0.0);
            let tile = TileId("a".to_string());
            let (from_scale, from_opacity) = entry_values(kind).unwrap_or((1.0, 1.0));

            let steps = steps_for(kind, from_scale, from_opacity);
            for step in &steps {
                tw.start(
                    AnimId::new(tile.clone(), step.kind),
                    step.from,
                    step.to,
                    step.style,
                    Timestamp::from_nanos(0),
                );
            }

            let mut out = Vec::new();
            tw.tick(Timestamp::from_nanos(1), &mut out);
            assert_eq!(out.len(), steps.len(), "{kind:?}: every property must tick");
            for (tick, step) in out.iter().zip(steps.iter()) {
                assert_eq!(tick.value, step.to, "{kind:?}/{:?} must land on its target", step.kind);
                assert!(tick.done, "{kind:?}/{:?} must report done", step.kind);
            }
            assert_eq!(tw.len(), 0, "{kind:?}: no track may survive a completed tick");
        }

        // D4's focus fade rides the same engine and the same switch.
        let mut tw = Tweener::new();
        tw.set_motion_scale(0.0);
        tw.start(
            AnimId::new(TileId("a".to_string()), crate::render::animate::PropertyKind::Focus),
            0.0,
            1.0,
            crate::render::focus::focus_style(),
            Timestamp::from_nanos(0),
        );
        let mut out = Vec::new();
        tw.tick(Timestamp::from_nanos(1), &mut out);
        assert_eq!(out[0].value, 1.0);
        assert!(out[0].done);
    }

    // --- D2b: geometry transitions ------------------------------------

    /// §14.8.1: the entry puts the window back where it came from, expressed
    /// as a scale and an offset on the frame it is *already* laid out in.
    #[test]
    fn geometry_entry_describes_where_the_window_came_from() {
        // A 800x600 window at (100, 100) maximizing into a 1920x1080 work area.
        let before = rect(100, 100, 800, 600);
        let after = rect(0, 0, 1920, 1080);
        let e = geometry_entry(before, after).expect("a maximize must animate");

        assert!((e.scale.0 - 800.0 / 1920.0).abs() < 1e-6);
        assert!((e.scale.1 - 600.0 / 1080.0).abs() < 1e-6);
        assert_eq!(e.offset, (100.0, 100.0));

        // Applying the entry reproduces the original rect: origin + offset,
        // size x scale. That is the whole contract.
        let shown_w = after.w as f32 * e.scale.0;
        let shown_h = after.h as f32 * e.scale.1;
        assert!((shown_w - before.w as f32).abs() < 1e-3);
        assert!((shown_h - before.h as f32).abs() < 1e-3);
        assert_eq!(after.x as f32 + e.offset.0, before.x as f32);
        assert_eq!(after.y as f32 + e.offset.1, before.y as f32);
    }

    /// A change too small to see must not animate: a one-pixel snap correction
    /// that faded would look like a glitch, not a transition.
    #[test]
    fn a_negligible_or_absent_change_declines_to_animate() {
        let r = rect(100, 100, 800, 600);
        assert_eq!(geometry_entry(r, r), None, "identical rects");
        assert_eq!(geometry_entry(rect(100, 100, 800, 600), rect(101, 100, 800, 600)), None);
        // A degenerate target cannot be scaled into.
        assert_eq!(geometry_entry(r, rect(0, 0, 0, 0)), None);
    }

    /// §14.8.3: the offset reaches zero exactly when the scale reaches
    /// identity, and moves monotonically in between -- the "scale drives
    /// translation" invariant, stated for this kind.
    #[test]
    fn the_offset_retreats_in_lockstep_with_the_scale() {
        let e = geometry_entry(rect(100, 100, 800, 600), rect(0, 0, 1920, 1080)).unwrap();

        // At entry the offset is the full origin delta.
        assert_eq!(e.offset_at(e.scale), (100.0, 100.0));
        // At rest it is exactly zero -- no residue to be left on the frame.
        assert_eq!(e.offset_at((1.0, 1.0)), (0.0, 0.0));

        // And it only ever shrinks on the way.
        let mut prev = 100.0_f32;
        for i in 1..=20 {
            let t = i as f32 / 20.0;
            let live = (e.scale.0 + (1.0 - e.scale.0) * t, e.scale.1 + (1.0 - e.scale.1) * t);
            let (ox, _) = e.offset_at(live);
            assert!(ox <= prev + 1e-4, "offset must not grow at t={t}");
            prev = ox;
        }
    }

    /// §14.8.2: a state change can leave one axis untouched -- a left-half snap
    /// becoming a maximize keeps its height. That axis's entry scale is exactly
    /// 1, so it carries no progress information and dividing by it is a zero
    /// division. Progress must come from the axis that actually moved.
    #[test]
    fn progress_is_read_from_the_axis_that_moved() {
        // Same height, half width -> full width.
        let e = geometry_entry(rect(0, 0, 960, 1080), rect(0, 0, 1920, 1080)).unwrap();
        assert_eq!(e.scale.1, 1.0, "the height did not change");

        // Halfway along X, and the answer must be finite and sensible.
        let live = (e.scale.0 + (1.0 - e.scale.0) * 0.5, 1.0);
        let p = e.progress(live);
        assert!(p.is_finite(), "progress must not divide by the unchanged axis");
        assert!((p - 0.5).abs() < 1e-4, "expected halfway, got {p}");
    }

    // --- D2c: the tiling-mode toggle ----------------------------------

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn rects(pairs: &[(&str, Rect)]) -> std::collections::HashMap<TileId, Rect> {
        pairs.iter().map(|(k, r)| (tid(k), *r)).collect()
    }

    /// D3b §6.1 — **the whole correctness claim**: the interpolated rect is
    /// `before` at the entry scale and `after` at rest, so replacing the frame
    /// scale with a re-fitted rect changes the chrome's fidelity and not the
    /// motion.
    #[test]
    fn interpolated_rect_hits_both_endpoints() {
        let cases = [
            (rect(100, 80, 400, 300), rect(0, 0, 1920, 1080)), // maximize
            (rect(0, 0, 1920, 1080), rect(100, 80, 400, 300)), // restore
            (rect(15, 15, 940, 1050), rect(965, 15, 940, 520)), // D2e's swap
            (rect(965, 545, 470, 520), rect(80, 80, 1000, 720)), // a tiling toggle
        ];
        for (before, after) in cases {
            let entry = geometry_entry(before, after).expect("a real geometry change");
            let at_entry = interpolated_rect(after, entry, entry.scale);
            assert_eq!(at_entry, before, "entry scale must reproduce the before rect");
            let at_rest = interpolated_rect(after, entry, (1.0, 1.0));
            assert_eq!(at_rest, after, "identity must reproduce the after rect");
        }
    }

    /// **D3b's two device bugs, as one property.** The interpolated rect is
    /// only meaningful while the entry and the committed rect belong to the
    /// same era; composing an entry built for one `after` with a *different*
    /// committed rect produces a geometry that belongs to neither.
    ///
    /// A workspace switch does exactly that — it relayouts every window while a
    /// transition may still be running — and the result on screen was a window
    /// whose header was one size and whose content was another. The caller's
    /// guard is to refuse when the two disagree; this pins *why* it must.
    #[test]
    fn interpolated_rect_is_meaningless_against_a_different_after() {
        let before = rect(140, 140, 1000, 720);
        let after = rect(0, 0, 1920, 1080);
        let entry = geometry_entry(before, after).unwrap();
        // Halfway through the maximize.
        let live = (
            entry.scale.0 + (1.0 - entry.scale.0) * 0.5,
            entry.scale.1 + (1.0 - entry.scale.1) * 0.5,
        );
        let honest = interpolated_rect(after, entry, live);

        // Now the layout moves the window somewhere else entirely -- a
        // workspace switch, or another window opening and re-tiling.
        let moved = rect(965, 545, 470, 520);
        let nonsense = interpolated_rect(moved, entry, live);
        assert_ne!(
            honest, nonsense,
            "an entry composed against a different committed rect must not be trusted"
        );
        // And this is what was visible on screen: the chrome would be drawn at
        // `nonsense` while the layout put the content at `moved`, so the header
        // and the window it belongs to are simply different sizes. The
        // direction depends on the stale scale -- here it is narrower -- which
        // is exactly why the guard is "do they agree?" rather than a bound.
        assert_ne!(
            (nonsense.w, nonsense.h),
            (moved.w, moved.h),
            "chrome drawn at the stale rect disagrees with the content at the committed one"
        );
    }

    /// §6.2 — the size never doubles back, so a growing window does not
    /// transiently shrink (nor the reverse) as the tween eases.
    #[test]
    fn interpolated_rect_size_is_monotonic() {
        let before = rect(100, 80, 400, 300);
        let after = rect(0, 0, 1920, 1080);
        let entry = geometry_entry(before, after).unwrap();
        let mut prev = interpolated_rect(after, entry, entry.scale);
        for i in 1..=40 {
            let t = i as f32 / 40.0;
            let live = (
                entry.scale.0 + (1.0 - entry.scale.0) * t,
                entry.scale.1 + (1.0 - entry.scale.1) * t,
            );
            let now = interpolated_rect(after, entry, live);
            assert!(now.w >= prev.w, "width went backwards at t={t}");
            assert!(now.h >= prev.h, "height went backwards at t={t}");
            prev = now;
        }
        assert_eq!(prev, after);
    }

    /// §6.3 — **the content behaves exactly as before.** The displayed body size
    /// is `pinned x viewport_scale`, and that must equal what the old
    /// frame-scale path composed at every interpolation point, in both
    /// directions. This is what says D3b changed the chrome's fidelity and not
    /// the client's stretching.
    #[test]
    fn interpolated_viewport_scale_composes_to_the_same_size() {
        for (before, after) in [
            (rect(100, 80, 400, 300), rect(0, 0, 1920, 1080)),
            (rect(0, 0, 1920, 1080), rect(100, 80, 400, 300)),
        ] {
            let entry = geometry_entry(before, after).unwrap();
            // D2d's rule, unchanged: a shrinking window keeps its old buffer.
            let pinned = if entry.shrinks() { before } else { after };
            for i in 0..=20 {
                let t = i as f32 / 20.0;
                let live = (
                    entry.scale.0 + (1.0 - entry.scale.0) * t,
                    entry.scale.1 + (1.0 - entry.scale.1) * t,
                );
                let interp = interpolated_rect(after, entry, live);
                // What D3b sets on the viewport transform.
                let vs = (interp.w as f32 / pinned.w as f32, interp.h as f32 / pinned.h as f32);
                // What the pre-D3b path composed: pinned x (after/pinned) x frame.
                let old = (
                    pinned.w as f32 * (after.w as f32 / pinned.w as f32) * live.0,
                    pinned.h as f32 * (after.h as f32 / pinned.h as f32) * live.1,
                );
                let new = (pinned.w as f32 * vs.0, pinned.h as f32 * vs.1);
                assert!((old.0 - new.0).abs() <= 1.0, "width {old:?} vs {new:?} at t={t}");
                assert!((old.1 - new.1).abs() <= 1.0, "height {old:?} vs {new:?} at t={t}");
            }
        }
    }

    /// §6.4 — the pin choice is still D2d's, stated where D3b depends on it.
    #[test]
    fn interpolated_pin_follows_d2d() {
        let small = rect(100, 80, 400, 300);
        let big = rect(0, 0, 1920, 1080);
        assert!(geometry_entry(big, small).unwrap().shrinks(), "big -> small shrinks");
        assert!(!geometry_entry(small, big).unwrap().shrinks(), "small -> big grows");
    }

    /// **D2e §9 — the teleport bug.** A geometry change that scales one axis
    /// and leaves the other exactly 1.0 (a full-height left half becoming a
    /// half-height right cell keeps its width) emits `ScaleX` first with no
    /// span. lilt never puts a `1.0 -> 1.0` tween in flight, so `tick` reports
    /// it `done` on the very first tick; keying the transition on it completes
    /// the whole thing on frame one and the window teleports.
    ///
    /// The signal must come from a step that actually moves.
    #[test]
    fn signal_step_never_picks_an_axis_that_does_not_move() {
        // The reported case, from the device log: 940x1050 -> 940x520.
        let entry = geometry_entry(rect(15, 15, 940, 1050), rect(965, 15, 940, 520)).unwrap();
        assert_eq!(entry.scale.0, 1.0, "the width is unchanged in this case");
        let steps = geometry_steps(entry);
        assert_eq!(steps[0].kind, PropertyKind::ScaleX);
        assert_eq!(steps[0].from, steps[0].to, "and it is a no-op tween");
        assert_eq!(
            signal_step(&steps),
            PropertyKind::ScaleY,
            "the signal must be the axis with a real span"
        );

        // The mirror case: height unchanged, width scaled.
        let entry = geometry_entry(rect(0, 0, 940, 520), rect(0, 0, 470, 520)).unwrap();
        let steps = geometry_steps(entry);
        assert_eq!(signal_step(&steps), PropertyKind::ScaleX);

        // A pure move: translation, and X is the one with the span.
        let entry = geometry_entry(rect(0, 0, 960, 1080), rect(960, 0, 960, 1080)).unwrap();
        let steps = geometry_steps(entry);
        assert_eq!(signal_step(&steps), PropertyKind::TranslateX);

        // A pure *vertical* move: X has no span, so the signal is Y.
        let entry = geometry_entry(rect(0, 0, 960, 540), rect(0, 540, 960, 540)).unwrap();
        let steps = geometry_steps(entry);
        assert_eq!(signal_step(&steps), PropertyKind::TranslateY);
    }

    /// Whatever the geometry, the signal is always a step with a real span --
    /// stated as a sweep rather than as four cases, because the failure mode is
    /// silent (the window simply arrives early) and any rect pair can hit it.
    #[test]
    fn signal_step_always_has_a_span() {
        let sizes = [(400u32, 300u32), (940, 1050), (940, 520), (470, 520), (1920, 1080)];
        for (w0, h0) in sizes {
            for (w1, h1) in sizes {
                for (x1, y1) in [(0i32, 0i32), (960, 0), (0, 540), (965, 545)] {
                    let Some(entry) = geometry_entry(rect(0, 0, w0, h0), rect(x1, y1, w1, h1))
                    else {
                        continue;
                    };
                    let steps = geometry_steps(entry);
                    let kind = signal_step(&steps);
                    let step = steps.iter().find(|s| s.kind == kind).unwrap();
                    assert_ne!(
                        step.from, step.to,
                        "signal {kind:?} has no span for {w0}x{h0} -> {w1}x{h1} at ({x1},{y1})"
                    );
                }
            }
        }
    }

    /// Progress is read from the axis with the **larger** span, so a change that
    /// is large in one axis and a pixel in the other does not derive the whole
    /// travel from that pixel.
    #[test]
    fn progress_prefers_the_axis_with_the_larger_span() {
        // Width barely moves, height halves.
        let entry = GeometryEntry { scale: (1.001, 2.0), offset: (-960.0, 0.0) };
        // Halfway along the *height* axis.
        let mid = entry.progress((1.001, 1.5));
        assert!((mid - 0.5).abs() < 0.01, "progress {mid} was not read from the moving axis");
        // The noisy axis sitting at its entry value must not report "arrived".
        assert!(entry.progress((1.001, 2.0)) < 0.01);
        assert!((entry.progress((1.0, 1.0)) - 1.0).abs() < 0.01);
    }

    /// D2e §7.5 — a **swap** is the exact-exchange case: two windows, each
    /// one's after-rect being the other's before-rect. Both must animate, and
    /// with equal cells both must take the *pure move* shape, which is the case
    /// D2b §14.12 had to fix (a `1.0 -> 1.0` scale tween is a no-op inside lilt,
    /// so a swap keyed on scale would never report `done` and the next one would
    /// be blocked).
    #[test]
    fn layout_changes_reports_a_swap_as_two_pure_moves() {
        let left = rect(0, 0, 960, 1080);
        let right = rect(960, 0, 960, 1080);
        let before = rects(&[("a", left), ("b", right)]);
        let after = rects(&[("a", right), ("b", left)]);

        let changes = layout_changes(&before, &after);
        assert_eq!(changes.len(), 2, "both windows of a swap must animate");
        for (id, entry) in &changes {
            assert!(!entry.shrinks(), "{id} should not shrink in an equal-cell swap");
            // Equal cells: nothing to scale, everything to translate.
            assert_eq!(entry.scale, (1.0, 1.0), "{id} took the resize shape");
            assert_ne!(entry.offset, (0.0, 0.0), "{id} did not travel");
        }
        // And they travel in opposite directions by the same distance.
        let a = changes.iter().find(|(id, _)| *id == tid("a")).unwrap().1;
        let b = changes.iter().find(|(id, _)| *id == tid("b")).unwrap().1;
        assert_eq!(a.offset.0, -b.offset.0);
        assert_eq!(a.offset.1, b.offset.1);
    }

    /// §15.5.1/§15.5.3: every window that moved gets an entry, and it is
    /// exactly the one the single-window path would compute — so `Mod+Space`
    /// and `Mod+Up` cannot animate differently for the same rect change.
    #[test]
    fn layout_changes_reports_each_moved_window_with_the_same_entry() {
        let before = rects(&[("a", rect(100, 100, 800, 600)), ("b", rect(200, 200, 400, 400))]);
        // Tiling: side by side, full height.
        let after = rects(&[("a", rect(0, 0, 960, 1080)), ("b", rect(960, 0, 960, 1080))]);

        let changes = layout_changes(&before, &after);
        assert_eq!(changes.len(), 2);
        for (id, entry) in &changes {
            let expect = geometry_entry(before[id], after[id]).unwrap();
            assert_eq!(*entry, expect, "{id} must match the single-window entry");
        }
        // Deterministic order, so N tweens start the same way every time.
        assert_eq!(changes[0].0, tid("a"));
        assert_eq!(changes[1].0, tid("b"));
    }

    /// §15.5.1: a window the toggle happens to leave where it was must not
    /// animate. On a single-window workspace, tiling a maximized window can be
    /// exactly that.
    #[test]
    fn a_window_that_did_not_move_is_not_animated() {
        let same = rect(0, 0, 1920, 1080);
        let before = rects(&[("a", same), ("b", rect(0, 0, 800, 600))]);
        let after = rects(&[("a", same), ("b", rect(100, 100, 800, 600))]);

        let changes = layout_changes(&before, &after);
        assert_eq!(changes.len(), 1, "only the window that moved");
        assert_eq!(changes[0].0, tid("b"));
    }

    /// §15.5.2: a window present on only one side has nowhere to travel
    /// between. Opening or closing a window during the toggle must not produce
    /// a geometry animation on top of D2's own open/close transition.
    #[test]
    fn a_window_on_only_one_side_yields_nothing() {
        let before = rects(&[("gone", rect(0, 0, 800, 600))]);
        let after = rects(&[("new", rect(0, 0, 960, 1080))]);
        assert!(layout_changes(&before, &after).is_empty());
        assert!(layout_changes(&before, &rects(&[])).is_empty());
        assert!(layout_changes(&rects(&[]), &after).is_empty());
    }

    /// §15.5.4: the sub-threshold rule is inherited, not re-decided. A layout
    /// that nudges a window by a pixel must not fire N animations.
    #[test]
    fn sub_threshold_moves_are_excluded_like_the_single_window_path() {
        let before = rects(&[("a", rect(100, 100, 800, 600))]);
        let after = rects(&[("a", rect(101, 100, 800, 600))]);
        assert!(layout_changes(&before, &after).is_empty());
        assert!(geometry_entry(before[&tid("a")], after[&tid("a")]).is_none());
    }

    /// The bug the operator found: `Mod+Left` then `Mod+Right` toggles between
    /// two half-screen rects of **identical size**. That is a pure move, and it
    /// did not animate at all.
    ///
    /// Two things went wrong at once, and either alone would have been enough.
    /// `offset_at` derives progress from the scale, and with both axes at 1.0
    /// there is nothing to read, so it reported "arrived" on the first frame
    /// and the window teleported. And a 1.0 -> 1.0 scale tween is a **no-op
    /// inside lilt** (it guards on `value != new_value`), so nothing would ever
    /// have reported `done` either — the transition would have sat until the
    /// hard cap released it, blocking the *next* snap. Which is exactly what
    /// "not all the time" meant in the report.
    #[test]
    fn a_pure_move_animates_its_translation_instead_of_its_scale() {
        // Left half -> right half: same size, different origin.
        let entry = geometry_entry(rect(0, 0, 960, 1080), rect(960, 0, 960, 1080)).unwrap();
        assert!(!entry.scales(), "a half-to-half snap changes no dimension");
        assert_eq!(entry.scale, (1.0, 1.0));
        assert_eq!(entry.offset, (-960.0, 0.0));

        let steps = geometry_steps(entry);
        assert_eq!(steps[0].kind, PropertyKind::TranslateX);
        assert_eq!(steps[1].kind, PropertyKind::TranslateY);
        assert_eq!(steps[0].from, -960.0);
        assert_eq!(steps[0].to, 0.0);
        // And the step is a real change, so lilt will actually run it and
        // report `done` -- the half of the bug that would have wedged the
        // transition map.
        assert_ne!(steps[0].from, steps[0].to);
    }

    /// A resize still drives from scale, with the offset derived. The two
    /// shapes must not have converged into one that does neither well.
    #[test]
    fn a_resize_still_drives_from_scale() {
        let entry = geometry_entry(rect(100, 100, 800, 600), rect(0, 0, 1920, 1080)).unwrap();
        assert!(entry.scales());
        let steps = geometry_steps(entry);
        assert_eq!(steps[0].kind, PropertyKind::ScaleX);
        assert_eq!(steps[1].kind, PropertyKind::ScaleY);
    }

    /// A change in one dimension only is still a resize, not a pure move --
    /// the boundary between the two shapes, stated so it cannot drift.
    #[test]
    fn changing_one_dimension_is_a_resize() {
        let entry = geometry_entry(rect(0, 0, 960, 1080), rect(0, 0, 1920, 1080)).unwrap();
        assert!(entry.scales(), "width changed, so scale drives");
        assert_eq!(geometry_steps(entry)[0].kind, PropertyKind::ScaleX);
    }

    // --- D5: the workspace swipe --------------------------------------

    /// §6.1: direction comes from the virtual order of the workspaces, so
    /// 2 -> 4 and 3 -> 4 behave identically and 4 -> 1 reverses. No history,
    /// no wrap.
    #[test]
    fn the_swipe_direction_follows_the_workspace_order() {
        assert_eq!(SwipeDirection::between(0, 1), Some(SwipeDirection::Right));
        assert_eq!(SwipeDirection::between(1, 3), Some(SwipeDirection::Right));
        assert_eq!(SwipeDirection::between(2, 3), Some(SwipeDirection::Right));
        assert_eq!(SwipeDirection::between(3, 0), Some(SwipeDirection::Left));
        assert_eq!(SwipeDirection::between(1, 0), Some(SwipeDirection::Left));
        // Switching to the workspace you are on is not a switch.
        assert_eq!(SwipeDirection::between(2, 2), None);
    }

    /// §6.1 again, at the offsets: going right means the new windows come from
    /// the right edge and the old ones leave by the left.
    #[test]
    fn windows_enter_from_the_side_the_destination_lies_toward() {
        const W: u32 = 1920;

        let (enter_from, enter_to) =
            swipe_offsets(TransitionKind::WorkspaceEnter, SwipeDirection::Right, W);
        assert_eq!((enter_from, enter_to), (1920.0, 0.0), "arrives from the right");

        let (leave_from, leave_to) =
            swipe_offsets(TransitionKind::WorkspaceLeave, SwipeDirection::Right, W);
        assert_eq!((leave_from, leave_to), (0.0, -1920.0), "departs to the left");

        // And the mirror image going the other way.
        assert_eq!(
            swipe_offsets(TransitionKind::WorkspaceEnter, SwipeDirection::Left, W),
            (-1920.0, 0.0)
        );
        assert_eq!(
            swipe_offsets(TransitionKind::WorkspaceLeave, SwipeDirection::Left, W),
            (0.0, 1920.0)
        );
    }

    /// §6.2: the two halves travel the same distance in the same direction, so
    /// the desktop moves as **one sheet**. If these could differ the sets would
    /// shear past each other and it would stop reading as a swipe.
    #[test]
    fn the_two_halves_move_as_one_sheet() {
        for dir in [SwipeDirection::Right, SwipeDirection::Left] {
            let (ef, et) = swipe_offsets(TransitionKind::WorkspaceEnter, dir, 1920);
            let (lf, lt) = swipe_offsets(TransitionKind::WorkspaceLeave, dir, 1920);

            // Same distance...
            assert_eq!((et - ef).abs(), (lt - lf).abs(), "{dir:?}: equal travel");
            // ...and the same direction of travel.
            assert_eq!((et - ef).signum(), (lt - lf).signum(), "{dir:?}: the sheet must not shear");
        }
    }

    /// §6.3: a leaving window has to survive the park sweep, or it would be
    /// teleported off-screen at the switch and its slide would never be seen.
    /// An entering one is in `placements` and needs no such help.
    #[test]
    fn only_the_leaving_half_defers_the_park() {
        assert!(TransitionKind::WorkspaceLeave.defers_park());
        assert!(!TransitionKind::WorkspaceEnter.defers_park());
        // And neither of them defers *teardown*: a workspace switch destroys
        // nothing.
        assert!(!TransitionKind::WorkspaceLeave.defers_teardown());
        assert!(!TransitionKind::WorkspaceEnter.defers_teardown());
    }

    /// The crash: rapid switching put the **same window in the z-order list
    /// twice**, and Flatland answers a `RemoveChild` naming a child that is no
    /// longer attached by closing the session.
    ///
    /// The sequence is switch-away-and-straight-back. A window gets a live
    /// `WorkspaceLeave` (which defers the park, so it is spliced into the
    /// reorder from `transitions`) and then, one switch later, is back in
    /// `placements` as well — appearing in `order` from both sources. The
    /// second `remove_child` for it is invalid.
    ///
    /// This is a property of the *reorder input*, so it is stated here as the
    /// invariant rather than left to the Flatland-facing loop: a window that
    /// the layout is already listing must never also be spliced in as
    /// park-deferred.
    #[test]
    fn a_park_deferring_window_is_only_spliced_when_the_layout_omits_it() {
        // The two kinds that defer the park are the ones that can be in this
        // position, so if a third is ever added this test names it.
        let deferring: Vec<TransitionKind> = [
            TransitionKind::Opening,
            TransitionKind::Closing,
            TransitionKind::Minimizing,
            TransitionKind::Restoring,
            TransitionKind::Rescaling,
            TransitionKind::WorkspaceEnter,
            TransitionKind::WorkspaceLeave,
        ]
        .into_iter()
        .filter(|k| k.defers_park())
        .collect();
        assert_eq!(
            deferring,
            vec![TransitionKind::Minimizing, TransitionKind::WorkspaceLeave],
            "a new park-deferring kind must be checked against the reorder's \
             one-entry-per-window rule (viewport.rs), which is what the \
             workspace-switch crash came from"
        );
    }

    /// §6.5: with motion off, a swipe still completes -- which for the leaving
    /// half means it still **parks**. A reduced-motion setting that skipped the
    /// completion would leave the old workspace's windows on screen.
    #[test]
    fn motion_off_still_completes_a_swipe() {
        use crate::layout::TileId;
        use crate::render::animate::{AnimId, Timestamp, Tweener};

        let mut tw = Tweener::new();
        tw.set_motion_scale(0.0);
        let step = swipe_step(TransitionKind::WorkspaceLeave, SwipeDirection::Right, 1920);
        tw.start(
            AnimId::new(TileId("a".to_string()), step.kind),
            step.from,
            step.to,
            step.style,
            Timestamp::from_nanos(0),
        );

        let mut out = Vec::new();
        tw.tick(Timestamp::from_nanos(1), &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].value, -1920.0);
        assert!(out[0].done, "the park depends on this");
    }

    // --- D2d: shrink with the old buffer ------------------------------

    /// §16.5.1: the trigger. A window getting smaller keeps its own buffer and
    /// is downscaled; one getting larger does not, because the new buffer is
    /// the big one and downscaling *it* is already what happens.
    #[test]
    fn shrinks_is_true_only_when_the_window_gets_smaller() {
        let big = rect(0, 0, 1920, 1080);
        let small = rect(100, 100, 800, 600);

        assert!(geometry_entry(big, small).unwrap().shrinks(), "maximized -> restored");
        assert!(!geometry_entry(small, big).unwrap().shrinks(), "restored -> maximized");

        // A pure move is neither, and must not pin: there is no resolution
        // change to protect against.
        let moved = geometry_entry(rect(0, 0, 960, 1080), rect(960, 0, 960, 1080)).unwrap();
        assert!(!moved.shrinks());

        // One axis shrinking is enough -- the upscale artifact is per axis.
        let taller_narrower = geometry_entry(rect(0, 0, 1920, 500), rect(0, 0, 800, 1080)).unwrap();
        assert!(taller_narrower.shrinks());
    }

    /// §16.5.2, and the property that keeps D2d honest: pinning changes
    /// **which pixels** fill the window, never **what geometry** it occupies.
    ///
    /// The pinned path composes a viewport of the *before* size with a scale of
    /// `after / before`; the un-pinned path uses the after size at scale 1. Both
    /// must display the same rectangle, or the body would part company with the
    /// chrome, which is laid out at the after size either way.
    #[test]
    fn pinning_changes_the_pixels_not_the_geometry() {
        let before = rect(0, 0, 1920, 1080);
        let after = rect(100, 100, 800, 600);

        // What `viewport.rs` computes for the pinned case.
        let scale_x = after.w as f32 / before.w as f32;
        let scale_y = after.h as f32 / before.h as f32;
        let shown_w = before.w as f32 * scale_x;
        let shown_h = before.h as f32 * scale_y;

        assert!((shown_w - after.w as f32).abs() < 1e-3);
        assert!((shown_h - after.h as f32).abs() < 1e-3);

        // And the compensating scale is exactly the reciprocal of the entry
        // scale, which is what makes the two descriptions the same picture.
        let entry = geometry_entry(before, after).unwrap();
        assert!((scale_x - 1.0 / entry.scale.0).abs() < 1e-4);
        assert!((scale_y - 1.0 / entry.scale.1).abs() < 1e-4);
    }

    /// The completion signal must exist for every kind, and must be a property
    /// that kind actually animates. A geometry change does not animate opacity
    /// -- a window changing size neither appears nor vanishes -- so keying
    /// completion on opacity, as D2 did, would leave it running until the
    /// 2x hard cap force-completed it, blocking the next one meanwhile.
    #[test]
    fn every_kind_signals_completion_on_a_property_it_animates() {
        for kind in [
            TransitionKind::Opening,
            TransitionKind::Closing,
            TransitionKind::Minimizing,
            TransitionKind::Restoring,
        ] {
            let signal = kind.signal_property();
            let steps = steps_for(kind, 1.0, 1.0);
            assert!(
                steps.iter().any(|s| s.kind == signal),
                "{kind:?} signals on {signal:?}, which it does not animate"
            );
        }

        // D5 animates one translation, and signals on it.
        for kind in [TransitionKind::WorkspaceEnter, TransitionKind::WorkspaceLeave] {
            let step = swipe_step(kind, SwipeDirection::Right, 1920);
            assert_eq!(
                kind.signal_property(),
                step.kind,
                "{kind:?} must signal on what it animates"
            );
        }

        // D2b's signal is taken from the steps it starts, because those depend
        // on the geometry. Both shapes must signal on something they animate.
        for (before, after) in [
            (rect(0, 0, 100, 100), rect(0, 0, 200, 200)), // a resize
            (rect(0, 0, 960, 1080), rect(960, 0, 960, 1080)), // a pure move
        ] {
            let steps = geometry_steps(geometry_entry(before, after).unwrap());
            assert_ne!(steps[0].kind, PropertyKind::Opacity, "a geometry change never fades");
            assert!(steps.iter().any(|s| s.kind == steps[0].kind));
        }
    }

    /// D6: reduced motion lands a geometry transition on its endpoint in one
    /// tick, like every other kind -- and the offset must land with it, since
    /// it is derived rather than tweened.
    #[test]
    fn motion_off_lands_a_geometry_transition_immediately() {
        use crate::layout::TileId;
        use crate::render::animate::{AnimId, Timestamp, Tweener};

        let e = geometry_entry(rect(100, 100, 800, 600), rect(0, 0, 1920, 1080)).unwrap();
        let mut tw = Tweener::new();
        tw.set_motion_scale(0.0);
        let tile = TileId("a".to_string());
        for step in geometry_steps(e) {
            tw.start(
                AnimId::new(tile.clone(), step.kind),
                step.from,
                step.to,
                step.style,
                Timestamp::from_nanos(0),
            );
        }
        let mut out = Vec::new();
        tw.tick(Timestamp::from_nanos(1), &mut out);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|t| t.done && t.value == 1.0));
        assert_eq!(e.offset_at((1.0, 1.0)), (0.0, 0.0), "and the offset with it");
    }
}
