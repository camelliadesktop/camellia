// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 4d -- views a surface hosts *inside itself*.
//!
//! The panel nests an applet as a child viewport in its own Flatland session,
//! so the window manager has never heard of that view: it is not a window, not
//! a shell surface and not a popup, and `CreatePopup` refuses a parent it
//! cannot resolve. This is the map that gives the lookup a fourth answer.
//!
//! **A hosted view resolves to its *host's* id and its *own* origin**, and the
//! split is the whole design (§25.2). The id is what puts an applet's menu in
//! the panel's popup chain -- immediately above the panel, dismissed with it --
//! and the origin is what anchors it under the applet's own button, since a
//! `Positioner`'s anchor rectangle is in the coordinates of whoever measured
//! it.
//!
//! Pure: no Flatland, no FIDL. The two refusals below are the only reason this
//! is a module rather than a `HashMap` field.

use crate::layout::Rect;
use std::collections::HashMap;

/// One view a surface hosts inside its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hosted<Id> {
    /// The surface that hosts it -- a window, a shell surface or a popup.
    pub host: Id,
    /// That surface's own view koid, so the nesting refusals below can be
    /// answered without a second lookup.
    pub host_koid: u64,
    /// Where it sits inside the host, in the host's own coordinates, device
    /// pixels.
    pub rect: Rect,
}

/// Every hosted view the window manager knows about, by the koid of the hosted
/// view itself.
#[derive(Clone, Debug)]
pub struct HostedSurfaces<Id> {
    by_koid: HashMap<u64, Hosted<Id>>,
}

impl<Id> Default for HostedSurfaces<Id> {
    fn default() -> Self {
        Self { by_koid: HashMap::new() }
    }
}

/// Why a registration was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// One of the two views is on the wrong side of an existing registration:
    /// the proposed host is itself hosted, or the view being registered is
    /// already hosting something.
    ///
    /// Two levels is what a panel needs, and refusing the third is what keeps
    /// resolution total: a cycle (A hosts B, B hosts A) would otherwise make
    /// `resolve` loop rather than answer.
    WouldNest,
    /// A view cannot host itself.
    SelfHosted,
}

