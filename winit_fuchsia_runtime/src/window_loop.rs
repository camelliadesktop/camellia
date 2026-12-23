// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Per-window runtime state (ROADMAP_WM A8 phase 1).
//!
//! Before this, every one of these fields was a local variable in
//! `run_runtime`'s message loop, which is what made the runtime single-window:
//! both client-side registries (`winit-fuchsia`'s and softbuffer's) have always
//! been keyed by `ViewRef` koid, and `FuchsiaWindow::new` has always taken just
//! a view creation token, so this loop was the only thing that could not hold
//! two of anything.
//!
//! The refactor is deliberately mechanical -- the match arms move verbatim into
//! [`WindowRuntime::handle`] and the trailing present/render/arm block into
//! [`WindowRuntime::pump`] -- because its acceptance is that **nothing
//! changes**: B8's goldens byte-identical and the B7/B11/B16c/B17 counters
//! unmoved on a single-window scenario.

use fuchsia_async as fasync;
use fuchsia_inspect::{NumericProperty, Property};
use futures::channel::mpsc;
use std::sync::{Arc, Mutex};

use crate::flatland::FuchsiaWindow;
use crate::metrics::{EnvelopeInspect, PoolCarry, PresentMetrics, RedrawLedger, VisibilityInspect};
use crate::surface::{FuchsiaCompositor, FuchsiaSurface, RENDER_BUFFER_COUNT, SizeChange};
use crate::watchdog::{LivenessWatchdog, WatchdogInput};
use crate::{Message, PresentRequest};

/// A message addressed to one window, or to the process.
///
/// The bootstrap view arrives before any window exists, which is why
/// `CreateView` is not addressed.
pub enum RuntimeMessage {
    CreateView(fidl_fuchsia_ui_app::CreateView2Args),
    Window {
        koid: u64,
        msg: Message,
    },
    /// A8 phase 2a: the application asked for another toplevel. Sent from the
    /// winit thread, which is *blocked* on `reply` until the runtime has one.
    SpawnToplevel {
        request: SpawnRequest,
        reply: std::sync::mpsc::Sender<Result<u64, String>>,
    },
    /// A8 phase 3: an application asked for a popup anchored to one of its own
    /// surfaces. Answered with the popup's koid, which the caller's next
    /// `create_window` claims.
    CreatePopup {
        parent_koid: u64,
        positioner: fidl_camellia_window::Positioner,
        reply: std::sync::mpsc::Sender<Result<u64, String>>,
    },
    /// A8 phase 4a (E2a): a shell client asked the fasync worker to do
    /// something FIDL-shaped. Answers come back through
    /// `crate::shell::events()`, not through this channel.
    Shell(crate::shell::Request),
    /// G6: an application asked the fasync worker to run one FIDL-shaped job.
    /// The closure crosses the thread (it is `Send`); the future it builds
    /// does not have to be, which is what lets it hold FIDL proxies. Answers
    /// travel back through whatever channel the closure captured.
    Run(crate::shell::WorkerJob),
    /// A8 phase 2a: a window was dropped; tear it down.
    CloseWindow {
        koid: u64,
    },
    /// S3.5: which window a file dialog belongs to (`chooser.rs`), answered
    /// from the loop's window table.
    DialogParent {
        reply: futures::channel::oneshot::Sender<Option<fidl_fuchsia_ui_views::ViewRef>>,
    },
    /// Attach an externally-created child view (e.g. `camellia-media-player`'s
    /// video view) as a Flatland child viewport inside the main window.
    EmbedChildViewport {
        /// BR8: target window koid, or `None` for the process's main window.
        host_koid: Option<u64>,
        name: String,
        token: fidl_fuchsia_ui_views::ViewportCreationToken,
        /// BR1: pointer samples inside it are passed to the child.
        interactive: bool,
        /// BR2: drawn under the window's picture, on this backdrop (linear).
        under: Option<fidl_fuchsia_ui_composition::ColorRgba>,
    },
    /// BR8: serialize child viewport placement onto the worker loop alongside
    /// `Present()`, keyed by host window koid.
    PlaceChildViewport {
        host_koid: Option<u64>,
        name: String,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// BR9: recolour the backdrop under a child viewport embedded under the
    /// window (linear), on the worker loop like its placement.
    SetChildViewportBackdrop {
        host_koid: Option<u64>,
        name: String,
        color: fidl_fuchsia_ui_composition::ColorRgba,
    },
    /// BR8: serialize child viewport removal onto the worker loop alongside
    /// `Present()`, keyed by host window koid.
    RemoveChildViewport {
        host_koid: Option<u64>,
        name: String,
    },
}

impl std::fmt::Debug for RuntimeMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CreateView(a) => f.debug_tuple("CreateView").field(a).finish(),
            Self::Window { koid, msg } => {
                f.debug_struct("Window").field("koid", koid).field("msg", msg).finish()
            }
            Self::SpawnToplevel { request, .. } => {
                f.debug_struct("SpawnToplevel").field("request", request).finish_non_exhaustive()
            }
            Self::CreatePopup { parent_koid, positioner, .. } => f
                .debug_struct("CreatePopup")
                .field("parent_koid", parent_koid)
                .field("positioner", positioner)
                .finish_non_exhaustive(),
            Self::Shell(r) => f.debug_tuple("Shell").field(r).finish(),
            Self::Run(_) => f.write_str("Run(..)"),
            Self::CloseWindow { koid } => {
                f.debug_struct("CloseWindow").field("koid", koid).finish()
            }
            Self::DialogParent { .. } => f.write_str("DialogParent"),
            Self::EmbedChildViewport { host_koid, name, .. } => f
                .debug_struct("EmbedChildViewport")
                .field("host_koid", host_koid)
                .field("name", name)
                .finish_non_exhaustive(),
            Self::PlaceChildViewport { host_koid, name, x, y, w, h } => f
                .debug_struct("PlaceChildViewport")
                .field("host_koid", host_koid)
                .field("name", name)
                .field("x", x)
                .field("y", y)
                .field("w", w)
                .field("h", h)
                .finish(),
            Self::SetChildViewportBackdrop { host_koid, name, .. } => f
                .debug_struct("SetChildViewportBackdrop")
                .field("host_koid", host_koid)
                .field("name", name)
                .finish_non_exhaustive(),
            Self::RemoveChildViewport { host_koid, name } => f
                .debug_struct("RemoveChildViewport")
                .field("host_koid", host_koid)
                .field("name", name)
                .finish(),
        }
    }
}

/// What the winit thread knows about a toplevel it wants, reduced to the parts
/// Camellia can actually honour.
///
/// The rest of `winit::WindowAttributes` is deliberately discarded here rather
/// than plumbed and ignored later: Flatland sizing is parent-authoritative and
/// there is no size-negotiation protocol, so `position`, `resizable` and the
/// min/max bounds have no channel to travel down (SHELL_ARCHITECTURE section
/// 3g). `decorations` is discarded too -- it is per-koid state the runtime
/// declares itself with `WindowSelf.SetDecorations`, not something the window
/// manager reads from a spawn.
#[derive(Debug, Clone, Default)]
pub struct SpawnRequest {
    pub title: Option<String>,
    pub size: Option<(u32, u32)>,
}

impl SpawnRequest {
    /// The `camellia:*` annotations that carry this request to the window
    /// manager. They are read **before** the viewport is created, which is what
    /// gets a spawned window's first frame right; A3's geometry registration
    /// still follows and still records the restore size.
    pub fn annotations(&self) -> Vec<fidl_fuchsia_element::Annotation> {
        let mut out = Vec::new();
        let mut push = |key: &str, value: String| {
            out.push(fidl_fuchsia_element::Annotation {
                key: fidl_fuchsia_element::AnnotationKey {
                    namespace: "camellia".to_string(),
                    value: key.to_string(),
                },
                value: fidl_fuchsia_element::AnnotationValue::Text(value),
            });
        };
        if let Some(t) = self.title.as_ref().filter(|t| !t.trim().is_empty()) {
            push("title", t.clone());
        }
        if let Some((w, h)) = self.size {
            push("preferred_width", w.to_string());
            push("preferred_height", h.to_string());
        }
        out
    }
}

/// A sender that stamps its window's koid onto every message.
///
/// Pumps and callbacks hold one of these rather than the raw channel, so a
/// sender cannot forget which window it belongs to -- the address travels with
/// the handle instead of with each call site.
#[derive(Clone, Debug)]
pub struct WindowTx {
    koid: u64,
    tx: mpsc::UnboundedSender<RuntimeMessage>,
}

impl WindowTx {
    pub fn new(koid: u64, tx: mpsc::UnboundedSender<RuntimeMessage>) -> Self {
        Self { koid, tx }
    }

    /// Send to this window. A closed channel just means the loop has exited.
    pub fn send(&self, msg: Message) {
        let _ = self.tx.unbounded_send(RuntimeMessage::Window { koid: self.koid, msg });
    }

    #[cfg(test)]
    pub fn koid_for_test(&self) -> u64 {
        self.koid
    }

