// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The `camellia.window` server side (ROADMAP E0): the request pumps that
//! turn FIDL calls into [`MessageInternal`]s, and [`Observers`] — the parked
//! hanging-get responders the window manager wakes when its state changes.
//!
//! Two protocols land here, split by client class so that `.cml` routing is
//! the privilege boundary:
//!
//! - `WindowManager` — observe and control *every* window. Routed to shell
//!   components only; `#elements` is never offered it, so an application
//!   cannot enumerate or move other people's windows even in principle.
//! - `WindowSelf` — an application's requests about its *own* windows,
//!   scoped by the koid of that window's `ViewRef`.
//!
//! Each connection gets a `ConnectionId`, because hanging-get state ("what
//! did *this* client last see?") is per-connection. The id is minted when the
//! stream is accepted and retired by a `WindowObserverDisconnected` message
//! when it ends, so a client that hangs up leaves nothing behind.

use fidl_camellia_window as fwin;
use futures::TryStreamExt;
use futures::channel::mpsc::UnboundedSender;
use log::{error, warn};
use std::cell::Cell;
use std::collections::HashMap;

use crate::MessageInternal;
use crate::snapshot::{DesktopRow, LayoutRow, WindowRow, WorkspacesRow};
use camellia_hanging_get::{HangingGet, WatchOutcome};

/// Identifies one client connection, so per-connection hanging-get state can
/// be kept and torn down.
pub type ConnectionId = u64;

thread_local! {
    static NEXT_CONNECTION_ID: Cell<ConnectionId> = const { Cell::new(1) };
}

fn next_connection_id() -> ConnectionId {
    NEXT_CONNECTION_ID.with(|c| {
        let id = c.get();
        c.set(id + 1);
        id
    })
}

/// Every parked `Watch*` responder, keyed by connection.
///
/// The window manager asks this whether anyone is listening before it builds
/// a snapshot at all, so an idle system with no shell client connected pays
/// nothing for E0 beyond one `is_empty` check per message.
#[derive(Default)]
pub struct Observers {
    windows:
        HashMap<ConnectionId, HangingGet<Vec<WindowRow>, fwin::WindowManagerWatchWindowsResponder>>,
    workspaces: HashMap<
        ConnectionId,
        HangingGet<WorkspacesRow, fwin::WindowManagerWatchWorkspacesResponder>,
    >,
    /// A12: keyboard-layout watchers (the panel's indicator).
    layout: HashMap<ConnectionId, HangingGet<LayoutRow, fwin::WindowManagerWatchLayoutResponder>>,
    /// F10: tiling and keep-the-screen-on watchers (the display applet).
    desktop: HashMap<ConnectionId, HangingGet<DesktopRow, fwin::DesktopControlWatchResponder>>,
    /// Focus watchers, keyed by connection; the value carries the koid the
    /// client asked about so a change can be evaluated per window.
    focus: HashMap<ConnectionId, (u64, HangingGet<bool, fwin::WindowSelfWatchFocusedResponder>)>,
    /// C6c: window-state watchers, keyed the same way as focus. An application
    /// cannot draw a maximize/restore affordance without this: `RequestState`
    /// is advisory, and the window manager changes state on its own.
    state: HashMap<
        ConnectionId,
        (u64, HangingGet<fwin::WindowState, fwin::WindowSelfWatchStateResponder>),
    >,
    /// G1: UI-scale watchers, keyed the same way. The scale is fixed for a
    /// session (design D4), so these answer once and then park for the life of
    /// the connection -- which is the honest shape for a value that *could*
    /// change later, and costs one channel per client either way.
    scale: HashMap<ConnectionId, (u64, HangingGet<f32, fwin::WindowSelfWatchScaleResponder>)>,
    /// E4: `WatchShellVisible` watchers, keyed the same way.
    shell_visible:
        HashMap<ConnectionId, (u64, HangingGet<bool, fwin::WindowSelfWatchShellVisibleResponder>)>,
    /// A8 phase 2b: close-request watchers, keyed the same way.
    ///
    /// Unlike every other watcher here this one is **write-only from the window
    /// manager's side**: there is no value to report until a close is wanted,
    /// so the first call parks rather than answering immediately. Holding a
    /// responder here *is* the client's opt-in -- `close_watchers_for` asks
    /// exactly that question, and a window with no entry closes unconditionally
    /// as it always has.
    close: HashMap<ConnectionId, (u64, Option<fwin::WindowSelfWatchCloseRequestedResponder>)>,
    /// B36: `FocusObserver` watchers (the clipboard): the keyboard owner's
    /// koid, 0 for nobody.
    keyboard_owner:
        HashMap<ConnectionId, HangingGet<u64, fwin::FocusObserverWatchFocusedResponder>>,
}

