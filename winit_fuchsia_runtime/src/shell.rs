// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! A8 phase 4a (E2a): the bridge between a shell client's iced code and the
//! runtime's `fuchsia_async` worker.
//!
//! **Why one is needed at all.** This process has two executors. iced's
//! `update`/`view` run on the main thread and its `Subscription`s and `Task`s
//! on a 1-worker **tokio** runtime; every FIDL proxy lives on a worker thread
//! running a `fuchsia_async::LocalExecutor`, created by
//! [`crate::bootstrap`]. They cannot be merged: a FIDL proxy makes progress
//! only when a fasync executor polls it, because it registers a Zircon handle
//! waiter with that executor's port.
//!
//! **Tokio can await a channel perfectly well; it only cannot await a Zircon
//! handle.** That single sentence is the whole of the problem and the whole of
//! the fix -- two channels, no new threads:
//!
//! ```text
//!   iced (main + tokio)                    Fuchsia (fasync worker)
//!   shell::request(..)  ------------------>  RuntimeMessage::Shell(..)
//!                                                  |  FIDL here
//!   Subscription over shell::events()  <-----  ShellEvent
//! ```
//!
//! The outbound half is a generalisation of a path `crate::popup::open`
//! already takes on every menu press. The inbound half is new, and is a
//! `Subscription` rather than `EventLoopProxy::wake_up()` -- both exist, but a
//! subscription hands the application an ordinary `Message` and needs no
//! `Task` plumbing at the call site.

use futures::channel::mpsc;
use futures::{Stream, StreamExt};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What this process is hosting.
///
/// The runtime had no notion of this before phase 4a, so `bootstrap()` started
/// the **window** pump set for a panel: `WatchFocused` and `WatchState` were
/// then correctly rejected for a koid that is not a window, and the retry loop
/// burned its whole budget -- 100 attempts at 100 ms, twice, so 200 rejected
/// FIDL round trips over ten seconds on every panel launch.
///
/// The rejections were right. A shell surface has no focus and no window
/// state, and E0 rejects rather than parks so no responder leaks. The
/// **retry** was the bug, because the koid it waits on will never resolve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceRole {
    /// An ordinary application window: the full pump set.
    #[default]
    Window,
    /// A panel, dock or other E1 shell surface: pointer, keyboard and layout
    /// only. A8 phase 3 made the same distinction for popups
    /// (`start_popup_pumps`); this gives it a name, and an applet will be its
    /// third caller.
    ShellSurface,
}

/// Something a shell client wants the fasync worker to do. (`PartialEq`
/// only: E6's FIDL table is not `Eq`.)
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Start (or restart) a `WindowManager.WatchWorkspaces` hanging-get loop.
    /// Answers arrive as [`ShellEvent::Workspaces`] until the channel closes.
    WatchWorkspaces,
    /// A12: start a `WindowManager.WatchLayout` loop; answers arrive as
    /// [`ShellEvent::Layout`].
    WatchLayout,
    /// A12b: `WindowManager.SetLayout`: this installed layout, by xkb name.
    SetLayout { name: String },
    /// Launch the app `id` through `camellia.apps.Launcher` (P1a §9): the
    /// app host starts it, named with its id, or brings it forward.
    Launch { id: String },
    /// G6: open (or raise) the Settings application through the privileged
    /// `WindowManager.OpenSettings` -- the window manager launches it into
    /// its own collection, which is the only place the settings managers are
    /// offered.
    OpenSettings,
    /// P5: open (or raise) the Store, as `OpenSettings` does Settings.
    OpenStore,
    /// M1: open (or raise) the System Monitor, as `OpenSettings` does
    /// Settings.
    OpenMonitor,
    /// Open (or raise) the About Camellia window.
    OpenAbout,
    /// A8 phase 4b, F0: start the applet `name` -- a **static child** of
    /// this component, its URL and its capabilities the manifest's -- and
    /// embed its view as a child viewport of this window. The answers are
    /// [`ShellEvent::AppletReady`] and [`ShellEvent::AppletGone`].
    /// F8: or, with [`AppletSource::App`], the applet of the installed app
    /// whose id `name` is, which the app host starts in the user layer
    /// (`camellia.apps.AppletHost.EmbedApplet`). SEC3 §7: `window` is the
    /// koid of the window to embed it in (a popup of this process, the bar's
    /// overflow); `None` is the main window. It is placed, and its popups
    /// anchored, in that window.
    EmbedApplet { name: String, source: AppletSource, window: Option<u64> },
    /// F0: take the applet `name` down: its viewport goes, every task its
    /// embedding started ends, and its component is stopped. No
    /// `AppletGone` follows: the caller asked for it.
    RemoveApplet { name: String },
    /// E3: start a `WindowManager.WatchWindows` loop; answers arrive as
    /// [`ShellEvent::Windows`], every window on every workspace in stacking
    /// order.
    WatchWindows,
    /// E3: `WindowManager.Activate` -- focus, raise, un-minimize, switch
    /// workspace. What a dock click means.
    Activate { id: u64 },
    /// E3: `WindowManager.Minimize`.
    Minimize { id: u64 },
    /// F6: `WindowManager.SwitchWorkspace` -- the panel's workspace
    /// indicator. Out-of-range indices are ignored by the window manager.
    SwitchWorkspace { index: u32 },
    /// E3: `WindowManager.Close`.
    CloseWindow { id: u64 },
    /// E4: `WindowManager.ToggleShellSurface` -- what the dock's launcher
    /// button and the panel's Launcher row send.
    ToggleShellSurface { name: String },
    /// E4: `WindowManager.SetShellSurfaceVisible` -- what the launcher sends
    /// about itself after a launch.
    SetShellSurfaceVisible { name: String, visible: bool },
    /// E4: start a `WindowSelf.WatchShellVisible` loop on this window's own
    /// koid; answers arrive as [`ShellEvent::ShellVisible`].
    WatchShellVisible,
    /// E3: `WindowSelf.SetShellSize`, in **device** pixels -- the caller
    /// converts, as with `PlaceApplet`; [`set_shell_size`] does it for a
    /// logical size.
    SetShellSize { width: u32, height: u32 },
    /// Move/resize an embedded applet, in **device** pixels.
    ///
    /// Device, not logical, for the same reason `popup::Positioner` converts:
    /// Flatland places in display coordinates while everything an application
    /// can measure is logical. Here the caller converts, because the rect
    /// comes from a widget measurement it already has to scale.
    PlaceApplet { name: String, x: i32, y: i32, width: u32, height: u32 },
    /// E6: `WindowSelf.SetShellProperties` for this shell surface -- its own
    /// layer, anchor, margin, zone, keyboard and pointer modes, visibility,
    /// within what its entry grants. Sizes logical. The answer comes back as
    /// [`ShellEvent::ShellProperties`]. (The FIDL table is plain data: no
    /// handle crosses to the application's executor.)
    SetShellProperties(fidl_camellia_window::ShellProperties),
    /// F7: a `camellia.accounts.Session` verb -- what the system menu sends.
    /// A refusal comes back as [`ShellEvent::SessionRefused`]; success has
    /// no event (the curtain, or the device going down, is the answer).
    Session(SessionVerb),
}

/// F7: the system menu's session and power verbs, without the FIDL types
/// crossing to the application's executor. `force` closes apps that
/// declined to close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionVerb {
    Lock,
    Logout { force: bool },
    Restart { force: bool },
    PowerOff { force: bool },
}

impl SessionVerb {
    /// The same verb, forced: what "... Anyway" sends. `Lock` closes no app
    /// and has no forced form, so it stays itself -- an identity rather
    /// than an `Option`, because the only caller (the menu's "Anyway" row)
    /// never offers it for `Lock` (`menu::refusal_page`).
    pub fn forced(self) -> SessionVerb {
        match self {
            SessionVerb::Lock => SessionVerb::Lock,
            SessionVerb::Logout { .. } => SessionVerb::Logout { force: true },
            SessionVerb::Restart { .. } => SessionVerb::Restart { force: true },
            SessionVerb::PowerOff { .. } => SessionVerb::PowerOff { force: true },
        }
    }
}

/// F0: why an applet is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppletGoneReason {
    /// Its view closed (it crashed, or dropped its view).
    ViewClosed,
    /// Its component stopped (`ExecutionController.OnStop`): it exited.
    Stopped,
    /// It could not be started or embedded.
    Failed(String),
    /// F8: it did not present within [`APPLET_PRESENT_TIMEOUT`] of being
    /// embedded, and was retired: a hung applet cannot hold its slot.
    TimedOut,
    /// F8: the app host refused it (not granted, not an applet, nobody
    /// logged in); not worth retrying until something changes.
    Refused(String),
}

/// F8: where an applet comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppletSource {
    /// A static child of this component (F0).
    Child,
    /// An installed app's applet, started by the app host.
    App,
}

/// F8: how long an applet has to present its first frame (generous: a
/// libcosmic applet's first frame takes seconds on FEMU).
pub const APPLET_PRESENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// An applet's run: what ends it, and what says it ended.
enum AppletRun {
    /// F0: `Controller.Start`'s; `Stop` ends it, `OnStop` reports it.
    Child(fidl_fuchsia_component::ExecutionControllerProxy),
    /// F8: the app host's; dropping it ends the applet, its closing reports
    /// the applet gone.
    App(fidl_camellia_apps::AppletControllerProxy),
}

/// F7: why a [`SessionVerb`] did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionRefusal {
    /// An app declined to close (unsaved work); the session continues. The
    /// apps that agreed have closed (`WindowManager.CloseApps`).
    AppsStillOpen,
    /// Anything else (logged; nothing for the user to do).
    Other,
}

/// E3: a window-management state, mirroring `camellia.window.WindowState`
/// without the FIDL type crossing to the application's executor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowState {
    Normal,
    Minimized,
    Maximized,
    Fullscreen,
    Snapped,
}

/// E3: one window as `WatchWindows` reports it. Plain data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSummary {
    pub id: u64,
    pub title: String,
    /// The app id (P1a: `org.camelliadesktop.CosmicGallery`), or the component
    /// URL's resource leaf for an element launched without one.
    pub app_id: String,
    pub state: WindowState,
    pub workspace: u32,
    pub focused: bool,
    pub attention: bool,
}

/// Something the worker learned that the application should know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    Workspaces {
        count: u32,
        active: u32,
    },
    /// E3: every window, bottom to top in stacking order, inactive
    /// workspaces first.
    Windows(Vec<WindowSummary>),
    /// E4: this toggleable shell surface was shown (`true`) or hidden.
    ShellVisible(bool),
    /// A12: the active keyboard layout (`"gr"`, `"GR"`) and the installed order.
    Layout {
        name: String,
        label: String,
        order: Vec<String>,
    },
    /// A `Launch` finished. `error` is `None` on success.
    Launched {
        id: String,
        error: Option<String>,
    },
    /// An applet's view resolved and has presented content.
    AppletReady {
        name: String,
    },
    /// An applet's view or process went away, or it never started. Not sent
    /// for a [`Request::RemoveApplet`].
    AppletGone {
        name: String,
        reason: AppletGoneReason,
    },
    /// E6: the answer to a [`Request::SetShellProperties`]: `Ok`, or why
    /// not (`NOT_GRANTED`, ...), which changed nothing.
    ShellProperties(Result<(), fidl_camellia_window::ShellPropertiesError>),
    /// F7: a [`Request::Session`] was refused.
    SessionRefused {
        verb: SessionVerb,
        why: SessionRefusal,
    },
    /// BR1: a button went down inside this interactive child viewport
    /// ([`embed_interactive_child_viewport`]); the press itself went to the
    /// child. The app's cue that the child now has the keyboard.
    ChildViewportPressed {
        name: String,
    },
}

