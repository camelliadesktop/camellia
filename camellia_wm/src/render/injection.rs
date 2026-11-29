// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! G4.2 — the pointer interposer's decision engines, with no FIDL in sight.
//!
//! Once the WM owns an infinite hit region it receives *every* mouse sample,
//! including the ones that used to go straight to a child view. Two pure
//! questions follow, and both live here so they can be tested off-device:
//!
//! 1. **Where does this sample go?** [`Router`] — WM-owned chrome, or
//!    re-injected into one child — including the press-drag latch that keeps a
//!    stream on the window it started in ([documentation/g4_wm_cursor.md] §7.3,
//!    spike question S5), and the `ADD`/`CHANGE`/`REMOVE` phase stream each
//!    child must see.
//! 2. **Which injector devices should exist?** [`DeviceLedger`] — the
//!    registered-device set tracked against the live window set, so a closed or
//!    parked window's device is torn down exactly once and never leaks.
//!
//! `crate::injector` is the thin Flatland/FIDL adapter that executes what these
//! decide.

use std::collections::HashSet;

use crate::layout::TileId;
use crate::render::hover::HoverTarget;

/// Who should receive a pointer sample.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Route {
    /// The WM handles it itself (chrome, or empty desktop). Nothing is
    /// injected — this is the path that already existed before G4.
    #[default]
    Wm,
    /// Re-inject into this window's view.
    Child(TileId),
}

/// One injector action for a child's event stream. The phases are
/// `fuchsia.ui.pointerinjector`'s: a child sees `Add` when the pointer arrives,
/// `Change` while it stays, and `Remove` when it leaves — so a client's own
/// hover state stays correct even though it no longer owns the hit test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InjectAction {
    Add(TileId),
    Change(TileId),
    Remove(TileId),
    /// C6a: the window manager has taken this window's press over as a grab.
    /// `CANCEL` is `fuchsia.ui.pointerinjector`'s "the event stream is no
    /// longer available" (`event.fidl:26`) and is *not* interchangeable with
    /// `Remove`: `Remove` means the pointer left normally, which a client is
    /// entitled to treat as a completed click, while `Cancel` unwinds whatever
    /// interaction the press had started. Without it both the application and
    /// the window manager believe they are dragging.
    Cancel(TileId),
}

impl InjectAction {
    pub fn tile(&self) -> &TileId {
        match self {
            InjectAction::Add(id)
            | InjectAction::Change(id)
            | InjectAction::Remove(id)
            | InjectAction::Cancel(id) => id,
        }
    }
}

/// What one sample resolves to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Routing {
    pub route: Route,
    /// Actions to perform, in order. At most two: a `Remove` for the window
    /// being left, then an `Add`/`Change` for the one being entered.
    pub actions: Vec<InjectAction>,
    /// `true` when this sample is a button-press that should raise the target
    /// window. Universal click-to-raise (A7): the WM raises **before** the
    /// event reaches the app, so the raise can never land a round-trip late,
    /// and it works for clients that never heard of `ActivateSelf`.
    pub raise: bool,
}

