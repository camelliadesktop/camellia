// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_bg` -- the wallpaper layer (ROADMAP G5).
//!
//! A shell surface (E1) in the `background` band, anchored `fill`: the window
//! manager launches it into its `#shell` collection, hands it the display as
//! its view, and stacks it beneath every window and every other shell surface.
//! It shows one of the bundled wallpapers (K3, `/wallpapers`) as one Flatland
//! image, and nothing else:
//!
//! - **What to show** comes from `camellia.settings.Config`'s `background`
//!   section, watched by hanging get -- the same document the window manager
//!   reads its own sections from, so a choice made in the Settings application
//!   is live here without a new protocol. An empty `wallpaper` means no image,
//!   and the window manager's solid desktop colour shows through: the existing
//!   "Desktop colour" setting is the solid-colour case, not a second colour.
//! - **How to show it** is `zoom` / `fit` / `stretch` (`camellia_wallpapers::
//!   placement`). `fit`'s bars are not painted -- the image is allocated at its
//!   fitted size and translated -- so they are the desktop colour by omission.
//! - **Under the panel** its light parts are toned down (C25, `shade.rs`), by
//!   `panel.opacity`, so the bar needs no background of its own.
//! - **When**: a viewport size or a configuration change rebuilds the picture;
//!   decode and scale run on a worker thread, the loop only allocates, copies
//!   and presents. At rest the component presents nothing, holds one mapped
//!   VMO, and waits on two hanging gets.
//!
//! The compositor never decodes an image and never waits for this component;
//! a bad file here is a warning and a blank layer, not a dead desktop.
//!
//! Design: [documentation/g5_k3_wallpaper.md](../../documentation/g5_k3_wallpaper.md).

mod picture;
mod shade;

use anyhow::{Context, Error};
use camellia_wallpapers::{BackgroundConfig, Entry, PanelShade, Scaling, WALLPAPERS_DIR};
use fidl_camellia_settings as fsettings;
use fidl_fuchsia_math::{SizeU, Vec_};
use fidl_fuchsia_ui_app::{ViewProviderRequest, ViewProviderRequestStream};
use fidl_fuchsia_ui_composition as ui_comp;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::ServiceFs;
use fuchsia_inspect::{NumericProperty, Property};
use fuchsia_scenic::ViewRefPair;
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt, TryStreamExt};
use log::{info, warn};

use crate::picture::{Frame, Picture};

const ROOT_TRANSFORM_ID: ui_comp::TransformId = ui_comp::TransformId { value: 1 };
/// Carries the picture's translation; its content is the current image or
/// nothing.
const PICTURE_TRANSFORM_ID: ui_comp::TransformId = ui_comp::TransformId { value: 2 };
/// Content ids start here and count up, one per uploaded picture, so a
/// retiring image and its replacement never share an id inside one present.
const FIRST_CONTENT_ID: u64 = 16;

