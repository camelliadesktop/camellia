// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! E3: the auto-hide state machine for a shell surface (the dock).
//!
//! Pure and timestamp-driven, like `store.rs` and D1: every input carries
//! `now` in milliseconds and the machine never reads a clock. The window
//! manager feeds it pointer samples, the per-layout overlap answer, whether
//! the surface has a popup open, and whether a fullscreen window has focus;
//! it answers with a **transition** ([`Visible`]) when one is due and `None`
//! otherwise, so a pointer sample at rest costs a few comparisons and no
//! allocation. Timers are exposed as [`Autohide::next_deadline`] -- the WM
//! arms one `fasync::Timer` at that instant (B11's rule: arm, never poll).
//!
//! Rules, in priority order (design SS5.2):
//!
//! 1. `Never`: always shown.
//! 2. A *stay reason* keeps a shown surface shown: the pointer inside it
//!    (its rect extended to the screen edge, so the margin band counts), a
//!    popup of its open, or -- under `Dodge` -- nothing overlapping it.
//! 3. *Reveal*: the pointer within [`REVEAL_EDGE_PX`] of the anchored edge,
//!    anywhere along it, for [`REVEAL_DELAY_MS`] continuously. The delay is what keeps
//!    a drag to the bottom snap zone from revealing it. Suppressed while the
//!    focused window is fullscreen (SS5.4).
//! 4. *Hide*: no stay reason for [`HIDE_DELAY_MS`]. The delay is what keeps a
//!    window drag passing over the dock from flickering it.

use super::shell::{Anchor, Autohide as Policy};
use super::tiling::Rect;

pub type Millis = i64;

/// How long the pointer must press the edge before a hidden surface shows.
pub const REVEAL_DELAY_MS: Millis = 150;
/// How long after the last stay reason ends before a shown surface hides.
pub const HIDE_DELAY_MS: Millis = 400;
/// How close to the screen edge counts as pressing it.
pub const REVEAL_EDGE_PX: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visible {
    Shown,
    Hidden,
}

#[derive(Clone, Debug)]
pub struct Autohide {
    policy: Policy,
    anchor: Anchor,
    /// The surface's *shown* rect and the display it is placed against.
    /// `None` until the surface has been placed; nothing hides or reveals
    /// before then.
    placed: Option<(Rect, Rect)>,
    state: Visible,
    edge_since: Option<Millis>,
    pointer_inside: bool,
    popup_open: bool,
    overlapped: bool,
    fullscreen: bool,
    /// When the last stay reason ended, while shown.
    left_at: Option<Millis>,
}

impl Autohide {
    pub fn new(policy: Policy, anchor: Anchor) -> Self {
        Self {
            policy,
            anchor,
            placed: None,
            // A hiding policy starts hidden: the first thing a `Dodge` layout
            // or an edge press does is show it, and starting shown would slide
            // a dock out from under the window that was already there.
            state: if policy.hides() { Visible::Hidden } else { Visible::Shown },
            edge_since: None,
            pointer_inside: false,
            popup_open: false,
            overlapped: false,
            fullscreen: false,
            left_at: None,
        }
    }

    pub fn state(&self) -> Visible {
        self.state
    }

    /// A config change. `Never` shows at once; a switch *into* a hiding
    /// policy re-evaluates from the current observations.
    pub fn set_policy(&mut self, policy: Policy, anchor: Anchor, now: Millis) -> Option<Visible> {
        self.policy = policy;
        self.anchor = anchor;
        self.edge_since = None;
        self.evaluate(now)
    }

    /// The surface was (re)placed: its shown rect, and the display.
    pub fn set_placement(&mut self, shown: Rect, display: Rect) {
        self.placed = Some((shown, display));
    }

