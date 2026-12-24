// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use fidl_camellia_window;
use fidl_fuchsia_ui_app::{ViewProviderRequest, ViewProviderRequestStream};
use fidl_fuchsia_ui_composition as fidl_flatland;
use fuchsia_async as fasync;
use fuchsia_component::server::ServiceFs;
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, StreamExt, TryStreamExt};
use std::collections::HashSet;
use std::sync::Arc;
use std::thread;

pub mod acquire;
pub mod applet_input;
mod chooser;
mod clipboard;
pub mod cursor;
pub mod damage;
pub mod dnd;
pub mod documents;
pub mod envelope;
pub mod flatland;
pub mod fonts;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod input;
pub mod key_sink;
pub mod keys;
pub mod metrics;
pub mod popup;
pub mod render_size;
mod scope;
pub mod shell;
#[cfg(feature = "liveness_soak")]
pub mod soak;
pub mod surface;
pub mod theme;
pub mod views;
pub mod visibility;
pub mod watchdog;
pub mod window_loop;
pub mod wm_link;

/// BR8: the one window-title filter, for apps that compose their own title.
pub use window_loop::sanitize_title;

use crate::damage::{DamageRect, DamageSet, RenderTarget};
use crate::flatland::FuchsiaWindow;

#[derive(Debug)]
pub enum Message {
    OnNextFrameBegin(fidl_flatland::OnNextFrameBeginValues),
    OnFramePresented,
    OnError(fidl_flatland::FlatlandError),
    Resize {
        width: u32,
        height: u32,
    },
    BufferReleased {
        content_id: u64,
    },
    RequestRedraw,
    PresentFrame(PresentRequest),
    /// B16a: the application rendered, but the frame never reached a VMO (the
    /// buffer pool was exhausted, or a resize obsoleted it mid-render), so no
    /// `PresentFrame` follows.
    ///
    /// This notification is what stops the redraw ledger's `awaiting_render`
    /// from latching. Before B16a the request was simply lost here: the boolean
    /// redraw flag had been cleared at injection and nothing re-set it, so the
    /// window sat on a stale frame until an unrelated event woke the loop.
    FrameDropped,
    WindowCreated {
        width: u32,
        height: u32,
    },
    /// C1b: the app set its winit window title (libcosmic routes
    /// `Core::set_header_title` here). Publish it to the WM, which owns the
    /// chrome and the shell-facing window list.
    SetTitle(String),
    /// G4b: the toolkit set a cursor shape for this window
    /// (`cursor.rs`; forwarded as `WindowSelf.SetCursor` when it changes).
    SetCursorIcon(winit_core::cursor::CursorIcon),
    /// G4b: the toolkit showed or hid the cursor over this window.
    SetCursorVisible(bool),
    /// Autosize: the toolkit asked for a window of this **logical** size.
    RequestSize {
        width: f32,
        height: f32,
    },
    /// C6a: the application asks the window manager to move or resize its
    /// window, because it cannot do either itself. `None` is a move.
    StartGrab(Option<fidl_camellia_window::ResizeEdge>),
    /// C6c: the application's own headerbar minimize/maximize button. Advisory
    /// -- the window manager decides, and reports back over `WatchState`.
    RequestWindowState(fidl_camellia_window::WindowState),
    /// An un-minimize: NORMAL only for a window that is minimized
    /// (`input::unminimize_request`).
    Unminimize,
    /// A8 phase 2a: this window's winit `Window` was dropped. The runtime tears
    /// the window down; the window manager learns of it when the Flatland
    /// session closes.
    CloseSelf,
    /// B12b: `ParentViewportWatcher.GetStatus` fired. `false` means the window
    /// manager has detached this window's frame from the scene graph -- the only
    /// hidden-ness signal Flatland has (B12a).
    ViewportStatus {
        connected: bool,
    },
    /// Flatland's event stream terminated (EOF or transport error).
    FlatlandClosed,
}

#[derive(Debug)]
pub struct PresentRequest {
    /// The VMO buffer to present. Both render paths now fill a buffer on the winit
    /// main thread before sending — the zero-copy path renders straight into it, the
    /// single-copy path `write_frame`s softbuffer's pixels into it (ROADMAP B10.1) —
    /// so the worker only has to `SetContent`/`Present` this index.
    pub buffer_index: usize,
    /// The size this frame was **rendered** at, which since B16c may differ
    /// from the window's current size: a fitting resize can land while the
    /// rasterizer is still working. The frame is still shown, stretched.
    pub width: u32,
    pub height: u32,
    /// B16c: the buffer collection this frame was rendered into. A mismatch
    /// means the surface was rebuilt underneath it and the frame really is
    /// unusable.
    pub generation: u64,
}

/// B17 kill switch. `CAMELLIA_DAMAGE=0` in the component manifest's
/// `program.environ` forces every reported buffer age to 0 and every VMO copy
/// to full-frame, which is the one-line way to bisect a suspected damage
/// artifact without reverting anything.
///
/// It lives here rather than in either fork so the forks stay policy-free, and
/// it is an environment variable rather than a live toggle because the
/// alternatives are a new FIDL method (against the shell protocol budget) or
/// polling a config file (against B4's zero-work-when-idle property).
fn damage_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let on = !matches!(std::env::var("CAMELLIA_DAMAGE").as_deref(), Ok("0"));
        if !on {
            log::warn!("B17: damage tracking disabled by CAMELLIA_DAMAGE=0");
        }
        on
    })
}

/// Convert softbuffer's damage rectangles into the runtime's own set.
///
/// `None` in, `None` out: the caller presented without damage information, and
/// the whole surface must be assumed dirty.
fn damage_set_from(rects: Option<&[softbuffer::Rect]>) -> Option<DamageSet> {
    if !damage_enabled() {
        return None;
    }
    let rects = rects?;
    let mut set = DamageSet::new();
    for r in rects {
        set.push(DamageRect::new(r.x, r.y, r.width.get(), r.height.get()));
    }
    Some(set)
}

/// G1 — ask the window manager what scale to draw at.
///
/// Falls back to 1.0 on any failure, which is what a desktop with no Camellia
/// window manager (a unit test, a bring-up harness) should see. A warning is
/// logged, but the absence of one proves nothing: a font stack, and a scale,
/// degrade silently in every axis (K2b §9).
/// The desktop scale most recently reported by `WatchScale`.
///
/// Stored so [`crate::popup`] can convert an application's **logical**
/// coordinates into the device pixels `camellia.window` speaks. Every window
/// in a process gets the same value (G1's scale is a property of the desktop,
/// not of a window), so one slot is enough.
static UI_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1_000);

/// The size the window manager gave this process's first view, in
/// **logical** units -- what a shell surface should hand `Settings::size`.
///
/// A shell surface is sized by the window manager (E1: the display's width
/// times the config's `size`), and the client learns it from `GetLayout` at
/// bring-up. cosmic's `Settings.size` is not optional, so an application has
/// to say *something*; before this the panel said `1920`, which was never
/// what sized it and would have laid out one frame wrong on any other
/// display. `None` before bootstrap.
pub fn initial_logical_size() -> Option<(f32, f32)> {
    let (w, h) = INITIAL_SIZE.get().copied()?;
    let scale = ui_scale();
    Some((w as f32 / scale, h as f32 / scale))
}

static INITIAL_SIZE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

/// The desktop scale, or 1.0 before the first `WatchScale` answers.
pub fn ui_scale() -> f32 {
    UI_SCALE.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0
}