static RUNTIME_TX: OnceLock<mpsc::UnboundedSender<crate::window_loop::RuntimeMessage>> =
    OnceLock::new();

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<ShellEvent>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<ShellEvent>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn outbox() -> &'static Mutex<Option<mpsc::UnboundedSender<ShellEvent>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<ShellEvent>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

/// Called once at bring-up, from the worker's side of the bootstrap.
pub(crate) fn register_runtime(tx: mpsc::UnboundedSender<crate::window_loop::RuntimeMessage>) {
    let _ = RUNTIME_TX.set(tx);
    let (etx, erx) = mpsc::unbounded();
    *outbox().lock().unwrap() = Some(etx);
    *inbox().lock().unwrap() = Some(erx);
}

/// S3.5: send the worker's loop a message from any thread.
pub(crate) fn send(message: crate::window_loop::RuntimeMessage) -> Result<(), String> {
    let tx = RUNTIME_TX.get().ok_or("the Camellia runtime is not running")?;
    tx.unbounded_send(message).map_err(|e| format!("runtime loop is gone: {e}"))
}

/// Push an event toward the application. Worker side.
pub(crate) fn emit(event: ShellEvent) {
    let guard = outbox().lock().unwrap();
    if let Some(tx) = guard.as_ref() {
        let _ = tx.unbounded_send(event);
    }
}

/// G6: a job for the fasync worker -- a `Send` closure that, once on the
/// worker, builds the (non-`Send`) future that does the FIDL work.
pub type WorkerJob =
    Box<dyn FnOnce() -> futures::future::LocalBoxFuture<'static, ()> + Send + 'static>;

/// G6: run `f` on the fasync worker. The general form of [`request`], for an
/// application whose FIDL needs are its own (the Settings app's managers)
/// rather than one of the shell verbs above. `f` runs on the worker and
/// returns the future to drive there; capture a `oneshot::Sender` to answer.
///
/// The rule this exists for (E2a): tokio can await a channel perfectly well,
/// it only cannot await a Zircon handle -- so the handle never leaves the
/// worker, and only the answer crosses.
pub fn run_on_worker<F, Fut>(f: F) -> Result<(), String>
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    let tx = RUNTIME_TX.get().ok_or("the Camellia runtime is not running")?;
    let job: WorkerJob = Box::new(move || Box::pin(f()));
    tx.unbounded_send(crate::window_loop::RuntimeMessage::Run(job))
        .map_err(|e| format!("runtime loop is gone: {e}"))
}

/// P7c: run one FIDL call on the worker and get its answer back as a
/// future any executor can await (iced's `Task::perform`): the one helper the
/// apps share instead of each wiring a oneshot by hand. `f` builds the call's
/// future on the worker, where Zircon handles live.
pub fn call_on_worker<T, F, Fut>(
    f: F,
) -> impl std::future::Future<Output = Result<T, String>> + Send + 'static
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, String>> + 'static,
{
    let (tx, rx) = futures::channel::oneshot::channel::<Result<T, String>>();
    let started = run_on_worker(move || async move {
        let _ = tx.send(f().await);
    });
    async move {
        started?;
        rx.await.unwrap_or_else(|_| Err("the worker dropped the call".into()))
    }
}

/// F0: a future any executor can await (iced's `Task::perform`) that
/// completes after `duration`, timed by the worker's fasync clock -- the
/// application's executor has no Zircon timer of its own. Completes at once
/// if the runtime is not running.
pub fn delay(
    duration: std::time::Duration,
) -> impl std::future::Future<Output = ()> + Send + 'static {
    let nanos = i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX);
    let timer = call_on_worker(move || async move {
        fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_nanos(nanos)).await;
        Ok(())
    });
    async move {
        let _ = timer.await;
    }
}

/// Ask the worker to do something. Non-blocking, unlike `popup::open` -- every
/// request here has an answer that arrives later, so there is nothing to wait
/// for.
pub fn request(request: Request) -> Result<(), String> {
    let tx = RUNTIME_TX.get().ok_or("the Camellia runtime is not running")?;
    tx.unbounded_send(crate::window_loop::RuntimeMessage::Shell(request))
        .map_err(|e| format!("runtime loop is gone: {e}"))
}

/// The event stream, for `iced::Subscription::run`.
///
/// **It borrows the receiver on each poll rather than owning it**, and that is
/// the load-bearing detail. iced recreates a `Subscription` whenever its
/// identity changes; a stream that had *moved* the receiver would leave the
/// recreated one empty while events kept arriving in a receiver nobody held --
/// an application that works until something unrelated changes its
/// subscription set, which is the worst failure shape available. Borrowing
/// makes recreation free and the queue survive.
///
/// No `await` is held across the lock, so it cannot deadlock.
pub fn events() -> impl Stream<Item = ShellEvent> {
    futures::stream::poll_fn(|cx| {
        let mut guard = match inbox().lock() {
            Ok(g) => g,
            // A poisoned lock means a panic while draining; ending the stream
            // is better than propagating the panic into iced's executor.
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            // Before `register_runtime`. Pending rather than Ready(None): the
            // subscription must not terminate permanently just because it was
            // polled early.
            None => std::task::Poll::Pending,
        }
    })
}

/// One embedded applet: its Flatland objects, its pointer path, and the
/// owners of its work.
struct Applet {
    transform_id: fidl_fuchsia_ui_composition::TransformId,
    content_id: fidl_fuchsia_ui_composition::ContentId,
    placed: Option<(i32, i32, u32, u32)>,
    /// A8 phase 4c: the queue into this applet's injector, once its view has
    /// resolved and the device is registered. `None` means *not deliverable*,
    /// which the router reads as "this rectangle does not capture" -- a
    /// placeholder that cannot be clicked, rather than a hole that eats
    /// presses (§24.4).
    inject: Option<mpsc::UnboundedSender<fidl_fuchsia_ui_pointerinjector::Event>>,
    /// A8 phase 4d, SEC2b: the applet's own view, so its placement can be
    /// declared to the window manager and a popup anchored to it -- by its
    /// `ViewRef` (a duplicate of what `GetViewRef` gave), the proof the
    /// declaration and its withdrawal carry.
    view_ref: Option<fidl_fuchsia_ui_views::ViewRef>,
    /// F0: which embedding this is. A task of an earlier embedding of the
    /// same name finds a different number and leaves this one alone.
    embedding: u64,
    /// F0 / DEBT14: every task this embedding started -- the view watcher,
    /// the injector queue, the hosted declaration, the execution events.
    /// Retiring the applet cancels them all.
    scope: fuchsia_async::Scope,
    /// F0: the applet's run; retiring it ends it (`AppletRun`).
    run: AppletRun,
    /// The host's Flatland session and window, to take the viewport down.
    flatland: fidl_fuchsia_ui_composition::FlatlandProxy,
    /// SEC3 §4: an installed app's (F8), declared so to the window manager,
    /// which bounds its popups.
    installed: bool,
    host_koid: u64,
}

fn applets() -> &'static Mutex<HashMap<String, Applet>> {
    static A: OnceLock<Mutex<HashMap<String, Applet>>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A8 phase 4c / BR8: per-window pointer routing state, keyed by host `koid`.
///
/// Global map for the same reason `applets()` is: the decoder runs on the
/// worker's input pump and placements arrive on the worker's request handler.
struct WindowPointerState {
    router: crate::applet_input::Router,
    /// BR1: whether the previous routed sample on this window had a button
    /// down, so a press in a child viewport is reported once, on its edge.
    last_pressed: bool,
    /// BR8: the most recent routed mouse sample on this window, so
    /// `set_child_viewport_covered` can synthesize `REMOVE` immediately if the
    /// pointer was hovering the covered child.
    last_sample: Option<MouseSample>,
}

impl WindowPointerState {
    fn new() -> Self {
        Self { router: crate::applet_input::Router::new(), last_pressed: false, last_sample: None }
    }
}

fn window_pointers() -> &'static Mutex<HashMap<u64, WindowPointerState>> {
    static MAP: OnceLock<Mutex<HashMap<u64, WindowPointerState>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The applets and interactive child viewports on `koid` that can actually be
/// delivered to right now.
fn deliverable(koid: u64) -> std::collections::HashSet<String> {
    let mut live = std::collections::HashSet::new();
    if koid == crate::views::main_koid() {
        live.extend(
            applets()
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, a)| a.inject.is_some())
                .map(|(name, _)| name.clone()),
        );
    }
    // BR1/BR8: interactive child viewports hosted by `koid`.
    live.extend(
        child_viewports()
            .lock()
            .unwrap()
            .iter()
            .filter(|((host, _), v)| *host == koid && v.inject.is_some() && !v.covered)
            .map(|((_, name), _)| name.clone()),
    );
    live
}

/// Route one decoded mouse sample for window `koid`, in that surface's own
/// view coordinates.
///
/// Returns `true` when the sample was delivered to an applet or interactive
/// child viewport, in which case the caller must **not** also turn it into a
/// toolkit event: a press cannot belong to two views at once.
pub(crate) fn route_mouse(koid: u64, sample: &MouseSample) -> bool {
    use crate::applet_input::Target;
    let live = deliverable(koid);
    let (step, pressed_edge) = {
        let mut map = window_pointers().lock().unwrap();
        let state = map.entry(koid).or_insert_with(WindowPointerState::new);
        state.last_sample = Some(*sample);
        let step = state.router.route(sample.x, sample.y, sample.pressed, &live);
        let was_pressed = state.last_pressed;
        state.last_pressed = sample.pressed;
        (step, sample.pressed && !was_pressed)
    };
    // BR1: a press that starts in an interactive child viewport is the app's
    // cue that the child now has the keyboard. Reported once, on its edge,
    // whichever branch below delivers the sample.
    if pressed_edge {
        if let Target::Applet(name) = &step.target {
            if is_child_viewport(koid, name) {
                emit(ShellEvent::ChildViewportPressed { name: name.clone() });
            }
        }
    }
    if let Some(name) = &step.left {
        // A `REMOVE` ends the stream and clears any button the applet believes
        // is held -- G4's rule, inherited by using the same event builder.
        send_event(koid, name, build_event(sample, pi::EventPhase::Remove));
    }
    if let Some(name) = &step.entered {
        send_event(koid, name, build_event(sample, pi::EventPhase::Add));
        return true;
    }
    match step.target {
        Target::Applet(name) => {
            send_event(koid, &name, build_event(sample, pi::EventPhase::Change));
            true
        }
        Target::Surface => false,
    }
}

/// One decoded sample, in the hosting surface's view coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MouseSample {
    pub timestamp: i64,
    pub x: f32,
    pub y: f32,
    pub pressed_mask: u64,
    pub pressed: bool,
    /// F5: the wheel, passed on as it came (an applet may scroll: the audio
    /// applet steps the volume).
    pub scroll: Scroll,
}

/// The wheel fields of one sample, as `fuchsia.ui.pointer` reported them.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Scroll {
    pub v: Option<i64>,
    pub h: Option<i64>,
    pub v_physical_pixel: Option<f64>,
    pub h_physical_pixel: Option<f64>,
    pub is_precision: Option<bool>,
}

impl MouseSample {
    fn pressed_buttons(&self) -> Vec<u8> {
        (0..64u8).filter(|b| self.pressed_mask & (1 << b) != 0).collect()
    }
}

use fidl_fuchsia_ui_pointerinjector as pi;

/// The wheel range an applet's injector declares (F5).
const APPLET_SCROLL_RANGE: fidl_fuchsia_input::Axis = fidl_fuchsia_input::Axis {
    range: fidl_fuchsia_input::Range { min: -1000, max: 1000 },
    unit: fidl_fuchsia_input::Unit { type_: fidl_fuchsia_input::UnitType::None, exponent: 0 },
};