    /// The offset that takes the shown rect fully off screen along its
    /// anchored axis: depth plus margin, outward. `(0, 0)` until placed.
    pub fn hidden_offset(&self) -> (i32, i32) {
        let Some((r, d)) = self.placed else { return (0, 0) };
        match self.anchor {
            Anchor::Bottom => (0, d.y + d.h as i32 - r.y),
            Anchor::Top => (0, -(r.y + r.h as i32 - d.y)),
            Anchor::Left => (-(r.x + r.w as i32 - d.x), 0),
            Anchor::Right => (d.x + d.w as i32 - r.x, 0),
            Anchor::Fill | Anchor::Center => (0, 0),
        }
    }

    pub fn observe_pointer(&mut self, x: i32, y: i32, now: Millis) -> Option<Visible> {
        let Some((r, d)) = self.placed else { return None };
        // The pointer can be reported *on* the display's far edge -- FEMU
        // hands the WM `y = 1080` on a 1080-row display -- and a half-open
        // edge band never contains that. Clamp into the display first; a
        // sample past the edge is a press on it, which is the whole point.
        let x = x.clamp(d.x, d.x + d.w as i32 - 1);
        let y = y.clamp(d.y, d.y + d.h as i32 - 1);
        let inside = contains(extended_to_edge(r, d, self.anchor), x, y);
        let at_edge = self.at_edge(r, d, x, y);
        self.pointer_inside = inside;
        match (at_edge, self.edge_since) {
            (true, None) => self.edge_since = Some(now),
            (false, Some(_)) => self.edge_since = None,
            _ => {}
        }
        self.evaluate(now)
    }

    /// Per layout pass: does any window on the active workspace overlap the
    /// shown rect? Only `Dodge` reads it, but it is recorded regardless so a
    /// policy switch has a current answer.
    pub fn observe_overlap(&mut self, overlapped: bool, now: Millis) -> Option<Visible> {
        self.overlapped = overlapped;
        self.evaluate(now)
    }

    pub fn observe_popups(&mut self, open: bool, now: Millis) -> Option<Visible> {
        self.popup_open = open;
        self.evaluate(now)
    }

    /// Whether the focused window is fullscreen: reveal is suppressed, since
    /// the surface would slide in *under* it (design SS5.4).
    pub fn observe_fullscreen(&mut self, fullscreen: bool, now: Millis) -> Option<Visible> {
        self.fullscreen = fullscreen;
        self.evaluate(now)
    }

    /// Timers only. Called when [`Self::next_deadline`] passes.
    pub fn tick(&mut self, now: Millis) -> Option<Visible> {
        self.evaluate(now)
    }

    /// When the WM should call [`Self::tick`] next, if a delay is running.
    pub fn next_deadline(&self) -> Option<Millis> {
        if self.policy == Policy::Never {
            return None;
        }
        match self.state {
            Visible::Hidden => self.edge_since.map(|t| t + REVEAL_DELAY_MS),
            Visible::Shown => self.left_at.map(|t| t + HIDE_DELAY_MS),
        }
    }

    /// The reasons a surface stays (or becomes) shown. The pointer being
    /// inside counts only while shown: a hidden surface has no pixels there,
    /// and counting it would let the edge press skip its delay.
    fn stay(&self) -> bool {
        (self.pointer_inside && self.state == Visible::Shown)
            || self.popup_open
            || (self.policy == Policy::Dodge && !self.overlapped)
    }

    fn evaluate(&mut self, now: Millis) -> Option<Visible> {
        if self.placed.is_none() {
            return None;
        }
        let want = if self.policy == Policy::Never {
            self.left_at = None;
            Visible::Shown
        } else {
            match self.state {
                Visible::Hidden => {
                    let pressed = self
                        .edge_since
                        .is_some_and(|t| now - t >= REVEAL_DELAY_MS && !self.fullscreen);
                    // A stay reason that is true while hidden (overlap
                    // cleared, a popup opened) shows it without an edge press.
                    if pressed || self.stay() { Visible::Shown } else { Visible::Hidden }
                }
                Visible::Shown => {
                    if self.stay() {
                        self.left_at = None;
                        Visible::Shown
                    } else {
                        let left = *self.left_at.get_or_insert(now);
                        if now - left >= HIDE_DELAY_MS { Visible::Hidden } else { Visible::Shown }
                    }
                }
            }
        };
        if want != self.state {
            self.state = want;
            self.edge_since = None;
            // A freshly shown surface starts its hide clock only once a stay
            // reason actually ends; a freshly hidden one holds no clock.
            self.left_at = None;
            Some(want)
        } else {
            None
        }
    }

