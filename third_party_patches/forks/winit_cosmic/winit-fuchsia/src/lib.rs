// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! # Fuchsia
//!
//! Winit's Fuchsia backend. Unlike the other backends, this one does **not**
//! talk to the display server directly: it carries no Fuchsia FIDL
//! dependencies. Instead it is a pure-Rust shim that bridges winit's
//! synchronous [`ApplicationHandler`] event loop to a Camellia runtime crate
//! (`//src/camellia/winit_fuchsia_runtime`) that owns the Flatland session,
//! sysmem buffers, and input pumps.
//!
//! The runtime drives FIDL on a `fuchsia_async` executor and pushes translated
//! events into this backend through the injection API
//! ([`inject_window_event`], [`inject_resize`], [`inject_focus`]). The backend
//! exposes a single [`EventLoop`] whose `run_app_on_demand` blocks the calling
//! thread draining those events, exactly like `winit-orbital` drains its
//! Orbital socket.
//!
//! Bootstrapping order (performed by the runtime before the app runs):
//! 1. Set up Flatland + sysmem, mint a `ViewRef`, take its koid.
//! 2. Register a present callback with the softbuffer Fuchsia backend
//!    (`softbuffer::register_view(koid, ...)`).
//! 3. Call [`register_window`] here with the same koid and the redraw
//!    callback, so `ActiveEventLoop::create_window` can hand back a
//!    [`Window`] carrying that koid as its `raw_window_handle`.
//! 4. Spawn pointer/keyboard pumps that call the injection API.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use dpi::PhysicalSize;
use winit_core::event::WindowEvent;
use winit_core::window::WindowId;

pub use self::event_loop::{EventLoop, PlatformSpecificEventLoopAttributes};
pub use self::window::PlatformSpecificWindowAttributes;

macro_rules! os_error {
    ($error:expr) => {{ winit_core::error::OsError::new(line!(), file!(), $error) }};
}

pub mod event_loop;
pub mod window;