/// Build one injectable event. The position is passed through untouched: the
/// injector's viewport is declared in this surface's own view space with an
/// identity transform, and the sample is already in it (§24.2).
fn build_event(sample: &MouseSample, phase: pi::EventPhase) -> pi::Event {
    pi::Event {
        timestamp: Some(sample.timestamp),
        data: Some(pi::Data::PointerSample(pi::PointerSample {
            pointer_id: Some(0),
            phase: Some(phase),
            position_in_viewport: Some([sample.x, sample.y]),
            pressed_buttons: Some(if phase == pi::EventPhase::Remove {
                Vec::new()
            } else {
                sample.pressed_buttons()
            }),
            scroll_v: sample.scroll.v,
            scroll_h: sample.scroll.h,
            scroll_v_physical_pixel: sample.scroll.v_physical_pixel,
            scroll_h_physical_pixel: sample.scroll.h_physical_pixel,
            is_precision_scroll: sample.scroll.is_precision,
            ..Default::default()
        })),
        ..Default::default()
    }
}

fn send_event(koid: u64, name: &str, event: pi::Event) {
    if koid == crate::views::main_koid() {
        let guard = applets().lock().unwrap();
        if let Some(tx) = guard.get(name).and_then(|a| a.inject.as_ref()) {
            let _ = tx.unbounded_send(event);
            return;
        }
    }
    // BR1/BR8: an interactive child viewport hosted by `koid`.
    if let Some(tx) = child_viewports()
        .lock()
        .unwrap()
        .get(&(koid, name.to_string()))
        .and_then(|v| v.inject.as_ref())
    {
        let _ = tx.unbounded_send(event);
    }
}

/// BR1: whether `(koid, name)` is an interactive child viewport (not an applet).
fn is_child_viewport(koid: u64, name: &str) -> bool {
    child_viewports().lock().unwrap().get(&(koid, name.to_string())).is_some_and(|v| v.interactive)
}

/// Register a pointer injector for one applet, and start the task that drains
/// its queue.
///
/// **Eager, unlike G4's lazy per-sample registration.** A panel has a handful
/// of long-lived applets rather than a churning window set, so there is
/// nothing for a device ledger to do. Injects are serialised through one task
/// because `Device.Inject` has a reply and the decoder is synchronous -- a
/// task per sample would let a release overtake its press.
async fn register_injector(
    name: &str,
    context: &fidl_fuchsia_ui_views::ViewRef,
    target: fidl_fuchsia_ui_views::ViewRef,
    extents: (f32, f32),
) -> Result<(), anyhow::Error> {
    let device = register_device(context, target, extents).await?;
    let (tx, mut rx) = mpsc::unbounded::<pi::Event>();
    let scope = {
        let mut guard = applets().lock().unwrap();
        let Some(applet) = guard.get_mut(name) else { return Ok(()) };
        applet.inject = Some(tx);
        applet.scope.to_handle()
    };
    let owned = name.to_string();
    // DEBT14: the applet's own scope -- the queue ends with the applet.
    scope.spawn_local(async move {
        while let Some(event) = rx.next().await {
            if let Err(e) = device.inject(vec![event]).await {
                log::warn!("F1: inject into applet {owned} failed: {e:?}");
                if let Some(applet) = applets().lock().unwrap().get_mut(&owned) {
                    applet.inject = None;
                }
                return;
            }
        }
    });
    log::info!("F1: pointer injector registered for applet {name}");
    Ok(())
}

/// BR1: the mouse this window's samples come from, as the first event of its
/// stream described it (`MouseEvent.device_info`).
static MOUSE_DEVICE: Mutex<Option<fidl_fuchsia_ui_pointer::MouseDeviceInfo>> = Mutex::new(None);

/// BR8: tasks waiting for the first mouse device info (replaces the 100 ms
/// polling loop).
static MOUSE_DEVICE_WAITERS: Mutex<Vec<futures::channel::oneshot::Sender<()>>> =
    Mutex::new(Vec::new());

pub(crate) fn note_mouse_device(info: &fidl_fuchsia_ui_pointer::MouseDeviceInfo) {
    *MOUSE_DEVICE.lock().unwrap() = Some(info.clone());
    let waiters = std::mem::take(&mut *MOUSE_DEVICE_WAITERS.lock().unwrap());
    for tx in waiters {
        let _ = tx.send(());
    }
}

fn mouse_device() -> Option<fidl_fuchsia_ui_pointer::MouseDeviceInfo> {
    MOUSE_DEVICE.lock().unwrap().clone()
}

/// Wait until [`note_mouse_device`] has recorded a mouse, waking immediately
/// when the first mouse sample arrives.
async fn wait_for_mouse_device() {
    let rx = {
        let _dev = MOUSE_DEVICE.lock().unwrap();
        if _dev.is_some() {
            return;
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        MOUSE_DEVICE_WAITERS.lock().unwrap().push(tx);
        rx
    };
    let _ = rx.await;
}

/// Register one mouse injector device: `target` inside `context`, which has
/// already decided the sample is the target's (applets, A8 §24; BR1's
/// interactive child viewports).
///
/// The device is declared as the real mouse is, once known: its buttons in
/// their priority order (the first is the primary button), and its ranges.
/// Before any sample, the wheel ranges are the wide pass-through ones (F5)
/// and no buttons are declared, which an applet's runtime tolerates.
async fn register_device(
    context: &fidl_fuchsia_ui_views::ViewRef,
    target: fidl_fuchsia_ui_views::ViewRef,
    extents: (f32, f32),
) -> Result<pi::DeviceProxy, anyhow::Error> {
    use fuchsia_component::client::connect_to_protocol;
    let mouse = mouse_device();
    let registry = connect_to_protocol::<pi::RegistryMarker>()?;
    let (device, device_server) = fidl::endpoints::create_proxy::<pi::DeviceMarker>();
    let context = fuchsia_scenic::duplicate_view_ref(context)?;
    let config = pi::Config {
        device_id: Some(next_applet_device_id()),
        device_type: Some(pi::DeviceType::Mouse),
        context: Some(pi::Context::View(context)),
        target: Some(pi::Target::View(target)),
        viewport: Some(pi::Viewport {
            extents: Some([[0.0, 0.0], [extents.0, extents.1]]),
            viewport_to_context_transform: Some(IDENTITY_MAT3),
            ..Default::default()
        }),
        // The panel has already decided which view this sample is for, exactly
        // as the window manager decided it was for the panel. A second hit
        // test could only disagree.
        dispatch_policy: Some(pi::DispatchPolicy::ExclusiveTarget),
        // F5: Scenic drops a sample's wheel unless the injector declared a
        // range for it (`mouse_injector.cc`). The values are passed through
        // as the panel received them, so the range is a declaration, not a
        // scale: wide, unitless.
        scroll_v_range: Some(
            mouse.as_ref().and_then(|m| m.scroll_v_range).unwrap_or(APPLET_SCROLL_RANGE),
        ),
        scroll_h_range: Some(
            mouse.as_ref().and_then(|m| m.scroll_h_range).unwrap_or(APPLET_SCROLL_RANGE),
        ),
        buttons: mouse.as_ref().and_then(|m| m.buttons.clone()),
        relative_motion_range: mouse.as_ref().and_then(|m| m.relative_motion_range),
        ..Default::default()
    };
    registry.register(config, device_server).await?;
    Ok(device)
}

/// Column-major identity, the `Mat3` `Viewport.viewport_to_context_transform`
/// wants.
const IDENTITY_MAT3: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

fn next_applet_device_id() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(9_000);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Flatland ids for applet objects.
///
/// A **disjoint high range**, deliberately: the surface pool allocates content
/// ids from 100 upward and advances by 16 on every rebuild
/// (`window_loop.rs:247`), with no shared allocator to ask. One million is far
/// enough away that a session cannot reach it, and a collision would be a
/// silently wrong picture rather than an error.
fn next_applet_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1_000_000);
    NEXT.fetch_add(2, std::sync::atomic::Ordering::Relaxed)
}

/// Serve one [`Request`] on the fasync worker.
///
/// DEBT14: each task has an owner (`scope.rs`). Requests whose work outlives
/// any one window (a `WatchWorkspaces` loop runs for the life of the
/// process) belong to the runtime's `shell` scope; a request about this
/// window (`WatchShellVisible`) to the window's own, `window_scope`; an
/// applet's work to the applet's.
pub(crate) fn handle(
    request: Request,
    flatland: Option<fidl_fuchsia_ui_composition::FlatlandProxy>,
    koid: u64,
    host: Option<(fidl_fuchsia_ui_views::ViewRef, (f32, f32))>,
    window_scope: Option<fuchsia_async::ScopeHandle>,
) {
    let shell = crate::scope::shell();
    match request {
        Request::WatchWorkspaces => {
            shell.spawn_local(watch_workspaces());
        }
        Request::WatchWindows => {
            shell.spawn_local(watch_windows());
        }
        Request::Activate { id } => {
            shell.spawn_local(window_verb("Activate", id, |p, id| p.activate(id)));
        }
        Request::Minimize { id } => {
            shell.spawn_local(window_verb("Minimize", id, |p, id| p.minimize(id)));
        }
        Request::CloseWindow { id } => {
            shell.spawn_local(window_verb("Close", id, |p, id| p.close(id)));
        }
        Request::SwitchWorkspace { index } => {
            shell.spawn_local(surface_verb("SwitchWorkspace", move |p| async move {
                p.switch_workspace(index).await
            }));
        }
        Request::SetShellSize { width, height } => set_shell_size_now(koid, width, height),
        Request::ToggleShellSurface { name } => {
            shell.spawn_local(surface_verb("ToggleShellSurface", move |p| async move {
                p.toggle_shell_surface(&name).await
            }));
        }
        Request::SetShellSurfaceVisible { name, visible } => {
            shell.spawn_local(surface_verb("SetShellSurfaceVisible", move |p| async move {
                p.set_shell_surface_visible(&name, visible).await
            }));
        }
        Request::WatchShellVisible => {
            // This window's: the watch ends with the window it watches.
            window_scope.unwrap_or(shell).spawn_local(watch_shell_visible(koid));
        }
        Request::WatchLayout => {
            shell.spawn_local(watch_layout());
        }
        Request::SetLayout { name } => {
            shell.spawn_local(set_layout(name));
        }
        Request::Launch { id } => {
            shell.spawn_local(launch(id));
        }
        Request::OpenSettings => {
            shell.spawn_local(open_settings());
        }
        Request::OpenStore => {
            shell.spawn_local(open_store());
        }
        Request::OpenMonitor => {
            shell.spawn_local(open_monitor());
        }
        Request::OpenAbout => {
            shell.spawn_local(open_about());
        }
        Request::Session(verb) => {
            shell.spawn_local(session_verb(verb));
        }
        Request::SetShellProperties(properties) => {
            // This window's: it asks about itself, and ends with it.
            window_scope.unwrap_or(shell).spawn_local(set_shell_properties(koid, properties));
        }
        Request::EmbedApplet { name, source, window: _ } => {
            let Some(flatland) = flatland else {
                emit(ShellEvent::AppletGone {
                    name,
                    reason: AppletGoneReason::Failed("no Flatland session yet".into()),
                });
                return;
            };
            shell.spawn_local(embed_applet(name, source, flatland, koid, host));
        }
        Request::RemoveApplet { name } => {
            if retire_applet(&name, None) {
                log::info!("F0: applet {name} removed");
            }
        }
        Request::PlaceApplet { name, x, y, width, height } => {
            // SEC3 §7: in the window it was embedded in, whichever asks.
            place_applet(&name, x, y, width, height);
        }
    }
}