async fn fetch_ui_scale(koid: u64) -> f32 {
    let proxy = match crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("G1: failed to connect to WindowSelf for WatchScale: {e:?}; using 1.0");
            return 1.0;
        }
    };
    let Some(view_ref) = crate::views::for_call(koid, "WatchScale") else { return 1.0 };
    match proxy.watch_scale(view_ref).await {
        Ok(scale) if scale.is_finite() && scale > 0.0 => {
            log::info!("G1: UI scale {scale}");
            UI_SCALE.store(
                (scale * 1000.0).round().clamp(1.0, u32::MAX as f32) as u32,
                std::sync::atomic::Ordering::Relaxed,
            );
            scale
        }
        Ok(bad) => {
            log::warn!("G1: window manager reported an unusable scale {bad}; using 1.0");
            1.0
        }
        Err(e) => {
            log::warn!("G1: WatchScale failed: {e:?}; using 1.0");
            1.0
        }
    }
}

/// Bring the runtime up for an ordinary application window.
/// A8 phase 2b: the windows (by koid) the application has closed and the window
/// manager is still fading out.
///
/// Read by the event loop's exit barrier, so the process outlives the closing
/// animation of its own last window. A window is entered by the toolkit's own
/// close, on the thread that later reads this, so closing a window and exiting
/// at once still waits. A `Condvar` rather than a poll because the wait is on
/// the main thread and every millisecond of it is a millisecond the application
/// takes to quit.
fn closing_gate() -> &'static (std::sync::Mutex<HashSet<u64>>, std::sync::Condvar) {
    static G: std::sync::OnceLock<(std::sync::Mutex<HashSet<u64>>, std::sync::Condvar)> =
        std::sync::OnceLock::new();
    G.get_or_init(Default::default)
}

fn closing_begin(koid: u64) {
    closing_gate().0.lock().unwrap().insert(koid);
}

fn closing_end(koid: u64) {
    let (lock, cv) = closing_gate();
    let mut closing = lock.lock().unwrap();
    closing.remove(&koid);
    if closing.is_empty() {
        cv.notify_all();
    }
}

/// The longest the process will wait to quit gracefully. Comfortably past a
/// closing transition even at `duration_scale = 5.0`, and short enough that a
/// wedged window manager delays an exit rather than preventing one -- the same
/// bound every other wait on the window manager here carries.
const EXIT_BARRIER_MAX_MS: u64 = 2_000;

fn wait_for_closing_fades() {
    let (lock, cv) = closing_gate();
    let closing = lock.lock().unwrap();
    if closing.is_empty() {
        return;
    }
    log::info!("A8: holding the process open for {} closing window(s)", closing.len());
    let bound = std::time::Duration::from_millis(EXIT_BARRIER_MAX_MS);
    let _ = cv.wait_timeout_while(closing, bound, |closing| !closing.is_empty());
}

/// S3.3: whose dialog the next window this process opens is
/// (`WindowSelf.CreateTransient`, s3_file_chooser.md §4.5).
pub enum TransientParent {
    /// The process's own main window, the one the session presented.
    Main,
    /// Any window, by its `ViewRef`: a system dialog opening on another
    /// application's behalf holds that application's duplicate.
    ViewRef(fidl_fuchsia_ui_views::ViewRef),
    /// S3.4: a dialog the application already asked the window manager for
    /// ([`create_transient`]), so a refusal was answered before anything was
    /// drawn. The next window is built on this token.
    Created(fidl_fuchsia_ui_views::ViewCreationToken),
}

/// S3.4: ask the window manager for a dialog of `parent` at `size` (logical
/// pixels), without opening it. Pass the token to
/// [`set_next_transient_parent`] as [`TransientParent::Created`] and open the
/// window. Runs on the FIDL worker (`shell::run_on_worker`, or a protocol
/// handler from [`serve`]).
///
/// The picker's way round iced's rule that a failed `create_window` is a
/// panic: a parent that is not a live window is an error here, for one
/// request, rather than the end of the process.
///
/// S3.5: also answers the name of the parent's app, when it has one.
pub async fn create_transient(
    parent: fidl_fuchsia_ui_views::ViewRef,
    size: (u32, u32),
) -> Result<(fidl_fuchsia_ui_views::ViewCreationToken, Option<String>), anyhow::Error> {
    let proxy = crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>()?;
    let request = crate::window_loop::SpawnRequest { title: None, size: Some(size) };
    let (token, window_id, app_name) = proxy
        .create_transient(parent, request.annotations())
        .await?
        .map_err(|e| anyhow::anyhow!("window manager refused CreateTransient: {e:?}"))?;
    log::info!("S3.4: the window manager made dialog window {window_id}");
    Ok((token, app_name))
}

type ServiceInstaller =
    Box<dyn FnOnce(&mut ServiceFs<fuchsia_component::server::ServiceObjLocal<'static, ()>>) + Send>;

fn services() -> &'static std::sync::Mutex<Vec<ServiceInstaller>> {
    static S: std::sync::OnceLock<std::sync::Mutex<Vec<ServiceInstaller>>> =
        std::sync::OnceLock::new();
    S.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// S3.4: serve protocol `P` from this process's outgoing directory, which the
/// runtime owns. Call before bootstrap. `handler` runs on the FIDL worker, once
/// per connection; spawn the connection's work there (`fasync::Task::local`).
pub fn serve<P: fidl::endpoints::DiscoverableProtocolMarker>(
    handler: impl Fn(P::RequestStream) + Send + 'static,
) {
    services().lock().unwrap().push(Box::new(move |fs| {
        fs.dir("svc").add_fidl_service(move |stream: P::RequestStream| handler(stream));
    }));
}

fn next_transient() -> &'static std::sync::Mutex<Option<TransientParent>> {
    static NEXT: std::sync::OnceLock<std::sync::Mutex<Option<TransientParent>>> =
        std::sync::OnceLock::new();
    NEXT.get_or_init(|| std::sync::Mutex::new(None))
}

/// S3.3: make the next window this process opens (`window::open`) a modal
/// dialog of `parent` instead of an ordinary window. One window only: the
/// setting is consumed by the next spawn, whatever it answers.
pub fn set_next_transient_parent(parent: TransientParent) {
    if let Ok(mut next) = next_transient().lock() {
        *next = Some(parent);
    }
}

fn take_next_transient() -> Option<TransientParent> {
    next_transient().lock().ok().and_then(|mut next| next.take())
}

/// This process's own name, for `Flatland.SetDebugName`.
///
/// Falls back to a generic label rather than failing: a debug name is a log
/// convenience, and a client that cannot read its own process name should
/// still get a view.
/// B27: set once bootstrap has succeeded and the main thread belongs to the
/// toolkit; see the worker thread in [`bootstrap_as`].
static BOOTSTRAPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn process_debug_name() -> String {
    fuchsia_runtime::process_self()
        .get_name()
        .ok()
        .map(|n| n.to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "camellia_client".to_string())
}

pub async fn bootstrap() -> Result<(), anyhow::Error> {
    bootstrap_as(crate::shell::SurfaceRole::Window).await
}

/// S3.4: bring the runtime up for a process with no window of its own: no
/// `ViewProvider`, no session view. Its windows are the ones it opens
/// (`window::open`, e.g. dialogs through [`TransientParent::Created`]); run
/// the application with libcosmic's `Settings::no_main_window(true)`.
pub async fn bootstrap_windowless() -> Result<(), anyhow::Error> {
    start(Start::Windowless).await
}

/// How a process's runtime starts.
#[derive(Clone, Copy, Debug)]
enum Start {
    /// From the session's `CreateView2`, as this kind of surface.
    Session(crate::shell::SurfaceRole),
    /// With no window (S3.4).
    Windowless,
}

