// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 3: popup placement, ordering and dismissal -- the pure half.
//!
//! No Flatland, no FIDL, no clock. A popup's geometry is a function of its
//! parent's resolved origin, its positioner and the work area, and its
//! dismissal is a function of the chain and one event. Both are here so both
//! are testable off-device, which is the only way the 81-case anchor x gravity
//! matrix gets covered at all.
//!
//! Three things the caller must know:
//!
//! * **A popup's `anchor_rect` is in its parent surface's coordinates**, so a
//!   chain resolves by composition -- each level is placed against the
//!   *resolved display origin* of the level above. [`place`] takes that origin
//!   rather than looking anything up.
//! * **Constraint adjustment is per axis, in the order flip, slide, resize.**
//!   That is xdg_positioner's own order and the one every toolkit expects. A
//!   bit that is not set is not applied, and a popup that still does not fit
//!   is left constrained rather than silently clamped -- the same choice the
//!   protocol makes, and the honest one, because a clamp would hide a
//!   positioner bug behind a plausible-looking menu.
//! * **The work area, not the display.** A menu sliding under E1's panel is
//!   the same defect as a window doing it.

use super::tiling::{Rect, TileId};
use std::collections::HashMap;

/// One of the nine anchor points on a rectangle, used both for *where on the
/// parent's anchor rectangle* a popup attaches ([`Positioner::anchor`]) and
/// for *which of the popup's own corners* meets that point
/// ([`Positioner::gravity`]).
///
/// One enum for both, because they are the same nine points and the FIDL's two
/// enums are identical member for member. Keeping them separate in Rust would
/// buy a type distinction at the cost of duplicating every conversion and
/// every flip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Corner {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    BottomLeft,
    TopRight,
    BottomRight,
}

/// Where a corner sits on one axis: at the low edge, the middle, or the high
/// edge. Decomposing the nine values into two independent axes is what makes
/// flipping and sliding per-axis operations rather than a 9x9 table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Low,
    Mid,
    High,
}

impl Corner {
    pub fn x(self) -> Side {
        match self {
            Corner::Left | Corner::TopLeft | Corner::BottomLeft => Side::Low,
            Corner::Right | Corner::TopRight | Corner::BottomRight => Side::High,
            Corner::Center | Corner::Top | Corner::Bottom => Side::Mid,
        }
    }

    pub fn y(self) -> Side {
        match self {
            Corner::Top | Corner::TopLeft | Corner::TopRight => Side::Low,
            Corner::Bottom | Corner::BottomLeft | Corner::BottomRight => Side::High,
            Corner::Center | Corner::Left | Corner::Right => Side::Mid,
        }
    }

    /// Rebuild a corner from its two axes. Total, so a flip cannot produce a
    /// value outside the nine.
    #[cfg(test)]
    pub fn from_sides(x: Side, y: Side) -> Corner {
        match (x, y) {
            (Side::Low, Side::Low) => Corner::TopLeft,
            (Side::Low, Side::Mid) => Corner::Left,
            (Side::Low, Side::High) => Corner::BottomLeft,
            (Side::Mid, Side::Low) => Corner::Top,
            (Side::Mid, Side::Mid) => Corner::Center,
            (Side::Mid, Side::High) => Corner::Bottom,
            (Side::High, Side::Low) => Corner::TopRight,
            (Side::High, Side::Mid) => Corner::Right,
            (Side::High, Side::High) => Corner::BottomRight,
        }
    }
}

fn flip(s: Side) -> Side {
    match s {
        Side::Low => Side::High,
        Side::High => Side::Low,
        Side::Mid => Side::Mid,
    }
}

/// What the window manager may do when the placed rectangle would leave the
/// work area, mirroring the FIDL bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adjust {
    pub slide_x: bool,
    pub slide_y: bool,
    pub flip_x: bool,
    pub flip_y: bool,
    pub resize_x: bool,
    pub resize_y: bool,
}

impl Adjust {
    #[cfg(test)]
    pub const NONE: Adjust = Adjust {
        slide_x: false,
        slide_y: false,
        flip_x: false,
        flip_y: false,
        resize_x: false,
        resize_y: false,
    };

    /// What a menu wants: flip away from the edge it would overrun, slide if
    /// flipping is not enough, and only then give up height.
    pub const MENU: Adjust = Adjust {
        slide_x: true,
        slide_y: true,
        flip_x: true,
        flip_y: true,
        resize_x: false,
        resize_y: true,
    };

    pub fn from_bits(bits: u32) -> Adjust {
        Adjust {
            slide_x: bits & 0x01 != 0,
            slide_y: bits & 0x02 != 0,
            flip_x: bits & 0x04 != 0,
            flip_y: bits & 0x08 != 0,
            resize_x: bits & 0x10 != 0,
            resize_y: bits & 0x20 != 0,
        }
    }
}