/// Position an applet's viewport. Synchronous: Flatland calls are pipelined
/// and only take effect on the next `Present()`, which the redraw below asks
/// for.
fn place_applet(name: &str, x: i32, y: i32, width: u32, height: u32) {
    let mut guard = applets().lock().unwrap();
    let Some(applet) = guard.get_mut(name) else { return };
    let (flatland, koid) = (applet.flatland.clone(), applet.host_koid);
    let want = (x, y, width.max(1), height.max(1));
    if applet.placed == Some(want) {
        return;
    }
    let _ = flatland.set_translation(&applet.transform_id, &fidl_fuchsia_math::Vec_ { x, y });
    let _ = flatland.set_viewport_properties(
        &applet.content_id,
        &fidl_fuchsia_ui_composition::ViewportProperties {
            logical_size: Some(fidl_fuchsia_math::SizeU { width: want.2, height: want.3 }),
            ..Default::default()
        },
    );
    applet.placed = Some(want);
    drop(guard);
    // A8 phase 4c: the hit rectangle and the drawn rectangle are the same
    // number, set in the same place, so they cannot drift.
    route_rect(koid, name, want);
    // A8 phase 4d: and tell the window manager, which is the only way a popup
    // can be anchored to a view it has never heard of. Same rectangle, same
    // call site, so what the applet draws in, what a press hits and what a
    // menu hangs under cannot disagree.
    declare_hosted(name, koid);
    // **Flatland acts only on `Present()`** -- the same rule A8 phase 3 paid
    // for when a popup's viewport never linked. The runtime presents when it
    // renders, so ask it to.
    request_redraw(koid);
}

/// Declare an applet's placement to the window manager, so
/// `WindowSelf.CreatePopup` can resolve the applet's own view as a parent.
///
/// A no-op until both halves are known: the placement comes from iced's layout
/// and the koid from the view resolving, on channels with no ordering between
/// them, so whichever arrives second makes the call.
fn declare_hosted(name: &str, host_koid: u64) {
    let (view_ref, rect, installed) = {
        let guard = applets().lock().unwrap();
        let Some(applet) = guard.get(name) else { return };
        let view_ref =
            applet.view_ref.as_ref().and_then(|v| fuchsia_scenic::duplicate_view_ref(v).ok());
        match (view_ref, applet.placed) {
            (Some(v), Some(r)) => (v, r, applet.installed),
            _ => return,
        }
    };
    // SEC2b: the host is this process's own view, by its `ViewRef`.
    let Some(host) = crate::views::for_call(host_koid, "RegisterHostedSurface") else { return };
    let Some(scope) = applets().lock().unwrap().get(name).map(|a| a.scope.to_handle()) else {
        return;
    };
    // DEBT14: the applet's scope -- a declaration for an applet since
    // retired is never sent.
    scope.spawn_local(async move {
        let Some(proxy) = hosted_proxy(true) else { return };
        let r = fidl_fuchsia_math::RectU {
            x: rect.0.max(0) as u32,
            y: rect.1.max(0) as u32,
            width: rect.2,
            height: rect.3,
        };
        if let Err(e) = proxy.register_hosted_surface(view_ref, host, &r, installed).await {
            log::warn!("F1: RegisterHostedSurface failed: {e:?}");
            crate::wm_link::note_error("RegisterHostedSurface", &e);
        }
    });
}

/// H7: the one `WindowManager` connection the hosted-surface declarations
/// use, made by the first declaration. `connect` is false when withdrawing:
/// an applet's view closes when the window manager dies, and a fresh
/// connection then would deadlock the window manager's stop (wm_link.rs).
fn hosted_proxy(connect: bool) -> Option<fidl_camellia_window::WindowManagerProxy> {
    static PROXY: OnceLock<Mutex<Option<fidl_camellia_window::WindowManagerProxy>>> =
        OnceLock::new();
    let mut slot = PROXY.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if slot.is_none() && connect {
        match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
            Ok(p) => *slot = Some(p),
            Err(e) => log::warn!("F1: no WindowManager for hosted views: {e}"),
        }
    }
    slot.clone()
}

/// Withdraw a declaration: the applet's view has gone away. The window manager
/// dismisses anything anchored to it. Only on the existing connection: if the
/// window manager itself has gone there is nothing to withdraw from.
fn withdraw_hosted(view_ref: fidl_fuchsia_ui_views::ViewRef) {
    let Some(proxy) = hosted_proxy(false) else { return };
    // The runtime's `shell` scope, not the applet's: it is sent as the applet
    // is retired, and must outlive it.
    crate::scope::shell().spawn_local(async move {
        if let Err(e) = proxy.unregister_hosted_surface(view_ref).await {
            crate::wm_link::note_error("UnregisterHostedSurface", &e);
        }
    });
}

fn request_redraw(koid: u64) {
    if let Some(tx) = RUNTIME_TX.get() {
        let _ = tx.unbounded_send(crate::window_loop::RuntimeMessage::Window {
            koid,
            msg: crate::Message::RequestRedraw,
        });
    }
}

/// F0: the next embedding's number (see [`Applet::embedding`]).
fn next_embedding() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Start an applet and embed its view.
async fn embed_applet(
    name: String,
    source: AppletSource,
    flatland: fidl_fuchsia_ui_composition::FlatlandProxy,
    koid: u64,
    host: Option<(fidl_fuchsia_ui_views::ViewRef, (f32, f32))>,
) {
    // An applet already embedded under this name is retired first, so an
    // embed is idempotent and two embeddings never share a slot.
    retire_applet(&name, None);
    match embed_applet_inner(&name, source, &flatland, koid, host).await {
        Ok(()) => log::info!("F1: applet {name} embedded"),
        Err(EmbedError::Refused(why)) => {
            log::info!("F8: applet {name} refused: {why}");
            emit(ShellEvent::AppletGone { name, reason: AppletGoneReason::Refused(why) });
        }
        Err(EmbedError::Failed(e)) => {
            log::warn!("F1: applet {name} failed: {e:?}");
            emit(ShellEvent::AppletGone {
                name,
                reason: AppletGoneReason::Failed(format!("{e:#}")),
            });
        }
    }
}