/// Everything the loop reacts to, from four sources, on one channel.
enum Event {
    /// `ParentViewportWatcher.GetLayout` answered.
    Layout(SizeU),
    /// `Config.Watch` answered.
    Config(String),
    /// G5b: `Theme.Watch` answered with this mode (`true` is dark).
    Mode(bool),
    /// `OnNextFrameBegin` granted credits.
    Credits(u32),
    /// The worker finished (or failed) a decode. `generation` identifies which
    /// request this answers; a stale one is dropped.
    Decoded { generation: u64, result: Result<Frame, String> },
    /// The parent viewport or the Flatland session went away: exit, the WM
    /// relaunches with backoff.
    Closed(&'static str),
}

struct Inspect {
    /// The wallpaper asked for (set when a decode starts).
    wallpaper: fuchsia_inspect::StringProperty,
    /// K9: the wallpaper actually on screen -- set only once its image is
    /// uploaded, empty while nothing is shown -- which is what a scenario
    /// waits on.
    shown: fuchsia_inspect::StringProperty,
    scaling: fuchsia_inspect::StringProperty,
    view: fuchsia_inspect::StringProperty,
    /// C25: the panel shade's strength in the picture shown.
    shade_percent: fuchsia_inspect::UintProperty,
    decode_ms: fuchsia_inspect::UintProperty,
    resize_ms: fuchsia_inspect::UintProperty,
    upload_ms: fuchsia_inspect::UintProperty,
    rebuilds_total: fuchsia_inspect::UintProperty,
    presents_total: fuchsia_inspect::UintProperty,
    failures_total: fuchsia_inspect::UintProperty,
}

impl Inspect {
    fn new(root: &fuchsia_inspect::Node) -> Self {
        let n = root.create_child("wallpaper");
        let s = Self {
            wallpaper: n.create_string("wallpaper", ""),
            shown: n.create_string("shown", ""),
            scaling: n.create_string("scaling", ""),
            view: n.create_string("view", ""),
            shade_percent: n.create_uint("shade_percent", 0),
            decode_ms: n.create_uint("decode_ms", 0),
            resize_ms: n.create_uint("resize_ms", 0),
            upload_ms: n.create_uint("upload_ms", 0),
            rebuilds_total: n.create_uint("rebuilds_total", 0),
            presents_total: n.create_uint("presents_total", 0),
            failures_total: n.create_uint("failures_total", 0),
        };
        root.record(n);
        s
    }
}

#[fuchsia::main(logging = true)]
async fn main() -> Result<(), Error> {
    info!("camellia_bg starting");
    let inspector = fuchsia_inspect::component::inspector();
    let _inspect_publish =
        inspect_runtime::publish(inspector, inspect_runtime::PublishOptions::default());
    let stats = Inspect::new(inspector.root());

    // DEBT14: every background task belongs to this root scope and ends when
    // `main` exits.
    let scope = fuchsia_async::Scope::new_with_name("camellia_bg");
    let vp_scope = scope.to_handle();

    // ViewProvider first, so the WM's CreateView2 queues rather than fails.
    let (view_tx, mut view_rx) = mpsc::channel::<fidl_fuchsia_ui_app::CreateView2Args>(1);
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(move |stream: ViewProviderRequestStream| {
        let mut tx = view_tx.clone();
        vp_scope.spawn_local(async move {
            let mut stream = stream;
            while let Ok(Some(request)) = stream.try_next().await {
                if let ViewProviderRequest::CreateView2 { args, .. } = request {
                    if tx.send(args).await.is_err() {
                        warn!("camellia_bg: second CreateView2 ignored -- single view only");
                    }
                }
            }
        });
    });
    fs.take_and_serve_directory_handle()?;
    scope.spawn_local(async move {
        fs.collect::<()>().await;
    });

    let index = load_index();

    let args = view_rx.next().await.context("ViewProvider closed before CreateView2")?;
    let view_creation_token =
        args.view_creation_token.context("CreateView2 without a view_creation_token")?;

    let flatland = connect_to_protocol::<ui_comp::FlatlandMarker>()?;
    let allocator = connect_to_protocol::<ui_comp::AllocatorMarker>()?;
    flatland.set_debug_name("camellia_bg")?;
    flatland.create_transform(&ROOT_TRANSFORM_ID)?;
    flatland.set_root_transform(&ROOT_TRANSFORM_ID)?;
    flatland.create_transform(&PICTURE_TRANSFORM_ID)?;
    flatland.add_child(&ROOT_TRANSFORM_ID, &PICTURE_TRANSFORM_ID)?;

    let (parent_viewport_watcher, parent_viewport_server) =
        fidl::endpoints::create_proxy::<ui_comp::ParentViewportWatcherMarker>();
    let viewref_pair = ViewRefPair::new().map_err(|e| anyhow::anyhow!("ViewRefPair::new: {e}"))?;
    let view_identity = fidl_fuchsia_ui_views::ViewIdentityOnCreation::from(viewref_pair);
    flatland.create_view2(
        view_creation_token,
        view_identity,
        ui_comp::ViewBoundProtocols::default(),
        parent_viewport_server,
    )?;

    let (tx, mut rx) = mpsc::unbounded::<Event>();
    start_layout_pump(parent_viewport_watcher, tx.clone(), &scope);
    start_credit_pump(flatland.take_event_stream(), tx.clone(), &scope);
    start_config_pump(tx.clone(), &scope);
    start_theme_pump(tx.clone(), &scope);

    // --- the loop ---------------------------------------------------------
    // Scenic grants the first credit implicitly (README section 9).
    let mut credits: u32 = 1;
    let mut size: Option<SizeU> = None;
    let mut config = BackgroundConfig::default();
    // C25: the shade behind the panel, if there is one along the top.
    let mut shade: Option<PanelShade> = None;
    // G5b: which mode's wallpaper to show. Unknown until the first theme
    // snapshot, and nothing is drawn until then, so a light session never
    // flashes the dark wallpaper.
    let mut is_dark: Option<bool> = None;
    // What was last built, so a config or theme change that
    // does not change what is shown costs nothing.
    let mut built: Option<Look> = None;
    let mut current: Option<Picture> = None;
    let mut next_content_id = FIRST_CONTENT_ID;
    // The request the worker is answering; anything older is stale.
    let mut generation: u64 = 0;
    // What has been queued but not yet presented: content changes wait for a
    // credit, and a picture retires only once the present replacing it is out.
    let mut present_pending = false;
    // Never read, only held: its job is to keep the mapping and collection of
    // a replaced picture alive until the present that stops sampling it.
    #[allow(clippy::collection_is_never_read)]
    let mut retiring: Vec<Picture> = Vec::new();

    while let Some(event) = rx.next().await {
        let mut rebuild = false;
        // A new view size always needs a new picture, even of the same file.
        let mut resized = false;
        match event {
            Event::Closed(why) => {
                info!("camellia_bg: {why}; exiting");
                return Ok(());
            }
            Event::Credits(n) => credits += n,
            Event::Layout(logical) => {
                if size != Some(logical) {
                    info!("camellia_bg: view is {}x{}", logical.width, logical.height);
                    stats.view.set(&format!("{}x{}", logical.width, logical.height));
                    size = Some(logical);
                    resized = true;
                    rebuild = true;
                }
            }
            Event::Config(text) => {
                let (bg, err) = camellia_wallpapers::parse_background(&text);
                if let Some(err) = err {
                    warn!("camellia_bg: configuration does not parse ({err}); no wallpaper");
                }
                let new_shade = camellia_wallpapers::parse_panel_shade(&text);
                if new_shade != shade {
                    info!("camellia_bg: panel shade = {new_shade:?}");
                    shade = new_shade;
                    rebuild = true;
                }
                if bg != config {
                    info!("camellia_bg: background = {bg:?}");
                    config = bg;
                    rebuild = true;
                }
            }
            Event::Mode(dark) => {
                if is_dark != Some(dark) {
                    info!("camellia_bg: mode is {}", if dark { "dark" } else { "light" });
                    is_dark = Some(dark);
                    rebuild = true;
                }
            }
            Event::Decoded { generation: g, result } => {
                if g != generation {
                    // A newer request superseded this one; its answer is on
                    // the way.
                    continue;
                }
                match result {
                    Err(e) => {
                        warn!("camellia_bg: {e}; showing nothing");
                        stats.failures_total.add(1);
                        stats.shown.set("");
                        stats.shade_percent.set(0);
                        // Whatever was on screen no longer matches the
                        // configuration; take it down rather than lie.
                        if let Some(old) = current.take() {
                            flatland.set_content(
                                &PICTURE_TRANSFORM_ID,
                                &ui_comp::ContentId { value: 0 },
                            )?;
                            flatland.release_image(&old.content_id)?;
                            retiring.push(old);
                            present_pending = true;
                        }
                    }
                    Ok(frame) => {
                        let content_id = ui_comp::ContentId { value: next_content_id };
                        next_content_id += 1;
                        match Picture::upload(&flatland, &allocator, content_id, &frame).await {
                            Ok(picture) => {
                                let d = picture.placement.dest;
                                flatland.set_content(&PICTURE_TRANSFORM_ID, &content_id)?;
                                flatland.set_translation(
                                    &PICTURE_TRANSFORM_ID,
                                    &Vec_ { x: d.x as i32, y: d.y as i32 },
                                )?;
                                if let Some(old) = current.take() {
                                    // Ordered after the SetContent above inside
                                    // one present: the transform lets go first,
                                    // so the release is collected, not refused.
                                    flatland.release_image(&old.content_id)?;
                                    retiring.push(old);
                                }
                                info!(
                                    "camellia_bg: picture {}x{} at ({}, {}) -- decode {} ms, resize {} ms, upload {} ms",
                                    d.w,
                                    d.h,
                                    d.x,
                                    d.y,
                                    frame.decode_ms,
                                    frame.resize_ms,
                                    picture.upload_ms
                                );
                                stats.decode_ms.set(frame.decode_ms);
                                stats.resize_ms.set(frame.resize_ms);
                                stats.upload_ms.set(picture.upload_ms);
                                stats.shown.set(
                                    built.as_ref().map(|l| l.wallpaper.as_str()).unwrap_or(""),
                                );
                                stats.shade_percent.set(
                                    built
                                        .as_ref()
                                        .and_then(|l| l.shade)
                                        .map_or(0, |s| (s.strength * 100.0).round() as u64),
                                );
                                current = Some(picture);
                                present_pending = true;
                            }
                            Err(e) => {
                                warn!("camellia_bg: upload failed ({e:#}); keeping what is shown");
                                stats.failures_total.add(1);
                            }
                        }
                    }
                }
            }
        }

        // G5b: what the active mode wants. A size change always rebuilds;
        // otherwise only a change in what is shown does.
        let wanted = is_dark.map(|dark| Look {
            wallpaper: config.wallpaper_for(dark).to_string(),
            scaling: config.scaling(),
            shade,
            dark,
        });
        let rebuild = rebuild && wanted.is_some() && (resized || wanted != built);
        if rebuild {
            built = wanted.clone();
        }
        if rebuild {
            if let (Some(view), Some(look)) = (size, wanted) {
                let wallpaper = look.wallpaper.clone();
                generation += 1;
                stats.rebuilds_total.add(1);
                stats.wallpaper.set(&wallpaper);
                stats.scaling.set(look.scaling.name());
                match camellia_wallpapers::find(&index, &wallpaper) {
                    None => {
                        if !wallpaper.trim().is_empty() {
                            warn!(
                                "camellia_bg: no bundled wallpaper named {:?}; showing nothing",
                                wallpaper
                            );
                        }
                        // A decode in flight is cancelled by the generation bump.
                        stats.shown.set("");
                        stats.shade_percent.set(0);
                        if let Some(old) = current.take() {
                            flatland.set_content(
                                &PICTURE_TRANSFORM_ID,
                                &ui_comp::ContentId { value: 0 },
                            )?;
                            flatland.release_image(&old.content_id)?;
                            retiring.push(old);
                            present_pending = true;
                        }
                    }
                    Some(entry) => {
                        spawn_decode(entry, look, view, generation, tx.clone());
                    }
                }
            }
        }

        if present_pending && credits > 0 {
            flatland.present(ui_comp::PresentArgs {
                requested_presentation_time: Some(0),
                ..Default::default()
            })?;
            credits -= 1;
            present_pending = false;
            stats.presents_total.add(1);
            // The present that stops referencing them has been issued; the
            // mappings and collections can go.
            retiring.clear();
        }
    }
    Ok(())
}

/// Read the bundled index once at start. Missing or malformed is a warning
/// and an empty set: the layer runs and shows nothing.
fn load_index() -> Vec<Entry> {
    let path = format!("{WALLPAPERS_DIR}/{}", camellia_wallpapers::INDEX_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => match camellia_wallpapers::parse_index(&text) {
            Ok(index) => {
                info!("camellia_bg: {} bundled wallpapers", index.len());
                index
            }
            Err(e) => {
                warn!("camellia_bg: {path} does not parse ({e}); no wallpapers");
                Vec::new()
            }
        },
        Err(e) => {
            warn!("camellia_bg: cannot read {path} ({e}); is the `wallpapers` directory routed?");
            Vec::new()
        }
    }
}

/// What the layer shows. A change in any of it is a new picture.
#[derive(Clone, PartialEq)]
struct Look {
    wallpaper: String,
    scaling: Scaling,
    shade: Option<PanelShade>,
    dark: bool,
}

struct DecodeJob {
    path: String,
    look: Look,
    view: SizeU,
    generation: u64,
    tx: mpsc::UnboundedSender<Event>,
}

/// Decode on a single persistent latest-wins worker thread. `image` is
/// synchronous CPU work with no cancellation point, so keeping one thread
/// bounds memory/CPU during rapid resizes or theme toggles without panicking.
fn spawn_decode(
    entry: &Entry,
    look: Look,
    view: SizeU,
    generation: u64,
    tx: mpsc::UnboundedSender<Event>,
) {
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    static SLOT: OnceLock<Arc<(Mutex<Option<DecodeJob>>, Condvar)>> = OnceLock::new();
    let slot = SLOT.get_or_init(|| {
        let pair = Arc::new((Mutex::new(None::<DecodeJob>), Condvar::new()));
        let worker = pair.clone();
        if let Err(e) =
            std::thread::Builder::new().name("wallpaper-decode".into()).spawn(move || {
                let (lock, cvar) = &*worker;
                loop {
                    let job = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                        while guard.is_none() {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        guard.take().unwrap()
                    };
                    info!(
                        "camellia_bg: decoding {} ({}) for {}x{} {:?}",
                        job.look.wallpaper,
                        job.path,
                        job.view.width,
                        job.view.height,
                        job.look.scaling
                    );
                    let result = picture::decode(
                        &job.path,
                        job.look.scaling,
                        job.view.width,
                        job.view.height,
                    )
                    .map(|mut frame| {
                        if let Some(shade) = job.look.shade {
                            let d = frame.placement.dest;
                            shade::apply(&mut frame.bgra, d.w, d.y, shade, job.look.dark);
                        }
                        frame
                    })
                    .map_err(|e| format!("{}: {e:#}", job.look.wallpaper));
                    let _ = job
                        .tx
                        .unbounded_send(Event::Decoded { generation: job.generation, result });
                }
            })
        {
            warn!("camellia_bg: could not spawn wallpaper decode thread: {e}");
        }
        pair
    });
    let (lock, cvar) = &**slot;
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(DecodeJob { path: entry.path(WALLPAPERS_DIR), look, view, generation, tx });
        cvar.notify_one();
    }
}