/// How a popup is placed relative to its parent surface. The pure mirror of
/// the FIDL table, with every field resolved to a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Positioner {
    /// In the **parent surface's** coordinates.
    pub anchor_rect: Rect,
    pub width: u32,
    pub height: u32,
    pub anchor: Corner,
    pub gravity: Corner,
    pub offset_x: i32,
    pub offset_y: i32,
    pub adjust: Adjust,
    /// E5: survives an outside press, Escape and a workspace switch. See
    /// [`PopupTree::dismiss_for_press`] and [`PopupTree::non_sticky_ids`].
    pub sticky: bool,
}

/// SEC3 §4: an installed app's applet's popup is at most this fraction of
/// the display along each axis.
pub const INSTALLED_POPUP_FRACTION: u32 = 3;

impl Positioner {
    /// SEC3 §4: what an installed app's applet (F8) may ask for: at most a
    /// third of the display each way, and never sticky -- a press elsewhere
    /// closes it, as any menu.
    pub fn bounded_for_installed(self, display_w: u32, display_h: u32) -> Positioner {
        Positioner {
            width: self.width.min((display_w / INSTALLED_POPUP_FRACTION).max(1)),
            height: self.height.min((display_h / INSTALLED_POPUP_FRACTION).max(1)),
            sticky: false,
            ..self
        }
    }

    /// A positioner the window manager can act on. Zero extent is the one
    /// thing that cannot be placed anywhere, which is why it is the FIDL's
    /// `INVALID_POSITIONER` rather than something to clamp.
    pub fn is_valid(&self) -> bool {
        self.width > 0 && self.height > 0
    }
}

fn axis_anchor(low: i32, extent: u32, side: Side) -> i32 {
    match side {
        Side::Low => low,
        Side::Mid => low + (extent as i32) / 2,
        Side::High => low + extent as i32,
    }
}

/// Where the popup's own extent starts, given the anchor point and which of
/// the popup's edges is being placed there.
///
/// Note the inversion: a gravity of `Low` means the popup lies *before* the
/// anchor point, so its origin is `anchor - extent`. Getting this backwards
/// produces a menu that opens over the button that spawned it, which looks
/// like an off-by-one rather than a reversed convention.
fn axis_origin(anchor: i32, extent: u32, gravity: Side) -> i32 {
    match gravity {
        Side::Low => anchor - extent as i32,
        Side::Mid => anchor - (extent as i32) / 2,
        Side::High => anchor,
    }
}

struct Axis {
    origin: i32,
    extent: u32,
    /// Work-area bounds on this axis.
    lo: i32,
    hi: i32,
}

impl Axis {
    fn fits(&self) -> bool {
        self.origin >= self.lo && self.origin + self.extent as i32 <= self.hi
    }
}

/// Place one axis: anchor, gravity, offset, then flip -> slide -> resize.
///
/// Returned as a pair so the caller can compose the two axes without either
/// knowing about the other -- constraint adjustment on x must not move y, and
/// a shared implementation is the only way to be sure of that for all 81
/// anchor x gravity combinations.
fn place_axis(
    parent_origin: i32,
    rect_low: i32,
    rect_extent: u32,
    extent: u32,
    anchor: Side,
    gravity: Side,
    offset: i32,
    lo: i32,
    hi: i32,
    can_flip: bool,
    can_slide: bool,
    can_resize: bool,
) -> (i32, u32) {
    let compute = |anchor: Side, gravity: Side| -> i32 {
        let a = parent_origin + axis_anchor(rect_low, rect_extent, anchor);
        axis_origin(a, extent, gravity) + offset
    };

    let mut axis = Axis { origin: compute(anchor, gravity), extent, lo, hi };
    if axis.fits() {
        return (axis.origin, axis.extent);
    }

    // 1. Flip. Mirroring **both** the anchor and the gravity is what makes a
    //    menu that would fall off the bottom open upwards from the same edge
    //    of the same button; mirroring only one of them moves it sideways.
    if can_flip {
        let flipped = Axis { origin: compute(flip(anchor), flip(gravity)), ..axis };
        if flipped.fits() {
            return (flipped.origin, flipped.extent);
        }
        // Keep the flip only if it is a genuine improvement. xdg's rule is
        // "use the flipped position if it is unconstrained"; when neither
        // fits, sliding the original is less surprising than sliding a
        // position the user never saw a reason for.
    }

    // 2. Slide, toward the low edge first -- a popup wider than the work area
    //    should show its start, not its middle.
    if can_slide {
        if axis.origin + axis.extent as i32 > hi {
            axis.origin = hi - axis.extent as i32;
        }
        if axis.origin < lo {
            axis.origin = lo;
        }
        if axis.fits() {
            return (axis.origin, axis.extent);
        }
    }

    // 3. Resize. Only reachable when the popup is larger than the work area on
    //    this axis, because sliding has already handled everything smaller.
    if can_resize {
        let available = (hi - lo).max(0) as u32;
        if axis.extent > available {
            axis.extent = available;
            axis.origin = lo;
        }
    }

    (axis.origin, axis.extent)
}