    /// Pressing the anchored screen edge, anywhere along it. The whole edge
    /// rather than the pill's own span: on FEMU the first hand pass found
    /// the pointer parked at the bottom of the screen *beside* a hidden
    /// dock, doing nothing -- the span rule was correct and unguessable,
    /// which is worse than wrong. macOS reveals along the whole edge too.
    fn at_edge(&self, _r: Rect, d: Rect, x: i32, y: i32) -> bool {
        let inside_x = x >= d.x && x < d.x + d.w as i32;
        let inside_y = y >= d.y && y < d.y + d.h as i32;
        match self.anchor {
            Anchor::Bottom => {
                inside_x && y >= d.y + d.h as i32 - REVEAL_EDGE_PX && y < d.y + d.h as i32
            }
            Anchor::Top => inside_x && y >= d.y && y < d.y + REVEAL_EDGE_PX,
            Anchor::Left => inside_y && x >= d.x && x < d.x + REVEAL_EDGE_PX,
            Anchor::Right => {
                inside_y && x >= d.x + d.w as i32 - REVEAL_EDGE_PX && x < d.x + d.w as i32
            }
            Anchor::Fill | Anchor::Center => false,
        }
    }
}

/// The shown rect grown to the screen edge, so the margin band between the
/// pill and the edge counts as "inside" -- the pointer that just revealed the
/// dock is sitting there.
fn extended_to_edge(r: Rect, d: Rect, anchor: Anchor) -> Rect {
    match anchor {
        Anchor::Bottom => {
            Rect { x: r.x, y: r.y, w: r.w, h: (d.y + d.h as i32 - r.y).max(0) as u32 }
        }
        Anchor::Top => Rect { x: r.x, y: d.y, w: r.w, h: (r.y + r.h as i32 - d.y).max(0) as u32 },
        Anchor::Left => Rect { x: d.x, y: r.y, w: (r.x + r.w as i32 - d.x).max(0) as u32, h: r.h },
        Anchor::Right => Rect { x: r.x, y: r.y, w: (d.x + d.w as i32 - r.x).max(0) as u32, h: r.h },
        Anchor::Fill | Anchor::Center => r,
    }
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w as i32 && y < r.y + r.h as i32
}