/// `GetLayout` is a hanging get: the first call answers with the initial size
/// and each later one parks until the WM resizes the view.
fn start_layout_pump(
    watcher: ui_comp::ParentViewportWatcherProxy,
    tx: mpsc::UnboundedSender<Event>,
    scope: &fuchsia_async::Scope,
) {
    scope.spawn_local(async move {
        loop {
            match watcher.get_layout().await {
                Ok(layout) => {
                    if let Some(logical) = layout.logical_size {
                        if tx.unbounded_send(Event::Layout(logical)).is_err() {
                            return;
                        }
                    }
                }
                Err(_) => {
                    let _ = tx.unbounded_send(Event::Closed("parent viewport closed"));
                    return;
                }
            }
        }
    });
}

/// Presenting without a credit closes the session; credits arrive on the
/// event stream and are counted by the loop.
fn start_credit_pump(
    mut events: ui_comp::FlatlandEventStream,
    tx: mpsc::UnboundedSender<Event>,
    scope: &fuchsia_async::Scope,
) {
    scope.spawn_local(async move {
        loop {
            match events.next().await {
                Some(Ok(ui_comp::FlatlandEvent::OnNextFrameBegin { values })) => {
                    let n = values.additional_present_credits.unwrap_or(0);
                    if n > 0 && tx.unbounded_send(Event::Credits(n)).is_err() {
                        return;
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => {
                    let _ = tx.unbounded_send(Event::Closed("Flatland session closed"));
                    return;
                }
            }
        }
    });
}

/// `Config.Watch`, the WM's own pump shape: the first call answers at once,
/// each later one parks until the document changes. Reconnects with backoff
/// if `camellia_settings` restarts.
fn start_config_pump(tx: mpsc::UnboundedSender<Event>, scope: &fuchsia_async::Scope) {
    scope.spawn_local(async move {
        let mut backoff = std::time::Duration::from_millis(500);
        let mut connected_once = false;
        loop {
            let proxy = match connect_to_protocol::<fsettings::ConfigMarker>() {
                Ok(p) => p,
                Err(e) if !connected_once => {
                    warn!(
                        "camellia_bg: camellia.settings.Config is not routed ({e:?}); no wallpaper"
                    );
                    return;
                }
                Err(e) => {
                    warn!("camellia_bg: Config reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match proxy.watch().await {
                    Ok(snapshot) => {
                        connected_once = true;
                        backoff = std::time::Duration::from_millis(500);
                        let text = match decode_snapshot(snapshot) {
                            Ok(text) => text,
                            Err(e) => {
                                warn!(
                                    "camellia_bg: a configuration snapshot could not be read ({e:#})"
                                );
                                continue;
                            }
                        };
                        if tx.unbounded_send(Event::Config(text)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        if !connected_once && format!("{e:?}").contains("NOT_FOUND") {
                            warn!("camellia_bg: Config is not routed ({e:?}); no wallpaper");
                            return;
                        }
                        warn!("camellia_bg: the settings provider went away ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            if tx.is_closed() {
                return;
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
}

/// G5b: `Theme.Watch`, for which mode is active -- the bit every libcosmic
/// client restyles by, so the wallpaper and the theme cannot disagree.
/// Reconnects with backoff if `camellia_settings` restarts.
fn start_theme_pump(tx: mpsc::UnboundedSender<Event>, scope: &fuchsia_async::Scope) {
    scope.spawn_local(async move {
        let mut known = false;
        let mut backoff = std::time::Duration::from_millis(500);
        loop {
            let proxy = match connect_to_protocol::<fsettings::ThemeMarker>() {
                Ok(p) => p,
                Err(e) if !known => {
                    warn!(
                        "camellia_bg: camellia.settings.Theme is unavailable ({e:?}); using the dark wallpaper"
                    );
                    let _ = tx.unbounded_send(Event::Mode(true));
                    return;
                }
                Err(e) => {
                    warn!("camellia_bg: Theme reconnect failed ({e:?}); retrying");
                    fuchsia_async::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };
            loop {
                match proxy.watch().await {
                    Ok(snapshot) => {
                        let dark = snapshot.chrome.and_then(|c| c.is_dark).unwrap_or(true);
                        known = true;
                        backoff = std::time::Duration::from_millis(500);
                        if tx.unbounded_send(Event::Mode(dark)).is_err() {
                            return;
                        }
                    }
                    Err(e) => {
                        if !known {
                            let _ = tx.unbounded_send(Event::Mode(true));
                            if format!("{e:?}").contains("NOT_FOUND") {
                                warn!("camellia_bg: Theme is not routed ({e:?}); using dark");
                                return;
                            }
                        }
                        warn!("camellia_bg: the theme provider went away ({e:?}); reconnecting");
                        break;
                    }
                }
            }
            if tx.is_closed() {
                return;
            }
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
}

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

fn decode_snapshot(snapshot: fsettings::ConfigSnapshot) -> Result<String, Error> {
    let buffer = snapshot.config.context("snapshot carries no document")?;
    anyhow::ensure!(
        buffer.size <= MAX_CONFIG_BYTES,
        "config of {} bytes exceeds {MAX_CONFIG_BYTES} limit",
        buffer.size
    );
    let len = usize::try_from(buffer.size).context("config size out of range")?;
    let mut bytes = vec![0u8; len];
    buffer.vmo.read(&mut bytes, 0).context("read config vmo")?;
    String::from_utf8(bytes).context("config is not UTF-8")
}