/// Resolve a popup's display rectangle.
///
/// `parent_origin` is the parent surface's own resolved top-left in display
/// coordinates; `work` is the E1 work area. A chain is three calls, each
/// passing the previous result's origin.
pub fn place(parent_origin: (i32, i32), p: &Positioner, work: Rect) -> Rect {
    let (x, w) = place_axis(
        parent_origin.0,
        p.anchor_rect.x,
        p.anchor_rect.w,
        p.width,
        p.anchor.x(),
        p.gravity.x(),
        p.offset_x,
        work.x,
        work.x + work.w as i32,
        p.adjust.flip_x,
        p.adjust.slide_x,
        p.adjust.resize_x,
    );
    let (y, h) = place_axis(
        parent_origin.1,
        p.anchor_rect.y,
        p.anchor_rect.h,
        p.height,
        p.anchor.y(),
        p.gravity.y(),
        p.offset_y,
        work.y,
        work.y + work.h as i32,
        p.adjust.flip_y,
        p.adjust.slide_y,
        p.adjust.resize_y,
    );
    Rect { x, y, w, h }
}

/// The popup map's pure model: who each popup's parent is, and where it ended
/// up. The window manager owns the Flatland resources; this owns the shape.
#[derive(Clone, Debug, Default)]
pub struct PopupTree {
    /// Insertion-ordered, which is also creation order and therefore chain
    /// order within a parent.
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    id: TileId,
    /// A window, a shell surface, or another popup.
    parent: TileId,
    rect: Rect,
    /// E5: exempt from the three "the user did something elsewhere"
    /// dismissals. Fixed at creation; `set_rect` never touches it.
    sticky: bool,
}