/// Why an embedding did not happen.
enum EmbedError {
    /// F8: the app host said no.
    Refused(String),
    Failed(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for EmbedError {
    fn from(e: E) -> Self {
        EmbedError::Failed(e.into())
    }
}

/// Start an applet and give its view `token`: a static child (F0) through
/// `Realm`, or an installed app's (F8) through the app host.
async fn start_applet(
    name: &str,
    source: AppletSource,
    token: fidl_fuchsia_ui_views::ViewCreationToken,
) -> Result<AppletRun, EmbedError> {
    use fidl_fuchsia_component as fcomponent;
    use fidl_fuchsia_component_decl as fdecl;
    use fuchsia_component::client::connect_to_protocol;
    if source == AppletSource::App {
        // SEC3 §6: offered to the panel alone.
        let host = connect_to_protocol::<fidl_camellia_apps::AppletHostMarker>()?;
        let (controller, server) =
            fidl::endpoints::create_proxy::<fidl_camellia_apps::AppletControllerMarker>();
        return match host.embed_applet(name, token, server).await? {
            Ok(()) => Ok(AppletRun::App(controller)),
            Err(e) => Err(EmbedError::Refused(format!("{e:?}"))),
        };
    }
    // F0: the applet is a **static child** of this component (the panel's
    // manifest names its URL and offers it exactly its capabilities), and
    // this process owns its run: `Controller.Start` here, `Stop` when it is
    // removed. `Realm` is a framework capability; so is what it opens.
    let realm = connect_to_protocol::<fcomponent::RealmMarker>()?;
    let (controller, controller_server) =
        fidl::endpoints::create_proxy::<fcomponent::ControllerMarker>();
    realm
        .open_controller(
            &fdecl::ChildRef { name: name.to_string(), collection: None },
            controller_server,
        )
        .await?
        .map_err(|e| anyhow::anyhow!("OpenController: {e:?}"))?;
    let (execution, execution_server) =
        fidl::endpoints::create_proxy::<fcomponent::ExecutionControllerMarker>();
    // Already started is refused rather than adopted: the runtime takes one
    // `CreateView2` per process, so a running instance (a previous
    // embedding's, still stopping) could not give a new view. The caller's
    // relaunch tries again once it has stopped.
    controller
        .start(fcomponent::StartChildArgs::default(), execution_server)
        .await?
        .map_err(|e| anyhow::anyhow!("Start: {e:?}"))?;
    let (exposed, exposed_server) =
        fidl::endpoints::create_proxy::<fidl_fuchsia_io::DirectoryMarker>();
    controller
        .open_exposed_dir(exposed_server)
        .await?
        .map_err(|e| anyhow::anyhow!("OpenExposedDir: {e:?}"))?;
    let view_provider = fuchsia_component::client::connect_to_protocol_at_dir_root::<
        fidl_fuchsia_ui_app::ViewProviderMarker,
    >(&exposed)?;
    view_provider.create_view2(fidl_fuchsia_ui_app::CreateView2Args {
        view_creation_token: Some(token),
        ..Default::default()
    })?;
    Ok(AppletRun::Child(execution))
}

async fn embed_applet_inner(
    name: &str,
    source: AppletSource,
    flatland: &fidl_fuchsia_ui_composition::FlatlandProxy,
    koid: u64,
    host: Option<(fidl_fuchsia_ui_views::ViewRef, (f32, f32))>,
) -> Result<(), EmbedError> {
    let pair = fuchsia_scenic::flatland::ViewCreationTokenPair::new()?;
    let run = start_applet(name, source, pair.view_creation_token).await?;

    let content_id = fidl_fuchsia_ui_composition::ContentId { value: next_applet_id() };
    let transform_id = fidl_fuchsia_ui_composition::TransformId { value: next_applet_id() };
    let (watcher, watcher_server) =
        fidl::endpoints::create_proxy::<fidl_fuchsia_ui_composition::ChildViewWatcherMarker>();
    flatland.create_viewport(
        &content_id,
        pair.viewport_creation_token,
        &fidl_fuchsia_ui_composition::ViewportProperties {
            logical_size: Some(fidl_fuchsia_math::SizeU { width: 1, height: 1 }),
            ..Default::default()
        },
        watcher_server,
    )?;
    flatland.create_transform(&transform_id)?;
    flatland.set_content(&transform_id, &content_id)?;
    // A child of the window's root transform, so it draws **above** the
    // panel's own image (Flatland renders a transform's content first, then
    // its children). The panel leaves a gap in its layout and the applet fills
    // it.
    flatland.add_child(&crate::flatland::ROOT_TRANSFORM_ID, &transform_id)?;
    // Parked until placed, so it never flashes at the origin at 1x1 -- E1's
    // rule, in its third view class.
    flatland.set_translation(&transform_id, &fidl_fuchsia_math::Vec_ { x: -20000, y: -20000 })?;

    let embedding = next_embedding();
    let scope = crate::scope::new_applet(name);
    let tasks = scope.to_handle();
    // What says the run ended: `OnStop`, or (F8) the app host's channel
    // closing. Taken before the run is stored.
    let ended: futures::future::LocalBoxFuture<'static, ()> = match &run {
        AppletRun::Child(execution) => {
            let mut events = execution.take_event_stream();
            let name = name.to_string();
            Box::pin(async move {
                if let Some(Ok(fidl_fuchsia_component::ExecutionControllerEvent::OnStop {
                    stopped_payload,
                })) = events.next().await
                {
                    log::info!("F0: applet {name} stopped ({:?})", stopped_payload.status);
                }
            })
        }
        AppletRun::App(controller) => {
            // A clone shares the channel; retiring the applet cancels this
            // task with the rest of its scope, so the channel still closes.
            let controller = controller.clone();
            Box::pin(async move {
                let _ = fidl::endpoints::Proxy::on_closed(&controller).await;
            })
        }
    };
    applets().lock().unwrap().insert(
        name.to_string(),
        Applet {
            transform_id,
            content_id,
            placed: None,
            inject: None,
            view_ref: None,
            embedding,
            scope,
            run,
            flatland: flatland.clone(),
            installed: source == AppletSource::App,
            host_koid: koid,
        },
    );
    request_redraw(koid);

    // F0: the process ending is the applet gone, whatever its view did.
    let name_owned = name.to_string();
    tasks.spawn_local(async move {
        ended.await;
        // The event, or the channel closing: either way the run is over.
        if retire_applet(&name_owned, Some(embedding)) {
            emit(ShellEvent::AppletGone { name: name_owned, reason: AppletGoneReason::Stopped });
        }
    });

    let name_owned = name.to_string();
    tasks.spawn_local(async move {
        // A8 phase 4c: the applet's own `ViewRef` is the injector's target,
        // and it is available here and nowhere else. Asked for before the
        // status loop below, which never returns.
        // F8: one deadline covers the whole start -- the view resolving
        // (an applet that never serves its view never gets this far) and
        // its first frame (below).
        let deadline = fuchsia_async::MonotonicInstant::after(fuchsia_async::MonotonicDuration::from_nanos(
            APPLET_PRESENT_TIMEOUT.as_nanos() as i64,
        ));
        let view_ref = watcher.get_view_ref();
        futures::pin_mut!(view_ref);
        let too_late = fuchsia_async::Timer::new(deadline);
        futures::pin_mut!(too_late);
        let view_ref = match futures::future::select(view_ref, too_late).await {
            futures::future::Either::Left((view_ref, _)) => view_ref,
            futures::future::Either::Right(((), _)) => {
                log::warn!("F8: applet {name_owned} gave no view within {APPLET_PRESENT_TIMEOUT:?}; retired");
                if retire_applet(&name_owned, Some(embedding)) {
                    emit(ShellEvent::AppletGone { name: name_owned, reason: AppletGoneReason::TimedOut });
                }
                return;
            }
        };
        match view_ref {
            Ok(target) => match host {
                Some((context, extents)) => {
                    if let Some(a) = applets().lock().unwrap().get_mut(&name_owned) {
                        a.view_ref = fuchsia_scenic::duplicate_view_ref(&target).ok();
                    }
                    // A8 phase 4d: it may already have been placed, in which
                    // case the declaration is owed now -- the two arrive on
                    // unordered channels, so whichever is second makes the call.
                    declare_hosted(&name_owned, koid);
                    if let Err(e) = register_injector(&name_owned, &context, target, extents).await
                    {
                        // Not fatal, and deliberately so: the capability is
                        // optional and an applet that cannot be clicked is
                        // still an applet that can be read.
                        log::warn!("F1: applet {name_owned} gets no pointer input: {e:?}");
                    }
                }
                None => log::warn!("F1: applet {name_owned} has no host view; no pointer input"),
            },
            Err(e) => log::warn!("F1: applet {name_owned} view ref failed: {e:?}"),
        }
        // F8: the first status is the first frame presented; an applet that
        // has not presented within the timeout is retired, so a hung one
        // cannot hold its slot (and F0's backoff relaunches it).
        let first = watcher.get_status();
        futures::pin_mut!(first);
        let timeout = fuchsia_async::Timer::new(deadline);
        futures::pin_mut!(timeout);
        let first = match futures::future::select(first, timeout).await {
            futures::future::Either::Left((status, _)) => status,
            futures::future::Either::Right(((), _)) => {
                log::warn!("F8: applet {name_owned} did not present within {APPLET_PRESENT_TIMEOUT:?}; retired");
                if retire_applet(&name_owned, Some(embedding)) {
                    emit(ShellEvent::AppletGone { name: name_owned, reason: AppletGoneReason::TimedOut });
                }
                return;
            }
        };
        let mut announced = false;
        let mut next = Some(first);
        loop {
            let status = match next.take() {
                Some(s) => s,
                None => watcher.get_status().await,
            };
            match status {
                Ok(_) => {
                    if !announced {
                        announced = true;
                        emit(ShellEvent::AppletReady { name: name_owned.clone() });
                    }
                }
                Err(e) => {
                    log::info!("F1: applet {name_owned} view closed: {e:?}");
                    if retire_applet(&name_owned, Some(embedding)) {
                        emit(ShellEvent::AppletGone { name: name_owned, reason: AppletGoneReason::ViewClosed });
                    }
                    return;
                }
            }
        }
    });
    Ok(())
}

/// F0: take an applet down -- the one path for a removal, a re-embed and a
/// death. Returns whether there was one to take down. With `embedding`,
/// only that embedding: a task of an earlier one finds a newer applet under
/// the name and leaves it alone.
///
/// Flatland: detach, then release (CLAUDE.md: `ReleaseTransform` frees only
/// an unreferenced transform, and a `RemoveChild` of a detached child closes
/// the session -- the transform is attached for exactly as long as it is in
/// the registry, so this is its one removal). Then the window manager
/// forgets the hosted view, the component is stopped, and the applet's
/// scope is cancelled -- from the runtime's own scope, since this may run
/// inside one of the applet's tasks.
fn retire_applet(name: &str, embedding: Option<u64>) -> bool {
    let applet = {
        let mut guard = applets().lock().unwrap();
        match guard.get(name) {
            Some(a) if embedding.is_none_or(|e| a.embedding == e) => guard.remove(name),
            _ => None,
        }
    };
    let Some(applet) = applet else { return false };
    if let Some(state) = window_pointers().lock().unwrap().get_mut(&applet.host_koid) {
        state.router.remove(name);
    }
    let _ = applet.flatland.remove_child(&crate::flatland::ROOT_TRANSFORM_ID, &applet.transform_id);
    let _ = applet.flatland.release_transform(&applet.transform_id);
    // The viewport's token comes back on the reply; dropping it is the end.
    let released = applet.flatland.release_viewport(&applet.content_id);
    request_redraw(applet.host_koid);
    // SEC2b: withdrawn by the applet's `ViewRef`.
    if let Some(view_ref) = applet.view_ref {
        withdraw_hosted(view_ref);
    }
    // Stopping an applet that has already exited is harmless. F8: an app's
    // applet is ended by dropping its controller, with the rest.
    if let AppletRun::Child(execution) = &applet.run {
        let _ = execution.stop();
    }
    crate::scope::shell().spawn_local(async move {
        let _ = released.await;
        applet.scope.cancel().await;
    });
    true
}

async fn watch_workspaces() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("E2a: failed to connect to WindowManager: {e:?}");
            return;
        }
    };
    loop {
        match proxy.watch_workspaces().await {
            Ok(info) => {
                let count = info.count.unwrap_or(0);
                let active = info.active.unwrap_or(0);
                log::info!("E2a: workspaces {}/{}", active + 1, count);
                emit(ShellEvent::Workspaces { count, active });
            }
            Err(e) => {
                log::warn!("E2a: WatchWorkspaces ended: {e:?}");
                crate::wm_link::note_error("WatchWorkspaces ended", &e);
                return;
            }
        }
    }
}

/// E3: `WatchWindows`, `watch_workspaces`'s shape.
async fn watch_windows() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("E3: failed to connect to WindowManager: {e:?}");
            return;
        }
    };
    loop {
        match proxy.watch_windows().await {
            Ok(windows) => {
                let windows: Vec<WindowSummary> = windows
                    .into_iter()
                    .map(|w| WindowSummary {
                        id: w.id.unwrap_or(0),
                        title: w.title.unwrap_or_default(),
                        app_id: w.app_id.unwrap_or_default(),
                        state: match w.state {
                            Some(fidl_camellia_window::WindowState::Minimized) => {
                                WindowState::Minimized
                            }
                            Some(fidl_camellia_window::WindowState::Maximized) => {
                                WindowState::Maximized
                            }
                            Some(fidl_camellia_window::WindowState::Fullscreen) => {
                                WindowState::Fullscreen
                            }
                            Some(fidl_camellia_window::WindowState::Snapped) => {
                                WindowState::Snapped
                            }
                            _ => WindowState::Normal,
                        },
                        workspace: w.workspace.unwrap_or(0),
                        focused: w.focused.unwrap_or(false),
                        attention: w.attention.unwrap_or(false),
                    })
                    .collect();
                emit(ShellEvent::Windows(windows));
            }
            Err(e) => {
                log::warn!("E3: WatchWindows ended: {e:?}");
                crate::wm_link::note_error("WatchWindows ended", &e);
                return;
            }
        }
    }
}

/// E3: one `WindowManager` verb on a window id, fire and log.
async fn window_verb<F, Fut>(what: &'static str, id: u64, call: F)
where
    F: FnOnce(fidl_camellia_window::WindowManagerProxy, u64) -> Fut,
    Fut: std::future::Future<Output = Result<(), fidl::Error>>,
{
    match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(proxy) => {
            if let Err(e) = call(proxy, id).await {
                log::warn!("E3: {what}({id}) transport error: {e:?}");
            }
        }
        Err(e) => log::warn!("E3: failed to connect to WindowManager: {e:?}"),
    }
}

/// E4: one `WindowManager` verb with no id, fire and log.
async fn surface_verb<F, Fut>(what: &'static str, call: F)
where
    F: FnOnce(fidl_camellia_window::WindowManagerProxy) -> Fut,
    Fut: std::future::Future<Output = Result<(), fidl::Error>>,
{
    match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(proxy) => {
            if let Err(e) = call(proxy).await {
                log::warn!("E4: {what} transport error: {e:?}");
            }
        }
        Err(e) => log::warn!("E4: failed to connect to WindowManager: {e:?}"),
    }
}

/// E4: `WatchShellVisible`, `watch_workspaces`'s shape, on this surface's
/// own koid through the unprivileged `WindowSelf`.
async fn watch_shell_visible(koid: u64) {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("E4: failed to connect to WindowSelf: {e:?}");
            return;
        }
    };
    loop {
        let Some(view_ref) = crate::views::for_call(koid, "WatchShellVisible") else { return };
        match proxy.watch_shell_visible(view_ref).await {
            Ok(visible) => emit(ShellEvent::ShellVisible(visible)),
            Err(e) => {
                log::warn!("E4: WatchShellVisible ended: {e:?}");
                crate::wm_link::note_error("WatchShellVisible ended", &e);
                return;
            }
        }
    }
}

/// New Window (new_window.md): starts another instance of this app. `place`,
/// a url, is where it opens: the new instance gets it as an Open With url
/// (`Application::dbus_activation`), if its manifest includes
/// `document_handler.shard.cml`. Empty for none.
pub fn new_window(place: String) {
    let asked = run_on_worker(move || async move {
        let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
            Ok(p) => p,
            Err(e) => {
                log::warn!("New Window: no WindowSelf: {e:?}");
                return;
            }
        };
        let koid = crate::views::main_koid();
        let Some(view_ref) = crate::views::for_call(koid, "NewWindow") else { return };
        if let Err(e) = proxy.new_window(view_ref, &place) {
            log::warn!("New Window: {e:?}");
        }
    });
    if let Err(e) = asked {
        log::warn!("New Window: {e}");
    }
}

