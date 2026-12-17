// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! BR1: the browser's side of Chromium's WebEngine (`fuchsia.web`), on the
//! runtime's fasync worker (FIDL lives there; iced runs on tokio).
//!
//! One `Context`, created with **a filtered service directory**, served
//! here: only the protocols named in WebEngine's shards (`ENGINE_PROTOCOLS`)
//! are forwarded from the app's `/svc` (never `camellia.*`, the pointer
//! injector, or `ContextProvider`), and
//! `fuchsia.ui.input3.Keyboard` is served by the app, because the window
//! manager sends keys only to the window's own view and the page is a view
//! inside it (documentation/br1_camellia_browser.md §2). One `Frame`, its view
//! embedded as the window's interactive child viewport `page`.

use anyhow::{Context as _, Error, anyhow};
use fidl::endpoints::{ClientEnd, Proxy as _, create_proxy, create_request_stream};
use fidl_fuchsia_io as fio;
use fidl_fuchsia_settings as fsettings;
use fidl_fuchsia_ui_input3 as input3;
use fidl_fuchsia_web as fweb;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::ServiceFs;
use futures::channel::mpsc;
use futures::{StreamExt, TryStreamExt};
use std::sync::{Mutex, OnceLock};

/// The window's child viewport the page is drawn in.
pub const PAGE: &str = "page";

/// What the toolbar asks of the page.
#[derive(Clone, Debug)]
pub enum Command {
    Load(String),
    Back,
    Forward,
    Reload,
    Stop,
    /// HiDPI: the desktop scale, as the page's zoom ([`page_scale`]).
    PageScale(f32),
    /// BR8: follow Camellia's dark / light theme (`prefers-color-scheme`);
    /// BR9: and its window colour under the page (sRGB, 0-1).
    Theme {
        dark: bool,
        backdrop: [f32; 3],
    },
    /// BR8: drop the frame and context, remove `/data/web` immediately, and
    /// report `Event::ClearedAndReadyToQuit`.
    ClearAndShutdown,
}

/// What the page tells the toolbar.
#[derive(Clone, Debug)]
pub enum Event {
    /// The page is embedded and takes navigations.
    Ready,
    /// Navigation state; each field is set only when it changed.
    Navigation(Navigation),
    /// The engine may not run here: `web.content` is not granted (or the
    /// policy refused it). Nothing was created.
    NotAllowed,
    /// BR8: the `network` permission is not granted. Nothing was created:
    /// WebEngine aborts without the network's interfaces watcher
    /// (`fuchsia.net.interfaces.State`, part of the grant) even when the
    /// context does not ask for `NETWORK`, so even the bundled pages need it.
    NetworkNotAllowed,
    /// A navigation was refused (`INVALID_URL`, ...).
    LoadFailed(String),
    /// The engine could not be started, or went away.
    Failed(String),
    /// BR6 (#7): browsing data could not be removed; tried again next start.
    ClearFailed,
    /// BR8: `ClearAndShutdown` finished; the window may close now.
    ClearedAndReadyToQuit,
}

#[derive(Clone, Debug, Default)]
pub struct Navigation {
    pub url: Option<String>,
    pub title: Option<String>,
    pub can_go_back: Option<bool>,
    pub can_go_forward: Option<bool>,
    pub loaded: Option<bool>,
    /// BR3: the engine shows its own error page instead of the site.
    pub error_page: Option<bool>,
}

static CMD_TX: OnceLock<mpsc::UnboundedSender<Command>> = OnceLock::new();
static EVENT_RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Event>>>> = OnceLock::new();

/// The page's keyboard listener, fed by [`page_key_sink`] (one queue, so the
/// page receives its keys in order), tagged with a generation id so a dying
/// listener task clears only its own slot.
static PAGE_KEYS: Mutex<Option<(u64, mpsc::UnboundedSender<input3::KeyEvent>)>> = Mutex::new(None);
static PAGE_KEYS_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// BR3: the web profile (site storage -- `localStorage`, IndexedDB -- and
/// caches), in the app's `data` storage: per account, on its encrypted
/// volume, removed with the app. Not cookies: this WebEngine (158) keeps
/// them in memory even with a profile (no `Cookies` database is ever
/// written; measured, BR3 §5), and `fuchsia.web.CookieManager` cannot set
/// one, so a login held in a cookie ends with the browser. A site that keeps
/// its session in site storage stays logged in.
const PROFILE: &str = "/data/web";

/// BR3: present, the profile is removed before the engine next starts
/// ("Clear browsing data"). The engine owns the profile while it runs and
/// says nothing when it has let go of it (`CreateContextParams`), so it is
/// never removed under a running engine.
const CLEAR_MARKER: &str = "/data/clear-browsing-data";

/// BR3: the size the engine keeps the profile under.
const PROFILE_QUOTA_BYTES: u64 = 512 * 1024 * 1024;