impl PopupTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn contains(&self, id: &TileId) -> bool {
        self.entries.iter().any(|e| &e.id == id)
    }

    #[cfg(test)]
    pub fn insert(&mut self, id: TileId, parent: TileId, rect: Rect) {
        self.insert_with(id, parent, rect, false);
    }

    /// E5: `insert` with the stickiness stated.
    pub fn insert_with(&mut self, id: TileId, parent: TileId, rect: Rect, sticky: bool) {
        self.entries.retain(|e| e.id != id);
        self.entries.push(Entry { id, parent, rect, sticky });
    }

    #[cfg(test)]
    pub fn is_sticky(&self, id: &TileId) -> bool {
        self.entries.iter().any(|e| &e.id == id && e.sticky)
    }

    /// E5: everything Escape and a workspace switch may dismiss -- every
    /// popup that is not sticky. A sticky popup *under* a normal one still
    /// goes, because the caller dismisses subtrees (`dismiss_popups`), and a
    /// child cannot outlive its parent.
    pub fn non_sticky_ids(&self) -> Vec<TileId> {
        self.entries.iter().filter(|e| !e.sticky).map(|e| e.id.clone()).collect()
    }

    /// Every sticky popup whose parent passes `parent_ok`, in creation
    /// order: the toasts `shell::stack_order` raises, given the panel.
    pub fn sticky_children(&self, parent_ok: impl Fn(&TileId) -> bool) -> Vec<TileId> {
        self.entries
            .iter()
            .filter(|e| e.sticky && parent_ok(&e.parent))
            .map(|e| e.id.clone())
            .collect()
    }

    pub fn remove(&mut self, id: &TileId) {
        self.entries.retain(|e| &e.id != id);
    }

    pub fn set_rect(&mut self, id: &TileId, rect: Rect) {
        if let Some(e) = self.entries.iter_mut().find(|e| &e.id == id) {
            e.rect = rect;
        }
    }

    pub fn rect_of(&self, id: &TileId) -> Option<Rect> {
        self.entries.iter().find(|e| &e.id == id).map(|e| e.rect)
    }

    pub fn parent_of(&self, id: &TileId) -> Option<&TileId> {
        self.entries.iter().find(|e| &e.id == id).map(|e| &e.parent)
    }

    pub fn ids(&self) -> impl Iterator<Item = &TileId> {
        self.entries.iter().map(|e| &e.id)
    }

    /// Every popup, in creation order, with its rect.
    pub fn iter(&self) -> impl Iterator<Item = (&TileId, Rect)> {
        self.entries.iter().map(|e| (&e.id, e.rect))
    }

    /// The non-popup surface a chain hangs from: walk parents until one is not
    /// itself a popup.
    ///
    /// Depth-bounded rather than trusting acyclicity. A cycle cannot be built
    /// through `CreatePopup` (a parent must already exist), but this walk runs
    /// on every press, and a hang there is a frozen desktop.
    pub fn root_of(&self, id: &TileId) -> Option<TileId> {
        let mut cur = self.parent_of(id)?.clone();
        for _ in 0..MAX_CHAIN_WALK {
            match self.parent_of(&cur) {
                Some(p) => cur = p.clone(),
                None => return Some(cur),
            }
        }
        Some(cur)
    }

    /// How many popups deep `parent` already is, counting itself if it is one.
    pub fn depth_below(&self, parent: &TileId) -> usize {
        let mut depth = 0;
        let mut cur = parent.clone();
        while let Some(p) = self.parent_of(&cur) {
            depth += 1;
            cur = p.clone();
            if depth >= MAX_CHAIN_WALK {
                break;
            }
        }
        depth
    }

    /// `id` and everything descended from it, deepest last -- the order a
    /// caller can tear down in without orphaning anything.
    pub fn subtree(&self, id: &TileId) -> Vec<TileId> {
        let mut out = vec![id.clone()];
        let mut i = 0;
        while i < out.len() {
            let cur = out[i].clone();
            for e in &self.entries {
                if e.parent == cur && !out.contains(&e.id) {
                    out.push(e.id.clone());
                }
            }
            i += 1;
        }
        out
    }

    /// Everything hanging off a non-popup surface: what a parent window's
    /// death, focus loss, drag, transition or workspace switch dismisses.
    pub fn chains_rooted_at(&self, surface: &TileId) -> Vec<TileId> {
        let mut out = Vec::new();
        for e in &self.entries {
            if self.root_of(&e.id).as_ref() == Some(surface) {
                out.push(e.id.clone());
            }
        }
        out
    }

    /// The topmost popup containing `(x, y)`. Later entries win, because a
    /// submenu is created after -- and drawn above -- the menu it hangs from.
    #[cfg(test)]
    pub fn hit(&self, x: i32, y: i32) -> Option<&TileId> {
        self.entries
            .iter()
            .rev()
            .find(|e| {
                x >= e.rect.x
                    && y >= e.rect.y
                    && x < e.rect.x + e.rect.w as i32
                    && y < e.rect.y + e.rect.h as i32
            })
            .map(|e| &e.id)
    }

    /// What a press at `(x, y)` dismisses.
    ///
    /// Outside every popup: all of them. Inside one: everything that is not on
    /// the path from its root down to it -- so clicking a submenu keeps the
    /// menu it came from, and clicking back up in the menu closes the submenu.
    ///
    /// **The nested case is the whole point** (C7 §9): a "is the press inside
    /// the popup" test written against one rectangle passes every disjoint
    /// example and collapses the moment a submenu overlaps its parent.
    ///
    /// **E5:** a sticky popup is never in the answer, whichever branch -- a
    /// toast survives a press on the desktop *and* a press inside a menu
    /// beside it. The reverse is not true: a press inside a toast keeps only
    /// the toast's own path, so a menu beside it closes, which is exactly a
    /// click elsewhere from the menu's point of view.
    ///
    /// Arithmetic against the popups alone, so only for the tests: the window
    /// manager asks [`PopupTree::dismiss_for_hit`] with what its hit list
    /// resolved, since a window, a raised toast or an `overlay` surface can
    /// be in front of a popup at the point pressed.
    #[cfg(test)]
    pub fn dismiss_for_press(&self, x: i32, y: i32) -> Vec<TileId> {
        self.dismiss_for_hit(self.hit(x, y))
    }

    /// What a press dismisses, given what it landed on: `hit` is the popup
    /// the pointer hit list put in front at the press (`None` for anything
    /// that is not a popup). The rule is [`PopupTree::dismiss_for_press`]'s.
    pub fn dismiss_for_hit(&self, hit: Option<&TileId>) -> Vec<TileId> {
        let doomed = |e: &Entry| !e.sticky;
        match hit.filter(|h| self.contains(h)) {
            None => self.entries.iter().filter(|e| doomed(e)).map(|e| e.id.clone()).collect(),
            Some(hit) => {
                let keep = self.path_to(hit);
                self.entries
                    .iter()
                    .filter(|e| doomed(e) && !keep.contains(&e.id))
                    .map(|e| e.id.clone())
                    .collect()
            }
        }
    }

    /// `id` and all its popup ancestors.
    fn path_to(&self, id: &TileId) -> Vec<TileId> {
        let mut out = vec![id.clone()];
        let mut cur = id.clone();
        for _ in 0..MAX_CHAIN_WALK {
            match self.parent_of(&cur) {
                Some(p) if self.contains(p) => {
                    out.push(p.clone());
                    cur = p.clone();
                }
                _ => break,
            }
        }
        out
    }
}

/// Bound on any parent walk. Four is the protocol's `MAX_POPUP_DEPTH`; the
/// walk allows more so a bug shows up as a wrong answer rather than a hang.
const MAX_CHAIN_WALK: usize = 16;