/// E6: one call, on this window's own `ViewRef`. Worker side.
async fn set_shell_properties(koid: u64, properties: fidl_camellia_window::ShellProperties) {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("E6: no WindowSelf for SetShellProperties: {e:?}");
            return;
        }
    };
    let Some(view_ref) = crate::views::for_call(koid, "SetShellProperties") else { return };
    match proxy.set_shell_properties(view_ref, &properties).await {
        Ok(result) => {
            if let Err(e) = &result {
                log::warn!("E6: SetShellProperties {properties:?} refused: {e:?}");
            }
            emit(ShellEvent::ShellProperties(result));
        }
        Err(e) => {
            log::warn!("E6: SetShellProperties failed: {e:?}");
            crate::wm_link::note_error("SetShellProperties", &e);
        }
    }
}

/// E3: one-way, on this window's own koid. Worker side.
fn set_shell_size_now(koid: u64, width: u32, height: u32) {
    match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
        Ok(proxy) => {
            let Some(view_ref) = crate::views::for_call(koid, "SetShellSize") else { return };
            if let Err(e) =
                proxy.set_shell_size(view_ref, &fidl_fuchsia_math::SizeU { width, height })
            {
                log::warn!("E3: SetShellSize failed: {e:?}");
            } else {
                log::info!("E3: reported shell size {width}x{height}");
            }
        }
        Err(e) => log::warn!("E3: failed to connect to WindowSelf: {e:?}"),
    }
}

/// E3: report this shell surface's content size in **logical** pixels; the
/// conversion to device pixels happens here, once, by the desktop scale
/// (G1), so the application never multiplies a coordinate.
pub fn set_shell_size(logical_width: f32, logical_height: f32) -> Result<(), String> {
    let scale = crate::ui_scale();
    let width = (logical_width * scale).round().max(1.0) as u32;
    let height = (logical_height * scale).round().max(1.0) as u32;
    request(Request::SetShellSize { width, height })
}

/// An externally-created child view (such as `camellia-media-player`'s video
/// surface) embedded directly into the main window's Flatland root transform.
struct ChildViewport {
    flatland: fidl_fuchsia_ui_composition::FlatlandProxy,
    host_koid: u64,
    content_id: fidl_fuchsia_ui_composition::ContentId,
    transform_id: fidl_fuchsia_ui_composition::TransformId,
    _watcher: fidl_fuchsia_ui_composition::ChildViewWatcherProxy,
    placed: Option<(i32, i32, u32, u32)>,
    /// BR1: an interactive viewport (a web page) is passed the pointer
    /// samples that land in it, as the panel passes them to an applet (A8
    /// §24). `false` for Play's video, which takes no input.
    interactive: bool,
    /// BR1: the queue into its injector, once the child's view resolved and
    /// the device registered. `None` means not deliverable: the rectangle
    /// does not capture (A8 §24.4).
    inject: Option<mpsc::UnboundedSender<fidl_fuchsia_ui_pointerinjector::Event>>,
    /// BR1 / DEBT14: the view watcher's and the injector queue's tasks;
    /// removing the viewport ends them.
    _scope: Option<fuchsia_async::Scope>,
    /// BR2: drawn under the window's picture, on an opaque backdrop.
    under: Option<Under>,
    /// BR2: the app has drawn something over the view (a menu): its pointer
    /// samples stay with the window until uncovered.
    covered: bool,
}

/// BR2: a child view under the window's picture (A8 §24's rectangle is
/// unchanged). `transform_id` places the backdrop, a solid rectangle of the
/// view's size that shows wherever the child draws nothing; the view itself
/// is `view_transform`, a child of it, so drawn after it.
struct Under {
    view_transform: fidl_fuchsia_ui_composition::TransformId,
    backdrop: fidl_fuchsia_ui_composition::ContentId,
    color: fidl_fuchsia_ui_composition::ColorRgba,
}

fn child_viewports() -> &'static Mutex<HashMap<(u64, String), ChildViewport>> {
    static MAP: OnceLock<Mutex<HashMap<(u64, String), ChildViewport>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A rectangle asked for before its view was embedded, kept **logical**
/// (BR9): whether it is rounded or grown outward depends on the view being
/// under the window, known only at the embed.
fn pending_child_rects() -> &'static Mutex<HashMap<(u64, String), (f32, f32, f32, f32)>> {
    static MAP: OnceLock<Mutex<HashMap<(u64, String), (f32, f32, f32, f32)>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// BR9: a backdrop colour asked for before its view was embedded.
fn pending_child_backdrops()
-> &'static Mutex<HashMap<(u64, String), fidl_fuchsia_ui_composition::ColorRgba>> {
    static MAP: OnceLock<Mutex<HashMap<(u64, String), fidl_fuchsia_ui_composition::ColorRgba>>> =
        OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Attach a `ViewportCreationToken` as a child viewport of the main window.
///
/// The viewport starts parked off-screen until [`place_child_viewport`] gives
/// it a rectangle (or immediately uses any rectangle already passed to
/// `place_child_viewport`).
pub fn embed_child_viewport(
    name: impl Into<String>,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
) -> Result<(), String> {
    send_embed(None, name.into(), token, false, None)
}

/// BR8: [`embed_child_viewport`] targeting a specific window `koid`.
pub fn embed_child_viewport_for(
    koid: u64,
    name: impl Into<String>,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
) -> Result<(), String> {
    send_embed(Some(koid), name.into(), token, false, None)
}

/// BR1: [`embed_child_viewport`] for a child view that takes pointer input
/// (Camellia Browser's page). Pointer samples inside its placed rectangle
/// are injected into the child's view instead of becoming toolkit events,
/// and a press there is reported as [`ShellEvent::ChildViewportPressed`].
///
/// Needs `fuchsia.ui.pointerinjector.Registry`; without it the viewport is
/// drawn but not clickable, and the window keeps the samples.
pub fn embed_interactive_child_viewport(
    name: impl Into<String>,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
) -> Result<(), String> {
    send_embed(None, name.into(), token, true, None)
}

/// BR8: [`embed_interactive_child_viewport`] targeting a specific window `koid`.
pub fn embed_interactive_child_viewport_for(
    koid: u64,
    name: impl Into<String>,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
) -> Result<(), String> {
    send_embed(Some(koid), name.into(), token, true, None)
}