/// Callbacks the runtime registers so winit window commands can reach the
/// Flatland-owning side. In v1 the only command that matters is redraw
/// scheduling; everything else is a no-op (see [`window::Window`]).
#[derive(Clone)]
pub struct FuchsiaCallbacks {
    /// Invoked from [`winit_core::window::Window::request_redraw`]. The
    /// runtime should mark the surface dirty and inject
    /// [`WindowEvent::RedrawRequested`] once a Flatland present credit is
    /// available (matching Camellia's present-credit-aware compositor loop).
    pub request_redraw: Arc<dyn Fn(WindowId) + Send + Sync>,
    /// Invoked when a winit window is created, providing the initial size.
    /// Fired once the application's window exists, with the size it asked
    /// for in its own **logical** units (Camellia G1a) -- what the runtime
    /// registers as the preferred geometry.
    pub on_window_created: Arc<dyn Fn(WindowId, dpi::LogicalSize<u32>) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::set_title`] (Camellia C1b).
    /// Camellia draws window decorations server-side, so the runtime forwards
    /// the title to the window manager over
    /// `camellia.window/WindowSelf.SetTitle`. Called on the winit thread, so
    /// the runtime must hand it to its FIDL executor rather than doing I/O
    /// here.
    pub set_title: Arc<dyn Fn(WindowId, &str) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::drag_window`] (Camellia
    /// C6a). A client cannot move itself; the runtime forwards the request to
    /// the window manager over `camellia.window/WindowSelf.StartMove`, which
    /// honours it only while a press it delivered is still held on this
    /// window. Called on the winit thread, so the runtime must hand it to its
    /// FIDL executor rather than doing I/O here.
    pub start_move: Arc<dyn Fn(WindowId) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::drag_resize_window`]
    /// (Camellia C6a), forwarded as `WindowSelf.StartResize`.
    pub start_resize: Arc<dyn Fn(WindowId, winit_core::window::ResizeDirection) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::set_minimized`] (Camellia
    /// C6c). Forwarded to the window manager as
    /// `camellia.window/WindowSelf.RequestState`, which is advisory -- so the
    /// answer arrives back through [`inject_window_state`] rather than being
    /// assumed here.
    pub set_minimized: Arc<dyn Fn(WindowId, bool) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::set_maximized`] (Camellia
    /// C6c), forwarded the same way.
    pub set_maximized: Arc<dyn Fn(WindowId, bool) + Send + Sync>,
    /// Invoked from [`window::Window`]'s `Drop` (Camellia A8 phase 2a). The
    /// runtime tears down this window's Flatland session and per-window state;
    /// the window manager learns of it when the view channel closes.
    pub close_window: Arc<dyn Fn(WindowId) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::request_surface_size`]
    /// (Camellia, popup autosizing). The size is in the application's
    /// **logical** units. The compositor owns sizing, so the runtime forwards
    /// it -- for a popup as `camellia.window/Popup.Reposition` with the new
    /// size, the xdg configure round trip -- and the answer arrives back as
    /// an ordinary resize. Called on the winit thread.
    pub request_size: Arc<dyn Fn(WindowId, dpi::LogicalSize<f32>) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::set_cursor`] with a named
    /// shape (Camellia G4b). The window manager draws the cursor, so the
    /// runtime forwards it as `camellia.window/WindowSelf.SetCursor` --
    /// Wayland's cursor-shape-v1 model: a named shape, never an image. Called
    /// on the winit thread.
    pub set_cursor_icon: Arc<dyn Fn(WindowId, winit_core::cursor::CursorIcon) + Send + Sync>,
    /// Invoked from [`winit_core::window::Window::set_cursor_visible`]
    /// (Camellia G4b). The runtime keeps the icon and the visibility together
    /// and sends what changed.
    pub set_cursor_visible: Arc<dyn Fn(WindowId, bool) + Send + Sync>,
}

/// Per-window state shared between the runtime (which updates it via the
/// injection API) and the [`Window`](window::Window) handed to the app.
pub(crate) struct WindowState {
    pub(crate) size: Mutex<PhysicalSize<u32>>,
    /// Camellia G1: the desktop's UI scale, fetched by the runtime over
    /// `camellia.window/WindowSelf.WatchScale` before this window is
    /// registered.
    ///
    /// This is winit's `scale_factor`, so iced multiplies it into its viewport
    /// on its own (`iced_winit`'s `State::new`) and the application needs no
    /// change at all: it keeps laying out in logical units and rasterizes into
    /// the physical-pixel buffer the runtime already sizes from the window
    /// manager's viewport.
    ///
    /// Not `LayoutInfo.device_pixel_ratio`: that is one global display-derived
    /// value Scenic broadcasts to every view, and Camellia's window manager
    /// compensates it away on its own root.
    pub(crate) scale: Mutex<f64>,
    pub(crate) focused: AtomicBool,
    pub(crate) title: Mutex<String>,
    /// C6c: the window manager's answer, not this window's belief. iced
    /// implements "toggle maximize" as `set_maximized(!is_maximized())`, so a
    /// wrong value here does not merely mis-draw an icon -- it makes the button
    /// one-way.
    pub(crate) maximized: AtomicBool,
    pub(crate) minimized: AtomicBool,
    /// Camellia C9: fullscreen, kept apart from `maximized` on purpose.
    /// `maximized` is the *collapsed* flag (snapped and fullscreen report as
    /// maximized so the restore glyph appears); corners ask a different
    /// question -- is this window covering the display -- and get their own.
    pub(crate) fullscreen: AtomicBool,
}

/// How the backend asks the runtime for a **new** toplevel (Camellia A8).
///
/// `create_window` is synchronous and `iced_winit` `.expect()`s it, but the
/// Flatland session lives on the runtime's `fuchsia_async` worker thread. So
/// the call blocks on a cross-thread round trip: the runtime asks the window
/// manager for a viewport (`camellia.window/WindowSelf.CreateToplevel`), binds
/// a view to it, registers it here, and replies with its `ViewRef` koid.
///
/// This cannot deadlock. The runtime thread never blocks on the winit thread --
/// its only cross-thread waits are the bootstrap oneshot, sent once before this
/// loop exists, and unbounded channel sends -- so a wait in this direction
/// cannot close a cycle.
#[derive(Clone)]
pub struct FuchsiaSpawner {
    pub spawn_toplevel:
        Arc<dyn Fn(&winit_core::window::WindowAttributes) -> Result<u64, String> + Send + Sync>,
}

struct Registry {
    /// koids registered by the runtime, awaiting a `create_window` call.
    pending: VecDeque<u64>,
    callbacks: HashMap<u64, FuchsiaCallbacks>,
    states: HashMap<u64, Arc<WindowState>>,
    /// Set once by the runtime. Absent before A8 phase 2a, and absent in any
    /// embedder that only ever publishes the one view it was given.
    spawner: Option<FuchsiaSpawner>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            pending: VecDeque::new(),
            callbacks: HashMap::new(),
            states: HashMap::new(),
            spawner: None,
        })
    })
}

/// Events injected by the runtime, drained by the [`EventLoop`].
pub(crate) enum Injected {
    Window(WindowId, WindowEvent),
    Device(winit_core::event::DeviceEvent),
    ProxyWake,
    /// Camellia G4c: see [`run_on_loop`].
    Call(Box<dyn FnOnce() + Send>),
}

/// The single-producer/single-consumer bridge between the async runtime and
/// the synchronous winit loop. Created lazily so injection may begin before
/// the [`EventLoop`] is constructed (early events simply queue).
struct Channel {
    /// `std::sync::mpsc::Sender` is `Sync` (since Rust 1.72), so every
    /// injecting thread can send through a shared reference; the `Mutex` this
    /// used to sit in only added a global lock per injected event (B31).
    tx: Sender<Injected>,
    rx: Mutex<Option<Receiver<Injected>>>,
}

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        Channel { tx, rx: Mutex::new(Some(rx)) }
    })
}

impl Channel {
    fn send(&self, ev: Injected) {
        // A closed receiver just means the loop has exited; drop the event.
        let _ = self.tx.send(ev);
    }
}

pub(crate) fn take_receiver() -> Option<Receiver<Injected>> {
    channel().rx.lock().unwrap().take()
}

pub(crate) fn send_injected(ev: Injected) {
    channel().send(ev);
}

/// Run `f` on the event loop's thread, after everything already queued
/// (Camellia G4c): how the runtime learns that the application still takes
/// its events, which its own threads cannot tell it.
pub fn run_on_loop(f: Box<dyn FnOnce() + Send>) {
    send_injected(Injected::Call(f));
}

/// Compute the [`WindowId`] for a view from its `ViewRef` koid. The runtime
/// and this backend derive ids identically so injected events route to the
/// window `create_window` produced.
pub fn window_id(view_ref_koid: u64) -> WindowId {
    WindowId::from_raw(view_ref_koid as usize)
}

/// Register a Flatland view with the backend before the app's event loop
/// runs. `create_window` consumes the registration in FIFO order.
pub fn register_window(
    view_ref_koid: u64,
    callbacks: FuchsiaCallbacks,
    initial_size: PhysicalSize<u32>,
    scale_factor: f64,
) {
    let mut reg = registry().lock().unwrap();
    reg.pending.push_back(view_ref_koid);
    reg.callbacks.insert(view_ref_koid, callbacks);
    reg.states.insert(
        view_ref_koid,
        Arc::new(WindowState {
            size: Mutex::new(initial_size),
            scale: Mutex::new(if scale_factor.is_finite() && scale_factor > 0.0 {
                scale_factor
            } else {
                1.0
            }),
            focused: AtomicBool::new(false),
            title: Mutex::new(String::new()),
            maximized: AtomicBool::new(false),
            minimized: AtomicBool::new(false),
            fullscreen: AtomicBool::new(false),
        }),
    );
}

/// Install the runtime's toplevel spawner. Called once at bring-up, before the
/// application's event loop runs.
pub fn register_spawner(spawner: FuchsiaSpawner) {
    registry().lock().unwrap().spawner = Some(spawner);
}

pub(crate) fn spawner() -> Option<FuchsiaSpawner> {
    registry().lock().unwrap().spawner.clone()
}

/// Whether a view is still registered — i.e. its window has not been dropped.
///
/// Camellia A8 phase 2b uses this to infer a refusal. winit has no "decline a
/// close" API: an application declines by simply *not* closing, so the only
/// observable difference between "it will close" and "it refuses" is whether
/// the window still exists a moment later.
pub fn is_registered(view_ref_koid: u64) -> bool {
    registry().lock().unwrap().states.contains_key(&view_ref_koid)
}

/// Run before the event loop returns, so the process can outlive work its
/// windows have started.
///
/// Camellia A8 phase 2b: a window's closing animation is run by the window
/// manager on pixels **this process is still drawing**. Returning from the
/// event loop ends the process, its Flatland session and those pixels, so the
/// last window of an application would always cut its own fade short. The
/// runtime installs a barrier that waits (briefly, and bounded) for any close
/// it has asked the window manager for. With none installed this is a no-op
/// and the loop returns exactly as upstream's does.
static EXIT_BARRIER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn set_exit_barrier(barrier: Box<dyn Fn() + Send + Sync>) {
    let _ = EXIT_BARRIER.set(barrier);
}

pub(crate) fn run_exit_barrier() {
    if let Some(barrier) = EXIT_BARRIER.get() {
        barrier();
    }
}

/// Remove a view's registration (e.g. on teardown).
pub fn unregister_window(view_ref_koid: u64) {
    let mut reg = registry().lock().unwrap();
    reg.pending.retain(|k| *k != view_ref_koid);
    reg.callbacks.remove(&view_ref_koid);
    reg.states.remove(&view_ref_koid);
}

/// Pull the next pending registration, returning the callbacks + shared state
/// for the [`Window`](window::Window) being created.
pub(crate) fn claim_window() -> Option<(u64, FuchsiaCallbacks, Arc<WindowState>)> {
    let mut reg = registry().lock().unwrap();
    let koid = reg.pending.pop_front()?;
    let callbacks = reg.callbacks.get(&koid).cloned()?;
    let state = reg.states.get(&koid).cloned()?;
    Some((koid, callbacks, state))
}

fn state_for(view_ref_koid: u64) -> Option<Arc<WindowState>> {
    registry().lock().unwrap().states.get(&view_ref_koid).cloned()
}

/// Inject a fully-formed [`WindowEvent`] for the given view. Called from the
/// runtime's input pumps.
pub fn inject_window_event(view_ref_koid: u64, event: WindowEvent) {
    send_injected(Injected::Window(window_id(view_ref_koid), event));
}

/// Inject a [`DeviceEvent`](winit_core::event::DeviceEvent) (relative pointer
/// motion, etc.).
pub fn inject_device_event(event: winit_core::event::DeviceEvent) {
    send_injected(Injected::Device(event));
}

/// Update the cached surface size and emit [`WindowEvent::SurfaceResized`].
pub fn inject_resize(view_ref_koid: u64, width: u32, height: u32) {
    let size = PhysicalSize::new(width, height);
    if let Some(state) = state_for(view_ref_koid) {
        *state.size.lock().unwrap() = size;
    }
    send_injected(Injected::Window(
        window_id(view_ref_koid),
        WindowEvent::SurfaceResized(size),
    ));
}

/// C6c: record the window-manager-reported state of this window.
///
/// `maximized` covers every state that is *not* the window's natural size
/// (maximized, snapped, fullscreen), because that is exactly when a restore
/// affordance is the right thing to draw. No `WindowEvent` is emitted: winit
/// has no state-change event, and the resize that accompanies a real state
/// change already drives a repaint.
pub fn inject_window_state(
    view_ref_koid: u64,
    maximized: bool,
    minimized: bool,
    fullscreen: bool,
) {
    if let Some(state) = state_for(view_ref_koid) {
        state.maximized.store(maximized, Ordering::Relaxed);
        state.minimized.store(minimized, Ordering::Relaxed);
        state.fullscreen.store(fullscreen, Ordering::Relaxed);
    }
}

/// Update cached focus and emit [`WindowEvent::Focused`].
pub fn inject_focus(view_ref_koid: u64, focused: bool) {
    if let Some(state) = state_for(view_ref_koid) {
        state.focused.store(focused, Ordering::Relaxed);
    }
    send_injected(Injected::Window(
        window_id(view_ref_koid),
        WindowEvent::Focused(focused),
    ));
}