/// Bring the runtime up, saying what this process is hosting.
///
/// A `ShellSurface` starts pointer, keyboard and layout pumps only. See
/// [`crate::shell::SurfaceRole`] for what the window pumps did to a panel
/// before this existed.
pub async fn bootstrap_as(role: crate::shell::SurfaceRole) -> Result<(), anyhow::Error> {
    start(Start::Session(role)).await
}

async fn start(start: Start) -> Result<(), anyhow::Error> {
    let (tx, rx) = oneshot::channel();

    // A8 phase 2b: keep the process (and with it this application's Flatland
    // session) alive while a closed window is still fading out.
    winit_fuchsia::set_exit_barrier(Box::new(wait_for_closing_fades));

    // Spawn worker thread to drive FIDL on its own LocalExecutor
    thread::spawn(move || {
        let mut executor = fasync::LocalExecutor::default();
        executor.run_singlethreaded(async move {
            let result = run_runtime(tx, start).await;
            // B27: once bootstrap has handed the main thread to the toolkit,
            // nothing is left that could end winit's loop -- its injection
            // channel's sender is a static -- so a runtime that stops here
            // would leave a live process with no windows. Exit instead, so the
            // failure is a crash the component framework reports.
            if BOOTSTRAPPED.load(std::sync::atomic::Ordering::Acquire) {
                log::error!(
                    "B27: Camellia runtime loop ended after bootstrap ({result:?}); exiting"
                );
                std::process::exit(1);
            }
            if let Err(e) = result {
                log::error!("Camellia runtime error on worker thread: {:?}", e);
            }
        });
    });

    // Block the main thread's async execution until ViewProvider has received CreateView2,
    // and flatland has registered the winit window.
    rx.await.map_err(|e| anyhow::anyhow!("Worker thread dropped oneshot channel: {:?}", e))??;
    Ok(())
}

/// N1: what `camellia_posix_locale` set before `main`, said once in the log
/// and kept in Inspect (`locale/`). Calling `outcome` also keeps that crate's
/// constructor in the link.
fn publish_locale(root: &fuchsia_inspect::Node) {
    let var = |key| std::env::var(key).unwrap_or_default();
    let (language, zone) = (var("LANGUAGE"), var("TZ"));
    let zoneinfo = camellia_posix_locale::has_zone(&zone);
    let error = match camellia_posix_locale::outcome() {
        Some(outcome) => outcome.error.as_deref().unwrap_or_default(),
        None => "the locale constructor did not run",
    };
    if error.is_empty() {
        log::info!("locale: language {language:?}, zone {zone:?}, zone files {zoneinfo}");
    } else {
        log::warn!("locale: no profile ({error}); English and UTC");
    }
    root.record_child("locale", |node| {
        node.record_string("language", language);
        node.record_string("formats", var("LC_TIME"));
        node.record_string("time_zone", zone);
        node.record_bool("zoneinfo", zoneinfo);
        node.record_string("error", error);
    });
}