fn srgb_backdrop(backdrop: [f32; 3]) -> fidl_fuchsia_ui_composition::ColorRgba {
    // C0: `SetSolidFill` takes linear values.
    let linear = |c: f32| {
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    fidl_fuchsia_ui_composition::ColorRgba {
        red: linear(backdrop[0]),
        green: linear(backdrop[1]),
        blue: linear(backdrop[2]),
        alpha: 1.0,
    }
}

/// BR2: [`embed_interactive_child_viewport`] **under** the window: the
/// window's own picture is drawn over the child view, so the app's menus,
/// tooltips and popovers that reach into the view's rectangle are seen. The
/// app leaves that rectangle transparent (its pixels there are the view's),
/// and calls [`set_child_viewport_covered`] while something it drew over the
/// view takes clicks.
///
/// `backdrop` (sRGB, 0-1, opaque) fills the rectangle under the view, so
/// where the child draws nothing -- before its first frame, a page without
/// a background -- that colour shows, never the desktop.
pub fn embed_interactive_child_viewport_under(
    name: impl Into<String>,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
    backdrop: [f32; 3],
) -> Result<(), String> {
    send_embed(None, name.into(), token, true, Some(srgb_backdrop(backdrop)))
}

/// BR8: [`embed_interactive_child_viewport_under`] targeting a specific window `koid`.
pub fn embed_interactive_child_viewport_under_for(
    koid: u64,
    name: impl Into<String>,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
    backdrop: [f32; 3],
) -> Result<(), String> {
    send_embed(Some(koid), name.into(), token, true, Some(srgb_backdrop(backdrop)))
}

/// BR2: while `covered`, pointer samples over the child view `name` on the
/// main window stay with the window (an app menu drawn over it takes the click)
/// instead of being passed to the view. A sample already latched to the view by
/// a press keeps going there until released.
pub fn set_child_viewport_covered(name: &str, covered: bool) {
    set_child_viewport_covered_for(crate::views::main_koid(), name, covered);
}

/// BR8: [`set_child_viewport_covered`] targeting a specific window `koid`.
pub fn set_child_viewport_covered_for(koid: u64, name: &str, covered: bool) {
    let mut changed = false;
    if let Some(vp) = child_viewports().lock().unwrap().get_mut(&(koid, name.to_string())) {
        if vp.covered != covered {
            log::info!("BR2: child viewport {name} (koid {koid}) covered={covered}");
            vp.covered = covered;
            changed = true;
        }
    }
    if changed && covered {
        let leave_sample = {
            let mut map = window_pointers().lock().unwrap();
            map.get_mut(&koid).and_then(|state| {
                if state.router.leave_if_hovered(name) { state.last_sample } else { None }
            })
        };
        if let Some(mut sample) = leave_sample {
            sample.timestamp = zx::MonotonicInstant::get().into_nanos();
            sample.pressed_mask = 0;
            sample.pressed = false;
            sample.scroll = Scroll::default();
            send_event(koid, name, build_event(&sample, pi::EventPhase::Remove));
        }
    }
}

fn send_embed(
    host_koid: Option<u64>,
    name: String,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
    interactive: bool,
    under: Option<fidl_fuchsia_ui_composition::ColorRgba>,
) -> Result<(), String> {
    let tx = RUNTIME_TX.get().ok_or("the Camellia runtime is not running")?;
    tx.unbounded_send(crate::window_loop::RuntimeMessage::EmbedChildViewport {
        host_koid,
        name,
        token,
        interactive,
        under,
    })
    .map_err(|e| format!("runtime loop is gone: {e}"))
}

/// Position and size a child viewport on the main window in **logical**
/// window coordinates. Serialized onto the worker loop (BR8).
pub fn place_child_viewport(
    name: &str,
    logical_x: f32,
    logical_y: f32,
    logical_width: f32,
    logical_height: f32,
) {
    let _ = send(crate::window_loop::RuntimeMessage::PlaceChildViewport {
        host_koid: None,
        name: name.to_string(),
        x: logical_x,
        y: logical_y,
        w: logical_width,
        h: logical_height,
    });
}

/// BR8: [`place_child_viewport`] targeting a specific window `koid`.
pub fn place_child_viewport_for(
    koid: u64,
    name: &str,
    logical_x: f32,
    logical_y: f32,
    logical_width: f32,
    logical_height: f32,
) {
    let _ = send(crate::window_loop::RuntimeMessage::PlaceChildViewport {
        host_koid: Some(koid),
        name: name.to_string(),
        x: logical_x,
        y: logical_y,
        w: logical_width,
        h: logical_height,
    });
}

/// BR9: float error [`device_rect`] forgives when growing.
const GROW_TOLERANCE: f32 = 1e-3;

/// A logical rectangle in device pixels: each edge rounded, or, `outward`,
/// grown to every pixel it touches (BR9: a view *under* the window, whose
/// picture is drawn over it, so a row the window's edge covers only in part
/// shows the view behind the blend, never the desktop). Growing allows
/// [`GROW_TOLERANCE`] of float error, so a whole pixel that came back from a
/// logical size as 1920.0001 is not taken for one more.
fn device_rect(
    (x, y, w, h): (f32, f32, f32, f32),
    scale: f32,
    outward: bool,
) -> (i32, i32, u32, u32) {
    let (x0, y0, x1, y1) = (x * scale, y * scale, (x + w) * scale, (y + h) * scale);
    if outward {
        let (left, top) = ((x0 + GROW_TOLERANCE).floor(), (y0 + GROW_TOLERANCE).floor());
        let right = (x1 - GROW_TOLERANCE).ceil().max(left + 1.0);
        let bottom = (y1 - GROW_TOLERANCE).ceil().max(top + 1.0);
        (left as i32, top as i32, (right - left) as u32, (bottom - top) as u32)
    } else {
        (
            x0.round() as i32,
            y0.round() as i32,
            (w * scale).round().max(1.0) as u32,
            (h * scale).round().max(1.0) as u32,
        )
    }
}

pub(crate) fn place_child_viewport_on_worker(
    koid: u64,
    name: &str,
    logical_x: f32,
    logical_y: f32,
    logical_width: f32,
    logical_height: f32,
) {
    let scale = crate::ui_scale();
    let logical = (logical_x, logical_y, logical_width, logical_height);
    let key = (koid, name.to_string());

    let mut guard = child_viewports().lock().unwrap();
    let Some(vp) = guard.get_mut(&key) else {
        drop(guard);
        pending_child_rects().lock().unwrap().insert(key, logical);
        return;
    };
    // BR9: a view under the window grows to every pixel its slot touches.
    let want = device_rect(logical, scale, vp.under.is_some());
    let (x, y, w, h) = want;
    if vp.placed == Some(want) {
        return;
    }
    let (flatland, interactive) = (vp.flatland.clone(), vp.interactive);
    let _ = flatland.set_translation(&vp.transform_id, &fidl_fuchsia_math::Vec_ { x, y });
    if let Some(under) = &vp.under {
        let _ = flatland.set_solid_fill(
            &under.backdrop,
            &under.color,
            &fidl_fuchsia_math::SizeU { width: w, height: h },
        );
    }
    let _ = flatland.set_viewport_properties(
        &vp.content_id,
        &fidl_fuchsia_ui_composition::ViewportProperties {
            logical_size: Some(fidl_fuchsia_math::SizeU { width: w, height: h }),
            ..Default::default()
        },
    );
    vp.placed = Some(want);
    drop(guard);
    if interactive {
        // A8 §24: the hit rectangle and the drawn rectangle are the same
        // number, set in the same place, so they cannot drift.
        route_rect(koid, name, want);
    }
    request_redraw(koid);
}

fn route_rect(koid: u64, name: &str, (x, y, w, h): (i32, i32, u32, u32)) {
    window_pointers()
        .lock()
        .unwrap()
        .entry(koid)
        .or_insert_with(WindowPointerState::new)
        .router
        .set_rect(crate::applet_input::AppletRect { name: name.to_string(), x, y, w, h });
}

/// BR9: recolour the backdrop (sRGB, 0-1, opaque) under the child view `name`
/// embedded under the main window by [`embed_interactive_child_viewport_under`]
/// -- what shows before the view's first frame, so it can follow the theme.
/// Serialized onto the worker loop; asked before the view is embedded, it is
/// kept for the embed. A view embedded over the window has no backdrop and
/// is left alone.
pub fn set_child_viewport_backdrop(name: &str, backdrop: [f32; 3]) {
    let _ = send(crate::window_loop::RuntimeMessage::SetChildViewportBackdrop {
        host_koid: None,
        name: name.to_string(),
        color: srgb_backdrop(backdrop),
    });
}

/// BR9: [`set_child_viewport_backdrop`] targeting a specific window `koid`.
pub fn set_child_viewport_backdrop_for(koid: u64, name: &str, backdrop: [f32; 3]) {
    let _ = send(crate::window_loop::RuntimeMessage::SetChildViewportBackdrop {
        host_koid: Some(koid),
        name: name.to_string(),
        color: srgb_backdrop(backdrop),
    });
}

pub(crate) fn set_child_viewport_backdrop_on_worker(
    koid: u64,
    name: &str,
    color: fidl_fuchsia_ui_composition::ColorRgba,
) {
    let key = (koid, name.to_string());
    let mut guard = child_viewports().lock().unwrap();
    let Some(vp) = guard.get_mut(&key) else {
        // Not embedded yet: the embed takes it.
        drop(guard);
        pending_child_backdrops().lock().unwrap().insert(key, color);
        return;
    };
    let Some(under) = vp.under.as_mut() else {
        return;
    };
    under.color = color;
    if let Some((_, _, w, h)) = vp.placed {
        let _ = vp.flatland.set_solid_fill(
            &under.backdrop,
            &under.color,
            &fidl_fuchsia_math::SizeU { width: w, height: h },
        );
    }
    drop(guard);
    request_redraw(koid);
}

/// Detach and release a child viewport on the main window previously attached
/// by [`embed_child_viewport`]. Serialized onto the worker loop (BR8).
pub fn remove_child_viewport(name: &str) {
    let _ = send(crate::window_loop::RuntimeMessage::RemoveChildViewport {
        host_koid: None,
        name: name.to_string(),
    });
}

/// BR8: [`remove_child_viewport`] targeting a specific window `koid`.
pub fn remove_child_viewport_for(koid: u64, name: &str) {
    let _ = send(crate::window_loop::RuntimeMessage::RemoveChildViewport {
        host_koid: Some(koid),
        name: name.to_string(),
    });
}

pub(crate) fn remove_child_viewport_on_worker(koid: u64, name: &str) {
    let key = (koid, name.to_string());
    pending_child_rects().lock().unwrap().remove(&key);
    pending_child_backdrops().lock().unwrap().remove(&key);
    let removed = child_viewports().lock().unwrap().remove(&key);
    if let Some(vp) = removed {
        if vp.interactive {
            if let Some(state) = window_pointers().lock().unwrap().get_mut(&koid) {
                state.router.remove(name);
            }
        }
        release_child_viewport(&vp);
        request_redraw(koid);
    }
}

/// BR8: tear down all per-window child viewport, pointer-routing, and key-sink
/// state when window `koid` closes.
pub(crate) fn forget_window(koid: u64) {
    crate::key_sink::forget_window(koid);
    window_pointers().lock().unwrap().remove(&koid);
    pending_child_rects().lock().unwrap().retain(|(host, _), _| *host != koid);
    pending_child_backdrops().lock().unwrap().retain(|(host, _), _| *host != koid);
    let mut removed = Vec::new();
    {
        let mut guard = child_viewports().lock().unwrap();
        let keys: Vec<(u64, String)> =
            guard.keys().filter(|(host, _)| *host == koid).cloned().collect();
        for key in keys {
            if let Some(vp) = guard.remove(&key) {
                removed.push(vp);
            }
        }
    }
    for vp in &removed {
        release_child_viewport(vp);
    }
}

/// BR1: how far an interactive child viewport's injector reaches, in the
/// window's own view coordinates. The window can be resized after the
/// injector is registered, and its viewport cannot be changed, so it is
/// declared larger than any window: a sample is only ever sent here after
/// the router placed it inside the child's rectangle.
const CHILD_INJECTOR_EXTENT: f32 = 16_384.0;

/// Detach and release one child viewport's transforms and content (the
/// map entry is already gone).
fn release_child_viewport(vp: &ChildViewport) {
    let f = &vp.flatland;
    let _ = f.remove_child(&crate::flatland::ROOT_TRANSFORM_ID, &vp.transform_id);
    if let Some(under) = &vp.under {
        let _ = f.remove_child(&vp.transform_id, &under.view_transform);
        let _ = f.release_transform(&under.view_transform);
        let _ = f.release_filled_rect(&under.backdrop);
    }
    let _ = f.release_transform(&vp.transform_id);
    let _ = f.release_viewport(&vp.content_id);
}

pub(crate) fn attach_child_viewport(
    name: String,
    token: fidl_fuchsia_ui_views::ViewportCreationToken,
    flatland: Option<fidl_fuchsia_ui_composition::FlatlandProxy>,
    koid: u64,
    interactive: bool,
    host: Option<fidl_fuchsia_ui_views::ViewRef>,
    under: Option<fidl_fuchsia_ui_composition::ColorRgba>,
    picture: Option<crate::flatland::Picture>,
) {
    let Some(flatland) = flatland else {
        log::warn!("embed_child_viewport({name}): no Flatland session yet");
        return;
    };
    let key = (koid, name.clone());
    // Tear down any existing viewport under the same (koid, name) first,
    // preserving its placed rectangle so a replacement (e.g. switching videos
    // in Camellia Play) opens seamlessly in the same slot without flashing
    // off-screen.
    let prev_placed = if let Some(old) = child_viewports().lock().unwrap().remove(&key) {
        release_child_viewport(&old);
        old.placed
    } else {
        None
    };

    let content_id = fidl_fuchsia_ui_composition::ContentId { value: next_applet_id() };
    let transform_id = fidl_fuchsia_ui_composition::TransformId { value: next_applet_id() };
    let (watcher, watcher_server) =
        fidl::endpoints::create_proxy::<fidl_fuchsia_ui_composition::ChildViewWatcherMarker>();
    // BR9: a pending rectangle is placed as `place_child_viewport_on_worker`
    // would: grown outward for a view under the window's picture.
    let grows = under.is_some() && picture.is_some();
    let initial = pending_child_rects()
        .lock()
        .unwrap()
        .remove(&key)
        .map(|logical| device_rect(logical, crate::ui_scale(), grows))
        .or(prev_placed);
    // BR9: and a backdrop colour asked for before the embed wins.
    let under = match (under, pending_child_backdrops().lock().unwrap().remove(&key)) {
        (Some(_), Some(pending)) => Some(pending),
        (under, _) => under,
    };
    let (x, y, w, h) = initial.unwrap_or((-20_000, -20_000, 1, 1));
    if let Err(e) = flatland.create_viewport(
        &content_id,
        token,
        &fidl_fuchsia_ui_composition::ViewportProperties {
            logical_size: Some(fidl_fuchsia_math::SizeU { width: w, height: h }),
            ..Default::default()
        },
        watcher_server,
    ) {
        log::warn!("embed_child_viewport({name}): create_viewport failed: {e:?}");
        return;
    }
    let _ = flatland.create_transform(&transform_id);
    let under = match (under, &picture) {
        (Some(color), Some(_)) => {
            // BR2: backdrop as the transform's content, the view a child of
            // it (drawn after), the window's picture moved above both.
            let view_transform =
                fidl_fuchsia_ui_composition::TransformId { value: next_applet_id() };
            let backdrop = fidl_fuchsia_ui_composition::ContentId { value: next_applet_id() };
            let _ = flatland.create_filled_rect(&backdrop);
            let _ = flatland.set_solid_fill(
                &backdrop,
                &color,
                &fidl_fuchsia_math::SizeU { width: w, height: h },
            );
            let _ = flatland.set_content(&transform_id, &backdrop);
            let _ = flatland.create_transform(&view_transform);
            let _ = flatland.set_content(&view_transform, &content_id);
            let _ = flatland.add_child(&transform_id, &view_transform);
            Some(Under { view_transform, backdrop, color })
        }
        (Some(_), None) => {
            log::warn!("BR2: child viewport {name}: no window picture; drawn over the window");
            let _ = flatland.set_content(&transform_id, &content_id);
            None
        }
        (None, _) => {
            let _ = flatland.set_content(&transform_id, &content_id);
            None
        }
    };
    let _ = flatland.add_child(&crate::flatland::ROOT_TRANSFORM_ID, &transform_id);
    let _ = flatland.set_translation(&transform_id, &fidl_fuchsia_math::Vec_ { x, y });
    if let (Some(picture), true) = (&picture, under.is_some()) {
        // The picture goes above this view. Every other view of the window
        // embedded over it (Play's video) moves back above the picture; one
        // embedded later is added last, so above it anyway.
        picture.lift(&flatland);
        for vp in child_viewports().lock().unwrap().values() {
            if vp.host_koid == koid && vp.under.is_none() {
                let root = &crate::flatland::ROOT_TRANSFORM_ID;
                let _ = flatland.remove_child(root, &vp.transform_id);
                let _ = flatland.add_child(root, &vp.transform_id);
            }
        }
    }

    let scope = interactive.then(|| crate::scope::new_applet(&name));
    if let (Some(scope), Some(context)) = (&scope, host) {
        let watcher = watcher.clone();
        let owned = name.clone();
        scope.spawn_local(async move {
            // The child's own `ViewRef` is the injector's target; the
            // window's is its context (an ancestor, as Scenic requires).
            let target = match watcher.get_view_ref().await {
                Ok(v) => v,
                Err(e) => {
                    log::warn!("BR1: child viewport {owned} gave no view: {e:?}");
                    return;
                }
            };
            // A client may need the mouse's real buttons (Chromium aborts
            // without them), which the window learns from its first sample;
            // until then a sample over the child stays with the window.
            wait_for_mouse_device().await;
            let extents = (CHILD_INJECTOR_EXTENT, CHILD_INJECTOR_EXTENT);
            let device = match register_device(&context, target, extents).await {
                Ok(d) => d,
                Err(e) => {
                    // Not fatal: drawn but not clickable, and the window
                    // keeps the samples (A8 §24.4).
                    log::warn!("BR1: child viewport {owned} gets no pointer input: {e:?}");
                    return;
                }
            };
            let (tx, mut rx) = mpsc::unbounded::<pi::Event>();
            let vp_key = (koid, owned.clone());
            match child_viewports().lock().unwrap().get_mut(&vp_key) {
                Some(vp) => vp.inject = Some(tx),
                None => return,
            }
            log::info!("BR1: pointer injector registered for child viewport {owned} (koid {koid})");
            crate::input::child_injector_registered();
            while let Some(event) = rx.next().await {
                if let Err(e) = device.inject(vec![event]).await {
                    log::warn!("BR1: inject into child viewport {owned} failed: {e:?}");
                    if let Some(vp) = child_viewports().lock().unwrap().get_mut(&vp_key) {
                        vp.inject = None;
                    }
                    return;
                }
            }
        });
    } else if interactive {
        log::warn!("BR1: child viewport {name} has no host view; no pointer input");
    }
    if interactive {
        if let Some(rect) = initial {
            route_rect(koid, &name, rect);
        }
    }

    child_viewports().lock().unwrap().insert(
        key,
        ChildViewport {
            flatland,
            host_koid: koid,
            content_id,
            transform_id,
            _watcher: watcher,
            placed: initial,
            interactive,
            inject: None,
            _scope: scope,
            under,
            covered: false,
        },
    );
    request_redraw(koid);
}

/// A12: `WatchLayout`, `watch_workspaces`'s shape.
async fn watch_layout() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("A12: failed to connect to WindowManager: {e:?}");
            return;
        }
    };
    loop {
        match proxy.watch_layout().await {
            Ok(info) => {
                let name = info.active_name.unwrap_or_default();
                let label = info.active_label.unwrap_or_default();
                let order = info.order.unwrap_or_default();
                log::info!("A12: keyboard layout {name} ({label})");
                emit(ShellEvent::Layout { name, label, order });
            }
            Err(e) => {
                log::warn!("A12: WatchLayout ended: {e:?}");
                crate::wm_link::note_error("WatchLayout ended", &e);
                return;
            }
        }
    }
}