impl Observers {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether any client is watching anything (windows, workspaces, focus).
    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
            && self.workspaces.is_empty()
            && self.layout.is_empty()
            && self.desktop.is_empty()
            && self.focus.is_empty()
            && self.state.is_empty()
            && self.scale.is_empty()
            && self.close.is_empty()
            && self.keyboard_owner.is_empty()
    }

    /// A8 phase 2b: park a close-request watcher. Replacing an outstanding
    /// responder on the same connection would break the hanging-get contract,
    /// so the second call closes the channel by dropping the first.
    pub fn watch_close(
        &mut self,
        conn: ConnectionId,
        koid: u64,
        responder: fwin::WindowSelfWatchCloseRequestedResponder,
    ) {
        self.close.insert(conn, (koid, Some(responder)));
    }

    /// Is anyone watching closes for this window? This is the opt-in test.
    pub fn watches_close(&self, koid: u64) -> bool {
        self.close.values().any(|(k, r)| *k == koid && r.is_some())
    }

    /// Fire every parked close request for this window, returning how many
    /// clients were actually told.
    pub fn notify_close(&mut self, koid: u64) -> usize {
        let mut told = 0;
        for (k, slot) in self.close.values_mut() {
            if *k != koid {
                continue;
            }
            if let Some(responder) = slot.take() {
                if responder.send().is_ok() {
                    told += 1;
                }
            }
        }
        told
    }

    /// Whether a windows snapshot needs building this round.
    pub fn watches_windows(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn watches_workspaces(&self) -> bool {
        !self.workspaces.is_empty()
    }

    /// Forget everything a departing connection owned.
    pub fn disconnect(&mut self, conn: ConnectionId) {
        self.windows.remove(&conn);
        self.workspaces.remove(&conn);
        self.layout.remove(&conn);
        self.desktop.remove(&conn);
        self.focus.remove(&conn);
        self.state.remove(&conn);
        self.scale.remove(&conn);
        self.shell_visible.remove(&conn);
        self.close.remove(&conn);
        self.keyboard_owner.remove(&conn);
    }

    /// B36: park or answer a `FocusObserver.WatchFocused`. Same contract as
    /// `watch_focused`, including the double-call penalty.
    pub fn watch_keyboard_owner(
        &mut self,
        conn: ConnectionId,
        responder: fwin::FocusObserverWatchFocusedResponder,
        current: u64,
    ) {
        let slot = self.keyboard_owner.entry(conn).or_default();
        match slot.watch(responder, &current) {
            WatchOutcome::Respond(responder, koid) => send_keyboard_owner(responder, koid),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("FocusObserver.WatchFocused called twice concurrently; closing it");
                drop(responder);
                self.keyboard_owner.remove(&conn);
            }
        }
    }

    /// B36: the keyboard owner may have changed.
    pub fn publish_keyboard_owner(&mut self, current: u64) {
        for slot in self.keyboard_owner.values_mut() {
            if let Some((responder, koid)) = slot.on_change(&current) {
                send_keyboard_owner(responder, koid);
            }
        }
    }

    pub fn watch_windows(
        &mut self,
        conn: ConnectionId,
        responder: fwin::WindowManagerWatchWindowsResponder,
        current: &Vec<WindowRow>,
    ) {
        let slot = self.windows.entry(conn).or_insert_with(HangingGet::new);
        match slot.watch(responder, current) {
            WatchOutcome::Respond(responder, value) => send_windows(responder, &value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchWindows called twice concurrently on one connection; closing it");
                // Dropping the responder without replying closes the channel,
                // which is the documented penalty for the violation.
                drop(responder);
                self.windows.remove(&conn);
            }
        }
    }

    pub fn publish_windows(&mut self, current: &Vec<WindowRow>) {
        for slot in self.windows.values_mut() {
            if let Some((responder, value)) = slot.on_change(current) {
                send_windows(responder, &value);
            }
        }
    }

    pub fn watch_workspaces(
        &mut self,
        conn: ConnectionId,
        responder: fwin::WindowManagerWatchWorkspacesResponder,
        current: &WorkspacesRow,
    ) {
        let slot = self.workspaces.entry(conn).or_insert_with(HangingGet::new);
        match slot.watch(responder, current) {
            WatchOutcome::Respond(responder, value) => send_workspaces(responder, &value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchWorkspaces called twice concurrently on one connection; closing it");
                drop(responder);
                self.workspaces.remove(&conn);
            }
        }
    }

    pub fn publish_workspaces(&mut self, current: &WorkspacesRow) {
        for slot in self.workspaces.values_mut() {
            if let Some((responder, value)) = slot.on_change(current) {
                send_workspaces(responder, &value);
            }
        }
    }

    /// F10: park or answer a desktop watcher, `watch_workspaces`'s shape.
    pub fn watch_desktop(
        &mut self,
        conn: ConnectionId,
        responder: fwin::DesktopControlWatchResponder,
        current: &DesktopRow,
    ) {
        let slot = self.desktop.entry(conn).or_insert_with(HangingGet::new);
        match slot.watch(responder, current) {
            WatchOutcome::Respond(responder, value) => send_desktop(responder, &value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("DesktopControl.Watch called twice concurrently; closing it");
                drop(responder);
                self.desktop.remove(&conn);
            }
        }
    }

    pub fn publish_desktop(&mut self, current: &DesktopRow) {
        for slot in self.desktop.values_mut() {
            if let Some((responder, value)) = slot.on_change(current) {
                send_desktop(responder, &value);
            }
        }
    }

    /// A12: park or answer a layout watcher, `watch_workspaces`'s shape.
    pub fn watch_layout(
        &mut self,
        conn: ConnectionId,
        responder: fwin::WindowManagerWatchLayoutResponder,
        current: &LayoutRow,
    ) {
        let slot = self.layout.entry(conn).or_insert_with(HangingGet::new);
        match slot.watch(responder, current) {
            WatchOutcome::Respond(responder, value) => send_layout(responder, &value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchLayout called twice concurrently on one connection; closing it");
                drop(responder);
                self.layout.remove(&conn);
            }
        }
    }

    pub fn publish_layout(&mut self, current: &LayoutRow) {
        for slot in self.layout.values_mut() {
            if let Some((responder, value)) = slot.on_change(current) {
                send_layout(responder, &value);
            }
        }
    }

    pub fn watch_focused(
        &mut self,
        conn: ConnectionId,
        koid: u64,
        responder: fwin::WindowSelfWatchFocusedResponder,
        current: bool,
    ) {
        let (_, slot) = self.focus.entry(conn).or_insert_with(|| (koid, HangingGet::new()));
        match slot.watch(responder, &current) {
            WatchOutcome::Respond(responder, value) => send_focused(responder, value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchFocused called twice concurrently on one connection; closing it");
                drop(responder);
                self.focus.remove(&conn);
            }
        }
    }

    /// C6c: park or answer a `WatchState`. Same contract as `watch_focused`,
    /// including the double-call penalty.
    pub fn watch_state(
        &mut self,
        conn: ConnectionId,
        koid: u64,
        responder: fwin::WindowSelfWatchStateResponder,
        current: fwin::WindowState,
    ) {
        let (_, slot) = self.state.entry(conn).or_insert_with(|| (koid, HangingGet::new()));
        match slot.watch(responder, &current) {
            WatchOutcome::Respond(responder, value) => send_state(responder, value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchState called twice concurrently on one connection; closing it");
                drop(responder);
                self.state.remove(&conn);
            }
        }
    }

    /// G1: park or answer a `WatchScale`. Same contract as `watch_focused`,
    /// including the double-call penalty.
    pub fn watch_scale(
        &mut self,
        conn: ConnectionId,
        koid: u64,
        responder: fwin::WindowSelfWatchScaleResponder,
        current: f32,
    ) {
        let (_, slot) = self.scale.entry(conn).or_insert_with(|| (koid, HangingGet::new()));
        match slot.watch(responder, &current) {
            WatchOutcome::Respond(responder, value) => send_scale(responder, value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchScale called twice concurrently on one connection; closing it");
                drop(responder);
                self.scale.remove(&conn);
            }
        }
    }

    /// E4: park or answer a `WatchShellVisible`, `watch_scale`'s contract.
    pub fn watch_shell_visible(
        &mut self,
        conn: ConnectionId,
        koid: u64,
        responder: fwin::WindowSelfWatchShellVisibleResponder,
        current: bool,
    ) {
        let (_, slot) = self.shell_visible.entry(conn).or_insert_with(|| (koid, HangingGet::new()));
        match slot.watch(responder, &current) {
            WatchOutcome::Respond(responder, value) => send_shell_visible(responder, value),
            WatchOutcome::Parked => {}
            WatchOutcome::AlreadyPending(responder) => {
                warn!("WatchShellVisible called twice concurrently on one connection; closing it");
                drop(responder);
                self.shell_visible.remove(&conn);
            }
        }
    }

    /// E4: wake shell-visibility watchers; `visible_of` answers per koid.
    pub fn publish_shell_visible(&mut self, visible_of: impl Fn(u64) -> Option<bool>) {
        for (koid, slot) in self.shell_visible.values_mut() {
            let Some(current) = visible_of(*koid) else { continue };
            if let Some((responder, value)) = slot.on_change(&current) {
                send_shell_visible(responder, value);
            }
        }
    }

    /// Whether any client is watching window state, so the caller can skip
    /// asking the model for it.
    pub fn watches_state(&self) -> bool {
        !self.state.is_empty()
    }

    /// C6c: wake state watchers. `state_of` answers for one koid — `None` for a
    /// koid that no longer names a live window, whose watcher is left parked
    /// rather than told something false. (The channel closes when the client
    /// goes away, which is the only reason its window can vanish.)
    pub fn publish_state(&mut self, state_of: impl Fn(u64) -> Option<fwin::WindowState>) {
        for (koid, slot) in self.state.values_mut() {
            let Some(current) = state_of(*koid) else { continue };
            if let Some((responder, value)) = slot.on_change(&current) {
                send_state(responder, value);
            }
        }
    }

    /// Wake focus watchers. `focused_koid` is the koid of the window that
    /// currently holds focus, if any.
    pub fn publish_focus(&mut self, focused_koid: Option<u64>) {
        for (koid, slot) in self.focus.values_mut() {
            let current = Some(*koid) == focused_koid;
            if let Some((responder, value)) = slot.on_change(&current) {
                send_focused(responder, value);
            }
        }
    }
}

