// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Internal message bus for the single-threaded window manager loop.

use fidl_camellia_settings as fsettings;
use fidl_camellia_window as fwin;
use fidl_fuchsia_element as element;
use fidl_fuchsia_session_window as window;
use fidl_fuchsia_ui_composition as ui_comp;
use fidl_fuchsia_ui_focus as ui_focus;
use fidl_fuchsia_ui_input3 as input3;
use fidl_fuchsia_ui_pointer as ui_pointer;
use fidl_fuchsia_ui_views as ui_views;

use crate::layout::TileId;
use crate::window_service::ConnectionId;

pub enum MessageInternal {
    GraphicalPresenterPresentView {
        view_spec: element::ViewSpec,
        annotation_controller: Option<element::AnnotationControllerProxy>,
        view_controller_request_stream: Option<element::ViewControllerRequestStream>,
        responder: element::GraphicalPresenterPresentViewResponder,
    },
    DismissClient {
        tile_id: TileId,
        control_handle: element::ViewControllerControlHandle,
    },
    ClientDied {
        tile_id: TileId,
    },
    ReceivedClientViewRef {
        tile_id: TileId,
        view_ref: ui_views::ViewRef,
    },
    WindowManagerListViews {
        responder: window::ManagerListResponder,
    },
    WindowManagerSetOrder {
        old_position: usize,
        new_position: usize,
        responder: window::ManagerSetOrderResponder,
    },
    WindowManagerCycle {
        responder: window::ManagerCycleResponder,
    },
    WindowManagerFocusView {
        position: usize,
        responder: window::ManagerFocusResponder,
    },
    /// Cursor moved within the WM's own view. (Inside child viewports
    /// Scenic delivers events to the child; the WM only sees the
    /// chrome regions.)
    PointerMove {
        x: f32,
        y: f32,
    },
    /// Mouse button transition in the WM's view. `button` follows
    /// Linux input numbering: 0 = primary, 1 = secondary, 2 = middle.
    PointerButton {
        button: u8,
        pressed: bool,
        x: f32,
        y: f32,
    },
    /// G4: one fully decoded mouse sample from the WM's own view. With the
    /// interposer engaged the WM is the top hit everywhere, so this carries
    /// the *entire* mouse stream — including samples over client bodies, which
    /// are re-injected rather than consumed.
    MouseSample(crate::pointer::MouseSample),
    /// G4: the upstream mouse device's description, forwarded once per device
    /// so injector `Config`s can mirror its button priority and scroll ranges.
    MouseDeviceInfo {
        info: ui_pointer::MouseDeviceInfo,
    },
    KeyEvent {
        event: input3::KeyEvent,
        responder: input3::KeyboardListenerOnKeyEventResponder,
    },
    RegisterKeyboardListener {
        view_ref_koid: zx::Koid,
        listener: input3::KeyboardListenerProxy,
    },
    RegisterPreferredGeometry {
        view_ref_koid: u64,
        width: u32,
        height: u32,
    },
    FocusChanged {
        focus_chain: ui_focus::FocusChain,
        responder: ui_focus::FocusChainListenerOnFocusChangeResponder,
    },
    /// Flatland granted more present credits (one per rendered frame). Carries
    /// the predicted future vsync presentation times (monotonic ns) so the
    /// present scheduler can latch `requested_presentation_time` to the next
    /// vsync (B4 vsync pacing).
    FlatlandOnNextFrameBegin {
        additional_credits: u32,
        future_presentation_times: Vec<i64>,
    },
    MaybeInsertDefaultTile {
        tile_id: TileId,
    },
    /// Scenic signaled a per-window chrome *tile* buffer's release fence (B3).
    ChromeTileBufferReleased {
        id: TileId,
        index: usize,
    },