async fn run_runtime(
    bootstrap_tx: oneshot::Sender<Result<(), anyhow::Error>>,
    start: Start,
) -> Result<(), anyhow::Error> {
    // DEBT14: the owner of every task that outlives a window, for the
    // worker's life (`scope.rs`). Created before anything is spawned.
    let runtime_scope = fasync::Scope::new_with_name("camellia_runtime");
    crate::scope::install(&runtime_scope);
    // Publish the per-app diagnostics tree (ROADMAP B7 slice) and register a trace
    // provider so `ffx inspect` and `ffx trace` can observe this app's present
    // pipeline. Both capabilities are already routed by the app manifest
    // (inspect/client.shard.cml + fuchsia.tracing.provider.Registry); if either is
    // absent these degrade to no-ops rather than failing.
    let inspector = fuchsia_inspect::component::inspector();
    // Keep the controller alive for the process lifetime; dropping it tears down
    // the publish scope and stops serving InspectSink.
    let _inspect_publish =
        inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
    fuchsia_trace_provider::trace_provider_create_with_fdio();
    publish_locale(inspector.root());
    // W3: the GPU device, before any window exists (iced creates its
    // compositor with the first window).
    #[cfg(feature = "gpu")]
    crate::gpu::install(inspector.root()).await;

    let (tx, mut rx) = mpsc::unbounded::<crate::window_loop::RuntimeMessage>();

    // Host fuchsia.ui.app.ViewProvider service
    let mut fs = ServiceFs::new_local();
    if let Start::Session(_) = start {
        let tx_clone = tx.clone();
        fs.dir("svc").add_fidl_service(move |stream: ViewProviderRequestStream| {
            let tx = tx_clone.clone();
            crate::scope::services().spawn_local(async move {
                if let Err(e) = serve_view_provider(stream, tx).await {
                    log::warn!("serve_view_provider failed: {:?}", e);
                }
            });
        });
    }
    // S3.4: the application's own protocols.
    for install in services().lock().unwrap().drain(..) {
        install(&mut fs);
    }

    // S2: Open With. Installed before the application runs, so a document
    // that started the app is queued for it.
    crate::documents::install();
    // S3.5: libcosmic's file dialogs, through the system's picker.
    if let Start::Session(_) = start {
        crate::chooser::install();
    }
    // B36: cut, copy and paste, through `camellia.clipboard`.
    crate::clipboard::install();
    // S6d: drags across apps.
    crate::dnd::install();
    fs.dir("svc").add_fidl_service(|stream: fidl_camellia_files::DocumentHandlerRequestStream| {
        crate::scope::services().spawn_local(crate::documents::serve(stream));
    });

    fs.take_and_serve_directory_handle()?;
    crate::scope::services().spawn_local(async move {
        fs.collect::<()>().await;
    });

    // System fonts (ROADMAP_WM K2). Done here, before the CreateView2 wait, so
    // the provider round-trips overlap the session's view-creation latency and
    // cost close to nothing in wall-clock; ViewProvider is already being served
    // on its own task, so nothing is blocked meanwhile. What matters for
    // correctness is only that this finishes before `bootstrap_tx` is signalled
    // below, since that is what releases the main thread into
    // `cosmic::app::run` and its first layout.
    crate::fonts::load_system_fonts().await;

    let windows_node = inspector.root().create_child("windows");
    crate::input::publish_input_metrics(inspector.root());
    let mut windows: std::collections::HashMap<u64, crate::window_loop::WindowRuntime> =
        std::collections::HashMap::new();
    // The session's window, the parent of `CreateToplevel` spawns; 0 in a
    // windowless process, which has none (S3.4).
    let koid = match start {
        Start::Session(role) => {
            let result: Result<u64, anyhow::Error> = async {
                // Wait for the Scenic CreateView2 bootstrap message
                let create_args = loop {
                    match rx.next().await {
                        Some(crate::window_loop::RuntimeMessage::CreateView(args)) => break args,
                        Some(other) => log::debug!("Dropped pre-bootstrap message: {:?}", other),
                        None => {
                            let err = anyhow::anyhow!(
                                "ViewProvider stream closed before receiving CreateView2"
                            );
                            return Err(err);
                        }
                    }
                };

                // Initialize the Flatland window
                // Scenic prints this in its own logs, so it is the only thing that says
                // *which* client a session belongs to. It used to be the literal
                // "cosmic_hello_app" for every client in the tree -- so a panel, an applet
                // and the gallery all reported the same name, which made a scenic log
                // actively misleading once there was more than one view class. The process
                // name is what the ELF runner took from the component's own binary.
                let debug_name = process_debug_name();
                let window = FuchsiaWindow::new(create_args, &debug_name).await?;
                let koid = window
                    .view_ref
                    .reference
                    .as_handle_ref()
                    .koid()
                    .map(|k| k.raw_koid())
                    .unwrap_or(0);
                // G1: the desktop's UI scale, before any window exists.
                //
                // This is the one blocking FIDL call on the bootstrap path, and it has to
                // be: iced reads winit's `scale_factor()` when it builds its viewport, and
                // that happens inside `create_window`. One round trip at start-up, nothing
                // after -- the hanging get parks for the life of the process because the
                // scale is fixed for a session.
                //
                // Asking also *declares this window scale-aware*, which is what stops the
                // window manager Flatland-scaling our content on top of the scaling we are
                // about to do ourselves.
                let ui_scale = fetch_ui_scale(koid).await;

                // G3: and the theme, for the same reason and with the same bound. It
                // must be in hand before `bootstrap()` returns, because the application's
                // `Settings::default()` -- which runs next on the main thread -- is what
                // asks libcosmic for the system theme.
                crate::theme::start().await;

                // A8 phase 1: everything that used to be loop-local now lives in one
                // per-window struct. The surface, its Inspect handles and the buffer
                // envelope policy are built inside it; the pumps are started *after* the
                // winit window exists (below), not here.
                // B30: one Inspect subtree per window, under `root/windows`, for the
                // process's lifetime.
                let window_role = match role {
                    crate::shell::SurfaceRole::Window => crate::window_loop::WindowRole::Window,
                    crate::shell::SurfaceRole::ShellSurface => {
                        crate::window_loop::WindowRole::ShellSurface
                    }
                };
                let mut runtime = crate::window_loop::WindowRuntime::new(
                    window,
                    koid,
                    tx.clone(),
                    &windows_node,
                    window_role,
                )
                .await?;

                register_surface_provider(
                    koid,
                    runtime.surface.clone(),
                    runtime.buffer_freed(),
                    runtime.tx(),
                );

                // Setup winit window callback for RedrawRequested
                let callbacks = callbacks_for(runtime.tx());

                let initial_size =
                    dpi::PhysicalSize::new(runtime.window.width, runtime.window.height);
                let _ = INITIAL_SIZE.set((runtime.window.width, runtime.window.height));
                winit_fuchsia::register_window(koid, callbacks, initial_size, ui_scale as f64);
                register_hooks(&tx);

                // C6, then the pumps -- in that order and only now.
                //
                // The pumps are started *after* `register_window` so an injected event can
                // never be addressed to a `WindowId` the winit loop has not created yet.
                // That ordering is free for the bootstrap window and load-bearing for a
                // spawned one, whose view exists only microseconds before `create_window`
                // returns (design doc section 4.4 -- it is also E0a's shape).
                runtime.declare_decorations();
                match role {
                    crate::shell::SurfaceRole::Window => runtime.start_pumps(),
                    crate::shell::SurfaceRole::ShellSurface => runtime.start_shell_pumps(),
                }
                // SEC2: registered as it was made (`flatland.rs`); this is
                // the session's window, the clipboard's fallback caller.
                crate::views::set_main(koid);
                crate::dnd::register_target(koid);
                windows.insert(koid, runtime);
                Ok(koid)
            }
            .await;
            match result {
                Ok(koid) => koid,
                Err(e) => {
                    let _ = bootstrap_tx.send(Err(anyhow::anyhow!("{e:?}")));
                    return Err(e);
                }
            }
        }
        Start::Windowless => {
            // G3, as for a session window: before the application's
            // `Settings::default()` asks libcosmic for the system theme.
            crate::theme::start().await;
            register_hooks(&tx);
            log::info!("S3.4: windowless runtime up; windows open on request");
            0
        }
    };

    // Signal to the bootstrap caller that window is fully registered
    BOOTSTRAPPED.store(true, std::sync::atomic::Ordering::Release);
    if bootstrap_tx.send(Ok(())).is_err() {
        log::warn!("oneshot receiver dropped before bootstrap completed");
    }

    // Hands-off A10 liveness/leak soak (ROADMAP A10 step 4). Present only in a
    // `camellia_liveness_soak=true` build; a no-op otherwise.
    #[cfg(feature = "liveness_soak")]
    crate::soak::spawn(&runtime.scope(), koid, runtime.surface.clone());

    // A8 phase 2b: windows whose closing fade this process has already asked
    // the window manager for. A second close of the same window tears it down,
    // so the wait cannot outlive one round trip -- the same self-limiting rule
    // `popup::request_dismiss` uses.
    let mut closing: std::collections::HashSet<u64> = std::collections::HashSet::new();

    // One timer for the whole process, armed at the earliest deadline any
    // window wants (B11's envelope trim, B12b's collection release). A desktop
    // with nothing armed holds no timer at all, which is the property both
    // features were built around -- so idle stays wake-free however many
    // windows exist. `fasync::Timer` is not `Unpin`, so it is boxed.
    let mut deadline: Option<zx::MonotonicInstant> = None;
    let mut timer: futures::future::Fuse<std::pin::Pin<Box<fasync::Timer>>> =
        futures::future::Fuse::terminated();

    loop {
        enum Wake {
            Message(crate::window_loop::RuntimeMessage),
            Deadline,
            Closed,
        }
        let wake = futures::select! {
            msg = rx.next() => match msg {
                Some(m) => Wake::Message(m),
                None => Wake::Closed,
            },
            () = timer => Wake::Deadline,
        };

        match wake {
            Wake::Closed => break,
            Wake::Message(crate::window_loop::RuntimeMessage::CreateView(_)) => {
                // The session calls CreateView2 exactly once. A second view for
                // this process comes from `CreateToplevel`, not from here.
                log::warn!("ignoring an unexpected second CreateView2");
            }
            Wake::Message(crate::window_loop::RuntimeMessage::Shell(request)) => {
                // E2a: served on this thread's fasync executor, which is the
                // whole point — a FIDL proxy polled anywhere else never wakes.
                // SEC3 §7: an applet may be embedded in another of this
                // process's windows (a popup); everything below is about it.
                let koid = match &request {
                    crate::shell::Request::EmbedApplet { window: Some(w), .. }
                        if windows.contains_key(w) =>
                    {
                        *w
                    }
                    _ => koid,
                };
                let flatland = windows.get(&koid).map(|w| w.window.flatland.clone());
                // A8 phase 4c: an applet's injector needs this surface's own
                // `ViewRef` as its context (it must be an ancestor of the
                // target) and this surface's size as its viewport extents.
                let host = windows.get(&koid).and_then(|w| {
                    fuchsia_scenic::duplicate_view_ref(&w.window.view_ref)
                        .ok()
                        .map(|vr| (vr, (w.window.width as f32, w.window.height as f32)))
                });
                // DEBT14: work about this window is owned by its scope.
                let window_scope = windows.get(&koid).map(|w| w.scope());
                crate::shell::handle(request, flatland, koid, host, window_scope);
            }
            Wake::Message(crate::window_loop::RuntimeMessage::DialogParent { reply }) => {
                // S3.5: the window a file dialog belongs to.
                let parent = crate::chooser::parent_koid(
                    |k| windows.get(&k).is_some_and(|w| w.can_parent_dialog()),
                    koid,
                )
                .and_then(|k| windows.get(&k))
                .and_then(|w| fuchsia_scenic::duplicate_view_ref(&w.window.view_ref).ok());
                let _ = reply.send(parent);
            }
            Wake::Message(crate::window_loop::RuntimeMessage::Run(job)) => {
                // G6: same executor, same reason as `Shell` above.
                // DEBT14: owned by the runtime's `jobs` scope.
                crate::scope::jobs().spawn_local(job());
            }
            Wake::Message(crate::window_loop::RuntimeMessage::EmbedChildViewport {
                host_koid,
                name,
                token,
                interactive,
                under,
            }) => {
                let target_koid = host_koid.unwrap_or(koid);
                let flatland = windows.get(&target_koid).map(|w| w.window.flatland.clone());
                let picture = windows.get(&target_koid).map(|w| w.window.picture.clone());
                // BR1: an interactive child's injector needs this window's
                // own `ViewRef` as its context (an ancestor of the target).
                let host = windows
                    .get(&target_koid)
                    .and_then(|w| fuchsia_scenic::duplicate_view_ref(&w.window.view_ref).ok());
                crate::shell::attach_child_viewport(
                    name,
                    token,
                    flatland,
                    target_koid,
                    interactive,
                    host,
                    under,
                    picture,
                );
            }
            Wake::Message(crate::window_loop::RuntimeMessage::PlaceChildViewport {
                host_koid,
                name,
                x,
                y,
                w,
                h,
            }) => {
                let target_koid = host_koid.unwrap_or(koid);
                crate::shell::place_child_viewport_on_worker(target_koid, &name, x, y, w, h);
            }
            Wake::Message(crate::window_loop::RuntimeMessage::SetChildViewportBackdrop {
                host_koid,
                name,
                color,
            }) => {
                let target_koid = host_koid.unwrap_or(koid);
                crate::shell::set_child_viewport_backdrop_on_worker(target_koid, &name, color);
            }
            Wake::Message(crate::window_loop::RuntimeMessage::RemoveChildViewport {
                host_koid,
                name,
            }) => {
                let target_koid = host_koid.unwrap_or(koid);
                crate::shell::remove_child_viewport_on_worker(target_koid, &name);
            }
            Wake::Message(crate::window_loop::RuntimeMessage::CreatePopup {
                parent_koid,
                positioner,
                reply,
            }) => {
                // The winit thread is blocked on `reply` for the whole of
                // this, exactly as it is for a toplevel spawn.
                let result = crate::window_loop::create_popup(
                    parent_koid,
                    positioner,
                    tx.clone(),
                    &windows_node,
                )
                .await;
                match result {
                    Ok(new_window) => {
                        let new_koid = new_window.koid;
                        windows.insert(new_koid, new_window);
                        // Reply before starting the pumps: E0a's shape again.
                        let _ = reply.send(Ok(new_koid));
                        if let Some(w) = windows.get(&new_koid) {
                            w.start_popup_pumps();
                        }
                    }
                    Err(e) => {
                        log::warn!("A8: CreatePopup failed: {e}");
                        let _ = reply.send(Err(format!("{e}")));
                    }
                }
            }
            Wake::Message(crate::window_loop::RuntimeMessage::SpawnToplevel { request, reply }) => {
                // The winit thread is blocked on `reply` for the whole of this.
                let parent = koid;
                // S3.3: a dialog, if the application asked for one.
                let transient = match take_next_transient() {
                    Some(TransientParent::Main) => windows
                        .get(&koid)
                        .and_then(|w| fuchsia_scenic::duplicate_view_ref(&w.window.view_ref).ok())
                        .map(TransientParent::ViewRef),
                    other => other,
                };
                let result = crate::window_loop::spawn_toplevel(
                    parent,
                    request,
                    transient,
                    tx.clone(),
                    &windows_node,
                )
                .await;
                match result {
                    Ok(new_window) => {
                        let new_koid = new_window.koid;
                        crate::dnd::register_target(new_koid);
                        windows.insert(new_koid, new_window);
                        // Reply *before* starting the pumps, so an injected
                        // event can never be addressed to a `WindowId` the
                        // winit loop has not created yet -- E0a's shape, and
                        // guaranteed tight here because the view exists only
                        // microseconds before `create_window` returns
                        // (design doc section 4.4).
                        let _ = reply.send(Ok(new_koid));
                        if let Some(w) = windows.get(&new_koid) {
                            w.start_pumps();
                        }
                    }
                    Err(e) => {
                        log::warn!("CreateToplevel failed: {e}");
                        let _ = reply.send(Err(e.to_string()));
                    }
                }
            }
            Wake::Message(crate::window_loop::RuntimeMessage::CloseWindow { koid: gone }) => {
                // Dropping the `WindowRuntime` drops its `fasync::Scope`,
                // cancelling its pumps and any outstanding release-fence
                // watchers, and drops its Flatland proxy, closing the session.
                // The window manager then sees the view channel close and runs
                // A5's existing `ClientDied` path.
                // A8 phase 3: a popup is faded out by the window manager, and
                // it can only fade what is still on the screen. So the first
                // close of a popup asks for a dismissal and keeps the view
                // alive; `OnDismissed` brings the close back here once the
                // fade has landed. Without this a menu closed by choosing an
                // item vanished on that frame, while one dismissed by a click
                // outside faded -- the same popup, two exits.
                if crate::popup::request_dismiss(gone) {
                    log::info!("A8: popup {gone} closing; waiting for its fade");
                    continue;
                }
                // The same bargain for an ordinary window: the window manager
                // fades it out while this process keeps drawing it, and
                // `DismissSelf` replies once it is off the screen. Without it
                // a close -- Mod+Q, a title-bar button, the app's own quit --
                // dropped the view on the frame it was decided, leaving the
                // window manager's closing animation nothing to animate.
                // A popup is closed by `Popup.Dismiss` and by nothing else:
                // by the time its close reaches here its own fade has already
                // run, so it must not be offered a second one.
                if !crate::popup::is_popup(gone)
                    && windows.contains_key(&gone)
                    && closing.insert(gone)
                {
                    crate::closing_begin(gone);
                    let back = tx.clone();
                    // SEC2: taken now, while the window is still registered;
                    // the task below runs as it closes.
                    let view_ref = crate::views::for_call(gone, "DismissSelf");
                    // Outlives the window: its fade runs after it closed.
                    crate::scope::windows().spawn_local(async move {
                        match (
                            crate::wm_link::connect::<fidl_camellia_window::WindowSelfMarker>(),
                            view_ref,
                        ) {
                            (Ok(proxy), Some(view_ref)) => {
                                if let Err(e) = proxy.dismiss_self(view_ref).await {
                                    log::warn!("A8: DismissSelf failed for {gone}: {e}");
                                }
                            }
                            (Err(e), _) => log::warn!("A8: no WindowSelf for {gone}: {e}"),
                            // Logged by `for_call`; the window closes anyway.
                            (Ok(_), None) => {}
                        }
                        let _ =
                            back.unbounded_send(crate::window_loop::RuntimeMessage::CloseWindow {
                                koid: gone,
                            });
                    });
                    log::info!("A8: window {gone} closing; waiting for its fade");
                    continue;
                }
                closing.remove(&gone);
                crate::closing_end(gone);
                crate::popup::forget_popup(gone);
                crate::shell::forget_window(gone);
                crate::views::forget(gone);
                if windows.remove(&gone).is_some() {
                    softbuffer::unregister_view(gone);
                    #[cfg(feature = "gpu")]
                    crate::gpu::unregister_view(gone);
                    log::info!("A8: tore down window {gone}");
                }
                if windows.is_empty() {
                    log::info!("A8: last window closed");
                }
            }
            Wake::Message(crate::window_loop::RuntimeMessage::Window { koid, msg }) => {
                let Some(w) = windows.get_mut(&koid) else {
                    log::debug!("dropping {msg:?} for unknown window {koid}");
                    // B27: a failed window is gone before the toolkit closes it.
                    crate::closing_end(koid);
                    continue;
                };
                // B23b, pre-handler observation (B23a close-out section 8.2):
                // observe *before* the handler runs, so a present this
                // iteration is about to issue cannot retroactively excuse a
                // stall that was already there.
                w.observe_liveness();
                // B27: one window's failure is that window's, not the loop's.
                let step: Result<(), anyhow::Error> = async {
                    w.handle(msg).await?;
                    w.pump().await
                }
                .await;
                match step {
                    Ok(()) => w.observe_liveness(),
                    Err(e) => fail_window(&mut windows, &mut closing, koid, e),
                }
            }
            Wake::Deadline => {
                let now = zx::MonotonicInstant::get();
                let mut failed = Vec::new();
                for (&k, w) in windows.iter_mut() {
                    let step: Result<(), anyhow::Error> = async {
                        w.on_deadline(now).await?;
                        w.pump().await
                    }
                    .await;
                    match step {
                        Ok(()) => w.observe_liveness(),
                        Err(e) => failed.push((k, e)),
                    }
                }
                for (k, e) in failed {
                    fail_window(&mut windows, &mut closing, k, e);
                }
            }
        }

        // Re-derive the process-wide deadline from what the windows now want,
        // and re-arm only when it actually moved -- otherwise a busy window
        // would rebuild the timer on every message.
        let want =
            crate::window_loop::earliest_deadline(windows.values().map(|w| w.next_deadline()));
        if want != deadline {
            deadline = want;
            timer = match deadline {
                Some(d) => Box::pin(fasync::Timer::new(d)).fuse(),
                None => futures::future::Fuse::terminated(),
            };
        }
    }

    Ok(())
}