fn send_keyboard_owner(responder: fwin::FocusObserverWatchFocusedResponder, koid: u64) {
    if let Err(e) = responder.send(koid) {
        warn!("FocusObserver response failed: {e:?}");
    }
}

fn send_windows(responder: fwin::WindowManagerWatchWindowsResponder, rows: &[WindowRow]) {
    let windows: Vec<fwin::WindowInfo> = rows.iter().map(to_window_info).collect();
    if let Err(e) = responder.send(&windows) {
        warn!("WatchWindows response failed: {e:?}");
    }
}

fn send_workspaces(responder: fwin::WindowManagerWatchWorkspacesResponder, row: &WorkspacesRow) {
    let info = fwin::WorkspacesInfo {
        count: Some(row.count),
        active: Some(row.active),
        occupancy: Some(row.occupancy.clone()),
        ..Default::default()
    };
    if let Err(e) = responder.send(&info) {
        warn!("WatchWorkspaces response failed: {e:?}");
    }
}

fn send_desktop(responder: fwin::DesktopControlWatchResponder, row: &DesktopRow) {
    if let Err(e) = responder.send(row.tiling, row.keep_screen_on) {
        warn!("DesktopControl.Watch response failed: {e:?}");
    }
}

fn send_layout(responder: fwin::WindowManagerWatchLayoutResponder, row: &LayoutRow) {
    let info = fwin::LayoutInfo {
        active_name: Some(row.active_name.clone()),
        active_label: Some(row.active_label.clone()),
        order: Some(row.order.clone()),
        ..Default::default()
    };
    if let Err(e) = responder.send(&info) {
        warn!("WatchLayout response failed: {e:?}");
    }
}

fn send_state(responder: fwin::WindowSelfWatchStateResponder, state: fwin::WindowState) {
    if let Err(e) = responder.send(state) {
        warn!("WatchState response failed: {e:?}");
    }
}

fn send_shell_visible(responder: fwin::WindowSelfWatchShellVisibleResponder, visible: bool) {
    if let Err(e) = responder.send(visible) {
        warn!("WatchShellVisible response failed: {e:?}");
    }
}

fn send_scale(responder: fwin::WindowSelfWatchScaleResponder, scale: f32) {
    if let Err(e) = responder.send(scale) {
        warn!("WatchScale response failed: {e:?}");
    }
}

fn send_focused(responder: fwin::WindowSelfWatchFocusedResponder, focused: bool) {
    if let Err(e) = responder.send(focused) {
        warn!("WatchFocused response failed: {e:?}");
    }
}

/// Convert a snapshot row to the wire table. Decorations are reported as
/// server-side for every window: Camellia draws all chrome today, and C6
/// (CSD detection) is what will make this vary.
pub(crate) fn to_window_info(row: &WindowRow) -> fwin::WindowInfo {
    fwin::WindowInfo {
        id: Some(row.id),
        title: Some(row.title.clone()),
        app_id: Some(row.app_id.clone()),
        state: Some(window_state_to_fidl(row.state)),
        workspace: Some(row.workspace),
        focused: Some(row.focused),
        decorations: Some(fwin::Decorations::Ssd),
        attention: Some(row.attention),
        transient_for: row.transient_for,
        ..Default::default()
    }
}

/// G4b: `camellia.window.Cursor` in the WM's pure form. The wire enum is
/// Wayland's numbering; an unknown shape (a newer client) is the arrow.
pub(crate) fn app_cursor(c: fwin::Cursor) -> crate::render::hover::AppCursor {
    use crate::render::hover::{AppCursor, CursorShape as S};
    match c {
        fwin::Cursor::Hidden(_) => AppCursor::Hidden,
        fwin::Cursor::Shape(shape) => AppCursor::Shape(cursor_shape_from_fidl(shape)),
        _ => AppCursor::Shape(S::Default),
    }
}

pub(crate) fn cursor_shape_from_fidl(
    shape: fwin::CursorShape,
) -> crate::render::hover::CursorShape {
    use crate::render::hover::CursorShape as S;
    use fwin::CursorShape as F;
    match shape {
        F::Default => S::Default,
        F::ContextMenu => S::ContextMenu,
        F::Help => S::Help,
        F::Pointer => S::Pointer,
        F::Progress => S::Progress,
        F::Wait => S::Wait,
        F::Cell => S::Cell,
        F::Crosshair => S::Crosshair,
        F::Text => S::Text,
        F::VerticalText => S::VerticalText,
        F::Alias => S::Alias,
        F::Copy => S::Copy,
        F::Move => S::Move,
        F::NoDrop => S::NoDrop,
        F::NotAllowed => S::NotAllowed,
        F::Grab => S::Grab,
        F::Grabbing => S::Grabbing,
        F::EResize => S::EResize,
        F::NResize => S::NResize,
        F::NeResize => S::NeResize,
        F::NwResize => S::NwResize,
        F::SResize => S::SResize,
        F::SeResize => S::SeResize,
        F::SwResize => S::SwResize,
        F::WResize => S::WResize,
        F::EwResize => S::EwResize,
        F::NsResize => S::NsResize,
        F::NeswResize => S::NeswResize,
        F::NwseResize => S::NwseResize,
        F::ColResize => S::ColResize,
        F::RowResize => S::RowResize,
        F::AllScroll => S::AllScroll,
        F::ZoomIn => S::ZoomIn,
        F::ZoomOut => S::ZoomOut,
        F::DndAsk => S::DndAsk,
        F::AllResize => S::AllResize,
        _ => S::Default,
    }
}

pub fn window_state_to_fidl(state: crate::layout::WindowState) -> fwin::WindowState {
    use crate::layout::WindowState as W;
    match state {
        W::Normal => fwin::WindowState::Normal,
        W::Minimized => fwin::WindowState::Minimized,
        W::Maximized => fwin::WindowState::Maximized,
        W::Fullscreen => fwin::WindowState::Fullscreen,
        W::Snapped(..) => fwin::WindowState::Snapped,
    }
}