/// Ask for the browsing data to be removed when the browser next starts.
pub fn clear_browsing_data_at_next_start() -> std::io::Result<()> {
    std::fs::write(CLEAR_MARKER, b"")?;
    log::info!("BR3: browsing data will be cleared at the next start");
    Ok(())
}

/// The profile directory to give the context: cleared first if asked, made
/// if missing. `None` (a session forgotten at exit) when the app has no
/// storage, as when started with no app id.
///
/// BR6 (#7): the removal can be large (caches), so it runs off the
/// runtime's worker, which also serves the window. The request stays until
/// the profile is gone: a failed removal is tried again at the next start,
/// and says so (`clear_failed`).
/// Also whether a removal asked for failed.
async fn profile_directory() -> (Option<ClientEnd<fio::DirectoryMarker>>, bool) {
    let state = fuchsia_async::unblock(prepare_profile).await;
    crate::inspect::profile(state.inspect());
    let clear_failed = matches!(state, ProfileState::ClearFailed);
    if let ProfileState::None(why) = &state {
        log::warn!("BR3: no profile directory ({why}); this session is not kept");
        return (None, false);
    }
    let directory = match fuchsia_fs::directory::open_in_namespace(
        PROFILE,
        fio::PERM_READABLE | fio::PERM_WRITABLE,
    ) {
        Ok(dir) => match dir.into_client_end() {
            Ok(end) => {
                log::info!("BR3: profile {PROFILE} ({})", state.inspect());
                Some(end)
            }
            Err(_) => {
                crate::inspect::profile("none");
                None
            }
        },
        Err(e) => {
            log::warn!("BR3: opening the profile failed: {e}; this session is not kept");
            crate::inspect::profile("none");
            None
        }
    };
    (directory, clear_failed)
}

/// What [`prepare_profile`] did.
enum ProfileState {
    Kept,
    Cleared,
    /// The removal failed; the request stays for the next start.
    ClearFailed,
    None(String),
}

impl ProfileState {
    fn inspect(&self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Cleared => "cleared",
            Self::ClearFailed => "clear_failed",
            Self::None(_) => "none",
        }
    }
}

/// Blocking file work for [`profile_directory`], on a blocking thread.
fn prepare_profile() -> ProfileState {
    let mut state = ProfileState::Kept;
    if std::path::Path::new(CLEAR_MARKER).exists() {
        match std::fs::remove_dir_all(PROFILE) {
            Ok(()) => {
                log::info!("BR3: browsing data cleared");
                state = ProfileState::Cleared;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => state = ProfileState::Cleared,
            Err(e) => {
                log::warn!("BR3: clearing browsing data failed: {e}; tried again next start");
                state = ProfileState::ClearFailed;
            }
        }
        if matches!(state, ProfileState::Cleared) {
            let _ = std::fs::remove_file(CLEAR_MARKER);
        }
    }
    match std::fs::create_dir_all(PROFILE) {
        Ok(()) => state,
        Err(e) => ProfileState::None(e.to_string()),
    }
}

/// Start the engine and load `home` at `initial_scale` and `initial_dark`,
/// with `backdrop` (the theme's window colour, sRGB 0-1) under the page
/// until it draws. Once.
pub fn start(home: String, initial_scale: f32, initial_dark: bool, backdrop: [f32; 3]) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded::<Command>();
    let (ev_tx, ev_rx) = mpsc::unbounded::<Event>();
    if CMD_TX.set(cmd_tx).is_err() {
        return;
    }
    let _ = EVENT_RX.set(Mutex::new(Some(ev_rx)));
    let worker_ev_tx = ev_tx.clone();
    let started = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let result =
            run(home, initial_scale, initial_dark, backdrop, cmd_rx, worker_ev_tx.clone()).await;
        if let Err(e) = result {
            log::error!("BR1: the web engine failed: {e:#}");
            let _ = worker_ev_tx.unbounded_send(Event::Failed(format!("{e:#}")));
        }
    });
    if let Err(e) = started {
        log::error!("BR1: could not start the web engine worker: {e}");
        let _ = ev_tx
            .unbounded_send(Event::Failed(format!("Could not start the web engine worker: {e}")));
    }
}

pub fn send(command: Command) -> bool {
    CMD_TX.get().is_some_and(|tx| tx.unbounded_send(command).is_ok())
}