/// Whether any of `windows` intersects `dock` -- `Dodge`'s question, asked
/// once per layout pass over the active workspace's non-minimized rects.
pub fn overlaps(dock: Rect, windows: impl IntoIterator<Item = Rect>) -> bool {
    windows.into_iter().any(|w| {
        w.w > 0
            && w.h > 0
            && dock.w > 0
            && dock.h > 0
            && w.x < dock.x + dock.w as i32
            && dock.x < w.x + w.w as i32
            && w.y < dock.y + dock.h as i32
            && dock.y < w.y + w.h as i32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: Rect = Rect { x: 0, y: 0, w: 1920, h: 1080 };
    // A 600x64 pill, 8 px above the bottom edge.
    const DOCK: Rect = Rect { x: 660, y: 1080 - 72, w: 600, h: 64 };

    fn machine(policy: Policy) -> Autohide {
        let mut m = Autohide::new(policy, Anchor::Bottom);
        m.set_placement(DOCK, D);
        m
    }

    #[test]
    fn never_is_always_shown_and_has_no_deadline() {
        let mut m = machine(Policy::Never);
        assert_eq!(m.state(), Visible::Shown);
        assert_eq!(m.observe_overlap(true, 0), None);
        assert_eq!(m.observe_pointer(0, 0, 10), None);
        assert_eq!(m.tick(100_000), None);
        assert_eq!(m.next_deadline(), None);
        assert_eq!(m.state(), Visible::Shown);
    }

    #[test]
    fn hiding_policies_start_hidden_and_never_starts_shown() {
        assert_eq!(machine(Policy::Always).state(), Visible::Hidden);
        assert_eq!(machine(Policy::Dodge).state(), Visible::Hidden);
        assert_eq!(machine(Policy::Never).state(), Visible::Shown);
    }

    #[test]
    fn an_edge_press_reveals_after_the_full_delay() {
        let mut m = machine(Policy::Always);
        assert_eq!(m.observe_pointer(900, 1079, 0), None);
        assert_eq!(m.next_deadline(), Some(REVEAL_DELAY_MS));
        assert_eq!(m.tick(REVEAL_DELAY_MS - 1), None);
        assert_eq!(m.tick(REVEAL_DELAY_MS), Some(Visible::Shown));
        assert_eq!(m.state(), Visible::Shown);
    }

    #[test]
    fn leaving_the_edge_before_the_delay_does_not_reveal() {
        let mut m = machine(Policy::Always);
        m.observe_pointer(900, 1079, 0);
        assert_eq!(m.observe_pointer(900, 900, REVEAL_DELAY_MS - 1), None);
        assert_eq!(m.next_deadline(), None);
        assert_eq!(m.tick(10_000), None);
        assert_eq!(m.state(), Visible::Hidden);
    }

    #[test]
    fn a_sample_past_the_display_edge_is_a_press_on_it() {
        // The first FEMU hand pass: the pointer parked at y = 1080 did
        // nothing, because 1080 is one past the last row.
        let mut m = machine(Policy::Always);
        m.observe_pointer(999, 1080, 0);
        assert_eq!(m.next_deadline(), Some(REVEAL_DELAY_MS));
        assert_eq!(m.tick(REVEAL_DELAY_MS), Some(Visible::Shown));
    }

    #[test]
    fn the_edge_zone_is_the_whole_edge_but_only_the_edge() {
        let mut m = machine(Policy::Always);
        // Far outside the pill's span: still a press.
        m.observe_pointer(10, 1079, 0);
        assert_eq!(m.next_deadline(), Some(REVEAL_DELAY_MS));
        // Above the edge band: not a press.
        let mut m = machine(Policy::Always);
        m.observe_pointer(900, 1080 - REVEAL_EDGE_PX - 1, 0);
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn a_shown_surface_hides_after_the_pointer_leaves_plus_the_delay() {
        let mut m = machine(Policy::Always);
        m.observe_pointer(900, 1079, 0);
        assert_eq!(m.tick(REVEAL_DELAY_MS), Some(Visible::Shown));
        // The pointer is in the margin band, which counts as inside.
        assert_eq!(m.observe_pointer(900, 1079, 200), None);
        assert_eq!(m.next_deadline(), None);
        // Leaves at 300: the hide clock starts.
        assert_eq!(m.observe_pointer(900, 500, 300), None);
        assert_eq!(m.next_deadline(), Some(300 + HIDE_DELAY_MS));
        assert_eq!(m.tick(300 + HIDE_DELAY_MS - 1), None);
        assert_eq!(m.tick(300 + HIDE_DELAY_MS), Some(Visible::Hidden));
    }

    #[test]
    fn coming_back_before_the_hide_delay_cancels_it() {
        let mut m = machine(Policy::Always);
        m.observe_pointer(900, 1079, 0);
        m.tick(REVEAL_DELAY_MS);
        m.observe_pointer(900, 500, 300);
        assert_eq!(m.observe_pointer(900, 1040, 400), None);
        assert_eq!(m.next_deadline(), None);
        assert_eq!(m.tick(10_000), None);
        assert_eq!(m.state(), Visible::Shown);
    }

    #[test]
    fn an_open_popup_pins_it_shown() {
        let mut m = machine(Policy::Always);
        m.observe_pointer(900, 1079, 0);
        m.tick(REVEAL_DELAY_MS);
        m.observe_popups(true, 200);
        m.observe_pointer(900, 100, 300);
        assert_eq!(m.next_deadline(), None);
        assert_eq!(m.tick(10_000), None);
        assert_eq!(m.state(), Visible::Shown);
        // Closing the popup with the pointer away starts the hide clock.
        assert_eq!(m.observe_popups(false, 20_000), None);
        assert_eq!(m.next_deadline(), Some(20_000 + HIDE_DELAY_MS));
        assert_eq!(m.tick(20_000 + HIDE_DELAY_MS), Some(Visible::Hidden));
    }

    #[test]
    fn dodge_shows_when_nothing_overlaps_and_hides_when_something_does() {
        let mut m = machine(Policy::Dodge);
        assert_eq!(m.observe_overlap(false, 0), Some(Visible::Shown));
        // Overlap: hide after the delay, not at once (a drag passing over).
        assert_eq!(m.observe_overlap(true, 100), None);
        assert_eq!(m.next_deadline(), Some(100 + HIDE_DELAY_MS));
        assert_eq!(m.observe_overlap(false, 200), None);
        assert_eq!(m.next_deadline(), None);
        assert_eq!(m.observe_overlap(true, 300), None);
        assert_eq!(m.tick(300 + HIDE_DELAY_MS), Some(Visible::Hidden));
        // Cleared again: shown without an edge press.
        assert_eq!(m.observe_overlap(false, 5_000), Some(Visible::Shown));
    }

    #[test]
    fn dodge_hidden_still_reveals_on_an_edge_press_and_re_hides() {
        let mut m = machine(Policy::Dodge);
        m.observe_overlap(true, 0);
        m.tick(HIDE_DELAY_MS);
        assert_eq!(m.state(), Visible::Hidden);
        m.observe_pointer(900, 1079, 1_000);
        assert_eq!(m.tick(1_000 + REVEAL_DELAY_MS), Some(Visible::Shown));
        m.observe_pointer(900, 100, 2_000);
        assert_eq!(m.tick(2_000 + HIDE_DELAY_MS), Some(Visible::Hidden));
    }

    #[test]
    fn a_fullscreen_focus_suppresses_the_reveal_but_not_a_dodge_show() {
        let mut m = machine(Policy::Dodge);
        m.observe_overlap(true, 0);
        m.tick(HIDE_DELAY_MS);
        m.observe_fullscreen(true, 500);
        m.observe_pointer(900, 1079, 1_000);
        assert_eq!(m.tick(1_000 + REVEAL_DELAY_MS), None);
        assert_eq!(m.state(), Visible::Hidden);
        // Leaving fullscreen with the press still held reveals.
        assert_eq!(m.observe_fullscreen(false, 2_000), Some(Visible::Shown));
    }

    #[test]
    fn reveal_then_immediate_leave_is_two_transitions_and_no_stuck_state() {
        let mut m = machine(Policy::Always);
        m.observe_pointer(900, 1079, 0);
        assert_eq!(m.observe_pointer(900, 1079, REVEAL_DELAY_MS), Some(Visible::Shown));
        assert_eq!(m.observe_pointer(900, 0, REVEAL_DELAY_MS + 1), None);
        assert_eq!(m.tick(REVEAL_DELAY_MS + 1 + HIDE_DELAY_MS), Some(Visible::Hidden));
        assert_eq!(m.next_deadline(), None);
        // And it can be revealed again.
        m.observe_pointer(900, 1079, 5_000);
        assert_eq!(m.tick(5_000 + REVEAL_DELAY_MS), Some(Visible::Shown));
    }

    #[test]
    fn switching_policy_live_re_evaluates() {
        let mut m = machine(Policy::Dodge);
        m.observe_overlap(false, 0);
        assert_eq!(m.state(), Visible::Shown);
        // To `always` with the pointer away: hide clock starts.
        assert_eq!(m.set_policy(Policy::Always, Anchor::Bottom, 100), None);
        assert_eq!(m.next_deadline(), Some(100 + HIDE_DELAY_MS));
        assert_eq!(m.tick(100 + HIDE_DELAY_MS), Some(Visible::Hidden));
        // To `never`: shown at once.
        assert_eq!(m.set_policy(Policy::Never, Anchor::Bottom, 1_000), Some(Visible::Shown));
    }

    #[test]
    fn nothing_moves_before_placement() {
        let mut m = Autohide::new(Policy::Always, Anchor::Bottom);
        assert_eq!(m.observe_pointer(900, 1079, 0), None);
        assert_eq!(m.tick(10_000), None);
        assert_eq!(m.hidden_offset(), (0, 0));
    }

    #[test]
    fn hidden_offset_takes_the_pill_fully_off_screen_per_anchor() {
        let mut m = Autohide::new(Policy::Always, Anchor::Bottom);
        m.set_placement(DOCK, D);
        assert_eq!(m.hidden_offset(), (0, 72));
        let mut m = Autohide::new(Policy::Always, Anchor::Top);
        m.set_placement(Rect { x: 660, y: 8, w: 600, h: 64 }, D);
        assert_eq!(m.hidden_offset(), (0, -72));
        let mut m = Autohide::new(Policy::Always, Anchor::Left);
        m.set_placement(Rect { x: 8, y: 300, w: 64, h: 400 }, D);
        assert_eq!(m.hidden_offset(), (-72, 0));
        let mut m = Autohide::new(Policy::Always, Anchor::Right);
        m.set_placement(Rect { x: 1920 - 72, y: 300, w: 64, h: 400 }, D);
        assert_eq!(m.hidden_offset(), (72, 0));
    }

    #[test]
    fn side_anchors_press_their_own_edge() {
        let mut m = Autohide::new(Policy::Always, Anchor::Left);
        m.set_placement(Rect { x: 8, y: 300, w: 64, h: 400 }, D);
        m.observe_pointer(0, 500, 0);
        assert_eq!(m.tick(REVEAL_DELAY_MS), Some(Visible::Shown));
        let mut m = Autohide::new(Policy::Always, Anchor::Right);
        m.set_placement(Rect { x: 1920 - 72, y: 300, w: 64, h: 400 }, D);
        m.observe_pointer(1919, 500, 0);
        assert_eq!(m.tick(REVEAL_DELAY_MS), Some(Visible::Shown));
        // The wrong edge does nothing.
        let mut m = Autohide::new(Policy::Always, Anchor::Right);
        m.set_placement(Rect { x: 1920 - 72, y: 300, w: 64, h: 400 }, D);
        m.observe_pointer(0, 500, 0);
        assert_eq!(m.next_deadline(), None);
    }

    #[test]
    fn overlap_is_a_strict_intersection() {
        assert!(overlaps(DOCK, [Rect { x: 0, y: 0, w: 1920, h: 1048 }]));
        assert!(!overlaps(DOCK, [Rect { x: 0, y: 0, w: 1920, h: 1008 }]));
        assert!(
            !overlaps(DOCK, [Rect { x: 0, y: 0, w: 660, h: 1080 }]),
            "touching is not overlapping"
        );
        assert!(overlaps(DOCK, [Rect { x: 0, y: 0, w: 661, h: 1080 }]));
        assert!(
            !overlaps(DOCK, [Rect { x: 700, y: 1020, w: 0, h: 100 }]),
            "a degenerate rect overlaps nothing"
        );
        assert!(!overlaps(DOCK, std::iter::empty()));
    }
}