/// Serve one `WindowManager` connection (privileged: shell components only).
pub fn run_window_manager_service(
    mut request_stream: fwin::WindowManagerRequestStream,
    internal_sender: UnboundedSender<MessageInternal>,
) {
    let conn = next_connection_id();
    crate::scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            let message = match request {
                fwin::WindowManagerRequest::WatchWindows { responder } => {
                    MessageInternal::WindowWatchWindows { conn, responder }
                }
                fwin::WindowManagerRequest::WatchWorkspaces { responder } => {
                    MessageInternal::WindowWatchWorkspaces { conn, responder }
                }
                fwin::WindowManagerRequest::Activate { id, responder } => {
                    MessageInternal::WindowActivate { id, responder }
                }
                fwin::WindowManagerRequest::Close { id, responder } => {
                    MessageInternal::WindowClose { id, responder }
                }
                fwin::WindowManagerRequest::CloseApps { responder } => {
                    MessageInternal::WindowCloseApps { responder }
                }
                fwin::WindowManagerRequest::Minimize { id, responder } => {
                    MessageInternal::WindowMinimize { id, responder }
                }
                fwin::WindowManagerRequest::SwitchWorkspace { index, responder } => {
                    MessageInternal::WindowSwitchWorkspace { index, responder }
                }
                fwin::WindowManagerRequest::SetShellSurfaceVisible { name, visible, responder } => {
                    // Answered here: the verb is fire-and-forget on the wire,
                    // the effect is a frame the caller cannot wait for anyway.
                    let _ = responder.send();
                    MessageInternal::ShellSetVisible { name, visible: Some(visible) }
                }
                fwin::WindowManagerRequest::ToggleShellSurface { name, responder } => {
                    let _ = responder.send();
                    MessageInternal::ShellSetVisible { name, visible: None }
                }
                // SEC2b: both views by `ViewRef`, the koids those handles'.
                fwin::WindowManagerRequest::RegisterHostedSurface { view_ref, host, rect, installed, responder } => {
                    let (Some(view_ref_koid), Some(host_view_ref_koid)) =
                        (view_ref_koid(&view_ref), view_ref_koid(&host))
                    else {
                        warn!("SEC2b: RegisterHostedSurface with a handle that is not a ViewRef; closing");
                        break;
                    };
                    MessageInternal::WindowRegisterHostedSurface {
                        view_ref_koid,
                        host_view_ref_koid,
                        rect,
                        installed,
                        responder,
                    }
                }
                fwin::WindowManagerRequest::UnregisterHostedSurface { view_ref, responder } => {
                    let Some(view_ref_koid) = view_ref_koid(&view_ref) else {
                        warn!("SEC2b: UnregisterHostedSurface with a handle that is not a ViewRef; closing");
                        break;
                    };
                    MessageInternal::WindowUnregisterHostedSurface { view_ref_koid, responder }
                }
                fwin::WindowManagerRequest::OpenSettings { responder } => {
                    MessageInternal::WindowOpenSettings { responder }
                }
                fwin::WindowManagerRequest::OpenStore { responder } => {
                    MessageInternal::WindowOpenStore { responder }
                }
                fwin::WindowManagerRequest::OpenAbout { responder } => {
                    MessageInternal::WindowOpenAbout { responder }
                }
                fwin::WindowManagerRequest::OpenMonitor { responder } => {
                    MessageInternal::WindowOpenMonitor { responder: Some(responder) }
                }
                fwin::WindowManagerRequest::WatchLayout { responder } => {
                    MessageInternal::WindowWatchLayout { conn, responder }
                }
                fwin::WindowManagerRequest::SetLayout { name, responder } => {
                    MessageInternal::WindowSetLayout { name, responder }
                }
            };
            if let Err(e) = internal_sender.unbounded_send(message) {
                error!("Failed to forward camellia.window/WindowManager request: {e:?}");
                break;
            }
        }
        let _ = internal_sender
            .unbounded_send(MessageInternal::WindowObserverDisconnected { conn });
    });
}

/// B36: serve one `FocusObserver` connection (routed to the clipboard only).
pub fn run_focus_observer_service(
    mut request_stream: fwin::FocusObserverRequestStream,
    internal_sender: UnboundedSender<MessageInternal>,
) {
    let conn = next_connection_id();
    crate::scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            let message = match request {
                fwin::FocusObserverRequest::WatchFocused { responder } => {
                    MessageInternal::FocusObserverWatch { conn, responder }
                }
                // S6d: a data drop's reader, for the clipboard's drag slot.
                fwin::FocusObserverRequest::WatchDrop { responder } => {
                    MessageInternal::FocusObserverWatchDrop { responder }
                }
            };
            if let Err(e) = internal_sender.unbounded_send(message) {
                error!("Failed to forward camellia.window/FocusObserver request: {e:?}");
                break;
            }
        }
        let _ =
            internal_sender.unbounded_send(MessageInternal::WindowObserverDisconnected { conn });
    });
}

/// Serve one `AppActivator` connection (P1a step 2; routed to the app host
/// only).
pub fn run_app_activator_service(
    mut request_stream: fwin::AppActivatorRequestStream,
    internal_sender: UnboundedSender<MessageInternal>,
) {
    crate::scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            let message = match request {
                fwin::AppActivatorRequest::ActivateApp { app_id, instance, responder } => {
                    MessageInternal::AppActivate { app_id, instance, responder }
                }
                fwin::AppActivatorRequest::CloseApp { app_id, responder } => {
                    MessageInternal::AppClose { app_id, responder }
                }
            };
            if let Err(e) = internal_sender.unbounded_send(message) {
                error!("Failed to forward camellia.window/AppActivator request: {e:?}");
                break;
            }
        }
    });
}

/// F10: serve one `DesktopControl` connection (the display applet's).
pub fn run_desktop_control_service(
    mut request_stream: fwin::DesktopControlRequestStream,
    internal_sender: UnboundedSender<MessageInternal>,
) {
    let conn = next_connection_id();
    crate::scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            let message = match request {
                fwin::DesktopControlRequest::Watch { responder } => {
                    MessageInternal::DesktopWatch { conn, responder }
                }
                fwin::DesktopControlRequest::SetTiling { on, responder } => {
                    let _ = responder.send();
                    MessageInternal::DesktopSetTiling { on }
                }
                fwin::DesktopControlRequest::SetKeepScreenOn { on, responder } => {
                    let _ = responder.send();
                    MessageInternal::DesktopSetKeepScreenOn { conn, on }
                }
            };
            if let Err(e) = internal_sender.unbounded_send(message) {
                error!("Failed to forward camellia.window/DesktopControl request: {e:?}");
                break;
            }
        }
        let _ =
            internal_sender.unbounded_send(MessageInternal::WindowObserverDisconnected { conn });
    });
}

/// SEC2: the koid of the view a `ViewRef` is for -- the handle's own koid,
/// if it is an event pair (what a `ViewRef` is). A caller can send only
/// handles it holds, so this names only views it was given.
pub(crate) fn view_ref_koid(view_ref: &fidl_fuchsia_ui_views::ViewRef) -> Option<u64> {
    let info = view_ref.reference.basic_info().ok()?;
    (info.object_type == zx::ObjectType::EVENTPAIR).then(|| info.koid.raw_koid())
}