/// Every (popup, parent) pair, in creation order, for [`interleave`].
impl PopupTree {
    pub fn chain_pairs(&self) -> Vec<(TileId, TileId)> {
        self.entries.iter().map(|e| (e.id.clone(), e.parent.clone())).collect()
    }
}

/// Splice each surface's popup chain in immediately after it, depth-first.
///
/// `order` is E1's `attach_order` output -- the complete back-to-front list of
/// everything the window manager attaches. Both the stacking reorder and the
/// hit list consume this, which is what stops z-order and hit-order from
/// drifting apart: "immediately above its parent, whatever band that is" is
/// stated once.
///
/// Generic over the element type for the same reason `attach_order` is: the
/// stacking pass works in Flatland `TransformId`s and the hit pass in
/// `TileId`s, and one of them having its own copy of this rule is exactly the
/// divergence the function exists to prevent.
pub fn interleave<T: Clone + Eq + std::hash::Hash>(order: &[T], chains: &[(T, T)]) -> Vec<T> {
    let mut children: HashMap<&T, Vec<&T>> = HashMap::new();
    for (child, parent) in chains {
        children.entry(parent).or_default().push(child);
    }
    let mut out = Vec::with_capacity(order.len() + chains.len());
    for id in order {
        out.push(id.clone());
        push_chain(id, &children, &mut out);
    }
    // A popup whose parent is not in `order` -- a window on another workspace,
    // or one already removed -- is deliberately dropped rather than appended.
    // It has nothing to sit above, and appending would put it over the whole
    // desktop, which is the most visible possible failure.
    out
}