    /// The unaddressed channel, for the few process-level messages a window has
    /// to raise about itself -- notably its own teardown.
    pub fn tx_raw(&self) -> &mpsc::UnboundedSender<RuntimeMessage> {
        &self.tx
    }
}

/// What `FuchsiaCompositor` needs to arm a buffer-release fence: where to send
/// the notification, and whose scope the waiting task belongs to.
pub struct ReleaseSink {
    pub tx: WindowTx,
    pub scope: fasync::ScopeHandle,
}

/// B30: what kind of view a `WindowRuntime` hosts, recorded as its Inspect
/// node's `role`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowRole {
    /// An application toplevel.
    Window,
    /// An E1 shell surface (panel, dock, launcher, wallpaper).
    ShellSurface,
    /// An A8 popup.
    Popup,
}

impl WindowRole {
    pub fn as_str(self) -> &'static str {
        match self {
            WindowRole::Window => "window",
            WindowRole::ShellSurface => "shell_surface",
            WindowRole::Popup => "popup",
        }
    }
}

/// B30: a window's Inspect node name -- its `ViewRef` koid in decimal, the
/// identifier every log line and the window manager already use for it.
pub fn inspect_node_name(koid: u64) -> String {
    koid.to_string()
}

/// B27 drill: whether the fault injector fails this `pump` visit. A popup
/// fails on its second visit -- after it has come up, so the failure is a
/// running window's, and while its parent is alive, which is the property
/// under test. Nothing else ever fails.
#[cfg(any(test, feature = "fault_injector"))]
pub fn fault_injection_fires(is_popup: bool, visit: u64) -> bool {
    is_popup && visit == 2
}

/// The one deadline the process should arm, given what each window wants.
///
/// Pure, and separated from the loop so the coalescing rule is pinned by a test
/// rather than by a device run. `None` means **no timer at all** -- which is the
/// property B11's trim and B12b's release were both built around, and the reason
/// neither of them polls: a desktop where nothing is armed must do no work.
pub fn earliest_deadline<I>(wants: I) -> Option<zx::MonotonicInstant>
where
    I: IntoIterator<Item = Option<zx::MonotonicInstant>>,
{
    wants.into_iter().flatten().min()
}

/// Everything `run_runtime` used to hold as loop-local state, for one window.
pub struct WindowRuntime {
    pub koid: u64,
    pub window: FuchsiaWindow,
    pub surface: Arc<Mutex<FuchsiaSurface>>,
    /// B28: notified whenever the worker frees a buffer or changes the pool,
    /// so a render waiting in the buffer provider (winit thread) can proceed.
    /// Owned here rather than by the surface because a rebuild replaces the
    /// surface in place and a waiter must still be woken by it.
    buffer_freed: Arc<std::sync::Condvar>,
    /// Owns this window's pumps and release-fence watchers. Dropping the
    /// `WindowRuntime` drops this, and `Scope::drop` aborts every task in it --
    /// which is what a closing window will need, and what the previous
    /// `Task::detach()` could never provide.
    scope: fasync::Scope,
    tx: WindowTx,
    /// S3.4: a dialog (`CreateTransient`). Closed when its parent viewport
    /// goes: the window manager can remove a dialog before its `ViewRef`
    /// resolves (its parent closed at once), and then has no close watcher
    /// to ask, so the viewport is the only signal the client gets.
    pub(crate) is_dialog: bool,

    envelope_policy: crate::envelope::EnvelopePolicy,
    visibility_policy: crate::visibility::VisibilityPolicy,

    present_metrics: PresentMetrics,
    envelope_metrics: EnvelopeInspect,
    visibility_metrics: VisibilityInspect,

    compositor: FuchsiaCompositor,
    redraw: RedrawLedger,
    watchdog: LivenessWatchdog,
    visibility: crate::visibility::VisibilityState,

    pending_frame: Option<PresentRequest>,
    presents_total: u64,
    surface_generation: u64,
    next_content_id_base: u64,
    /// Surfaces replaced by a rebuild, kept until a frame lands in their
    /// successor so their images are released to Scenic only once nothing on
    /// screen can still be one of them. Before B29 this also kept their
    /// mappings alive for an in-flight render; that is now the render's own
    /// keep-alive (`FuchsiaBufferInfo.keep_alive`).
    retired_surfaces: Vec<FuchsiaSurface>,
    surface_needs_present: bool,
    pool_starved: bool,
    release_flush_pending: bool,
    trim_deadline: Option<zx::MonotonicInstant>,
    release_deadline: Option<zx::MonotonicInstant>,

    window_self: Option<fidl_camellia_window::WindowSelfProxy>,
    last_title: Option<String>,
    /// G4b: the cursor this window asked the window manager for.
    cursor: crate::cursor::CursorWanted,
    /// B30: what this view is; A17: only a `Window` has a preferred geometry.
    role: WindowRole,
    /// B30: this window's `windows/<koid>` Inspect node. Declared after every
    /// metrics handle so it drops after them.
    _inspect_node: fuchsia_inspect::Node,
    /// B27 drill: how many times `pump` has run, for the fault injector.
    #[cfg(feature = "fault_injector")]
    pump_visits: u64,
}

impl WindowRuntime {
    /// S3.5: whether a file dialog may belong to this window: an ordinary
    /// window, not a popup, shell surface or dialog.
    pub(crate) fn can_parent_dialog(&self) -> bool {
        self.role == WindowRole::Window && !self.is_dialog
    }

    /// Build the per-window state around an already-created Flatland view.
    ///
    /// B30: the window's Inspect subtree is `windows/<koid>` under `windows`
    /// (the process's `root/windows`), tagged with its `role`, and owned here
    /// so it disappears with the window. Before B30 every window wrote its
    /// nodes straight under the root, so two windows produced duplicate
    /// siblings and a selector read an arbitrary one.
    pub async fn new(
        window: FuchsiaWindow,
        koid: u64,
        tx: mpsc::UnboundedSender<RuntimeMessage>,
        windows: &fuchsia_inspect::Node,
        role: WindowRole,
    ) -> Result<Self, anyhow::Error> {
        let inspect_node = windows.create_child(inspect_node_name(koid));
        inspect_node.record_string("role", role.as_str());
        let inspect_root = &inspect_node;
        let tx = WindowTx::new(koid, tx);
        let present_metrics = PresentMetrics::new(inspect_root);
        let envelope_policy = crate::envelope::policy_from_env();
        let (env_w, env_h) = envelope_policy.envelope_for(window.width, window.height);
        let surface = FuchsiaSurface::new(
            &window.flatland,
            &window.allocator,
            window.width,
            window.height,
            env_w,
            env_h,
            0,
            100,
            PoolCarry::initial(inspect_root, RENDER_BUFFER_COUNT),
        )
        .await?;
        let envelope_metrics = EnvelopeInspect::new(inspect_root, envelope_policy);
        envelope_metrics.sync(&surface);
        let visibility_policy = crate::visibility::policy_from_env();

        Ok(Self {
            koid,
            window,
            surface: Arc::new(Mutex::new(surface)),
            buffer_freed: Arc::new(std::sync::Condvar::new()),
            scope: fasync::Scope::new(),
            tx,
            is_dialog: false,
            envelope_policy,
            visibility_policy,
            present_metrics,
            envelope_metrics,
            visibility_metrics: VisibilityInspect::new(inspect_root),
            compositor: FuchsiaCompositor::new(),
            redraw: RedrawLedger::new(),
            watchdog: LivenessWatchdog::new(),
            visibility: crate::visibility::VisibilityState::new(visibility_policy),
            pending_frame: None,
            presents_total: 0,
            surface_generation: 0,
            next_content_id_base: 200,
            retired_surfaces: Vec::new(),
            // Starts true so the very first buffer is guaranteed a frame.
            surface_needs_present: true,
            pool_starved: false,
            release_flush_pending: false,
            trim_deadline: None,
            release_deadline: None,
            window_self: None,
            last_title: None,
            cursor: Default::default(),
            role,
            _inspect_node: inspect_node,
            #[cfg(feature = "fault_injector")]
            pump_visits: 0,
        })
    }

    pub fn tx(&self) -> WindowTx {
        self.tx.clone()
    }

    /// B28: the condition variable the buffer provider waits on.
    pub fn buffer_freed(&self) -> Arc<std::sync::Condvar> {
        self.buffer_freed.clone()
    }

    /// B28: wake any render waiting for a buffer. Called after every change
    /// that can free one; a missed call costs a waiter one timeout, not a hang.
    fn pool_changed(&self) {
        self.buffer_freed.notify_all();
    }

    pub fn scope(&self) -> fasync::ScopeHandle {
        self.scope.to_handle()
    }

    fn release_sink(&self) -> ReleaseSink {
        ReleaseSink { tx: self.tx.clone(), scope: self.scope.to_handle() }
    }