/// The runtime's routes back from the winit thread: popups, shell requests
/// and new toplevels. Every process has them, with or without a window.
fn register_hooks(tx: &mpsc::UnboundedSender<crate::window_loop::RuntimeMessage>) {
    // A8 phase 3: the popup API's route back to this loop. Registered
    // alongside the spawner, because both are "the winit thread needs the
    // runtime to mint it a view".
    crate::popup::register_runtime(tx.clone());
    crate::shell::register_runtime(tx.clone());
    winit_fuchsia::register_spawner(winit_fuchsia::FuchsiaSpawner {
        spawn_toplevel: {
            let tx = tx.clone();
            Arc::new(move |attrs: &winit_core::window::WindowAttributes| {
                // Runs on the **winit thread**, blocked until the runtime
                // answers. See FuchsiaSpawner's doc for why this cannot
                // deadlock.
                let request = crate::window_loop::SpawnRequest {
                    title: Some(attrs.title.clone()).filter(|t| !t.is_empty()),
                    // G1: the application's own logical units; the window
                    // manager applies the desktop scale.
                    size: attrs.surface_size.map(|s| {
                        let l = s.to_logical::<u32>(1.0);
                        (l.width, l.height)
                    }),
                };
                let (rtx, rrx) = std::sync::mpsc::channel();
                tx.unbounded_send(crate::window_loop::RuntimeMessage::SpawnToplevel {
                    request,
                    reply: rtx,
                })
                .map_err(|e| format!("runtime loop is gone: {e}"))?;
                // Bounded so a wedged runtime surfaces as a failed window
                // rather than a hung application. iced turns the error into a
                // panic, which is what every other winit backend does with a
                // failed `create_window`.
                rrx.recv_timeout(std::time::Duration::from_secs(5))
                    .map_err(|_| "timed out waiting for the window manager".to_string())?
            })
        },
    });
}