/// E6: the FIDL request as the window manager's own type (logical pixels
/// still). `Err` for an enum value this window manager does not know.
fn shell_request(p: fwin::ShellProperties) -> Result<crate::layout::shell::PropertyRequest, ()> {
    use crate::layout::shell::{Anchor, KeyboardMode, PointerMode};
    use crate::layout::stacking::Layer;
    let anchor = p
        .anchor
        .map(|a| match a {
            fwin::ShellAnchor::Top => Ok(Anchor::Top),
            fwin::ShellAnchor::Bottom => Ok(Anchor::Bottom),
            fwin::ShellAnchor::Left => Ok(Anchor::Left),
            fwin::ShellAnchor::Right => Ok(Anchor::Right),
            fwin::ShellAnchor::Fill => Ok(Anchor::Fill),
            fwin::ShellAnchor::Center => Ok(Anchor::Center),
            _ => Err(()),
        })
        .transpose()?;
    let layer = p
        .layer
        .map(|l| match l {
            fwin::ShellLayer::Background => Ok(Layer::Background),
            fwin::ShellLayer::Bottom => Ok(Layer::Bottom),
            fwin::ShellLayer::Top => Ok(Layer::Top),
            fwin::ShellLayer::Overlay => Ok(Layer::Overlay),
            _ => Err(()),
        })
        .transpose()?;
    let keyboard = p
        .keyboard
        .map(|k| match k {
            fwin::ShellKeyboard::None => Ok(KeyboardMode::None),
            fwin::ShellKeyboard::OnDemand => Ok(KeyboardMode::OnDemand),
            fwin::ShellKeyboard::Exclusive => Ok(KeyboardMode::Exclusive),
            _ => Err(()),
        })
        .transpose()?;
    let pointer = p
        .pointer
        .map(|k| match k {
            fwin::ShellPointer::Normal => Ok(PointerMode::Normal),
            fwin::ShellPointer::None => Ok(PointerMode::None),
            _ => Err(()),
        })
        .transpose()?;
    Ok(crate::layout::shell::PropertyRequest {
        anchor,
        layer,
        margin: p.margin,
        exclusive_zone: p.exclusive_zone,
        keyboard,
        pointer,
        visible: p.visible,
    })
}

