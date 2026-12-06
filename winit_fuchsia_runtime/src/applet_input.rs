// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 4c -- where a mouse sample in a shell surface belongs.
//!
//! The panel hosts applets as child viewports, and G4 injects into the
//! **panel's** view with `EXCLUSIVE_TARGET`, so every sample in the bar
//! arrives here whether it landed on the panel's own pixels or on an applet's.
//! This module is the arithmetic that separates the two, and nothing else: no
//! FIDL, no Flatland, no coordinate conversion (the caller's samples and the
//! applet rects are both in the surface's own view space).
//!
//! It is the twin of the window manager's `render/injection.rs`, one hop
//! further down, and it keeps that module's one hard rule: **a press
//! latches**. A drag that begins on a widget belongs to that widget for as
//! long as the button is held, even when the pointer leaves it -- otherwise a
//! slider is unusable and a release can be delivered to something that never
//! saw the press.

/// An applet's placed rectangle, in the hosting surface's view coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppletRect {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl AppletRect {
    fn contains(&self, x: f32, y: f32) -> bool {
        // Half-open, so two rects that share an edge cannot both claim a
        // sample -- the same convention the layout code uses.
        x >= self.x as f32
            && y >= self.y as f32
            && x < self.x as f32 + self.w as f32
            && y < self.y as f32 + self.h as f32
    }
}

/// Who a sample is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The hosting surface's own toolkit.
    Surface,
    /// One of its applets, by name.
    Applet(String),
}

/// What one sample implies: where it goes, and which boundaries it crossed.
///
/// `left` and `entered` are the whole of the enter/leave protocol. They are
/// reported rather than acted on so the caller stays the only thing that
/// touches FIDL, and so this can be tested as a sequence of steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub target: Target,
    /// An applet the pointer has just left; owed a `REMOVE`.
    pub left: Option<String>,
    /// An applet the pointer has just entered; owed an `ADD`, and the surface
    /// is owed a "the pointer left" so it can drop any hover it is showing.
    pub entered: Option<String>,
}

/// Which applets can actually be delivered to.
///
/// An applet whose injector is not live must **not** capture samples: a
/// placeholder that cannot be clicked is cosmetic, a rectangle that eats
/// presses is a bug (§24.4).
pub trait Deliverable {
    fn is_live(&self, name: &str) -> bool;
}

impl Deliverable for std::collections::HashSet<String> {
    fn is_live(&self, name: &str) -> bool {
        self.contains(name)
    }
}

#[derive(Default)]
pub struct Router {
    rects: Vec<AppletRect>,
    /// The applet a held button is latched to.
    latch: Option<String>,
    /// Whether any button was down on the previous sample, so a press is an
    /// edge rather than a level.
    was_pressed: bool,
    current: Option<String>,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    /// Place (or re-place) an applet. Last one wins for a given name.
    pub fn set_rect(&mut self, rect: AppletRect) {
        match self.rects.iter_mut().find(|r| r.name == rect.name) {
            Some(existing) => *existing = rect,
            None => self.rects.push(rect),
        }
    }