impl<Id: Clone + PartialEq> HostedSurfaces<Id> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register (or re-place) a hosted view.
    ///
    /// **Idempotent and replacing**, so the panel can call it on every
    /// placement and a moved applet needs no separate update path.
    pub fn register(
        &mut self,
        koid: u64,
        host_koid: u64,
        host: Id,
        rect: Rect,
    ) -> Result<(), Refusal> {
        if koid == host_koid {
            return Err(Refusal::SelfHosted);
        }
        // The host is itself hosted, or this view already hosts something.
        // Either way the result would be three levels deep, and a cycle is
        // reachable from there.
        if self.by_koid.contains_key(&host_koid)
            || self.by_koid.values().any(|h| h.host_koid == koid)
        {
            return Err(Refusal::WouldNest);
        }
        self.by_koid.insert(koid, Hosted { host, host_koid, rect });
        Ok(())
    }

    /// Forget a hosted view. Returns what it was, so the caller can dismiss
    /// anything that hung off it.
    pub fn remove(&mut self, koid: u64) -> Option<Hosted<Id>> {
        self.by_koid.remove(&koid)
    }

    /// Forget every view hosted by `host` -- its surface has gone away.
    ///
    /// A17: called from `release_shell_surface`. It was written and tested
    /// with A8 phase 4d but gated to tests and never called, so a panel that
    /// died left its applets' entries behind.
    pub fn remove_host(&mut self, host: &Id) -> Vec<u64> {
        let gone: Vec<u64> =
            self.by_koid.iter().filter(|(_, h)| &h.host == host).map(|(koid, _)| *koid).collect();
        for koid in &gone {
            self.by_koid.remove(koid);
        }
        gone
    }

    /// Resolve a hosted view to the surface a popup should hang off and the
    /// origin its anchor rectangle is measured from.
    ///
    /// `host_origin` is the host's own resolved origin, which only the window
    /// manager can supply -- so this composes rather than looks up, and stays
    /// pure.
    pub fn resolve(
        &self,
        koid: u64,
        host_origin: impl Fn(&Id) -> Option<(i32, i32)>,
    ) -> Option<(Id, (i32, i32))> {
        let hosted = self.by_koid.get(&koid)?;
        let (hx, hy) = host_origin(&hosted.host)?;
        Some((hosted.host.clone(), (hx + hosted.rect.x, hy + hosted.rect.y)))
    }

    /// G4b: the view `host` hosts at `(x, y)`, in the host's own coordinates
    /// -- the applet under the pointer inside the panel, whose cursor request
    /// is the one that counts there.
    pub fn hosted_at(&self, host: &Id, x: i32, y: i32) -> Option<u64> {
        self.by_koid.iter().find_map(|(koid, h)| {
            let r = h.rect;
            (&h.host == host
                && x >= r.x
                && y >= r.y
                && x < r.x + r.w as i32
                && y < r.y + r.h as i32)
                .then_some(*koid)
        })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_koid.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.by_koid.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: u64 = 100;
    const CLOCK: u64 = 200;

    fn rect(x: i32, y: i32) -> Rect {
        Rect { x, y, w: 240, h: 36 }
    }

    fn hosted() -> HostedSurfaces<&'static str> {
        let mut h = HostedSurfaces::new();
        h.register(CLOCK, PANEL, "shell:panel", rect(800, 2)).expect("registers");
        h
    }

    #[test]
    fn a_hosted_view_resolves_to_its_host_and_its_own_origin() {
        let h = hosted();
        // The panel sits at the top-left of the display; the clock 800 px in.
        let (host, origin) = h.resolve(CLOCK, |_| Some((0, 0))).expect("resolves");
        assert_eq!(host, "shell:panel");
        assert_eq!(origin, (800, 2));
    }

    #[test]
    fn the_hosts_own_origin_is_added_not_ignored() {
        let h = hosted();
        // A bottom bar: the host is 1044 px down, so the applet is too.
        let (_, origin) = h.resolve(CLOCK, |_| Some((0, 1044))).expect("resolves");
        assert_eq!(origin, (800, 1046));
    }

    #[test]
    fn a_host_with_no_origin_resolves_to_nothing() {
        // Its surface has gone away between the registration and the popup.
        let h = hosted();
        assert!(h.resolve(CLOCK, |_| None).is_none());
    }

    #[test]
    fn an_unknown_koid_resolves_to_nothing() {
        let h = hosted();
        assert!(h.resolve(999, |_| Some((0, 0))).is_none());
    }

    #[test]
    fn re_registering_replaces_rather_than_duplicates() {
        let mut h = hosted();
        h.register(CLOCK, PANEL, "shell:panel", rect(900, 2)).expect("re-registers");
        assert_eq!(h.len(), 1);
        let (_, origin) = h.resolve(CLOCK, |_| Some((0, 0))).expect("resolves");
        assert_eq!(origin, (900, 2), "the placement moved");
    }

    #[test]
    fn a_view_cannot_host_itself() {
        let mut h = HostedSurfaces::new();
        assert_eq!(h.register(CLOCK, CLOCK, "shell:panel", rect(0, 0)), Err(Refusal::SelfHosted));
    }

    #[test]
    fn a_hosted_view_may_not_itself_be_a_host() {
        // Without this, A hosts B and B hosts A makes `resolve` follow a cycle
        // instead of answering.
        let mut h = hosted();
        assert_eq!(
            h.register(300, CLOCK, "shell:panel", rect(0, 0)),
            Err(Refusal::WouldNest),
            "the clock is hosted, so it cannot host"
        );
        assert_eq!(
            h.register(PANEL, 300, "shell:panel", rect(0, 0)),
            Err(Refusal::WouldNest),
            "the panel hosts the clock, so it cannot be hosted"
        );
    }

    #[test]
    fn removing_reports_what_was_there() {
        let mut h = hosted();
        let gone = h.remove(CLOCK).expect("was registered");
        assert_eq!(gone.host, "shell:panel");
        assert!(h.is_empty());
        assert!(h.remove(CLOCK).is_none(), "a second removal is a no-op");
    }

    #[test]
    fn a_host_going_away_takes_everything_it_hosted() {
        let mut h = hosted();
        h.register(300, PANEL, "shell:panel", rect(1200, 2)).expect("registers");
        h.register(400, 500, "shell:dock", rect(0, 0)).expect("registers");
        let mut gone = h.remove_host(&"shell:panel");
        gone.sort();
        assert_eq!(gone, vec![CLOCK, 300]);
        assert_eq!(h.len(), 1, "the dock's applet survives");
    }

    #[test]
    fn hosted_at_finds_the_applet_under_a_point() {
        let h = hosted();
        assert_eq!(h.hosted_at(&"shell:panel", 800, 2), Some(CLOCK));
        assert_eq!(h.hosted_at(&"shell:panel", 1039, 37), Some(CLOCK));
        assert_eq!(h.hosted_at(&"shell:panel", 1040, 10), None, "right edge is exclusive");
        assert_eq!(h.hosted_at(&"shell:dock", 800, 2), None, "another host");
    }
}