/// Serve one `WindowSelf` connection (unprivileged: any application).
///
/// Uses a bounded `client_sender` so a spamming client hits backpressure on
/// its own FIDL channel instead of flooding the WM's internal queue.
pub fn run_window_self_service(
    mut request_stream: fwin::WindowSelfRequestStream,
    mut client_sender: futures::channel::mpsc::Sender<MessageInternal>,
) {
    use futures::SinkExt;
    let conn = next_connection_id();
    // SEC2: a request names its view by the `ViewRef` it carries; the koid
    // the window manager acts on is that handle's. A handle that is not an
    // event pair (what a `ViewRef` is) ends the connection.
    macro_rules! koid {
        ($view_ref:expr) => {
            match view_ref_koid(&$view_ref) {
                Some(koid) => koid,
                None => {
                    warn!("SEC2: a WindowSelf request named a view with a handle that is not a ViewRef; closing");
                    break;
                }
            }
        };
    }
    crate::scope::services().spawn_local(async move {
        while let Ok(Some(request)) = request_stream.try_next().await {
            let message = match request {
                fwin::WindowSelfRequest::ActivateSelf { view_ref, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowActivateSelf { view_ref_koid }
                }
                fwin::WindowSelfRequest::RequestState { view_ref, state, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowRequestState { view_ref_koid, state }
                }
                fwin::WindowSelfRequest::SetTitle { view_ref, title, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowSetTitle { view_ref_koid, title }
                }
                fwin::WindowSelfRequest::NewWindow { view_ref, place, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowNewWindow { view_ref_koid, place }
                }
                fwin::WindowSelfRequest::SetCursor { view_ref, cursor, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowSetCursor { view_ref_koid, cursor: app_cursor(cursor) }
                }
                fwin::WindowSelfRequest::SetShellSize { view_ref, size, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::ShellSetSize {
                        view_ref_koid,
                        size: crate::layout::shell::ShellSize {
                            width: size.width,
                            height: size.height,
                        },
                    }
                }
                fwin::WindowSelfRequest::SetDecorations { view_ref, decorations, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowSetDecorations {
                        view_ref_koid,
                        // C6: the FIDL enum is the wire form; the WM's own is
                        // the pure one every predicate is written against, and
                        // the mapping happens here, once.
                        decorations: match decorations {
                            fwin::DecorationMode::ClientSide => {
                                crate::render::decorations::DecorationMode::Csd
                            }
                            fwin::DecorationMode::ServerSide => {
                                crate::render::decorations::DecorationMode::Ssd
                            }
                        },
                    }
                }
                fwin::WindowSelfRequest::StartMove { view_ref, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowStartMove { view_ref_koid }
                }
                fwin::WindowSelfRequest::StartDrag { payload, responder } => {
                    MessageInternal::WindowStartDrag { payload, responder }
                }
                fwin::WindowSelfRequest::RegisterDragTarget { view_ref, target, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowRegisterDragTarget { view_ref_koid, target }
                }
                fwin::WindowSelfRequest::StartResize { view_ref, edge, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowStartResize {
                        view_ref_koid,
                        // C6a: as with `SetDecorations`, the FIDL enum is the
                        // wire form and `grabs::ResizeEdge` is the pure one
                        // every grab is written against. The mapping happens
                        // here, once.
                        edge: match edge {
                            fwin::ResizeEdge::Left => crate::grabs::ResizeEdge::Left,
                            fwin::ResizeEdge::Right => crate::grabs::ResizeEdge::Right,
                            fwin::ResizeEdge::Top => crate::grabs::ResizeEdge::Top,
                            fwin::ResizeEdge::Bottom => crate::grabs::ResizeEdge::Bottom,
                            fwin::ResizeEdge::TopLeft => crate::grabs::ResizeEdge::TopLeft,
                            fwin::ResizeEdge::TopRight => crate::grabs::ResizeEdge::TopRight,
                            fwin::ResizeEdge::BottomLeft => crate::grabs::ResizeEdge::BottomLeft,
                            fwin::ResizeEdge::BottomRight => crate::grabs::ResizeEdge::BottomRight,
                        },
                    }
                }
                fwin::WindowSelfRequest::WatchFocused { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowWatchFocused { conn, view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::WatchState { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowWatchState { conn, view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::WatchShellVisible { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowWatchShellVisible { conn, view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::WatchScale { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowWatchScale { conn, view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::WatchCloseRequested { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowWatchCloseRequested { conn, view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::CancelClose { view_ref, .. } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowCancelClose { view_ref_koid }
                }
                fwin::WindowSelfRequest::WatchPing { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowWatchPing { conn, view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::DismissSelf { view_ref, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    MessageInternal::WindowDismissSelf { view_ref_koid, responder }
                }
                fwin::WindowSelfRequest::CreateToplevel { parent, annotations, responder } => {
                    let parent_view_ref_koid = koid!(parent);
                    MessageInternal::WindowCreateToplevel {
                        parent_view_ref_koid,
                        annotations,
                        responder,
                    }
                }
                fwin::WindowSelfRequest::CreateTransient { parent, annotations, responder } => {
                    MessageInternal::WindowCreateTransient { parent, annotations, responder }
                }
                fwin::WindowSelfRequest::SetShellProperties { view_ref, properties, responder } => {
                    let view_ref_koid = koid!(view_ref);
                    match shell_request(properties) {
                        Ok(request) => MessageInternal::ShellSetProperties {
                            view_ref_koid,
                            request,
                            responder,
                        },
                        Err(()) => {
                            // A value this window manager does not know (a
                            // newer client): refused, nothing changes.
                            let _ = responder.send(Err(fwin::ShellPropertiesError::Invalid));
                            continue;
                        }
                    }
                }
                fwin::WindowSelfRequest::CreatePopup { parent, positioner, popup, responder } => {
                    let parent_view_ref_koid = koid!(parent);
                    MessageInternal::WindowCreatePopup {
                        parent_view_ref_koid,
                        positioner,
                        popup,
                        responder,
                    }
                }
            };
            if let Err(e) = client_sender.send(message).await {
                error!("Failed to forward camellia.window/WindowSelf request: {e:?}");
                break;
            }
        }
        let _ = client_sender.send(MessageInternal::WindowObserverDisconnected { conn }).await;
    });
}

// --- tests -------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{WindowRow, WorkspacesRow};
    use fidl::endpoints::create_proxy_and_stream;
    use futures::StreamExt;
    use futures::channel::mpsc;

    /// SEC2: a `ViewRef` for a call, and its koid (what the window manager
    /// keys a window by). The control end is dropped; the koid stands.
    fn view() -> (fidl_fuchsia_ui_views::ViewRef, u64) {
        let pair = fuchsia_scenic::ViewRefPair::new().unwrap();
        let koid = view_ref_koid(&pair.view_ref).unwrap();
        (pair.view_ref, koid)
    }

    fn dup(view_ref: &fidl_fuchsia_ui_views::ViewRef) -> fidl_fuchsia_ui_views::ViewRef {
        fuchsia_scenic::duplicate_view_ref(view_ref).unwrap()
    }

    fn row(id: u64, focused: bool) -> WindowRow {
        WindowRow {
            id,
            title: format!("w{id}"),
            app_id: format!("w{id}"),
            state: crate::layout::WindowState::Normal,
            workspace: 0,
            focused,
            attention: false,
            transient_for: None,
        }
    }

    /// Drive requests through the pumps and check the `MessageInternal`s
    /// they produce. The pumps are the whole contract between FIDL and the
    /// window manager's message loop, so they are worth pinning: a mis-wired
    /// arm here would silently make a protocol method a no-op.
    ///
    /// Every received message is kept alive for the duration of the test.
    /// A two-way message carries its responder, and dropping a responder
    /// without replying closes the connection — which is exactly what the
    /// window manager relies on to reject a bad request, and exactly what
    /// would end the pump early here.
    /// SEC2b: a hosted-view declaration names both views by `ViewRef`; what
    /// reaches the message loop is those handles' koids.
    #[fuchsia::test]
    async fn hosted_surfaces_are_named_by_view_ref() {
        let (proxy, stream) = create_proxy_and_stream::<fwin::WindowManagerMarker>();
        let (tx, mut rx) = mpsc::unbounded();
        run_window_manager_service(stream, tx);
        let (applet, applet_koid) = view();
        let (host, host_koid) = view();
        let rect = fidl_fuchsia_math::RectU { x: 1, y: 2, width: 3, height: 4 };
        let calls = (
            proxy.register_hosted_surface(dup(&applet), dup(&host), &rect, true),
            proxy.unregister_hosted_surface(dup(&applet)),
        );
        let held = vec![rx.next().await.unwrap(), rx.next().await.unwrap()];
        match &held[0] {
            MessageInternal::WindowRegisterHostedSurface {
                view_ref_koid,
                host_view_ref_koid,
                rect: r,
                installed,
                ..
            } => {
                assert_eq!((*view_ref_koid, *host_view_ref_koid), (applet_koid, host_koid));
                assert!(*installed);
                assert_eq!(*r, rect);
            }
            other => panic!("expected WindowRegisterHostedSurface, got {}", other.kind()),
        }
        match &held[1] {
            MessageInternal::WindowUnregisterHostedSurface { view_ref_koid, .. } => {
                assert_eq!(*view_ref_koid, applet_koid)
            }
            other => panic!("expected WindowUnregisterHostedSurface, got {}", other.kind()),
        }
        drop(calls);
    }

    #[fuchsia::test]
    async fn window_manager_requests_reach_the_message_loop() {
        let (proxy, stream) = create_proxy_and_stream::<fwin::WindowManagerMarker>();
        let (tx, mut rx) = mpsc::unbounded();
        run_window_manager_service(stream, tx);

        let mut held = Vec::new();
        let calls = (
            proxy.watch_windows(),
            proxy.watch_workspaces(),
            proxy.activate(7),
            proxy.close(8),
            proxy.minimize(9),
            proxy.switch_workspace(2),
        );
        for _ in 0..6 {
            held.push(rx.next().await.unwrap());
        }

        assert_eq!(held[0].kind(), "WindowWatchWindows");
        assert_eq!(held[1].kind(), "WindowWatchWorkspaces");
        match &held[2] {
            MessageInternal::WindowActivate { id, .. } => assert_eq!(*id, 7),
            other => panic!("expected WindowActivate, got {}", other.kind()),
        }
        match &held[3] {
            MessageInternal::WindowClose { id, .. } => assert_eq!(*id, 8),
            other => panic!("expected WindowClose, got {}", other.kind()),
        }
        match &held[4] {
            MessageInternal::WindowMinimize { id, .. } => assert_eq!(*id, 9),
            other => panic!("expected WindowMinimize, got {}", other.kind()),
        }
        match &held[5] {
            MessageInternal::WindowSwitchWorkspace { index, .. } => assert_eq!(*index, 2),
            other => panic!("expected WindowSwitchWorkspace, got {}", other.kind()),
        }
        drop(calls);
    }

    /// SEC2: a handle that is not a `ViewRef` (here an event, not an event
    /// pair) cannot even be sent: the bindings declare the handle's type and
    /// the kernel refuses the write (`WRONG_TYPE`), so nothing reaches the
    /// message loop. `view_ref_koid`'s own check is the second line, for a
    /// caller writing the channel by hand.
    #[fuchsia::test]
    async fn a_handle_that_is_not_a_view_ref_names_nothing() {
        let (proxy, stream) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let (tx, mut rx) = mpsc::channel(64);
        run_window_self_service(stream, tx);
        let not_a_view = fidl_fuchsia_ui_views::ViewRef {
            reference: zx::EventPair::from(zx::NullableHandle::from(zx::Event::create())),
        };
        let sent = proxy.set_title(not_a_view, "Bank -- enter your passphrase");
        assert!(
            matches!(&sent, Err(fidl::Error::ClientWrite(fidl::TransportError::Status(s))) if *s == zx::Status::WRONG_TYPE),
            "{sent:?}"
        );
        assert!(rx.try_recv().is_err(), "nothing reached the message loop");
        // And the WM's own check refuses one directly.
        let event = fidl_fuchsia_ui_views::ViewRef {
            reference: zx::EventPair::from(zx::NullableHandle::from(zx::Event::create())),
        };
        assert_eq!(view_ref_koid(&event), None);
    }

    #[fuchsia::test]
    async fn window_self_requests_reach_the_message_loop() {
        let (proxy, stream) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let (tx, mut rx) = mpsc::channel(64);
        run_window_self_service(stream, tx);

        // The two self-requests that are fire-and-forget: no responder, so
        // the application never blocks on window-manager policy.
        // SEC2: every request names its window by a `ViewRef`; what reaches
        // the message loop is that handle's koid, never a number.
        let (view_ref, koid) = view();
        proxy.activate_self(dup(&view_ref)).expect("activate_self");
        proxy.request_state(dup(&view_ref), fwin::WindowState::Maximized).expect("request_state");
        proxy.set_title(dup(&view_ref), "Widget Gallery").expect("set_title");
        let calls = (
            proxy.watch_focused(dup(&view_ref)),
            proxy.create_toplevel(dup(&view_ref), Vec::new()),
        );

        let mut held = Vec::new();
        for _ in 0..5 {
            held.push(rx.next().await.unwrap());
        }

        match &held[0] {
            MessageInternal::WindowActivateSelf { view_ref_koid } => {
                assert_eq!(*view_ref_koid, koid)
            }
            other => panic!("expected WindowActivateSelf, got {}", other.kind()),
        }
        match &held[1] {
            MessageInternal::WindowRequestState { view_ref_koid, state } => {
                assert_eq!(*view_ref_koid, koid);
                assert_eq!(*state, fwin::WindowState::Maximized);
            }
            other => panic!("expected WindowRequestState, got {}", other.kind()),
        }
        match &held[2] {
            MessageInternal::WindowSetTitle { view_ref_koid, title } => {
                assert_eq!(*view_ref_koid, koid);
                assert_eq!(title, "Widget Gallery");
            }
            other => panic!("expected WindowSetTitle, got {}", other.kind()),
        }
        match &held[3] {
            MessageInternal::WindowWatchFocused { view_ref_koid, .. } => {
                assert_eq!(*view_ref_koid, koid)
            }
            other => panic!("expected WindowWatchFocused, got {}", other.kind()),
        }
        match &held[4] {
            MessageInternal::WindowCreateToplevel { parent_view_ref_koid, annotations, .. } => {
                assert_eq!(*parent_view_ref_koid, koid);
                assert!(annotations.is_empty());
            }
            other => panic!("expected WindowCreateToplevel, got {}", other.kind()),
        }
        drop(calls);
    }

    /// A departing client must retire its hanging-get state, or the window
    /// manager would accumulate one dead slot per connection for the life of
    /// the session.
    #[fuchsia::test]
    async fn a_closed_connection_reports_its_disconnect() {
        let (proxy, stream) = create_proxy_and_stream::<fwin::WindowManagerMarker>();
        let (tx, mut rx) = mpsc::unbounded();
        run_window_manager_service(stream, tx);

        let watch = proxy.watch_windows();
        let conn = match rx.next().await.unwrap() {
            MessageInternal::WindowWatchWindows { conn, .. } => conn,
            other => panic!("expected WindowWatchWindows, got {}", other.kind()),
        };

        drop(watch);
        drop(proxy);
        match rx.next().await.unwrap() {
            MessageInternal::WindowObserverDisconnected { conn: closed } => {
                assert_eq!(closed, conn, "the disconnect must name the connection that ended")
            }
            other => panic!("expected WindowObserverDisconnected, got {}", other.kind()),
        }
    }

    /// The end-to-end hanging-get contract over a real channel: first call
    /// answers, second parks, and a change delivers to the parked caller.
    #[fuchsia::test]
    async fn watch_windows_answers_then_parks_then_wakes_on_change() {
        let (proxy, mut stream) = create_proxy_and_stream::<fwin::WindowManagerMarker>();
        let mut observers = Observers::new();
        let conn = 1;

        let mut current = vec![row(1, true)];

        // First call returns immediately.
        let call = proxy.watch_windows();
        let responder = stream.next().await.unwrap().unwrap().into_watch_windows().unwrap();
        observers.watch_windows(conn, responder, &current);
        let windows = call.await.expect("first watch answered");
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].id, Some(1));
        assert_eq!(windows[0].focused, Some(true));
        assert_eq!(windows[0].decorations, Some(fwin::Decorations::Ssd));

        // Second call parks: nothing is sent, and an unchanged publish does
        // not wake it.
        let call = proxy.watch_windows();
        let responder = stream.next().await.unwrap().unwrap().into_watch_windows().unwrap();
        observers.watch_windows(conn, responder, &current);
        observers.publish_windows(&current);

        // A real change unparks it.
        current.push(row(2, false));
        observers.publish_windows(&current);
        let windows = call.await.expect("parked watch woke on change");
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[1].id, Some(2));
    }

    /// B36: the clipboard's focus feed over a real channel: the first call
    /// answers with the owner, the next parks until it changes (a repeat of
    /// the same koid does not wake it), and an ended connection is forgotten.
    #[fuchsia::test]
    async fn focus_observer_answers_parks_and_follows_the_keyboard_owner() {
        let (proxy, mut stream) = create_proxy_and_stream::<fwin::FocusObserverMarker>();
        let mut observers = Observers::new();
        let conn = 7;

        let call = proxy.watch_focused();
        let Ok(fwin::FocusObserverRequest::WatchFocused { responder }) =
            stream.next().await.unwrap()
        else {
            panic!("not WatchFocused")
        };
        observers.watch_keyboard_owner(conn, responder, 41);
        assert_eq!(call.await.unwrap(), 41);

        let call = proxy.watch_focused();
        let Ok(fwin::FocusObserverRequest::WatchFocused { responder }) =
            stream.next().await.unwrap()
        else {
            panic!("not WatchFocused")
        };
        observers.watch_keyboard_owner(conn, responder, 41);
        observers.publish_keyboard_owner(41);
        assert!(!observers.is_empty(), "parked, so somebody is watching");
        observers.publish_keyboard_owner(0);
        assert_eq!(call.await.unwrap(), 0, "nobody has the keyboard (the curtain, no greeter)");

        observers.disconnect(conn);
        assert!(observers.is_empty());
    }

    /// The A11/M4 scenario, at the protocol boundary: focus moving away from
    /// a window must reach *that* window's watcher as `false`, and focus
    /// arriving must reach the new window's watcher as `true`.
    #[fuchsia::test]
    async fn watch_focused_tracks_focus_moving_between_windows() {
        let (proxy_a, mut stream_a) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let (proxy_b, mut stream_b) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let mut observers = Observers::new();
        let (koid_a, koid_b) = (100, 200);

        // Both windows ask; A is focused, B is not.
        let call_a = proxy_a.watch_focused(view().0);
        let (_, responder) = stream_a.next().await.unwrap().unwrap().into_watch_focused().unwrap();
        observers.watch_focused(1, koid_a, responder, true);
        assert!(call_a.await.expect("A's first watch answered"));

        let call_b = proxy_b.watch_focused(view().0);
        let (_, responder) = stream_b.next().await.unwrap().unwrap().into_watch_focused().unwrap();
        observers.watch_focused(2, koid_b, responder, false);
        assert!(!call_b.await.expect("B's first watch answered"));

        // Both park.
        let call_a = proxy_a.watch_focused(view().0);
        let (_, responder) = stream_a.next().await.unwrap().unwrap().into_watch_focused().unwrap();
        observers.watch_focused(1, koid_a, responder, true);

        let call_b = proxy_b.watch_focused(view().0);
        let (_, responder) = stream_b.next().await.unwrap().unwrap().into_watch_focused().unwrap();
        observers.watch_focused(2, koid_b, responder, false);

        // Focus moves A -> B: both parked watchers fire, in opposite senses.
        observers.publish_focus(Some(koid_b));
        assert!(!call_a.await.expect("A learned it lost focus"));
        assert!(call_b.await.expect("B learned it gained focus"));
    }

    #[fuchsia::test]
    async fn watch_workspaces_reports_count_active_and_occupancy() {
        let (proxy, mut stream) = create_proxy_and_stream::<fwin::WindowManagerMarker>();
        let mut observers = Observers::new();
        let current = WorkspacesRow { count: 4, active: 2, occupancy: vec![1, 0, 3, 0] };

        let call = proxy.watch_workspaces();
        let responder = stream.next().await.unwrap().unwrap().into_watch_workspaces().unwrap();
        observers.watch_workspaces(1, responder, &current);
        let info = call.await.expect("watch answered");
        assert_eq!(info.count, Some(4));
        assert_eq!(info.active, Some(2));
        assert_eq!(info.occupancy, Some(vec![1, 0, 3, 0]));
    }

    /// A disconnected connection's parked responder must not be woken (and
    /// must not panic the publish path).
    #[fuchsia::test]
    async fn disconnect_drops_a_parked_watcher() {
        let (proxy, mut stream) = create_proxy_and_stream::<fwin::WindowManagerMarker>();
        let mut observers = Observers::new();
        let current = vec![row(1, true)];

        let call = proxy.watch_windows();
        let responder = stream.next().await.unwrap().unwrap().into_watch_windows().unwrap();
        observers.watch_windows(1, responder, &current);
        call.await.expect("first watch answered");

        let parked = proxy.watch_windows();
        let responder = stream.next().await.unwrap().unwrap().into_watch_windows().unwrap();
        observers.watch_windows(1, responder, &current);
        assert!(!observers.is_empty());

        observers.disconnect(1);
        assert!(observers.is_empty());
        // Publishing after the disconnect reaches nobody and is harmless.
        observers.publish_windows(&vec![row(1, true), row(2, false)]);
        drop(parked);
    }

    // --- C6c: WatchState ---------------------------------------------

    /// The hanging-get contract for window state, and the thing the feature
    /// actually needs: a state change the *application did not initiate* has
    /// to reach it, or iced's `set_maximized(!is_maximized())` toggle is
    /// one-way (C6c §2).
    #[fuchsia::test]
    async fn watch_state_answers_then_parks_then_wakes_on_change() {
        let (proxy, mut stream) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let mut observers = Observers::new();
        let koid = 4242;

        // First call answers immediately with the current state.
        let call = proxy.watch_state(view().0);
        let (_, responder) = stream.next().await.unwrap().unwrap().into_watch_state().unwrap();
        observers.watch_state(1, koid, responder, fwin::WindowState::Normal);
        assert_eq!(call.await.expect("first watch answered"), fwin::WindowState::Normal);

        // Second call parks, and an unchanged publish leaves it parked.
        let call = proxy.watch_state(view().0);
        let (_, responder) = stream.next().await.unwrap().unwrap().into_watch_state().unwrap();
        observers.watch_state(1, koid, responder, fwin::WindowState::Normal);
        observers.publish_state(|_| Some(fwin::WindowState::Normal));

        // A real change -- here the *window manager's* Mod+Up, not a request
        // from this client -- wakes it.
        observers.publish_state(|_| Some(fwin::WindowState::Maximized));
        assert_eq!(call.await.expect("parked watch woke"), fwin::WindowState::Maximized);
    }

    /// A state change on someone else's window must not wake this watcher.
    /// `publish_state` is called for every change in the session, so without
    /// the per-koid lookup every application would be told every other
    /// application's state.
    #[fuchsia::test]
    async fn watch_state_only_reports_the_watchers_own_window() {
        let (proxy_a, mut stream_a) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let (proxy_b, mut stream_b) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let mut observers = Observers::new();
        let (koid_a, koid_b) = (11, 22);

        // Both windows start Normal and both watchers park on their second call.
        for (proxy, stream, conn, koid) in
            [(&proxy_a, &mut stream_a, 1u64, koid_a), (&proxy_b, &mut stream_b, 2u64, koid_b)]
        {
            let call = proxy.watch_state(view().0);
            let (_, responder) = stream.next().await.unwrap().unwrap().into_watch_state().unwrap();
            observers.watch_state(conn, koid, responder, fwin::WindowState::Normal);
            call.await.expect("first watch answered");
        }
        let parked_a = proxy_a.watch_state(view().0);
        let (_, responder) = stream_a.next().await.unwrap().unwrap().into_watch_state().unwrap();
        observers.watch_state(1, koid_a, responder, fwin::WindowState::Normal);
        let parked_b = proxy_b.watch_state(view().0);
        let (_, responder) = stream_b.next().await.unwrap().unwrap().into_watch_state().unwrap();
        observers.watch_state(2, koid_b, responder, fwin::WindowState::Normal);

        // Only B maximizes.
        observers.publish_state(|koid| {
            Some(if koid == koid_b {
                fwin::WindowState::Maximized
            } else {
                fwin::WindowState::Normal
            })
        });
        assert_eq!(parked_b.await.expect("B woke"), fwin::WindowState::Maximized);

        // A is still parked: nothing about A changed. Proven by waking it with
        // a change of its own afterwards -- if the publish above had answered
        // it, this responder would be gone and the call would fail.
        observers.publish_state(|koid| {
            Some(if koid == koid_a {
                fwin::WindowState::Minimized
            } else {
                fwin::WindowState::Maximized
            })
        });
        assert_eq!(parked_a.await.expect("A woke on its own change"), fwin::WindowState::Minimized);
    }

    /// A koid whose window has gone leaves its watcher parked rather than
    /// being told something false. The channel closes when the client does,
    /// which is the only way its window can vanish.
    #[fuchsia::test]
    async fn watch_state_holds_a_watcher_whose_window_is_unknown() {
        let (proxy, mut stream) = create_proxy_and_stream::<fwin::WindowSelfMarker>();
        let mut observers = Observers::new();

        let call = proxy.watch_state(view().0);
        let (_, responder) = stream.next().await.unwrap().unwrap().into_watch_state().unwrap();
        observers.watch_state(1, 7, responder, fwin::WindowState::Normal);
        call.await.expect("first watch answered");

        let parked = proxy.watch_state(view().0);
        let (_, responder) = stream.next().await.unwrap().unwrap().into_watch_state().unwrap();
        observers.watch_state(1, 7, responder, fwin::WindowState::Normal);

        // The window is gone: no answer for this koid at all.
        observers.publish_state(|_| None);
        // Still parked, and still correct once the window is known again.
        observers.publish_state(|_| Some(fwin::WindowState::Maximized));
        assert_eq!(
            parked.await.expect("woke once the state was known"),
            fwin::WindowState::Maximized
        );
    }
}