/// B27: tear down one window whose runtime step failed, leaving the others.
///
/// Dropping the `WindowRuntime` drops its `fasync::Scope` (pumps, fence
/// watchers) and its Flatland proxy, closing that session only, so the window
/// manager removes that view and no other. The toolkit is then asked to close
/// the window through the close handling it already has; for a main window
/// with iced's default `exit_on_close_request` that ends the application,
/// which is right, since its window is gone.
///
/// Deliberately no closing fade (`DismissSelf`): the failed session may be the
/// thing that failed.
fn fail_window(
    windows: &mut std::collections::HashMap<u64, crate::window_loop::WindowRuntime>,
    closing: &mut std::collections::HashSet<u64>,
    koid: u64,
    error: anyhow::Error,
) {
    log::error!("B27: window {koid} failed: {error:#}; tearing it down");
    closing.remove(&koid);
    closing_end(koid);
    crate::popup::forget_proxy(koid);
    crate::popup::forget_popup(koid);
    crate::shell::forget_window(koid);
    crate::views::forget(koid);
    if windows.remove(&koid).is_some() {
        softbuffer::unregister_view(koid);
        #[cfg(feature = "gpu")]
        crate::gpu::unregister_view(koid);
    }
    winit_fuchsia::inject_window_event(koid, winit_core::event::WindowEvent::CloseRequested);
    if windows.is_empty() {
        log::warn!("B27: the failed window was this process's last");
    }
}

/// Build the winit callback set for one window.
///
/// Shared by the bootstrap window and every `CreateToplevel` spawn, so the two
/// cannot drift: each callback simply forwards to that window's `WindowTx`,
/// which stamps its koid.
pub(crate) fn callbacks_for(tx: crate::window_loop::WindowTx) -> winit_fuchsia::FuchsiaCallbacks {
    let tx_for_redraw = tx.clone();
    let tx_for_geom = tx.clone();
    let tx_for_title = tx.clone();
    let tx_for_move = tx.clone();
    let tx_for_resize = tx.clone();
    let tx_for_minimize = tx.clone();
    let tx_for_maximize = tx.clone();
    let tx_for_size = tx.clone();
    let tx_for_cursor = tx.clone();
    let tx_for_cursor_visible = tx.clone();
    let koid = tx.koid();
    let tx_for_close = tx;
    winit_fuchsia::FuchsiaCallbacks {
        request_redraw: Arc::new(move |_window_id| {
            tx_for_redraw.send(Message::RequestRedraw);
        }),
        on_window_created: Arc::new(move |_window_id, size| {
            tx_for_geom.send(Message::WindowCreated { width: size.width, height: size.height });
        }),
        set_title: Arc::new(move |_window_id, title| {
            tx_for_title.send(Message::SetTitle(title.to_string()));
        }),
        start_move: Arc::new(move |_window_id| {
            tx_for_move.send(Message::StartGrab(None));
        }),
        start_resize: Arc::new(move |_window_id, direction| {
            use fidl_camellia_window::ResizeEdge as E;
            use winit_core::window::ResizeDirection as D;
            // winit names the compass point; the window manager names the edge
            // or corner. Same eight values, one mapping, here.
            let edge = match direction {
                D::West => E::Left,
                D::East => E::Right,
                D::North => E::Top,
                D::South => E::Bottom,
                D::NorthWest => E::TopLeft,
                D::NorthEast => E::TopRight,
                D::SouthWest => E::BottomLeft,
                D::SouthEast => E::BottomRight,
            };
            tx_for_resize.send(Message::StartGrab(Some(edge)));
        }),
        set_minimized: Arc::new(move |_window_id, minimized| {
            // Un-minimizing a minimized window returns it to NORMAL (the
            // window manager restores whatever geometry it parked); any other
            // window is left where it is.
            tx_for_minimize.send(if minimized {
                Message::RequestWindowState(fidl_camellia_window::WindowState::Minimized)
            } else {
                Message::Unminimize
            });
        }),
        set_maximized: Arc::new(move |_window_id, maximized| {
            let state = if maximized {
                fidl_camellia_window::WindowState::Maximized
            } else {
                fidl_camellia_window::WindowState::Normal
            };
            tx_for_maximize.send(Message::RequestWindowState(state));
        }),
        close_window: Arc::new(move |_window_id| {
            // A popup is closed by the window manager; nothing waits for it.
            if !crate::popup::is_popup(koid) {
                closing_begin(koid);
            }
            tx_for_close.send(Message::CloseSelf);
        }),
        request_size: Arc::new(move |_window_id, size| {
            tx_for_size.send(Message::RequestSize { width: size.width, height: size.height });
        }),
        set_cursor_icon: Arc::new(move |_window_id, icon| {
            tx_for_cursor.send(Message::SetCursorIcon(icon));
        }),
        set_cursor_visible: Arc::new(move |_window_id, visible| {
            tx_for_cursor_visible.send(Message::SetCursorVisible(visible));
        }),
    }
}