/// Routes pointer samples between WM chrome and child views, holding the
/// press-drag latch.
///
/// Latching is WM-side rather than delegated to a Scenic dispatch policy: the
/// WM already resolved the target, so holding it here is both cheaper and more
/// precise, and it is the same latch C7's hover tracker pins its highlight to.
#[derive(Clone, Debug, Default)]
pub struct Router {
    /// Set on the first button-press, cleared when the last button releases.
    latch: Option<Route>,
    /// The child currently in the middle of an injected stream (has had `Add`
    /// but not `Remove`), so phases stay well-formed.
    open_stream: Option<TileId>,
    /// Button mask as of the previous sample, for press/release edges.
    prev_buttons: u64,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` while a button is held (the stream is latched to one route).
    pub fn is_latched(&self) -> bool {
        self.latch.is_some()
    }

    /// The child with an open injected stream, if any.
    pub fn open_stream(&self) -> Option<&TileId> {
        self.open_stream.as_ref()
    }

    /// Resolve one sample.
    ///
    /// `target` is C7's hover classification for this position; `buttons` is
    /// the pressed-button mask for this sample.
    pub fn route(&mut self, target: &HoverTarget, buttons: u64) -> Routing {
        let was_pressed = self.prev_buttons != 0;
        let is_pressed = buttons != 0;
        self.prev_buttons = buttons;

        // The latch is taken on the first press and held until the last
        // release, so a drag that leaves the window still lands on it.
        if is_pressed && !was_pressed {
            self.latch = Some(route_for(target));
        } else if !is_pressed {
            self.latch = None;
        }

        let route = self.latch.clone().unwrap_or_else(|| route_for(target)); // Only the press that *takes* the latch raises. A second button
        // pressed mid-drag is part of the same interaction and must not
        // re-raise (nor re-target), or a right-click during a drag would
        // restack the desktop under the user.
        let raise = is_pressed && !was_pressed && matches!(route, Route::Child(_));

        let mut actions = Vec::new();
        match &route {
            Route::Wm => {
                // Leaving a child for chrome closes its stream, so the app does
                // not think the pointer is still inside it.
                if let Some(open) = self.open_stream.take() {
                    actions.push(InjectAction::Remove(open));
                }
            }
            Route::Child(id) => match &self.open_stream {
                Some(open) if open == id => actions.push(InjectAction::Change(id.clone())),
                Some(open) => {
                    actions.push(InjectAction::Remove(open.clone()));
                    actions.push(InjectAction::Add(id.clone()));
                    self.open_stream = Some(id.clone());
                }
                None => {
                    actions.push(InjectAction::Add(id.clone()));
                    self.open_stream = Some(id.clone());
                }
            },
        }
        Routing { route, actions, raise }
    }

    /// The tile the current press is latched to, if the latch names a child.
    ///
    /// This is C6a's whole access control for `StartMove`/`StartResize`, and
    /// §6 of its design is why it needs to be nothing more: the window manager
    /// decided whether to deliver that press, so asking itself whether one is
    /// live *right now* is unforgeable by construction — no serial, no
    /// cross-process token, no replay window.
    pub fn latched_tile(&self) -> Option<&TileId> {
        self.latch.as_ref().and_then(route_tile)
    }

    /// Take the current press over from the child that owns it (C6a §5.3).
    ///
    /// Two things happen, and both are load bearing. The open stream is
    /// **cancelled**, so the client unwinds its own drag state machine rather
    /// than waiting for events that will never arrive. And the latch is
    /// re-pointed at [`Route::Wm`] for the remainder of the press, so the rest
    /// of the drag cannot re-enter the client just because the pointer is still
    /// over its pixels — which is what would otherwise happen the moment the
    /// next sample was classified by position.
    ///
    /// Idempotent: a second call while the same press is still held is a no-op,
    /// which is what makes a client that spams the verb harmless.
    pub fn take_over(&mut self) -> Option<InjectAction> {
        self.latch = Some(Route::Wm);
        self.open_stream.take().map(InjectAction::Cancel)
    }

    /// A window went away (closed, minimized, or parked on another workspace).
    /// Drops any open stream pointing at it; the returned action, if any,
    /// must still be attempted so a live client is not left mid-stream.
    ///
    /// **A latch pointing at it is re-pointed at the WM, not cleared** (E5
    /// §14.8). If the press that the latch holds is still down, clearing it
    /// would let the very next sample re-enter *whatever is under the
    /// pointer* by position, handing that client the tail of a press and a
    /// release it never saw begin -- the hazard C6a §5.3 names for
    /// `take_over`, met here by a toast dismissed on its own press over a
    /// libcosmic window's header: the window got a whole click on its
    /// minimize button. The remainder of the press now goes to the WM, which
    /// ignores a release it has no grab for, and the next press latches
    /// afresh.
    pub fn forget(&mut self, id: &TileId) -> Option<InjectAction> {
        if self.latch.as_ref().map(route_tile) == Some(Some(id)) {
            self.latch = if self.prev_buttons != 0 { Some(Route::Wm) } else { None };
        }
        match &self.open_stream {
            Some(open) if open == id => {
                self.open_stream = None;
                Some(InjectAction::Remove(id.clone()))
            }
            _ => None,
        }
    }
}

fn route_tile(r: &Route) -> Option<&TileId> {
    match r {
        Route::Wm => None,
        Route::Child(id) => Some(id),
    }
}

/// Where a sample belongs, ignoring the latch. Chrome and the bare desktop are
/// the WM's; anything inside a client's own pixels is the client's.
pub fn route_for(target: &HoverTarget) -> Route {
    match target {
        HoverTarget::Body(id) => Route::Child(id.clone()),
        HoverTarget::Title(_)
        | HoverTarget::Control(_, _)
        | HoverTarget::RingEdge(_, _)
        | HoverTarget::Desktop => Route::Wm,
    }
}

// --- device lifecycle --------------------------------------------------

/// What the FIDL layer must do to keep the registered injector devices in step
/// with the live window set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceOp {
    /// Register an injector `Device` targeting this window's view.
    Register(TileId),
    /// Drop the `Device` proxy for this window.
    Unregister(TileId),
}

/// Models which windows have a registered injector device.
///
/// Devices are created **lazily** — on the first sample actually routed to a
/// window — rather than eagerly at window insert, because most windows never
/// see the pointer, and every device is a channel plus a Scenic-side
/// registration. They are dropped as soon as the window leaves.
#[derive(Clone, Debug, Default)]
pub struct DeviceLedger {
    registered: HashSet<TileId>,
}

impl DeviceLedger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_registered(&self, id: &TileId) -> bool {
        self.registered.contains(id)
    }

    pub fn len(&self) -> usize {
        self.registered.len()
    }

    pub fn is_empty(&self) -> bool {
        self.registered.is_empty()
    }

    /// A sample is about to be injected into `id`. Returns the registration op
    /// if this is the first one.
    pub fn ensure(&mut self, id: &TileId) -> Option<DeviceOp> {
        if self.registered.contains(id) {
            return None;
        }
        self.registered.insert(id.clone());
        Some(DeviceOp::Register(id.clone()))
    }

    /// A window went away. Idempotent: removing a window twice (a close racing
    /// a workspace park — the A5 lifecycle class) unregisters once.
    pub fn remove(&mut self, id: &TileId) -> Option<DeviceOp> {
        self.registered.remove(id).then(|| DeviceOp::Unregister(id.clone()))
    }

    /// Reconcile against the authoritative live set, dropping devices for
    /// windows that vanished without a removal being observed (the injector
    /// channel also closes itself when the target leaves the view tree, so
    /// this keeps our bookkeeping from outliving Scenic's).
    pub fn retain_live(&mut self, live: &HashSet<TileId>) -> Vec<DeviceOp> {
        let stale: Vec<TileId> = self.registered.difference(live).cloned().collect();
        for id in &stale {
            self.registered.remove(id);
        }
        stale.into_iter().map(DeviceOp::Unregister).collect()
    }
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grabs::ResizeEdge;

    fn tid(s: &str) -> TileId {
        TileId(s.to_string())
    }

    const LEFT: u64 = 1 << 1;
    const RIGHT: u64 = 1 << 2;

    /// G4 §6 test 3: the target-resolution table. The ring band and title are
    /// WM-consumed; the body is injected; the desktop is nobody's.
    #[test]
    fn target_resolution_table() {
        assert_eq!(route_for(&HoverTarget::Desktop), Route::Wm);
        assert_eq!(route_for(&HoverTarget::Title(tid("a"))), Route::Wm);
        for control in crate::render::control_icons::WindowControl::ALL {
            assert_eq!(route_for(&HoverTarget::Control(tid("a"), control)), Route::Wm);
        }
        assert_eq!(route_for(&HoverTarget::RingEdge(tid("a"), ResizeEdge::Left)), Route::Wm);
        assert_eq!(route_for(&HoverTarget::Body(tid("a"))), Route::Child(tid("a")));
    }

    #[test]
    fn entering_and_leaving_a_body_bracket_the_stream() {
        let mut r = Router::new();
        // Desktop first: nothing to inject.
        assert_eq!(r.route(&HoverTarget::Desktop, 0).actions, vec![]);
        // Into a body: ADD.
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Add(tid("a"))]
        );
        // Still inside: CHANGE.
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Change(tid("a"))]
        );
        // Onto the WM's title bar: REMOVE, and the WM takes the sample.
        let out = r.route(&HoverTarget::Title(tid("a")), 0);
        assert_eq!(out.route, Route::Wm);
        assert_eq!(out.actions, vec![InjectAction::Remove(tid("a"))]);
        assert_eq!(r.open_stream(), None);
    }

    #[test]
    fn crossing_directly_between_two_bodies_closes_then_opens() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("a")), 0);
        let out = r.route(&HoverTarget::Body(tid("b")), 0);
        assert_eq!(out.actions, vec![InjectAction::Remove(tid("a")), InjectAction::Add(tid("b"))]);
        assert_eq!(r.open_stream(), Some(&tid("b")));
    }

    /// S5: a press inside a window keeps the stream on that window even when
    /// the drag wanders over chrome, another window, or off the desktop.
    #[test]
    fn press_drag_stays_latched_across_boundaries() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("a")), 0);
        let out = r.route(&HoverTarget::Body(tid("a")), LEFT);
        assert_eq!(out.route, Route::Child(tid("a")));
        assert!(out.raise, "a press inside a body raises it");
        assert!(r.is_latched());

        for hover in [
            HoverTarget::Body(tid("b")),
            HoverTarget::Title(tid("b")),
            HoverTarget::Desktop,
            HoverTarget::RingEdge(tid("b"), ResizeEdge::Left),
        ] {
            let out = r.route(&hover, LEFT);
            assert_eq!(out.route, Route::Child(tid("a")), "latch broke over {hover:?}");
            assert_eq!(out.actions, vec![InjectAction::Change(tid("a"))]);
            assert!(!out.raise, "only the initial press raises");
        }

        // Release over the desktop: the latch drops and routing is free again.
        let out = r.route(&HoverTarget::Desktop, 0);
        assert!(!r.is_latched());
        assert_eq!(out.route, Route::Wm);
        assert_eq!(out.actions, vec![InjectAction::Remove(tid("a"))]);
    }

    /// The mirror case: a press that starts on WM chrome (a title-bar drag)
    /// must never be injected, however far it strays over a client body.
    #[test]
    fn chrome_press_never_leaks_into_a_client() {
        let mut r = Router::new();
        let out = r.route(&HoverTarget::Title(tid("a")), LEFT);
        assert_eq!(out.route, Route::Wm);
        assert!(!out.raise);
        for hover in [HoverTarget::Body(tid("b")), HoverTarget::Body(tid("a"))] {
            let out = r.route(&hover, LEFT);
            assert_eq!(out.route, Route::Wm);
            assert!(out.actions.is_empty());
        }
    }

    /// A second button pressed mid-drag must not re-latch or re-raise.
    #[test]
    fn secondary_button_does_not_relatch() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("a")), LEFT);
        let out = r.route(&HoverTarget::Body(tid("b")), LEFT | RIGHT);
        assert_eq!(out.route, Route::Child(tid("a")));
        assert!(!out.raise);
        // Releasing only the primary keeps the latch until the mask empties.
        let out = r.route(&HoverTarget::Body(tid("b")), RIGHT);
        assert_eq!(out.route, Route::Child(tid("a")));
        assert!(r.is_latched());
        let out = r.route(&HoverTarget::Body(tid("b")), 0);
        assert_eq!(out.route, Route::Child(tid("b")));
        assert!(!r.is_latched());
    }

    #[test]
    fn an_undelivered_add_must_not_be_followed_by_a_change() {
        // The window's `ViewRef` had not resolved yet, so the injector could
        // not register a device and the `Add` was dropped. If the router keeps
        // its stream open, the *next* sample makes a `Change` the first event
        // the eventually-registered device ever sees -- and Scenic answers
        // `invalid event stream: invalid-start` by closing the channel, so that
        // window never takes pointer input again.
        let mut r = Router::new();
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Add(tid("a"))]
        );
        // The injector reports the `Add` as undelivered.
        r.forget(&tid("a"));
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Add(tid("a"))],
            "the retry must be an Add, not a Change"
        );
    }

    #[test]
    fn a_dead_device_is_recovered_by_forgetting_its_window() {
        // The self-heal that G4's inject-error path leans on, and that B12a
        // made load bearing. Scenic closes an injector device whose target has
        // left the view tree; the runtime drops the device and re-registers on
        // the next sample. But a *fresh* device has never seen an `Add`, so the
        // router must not go on emitting `Change` for it -- forgetting the
        // window is what restarts the stream properly.
        let mut r = Router::new();
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Add(tid("a"))]
        );
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Change(tid("a"))],
            "an open stream continues with Change"
        );
        // The inject failed and the device was dropped.
        r.forget(&tid("a"));
        assert_eq!(
            r.route(&HoverTarget::Body(tid("a")), 0).actions,
            vec![InjectAction::Add(tid("a"))],
            "the replacement device must be opened with an Add"
        );
    }

    #[test]
    fn forgetting_the_streamed_window_closes_the_stream_once() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("a")), LEFT);
        assert_eq!(r.forget(&tid("b")), None);
        assert_eq!(r.forget(&tid("a")), Some(InjectAction::Remove(tid("a"))));
        assert_eq!(r.forget(&tid("a")), None);
        assert!(r.is_latched(), "the held press is re-pointed at the WM, not dropped");
        // Routing recovers: the release clears the latch and the next body
        // hit opens a fresh stream.
        assert_eq!(
            r.route(&HoverTarget::Body(tid("c")), 0).actions,
            vec![InjectAction::Add(tid("c"))]
        );
    }

    /// E5 §14.8: a popup dismissed by its own press must not hand the rest
    /// of that press to the window under it.
    #[test]
    fn forgetting_the_latched_window_mid_press_swallows_the_rest_of_the_press() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("toast")), LEFT);
        assert_eq!(r.forget(&tid("toast")), Some(InjectAction::Remove(tid("toast"))));
        // Still held, now over the window beneath: routed to the WM, no
        // stream opened into the window.
        let held = r.route(&HoverTarget::Body(tid("under")), LEFT);
        assert_eq!(held.route, Route::Wm);
        assert!(held.actions.is_empty());
        assert!(!held.raise);
        // The release is classified by position, as after `take_over`: the
        // window under the pointer gets its hover stream (an `Add` at button
        // mask 0), which carries no press transition and so no click -- the
        // runtime derives press and release from mask *transitions* within a
        // stream. What must never happen is the held samples above.
        let released = r.route(&HoverTarget::Body(tid("under")), 0);
        assert_eq!(released.route, Route::Child(tid("under")));
        assert_eq!(released.actions, vec![InjectAction::Add(tid("under"))]);
        assert!(!released.raise);
        assert!(!r.is_latched());
        // The next press is a fresh click on the window, raise and all.
        let next = r.route(&HoverTarget::Body(tid("under")), LEFT);
        assert_eq!(next.route, Route::Child(tid("under")));
        assert_eq!(next.actions, vec![InjectAction::Change(tid("under"))]);
        assert!(next.raise);
    }

    /// DEBT15: a target that stops being one (the greeter hidden at login)
    /// and comes back with no sample in between (shown again at logout) is
    /// reopened with an `Add`, because its device is new. This holds only if
    /// every path that drops the device also forgets the router's stream,
    /// which is `forget_pointer_target`'s job.
    #[test]
    fn a_forgotten_target_that_returns_is_reopened_with_add() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("greeter")), LEFT);
        r.route(&HoverTarget::Body(tid("greeter")), 0);
        let _ = r.forget(&tid("greeter"));
        assert_eq!(
            r.route(&HoverTarget::Body(tid("greeter")), LEFT).actions,
            vec![InjectAction::Add(tid("greeter"))]
        );
    }

    #[test]
    fn forgetting_an_unpressed_latch_target_clears_it() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("a")), 0);
        r.forget(&tid("a"));
        assert!(!r.is_latched());
    }

    // --- device ledger -------------------------------------------------

    #[test]
    fn devices_register_lazily_and_unregister_once() {
        let mut l = DeviceLedger::new();
        assert_eq!(l.ensure(&tid("a")), Some(DeviceOp::Register(tid("a"))));
        assert_eq!(l.ensure(&tid("a")), None, "second sample reuses the device");
        assert!(l.is_registered(&tid("a")));
        assert_eq!(l.remove(&tid("a")), Some(DeviceOp::Unregister(tid("a"))));
        assert_eq!(l.remove(&tid("a")), None, "double removal is idempotent");
        assert!(l.is_empty());
    }

    #[test]
    fn retain_live_drops_devices_for_vanished_windows() {
        let mut l = DeviceLedger::new();
        l.ensure(&tid("a"));
        l.ensure(&tid("b"));
        let live: HashSet<TileId> = [tid("a")].into_iter().collect();
        let ops = l.retain_live(&live);
        assert_eq!(ops, vec![DeviceOp::Unregister(tid("b"))]);
        assert!(l.is_registered(&tid("a")) && !l.is_registered(&tid("b")));
        assert!(l.retain_live(&live).is_empty(), "reconcile is a fixed point");
    }

    /// A5-style churn property: under an arbitrary interleaving of window
    /// arrivals, pointer visits, and departures, the ledger never holds a
    /// device for a window that is not live, and never double-registers.
    #[test]
    fn churn_never_leaks_a_device() {
        let mut ledger = DeviceLedger::new();
        let mut live: HashSet<TileId> = HashSet::new();
        let mut registered_ops = 0i32;
        let mut unregistered_ops = 0i32;
        // Deterministic pseudo-random churn (no rand dep in a unit test).
        let mut seed = 0x5eed_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        for _ in 0..5000 {
            let id = tid(&format!("w{}", next() % 7));
            match next() % 3 {
                0 => {
                    live.insert(id.clone());
                }
                1 => {
                    // A sample routed to this window; only live windows can be
                    // hovered, mirroring `windows_for_hit`.
                    if live.contains(&id) && ledger.ensure(&id).is_some() {
                        registered_ops += 1;
                    }
                }
                _ => {
                    live.remove(&id);
                    if ledger.remove(&id).is_some() {
                        unregistered_ops += 1;
                    }
                }
            }
            // The invariant, checked every step.
            for reg in [tid("w0"), tid("w1"), tid("w2"), tid("w3"), tid("w4"), tid("w5"), tid("w6")]
            {
                assert!(
                    !ledger.is_registered(&reg) || live.contains(&reg),
                    "device for dead window {reg}"
                );
            }
            assert!(ledger.len() <= live.len());
        }
        // Every remaining device is accounted for by the op balance.
        assert_eq!(registered_ops - unregistered_ops, ledger.len() as i32);
        // Draining the live set drains the ledger.
        let ops = ledger.retain_live(&HashSet::new());
        assert_eq!(ops.len(), ledger_len_before(registered_ops, unregistered_ops));
        assert!(ledger.is_empty());
    }

    fn ledger_len_before(registered: i32, unregistered: i32) -> usize {
        (registered - unregistered) as usize
    }

    // --- C6a ---------------------------------------------------------

    /// C6a §7.4, stated as the assertion the design asks for: taking a grab
    /// from a latched child emits **exactly one** `Cancel` for that child, and
    /// no further `Change` for the rest of the drag.
    ///
    /// The second half is the one that bites. Clearing the latch alone would
    /// look right here and be wrong on device: the pointer is still over the
    /// client's pixels, so the very next sample would classify by position,
    /// re-`Add` the stream, and hand the application a fresh drag underneath
    /// the one the window manager is now running.
    #[test]
    fn take_over_cancels_once_and_keeps_the_rest_of_the_drag() {
        let mut r = Router::new();
        let body = HoverTarget::Body(tid("a"));
        // Hover, then press: the child has an open, latched stream.
        r.route(&body, 0);
        r.route(&body, LEFT);
        assert_eq!(r.latched_tile(), Some(&tid("a")));

        let cancel = r.take_over();
        assert_eq!(cancel, Some(InjectAction::Cancel(tid("a"))));

        // Still pressed, still over the same window: the WM keeps it.
        let out = r.route(&body, LEFT);
        assert_eq!(out.route, Route::Wm);
        assert!(out.actions.is_empty(), "no re-entry into the client: {:?}", out.actions);
        assert!(!out.raise);

        // A second take_over during the same press is a no-op, which is what
        // makes a client spamming StartMove harmless.
        assert_eq!(r.take_over(), None);

        // Release, and the world returns to normal. The release sample is the
        // first one classified by position again, so it is where the client
        // gets its stream back (an `Add`, because `take_over` closed the old
        // one) -- and the next press latches to the client afresh.
        let release = r.route(&body, 0);
        assert_eq!(release.route, Route::Child(tid("a")));
        assert_eq!(release.actions, vec![InjectAction::Add(tid("a"))]);
        let out = r.route(&body, LEFT);
        assert_eq!(out.route, Route::Child(tid("a")));
        assert_eq!(out.actions, vec![InjectAction::Change(tid("a"))]);
    }

    /// `latched_tile` is C6a's whole access control, so its three answers are
    /// pinned directly: no press, a press on chrome, a press on a window.
    #[test]
    fn latched_tile_reports_only_a_live_press_on_a_child() {
        let mut r = Router::new();
        assert_eq!(r.latched_tile(), None);

        // A press on WM chrome latches, but not to any child.
        r.route(&HoverTarget::Title(tid("a")), LEFT);
        assert!(r.is_latched());
        assert_eq!(r.latched_tile(), None);
        r.route(&HoverTarget::Title(tid("a")), 0);

        // A press on a body names that body, and keeps naming it after the
        // pointer leaves -- which is the case a headerbar drag runs in.
        r.route(&HoverTarget::Body(tid("b")), LEFT);
        assert_eq!(r.latched_tile(), Some(&tid("b")));
        r.route(&HoverTarget::Desktop, LEFT);
        assert_eq!(r.latched_tile(), Some(&tid("b")));
        r.route(&HoverTarget::Desktop, 0);
        assert_eq!(r.latched_tile(), None);
    }

    /// A cancelled stream must not also be removed. `Remove` means the pointer
    /// left normally, which a client may treat as a completed click; `Cancel`
    /// means the interaction is void. Emitting both would hand a CSD app a
    /// phantom click on whatever its headerbar button happened to be.
    #[test]
    fn take_over_does_not_also_remove() {
        let mut r = Router::new();
        r.route(&HoverTarget::Body(tid("a")), LEFT);
        assert_eq!(r.take_over(), Some(InjectAction::Cancel(tid("a"))));
        let out = r.route(&HoverTarget::Body(tid("a")), LEFT);
        assert!(
            !out.actions.iter().any(|a| matches!(a, InjectAction::Remove(_))),
            "{:?}",
            out.actions
        );
    }
}