    /// Forget an applet whose view has gone away.
    ///
    /// The latch goes with it: a client that no longer exists cannot be sent
    /// the release, and holding the latch would strand every later sample.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.rects.retain(|r| r.name != name);
        if self.latch.as_deref() == Some(name) {
            self.latch = None;
        }
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
        Some(name.to_string())
    }

    fn hit(&self, x: f32, y: f32, live: &impl Deliverable) -> Option<String> {
        self.rects
            .iter()
            .find(|r| r.contains(x, y) && live.is_live(&r.name))
            .map(|r| r.name.clone())
    }

    /// Route one sample. `pressed` is *any* button being down on this sample.
    pub fn route(&mut self, x: f32, y: f32, pressed: bool, live: &impl Deliverable) -> Step {
        // A held button keeps the stream where it started, and only a release
        // can clear it. Read before the hit test, so a drag off the rect does
        // not re-route mid-gesture.
        let mut target_name = match &self.latch {
            Some(name) if live.is_live(name) => Some(name.clone()),
            _ => self.hit(x, y, live),
        };
        if !pressed {
            if self.was_pressed && self.latch.is_none() {
                // The release ends a press the surface took, so it is the
                // surface's too, even over an applet: a widget that acts on
                // release (a menu item drawn over an embedded view, BR2)
                // must see it, and the applet never saw the press.
                target_name = None;
            }
            self.latch = None;
        } else if !self.was_pressed {
            // The press edge is what latches, and it latches to whatever the
            // pointer is over *now*.
            self.latch = target_name.clone();
        } else if self.latch.is_none() {
            // A button that went down over the surface keeps every sample on
            // the surface until it is released, which is the mirror of the
            // rule above: an applet must not be handed the middle of someone
            // else's drag.
            target_name = None;
        }
        self.was_pressed = pressed;

        let left = match (&self.current, &target_name) {
            (Some(prev), next) if Some(prev) != next.as_ref() => Some(prev.clone()),
            _ => None,
        };
        let entered = match (&self.current, &target_name) {
            (prev, Some(next)) if prev.as_ref() != Some(next) => Some(next.clone()),
            _ => None,
        };
        self.current = target_name.clone();
        Step { target: target_name.map(Target::Applet).unwrap_or(Target::Surface), left, entered }
    }

    /// The applet the pointer is currently over, if any.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// BR8: a child viewport became covered (a menu or notice opened over it).
    /// If the pointer is currently hovering it (not latched to it), clear
    /// `current` and return `true` so the caller can emit `REMOVE` immediately
    /// instead of leaving hover state stuck until the next mouse move.
    pub fn leave_if_hovered(&mut self, name: &str) -> bool {
        if self.current.as_deref() == Some(name) && self.latch.as_deref() != Some(name) {
            self.current = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(names: &[&str]) -> std::collections::HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn router() -> Router {
        let mut r = Router::new();
        r.set_rect(AppletRect { name: "clock".into(), x: 100, y: 0, w: 100, h: 32 });
        r
    }

    #[test]
    fn a_sample_outside_every_applet_stays_with_the_surface() {
        let mut r = router();
        let step = r.route(10.0, 10.0, false, &live(&["clock"]));
        assert_eq!(step.target, Target::Surface);
        assert_eq!(step.entered, None);
        assert_eq!(step.left, None);
    }

    #[test]
    fn entering_and_leaving_are_reported_exactly_once() {
        let mut r = router();
        let l = live(&["clock"]);
        assert_eq!(r.route(150.0, 10.0, false, &l).entered.as_deref(), Some("clock"));
        // Still inside: no second enter.
        let step = r.route(160.0, 10.0, false, &l);
        assert_eq!(step.target, Target::Applet("clock".into()));
        assert_eq!(step.entered, None);
        assert_eq!(step.left, None);
        let step = r.route(10.0, 10.0, false, &l);
        assert_eq!(step.target, Target::Surface);
        assert_eq!(step.left.as_deref(), Some("clock"));
    }

    #[test]
    fn the_edges_of_a_rect_are_half_open() {
        let mut r = router();
        let l = live(&["clock"]);
        assert_eq!(r.route(100.0, 0.0, false, &l).target, Target::Applet("clock".into()));
        assert_eq!(r.route(200.0, 0.0, false, &l).target, Target::Surface);
        assert_eq!(r.route(150.0, 32.0, false, &l).target, Target::Surface);
    }

    #[test]
    fn a_press_latches_to_the_applet_it_started_on() {
        let mut r = router();
        let l = live(&["clock"]);
        r.route(150.0, 10.0, false, &l);
        r.route(150.0, 10.0, true, &l);
        // Dragged well outside, button still down.
        let step = r.route(5.0, 10.0, true, &l);
        assert_eq!(step.target, Target::Applet("clock".into()));
        assert_eq!(step.left, None, "a latched drag does not leave");
        // Released outside: the applet gets the release, then the pointer
        // leaves on the next sample.
        let step = r.route(5.0, 10.0, false, &l);
        assert_eq!(step.target, Target::Applet("clock".into()));
        let step = r.route(5.0, 10.0, false, &l);
        assert_eq!(step.target, Target::Surface);
        assert_eq!(step.left.as_deref(), Some("clock"));
    }

    #[test]
    fn a_press_that_started_on_the_surface_never_enters_an_applet() {
        let mut r = router();
        let l = live(&["clock"]);
        r.route(10.0, 10.0, true, &l);
        let step = r.route(150.0, 10.0, true, &l);
        assert_eq!(step.target, Target::Surface, "the surface owns this drag");
        assert_eq!(step.entered, None);
    }

    #[test]
    fn a_press_that_started_on_the_surface_is_released_on_the_surface() {
        let mut r = router();
        let l = live(&["clock"]);
        r.route(150.0, 10.0, false, &l);
        // The applet is covered (not live) when the press lands, as under
        // an open menu (BR2), and uncovered before the release.
        let step = r.route(150.0, 10.0, true, &live(&[]));
        assert_eq!(step.target, Target::Surface);
        let step = r.route(150.0, 10.0, false, &l);
        assert_eq!(step.target, Target::Surface, "the release ends the surface's press");
        assert_eq!(step.entered, None);
        // The next sample is routed by position again.
        let step = r.route(150.0, 10.0, false, &l);
        assert_eq!(step.target, Target::Applet("clock".into()));
        assert_eq!(step.entered.as_deref(), Some("clock"));
    }

    #[test]
    fn leave_if_hovered_clears_hover_but_not_an_active_latch() {
        let mut r = router();
        let l = live(&["clock"]);
        r.route(150.0, 10.0, false, &l);
        assert!(r.leave_if_hovered("clock"));
        assert_eq!(r.current(), None);
        assert!(!r.leave_if_hovered("clock"));

        // Press latches to clock: covering while latched must not drop it.
        r.route(150.0, 10.0, true, &l);
        assert!(!r.leave_if_hovered("clock"));
        assert_eq!(r.current(), Some("clock"));
    }

    #[test]
    fn an_applet_with_no_live_injector_captures_nothing() {
        let mut r = router();
        let step = r.route(150.0, 10.0, true, &live(&[]));
        assert_eq!(step.target, Target::Surface);
        assert_eq!(step.entered, None);
    }

    #[test]
    fn losing_an_applet_mid_drag_releases_the_latch() {
        let mut r = router();
        let l = live(&["clock"]);
        r.route(150.0, 10.0, true, &l);
        r.remove("clock");
        let step = r.route(150.0, 10.0, true, &l);
        assert_eq!(step.target, Target::Surface);
        assert_eq!(step.left, None, "the removal already took it out of the picture");
    }

    #[test]
    fn re_placing_an_applet_moves_where_it_answers() {
        let mut r = router();
        let l = live(&["clock"]);
        r.set_rect(AppletRect { name: "clock".into(), x: 300, y: 0, w: 100, h: 32 });
        assert_eq!(r.route(150.0, 10.0, false, &l).target, Target::Surface);
        assert_eq!(r.route(350.0, 10.0, false, &l).target, Target::Applet("clock".into()));
    }

    #[test]
    fn the_first_matching_rect_wins_when_two_overlap() {
        let mut r = router();
        r.set_rect(AppletRect { name: "other".into(), x: 120, y: 0, w: 100, h: 32 });
        let l = live(&["clock", "other"]);
        assert_eq!(r.route(150.0, 10.0, false, &l).target, Target::Applet("clock".into()));
    }
}