/// Register this window's softbuffer present callback and buffer provider.
///
/// **The sixth per-window declaration.** The design's section 4.5 audit listed
/// five -- decorations, scale, geometry, title and the pumps -- and missed this
/// one, which is the registration that makes a window *renderable at all*:
/// softbuffer looks the koid up when iced creates the window's surface, and a
/// missing entry is an immediate panic inside `create_window`, not a degraded
/// window. Found by the first spawn on FEMU (A8 phase 2a).
///
/// Shared by the bootstrap window and every spawn, for the same reason
/// `callbacks_for` is: two copies of this would drift.
pub(crate) fn register_surface_provider(
    koid: u64,
    surface: std::sync::Arc<std::sync::Mutex<crate::surface::FuchsiaSurface>>,
    buffer_freed: std::sync::Arc<std::sync::Condvar>,
    tx_for_present: crate::window_loop::WindowTx,
) {
    // W3: iced_wgpu's frame source, beside softbuffer's provider; iced's
    // compositor uses whichever backend it was built with.
    #[cfg(feature = "gpu")]
    crate::gpu::register_view(koid, surface.clone(), buffer_freed.clone(), tx_for_present.clone());
    let acquire_policy = crate::acquire::policy_from_env();
    let shared_surface_for_cb = surface.clone();
    let shared_surface_for_present = surface;
    // Generation recorded at acquire time on the winit thread so a rebuild
    // between acquire and present cannot commit/present against the new
    // generation's blank buffer.
    let acquired_gen_for_cb = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let acquired_gen_for_present = acquired_gen_for_cb.clone();
    softbuffer::register_view_with_provider(
        koid,
        Arc::new(move |frame: softbuffer::PresentedFrame<'_>, width, height, damage| {
            // B17: one commit point per softbuffer render, whatever happens to
            // the frame afterwards. `commit_render` ticks the age sequence and
            // performs the damage-bounded VMO copy, and it must run even for a
            // frame we throw away -- iced pushed a layer stack for that render,
            // so every buffer really is one render staler.
            let damage = damage_set_from(damage);
            let expected_gen = acquired_gen_for_present.load(std::sync::atomic::Ordering::Acquire);
            // B26: the frame says which path it took. This used to be read off
            // `pixels.len() == 1`, which made a 1x1 copy-path frame an index.
            match frame {
                softbuffer::PresentedFrame::Direct { index } => present_direct_frame(
                    &shared_surface_for_present,
                    &tx_for_present,
                    index,
                    expected_gen,
                    (width, height),
                    damage.as_ref(),
                ),
                softbuffer::PresentedFrame::Copied(pixels) => present_copied_frame(
                    &shared_surface_for_present,
                    &tx_for_present,
                    pixels,
                    expected_gen,
                    (width, height),
                    damage.as_ref(),
                ),
            }
        }),
        Arc::new(move |width, height| {
            let surf = shared_surface_for_cb.lock().map_err(|e| e.to_string())?;
            // B28: no buffer free? Wait for one, briefly, as a swapchain
            // acquire does -- the alternative is softbuffer's CPU fallback: a
            // full-frame zero-fill and raster that is thrown away (B16c §10).
            // The worker frees buffers without needing this thread, and the
            // wait releases the lock, so it cannot deadlock; it also ends at
            // once if the requested size stops fitting (a release or rebuild).
            let (mut surf, waited) =
                crate::acquire::wait_until(surf, &buffer_freed, acquire_policy.wait, |s| {
                    s.has_free_buffer() || !s.envelope_fits(width, height)
                });
            if waited != crate::acquire::Waited::NotNeeded {
                surf.note_acquire_wait(waited.elapsed());
            }
            // B16c: serve any size the **envelope** can hold, not only the
            // window's current size.
            //
            // This check used to be `surf.width != width`, from a time when a
            // size change always meant a new collection. Under B11 it does not:
            // a buffer allocated for the envelope holds any logical size that
            // fits inside it. Refusing here sent every frame that raced a
            // resize down softbuffer's CPU-vector fallback -- a full-surface
            // raster into memory that was then thrown away, which is exactly
            // the waste B16c exists to remove.
            if !surf.envelope_fits(width, height) {
                surf.note_size_reject();
                return Err("frame does not fit the current envelope".to_string());
            }
            // W3: a GPU surface's images are not mapped; tiny-skia has
            // nowhere to draw.
            if surf.buffers.first().is_some_and(|b| b.mapping.is_none()) {
                return Err("a GPU surface has no CPU buffers".to_string());
            }
            if let Some(buf) = surf.acquire_next() {
                let ptr = buf.base_addr as *mut u32;
                let index = surf.last_acquired_index.unwrap();
                acquired_gen_for_cb.store(surf.generation, std::sync::atomic::Ordering::Release);
                // B17: the ages of the two possible render targets for this
                // frame -- the VMO buffer just reserved, and softbuffer's own
                // CPU vector, which is what a padded-stride surface renders
                // into. softbuffer picks whichever it actually uses.
                let (age, cpu_age) = if damage_enabled() { surf.ages_for(index) } else { (0, 0) };
                // B29: the render holds the mapping for as long as it uses
                // `ptr`, so a pool that lets go of this buffer meanwhile (a
                // B12b release, a rebuild) cannot unmap it under the raster.
                let keep_alive: Option<softbuffer::KeepAlive> =
                    surf.buffers[index].mapping.clone().map(|m| m as softbuffer::KeepAlive);
                Ok(softbuffer::FuchsiaBufferInfo {
                    ptr,
                    stride_bytes: surf.stride_bytes,
                    index,
                    age,
                    cpu_age,
                    keep_alive,
                })
            } else {
                // B16c: the application rendered without being asked.
                //
                // The diagnostic that found this (2026-08-31) reported
                // `now in_use=3 flagged=3; gate saw in_use=2 flagged=2`, same
                // generation — the counter and the flags agreed at both points,
                // so nothing is miscounted: a buffer really was taken between
                // the gate authorising a render and that render acquiring. Only
                // `acquire_next` raises `in_use`, so **another render was in
                // flight**, and it was not one we injected.
                //
                // iced redraws of its own accord — a `SurfaceResized`, an
                // animation, a subscription — and those renders reach this
                // provider without passing the gate. The gate governs what the
                // runtime *asks* for; it cannot govern what the toolkit decides
                // to draw. Kept at debug: the condition is understood, bounded,
                // and counted in `buffer_pool/acquire_failures_total`.
                surf.acquire_fail_seq = surf.acquire_fail_seq.wrapping_add(1);
                let n = surf.acquire_fail_seq;
                if n <= 5 || n % 256 == 0 {
                    log::debug!(
                        "B16c acquire failed (#{n}): now in_use={} flagged={} pool={} \
                         buffers={} gen={}; gate saw in_use={} flagged={} gen={} (pass #{}); \
                         asked {}x{} envelope {}x{}",
                        surf.accounting.in_use,
                        surf.flagged_in_use(),
                        surf.accounting.pool_size,
                        surf.buffers.len(),
                        surf.generation,
                        surf.gate_in_use,
                        surf.gate_flagged,
                        surf.gate_generation,
                        surf.gate_seq,
                        width,
                        height,
                        surf.envelope_width,
                        surf.envelope_height,
                    );
                }
                Err("no buffers available".to_string())
            }
        }),
    );
}