fn push_chain<T: Clone + Eq + std::hash::Hash>(
    parent: &T,
    children: &HashMap<&T, Vec<&T>>,
    out: &mut Vec<T>,
) {
    let Some(kids) = children.get(parent) else { return };
    for kid in kids {
        if out.contains(kid) {
            continue;
        }
        out.push((*kid).clone());
        push_chain(*kid, children, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> TileId {
        TileId(s.to_string())
    }

    fn work() -> Rect {
        Rect { x: 0, y: 0, w: 1000, h: 1000 }
    }

    fn base() -> Positioner {
        Positioner {
            sticky: false,
            anchor_rect: Rect { x: 100, y: 100, w: 50, h: 20 },
            width: 200,
            height: 300,
            anchor: Corner::BottomLeft,
            gravity: Corner::BottomRight,
            offset_x: 0,
            offset_y: 0,
            adjust: Adjust::NONE,
        }
    }

    #[test]
    fn corner_axes_round_trip() {
        for c in [
            Corner::Center,
            Corner::Top,
            Corner::Bottom,
            Corner::Left,
            Corner::Right,
            Corner::TopLeft,
            Corner::BottomLeft,
            Corner::TopRight,
            Corner::BottomRight,
        ] {
            assert_eq!(Corner::from_sides(c.x(), c.y()), c, "{c:?}");
        }
    }

    #[test]
    fn an_installed_applets_popup_is_a_third_at_most_and_never_sticky() {
        let big = Positioner { width: 1900, height: 1000, sticky: true, ..base() };
        let b = big.bounded_for_installed(1920, 1080);
        assert_eq!((b.width, b.height, b.sticky), (640, 360, false));
        let small = base().bounded_for_installed(1920, 1080);
        assert_eq!((small.width, small.height), (200, 300), "a menu is untouched");
        assert_eq!(small.anchor_rect, base().anchor_rect);

        // So it is never raised over a fullscreen window: the window manager
        // raises only the panel's sticky popups (`raised_popups`).
        let mut t = PopupTree::new();
        t.insert_with(id("applet_menu"), id("shell:camellia_panel"), work(), b.sticky);
        t.insert_with(id("toast"), id("shell:camellia_panel"), work(), true);
        assert_eq!(t.sticky_children(|p| p.0 == "shell:camellia_panel"), vec![id("toast")]);
    }

    #[test]
    fn menu_opens_below_its_button() {
        // The canonical case: anchor at the button's bottom-left, popup grows
        // down and to the right from there.
        let r = place((0, 0), &base(), work());
        assert_eq!(r, Rect { x: 100, y: 120, w: 200, h: 300 });
    }

    #[test]
    fn anchor_rect_is_parent_relative() {
        let r = place((40, 7), &base(), work());
        assert_eq!(r, Rect { x: 140, y: 127, w: 200, h: 300 });
    }

    #[test]
    fn offset_applies_after_anchor_and_gravity() {
        let p = Positioner { offset_x: -5, offset_y: 3, ..base() };
        let r = place((0, 0), &p, work());
        assert_eq!(r, Rect { x: 95, y: 123, w: 200, h: 300 });
    }

    #[test]
    fn gravity_low_places_the_popup_before_the_anchor() {
        // The inversion `axis_origin` documents: a popup with top-left gravity
        // ends at the anchor point rather than starting there.
        let p = Positioner { gravity: Corner::TopLeft, ..base() };
        let r = place((0, 0), &p, work());
        assert_eq!(r, Rect { x: 100 - 200, y: 120 - 300, w: 200, h: 300 });
    }

    #[test]
    fn centre_gravity_straddles_the_anchor() {
        let p = Positioner { anchor: Corner::Center, gravity: Corner::Center, ..base() };
        let r = place((0, 0), &p, work());
        // Anchor point is the rect's centre: (125, 110).
        assert_eq!(r, Rect { x: 125 - 100, y: 110 - 150, w: 200, h: 300 });
    }

    #[test]
    fn every_anchor_gravity_pair_places_somewhere_and_keeps_its_size() {
        // The 81-case sweep. It cannot assert one rect, but it can assert the
        // two invariants that hold for all of them: the size is untouched
        // without constraint adjustment, and the origin is a pure function of
        // the two decomposed axes -- which is what makes the x adjustment
        // provably independent of y below.
        let all = [
            Corner::Center,
            Corner::Top,
            Corner::Bottom,
            Corner::Left,
            Corner::Right,
            Corner::TopLeft,
            Corner::BottomLeft,
            Corner::TopRight,
            Corner::BottomRight,
        ];
        for a in all {
            for g in all {
                let p = Positioner { anchor: a, gravity: g, ..base() };
                let r = place((0, 0), &p, work());
                assert_eq!((r.w, r.h), (200, 300), "{a:?}/{g:?} resized without being asked");
                let ax = axis_anchor(100, 50, a.x());
                let ay = axis_anchor(100, 20, a.y());
                assert_eq!(r.x, axis_origin(ax, 200, g.x()), "{a:?}/{g:?} x");
                assert_eq!(r.y, axis_origin(ay, 300, g.y()), "{a:?}/{g:?} y");
            }
        }
    }

    #[test]
    fn no_adjustment_leaves_a_popup_constrained() {
        // Deliberate: the protocol says so, and a silent clamp would hide a
        // positioner bug behind a plausible-looking menu.
        let p = Positioner { anchor_rect: Rect { x: 900, y: 900, w: 50, h: 20 }, ..base() };
        let r = place((0, 0), &p, work());
        assert_eq!(r.x, 900);
        assert!(r.x + r.w as i32 > 1000);
    }

    #[test]
    fn flip_y_opens_a_menu_upwards_at_the_bottom_edge() {
        let p = Positioner {
            anchor_rect: Rect { x: 100, y: 900, w: 50, h: 20 },
            adjust: Adjust { flip_y: true, ..Adjust::NONE },
            ..base()
        };
        let r = place((0, 0), &p, work());
        // Anchor flips to the button's *top*, gravity to "above": the menu now
        // ends where the button starts.
        assert_eq!(r.y, 900 - 300);
        assert_eq!(r.x, 100, "an y-axis adjustment must not move x");
    }

    #[test]
    fn flip_is_per_axis() {
        let p = Positioner {
            anchor_rect: Rect { x: 900, y: 900, w: 50, h: 20 },
            adjust: Adjust { flip_x: true, flip_y: true, ..Adjust::NONE },
            ..base()
        };
        let r = place((0, 0), &p, work());
        // x: the anchor flips to the button's *right* edge (900 + 50) and the
        // gravity to "before it", so 950 - 200. Not 900 - 200 -- flipping
        // mirrors the anchor onto the rectangle's other edge, it does not
        // reflect the popup about the edge it was already on.
        assert_eq!(r, Rect { x: 750, y: 900 - 300, w: 200, h: 300 });
    }

    #[test]
    fn flip_wins_before_slide_when_it_fits() {
        // Worth pinning as its own case: a 600-wide popup anchored at 950
        // looks like it must slide, but flipping puts it at 960 - 600 = 360,
        // which fits -- so the flip is taken and the slide never runs. The
        // ordering is not decoration.
        let p = Positioner {
            anchor_rect: Rect { x: 950, y: 100, w: 10, h: 20 },
            width: 600,
            adjust: Adjust { flip_x: true, slide_x: true, ..Adjust::NONE },
            ..base()
        };
        assert_eq!(place((0, 0), &p, work()).x, 360);
    }

    #[test]
    fn slide_is_used_when_flipping_does_not_help() {
        // Both placements overrun: 500..1100 to the right, -90..510 flipped.
        // Only then does sliding pin it to the edge.
        let p = Positioner {
            anchor_rect: Rect { x: 500, y: 100, w: 10, h: 20 },
            width: 600,
            adjust: Adjust { flip_x: true, slide_x: true, ..Adjust::NONE },
            ..base()
        };
        let r = place((0, 0), &p, work());
        assert_eq!(r.x, 400, "slid back to the work area's right edge");
        assert_eq!(r.w, 600, "sliding must not resize");
    }

    #[test]
    fn slide_prefers_the_low_edge_when_the_popup_is_too_big() {
        let p =
            Positioner { width: 1200, adjust: Adjust { slide_x: true, ..Adjust::NONE }, ..base() };
        let r = place((0, 0), &p, work());
        assert_eq!(r.x, 0, "a popup wider than the work area shows its start");
        assert_eq!(r.w, 1200);
    }

    #[test]
    fn resize_is_the_last_resort_and_only_past_the_work_area() {
        let p = Positioner {
            height: 1400,
            adjust: Adjust { slide_y: true, resize_y: true, ..Adjust::NONE },
            ..base()
        };
        let r = place((0, 0), &p, work());
        assert_eq!((r.y, r.h), (0, 1000));
    }

    #[test]
    fn adjustment_respects_a_work_area_that_is_not_at_the_origin() {
        // E1's struts: a top panel moves the work area down, and a menu must
        // slide against *that*, not against the display.
        let w = Rect { x: 0, y: 32, w: 1000, h: 968 };
        let p = Positioner {
            anchor_rect: Rect { x: 100, y: 0, w: 50, h: 20 },
            gravity: Corner::TopRight,
            adjust: Adjust { slide_y: true, ..Adjust::NONE },
            ..base()
        };
        let r = place((0, 0), &p, w);
        assert_eq!(r.y, 32);
    }

    #[test]
    fn a_chain_resolves_by_composition() {
        // Three deep: each level is placed against the resolved origin of the
        // one above, which is the whole of what "parent-relative" means.
        let menu = place((200, 100), &base(), work());
        assert_eq!((menu.x, menu.y), (300, 220));
        let sub = Positioner {
            anchor_rect: Rect { x: 0, y: 40, w: 200, h: 24 },
            anchor: Corner::TopRight,
            gravity: Corner::BottomRight,
            width: 150,
            height: 120,
            ..base()
        };
        let sub_rect = place((menu.x, menu.y), &sub, work());
        assert_eq!((sub_rect.x, sub_rect.y), (500, 260));
        let subsub = place((sub_rect.x, sub_rect.y), &sub, work());
        assert_eq!((subsub.x, subsub.y), (700, 300));
    }

    fn tree() -> PopupTree {
        // window "w" -> menu "m" -> submenu "s"; and a second menu "m2" on the
        // same window, so "dismiss the siblings" has something to dismiss.
        let mut t = PopupTree::new();
        t.insert(id("m"), id("w"), Rect { x: 100, y: 100, w: 200, h: 200 });
        t.insert(id("s"), id("m"), Rect { x: 250, y: 150, w: 200, h: 200 });
        t.insert(id("m2"), id("w"), Rect { x: 600, y: 100, w: 100, h: 100 });
        t
    }

    #[test]
    fn root_is_the_first_non_popup_ancestor() {
        let t = tree();
        assert_eq!(t.root_of(&id("s")), Some(id("w")));
        assert_eq!(t.root_of(&id("m")), Some(id("w")));
        assert_eq!(t.root_of(&id("w")), None);
    }

    #[test]
    fn depth_counts_popup_ancestors() {
        let t = tree();
        assert_eq!(t.depth_below(&id("w")), 0);
        assert_eq!(t.depth_below(&id("m")), 1);
        assert_eq!(t.depth_below(&id("s")), 2);
    }

    #[test]
    fn press_outside_everything_dismisses_the_lot() {
        let t = tree();
        let mut got = t.dismiss_for_press(10, 10);
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")]);
    }

    #[test]
    fn press_in_a_submenu_keeps_its_whole_path() {
        // C7 SS9's lesson, in the case it was learned on: the submenu overlaps
        // the menu, so a single-rectangle test would have dismissed the menu
        // that owns it. Only "m2", off on its own, goes.
        let t = tree();
        assert_eq!(t.dismiss_for_press(400, 300), vec![id("m2")]);
    }

    #[test]
    fn press_back_up_in_the_menu_closes_the_submenu() {
        let t = tree();
        let mut got = t.dismiss_for_press(120, 120);
        got.sort();
        assert_eq!(got, vec![id("m2"), id("s")]);
    }

    // E5: "m", "s" and "m2" as above, plus a sticky toast "t" hanging off a
    // shell surface "p", off in the top-right where nothing overlaps it.
    fn tree_with_toast() -> PopupTree {
        let mut t = tree();
        t.insert_with(id("t"), id("p"), Rect { x: 1500, y: 40, w: 380, h: 120 }, true);
        t
    }

    #[test]
    fn a_sticky_popup_survives_a_press_outside_everything() {
        let t = tree_with_toast();
        let mut got = t.dismiss_for_press(10, 10);
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")]);
        assert!(t.is_sticky(&id("t")));
        assert!(!t.is_sticky(&id("m")));
    }

    #[test]
    fn a_sticky_popup_survives_a_press_inside_a_menu_beside_it() {
        // Inside "s": the menu's path is kept, "m2" goes -- and the toast,
        // which is on nobody's path, must not.
        let t = tree_with_toast();
        assert_eq!(t.dismiss_for_press(400, 300), vec![id("m2")]);
    }

    #[test]
    fn a_press_inside_a_sticky_popup_closes_the_menus_beside_it() {
        let t = tree_with_toast();
        let mut got = t.dismiss_for_press(1600, 100);
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")]);
    }

    /// A press that lands on something in front of a popup -- a fullscreen
    /// window, a raised toast, the launcher -- is outside every popup, even
    /// inside a popup's rectangle: the window manager asks with what its hit
    /// list resolved, not with the point.
    #[test]
    fn a_press_on_what_covers_a_popup_dismisses_it() {
        let t = tree_with_toast();
        assert_eq!(t.dismiss_for_press(400, 300), vec![id("m2")], "the point is inside s");
        let mut got = t.dismiss_for_hit(None);
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")], "but a window took the press");
        assert_eq!(t.dismiss_for_hit(Some(&id("s"))), vec![id("m2")]);
        let mut got = t.dismiss_for_hit(Some(&id("not_a_popup")));
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")]);
    }

    #[test]
    fn escape_and_a_workspace_switch_see_only_the_non_sticky() {
        let t = tree_with_toast();
        let mut got = t.non_sticky_ids();
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")]);
    }

    #[test]
    fn a_sticky_popup_is_still_in_its_parents_chains_and_subtree() {
        // ParentGone is not exempted: a shell surface dying takes its toast.
        let t = tree_with_toast();
        assert_eq!(t.chains_rooted_at(&id("p")), vec![id("t")]);
        // And a sticky child of a normal popup goes with that popup's subtree.
        let mut t = t;
        t.insert_with(id("ts"), id("m2"), Rect { x: 0, y: 0, w: 10, h: 10 }, true);
        assert_eq!(t.subtree(&id("m2")), vec![id("m2"), id("ts")]);
    }

    #[test]
    fn stickiness_survives_a_reposition() {
        let mut t = tree_with_toast();
        t.set_rect(&id("t"), Rect { x: 1500, y: 200, w: 380, h: 120 });
        assert!(t.is_sticky(&id("t")));
        assert_eq!(t.rect_of(&id("t")).unwrap().y, 200);
    }

    #[test]
    fn overlapping_popups_resolve_to_the_newer_one() {
        // (260, 160) is inside both "m" and "s". The submenu is on top.
        let t = tree();
        assert_eq!(t.hit(260, 160), Some(&id("s")));
    }

    #[test]
    fn a_parent_surface_dismisses_every_chain_it_owns() {
        let t = tree();
        let mut got = t.chains_rooted_at(&id("w"));
        got.sort();
        assert_eq!(got, vec![id("m"), id("m2"), id("s")]);
    }

    #[test]
    fn subtree_is_parents_before_children() {
        let t = tree();
        assert_eq!(t.subtree(&id("m")), vec![id("m"), id("s")]);
        assert_eq!(t.subtree(&id("m2")), vec![id("m2")]);
    }

    #[test]
    fn interleave_puts_a_chain_directly_above_its_parent() {
        let t = tree();
        let order = vec![id("panel"), id("w"), id("other"), id("top_bar")];
        assert_eq!(
            interleave(&order, &t.chain_pairs()),
            vec![id("panel"), id("w"), id("m"), id("s"), id("m2"), id("other"), id("top_bar"),]
        );
    }

    #[test]
    fn interleave_drops_a_popup_whose_parent_is_not_attached() {
        // A window on another workspace. Appending would put its menu above
        // the entire desktop, which is the most visible possible failure.
        let t = tree();
        let order = vec![id("other")];
        assert_eq!(interleave(&order, &t.chain_pairs()), vec![id("other")]);
    }

    #[test]
    fn interleave_is_stable_for_an_empty_tree() {
        let order = vec![id("a"), id("b")];
        assert_eq!(interleave(&order, &PopupTree::new().chain_pairs()), order);
    }

    #[test]
    fn a_zero_extent_positioner_is_refused_rather_than_clamped() {
        assert!(base().is_valid());
        assert!(!Positioner { width: 0, ..base() }.is_valid());
        assert!(!Positioner { height: 0, ..base() }.is_valid());
    }

    #[test]
    fn adjust_bits_match_the_fidl() {
        assert_eq!(Adjust::from_bits(0x01), Adjust { slide_x: true, ..Adjust::NONE });
        assert_eq!(Adjust::from_bits(0x08), Adjust { flip_y: true, ..Adjust::NONE });
        assert_eq!(
            Adjust::from_bits(0x3f),
            Adjust {
                slide_x: true,
                slide_y: true,
                flip_x: true,
                flip_y: true,
                resize_x: true,
                resize_y: true
            }
        );
        assert_eq!(Adjust::from_bits(0), Adjust::NONE);
    }
}