/// The engine's events, for `Subscription::run` (borrows the receiver on
/// each poll, as `shell::events` does, so a recreated subscription keeps it).
pub fn events() -> impl futures::Stream<Item = Event> + Send {
    futures::stream::poll_fn(|cx| {
        let Some(slot) = EVENT_RX.get() else { return std::task::Poll::Pending };
        let Ok(mut guard) = slot.lock() else { return std::task::Poll::Ready(None) };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

async fn run(
    home: String,
    initial_scale: f32,
    initial_dark: bool,
    backdrop: [f32; 3],
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
) -> Result<(), Error> {
    // A context created without executable memory starts, then loses every
    // renderer to a V8 "process OOM" (BR0). Asking first turns a revoked
    // permission into the toolbar's message instead.
    if !executable_memory_allowed().await {
        log::warn!("BR1: fuchsia.kernel.VmexResource unavailable; web.content not granted");
        let _ = events.unbounded_send(Event::NotAllowed);
        return Ok(());
    }

    let (data_directory, clear_failed) = profile_directory().await;
    if clear_failed {
        let _ = events.unbounded_send(Event::ClearFailed);
    }
    let page_gpu = page_gpu_feature().await;
    // BR8: measured on FEMU, a context without the network grant loses its
    // web_instance at once (Chromium's network change notifier aborts on a
    // closed `fuchsia.net.interfaces.State`), NETWORK flag or not. Say so
    // instead of "The web engine stopped."
    if !network_allowed().await {
        log::warn!("BR8: fuchsia.posix.socket.Provider unavailable; network not granted");
        let _ = events.unbounded_send(Event::NetworkNotAllowed);
        return Ok(());
    }
    let provider = connect_to_protocol::<fweb::ContextProviderMarker>()
        .context("connecting to fuchsia.web.ContextProvider")?;
    let (context, context_server) = create_proxy::<fweb::ContextMarker>();
    provider
        .create(
            fweb::CreateContextParams {
                service_directory: Some(serve_service_directory().await?),
                // BR3: site storage and caches persist here, in the app's
                // own storage on the account's encrypted volume; without it
                // everything is forgotten at exit.
                data_quota_bytes: data_directory.as_ref().map(|_| PROFILE_QUOTA_BYTES),
                data_directory,
                // BR6: the bundled pages, `fuchsia-dir://camellia/...`.
                content_directories: home_pages(),
                features: Some(
                    fweb::ContextFeatureFlags::NETWORK
                        | fweb::ContextFeatureFlags::AUDIO
                        | fweb::ContextFeatureFlags::KEYBOARD
                        | page_gpu,
                ),
                ..Default::default()
            },
            context_server,
        )
        .context("ContextProvider.Create")?;

    let (frame, frame_server) = create_proxy::<fweb::FrameMarker>();
    context.create_frame(frame_server).context("Context.CreateFrame")?;

    let (listener, mut navigation) = create_request_stream::<fweb::NavigationEventListenerMarker>();
    frame
        .set_navigation_event_listener2(Some(listener), fweb::NavigationEventListenerFlags::empty())
        .context("Frame.SetNavigationEventListener2")?;

    let pair = fuchsia_scenic::flatland::ViewCreationTokenPair::new()
        .context("creating the page's view tokens")?;
    frame
        .create_view2(fweb::CreateView2Args {
            view_creation_token: Some(pair.view_creation_token),
            ..Default::default()
        })
        .context("Frame.CreateView2")?;
    // BR2: under the window, so the toolbar's menus draw over the page.
    // BR9: the theme's window colour shows until the page draws (Chromium
    // paints its own canvas from its first frame), never a white flash in a
    // dark theme; `Command::Theme` keeps it current.
    winit_fuchsia_runtime::shell::embed_interactive_child_viewport_under(
        PAGE,
        pair.viewport_creation_token,
        backdrop,
    )
    .map_err(|e| anyhow!("embedding the page: {e}"))?;

    let (controller, controller_server) = create_proxy::<fweb::NavigationControllerMarker>();
    frame.get_navigation_controller(controller_server).context("Frame.GetNavigationController")?;
    let _ = events.unbounded_send(Event::Ready);

    let scope = fuchsia_async::Scope::current();
    let nav_events = events.clone();
    // Under a page the backdrop is white, as every browser's: WebEngine leaves
    // transparent what a page paints no background for, and a page without
    // one assumes white (its default text is black). The theme's colour is
    // kept only until the first page commits, so a dark theme's first frames
    // never flash white (BR9); a site with a dark mode paints its own.
    let page_committed = std::rc::Rc::new(std::cell::Cell::new(false));
    let nav_committed = page_committed.clone();
    scope.spawn_local(async move {
        while let Ok(Some(request)) = navigation.try_next().await {
            let fweb::NavigationEventListenerRequest::OnNavigationStateChanged {
                change,
                responder,
            } = request;
            if change.url.is_some() && !nav_committed.replace(true) {
                log::info!("BR9: a page committed; the backdrop under pages is white");
                winit_fuchsia_runtime::shell::set_child_viewport_backdrop(PAGE, PAGE_BACKDROP);
            }
            let _ = nav_events.unbounded_send(Event::Navigation(Navigation {
                url: change.url,
                title: change.title,
                can_go_back: change.can_go_back,
                can_go_forward: change.can_go_forward,
                loaded: change.is_main_document_loaded,
                error_page: change.page_type.map(|t| t == fweb::PageType::Error),
            }));
            // Acknowledging asks for the next change.
            let _ = responder.send();
        }
    });
    let watched = frame.clone();
    let closed_events = events.clone();
    let shut_down = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let shut_down_watch = shut_down.clone();
    scope.spawn_local(async move {
        let _ = watched.on_closed().await;
        if shut_down_watch.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        log::warn!("BR1: the web frame closed");
        let _ = closed_events.unbounded_send(Event::Failed("The web engine stopped.".into()));
    });

    // BR8: apply the initial scale and theme before loading `home` so the
    // first page renders once at `scale.factor` and Camellia's colour scheme.
    let scale = page_scale(initial_scale);
    crate::inspect::page_scale(scale);
    log_err(
        "SetContentAreaSettings",
        frame.set_content_area_settings(&fweb::ContentAreaSettings {
            page_scale: Some(scale),
            theme: Some(theme_type(initial_dark)),
            ..Default::default()
        }),
    );

    load(&controller, &home, &events).await;
    while let Some(command) = commands.next().await {
        match command {
            Command::Load(url) => load(&controller, &url, &events).await,
            Command::Back => log_err("GoBack", controller.go_back()),
            Command::Forward => log_err("GoForward", controller.go_forward()),
            Command::Reload => log_err("Reload", controller.reload(fweb::ReloadType::PartialCache)),
            Command::Stop => log_err("Stop", controller.stop()),
            Command::PageScale(scale) => {
                log::info!("BR1: page scale {scale}");
                log_err(
                    "SetContentAreaSettings",
                    frame.set_content_area_settings(&fweb::ContentAreaSettings {
                        page_scale: Some(scale),
                        ..Default::default()
                    }),
                );
            }
            Command::Theme { dark, backdrop } => {
                if !page_committed.get() {
                    winit_fuchsia_runtime::shell::set_child_viewport_backdrop(PAGE, backdrop);
                }
                log_err(
                    "SetContentAreaSettings",
                    frame.set_content_area_settings(&fweb::ContentAreaSettings {
                        theme: Some(theme_type(dark)),
                        ..Default::default()
                    }),
                );
            }
            Command::ClearAndShutdown => {
                // BR8: drop the frame and context so web_instance releases
                // `/data/web`, then remove the profile before quitting.
                // `CLEAR_MARKER` remains as a fallback (and tells the next
                // start to report `profile = cleared`).
                shut_down.store(true, std::sync::atomic::Ordering::Release);
                drop((controller, frame, context));
                remove_profile_now().await;
                let _ = events.unbounded_send(Event::ClearedAndReadyToQuit);
                return Ok(());
            }
        }
    }
    // The context and frame live as long as the toolbar can send commands.
    drop((frame, context));
    Ok(())
}

/// BR8: remove `/data/web` right after dropping the context (with one short
/// retry while `web_instance` finishes tearing down). If it still fails,
/// `CLEAR_MARKER` remains on disk for the next start.
async fn remove_profile_now() {
    for attempt in 0..2 {
        let res = fuchsia_async::unblock(|| std::fs::remove_dir_all(PROFILE)).await;
        match res {
            Ok(()) => {
                log::info!("BR8: browsing data removed before exit");
                return;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if attempt == 0 => {
                log::info!("BR8: retrying profile removal after context teardown ({e})");
                fuchsia_async::Timer::new(fuchsia_async::MonotonicDuration::from_millis(200)).await;
            }
            Err(e) => {
                log::warn!(
                    "BR8: immediate profile removal failed ({e}); marker kept for next start"
                );
            }
        }
    }
}

async fn load(
    controller: &fweb::NavigationControllerProxy,
    url: &str,
    events: &mpsc::UnboundedSender<Event>,
) {
    let params = fweb::LoadUrlParams {
        type_: Some(fweb::LoadUrlReason::Typed),
        was_user_activated: Some(true),
        ..Default::default()
    };
    match controller.load_url(url, params).await {
        Ok(Ok(())) => log::info!("BR1: loading {}", crate::address::redacted(url)),
        Ok(Err(e)) => {
            log::warn!("BR1: LoadUrl refused: {e:?}");
            let _ = events.unbounded_send(Event::LoadFailed(match e {
                fweb::NavigationControllerError::InvalidUrl => "Not a valid address.".into(),
                other => format!("Could not load the page ({other:?})."),
            }));
        }
        Err(e) => log::warn!("BR1: LoadUrl: {e:?}"),
    }
}

fn log_err(what: &str, result: Result<(), fidl::Error>) {
    if let Err(e) = result {
        log::warn!("BR1: {what}: {e:?}");
    }
}

/// Whether this app may give the engine executable memory: the
/// `web.content` grant routes `fuchsia.kernel.VmexResource` and the security
/// policy allows it to this app. Either refusal closes the channel.
async fn executable_memory_allowed() -> bool {
    let Ok(vmex) = connect_to_protocol::<fidl_fuchsia_kernel::VmexResourceMarker>() else {
        return false;
    };
    // The resource itself is dropped at once; the engine asks for its own.
    vmex.get().await.is_ok()
}

/// BR6 (#1): the browser's bundled pages (the home page), served to the
/// engine read-only as `fuchsia-dir://camellia/`. The engine can fetch
/// these files but not list the directory.
fn home_pages() -> Option<Vec<fweb::ContentDirectoryProvider>> {
    match fuchsia_fs::directory::open_in_namespace(HOME_PAGES, fio::PERM_READABLE) {
        Ok(dir) => match dir.into_client_end() {
            Ok(directory) => Some(vec![fweb::ContentDirectoryProvider {
                name: Some(HOME_PROVIDER.to_string()),
                directory: Some(directory),
                ..Default::default()
            }]),
            Err(_) => None,
        },
        Err(e) => {
            log::warn!("BR6: no bundled pages at {HOME_PAGES}: {e}");
            None
        }
    }
}

/// The package's bundled pages, and the name the engine serves them by.
const HOME_PAGES: &str = "/pkg/data/home";
const HOME_PROVIDER: &str = "camellia";

/// What the web context's service directory serves itself.
enum Served {
    Keyboard(input3::KeyboardRequestStream),
}

/// The backdrop under a committed page: white, what a page without a
/// background of its own assumes (sRGB 0-1).
const PAGE_BACKDROP: [f32; 3] = [1.0, 1.0, 1.0];

fn theme_type(dark: bool) -> fsettings::ThemeType {
    if dark { fsettings::ThemeType::Dark } else { fsettings::ThemeType::Light }
}

/// BR8: whether the `network` permission is granted. `/svc` lists every
/// protocol the manifest uses, routed or not (an unrouted one fails only when
/// opened), so a directory listing proves nothing: make one real call, as
/// [`executable_memory_allowed`] does. Unrouted, the channel closes.
async fn network_allowed() -> bool {
    let Ok(sockets) = connect_to_protocol::<fidl_fuchsia_posix_socket::ProviderMarker>() else {
        return false;
    };
    sockets.interface_index_to_name(1).await.is_ok()
}

/// BR8: whether the Vulkan loader is routed, by one real call (see
/// [`network_allowed`]).
async fn vulkan_loader_routed() -> bool {
    let Ok(loader) = connect_to_protocol::<fidl_fuchsia_vulkan_loader::LoaderMarker>() else {
        return false;
    };
    loader.get_supported_features().await.is_ok()
}

/// BR5: the GPU build asks the engine to draw pages with Vulkan, always
/// (operator decision: no hardware check, so the CPU and GPU builds can be
/// compared as they are). It needs the Vulkan loader, which the app host
/// routes for `render` in app.ron; started without it (by URL, no grants),
/// the page stays on the CPU rather than asking for what is not there.
async fn page_gpu_feature() -> fweb::ContextFeatureFlags {
    let (flags, why) = if !cfg!(feature = "cpu_gpu") {
        (fweb::ContextFeatureFlags::empty(), "off (cpu build)")
    } else if vulkan_loader_routed().await {
        (fweb::ContextFeatureFlags::VULKAN, "on")
    } else {
        (fweb::ContextFeatureFlags::empty(), "off (no Vulkan loader)")
    };
    log::info!("BR5: page rendering with Vulkan: {why}");
    crate::inspect::vulkan(why);
    flags
}

/// BR6 (#5): what the engine is handed of the app's `/svc`: the protocols
/// of WebEngine's shards the manifests include (base and its syslog, audio,
/// network, view; Vulkan and its trace for the GPU build). The keyboard is
/// served here instead. A unit test reads the shards and holds this list
/// to them.
const ENGINE_PROTOCOLS: &[&str] = &[
    // context_provider_create_base (+ syslog/use).
    "fuchsia.buildinfo.Provider",
    "fuchsia.device.NameProvider",
    "fuchsia.fonts.Provider",
    "fuchsia.hwinfo.Product",
    "fuchsia.intl.PropertyProvider",
    "fuchsia.kernel.VmexResource",
    "fuchsia.logger.LogSink",
    "fuchsia.media.ProfileProvider",
    "fuchsia.memorypressure.Provider",
    "fuchsia.process.Launcher",
    "fuchsia.scheduler.RoleManager",
    "fuchsia.sysmem.Allocator",
    "fuchsia.sysmem2.Allocator",
    "fuchsia.tracing.perfetto.ProducerConnector",
    // _with_audio.
    "fuchsia.media.Audio",
    "fuchsia.media.AudioDeviceEnumerator",
    "fuchsia.media.SessionAudioConsumerFactory",
    // _with_network.
    "fuchsia.net.interfaces.State",
    "fuchsia.net.name.Lookup",
    "fuchsia.posix.socket.Provider",
    // _with_view.
    "fuchsia.accessibility.semantics.SemanticsManager",
    "fuchsia.ui.composition.Allocator",
    "fuchsia.ui.composition.Flatland",
    // _with_vulkan (vulkan/client + trace/use), the GPU build.
    "fuchsia.tracing.provider.Registry",
    "fuchsia.vulkan.loader.Loader",
];

fn is_engine_protocol(name: &str) -> bool {
    ENGINE_PROTOCOLS.contains(&name)
}

async fn serve_service_directory() -> Result<ClientEnd<fio::DirectoryMarker>, Error> {
    let svc = fuchsia_fs::directory::open_in_namespace("/svc", fuchsia_fs::PERM_READABLE)
        .context("opening /svc")?;
    let entries = fuchsia_fs::directory::readdir(&svc).await.context("listing /svc")?;

    let mut fs = ServiceFs::new_local();
    let keyboard =
        <input3::KeyboardMarker as fidl::endpoints::DiscoverableProtocolMarker>::PROTOCOL_NAME;
    // BR6 (#5): only what WebEngine's shards ask for, never everything the
    // app was given (its window, clipboard, pointer injector, ...).
    let (forwarded, withheld): (Vec<String>, Vec<String>) = entries
        .into_iter()
        .map(|e| e.name)
        .filter(|n| n != keyboard)
        .partition(|n| is_engine_protocol(n));
    log::info!("BR6: the engine is handed {} protocol(s), not {withheld:?}", forwarded.len());
    for name in forwarded {
        let path = format!("/svc/{name}");
        fs.add_service_at(name, move |channel: zx::Channel| {
            if let Err(e) = fdio::service_connect(&path, channel) {
                log::warn!("BR1: forwarding {path} to the page: {e:?}");
            }
            None::<Served>
        });
    }
    fs.add_fidl_service_at(keyboard, Served::Keyboard);

    let (client, server) = fidl::endpoints::create_endpoints::<fio::DirectoryMarker>();
    fs.serve_connection(server).context("serving the page's /svc")?;
    fuchsia_async::Scope::current().spawn_local(fs.for_each_concurrent(None, |served| async {
        match served {
            Served::Keyboard(stream) => serve_keyboard(stream).await,
        }
    }));
    Ok(client)
}

/// The page's `fuchsia.ui.input3.Keyboard`: it registers its listener here,
/// and [`page_key_sink`] feeds it while the page has the keyboard.
async fn serve_keyboard(mut stream: input3::KeyboardRequestStream) {
    while let Ok(Some(request)) = stream.try_next().await {
        let input3::KeyboardRequest::AddListener { view_ref: _, listener, responder } = request;
        let listener = listener.into_proxy();
        let (tx, mut rx) = mpsc::unbounded::<input3::KeyEvent>();
        let generation = PAGE_KEYS_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *PAGE_KEYS.lock().unwrap() = Some((generation, tx));
        log::info!("BR1: the page registered its keyboard listener");
        fuchsia_async::Scope::current().spawn_local(async move {
            while let Some(event) = rx.next().await {
                if let Err(e) = listener.on_key_event(&event).await {
                    log::warn!("BR1: the page's keyboard listener: {e:?}");
                    let mut guard = PAGE_KEYS.lock().unwrap();
                    if guard.as_ref().is_some_and(|(id, _)| *id == generation) {
                        *guard = None;
                    }
                    return;
                }
            }
        });
        let _ = responder.send();
    }
}

/// The page's zoom for a desktop scale (`scale.factor`, G1).
///
/// Camellia's windows ignore Scenic's global `device_pixel_ratio` and work
/// in device pixels, each app applying the desktop scale itself; Chromium
/// only knows Scenic's. `ContentAreaSettings.page_scale` multiplies into the
/// page's `window.devicePixelRatio`, so the desktop scale given as the page
/// scale lays the page out as large as the toolbar beside it, rendered at
/// the display's resolution (not upscaled). Clamped to what a page can use;
/// nonsense is 1.0.
pub fn page_scale(desktop: f32) -> f32 {
    if desktop.is_finite() && desktop > 0.0 { desktop.clamp(0.5, 4.0) } else { 1.0 }
}

/// The browser's own shortcuts, which stay with the toolbar while the page
/// has the keyboard: `Ctrl+L` and `F6` (the address bar), `F5` (reload).
pub fn is_browser_shortcut(key: fidl_fuchsia_input::Key, ctrl: bool) -> bool {
    use fidl_fuchsia_input::Key;
    matches!(key, Key::F5 | Key::F6) || (ctrl && key == Key::L)
}

/// Modifier keys reach **both** the page and the toolbar while the page has
/// the keyboard: the page needs them to type (`Shift`), and the toolbar's
/// key tracker needs them for its own shortcuts (`Ctrl+L`), which it would
/// otherwise see as a bare `L`.
pub fn is_modifier(key: fidl_fuchsia_input::Key) -> bool {
    use fidl_fuchsia_input::Key;
    matches!(
        key,
        Key::LeftCtrl
            | Key::RightCtrl
            | Key::LeftShift
            | Key::RightShift
            | Key::LeftAlt
            | Key::RightAlt
            | Key::LeftMeta
            | Key::RightMeta
    )
}

/// Whether a `Ctrl` is down, from the events the page's sink sees: an
/// event's `modifiers` field is not always set on the way here.
///
/// BR6 (#2): it starts released each time the page takes the keyboard. A
/// `Ctrl` released while the toolbar had the keyboard (as after `Ctrl+L`)
/// never reaches the sink, and a latch that outlived the sink read every
/// later `l` typed into the page as `Ctrl+L`.
#[derive(Debug, Default)]
pub struct CtrlLatch {
    held: bool,
}

impl CtrlLatch {
    /// Note `event`; whether `Ctrl` is down for it.
    pub fn on_event(&mut self, event: &input3::KeyEvent) -> bool {
        use fidl_fuchsia_input::Key;
        if let Some(Key::LeftCtrl | Key::RightCtrl) = event.key {
            self.held = matches!(
                event.type_,
                Some(input3::KeyEventType::Pressed | input3::KeyEventType::Sync)
            );
        }
        self.held
            || event.modifiers.is_some_and(|m| {
                m.intersects(
                    input3::Modifiers::CTRL
                        | input3::Modifiers::LEFT_CTRL
                        | input3::Modifiers::RIGHT_CTRL,
                )
            })
    }
}

/// BR6 (#8): the keys the page holds (pressed through the sink, not yet
/// released), so it can be told they are gone when it loses the keyboard.
static PAGE_HELD: Mutex<Vec<fidl_fuchsia_input::Key>> = Mutex::new(Vec::new());

fn note_page_key(event: &input3::KeyEvent) {
    let Some(key) = event.key else { return };
    let mut held = PAGE_HELD.lock().unwrap();
    match event.type_ {
        Some(input3::KeyEventType::Pressed | input3::KeyEventType::Sync) => {
            if !held.contains(&key) {
                held.push(key);
            }
        }
        Some(input3::KeyEventType::Released | input3::KeyEventType::Cancel) => {
            held.retain(|k| *k != key)
        }
        _ => {}
    }
}

/// BR6 (#8): the page lost the keyboard: `CANCEL` every key it still holds
/// (the release will go to the toolbar), as the window manager does for a
/// window that loses focus (B25).
pub fn release_page_keys() {
    let held = std::mem::take(&mut *PAGE_HELD.lock().unwrap());
    let Some((_, tx)) = PAGE_KEYS.lock().unwrap().clone() else { return };
    let now = zx::MonotonicInstant::get().into_nanos();
    for key in held {
        let _ = tx.unbounded_send(input3::KeyEvent {
            timestamp: Some(now),
            type_: Some(input3::KeyEventType::Cancel),
            key: Some(key),
            ..Default::default()
        });
    }
}

/// The runtime's key sink while the page has the keyboard: every key goes
/// to the page, except the browser's shortcuts (and modifiers, which go to
/// both). A key the page has not asked for yet (no listener) stays with the
/// toolbar.
pub fn page_key_sink() -> winit_fuchsia_runtime::key_sink::KeySink {
    let latch = Mutex::new(CtrlLatch::default());
    std::sync::Arc::new(move |event: &input3::KeyEvent| {
        let Some(key) = event.key else { return false };
        let ctrl = latch.lock().unwrap().on_event(event);
        if is_browser_shortcut(key, ctrl) {
            return false;
        }
        let Some((_, tx)) = PAGE_KEYS.lock().unwrap().clone() else { return false };
        let sent = tx.unbounded_send(event.clone()).is_ok();
        if sent {
            note_page_key(event);
            crate::inspect::key_to_page();
        }
        // A modifier is the page's and the toolbar's.
        sent && !is_modifier(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fidl_fuchsia_input::Key;

    #[test]
    fn only_the_browsers_shortcuts_stay_with_the_toolbar() {
        assert!(is_browser_shortcut(Key::L, true));
        assert!(is_browser_shortcut(Key::F6, false));
        assert!(is_browser_shortcut(Key::F5, false));
        assert!(!is_browser_shortcut(Key::L, false), "a plain L is typing");
        assert!(!is_browser_shortcut(Key::A, true), "Ctrl+A is the page's");
        assert!(!is_browser_shortcut(Key::Enter, false));
        assert!(!is_browser_shortcut(Key::Escape, false));
    }

    fn key(key: Key, type_: input3::KeyEventType) -> input3::KeyEvent {
        input3::KeyEvent { key: Some(key), type_: Some(type_), ..Default::default() }
    }

    #[test]
    fn a_fresh_latch_has_no_ctrl() {
        use input3::KeyEventType::*;
        // The sink before: Ctrl went down in the page, then Ctrl+L moved
        // the keyboard to the toolbar, which saw the release.
        let mut before = CtrlLatch::default();
        assert!(before.on_event(&key(Key::LeftCtrl, Pressed)));
        assert!(before.on_event(&key(Key::L, Pressed)));
        // The page takes the keyboard again with a new latch: `l` is typing.
        let mut latch = CtrlLatch::default();
        assert!(!latch.on_event(&key(Key::L, Pressed)));
        assert!(!is_browser_shortcut(Key::L, false));
    }

    #[test]
    fn the_latch_follows_ctrl_and_the_modifiers_field() {
        use input3::KeyEventType::*;
        let mut latch = CtrlLatch::default();
        assert!(latch.on_event(&key(Key::RightCtrl, Pressed)));
        assert!(latch.on_event(&key(Key::L, Pressed)));
        assert!(!latch.on_event(&key(Key::RightCtrl, Released)));
        assert!(latch.on_event(&key(Key::LeftCtrl, Sync)));
        assert!(!latch.on_event(&key(Key::LeftCtrl, Cancel)));
        let mut with_mods = key(Key::L, Pressed);
        with_mods.modifiers = Some(input3::Modifiers::CTRL);
        assert!(latch.on_event(&with_mods));
    }

    /// The protocols a shard's `use`s name (quoted `fuchsia.*` names).
    fn protocols_in(shard: &str) -> Vec<String> {
        shard
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(|l| l.split('"').skip(1).step_by(2).map(str::to_string).collect::<Vec<_>>())
            .filter(|n| n.starts_with("fuchsia.") && n.chars().any(|c| c.is_ascii_uppercase()))
            .collect()
    }

    #[test]
    fn the_engine_is_handed_exactly_its_shards() {
        const SHARDS: &[&str] = &[
            include_str!("../../../../sdk/lib/syslog/use.shard.cml"),
            include_str!("../../../../sdk/lib/trace/use.shard.cml"),
            include_str!("../../../../sdk/lib/vulkan/client.shard.cml"),
            include_str!(
                "../../../chromium/web_engine/meta/shards/context_provider_create_base.shard.cml"
            ),
            include_str!(
                "../../../chromium/web_engine/meta/shards/context_provider_create_with_audio.shard.cml"
            ),
            include_str!(
                "../../../chromium/web_engine/meta/shards/context_provider_create_with_keyboard.shard.cml"
            ),
            include_str!(
                "../../../chromium/web_engine/meta/shards/context_provider_create_with_network.shard.cml"
            ),
            include_str!(
                "../../../chromium/web_engine/meta/shards/context_provider_create_with_view.shard.cml"
            ),
        ];
        let keyboard =
            <input3::KeyboardMarker as fidl::endpoints::DiscoverableProtocolMarker>::PROTOCOL_NAME;
        let mut wanted: Vec<String> =
            SHARDS.iter().flat_map(|s| protocols_in(s)).filter(|n| n != keyboard).collect();
        wanted.sort();
        wanted.dedup();
        let mut allowed: Vec<String> = ENGINE_PROTOCOLS.iter().map(|s| s.to_string()).collect();
        allowed.sort();
        assert_eq!(allowed, wanted, "ENGINE_PROTOCOLS must be exactly the shards' protocols");
        // Never the app's own powers.
        for name in ["fuchsia.ui.pointerinjector.Registry", "fuchsia.web.ContextProvider"] {
            assert!(!is_engine_protocol(name), "{name}");
        }
    }

    #[test]
    fn the_page_is_zoomed_by_the_desktop_scale() {
        assert_eq!(page_scale(1.0), 1.0);
        assert_eq!(page_scale(1.35), 1.35);
        assert_eq!(page_scale(2.0), 2.0);
        assert_eq!(page_scale(9.0), 4.0);
        assert_eq!(page_scale(0.1), 0.5);
        assert_eq!(page_scale(0.0), 1.0);
        assert_eq!(page_scale(f32::NAN), 1.0);
    }

    #[test]
    fn modifiers_are_shared_and_letters_are_not() {
        for k in [Key::LeftCtrl, Key::RightCtrl, Key::LeftShift, Key::RightAlt, Key::LeftMeta] {
            assert!(is_modifier(k), "{k:?}");
        }
        for k in [Key::L, Key::Enter, Key::Space, Key::F6] {
            assert!(!is_modifier(k), "{k:?}");
        }
    }
}