/// The zero-copy half of the present callback: softbuffer rendered straight
/// into VMO buffer `index`, so record the render and queue that index.
fn present_direct_frame(
    surface: &std::sync::Mutex<crate::surface::FuchsiaSurface>,
    tx: &crate::window_loop::WindowTx,
    index: usize,
    expected_gen: u64,
    (width, height): (u32, u32),
    damage: Option<&DamageSet>,
) {
    // Zero-copy path: softbuffer rendered straight into VMO buffer
    // `index`; just present that index.
    let generation = {
        let Ok(mut surf) = surface.lock() else { return };
        // A resize can rebuild the collection between the acquire
        // and here, in which case iced rendered into the *retired*
        // generation's mapping and the current buffer `index` is
        // blank. Drop the frame rather than marking the new generation's
        // blank buffer clean or presenting it.
        if surf.generation != expected_gen {
            log::debug!(
                "dropping direct frame for retired generation {expected_gen} (current is {})",
                surf.generation
            );
            drop(surf);
            tx.send(Message::FrameDropped);
            return;
        }
        // B14: the render is finished; clean what it wrote before the frame
        // is queued for presentation (a no-op on x64).
        surf.clean_after_render(index, damage, height);
        let age = surf.history.age(crate::damage::Slot::Vmo(index));
        if let Err(e) =
            surf.commit_render(RenderTarget::Direct { index }, &[], (width, height), damage, age)
        {
            log::warn!("commit_render failed: {e:?}");
        }
        if surf.width != width || surf.height != height {
            surf.damage_stats.stretched_frames += 1;
            surf.sync_damage_inspect();
        }
        surf.generation
    };
    tx.send(Message::PresentFrame(PresentRequest {
        buffer_index: index,
        width,
        height,
        generation,
    }));
}

/// The single-copy half of the present callback: softbuffer rendered into its
/// own vector, so copy it into the buffer the provider reserved and queue that.
fn present_copied_frame(
    surface: &std::sync::Mutex<crate::surface::FuchsiaSurface>,
    tx: &crate::window_loop::WindowTx,
    pixels: &[u32],
    expected_gen: u64,
    (width, height): (u32, u32),
    damage: Option<&DamageSet>,
) {
    // Single-copy path (ROADMAP B10.1): copy softbuffer's frame straight
    // into the VMO buffer the provider already reserved for this frame
    // (`last_acquired_index`), then present that index. One memcpy, no
    // intermediate pool buffer, no second copy on the worker thread. The
    // provider callback above ran first on this same (winit main) thread
    // and set `last_acquired_index`, so reading it here is race-free, and
    // the copy makes the VMO independent of softbuffer's reused `pixels`
    // so the worker can present asynchronously.
    //
    // Since B17 the copy is bounded to the rows this frame damaged
    // *plus* whatever the destination buffer still owed from frames
    // it missed, which `commit_render` works out.
    let mut surf = match surface.lock() {
        Ok(s) => s,
        Err(_) => return,
    };
    if surf.generation != expected_gen {
        log::debug!(
            "dropping copied frame for retired generation {expected_gen} (current is {})",
            surf.generation
        );
        drop(surf);
        tx.send(Message::FrameDropped);
        return;
    }
    let cpu_age = surf.history.age(crate::damage::Slot::Cpu);
    if surf.width != width || surf.height != height {
        surf.damage_stats.stretched_frames += 1;
    }
    let idx = match surf.last_acquired_index {
        Some(i) => i,
        None => {
            // No reserved buffer this frame. B16a: say so, so the
            // loop asks again -- this is the path that used to lose
            // the request outright.
            let _ =
                surf.commit_render(RenderTarget::Dropped, pixels, (width, height), damage, cpu_age);
            drop(surf);
            tx.send(Message::FrameDropped);
            return;
        }
    };
    if let Err(e) = surf.commit_render(
        RenderTarget::Copied { index: idx },
        pixels,
        (width, height),
        damage,
        cpu_age,
    ) {
        log::warn!("commit_render failed: {e:?}");
        surf.release_by_index(idx);
        drop(surf);
        tx.send(Message::FrameDropped);
        return;
    }
    let generation = surf.generation;
    drop(surf);
    tx.send(Message::PresentFrame(PresentRequest { buffer_index: idx, width, height, generation }));
}

async fn serve_view_provider(
    mut stream: ViewProviderRequestStream,
    tx: mpsc::UnboundedSender<crate::window_loop::RuntimeMessage>,
) -> Result<(), fidl::Error> {
    while let Some(req) = stream.try_next().await? {
        match req {
            ViewProviderRequest::CreateView2 { args, .. } => {
                let _ = tx.unbounded_send(crate::window_loop::RuntimeMessage::CreateView(args));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn spawn_flatland_event_pump(
    stream: fidl_flatland::FlatlandEventStream,
    tx: crate::window_loop::WindowTx,
    scope: &fasync::ScopeHandle,
) {
    scope.spawn_local(async move {
        let tx_closed = tx.clone();
        let _ = stream
            .try_for_each(move |event| {
                let msg = match event {
                    fidl_flatland::FlatlandEvent::OnNextFrameBegin { values } => {
                        Message::OnNextFrameBegin(values)
                    }
                    fidl_flatland::FlatlandEvent::OnFramePresented { .. } => {
                        Message::OnFramePresented
                    }
                    fidl_flatland::FlatlandEvent::OnError { error } => Message::OnError(error),
                };
                tx.send(msg);
                futures::future::ready(Ok(()))
            })
            .await;
        tx_closed.send(Message::FlatlandClosed);
    });
}

/// B12b: report every change of `ParentViewportStatus`.
pub(crate) fn spawn_status_pump(
    watcher: fidl_flatland::ParentViewportWatcherProxy,
    tx: crate::window_loop::WindowTx,
    scope: &fasync::ScopeHandle,
    dialog: Option<u64>,
) {
    scope.spawn_local(async move {
        loop {
            match watcher.get_status().await {
                Ok(status) => {
                    let connected =
                        matches!(status, fidl_flatland::ParentViewportStatus::ConnectedToDisplay);
                    tx.send(Message::ViewportStatus { connected });
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => {
                    // S3.4: the window manager removed this dialog without
                    // asking (`WindowRuntime::is_dialog`); the application
                    // hears it as a close request.
                    if let Some(koid) = dialog {
                        log::info!("S3.4: dialog {koid}'s viewport closed; closing it");
                        winit_fuchsia::inject_window_event(
                            koid,
                            winit_core::event::WindowEvent::CloseRequested,
                        );
                    }
                    return;
                }
                Err(e) => {
                    log::warn!("B12b: ParentViewportWatcher status pump closed: {e:?}");
                    return;
                }
            }
        }
    });
}

pub(crate) fn spawn_layout_pump(
    watcher: fidl_flatland::ParentViewportWatcherProxy,
    tx: crate::window_loop::WindowTx,
    scope: &fasync::ScopeHandle,
) {
    scope.spawn_local(async move {
        loop {
            match watcher.get_layout().await {
                Ok(info) => {
                    if let Some(size) = info.logical_size {
                        if size.width > 0 && size.height > 0 {
                            tx.send(Message::Resize { width: size.width, height: size.height });
                        }
                    }
                }
                Err(fidl::Error::ClientChannelClosed { .. }) => return,
                Err(e) => {
                    log::warn!("ParentViewportWatcher closed: {e:?}");
                    return;
                }
            }
        }
    });
}