    /// Start the four pumps that feed this window. Deliberately **not** done in
    /// `new`: a spawned window's pumps must not run until `create_window` has
    /// returned on the winit thread, or an injected event addressed to a
    /// `WindowId` the loop has not created yet goes nowhere -- which is E0a
    /// (see the design doc §4.4).
    pub fn start_pumps(&self) {
        let scope = self.scope.to_handle();
        crate::spawn_flatland_event_pump(
            self.window.flatland.take_event_stream(),
            self.tx.clone(),
            &scope,
        );
        crate::spawn_layout_pump(
            self.window.parent_viewport_watcher.clone(),
            self.tx.clone(),
            &scope,
        );
        crate::spawn_status_pump(
            self.window.parent_viewport_watcher.clone(),
            self.tx.clone(),
            &scope,
            self.is_dialog.then_some(self.koid),
        );
        crate::input::spawn_input_pumps(&self.window, self.koid, &scope);
    }

    /// A8 phase 4a: the pumps an E1 **shell surface** needs.
    ///
    /// Pointer, keyboard and layout — a panel is clicked and can host a menu,
    /// so it wants both input streams, and it is resized by the window manager
    /// like anything else. It has **no focus, no window state and no close
    /// negotiation**, so the three pumps that ask about those are omitted;
    /// running them made a panel burn 200 rejected FIDL round trips over ten
    /// seconds at every launch (see `crate::shell::SurfaceRole`).
    pub fn start_shell_pumps(&self) {
        let scope = self.scope.to_handle();
        crate::spawn_flatland_event_pump(
            self.window.flatland.take_event_stream(),
            self.tx.clone(),
            &scope,
        );
        crate::spawn_layout_pump(
            self.window.parent_viewport_watcher.clone(),
            self.tx.clone(),
            &scope,
        );
        crate::spawn_status_pump(
            self.window.parent_viewport_watcher.clone(),
            self.tx.clone(),
            &scope,
            None,
        );
        crate::input::spawn_shell_input_pumps(&self.window, self.koid, &scope);
    }

    /// A8 phase 3: the pumps a **popup** needs, which is fewer.
    ///
    /// A popup has no focus, no window state and no close negotiation -- it is
    /// dismissed through its own `Popup` channel, not through
    /// `WatchCloseRequested`. Running the window pumps on one is not merely
    /// redundant: `WatchFocused`/`WatchState` are rejected for a koid that is
    /// not a window, and the retry loop then re-asks every 100 ms for the
    /// life of the menu. The first FEMU pass produced ~130 rejected pairs in
    /// 13 seconds from a single open popup.
    pub fn start_popup_pumps(&self) {
        let scope = self.scope.to_handle();
        crate::spawn_flatland_event_pump(
            self.window.flatland.take_event_stream(),
            self.tx.clone(),
            &scope,
        );
        crate::spawn_layout_pump(
            self.window.parent_viewport_watcher.clone(),
            self.tx.clone(),
            &scope,
        );
        crate::spawn_status_pump(
            self.window.parent_viewport_watcher.clone(),
            self.tx.clone(),
            &scope,
            None,
        );
        crate::input::spawn_popup_input_pumps(&self.window, self.koid, &scope);
    }