async fn set_layout(name: String) {
    surface_verb("SetLayout", move |p| async move {
        if let Err(e) = p.set_layout(&name).await? {
            log::warn!("A12b: SetLayout({name}) refused: {e:?}");
        }
        Ok(())
    })
    .await;
}

/// G6: one privileged call; the window manager does the launching.
async fn open_settings() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("G6: failed to connect to WindowManager: {e:?}");
            return;
        }
    };
    match proxy.open_settings().await {
        Ok(Ok(())) => log::info!("G6: Settings opened"),
        Ok(Err(e)) => log::warn!("G6: OpenSettings refused: {e:?}"),
        Err(e) => log::warn!("G6: OpenSettings transport error: {e:?}"),
    }
}

/// F7: one `camellia.accounts.Session` call. Not a window-manager
/// protocol (the accounts daemon serves it), so not through `wm_link`.
async fn session_verb(verb: SessionVerb) {
    use fidl_camellia_accounts as fa;
    use fuchsia_component::client::connect_to_protocol;
    let session = match connect_to_protocol::<fa::SessionMarker>() {
        Ok(s) => s,
        Err(e) => {
            log::warn!("F7: no camellia.accounts.Session ({e:?}); {verb:?} ignored");
            return;
        }
    };
    log::info!("F7: {verb:?}");
    let result = match verb {
        SessionVerb::Lock => session.lock().await,
        SessionVerb::Logout { force } => session.logout(force).await,
        SessionVerb::Restart { force } => {
            session.shutdown(fa::PowerAction::Restart, fa::PowerReason::UserRequest, force).await
        }
        SessionVerb::PowerOff { force } => {
            session.shutdown(fa::PowerAction::PowerOff, fa::PowerReason::UserRequest, force).await
        }
    };
    let why = match result {
        Ok(Ok(())) => return,
        Ok(Err(fa::AccountError::AppsStillOpen)) => SessionRefusal::AppsStillOpen,
        Ok(Err(e)) => {
            log::warn!("F7: {verb:?} refused: {e:?}");
            SessionRefusal::Other
        }
        // A restart or power-off may close the channel before replying: the
        // device is going down. For Lock and Log Out a closed channel is
        // the accounts daemon gone -- a refusal like any other.
        Err(e)
            if e.is_closed()
                && matches!(verb, SessionVerb::Restart { .. } | SessionVerb::PowerOff { .. }) =>
        {
            return;
        }
        Err(e) => {
            log::warn!("F7: {verb:?} transport error: {e:?}");
            SessionRefusal::Other
        }
    };
    emit(ShellEvent::SessionRefused { verb, why });
}

/// P5: `WindowManager.OpenStore`.
async fn open_store() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("P5: failed to connect to WindowManager: {e:?}");
            return;
        }
    };
    match proxy.open_store().await {
        Ok(Ok(())) => log::info!("P5: Store opened"),
        Ok(Err(e)) => log::warn!("P5: OpenStore refused: {e:?}"),
        Err(e) => log::warn!("P5: OpenStore transport error: {e:?}"),
    }
}

/// M1: `WindowManager.OpenMonitor`.
async fn open_monitor() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("M1: failed to connect to WindowManager: {e:?}");
            return;
        }
    };
    match proxy.open_monitor().await {
        Ok(Ok(())) => log::info!("M1: System Monitor opened"),
        Ok(Err(e)) => log::warn!("M1: OpenMonitor refused: {e:?}"),
        Err(e) => log::warn!("M1: OpenMonitor transport error: {e:?}"),
    }
}

/// `WindowManager.OpenAbout`.
async fn open_about() {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowManagerMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("failed to connect to WindowManager for OpenAbout: {e:?}");
            return;
        }
    };
    match proxy.open_about().await {
        Ok(Ok(())) => log::info!("About Camellia opened"),
        Ok(Err(e)) => log::warn!("OpenAbout refused: {e:?}"),
        Err(e) => log::warn!("OpenAbout transport error: {e:?}"),
    }
}

async fn launch(id: String) {
    use fuchsia_component::client::connect_to_protocol;
    let error = match connect_to_protocol::<fidl_camellia_apps::LauncherMarker>() {
        Ok(proxy) => match proxy.launch(&id).await {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(format!("{e:?}")),
            Err(e) => Some(format!("{e:?}")),
        },
        Err(e) => Some(format!("no camellia.apps.Launcher: {e:?}")),
    };
    match &error {
        None => log::info!("P1a: launched {id}"),
        Some(e) => log::warn!("P1a: launching {id} failed: {e}"),
    }
    emit(ShellEvent::Launched { id, error });
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_rect_rounds_or_grows_outward() {
        // 1.35: the slot 47..447 logical is 63.45..603.45 device.
        let r = (0.0, 47.0, 100.0, 400.0);
        assert_eq!(device_rect(r, 1.35, false), (0, 63, 135, 540));
        assert_eq!(device_rect(r, 1.35, true), (0, 63, 135, 541));
        // Whole pixels are the same either way.
        assert_eq!(device_rect((0.0, 40.0, 100.0, 400.0), 1.0, true), (0, 40, 100, 400));
        assert_eq!(device_rect((0.0, 40.0, 100.0, 400.0), 1.0, false), (0, 40, 100, 400));
        // A window 1920 device px wide, its logical width back at 1.35.
        let w = 1920.0_f32 / 1.35;
        assert_eq!(device_rect((0.0, 47.0, w, 400.0), 1.35, true).2, 1920);
        // Float error either way is not a pixel more.
        assert_eq!(device_rect((0.0, 0.0, 1920.0002, 10.0), 1.0, true), (0, 0, 1920, 10));
        assert_eq!(device_rect((-0.0002, 0.0, 10.0, 10.0), 1.0, true), (0, 0, 10, 10));
    }

    use super::*;
    use futures::executor::block_on;

    /// The §19.2 hazard, pinned: a recreated subscription must still see events
    /// queued before it existed. A stream that *moved* the receiver would
    /// return `None` here forever.
    #[test]
    fn a_recreated_stream_still_drains_the_queue() {
        let (tx, rx) = mpsc::unbounded();
        *outbox().lock().unwrap() = Some(tx);
        *inbox().lock().unwrap() = Some(rx);

        emit(ShellEvent::Workspaces { count: 4, active: 0 });

        // Create a stream, take one item, drop it -- iced recreating a
        // subscription looks exactly like this.
        {
            let mut first = Box::pin(events());
            assert_eq!(
                block_on(first.next()),
                Some(ShellEvent::Workspaces { count: 4, active: 0 })
            );
        }

        emit(ShellEvent::Workspaces { count: 4, active: 2 });
        let mut second = Box::pin(events());
        assert_eq!(
            block_on(second.next()),
            Some(ShellEvent::Workspaces { count: 4, active: 2 }),
            "a recreated stream lost the queue"
        );
    }

    #[test]
    fn a_stream_polled_before_bring_up_does_not_terminate() {
        // Ready(None) would end the subscription permanently; iced would never
        // poll it again, so a late `register_runtime` could never be seen.
        *inbox().lock().unwrap() = None;
        let mut s = Box::pin(events());
        let mut cx = std::task::Context::from_waker(futures::task::noop_waker_ref());
        assert!(matches!(s.as_mut().poll_next(&mut cx), std::task::Poll::Pending));
    }

    #[test]
    fn the_default_role_is_a_window() {
        // `bootstrap()` keeps its meaning; only a shell client opts out.
        assert_eq!(SurfaceRole::default(), SurfaceRole::Window);
    }

    #[test]
    fn pointer_routing_and_pending_rects_are_isolated_per_koid() {
        let k1 = 0x2001;
        let k2 = 0x2002;
        route_rect(k1, "page", (0, 50, 400, 400));
        route_rect(k2, "page", (100, 100, 200, 200));
        pending_child_rects()
            .lock()
            .unwrap()
            .insert((k1, "page".to_string()), (0.0, 50.0, 400.0, 400.0));
        pending_child_rects()
            .lock()
            .unwrap()
            .insert((k2, "page".to_string()), (100.0, 100.0, 200.0, 200.0));

        forget_window(k1);
        assert!(!window_pointers().lock().unwrap().contains_key(&k1));
        assert!(window_pointers().lock().unwrap().contains_key(&k2));
        assert!(!pending_child_rects().lock().unwrap().contains_key(&(k1, "page".to_string())));
        assert!(pending_child_rects().lock().unwrap().contains_key(&(k2, "page".to_string())));

        forget_window(k2);
        assert!(!window_pointers().lock().unwrap().contains_key(&k2));
        assert!(!pending_child_rects().lock().unwrap().contains_key(&(k2, "page".to_string())));
    }
}