    // --- E0: camellia.window ------------------------------------------
    // Shell-only surface (`WindowManager`). Routed to shell components; an
    // application can never open this protocol.
    /// Hanging-get for the window snapshot.
    WindowWatchWindows {
        conn: ConnectionId,
        responder: fwin::WindowManagerWatchWindowsResponder,
    },
    /// Hanging-get for workspace count/active/occupancy.
    WindowWatchWorkspaces {
        conn: ConnectionId,
        responder: fwin::WindowManagerWatchWorkspacesResponder,
    },
    /// Focus + raise + un-minimize (+ switch workspace) — what a dock click
    /// means.
    WindowActivate {
        id: u64,
        responder: fwin::WindowManagerActivateResponder,
    },
    /// P1a step 2: `AppActivator.ActivateApp` -- `WindowActivate` for the
    /// app's most recently focused window.
    AppActivate {
        app_id: String,
        /// Only this instance's windows; empty for any.
        instance: String,
        responder: fwin::AppActivatorActivateAppResponder,
    },
    /// P3b: `AppActivator.CloseApp` -- `CloseApps` for one app's windows.
    AppClose {
        app_id: String,
        responder: fwin::AppActivatorCloseAppResponder,
    },
    WindowClose {
        id: u64,
        responder: fwin::WindowManagerCloseResponder,
    },
    /// U4: `WindowManager.CloseApps` -- ask every application window to
    /// close; answer when they have gone or declined.
    WindowCloseApps {
        responder: fwin::WindowManagerCloseAppsResponder,
    },
    /// U4: re-examine the running `CloseApps`.
    CloseAppsTick,
    /// U4: the logged-in account changed (`None`: nobody); the shell
    /// relaunches for the new one.
    AccountChanged {
        account: Option<String>,
        /// U5: the session state; `LOGGED_OUT` and `LOCKED` raise the curtain.
        state: Option<fidl_camellia_accounts::SessionState>,
    },
    /// G8a: the profile's locales (`fuchsia.intl.PropertyProvider`), at
    /// start and on every `OnChange`.
    IntlProfile {
        locales: Vec<String>,
    },
    /// G8a: an account change's wait for its languages is over.
    IntlDeadline,
    /// U5: look at the idle timer.
    IdleTick,
    /// F3: what `DisplayPower.SetPowerMode` came back with (`screen_power`).
    DisplayPower(&'static str),
    /// U5 fix 1: there is no accounts daemon to report a state (a test
    /// realm); the curtain, which waits for one, comes down.
    AccountsAbsent,
    /// The accounts daemon went away after reporting: the session is most
    /// likely ending (`shell::launch_hold`).
    AccountsGone,
    WindowMinimize {
        id: u64,
        responder: fwin::WindowManagerMinimizeResponder,
    },
    WindowSwitchWorkspace {
        index: u32,
        responder: fwin::WindowManagerSwitchWorkspaceResponder,
    },
    /// A8 phase 4d: a shell surface declaring a view it hosts inside its own,
    /// so a popup can be anchored to it.
    WindowRegisterHostedSurface {
        view_ref_koid: u64,
        host_view_ref_koid: u64,
        rect: fidl_fuchsia_math::RectU,
        /// SEC3 §4: an installed app's applet (F8).
        installed: bool,
        responder: fwin::WindowManagerRegisterHostedSurfaceResponder,
    },
    WindowUnregisterHostedSurface {
        view_ref_koid: u64,
        responder: fwin::WindowManagerUnregisterHostedSurfaceResponder,
    },
    /// G6: open (or raise) the Settings application.
    WindowOpenSettings {
        responder: fwin::WindowManagerOpenSettingsResponder,
    },
    /// P5: `WindowManager.OpenStore`.
    WindowOpenStore {
        responder: fwin::WindowManagerOpenStoreResponder,
    },
    /// `WindowManager.OpenAbout`.
    WindowOpenAbout {
        responder: fwin::WindowManagerOpenAboutResponder,
    },
    /// M1: `WindowManager.OpenMonitor`, or the `monitor` chord (no
    /// responder).
    WindowOpenMonitor {
        responder: Option<fwin::WindowManagerOpenMonitorResponder>,
    },
    // A12: the keyboard layout, shell-only.
    WindowWatchLayout {
        conn: crate::window_service::ConnectionId,
        responder: fwin::WindowManagerWatchLayoutResponder,
    },
    /// F10: `DesktopControl`, the display applet's.
    DesktopWatch {
        conn: crate::window_service::ConnectionId,
        responder: fwin::DesktopControlWatchResponder,
    },
    DesktopSetTiling {
        on: bool,
    },
    DesktopSetKeepScreenOn {
        conn: crate::window_service::ConnectionId,
        on: bool,
    },
    WindowSetLayout {
        name: String,
        responder: fwin::WindowManagerSetLayoutResponder,
    },

    // Application-facing surface (`WindowSelf`), scoped to the caller's own
    // windows by ViewRef koid.
    /// Advisory programmatic activation. **Not** the click-to-raise path —
    /// that is WM-side pointer resolution (G4.2). See
    /// documentation/e0_camellia_window_fidl.md §1.1.
    WindowActivateSelf {
        view_ref_koid: u64,
    },
    /// Advisory window-state request (fullscreen/minimize/restore).
    WindowRequestState {
        view_ref_koid: u64,
        state: fwin::WindowState,
    },
    /// A11/M4: hanging-get telling an application it is the active window —
    /// its only way to learn this, because `ViewRefFocused` never fires for a
    /// child view under the WM's focus recapture.
    WindowWatchFocused {
        conn: ConnectionId,
        view_ref_koid: u64,
        responder: fwin::WindowSelfWatchFocusedResponder,
    },
    /// C1b: a live, client-supplied window title. One-way — a title is soft
    /// state and the WM stays authoritative over what it draws.
    WindowSetTitle {
        view_ref_koid: u64,
        title: String,
    },
    /// `WindowSelf.NewWindow`: another instance of the caller's app.
    WindowNewWindow {
        view_ref_koid: u64,
        place: String,
    },
    /// G4b: `WindowSelf.SetCursor`, the cursor a view wants over its own
    /// content. One-way and soft state, like a title.
    WindowSetCursor {
        view_ref_koid: u64,
        cursor: crate::render::hover::AppCursor,
    },
    /// G4b: a rebuild for a new pointer size ended: the atlas drawn, or
    /// `None` if drawing it failed.
    CursorAtlasReady {
        size: crate::render::cursor_shapes::PointerSize,
        image: Option<Box<crate::cursor::AtlasImage>>,
    },
    /// E3: `WindowSelf.SetShellSize` — a shell surface reporting its content
    /// size, so the WM can centre a surface of exactly that size on its edge.
    ShellSetSize {
        view_ref_koid: u64,
        size: crate::layout::shell::ShellSize,
    },
    /// E6: `WindowSelf.SetShellProperties`, in the client's logical pixels
    /// (the dispatcher scales them; it knows the scale).
    ShellSetProperties {
        view_ref_koid: u64,
        request: crate::layout::shell::PropertyRequest,
        responder: fidl_camellia_window::WindowSelfSetShellPropertiesResponder,
    },
    /// C6: `WindowSelf.SetDecorations` — the application declaring whether it
    /// draws its own titlebar.
    WindowSetDecorations {
        view_ref_koid: u64,
        decorations: crate::render::decorations::DecorationMode,
    },
    /// C6c: `WindowSelf.WatchState` — the application asking to be told its own
    /// window state, so it can draw a maximize/restore affordance that matches.
    WindowWatchState {
        conn: ConnectionId,
        view_ref_koid: u64,
        responder: fwin::WindowSelfWatchStateResponder,
    },
    /// E4: `WindowManager.SetShellSurfaceVisible` (`Some`) or
    /// `ToggleShellSurface` (`None`).
    ShellSetVisible {
        name: String,
        visible: Option<bool>,
    },
    /// E4: `WindowSelf.WatchShellVisible` -- a toggleable surface asking
    /// whether it is shown.
    WindowWatchShellVisible {
        conn: ConnectionId,
        view_ref_koid: u64,
        responder: fwin::WindowSelfWatchShellVisibleResponder,
    },
    /// G1: `WindowSelf.WatchScale` — the application asking what scale to draw
    /// at, which also declares it scale-aware.
    WindowWatchScale {
        conn: ConnectionId,
        view_ref_koid: u64,
        responder: fwin::WindowSelfWatchScaleResponder,
    },
    /// A8 phase 2b: `WindowSelf.WatchCloseRequested` — the client asking to be
    /// consulted before its window is closed. Asking is the opt-in.
    WindowWatchCloseRequested {
        conn: ConnectionId,
        view_ref_koid: u64,
        responder: fwin::WindowSelfWatchCloseRequestedResponder,
    },
    /// A8 phase 2b: a client's close deadline elapsed. Carries the ask's
    /// timestamp so a *later* request cannot be closed by an earlier timer --
    /// ask, cancel, ask again would otherwise kill the second one early.
    CloseDeadlineExpired {
        tile_id: TileId,
        asked_at_ns: i64,
    },
    /// G4c: `WindowSelf.WatchPing`, the "yes" to the last question.
    WindowWatchPing {
        conn: crate::window_service::ConnectionId,
        view_ref_koid: u64,
        responder: fwin::WindowSelfWatchPingResponder,
    },
    /// G4c: the time to answer the question asked at `asked_at_ns` is up.
    PingExpired {
        view_ref_koid: u64,
        asked_at_ns: i64,
    },
    /// A8 phase 2b: `WindowSelf.DismissSelf` — the client is finished with a
    /// window and is holding its view alive so the close has something to
    /// animate. The responder is held until the window leaves the screen.
    WindowDismissSelf {
        view_ref_koid: u64,
        responder: fwin::WindowSelfDismissSelfResponder,
    },
    /// A8 phase 2b: `WindowSelf.CancelClose` — the client declining a close the
    /// window manager just asked for.
    WindowCancelClose {
        view_ref_koid: u64,
    },
    /// S6d: `WindowSelf.StartDrag`.
    WindowStartDrag {
        payload: fwin::WindowSelfStartDragRequest,
        responder: fwin::WindowSelfStartDragResponder,
    },
    /// S6d: `WindowSelf.RegisterDragTarget`.
    WindowRegisterDragTarget {
        view_ref_koid: u64,
        target: fidl::endpoints::ClientEnd<fwin::DragTargetMarker>,
    },
    /// S6d: a drop target answered `Enter`/`Motion` (`None`: not in time).
    DragAnswer {
        seq: u64,
        generation: u64,
        acceptance: Option<crate::layout::drag::Acceptance>,
    },
    /// S6d: a drop target answered `Drop` (`None`: not in time).
    DragDropped {
        seq: u64,
        taken: Option<bool>,
    },
    /// S6d: the clipboard's `FocusObserver.WatchDrop`.
    FocusObserverWatchDrop {
        responder: fwin::FocusObserverWatchDropResponder,
    },
    /// C6a: `WindowSelf.StartMove` — the application asking the window manager
    /// to take over the press it is holding and run a move grab with it.
    WindowStartMove {
        view_ref_koid: u64,
    },
    /// C6a: `WindowSelf.StartResize`, validated identically.
    WindowStartResize {
        view_ref_koid: u64,
        edge: crate::grabs::ResizeEdge,
    },
    /// Cooperative multi-window spawn (A8/W4): allocate a viewport + tile and
    /// hand back the view creation token for the caller's new window.
    WindowCreateToplevel {
        parent_view_ref_koid: u64,
        annotations: Vec<element::Annotation>,
        responder: fwin::WindowSelfCreateToplevelResponder,
    },
    /// S3.3: a transient window (a modal dialog) for the window whose
    /// `ViewRef` the caller holds.
    WindowCreateTransient {
        parent: ui_views::ViewRef,
        annotations: Vec<element::Annotation>,
        responder: fwin::WindowSelfCreateTransientResponder,
    },
    /// A8 phase 3: a popup surface anchored to one of the caller's own
    /// surfaces. Answered with a view creation token, exactly like
    /// `CreateToplevel`, but the result is not a window.
    WindowCreatePopup {
        parent_view_ref_koid: u64,
        positioner: fwin::Positioner,
        popup: fidl::endpoints::ServerEnd<fwin::PopupMarker>,
        responder: fwin::WindowSelfCreatePopupResponder,
    },
    /// A8 phase 3: a popup's `ChildViewWatcher` resolved its `ViewRef`. The
    /// popup is placeable, injectable and fadeable from here.
    PopupViewRef {
        popup_id: TileId,
        view_ref: ui_views::ViewRef,
    },
    /// D2: a window's client presented its first frame (or the wait for it
    /// timed out). Only now is there anything to fade in.
    TileContentPresented {
        tile_id: TileId,
    },
    /// E3: an autohide delay elapsed for shell surface `name`. Carries the
    /// deadline it was armed for, so a timer the machine has since moved past
    /// is ignored rather than acted on.
    AutohideTick {
        name: String,
        deadline_ms: i64,
    },
    /// A8 phase 3: a popup's client presented its first frame (or the wait
    /// for it timed out). Only now is there anything to fade in.
    PopupContentPresented {
        popup_id: TileId,
    },
    /// A8 phase 3: a live popup asked to be re-placed (its anchor moved, or
    /// its content resized).
    PopupReposition {
        popup_id: TileId,
        positioner: fwin::Positioner,
    },
    /// A8 phase 3: the client dropped its `Popup` channel. That is a destroy,
    /// not a dismissal, so no `OnDismissed` is owed.
    PopupClosed {
        popup_id: TileId,
    },
    /// A8 phase 3: the client asked for this popup to be taken away, and is
    /// holding its view alive so the fade has something to animate.
    PopupDismissRequested {
        popup_id: TileId,
    },
    /// G3: the settings provider published a new configuration.
    ConfigUpdated {
        generation: u64,
        text: String,
    },
    /// K4d: the font server's set changed (a font was installed or removed),
    /// or the server restarted.
    FontSetChanged(camellia_fonts::FontSetChange),
    /// G3: the settings provider published a new theme.
    ThemeUpdated {
        generation: u64,
        name: String,
        chrome: fsettings::Chrome,
        /// K4c: the font choices that came with it. Boxed: the table would
        /// make this the largest message variant.
        fonts: Option<Box<fsettings::Fonts>>,
    },
    /// B36: the clipboard asks who has the keyboard.
    FocusObserverWatch {
        conn: ConnectionId,
        responder: fwin::FocusObserverWatchFocusedResponder,
    },
    /// A `camellia.window` connection ended; drop its hanging-get state.
    WindowObserverDisconnected {
        conn: ConnectionId,
    },
    /// E1: a shell surface's `ChildViewWatcher` resolved its `ViewRef`. The
    /// surface is live from here: it reserves its strut, is placed, and becomes
    /// a pointer target.
    ShellSurfaceViewRef {
        child_name: String,
        view_ref: ui_views::ViewRef,
    },
    /// E1: a shell surface's view channel closed -- the component exited or
    /// crashed. Its strut is released immediately and a backoff relaunch is
    /// armed.
    ShellSurfaceDied {
        child_name: String,
    },
    /// E1: the backoff timer for a dead shell surface fired.
    ShellSurfaceRelaunch {
        child_name: String,
    },
    /// Parent viewport layout changed (display resize / mode switch).
    ParentLayoutChanged(ui_comp::LayoutInfo),
}

impl MessageInternal {
    /// B7: a short static name for the message variant, used as the `kind` arg
    /// on the `handle_message` trace duration (never carries payload/PII).
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            MessageInternal::GraphicalPresenterPresentView { .. } => "PresentView",
            MessageInternal::DismissClient { .. } => "DismissClient",
            MessageInternal::ClientDied { .. } => "ClientDied",
            MessageInternal::ReceivedClientViewRef { .. } => "ReceivedClientViewRef",
            MessageInternal::WindowManagerListViews { .. } => "WmListViews",
            MessageInternal::WindowManagerSetOrder { .. } => "WmSetOrder",
            MessageInternal::WindowManagerCycle { .. } => "WmCycle",
            MessageInternal::WindowManagerFocusView { .. } => "WmFocusView",
            MessageInternal::PointerMove { .. } => "PointerMove",
            MessageInternal::PointerButton { .. } => "PointerButton",
            MessageInternal::MouseSample { .. } => "MouseSample",
            MessageInternal::MouseDeviceInfo { .. } => "MouseDeviceInfo",
            MessageInternal::KeyEvent { .. } => "KeyEvent",
            MessageInternal::RegisterKeyboardListener { .. } => "RegisterKeyboardListener",
            MessageInternal::RegisterPreferredGeometry { .. } => "RegisterPreferredGeometry",
            MessageInternal::FocusChanged { .. } => "FocusChanged",
            MessageInternal::FlatlandOnNextFrameBegin { .. } => "OnNextFrameBegin",
            MessageInternal::MaybeInsertDefaultTile { .. } => "MaybeInsertDefaultTile",
            MessageInternal::ChromeTileBufferReleased { .. } => "ChromeTileBufferReleased",
            MessageInternal::WindowWatchWindows { .. } => "WindowWatchWindows",
            MessageInternal::WindowWatchWorkspaces { .. } => "WindowWatchWorkspaces",
            MessageInternal::WindowActivate { .. } => "WindowActivate",
            MessageInternal::AppActivate { .. } => "AppActivate",
            MessageInternal::AppClose { .. } => "AppClose",
            MessageInternal::WindowClose { .. } => "WindowClose",
            MessageInternal::WindowCloseApps { .. } => "WindowCloseApps",
            MessageInternal::CloseAppsTick => "CloseAppsTick",
            MessageInternal::AccountChanged { .. } => "AccountChanged",
            MessageInternal::IdleTick => "IdleTick",
            MessageInternal::DisplayPower(_) => "DisplayPower",
            MessageInternal::AccountsAbsent => "AccountsAbsent",
            MessageInternal::AccountsGone => "AccountsGone",
            MessageInternal::WindowMinimize { .. } => "WindowMinimize",
            MessageInternal::WindowSwitchWorkspace { .. } => "WindowSwitchWorkspace",
            MessageInternal::WindowRegisterHostedSurface { .. } => "WindowRegisterHostedSurface",
            MessageInternal::WindowUnregisterHostedSurface { .. } => {
                "WindowUnregisterHostedSurface"
            }
            MessageInternal::WindowOpenSettings { .. } => "WindowOpenSettings",
            MessageInternal::WindowOpenStore { .. } => "WindowOpenStore",
            MessageInternal::WindowOpenAbout { .. } => "WindowOpenAbout",
            MessageInternal::WindowOpenMonitor { .. } => "WindowOpenMonitor",
            MessageInternal::WindowWatchLayout { .. } => "WindowWatchLayout",
            MessageInternal::WindowSetLayout { .. } => "WindowSetLayout",
            MessageInternal::DesktopWatch { .. } => "DesktopWatch",
            MessageInternal::DesktopSetTiling { .. } => "DesktopSetTiling",
            MessageInternal::DesktopSetKeepScreenOn { .. } => "DesktopSetKeepScreenOn",
            MessageInternal::WindowActivateSelf { .. } => "WindowActivateSelf",
            MessageInternal::WindowRequestState { .. } => "WindowRequestState",
            MessageInternal::WindowWatchFocused { .. } => "WindowWatchFocused",
            MessageInternal::WindowSetTitle { .. } => "WindowSetTitle",
            MessageInternal::WindowNewWindow { .. } => "WindowNewWindow",
            MessageInternal::WindowSetCursor { .. } => "WindowSetCursor",
            MessageInternal::CursorAtlasReady { .. } => "CursorAtlasReady",
            MessageInternal::WindowSetDecorations { .. } => "WindowSetDecorations",
            MessageInternal::ShellSetSize { .. } => "ShellSetSize",
            MessageInternal::ShellSetProperties { .. } => "ShellSetProperties",
            MessageInternal::WindowWatchState { .. } => "WindowWatchState",
            MessageInternal::WindowWatchScale { .. } => "WindowWatchScale",
            MessageInternal::ShellSetVisible { .. } => "ShellSetVisible",
            MessageInternal::WindowWatchShellVisible { .. } => "WindowWatchShellVisible",
            MessageInternal::WindowWatchCloseRequested { .. } => "WindowWatchCloseRequested",
            MessageInternal::WindowWatchPing { .. } => "WindowWatchPing",
            MessageInternal::PingExpired { .. } => "PingExpired",
            MessageInternal::WindowCancelClose { .. } => "WindowCancelClose",
            MessageInternal::WindowDismissSelf { .. } => "WindowDismissSelf",
            MessageInternal::CloseDeadlineExpired { .. } => "CloseDeadlineExpired",
            MessageInternal::WindowStartMove { .. } => "WindowStartMove",
            MessageInternal::WindowStartResize { .. } => "WindowStartResize",
            MessageInternal::WindowCreateToplevel { .. } => "WindowCreateToplevel",
            MessageInternal::WindowCreateTransient { .. } => "WindowCreateTransient",
            MessageInternal::WindowCreatePopup { .. } => "WindowCreatePopup",
            MessageInternal::PopupViewRef { .. } => "PopupViewRef",
            MessageInternal::TileContentPresented { .. } => "TileContentPresented",
            MessageInternal::AutohideTick { .. } => "AutohideTick",
            MessageInternal::PopupContentPresented { .. } => "PopupContentPresented",
            MessageInternal::PopupReposition { .. } => "PopupReposition",
            MessageInternal::PopupClosed { .. } => "PopupClosed",
            MessageInternal::PopupDismissRequested { .. } => "PopupDismissRequested",
            MessageInternal::ConfigUpdated { .. } => "ConfigUpdated",
            MessageInternal::ThemeUpdated { .. } => "ThemeUpdated",
            MessageInternal::FontSetChanged(_) => "FontSetChanged",
            MessageInternal::WindowObserverDisconnected { .. } => "WindowObserverDisconnected",
            MessageInternal::FocusObserverWatch { .. } => "FocusObserverWatch",
            MessageInternal::WindowStartDrag { .. } => "WindowStartDrag",
            MessageInternal::WindowRegisterDragTarget { .. } => "WindowRegisterDragTarget",
            MessageInternal::DragAnswer { .. } => "DragAnswer",
            MessageInternal::DragDropped { .. } => "DragDropped",
            MessageInternal::FocusObserverWatchDrop { .. } => "FocusObserverWatchDrop",
            MessageInternal::ShellSurfaceViewRef { .. } => "ShellSurfaceViewRef",
            MessageInternal::ShellSurfaceDied { .. } => "ShellSurfaceDied",
            MessageInternal::ShellSurfaceRelaunch { .. } => "ShellSurfaceRelaunch",
            MessageInternal::IntlProfile { .. } => "IntlProfile",
            MessageInternal::IntlDeadline => "IntlDeadline",
            MessageInternal::ParentLayoutChanged(_) => "ParentLayoutChanged",
        }
    }

    /// B7: whether this message can dirty the scene and thus originate a frame
    /// (so the [`FrameTimeline`](crate::render::metrics::FrameTimeline) should
    /// open a frame on it). Pure present-pipeline plumbing — credit
    /// replenishment, buffer-release fences, and read-only queries — is **not**
    /// dirtying: it must not open a frame or the idle latency histogram would
    /// fill with meaningless samples.
    pub(crate) fn is_dirtying(&self) -> bool {
        matches!(
            self,
            MessageInternal::GraphicalPresenterPresentView { .. }
                | MessageInternal::DismissClient { .. }
                | MessageInternal::ClientDied { .. }
                | MessageInternal::ReceivedClientViewRef { .. }
                | MessageInternal::WindowManagerSetOrder { .. }
                | MessageInternal::WindowManagerCycle { .. }
                | MessageInternal::WindowManagerFocusView { .. }
                | MessageInternal::PointerMove { .. }
                | MessageInternal::PointerButton { .. }
                // G4: a mouse sample moves the WM-composited cursor, so it is
                // dirtying even when it resolves to a re-injection: the cursor
                // transform still has to be presented this frame.
                | MessageInternal::MouseSample { .. }
                | MessageInternal::KeyEvent { .. }
                | MessageInternal::RegisterPreferredGeometry { .. }
                | MessageInternal::FocusChanged { .. }
                | MessageInternal::MaybeInsertDefaultTile { .. }
                // E0: the control verbs move/close/restack windows. The
                // `Watch*` hanging-gets and the disconnect notice are
                // read-only bookkeeping and must not open a frame.
                | MessageInternal::WindowActivate { .. }
                | MessageInternal::AppActivate { .. }
                | MessageInternal::AppClose { .. }
                | MessageInternal::WindowClose { .. }
                | MessageInternal::WindowCloseApps { .. }
                | MessageInternal::WindowMinimize { .. }
                | MessageInternal::WindowSwitchWorkspace { .. }
                // F10: tiling moves the windows.
                | MessageInternal::DesktopSetTiling { .. }
                // A8 phase 4d: registering a hosted view changes nothing on
                // screen by itself -- it is bookkeeping for a later popup.
                | MessageInternal::WindowActivateSelf { .. }
                | MessageInternal::WindowRequestState { .. }
                | MessageInternal::WindowSetTitle { .. }
                // G4b: either may change the cursor on screen.
                | MessageInternal::WindowSetCursor { .. }
                | MessageInternal::CursorAtlasReady { .. }
                | MessageInternal::WindowSetDecorations { .. }
                | MessageInternal::ShellSetSize { .. }
                | MessageInternal::ShellSetProperties { .. }
                | MessageInternal::ShellSetVisible { .. }
                // C6a: beginning a grab restacks (it focuses and raises) and
                // takes the client's stream over, so the frame it opens is
                // real work, not bookkeeping.
                | MessageInternal::WindowStartMove { .. }
                | MessageInternal::WindowStartResize { .. }
                // S6d: a drag shows its icon and ends with a drop.
                | MessageInternal::WindowStartDrag { .. }
                | MessageInternal::DragAnswer { .. }
                | MessageInternal::DragDropped { .. }
                | MessageInternal::WindowCreateToplevel { .. }
                | MessageInternal::WindowCreateTransient { .. }
                // G6: a privileged window appearing or being raised.
                | MessageInternal::WindowOpenSettings { .. }
                | MessageInternal::WindowOpenStore { .. }
                | MessageInternal::WindowOpenAbout { .. }
                | MessageInternal::WindowOpenMonitor { .. }
                // A8 phase 2b: a window starting its closing fade.
                | MessageInternal::WindowDismissSelf { .. }
                // A8 phase 3: a popup appearing, moving or going away is a
                // visible change to the scene.
                | MessageInternal::WindowCreatePopup { .. }
                | MessageInternal::PopupViewRef { .. }
                | MessageInternal::TileContentPresented { .. }
                // E3: a tick may start a slide.
                | MessageInternal::AutohideTick { .. }
                | MessageInternal::PopupContentPresented { .. }
                | MessageInternal::PopupReposition { .. }
                | MessageInternal::PopupClosed { .. }
                | MessageInternal::PopupDismissRequested { .. }
                // E1: a shell surface appearing or dying changes the work area
                // and the scene, so both open a frame. The relaunch timer does
                // not -- it only starts a component.
                | MessageInternal::ShellSurfaceViewRef { .. }
                | MessageInternal::ShellSurfaceDied { .. }
                // G3: a configuration change restyles chrome and can relayout.
                | MessageInternal::ConfigUpdated { .. }
                | MessageInternal::ThemeUpdated { .. }
                | MessageInternal::FontSetChanged(_)
                | MessageInternal::ParentLayoutChanged(_)
        )
    }
}