    /// C6: declare that this window draws its own decorations.
    ///
    /// Per window, not per process: the window manager parks the declaration
    /// against the koid until the `ViewRef` resolves, and a window that never
    /// declares gets a second titlebar above its own headerbar.
    pub fn declare_decorations(&mut self) {
        match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
            Ok(proxy) => {
                let Some(view_ref) = crate::views::for_call(self.koid, "SetDecorations") else {
                    return;
                };
                if let Err(e) = proxy
                    .set_decorations(view_ref, fidl_camellia_window::DecorationMode::ClientSide)
                {
                    log::warn!("SetDecorations failed: {:?}", e);
                } else {
                    log::info!("C6: declared client-side decorations for koid {}", self.koid);
                    self.window_self = Some(proxy);
                }
            }
            Err(e) => log::warn!(
                "C6: failed to connect to camellia.window/WindowSelf to declare decorations: {:?}",
                e
            ),
        }
    }

    /// C6c: ask the window manager for a state (advisory).
    fn request_state(&mut self, state: fidl_camellia_window::WindowState) {
        let koid = self.koid;
        let Some(view_ref) = crate::views::for_call(koid, "RequestState") else { return };
        if let Some(proxy) = self.window_self() {
            match proxy.request_state(view_ref, state) {
                Ok(()) => log::info!("C6c: requested window state {:?}", state),
                Err(e) => {
                    log::warn!("C6c: RequestState failed: {:?}", e);
                    self.window_self = None;
                    crate::wm_link::mark_gone("a WindowSelf call failed");
                }
            }
        }
    }

    /// G4b: send `WindowSelf.SetCursor` if the cursor changed. One-way; a
    /// failure leaves it unsent, to go with the next change.
    fn send_cursor(&mut self, send: Option<fidl_camellia_window::Cursor>) {
        let Some(cursor) = send else { return };
        let koid = self.koid;
        let view_ref = crate::views::for_call(koid, "SetCursor");
        let (Some(proxy), Some(view_ref)) = (self.window_self(), view_ref) else {
            self.cursor.unsent();
            return;
        };
        if let Err(e) = proxy.set_cursor(view_ref, &cursor) {
            log::warn!("SetCursor failed: {e:?}");
            crate::wm_link::note_error("SetCursor", &e);
            if crate::wm_link::gone() {
                self.window_self = None;
            }
            self.cursor.unsent();
        }
    }

    /// Reconnect `WindowSelf` if a previous call found the channel closed (the
    /// window manager went away or restarted).
    fn window_self(&mut self) -> Option<&fidl_camellia_window::WindowSelfProxy> {
        if self.window_self.is_none() {
            match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
                Ok(proxy) => self.window_self = Some(proxy),
                Err(e) => {
                    log::warn!("Failed to connect to camellia.window/WindowSelf: {:?}", e)
                }
            }
        }
        self.window_self.as_ref()
    }

    /// The earlier of B11's envelope trim and B12b's collection release.
    ///
    /// The loop arms **one** timer at the minimum across all windows, so a
    /// desktop where nothing is armed holds no timer at all -- the property both
    /// features were built around, and the reason neither uses a poll.
    pub fn next_deadline(&self) -> Option<zx::MonotonicInstant> {
        match (self.trim_deadline, self.release_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// B23b -- take one watchdog observation, reporting a violation if this is
    /// the one that crosses the threshold. Called on **both** sides of the
    /// handler so a present this iteration is about to issue cannot
    /// retroactively excuse a stall that was already there.
    pub fn observe_liveness(&mut self) {
        let violation = self.watchdog.observe(WatchdogInput {
            frame_ready: self.pending_frame.is_some(),
            dirty: self.redraw.owed() > 0 || self.surface_needs_present,
            awaiting_render: self.redraw.awaiting_render(),
            pool_starved: self.pool_starved,
            parked: !self.visibility.is_visible(),
            credits: self.compositor.present_credits as u32,
            presents_total: self.presents_total,
            now_ns: zx::MonotonicInstant::get().into_nanos(),
        });
        if let Some(v) = violation {
            log::warn!(
                "present-liveness violation (episode {}): {} frame periods with work owed, \
                 a present credit in hand and nothing presented (frame_ready={}, owed={}, \
                 surface_needs_present={}, credits={}, pool_starved={}). \
                 Detection only -- not recovering.",
                v.episode,
                v.frames_late,
                self.pending_frame.is_some(),
                self.redraw.owed(),
                self.surface_needs_present,
                self.compositor.present_credits,
                self.pool_starved,
            );
            fuchsia_trace::instant!(
                "camellia",
                "present-liveness-violation",
                fuchsia_trace::Scope::Process,
                "episode" => v.episode,
                "frames_late" => v.frames_late
            );
        }
        self.present_metrics.liveness_violations_total.set(self.watchdog.violations());
        self.present_metrics.liveness_in_violation.set(self.watchdog.in_violation() as u64);
    }
}

impl WindowRuntime {
    /// One message for this window. The arms are `run_runtime`'s, moved
    /// verbatim; only the names they touch moved onto `self`.
    pub async fn handle(&mut self, msg: Message) -> Result<(), anyhow::Error> {
        let sink = self.release_sink();
        match msg {
            Message::OnNextFrameBegin(values) => {
                self.compositor.on_next_frame_begin(&values);
                // B12b: a release that could not be flushed for want of
                // a credit gets one here.
                if self.release_flush_pending
                    && self.compositor.present_bare(
                        &self.window,
                        self.compositor.target_present_time(),
                        &sink,
                    )?
                {
                    self.release_flush_pending = false;
                    self.presents_total += 1;
                    self.present_metrics.presents_total.add(1);
                }
                self.present_metrics.present_credits.set(self.compositor.present_credits as u64);
            }
            Message::OnFramePresented => {}
            Message::OnError(e) => {
                log::error!("Flatland error in loop: {:?}", e);
                return Err(anyhow::anyhow!("Flatland error: {e:?}"));
            }
            Message::FlatlandClosed => {
                return Err(anyhow::anyhow!("Flatland event stream closed"));
            }
            Message::Resize { width, height } => {
                // Decide under the lock; allocate outside it (B29 item 1).
                let decision = {
                    let mut surf = self.surface.lock().unwrap();
                    if self.visibility.is_released() {
                        // B12b: while released, do not allocate. Record the
                        // size and let the wake's rebuild allocate for it --
                        // there is no point owning buffers for a window that
                        // is not in the scene graph, and allocating here
                        // *strands* them: a `Released` window holds no
                        // release timer, so nothing would ever hand them
                        // back. That was the `state = released` beside
                        // `pool_size = 3` the third FEMU pass found.
                        //
                        // The configure is deliberately not injected either:
                        // the wake path injects one at the current size, and
                        // injecting now would only tempt iced into a render
                        // with nowhere to put it.
                        if width != surf.width || height != surf.height {
                            surf.adopt_size_while_released(width, height);
                        }
                        None
                    } else if width != surf.width || height != surf.height {
                        // B11: try to serve the new size out of the existing
                        // envelope first. This is the path that makes a live
                        // resize affordable -- no sysmem round trip, no VMO
                        // map/unmap, no image re-registration, just a re-crop.
                        let decision =
                            surf.resize_within_envelope(self.envelope_policy, width, height)?;
                        if decision == SizeChange::Fit {
                            log::debug!(
                                "B11: {}x{} served from the {}x{} envelope",
                                width,
                                height,
                                surf.envelope_width,
                                surf.envelope_height
                            );
                        }
                        Some(decision)
                    } else {
                        None
                    }
                };
                if let Some(decision) = decision {
                    match decision {
                        SizeChange::Fit => {
                            self.envelope_metrics.fits_total.add(1);
                            self.envelope_metrics.sync(&self.surface.lock().unwrap());
                        }
                        SizeChange::Grow { width: new_env_w, height: new_env_h } => {
                            log::info!(
                                "Resizing surface to {}x{} (envelope {}x{})",
                                width,
                                height,
                                new_env_w,
                                new_env_h
                            );
                            self.rebuild_surface(width, height, new_env_w, new_env_h).await?;
                            self.envelope_metrics.grows_total.add(1);
                        }
                    }
                    winit_fuchsia::inject_resize(self.koid, width, height);
                    // A fit keeps the old pixels, which were painted for a
                    // different logical size, and a grow starts from a blank
                    // collection; both are owed a repaint even if the app
                    // dedupes the resize (ROADMAP A10/B10.4).
                    self.surface_needs_present = true;
                    // Any render in flight was for the previous size.
                    self.redraw.abandoned();
                    self.present_metrics.surface_needs_present.set(1);
                    // B11: the window is resizing, so hold off trimming.
                    self.trim_deadline = Some(
                        zx::MonotonicInstant::get()
                            + zx::MonotonicDuration::from_millis(
                                self.envelope_policy.trim_ms as i64,
                            ),
                    );
                }
            }
            Message::BufferReleased { content_id } => {
                let mut surf = self.surface.lock().unwrap();
                surf.release_by_content_id(content_id);
                drop(surf);
                self.pool_changed();
            }
            Message::RequestRedraw => {
                self.redraw.request();
            }
            Message::FrameDropped => {
                // B16a: nothing was paid, and we are free -- and
                // obliged -- to ask again.
                self.redraw.abandoned();
            }
            Message::PresentFrame(req) => {
                self.redraw.frame_rendered();
                if let Some(old) = self.pending_frame.replace(req) {
                    // The superseded frame reserved (and filled) a sysmem
                    // buffer but was never presented; release it only if it
                    // belongs to the current generation (retired generations
                    // are freed wholesale via `retired_surfaces`).
                    let mut surf = self.surface.lock().unwrap();
                    if old.generation == surf.generation {
                        surf.release_by_index(old.buffer_index);
                    }
                    drop(surf);
                    self.pool_changed();
                    self.present_metrics.frames_superseded_total.add(1);
                }
            }
            Message::SetTitle(raw_title) => {
                // BR8: strip dangerous bidi/control characters and truncate to
                // FIDL's `MAX_TITLE_LENGTH` (512 bytes) on a UTF-8 char
                // boundary so a long title never fails FIDL encoding.
                let title =
                    sanitize_title(&raw_title, fidl_camellia_window::MAX_TITLE_LENGTH as usize);
                if self.last_title.as_deref() != Some(title.as_str()) {
                    // Read the koid before the `&mut self` borrow the
                    // reconnect helper takes.
                    let koid = self.koid;
                    let view_ref = crate::views::for_call(koid, "SetTitle");
                    if let (Some(proxy), Some(view_ref)) = (self.window_self(), view_ref) {
                        match proxy.set_title(view_ref, &title) {
                            Ok(()) => {
                                // BR6 (#6) / BR8: never log the title text
                                // itself (may carry a browser page title or
                                // user document name).
                                log::debug!("Published window title ({} bytes)", title.len());
                                self.last_title = Some(title);
                            }
                            Err(e) => {
                                // Only a closed channel means the WM went
                                // away (H7, wm_link.rs); a client-side error
                                // must never sever the process from the WM.
                                log::warn!("SetTitle failed: {:?}", e);
                                crate::wm_link::note_error("SetTitle", &e);
                                if crate::wm_link::gone() {
                                    self.window_self = None;
                                }
                            }
                        }
                    }
                }
            }
            Message::SetCursorIcon(icon) => {
                let send = self.cursor.set_icon(icon);
                self.send_cursor(send);
            }
            Message::SetCursorVisible(visible) => {
                let send = self.cursor.set_visible(visible);
                self.send_cursor(send);
            }
            Message::StartGrab(edge) => {
                // Reuses the `WindowSelf` connection the C6 decoration
                // declaration opened (never a new one once the window
                // manager has gone; wm_link.rs).
                let koid = self.koid;
                let view_ref = crate::views::for_call(koid, "StartMove/StartResize");
                if let (Some(proxy), Some(view_ref)) = (self.window_self(), view_ref) {
                    let sent = match edge {
                        None => proxy.start_move(view_ref),
                        Some(edge) => proxy.start_resize(view_ref, edge),
                    };
                    match sent {
                        Ok(()) => log::info!("C6a: requested {:?}", edge),
                        Err(e) => {
                            log::warn!("C6a: StartMove/StartResize failed: {:?}", e);
                            self.window_self = None;
                            crate::wm_link::mark_gone("a WindowSelf call failed");
                        }
                    }
                }
            }
            Message::Unminimize => {
                match crate::input::unminimize_request(crate::input::is_minimized(self.koid)) {
                    Some(state) => self.request_state(state),
                    None => {
                        log::debug!("C6c: un-minimize of a window that is not minimized; ignored")
                    }
                }
            }
            Message::RequestWindowState(state) => self.request_state(state),
            Message::RequestSize { width, height } => {
                // Debug, not info: an autosizing popup asks on every redraw
                // (B31). The request that actually changes something is logged
                // at info by `popup::resize`.
                log::debug!("A8: window {} asks to be {width}x{height} (logical)", self.koid);
                // Autosize: only a popup can take a size from its content --
                // the window manager sizes a window from its own policy and a
                // shell surface from `SetShellSize`. A toplevel's request is
                // ignored here rather than refused, since iced's `window::
                // resize` reaches this too.
                if crate::popup::is_popup(self.koid) {
                    if let Err(e) = crate::popup::resize(self.koid, width, height) {
                        log::warn!("A8: autosize of popup {} failed: {e}", self.koid);
                    }
                }
            }
            Message::CloseSelf => {
                // Route it back out as a process-level message: this window
                // cannot drop itself from inside its own handler.
                let _ = self
                    .tx
                    .tx_raw()
                    .unbounded_send(RuntimeMessage::CloseWindow { koid: self.koid });
            }
            Message::ViewportStatus { connected } => {
                use crate::visibility::VisibilityEffect;
                let now_ns = zx::MonotonicInstant::get().into_nanos();
                match self.visibility.on_status(connected, now_ns) {
                    VisibilityEffect::Park => {
                        log::info!(
                            "B12b: detached from the display -- parking (release in {} ms)",
                            self.visibility_policy.release_ms
                        );
                        self.visibility_metrics.parks_total.add(1);
                        if self.koid == crate::views::main_koid() {
                            crate::visibility::publish_main_window(false);
                        }
                        // The standard winit signal. iced does not
                        // handle `Occluded` at all, so this provokes
                        // nothing today; parking is achieved entirely by
                        // the loop declining to inject `RedrawRequested`,
                        // which is the only way this runtime renders.
                        winit_fuchsia::inject_window_event(
                            self.koid,
                            winit_core::event::WindowEvent::Occluded(true),
                        );
                    }
                    VisibilityEffect::Wake { rebuild } => {
                        log::info!(
                            "B12b: re-attached to the display -- waking (rebuild={rebuild})"
                        );
                        winit_fuchsia::inject_window_event(
                            self.koid,
                            winit_core::event::WindowEvent::Occluded(false),
                        );
                        if self.koid == crate::views::main_koid() {
                            crate::visibility::publish_main_window(true);
                        }
                        // Keyed on the buffers actually being gone
                        // rather than on the state machine's word for
                        // it: a `Resize` can land between the release
                        // and the wake and rebuild the collection
                        // first, and rebuilding it twice would be one
                        // sysmem round trip for nothing.
                        let released_size = {
                            let surf = self.surface.lock().unwrap();
                            surf.buffers.is_empty().then_some((surf.width, surf.height))
                        };
                        if let Some((w, h)) = released_size {
                            let (env_w, env_h) = self.envelope_policy.envelope_for(w, h);
                            self.rebuild_surface(w, h, env_w, env_h).await?;
                            // Byte-for-byte the resize-rebuild path
                            // (B10.6): configure, then guarantee a
                            // repaint into the blank collection.
                            winit_fuchsia::inject_resize(self.koid, w, h);
                        }
                        self.surface_needs_present = true;
                        self.redraw.abandoned();
                        self.present_metrics.surface_needs_present.set(1);
                        self.release_flush_pending = false;
                    }
                    VisibilityEffect::Release | VisibilityEffect::None => {}
                }
                self.visibility_metrics.sync(&self.visibility, now_ns);
            }
            Message::WindowCreated { width, height } => {
                // A17: a preferred geometry is a *window's* request. A popup is
                // sized by its positioner and a shell surface by E1, and
                // registering theirs used to hand a popup's size to whichever
                // application the window manager was launching at the time.
                if self.role == WindowRole::Window {
                    match crate::wm_link::connect::<
                        fidl_camellia_window::WindowGeometryRegistryMarker,
                    >() {
                        Ok(proxy) => {
                            let sent =
                                crate::views::for_call(self.koid, "RegisterPreferredGeometry").map(
                                    |view_ref| {
                                        proxy.register_preferred_geometry(view_ref, width, height)
                                    },
                                );
                            match sent {
                                Some(Ok(())) => {
                                    log::info!("Sent preferred geometry: {}x{}", width, height)
                                }
                                Some(Err(e)) => {
                                    log::warn!("Failed to send RegisterPreferredGeometry: {:?}", e)
                                }
                                // Not sent; `for_call` logged why.
                                None => {}
                            }
                        }
                        Err(e) => {
                            log::warn!("Failed to connect to WindowGeometryRegistry: {:?}", e);
                        }
                    }
                }
                // Deliver the app's initial "configure" (ROADMAP B10.6).
                // `create_window` sets the winit window size by writing the
                // cached value directly, without ever emitting a
                // `SurfaceResized` event — and cosmic/iced does not draw its
                // first frame until it receives that event. A window whose
                // viewport size changes after connect gets one from the
                // resulting `Message::Resize`; a *stored-geometry* window is
                // already at its final size at connect, so no `Message::Resize`
                // ever fires and it stays blank until a manual resize supplies
                // the configure. Emit it here (this message fires exactly when
                // cosmic created its window) at the surface size, so the app
                // lays out to match the sysmem buffer and paints its first
                // frame. B10.4/B10.5 then guarantee that frame is presented.
                let (surf_width, surf_height) = {
                    let surf = self.surface.lock().unwrap();
                    (surf.width, surf.height)
                };
                winit_fuchsia::inject_resize(self.koid, surf_width, surf_height);
                self.surface_needs_present = true;
                self.redraw.abandoned();
                self.present_metrics.surface_needs_present.set(1);
            }
        }
        Ok(())
    }

    /// A deadline fired somewhere in the process; see whether it was one of
    /// ours. Each window checks its own, which is what lets the loop arm a
    /// single timer at the minimum across all of them.
    pub async fn on_deadline(&mut self, now: zx::MonotonicInstant) -> Result<(), anyhow::Error> {
        let sink = self.release_sink();
        if self.release_deadline.is_some_and(|d| d <= now) {
            // B12b: the window has been parked for longer than the debounce.
            // Hand the whole collection back -- at 4K that is ~100 MB.
            let now_ns = zx::MonotonicInstant::get().into_nanos();
            self.release_deadline = None;
            if self.visibility.on_deadline(now_ns) == crate::visibility::VisibilityEffect::Release {
                let mut surf = self.surface.lock().unwrap();
                log::info!(
                    "B12b: parked for {} ms -- releasing the {}x{} buffer collection",
                    self.visibility_policy.release_ms,
                    surf.envelope_width,
                    surf.envelope_height
                );
                surf.release_buffers(&self.window.flatland, &self.window.picture);
                // B28: nothing fits a released pool, so a waiting render
                // should give up now rather than at its timeout.
                self.buffer_freed.notify_all();
                // B26: the root no longer shows our buffer, so the bare
                // present below may hand its fence over.
                self.compositor.content_cleared();
                self.envelope_metrics.sync(&surf);
                drop(surf);
                // A queued frame lives in a buffer that no longer exists.
                self.pending_frame = None;
                // The trim has nothing left to trim.
                self.trim_deadline = None;
                self.visibility_metrics.collections_released_total.add(1);
                self.visibility_metrics.sync(&self.visibility, now_ns);
                // Flatland only acts on `Present()`, so without this the
                // images stay registered and Scenic keeps the VMOs: the
                // release would free the mappings and nothing else.
                self.release_flush_pending = !self.compositor.present_bare(
                    &self.window,
                    self.compositor.target_present_time(),
                    &sink,
                )?;
                if self.release_flush_pending {
                    log::info!(
                        "B12b: no present credit to flush the release with;                              deferring to the next credit grant"
                    );
                } else {
                    self.presents_total += 1;
                    self.present_metrics.presents_total.add(1);
                    self.present_metrics
                        .present_credits
                        .set(self.compositor.present_credits as u64);
                }
            }
        }
        if self.trim_deadline.is_some_and(|d| d <= now) {
            // B11: the resizing stopped and the envelope overshoots its
            // resting size by at least a block. Reallocate down to exactly
            // the logical size -- which is B10.1's policy, so a settled B11
            // window is byte-for-byte a B10.1 one.
            self.trim_deadline = None;
            let trim = {
                let surf = self.surface.lock().unwrap();
                let (w, h) = (surf.width, surf.height);
                let (target_w, target_h) = crate::envelope::trim_target(self.envelope_policy, w, h);
                // B12b: a released window has no envelope to trim, and
                // trimming would *allocate* one -- the same stranding as
                // the resize path above. The envelope dimensions do not
                // change at a release, so without this the re-arm below
                // would fire the trim repeatedly.
                let wanted = !self.visibility.is_released()
                    && crate::envelope::should_trim(
                        self.envelope_policy,
                        surf.envelope_width,
                        surf.envelope_height,
                        w,
                        h,
                    );
                if wanted {
                    log::info!(
                        "B11: trimming envelope {}x{} -> {}x{} (window {}x{})",
                        surf.envelope_width,
                        surf.envelope_height,
                        target_w,
                        target_h,
                        w,
                        h
                    );
                }
                wanted.then_some((w, h, target_w, target_h))
            };
            if let Some((w, h, target_w, target_h)) = trim {
                self.rebuild_surface(w, h, target_w, target_h).await?;
                self.envelope_metrics.trims_total.add(1);
                // The trimmed collection is blank; guarantee a repaint.
                self.surface_needs_present = true;
                self.redraw.abandoned();
                self.present_metrics.surface_needs_present.set(1);
            }
        }
        Ok(())
    }

    /// Replace this window's surface with a freshly allocated one of the given
    /// logical size and envelope, retiring the old one.
    ///
    /// The allocation -- sysmem negotiation plus Flatland image registration,
    /// several round trips -- runs **without** the surface lock. The winit
    /// thread takes that lock in softbuffer's buffer provider and present
    /// callback, so holding it here (as every rebuild did before B29) stalled
    /// the UI thread for the whole allocation on every grow, trim and wake.
    /// Only the swap is locked. A frame the winit thread renders into the old
    /// surface meanwhile belongs to the old generation and is dropped as
    /// obsolete, exactly as a frame racing a rebuild always was.
    ///
    /// The cumulative accounting and Inspect handles are moved over **at the
    /// swap**, not before the allocation: the old surface is still live while
    /// the new one is being built, and taking its carry early would have left
    /// it counting into nothing (and made a failed allocation irreversible).
    async fn rebuild_surface(
        &mut self,
        width: u32,
        height: u32,
        envelope_width: u32,
        envelope_height: u32,
    ) -> Result<(), anyhow::Error> {
        let generation = self.surface_generation.wrapping_add(1);
        let fresh = FuchsiaSurface::new(
            &self.window.flatland,
            &self.window.allocator,
            width,
            height,
            envelope_width,
            envelope_height,
            generation,
            self.next_content_id_base,
            PoolCarry::placeholder(RENDER_BUFFER_COUNT),
        )
        .await?;
        self.surface_generation = generation;
        self.next_content_id_base = self.next_content_id_base.wrapping_add(16);

        let mut surf = self.surface.lock().unwrap();
        let mut fresh = fresh;
        fresh.adopt_carry(surf.carry_over());
        let previous = std::mem::replace(&mut *surf, fresh);
        self.envelope_metrics.sync(&surf);
        drop(surf);
        // B28: a fresh pool is all free.
        self.pool_changed();
        // Keep only the currently displayed generation alive until a frame
        // lands in the new surface. If another rebuild happened before any
        // frame presented into `previous`, release `previous` immediately so
        // resize bursts cannot accumulate unbounded buffer collections.
        if self.retired_surfaces.is_empty() {
            self.retired_surfaces.push(previous);
        } else {
            let mut unused = previous;
            unused.release_images(&self.window.flatland);
            self.release_flush_pending = true;
        }
        log::debug!(
            "retired {} previous surface generation(s) pending a frame",
            self.retired_surfaces.len()
        );
        self.present_metrics.surface_rebuilds_total.add(1);
        Ok(())
    }

    /// Ask the application for a frame if one is owed and there is somewhere
    /// to put it -- the one place the runtime injects `RedrawRequested`
    /// (B26 made it one: the obsolete-frame path used to inject directly).
    fn request_render_if_owed(&mut self) {
        if self.pending_frame.is_some() || !self.redraw.wants_render(self.surface_needs_present) {
            return;
        }
        // B16c: is there anywhere to put a frame? Read **here**, not carried
        // over from the previous iteration.
        //
        // The first version cached this at the end of an iteration and read
        // it in the next one's inject branch, which meant a buffer taken in
        // between was invisible: ~138 of 431 renders in the first measured
        // session still started with nowhere to go. A stale answer is worth
        // nothing at a gate — the whole value of the check is that it
        // describes the moment the decision is made.
        //
        // The fresh read is exact rather than merely better. Buffers are
        // acquired **only** by the provider, on the winit thread, and only
        // for the one render this branch is about to ask for; every other
        // transition (a fence release, a superseded frame) *frees* one. So
        // the free count cannot fall between this check and the acquire it
        // authorises — it can only rise.
        let free = match self.surface.lock() {
            Ok(mut surf) => {
                let free = surf.has_free_buffer();
                if free {
                    // B16c diagnostic: remember what the gate saw, so an
                    // acquire failure can name which of the two possible
                    // stories is true.
                    surf.note_gate_pass();
                }
                free
            }
            Err(_) => false,
        };
        if !free {
            // Something is owed and the app would paint it, but the pool is
            // full. Counting this is what makes the gate visible: it should
            // be small next to `presents_total`, and a large number means the
            // client is being asked to redraw far faster than it can present.
            self.present_metrics.renders_skipped_no_buffer_total.add(1);
            return;
        }
        // No frame is queued and either the app asked to redraw or the current
        // surface has never been painted since it was (re)built (A10/B10.4).
        // Ask the app to render **now, regardless of present credits** (B10.5):
        // rendering is decoupled from presenting, so the latest frame is
        // pre-rendered into `pending_frame` and presents the instant
        // `OnNextFrameBegin` returns a credit — this removes a full render
        // round-trip (worker->main->worker) from the post-present critical path,
        // which was showing up as "the counter lags a keypress / a restored window
        // stays blank until you resize". At most one frame is rendered ahead (the
        // `pending_frame.is_none()` guard) and coalescing keeps only the latest, so
        // triple buffering cannot exhaust. RedrawRequested forces a paint even when
        // the app deduped a same-size resize.
        winit_fuchsia::inject_window_event(
            self.koid,
            winit_core::event::WindowEvent::RedrawRequested,
        );
        //
        // B16a: the debt is *not* cleared here. `injected()` only records
        // how much of it this render will settle; the rest is paid when a
        // frame actually presents, and the `awaiting` flag it sets is what
        // stops a credit grant or a buffer release from re-asking for the
        // same frame two or three times over.
        self.redraw.injected();
        self.present_metrics.redraws_injected_total.add(1);
    }

    /// Present a queued frame, or ask for one, then re-arm the deadlines.
    /// `run_runtime`'s trailing block, unchanged.
    pub async fn pump(&mut self) -> Result<(), anyhow::Error> {
        #[cfg(feature = "fault_injector")]
        {
            self.pump_visits += 1;
            if fault_injection_fires(crate::popup::is_popup(self.koid), self.pump_visits) {
                log::warn!("fault_injector: failing popup {} (B27 drill)", self.koid);
                return Err(anyhow::anyhow!("fault_injector: injected popup failure"));
            }
        }
        let sink = self.release_sink();
        // B12b: a parked window neither renders nor presents. Both arms are
        // gated, not just the render one: presenting into a detached subtree
        // costs a Scenic present for pixels nobody can see, and "0 presents/s
        // while hidden" is this task's acceptance. A frame already queued simply
        // waits -- and if the collection is released underneath it, the release
        // drops it and the wake re-renders.
        let visible = self.visibility.is_visible();
        if visible && self.pending_frame.is_some() && self.compositor.present_credits > 0 {
            // Both render paths deliver an already-filled buffer index, so present is
            // a single path: validate the frame still matches the surface (a resize
            // may have rebuilt the collection) and `present_direct` it (ROADMAP B10.1).
            let (frame_width, frame_height, buffer_index, frame_generation) = {
                let frame = self.pending_frame.as_ref().unwrap();
                (frame.width, frame.height, frame.buffer_index, frame.generation)
            };
            let mut surf = self.surface.lock().unwrap();
            // B16c: a frame is obsolete only if the *collection* was replaced
            // under it. A frame that is merely the wrong size is presented
            // stretched (see `present_direct`), because it is a finished
            // picture in a buffer that is still ours -- and showing it one size
            // late reads as continuous where showing nothing reads as a stall.
            if frame_generation != surf.generation {
                let (surf_width, surf_height) = (surf.width, surf.height);
                // Do NOT call `surf.release_by_index(buffer_index)` here: this
                // frame belongs to a retired generation, so `buffer_index` on
                // the *current* `surf` is an unrelated live slot.
                drop(surf);
                self.present_metrics.frames_dropped_obsolete_total.add(1);
                log::info!(
                    "Dropping frame of size {}x{} from a replaced collection (surface is now {}x{})",
                    frame_width,
                    frame_height,
                    surf_width,
                    surf_height
                );
                self.pending_frame = None;
                // The configure for the new collection, then a repaint of it.
                // B26: the repaint goes through the one inject path, so it is
                // gated on a free buffer (B16c) and recorded in the redraw
                // ledger (B16a) that B23b's `awaiting_render` reads -- it used
                // to inject `RedrawRequested` directly and bypass both.
                winit_fuchsia::inject_resize(self.koid, surf_width, surf_height);
                self.surface_needs_present = true;
                self.present_metrics.surface_needs_present.set(1);
                self.request_render_if_owed();
            } else {
                let present_time = self.compositor.target_present_time();
                let success = self.compositor.present_direct(
                    &self.window,
                    &mut *surf,
                    buffer_index,
                    (frame_width, frame_height),
                    present_time,
                    &sink,
                )?;
                drop(surf);
                if success {
                    self.pending_frame = None;
                    // A frame landed in the current surface — the resize-liveness
                    // guard can stand down and let the app idle to 0 fps (A10/B10.4).
                    self.surface_needs_present = false;
                    // B16a: pixels reached Scenic, so every self.redraw request the
                    // frame just presented covered is finally paid off. This is
                    // the *only* place the debt is discharged — asking for a
                    // render does not settle it, which is the whole point.
                    self.redraw.presented();
                    // A frame has landed in the current surface, so the
                    // previous generations' images can go back to Scenic.
                    // (Since B29 this is about image-release timing only: a
                    // render still using a retired mapping holds its own
                    // reference, so dropping the pool's cannot unmap it.)
                    if !self.retired_surfaces.is_empty() {
                        log::debug!(
                            "releasing {} retired surface generation(s)",
                            self.retired_surfaces.len()
                        );
                        // Hand their **images** back before dropping them.
                        // Dropping alone unmaps the VMOs and closes our
                        // handles, but leaves the images registered against the
                        // old collection, so Scenic never lets the memory go --
                        // a leaked generation per resize-grow, envelope trim and
                        // B12b wake-rebuild, from B9 until this line.
                        for retired in self.retired_surfaces.iter_mut() {
                            retired.release_images(&self.window.flatland);
                        }
                        self.retired_surfaces.clear();
                        // Those are queued Flatland ops and take effect only on
                        // a `Present()`. The next credit grant flushes them, and
                        // one always follows the present just issued.
                        self.release_flush_pending = true;
                    }
                    // Instrumentation (ROADMAP A10 / B7 slice): count the present,
                    // stamp its time (a stale `last_present_monotonic_ns` is the
                    // idle-to-0-fps signal), and emit a trace instant so `ffx trace`
                    // sees present cadence.
                    self.presents_total += 1;
                    self.present_metrics.presents_total.add(1);
                    #[cfg(feature = "stall_injector")]
                    {
                        // B23b drill: once the app is up and presenting
                        // normally, swallow exactly one present so the pipeline
                        // is left with a frame queued and a credit in hand. The
                        // next interaction must report a violation.
                        const INJECT_AFTER_PRESENTS: u64 = 15;
                        if self.presents_total == INJECT_AFTER_PRESENTS {
                            log::warn!("stall_injector: arming the next present to be swallowed");
                            self.compositor.inject_dropped_present();
                        }
                    }
                    self.present_metrics
                        .last_present_monotonic_ns
                        .set(zx::MonotonicInstant::get().into_nanos());
                    self.present_metrics
                        .present_credits
                        .set(self.compositor.present_credits as u64);
                    self.present_metrics.surface_needs_present.set(0);
                    fuchsia_trace::instant!(
                        "camellia",
                        "present",
                        fuchsia_trace::Scope::Thread,
                        "buffer_index" => buffer_index as u64,
                        "credits" => self.compositor.present_credits as u64
                    );
                }
            }
        } else if visible {
            self.request_render_if_owed();
        }

        // B11: (re)arm the trim only while the envelope is genuinely oversized.
        // A window at its resting size never holds a timer, so idle stays
        // wake-free; a pending trim is deliberately not "idle".
        {
            let surf = self.surface.lock().unwrap();
            self.pool_starved = !surf.has_free_buffer();
            let oversized = !self.visibility.is_released()
                && crate::envelope::should_trim(
                    self.envelope_policy,
                    surf.envelope_width,
                    surf.envelope_height,
                    surf.width,
                    surf.height,
                );
            drop(surf);
            if !oversized {
                self.trim_deadline = None;
            } else if self.trim_deadline.is_none() && self.envelope_policy.trim_ms > 0 {
                self.trim_deadline = Some(
                    zx::MonotonicInstant::get()
                        + zx::MonotonicDuration::from_millis(self.envelope_policy.trim_ms as i64),
                );
            }
        }
        // B12b: the release deadline is a pure function of the visibility
        // state -- `Some` only while `Parked`, and only with the debounce
        // enabled -- so re-deriving it here means it can never outlive the
        // state that justified it.
        self.release_deadline =
            self.visibility.release_deadline_ns().map(zx::MonotonicInstant::from_nanos);

        // Both deadlines are *derived* here and **armed** by the process loop,
        // which takes the minimum across every window so one timer serves them
        // all (design doc section 13.4). B23b's post-handler observation moved
        // there too, for the same reason: it belongs once per wake.
        self.present_metrics.redraws_owed.set(self.redraw.owed());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn at(ns: i64) -> zx::MonotonicInstant {
        zx::MonotonicInstant::from_nanos(ns)
    }

    /// B30: the role strings are what `ffx inspect` shows, so they are API.
    #[test]
    fn window_roles_and_node_names_are_stable() {
        assert_eq!(WindowRole::Window.as_str(), "window");
        assert_eq!(WindowRole::ShellSurface.as_str(), "shell_surface");
        assert_eq!(WindowRole::Popup.as_str(), "popup");
        assert_eq!(inspect_node_name(61031), "61031");
    }

    /// B27: only a popup is failed, exactly once, and not on its first visit.
    #[test]
    fn the_fault_injector_fails_a_popup_once_after_it_is_up() {
        assert!(!fault_injection_fires(true, 1));
        assert!(fault_injection_fires(true, 2));
        assert!(!fault_injection_fires(true, 3));
        for visit in 0..10 {
            assert!(!fault_injection_fires(false, visit), "a window is never failed");
        }
    }

    /// Nothing armed anywhere means no timer at all. This is the property B11's
    /// envelope trim and B12b's collection release were both designed around --
    /// a window at rest holds no timer, so A10's wake-free idle survives -- and
    /// it is the one that a naive `min()` over a default would silently break.
    #[test]
    fn no_window_armed_means_no_timer() {
        assert_eq!(earliest_deadline([None, None, None]), None);
        assert_eq!(earliest_deadline(std::iter::empty()), None);
    }

    /// One armed window arms the process, and the *earliest* want wins however
    /// the windows are ordered -- the map has no order to rely on.
    #[test]
    fn earliest_want_wins_regardless_of_order() {
        assert_eq!(earliest_deadline([None, Some(at(500)), None]), Some(at(500)));
        assert_eq!(
            earliest_deadline([Some(at(900)), None, Some(at(300)), Some(at(600))]),
            Some(at(300))
        );
        assert_eq!(
            earliest_deadline([Some(at(300)), Some(at(900))]),
            earliest_deadline([Some(at(900)), Some(at(300))]),
        );
    }

    /// A window's own deadline is the earlier of its two, and absent when it has
    /// neither -- the same shape, one level down.
    #[test]
    fn a_window_reports_the_earlier_of_its_two_deadlines() {
        // `next_deadline` is `min` over the pair; exercise that rule directly
        // rather than building a Flatland session for it.
        let pick = |trim: Option<i64>, rel: Option<i64>| {
            let (t, r) = (trim.map(at), rel.map(at));
            match (t, r) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        };
        assert_eq!(pick(None, None), None);
        assert_eq!(pick(Some(10), None), Some(at(10)));
        assert_eq!(pick(None, Some(10)), Some(at(10)));
        assert_eq!(pick(Some(30), Some(10)), Some(at(10)));
        assert_eq!(pick(Some(10), Some(30)), Some(at(10)));
    }

    /// A `WindowTx` stamps its own koid, so a pump physically cannot send to
    /// the wrong window. This is the whole safety argument for making the
    /// address part of the handle instead of part of each call site.
    #[fuchsia::test]
    async fn window_tx_addresses_its_own_window() {
        let (tx, mut rx) = mpsc::unbounded::<RuntimeMessage>();
        let a = WindowTx::new(11, tx.clone());
        let b = WindowTx::new(22, tx);

        a.send(Message::RequestRedraw);
        b.send(Message::FrameDropped);
        a.send(Message::BufferReleased { content_id: 7 });

        let mut got = Vec::new();
        for _ in 0..3 {
            match rx.next().await.expect("message") {
                RuntimeMessage::Window { koid, msg } => got.push((koid, format!("{msg:?}"))),
                other => panic!("expected an addressed message, got {other:?}"),
            }
        }
        assert_eq!(got[0].0, 11);
        assert_eq!(got[1].0, 22);
        assert_eq!(got[2].0, 11);
        assert!(got[2].1.contains("BufferReleased"), "{}", got[2].1);
    }

    /// The annotations a spawn carries are the channel that gets a new
    /// window's **first** frame right, so an absent or empty title must not
    /// produce an empty annotation the window manager would then sanitize into
    /// nothing.
    #[test]
    fn spawn_annotations_carry_only_what_was_asked_for() {
        let none = SpawnRequest::default().annotations();
        assert!(none.is_empty(), "an empty request must send no annotations");

        let blank = SpawnRequest { title: Some("   ".into()), size: None }.annotations();
        assert!(blank.is_empty(), "a whitespace title is not a title");

        let full =
            SpawnRequest { title: Some("Notes".into()), size: Some((800, 600)) }.annotations();
        let get = |k: &str| {
            full.iter().find(|a| a.key.value == k).map(|a| match &a.value {
                fidl_fuchsia_element::AnnotationValue::Text(t) => t.clone(),
                _ => panic!("expected text"),
            })
        };
        assert_eq!(full.len(), 3);
        assert!(full.iter().all(|a| a.key.namespace == "camellia"));
        assert_eq!(get("title").as_deref(), Some("Notes"));
        assert_eq!(get("preferred_width").as_deref(), Some("800"));
        assert_eq!(get("preferred_height").as_deref(), Some("600"));
    }

    /// Size travels as a **pair** or not at all -- the window manager refuses a
    /// half-size rather than clamping it, so sending one axis would silently
    /// discard the other.
    #[test]
    fn spawn_size_travels_as_a_pair() {
        let a = SpawnRequest { title: None, size: Some((640, 480)) }.annotations();
        assert_eq!(a.len(), 2, "both dimensions, or neither");
        let keys: Vec<_> = a.iter().map(|x| x.key.value.as_str()).collect();
        assert!(keys.contains(&"preferred_width") && keys.contains(&"preferred_height"));
    }

    /// A window raises its own teardown as a *process-level* message: it cannot
    /// remove itself from inside its own handler, so `CloseSelf` has to leave
    /// the addressed channel and come back as `CloseWindow`.
    #[fuchsia::test]
    async fn a_window_can_raise_its_own_teardown() {
        let (tx, mut rx) = mpsc::unbounded::<RuntimeMessage>();
        let w = WindowTx::new(77, tx);
        let _ = w.tx_raw().unbounded_send(RuntimeMessage::CloseWindow { koid: w.koid_for_test() });
        match rx.next().await.expect("message") {
            RuntimeMessage::CloseWindow { koid } => assert_eq!(koid, 77),
            other => panic!("expected CloseWindow, got {other:?}"),
        }
    }

    /// Two windows' buffer releases stay apart. Content ids are minted per
    /// Flatland session, so **the same id from two windows is normal** -- before
    /// the address was added to the message, the bare id in the old private
    /// channel could not tell them apart at all.
    #[fuchsia::test]
    async fn identical_content_ids_from_two_windows_do_not_collide() {
        let (tx, mut rx) = mpsc::unbounded::<RuntimeMessage>();
        WindowTx::new(1, tx.clone()).send(Message::BufferReleased { content_id: 200 });
        WindowTx::new(2, tx).send(Message::BufferReleased { content_id: 200 });

        let mut koids = Vec::new();
        for _ in 0..2 {
            if let RuntimeMessage::Window { koid, msg } = rx.next().await.expect("message") {
                assert!(matches!(msg, Message::BufferReleased { content_id: 200 }));
                koids.push(koid);
            }
        }
        assert_eq!(koids, vec![1, 2], "the same content id must route by window");
    }
}

/// A8 phase 2a: ask the window manager for another toplevel and bring it up.
///
/// Runs on the runtime's worker thread with the winit thread blocked on the
/// reply, so it does the whole of a window's bring-up before returning: the
/// order below is the bootstrap path's order, and every step of it is a
/// **per-window** declaration that ran exactly once before multi-window
/// existed (design doc section 4.5). Missing any one of them is a real defect
/// on window two -- no `SetDecorations` is two header bars, no `WatchScale` is
/// a window laid out at 1.0 on a scaled desktop.
///
/// The pumps are deliberately *not* started here; the caller starts them after
/// replying, so an injected event cannot be addressed to a `WindowId` the winit
/// loop has not created yet.
/// A8 phase 3: create a popup surface and register it as a winit window.
///
/// Deliberately the same shape as [`spawn_toplevel`], down to the ordering:
/// the scale is fetched before `register_window` (iced reads
/// `scale_factor()` inside `create_window`, so one fetched later is one this
/// surface never sees), and the surface provider is registered before it --
/// section 4.5's sixth per-window declaration, whose absence is a panic on the
/// first frame rather than anything diagnosable.
pub async fn create_popup(
    parent_koid: u64,
    positioner: fidl_camellia_window::Positioner,
    tx: mpsc::UnboundedSender<RuntimeMessage>,
    inspect_root: &fuchsia_inspect::Node,
) -> Result<WindowRuntime, anyhow::Error> {
    let proxy = crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>()?;
    let (popup_proxy, popup_server) =
        fidl::endpoints::create_proxy::<fidl_camellia_window::PopupMarker>();
    // SEC2: the parent by its `ViewRef`, which this process holds because
    // it made the parent.
    let parent = crate::views::view_ref(parent_koid)
        .ok_or_else(|| anyhow::anyhow!("SEC2: no ViewRef for popup parent {parent_koid}"))?;
    let token = proxy
        .create_popup(parent, &positioner, popup_server)
        .await?
        .map_err(|e| anyhow::anyhow!("window manager refused CreatePopup: {e:?}"))?;

    let window = FuchsiaWindow::new(
        fidl_fuchsia_ui_app::CreateView2Args {
            // One field, not `CreateToplevel`'s (token, window_id) pair: a
            // popup has no window id because it is not a window.
            view_creation_token: Some(token),
            ..Default::default()
        },
        "camellia_popup",
    )
    .await?;
    let koid = window.view_ref.reference.as_handle_ref().koid().map(|k| k.raw_koid()).unwrap_or(0);

    let ui_scale = crate::fetch_ui_scale(koid).await;
    let runtime = WindowRuntime::new(window, koid, tx, inspect_root, WindowRole::Popup).await?;
    // Deliberately **no** `declare_decorations()`. That is a statement about a
    // *window* -- "do not draw me a titlebar" -- and the window manager
    // resolves it through `tile_for_koid`, which a popup is not in. The
    // declaration would park in `pending_decorations` and never be applied,
    // leaking one entry per menu opened. A popup has no chrome to suppress:
    // the window manager already draws nothing inside it.
    crate::register_surface_provider(
        koid,
        runtime.surface.clone(),
        runtime.buffer_freed(),
        runtime.tx(),
    );

    // Take the event stream before the proxy is parked, and park the proxy:
    // dropping it would destroy the popup the instant it appeared.
    crate::popup::watch_dismissal(koid, popup_proxy.take_event_stream());
    crate::popup::keep_proxy(koid, popup_proxy);

    let initial = dpi::PhysicalSize::new(runtime.window.width, runtime.window.height);
    winit_fuchsia::register_window(
        koid,
        crate::callbacks_for(runtime.tx()),
        initial,
        ui_scale as f64,
    );
    log::info!("A8: created popup koid {koid} ({}x{})", initial.width, initial.height);
    Ok(runtime)
}

pub async fn spawn_toplevel(
    parent_koid: u64,
    request: SpawnRequest,
    transient: Option<crate::TransientParent>,
    tx: mpsc::UnboundedSender<RuntimeMessage>,
    inspect_root: &fuchsia_inspect::Node,
) -> Result<WindowRuntime, anyhow::Error> {
    let proxy = crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>()?;
    let is_dialog = matches!(
        transient,
        Some(crate::TransientParent::Created(_) | crate::TransientParent::ViewRef(_))
    );
    // S3.3: a dialog is the same window from here on; only who asked differs.
    let token = match transient {
        // S3.4: already asked for (`crate::create_transient`).
        Some(crate::TransientParent::Created(token)) => token,
        Some(crate::TransientParent::ViewRef(parent)) => {
            proxy
                .create_transient(parent, request.annotations())
                .await?
                .map_err(|e| anyhow::anyhow!("window manager refused CreateTransient: {e:?}"))?
                .0
        }
        Some(crate::TransientParent::Main) | None => {
            let parent = crate::views::view_ref(parent_koid).ok_or_else(|| {
                anyhow::anyhow!("SEC2: no ViewRef for toplevel parent {parent_koid}")
            })?;
            proxy
                .create_toplevel(parent, request.annotations())
                .await?
                .map_err(|e| anyhow::anyhow!("window manager refused CreateToplevel: {e:?}"))?
                .0
        }
    };

    // The same constructor the bootstrap view uses; only the origin of the
    // token differs (the session handed us that one, we asked for this one).
    let window = FuchsiaWindow::new(
        fidl_fuchsia_ui_app::CreateView2Args {
            view_creation_token: Some(token),
            ..Default::default()
        },
        "camellia_toplevel",
    )
    .await?;
    let koid = window.view_ref.reference.as_handle_ref().koid().map(|k| k.raw_koid()).unwrap_or(0);

    // G1, before the window is registered: iced reads winit's `scale_factor()`
    // inside `create_window`, so a scale fetched later is a scale this window
    // never sees.
    let ui_scale = crate::fetch_ui_scale(koid).await;

    let mut runtime =
        WindowRuntime::new(window, koid, tx, inspect_root, WindowRole::Window).await?;
    runtime.is_dialog = is_dialog;
    runtime.declare_decorations();

    // The sixth per-window declaration, and the one section 4.5's audit missed:
    // without it softbuffer has no entry for this koid and iced panics inside
    // `create_window` the moment it builds the window's surface. It must come
    // before `register_window`, which is what releases the winit thread.
    crate::register_surface_provider(
        koid,
        runtime.surface.clone(),
        runtime.buffer_freed(),
        runtime.tx(),
    );

    let initial = dpi::PhysicalSize::new(runtime.window.width, runtime.window.height);
    winit_fuchsia::register_window(
        koid,
        crate::callbacks_for(runtime.tx()),
        initial,
        ui_scale as f64,
    );
    log::info!("A8: spawned toplevel koid {koid} ({}x{})", initial.width, initial.height);
    Ok(runtime)
}

/// BR8: sanitize a window title before displaying or sending it over
/// `camellia.window.WindowSelf.SetTitle`: strip control characters,
/// line/paragraph separators, invisible padding (`U+200B` zero-width space,
/// `U+2060` word joiner, `U+FEFF`), and bidi overrides/embeddings, then
/// truncate to `max_bytes` UTF-8 bytes on a char boundary. Kept: LRM/RLM and
/// the bidi isolates (right-to-left titles), and ZWNJ/ZWJ (`U+200C`,
/// `U+200D`), which Persian and Indic text and emoji sequences need.
pub fn sanitize_title(raw: &str, max_bytes: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{2028}' | '\u{2029}' | '\u{200B}' | '\u{2060}' | '\u{FEFF}' | '\u{202A}'
                        ..='\u{202E}'
                )
        })
        .collect();
    if cleaned.len() <= max_bytes {
        return cleaned;
    }
    let mut end = max_bytes;
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    cleaned[..end].to_string()
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn strips_bidi_overrides_and_control_and_truncates_on_char_boundary() {
        // Strips bidi overrides, control chars, line/paragraph separators, and zero-width chars.
        assert_eq!(
            sanitize_title("Hello\u{202E}World\u{2028}\u{200B}\u{FEFF}\n\x00", 512),
            "HelloWorld"
        );
        // Preserves LRM/RLM and bidi isolates for legitimate RTL titles.
        assert_eq!(
            sanitize_title("\u{2068}مرحبا\u{2069}\u{200F}", 512),
            "\u{2068}مرحبا\u{2069}\u{200F}"
        );
        let max = fidl_camellia_window::MAX_TITLE_LENGTH as usize;
        let long_ascii = "x".repeat(max + 100);
        let out = sanitize_title(&long_ascii, max);
        assert_eq!(out.len(), max);
        // ZWNJ and ZWJ are kept: Persian text and emoji sequences need them.
        assert_eq!(sanitize_title("\u{0645}\u{200C}\u{0627}", 512), "\u{0645}\u{200C}\u{0627}");
        assert_eq!(
            sanitize_title("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", 512),
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"
        );
        // 4-byte emoji: 200 * 4 = 800 bytes > 512; must truncate on a char boundary.
        let long_emoji = "😀".repeat(200);
        let out = sanitize_title(&long_emoji, max);
        assert!(out.len() <= max);
        assert_eq!(out.len() % 4, 0);
    }
}
