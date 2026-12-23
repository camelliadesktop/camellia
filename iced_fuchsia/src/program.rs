// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! iced 0.14 runtime adapter.
//!
//! Apps implement [`Program`] — a tiny `update(message)` + `view()` pair —
//! and call [`run_program`] from a `#[fuchsia::main]` entry point. This
//! module owns:
//!
//! * Construction of `iced_tiny_skia::Renderer` and the per-frame
//!   `iced_runtime::UserInterface`.
//! * Translation of Fuchsia input (`InputMessage`) to `iced_core::Event`
//!   via [`crate::iced_input`].
//! * Driving `ui.update` to apply input, then dispatching emitted messages
//!   into `program.update`.
//! * Calling `ui.draw` and `renderer.draw` straight into a sysmem buffer, then
//!   presenting that buffer (B32: no intermediate pixmap, no copy).
//!
//! It deliberately bypasses `iced_tiny_skia::window::Compositor` (which
//! wraps softbuffer). Our softbuffer Fuchsia backend (see
//! `//third_party/rust_crates/forks/softbuffer/`) remains available for
//! callers that *do* want to go through softbuffer; this adapter takes
//! the shorter path of rendering with iced_tiny_skia's `Renderer` directly
//! into the VMO, at the row width sysmem allocated.

use crate::compositor::FuchsiaCompositor;
use crate::error::{Error, Result};
use crate::event_loop::{
    Message, forward_input, host_view_provider, spawn_flatland_event_pump, spawn_layout_pump,
};
use crate::iced_input::{IcedInputState, to_iced_events};
use crate::input::{spawn_focus_pump, spawn_keyboard_listener, spawn_mouse_pump, spawn_touch_pump};
use crate::surface::FuchsiaSurface;
use crate::window::FuchsiaWindow;

use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedSender};

use iced_core::clipboard::Null as NullClipboard;
use iced_core::renderer::Style as RendererStyle;
use iced_core::theme::Base;
use iced_core::{Color, Element, Pixels, Size, Theme};
use iced_graphics::Viewport;
use iced_runtime::UserInterface;
use iced_runtime::user_interface::Cache;
use iced_tiny_skia::Renderer;

/// The application interface implemented by an iced-driven Fuchsia view.
///
/// Mirrors the shape of `iced::Application` but stripped of subscription /
/// async-task machinery (those land in a later phase). For now, every
/// message produced by widget interaction is dispatched synchronously
/// through `update`.
pub trait Program {
    /// The message type emitted by widgets and consumed by `update`.
    type Message: 'static + std::fmt::Debug + Send;

    /// Apply a message to the program state.
    fn update(&mut self, message: Self::Message);

    /// Build the current widget tree.
    fn view(&self) -> Element<'_, Self::Message, Theme, Renderer>;

    /// Theme used to render the view. Defaults to `Theme::default(Mode::Dark)`.
    fn theme(&self) -> Theme {
        Theme::default(iced_core::theme::Mode::Dark)
    }

    /// Background color used to clear the framebuffer each frame.
    fn background_color(&self) -> Color {
        Color::from_rgb(0.05, 0.05, 0.07)
    }

    /// Default font. Defaults to the bundled Fira Sans (loaded via the
    /// `fira-sans` feature on `iced_graphics`); override if your app
    /// loads its own font with `iced_graphics::text::font_system()
    /// .write().unwrap().load_font(bytes)`.
    fn default_font(&self) -> iced_core::Font {
        iced_core::Font::with_name("Fira Sans")
    }

    /// Default text size in logical pixels.
    fn default_text_size(&self) -> Pixels {
        Pixels(16.0)
    }

    /// Hook to convert raw iced events into messages — runs *before* the
    /// widget tree sees the event. Use this for global keyboard shortcuts,
    /// hot-keys, or any input you want to handle without binding a widget
    /// to it. Default: no events are intercepted.
    ///
    /// Returning `Some(message)` does **not** stop the event from also
    /// being delivered to widgets; both paths fire. Use `iced_core`'s own
    /// `Shell::capture_event` from a widget if you need exclusive handling.
    fn on_event(&self, _event: &iced_core::Event) -> Option<Self::Message> {
        None
    }
}

/// G1 — ask the window manager what scale to draw at.
///
/// Falls back to 1.0 on any failure, which is what a view running without a
/// Camellia window manager should see. Asking is also the declaration that
/// this runtime scales its own content, so the window manager leaves it alone.
async fn fetch_ui_scale(view_ref: &fidl_fuchsia_ui_views::ViewRef) -> f32 {
    use fuchsia_component::client::connect_to_protocol;
    let proxy = match connect_to_protocol::<fidl_camellia_window::WindowSelfMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("G1: failed to connect to WindowSelf for WatchScale: {e:?}; using 1.0");
            return 1.0;
        }
    };
    // SEC2: the window by its own `ViewRef`.
    let view_ref = match fuchsia_scenic::duplicate_view_ref(view_ref) {
        Ok(view_ref) => view_ref,
        Err(e) => {
            log::warn!("G1: cannot duplicate the window's ViewRef ({e:?}); using 1.0");
            return 1.0;
        }
    };
    match proxy.watch_scale(view_ref).await {
        Ok(scale) if scale.is_finite() && scale > 0.0 => {
            log::info!("G1: UI scale {scale}");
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

/// Run an iced [`Program`] hosted in a Fuchsia view. Must be `.await`-ed
/// from inside the Fuchsia executor created by `#[fuchsia::main]`.
pub async fn run_program<P: Program + 'static>(debug_name: &str, mut program: P) -> Result<()> {
    let debug_name = debug_name.to_string();
    // N1: also what keeps the locale constructor in the link.
    log::info!("locale: {:?}", camellia_posix_locale::outcome());
    let (tx, mut rx) = mpsc::unbounded::<Message>();
    host_view_provider(tx.clone())?;

    // 0. System fonts (ROADMAP_WM K2). Must land before the first
    //    `UserInterface` is built, since cosmic-text caches font matches and a
    //    frame drawn without the CJK/emoji faces would flash tofu. Doing it
    //    here overlaps the provider round-trips with the session's
    //    view-creation latency, so it costs close to nothing in wall-clock;
    //    ViewProvider is already hosted above, and its messages queue on the
    //    unbounded channel while this awaits.
    crate::fonts::load_system_fonts().await;

    // 1. Wait for the CreateView2 bootstrap.
    let create_args = loop {
        match rx.next().await {
            Some(Message::CreateView(args)) => break args,
            Some(other) => log::debug!("pre-bootstrap message dropped: {other:?}"),
            None => return Err(Error::SurfaceCreationFailed("mpsc closed".into())),
        }
    };

    // 2. Connect to Flatland and create the view.
    let window = FuchsiaWindow::new(create_args, &debug_name).await?;
    crate::compositor::log_flatland_koid(&window.flatland);

    // G1: the desktop's UI scale, before the first `UserInterface` is built.
    // Asking also declares this runtime scale-aware, so the window manager
    // does not Flatland-scale our content on top of the scaling we do here.
    let ui_scale = fetch_ui_scale(&window.view_ref).await;

    // 3. Pump Flatland events + parent-viewport layout + input.
    spawn_flatland_event_pump(window.flatland.take_event_stream(), tx.clone());
    spawn_layout_pump(window.parent_viewport_watcher.clone(), tx.clone());
    spawn_mouse_pump(window.mouse_source.clone(), forward_input(tx.clone()));
    spawn_touch_pump(window.touch_source.clone(), forward_input(tx.clone()));
    let focus_view_ref = fuchsia_scenic::duplicate_view_ref(&window.view_ref)
        .map_err(|e| Error::SurfaceCreationFailed(format!("duplicate view_ref for focus: {e}")))?;
    spawn_focus_pump(focus_view_ref, forward_input(tx.clone()));
    let kb_view_ref = fuchsia_scenic::duplicate_view_ref(&window.view_ref).map_err(|e| {
        Error::SurfaceCreationFailed(format!("duplicate view_ref for keyboard: {e}"))
    })?;
    spawn_keyboard_listener(kb_view_ref, forward_input(tx.clone()))?;

    // 4. Allocate initial surface.
    let mut surface =
        FuchsiaSurface::new(&window.flatland, &window.allocator, window.width, window.height, 100)
            .await?;
    let mut compositor = FuchsiaCompositor::new(surface.render_width, surface.height)?;
    let mut next_content_id_base: u64 = 200;

    // 5. Buffer-release notification channel.
    let (release_tx, mut release_rx) = mpsc::unbounded::<u64>();

    // 6. iced renderer + cache.
    let mut renderer = Renderer::new(program.default_font(), program.default_text_size());
    let mut cache = Cache::new();
    let mut clipboard = NullClipboard;
    let mut input_state = IcedInputState::with_scale(ui_scale);

    // G1: the viewport is physical, the interface is logical, and the scale is
    // the one conversion between them -- exactly iced's own model, which is
    // why an application needs no change to scale.
    let mut logical_size =
        Size::new(window.width as f32 / ui_scale, window.height as f32 / ui_scale);
    let mut viewport = Viewport::with_physical_size(
        iced_core::Size::new(window.width, window.height),
        ui_scale as f64,
    );

    let mut pending_events: Vec<iced_core::Event> = Vec::new();
    let mut needs_render = true;

    loop {
        futures::select! {
            msg = rx.next() => {
                let msg = match msg {
                    Some(m) => m,
                    None => break,
                };
                match msg {
                    Message::CreateView(_) => {
                        log::warn!("Second CreateView2 ignored — single view only");
                    }
                    Message::OnNextFrameBegin(values) => {
                        compositor.on_next_frame_begin(&values);
                    }
                    Message::OnFramePresented => {}
                    Message::OnError(e) => log::error!("Flatland error: {e:?}"),
                    Message::Resize { width, height } => {
                        if width != surface.width || height != surface.height {
                            log::info!("resize to {width}x{height}");
                            let fresh = FuchsiaSurface::new(
                                &window.flatland, &window.allocator,
                                width, height, next_content_id_base,
                            ).await?;
                            next_content_id_base = next_content_id_base.wrapping_add(16);
                            // B32: hand the old generation's images back. The
                            // present that follows sets the new content, and
                            // Flatland collects a released image once nothing
                            // shows it.
                            std::mem::replace(&mut surface, fresh)
                                .release_images(&window.flatland);
                            compositor.resize(surface.render_width, surface.height)?;
                            logical_size =
                                Size::new(width as f32 / ui_scale, height as f32 / ui_scale);
                            viewport = Viewport::with_physical_size(
                                iced_core::Size::new(width, height),
                                ui_scale as f64,
                            );
                            // No `Cache::new()`: `UserInterface::build`
                            // relayouts by itself when the bounds differ.
                            needs_render = true;
                        }
                    }
                    Message::Input(event) => {
                        let mut events = to_iced_events(&event, &mut input_state);
                        pending_events.append(&mut events);
                        needs_render = true;
                    }
                    Message::BufferReleased { content_id } => {
                        // A frame owed while the pool was full is rendered
                        // below, now that there is somewhere to put it.
                        surface.release_by_content_id(content_id);
                    }
                    Message::RequestRedraw => {
                        needs_render = true;
                    }
                }
            }
            released = release_rx.next() => {
                if let Some(content_id) = released {
                    let _ = tx.unbounded_send(Message::BufferReleased { content_id });
                }
            }
        }

        // B32: render only a frame that can be shown -- something owed, a
        // present credit and a free buffer -- and forget the request only once
        // it has been presented. A credit grant or a buffer release is an
        // ordinary wake-up, so an owed frame is retried as soon as it can be.
        // Before B32 the frame was rendered, found no buffer, was dropped, and
        // `needs_render` was cleared anyway.
        if crate::compositor::should_render(
            needs_render || !pending_events.is_empty(),
            compositor.present_credits,
            surface.has_free_buffer(),
        ) {
            render_one_frame(
                &mut program,
                &mut renderer,
                &mut cache,
                &mut clipboard,
                &mut input_state,
                &mut pending_events,
                &mut compositor,
                &mut surface,
                &window,
                &viewport,
                logical_size,
                release_tx.clone(),
            )?;
            needs_render = false;
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_one_frame<P: Program>(
    program: &mut P,
    renderer: &mut Renderer,
    cache: &mut Cache,
    clipboard: &mut NullClipboard,
    input_state: &mut IcedInputState,
    pending_events: &mut Vec<iced_core::Event>,
    compositor: &mut FuchsiaCompositor,
    surface: &mut FuchsiaSurface,
    window: &FuchsiaWindow,
    viewport: &Viewport,
    logical_size: Size,
    release_tx: UnboundedSender<u64>,
) -> Result<()> {
    let events = std::mem::take(pending_events);
    let cursor = input_state.iced_cursor();

    // 1. Run the program's `on_event` hook for each event. This is how
    //    apps observe input that doesn't bind to a widget (e.g. global
    //    keyboard shortcuts) without needing iced subscriptions.
    let mut pre_messages: Vec<P::Message> = Vec::new();
    for ev in &events {
        if let Some(m) = program.on_event(ev) {
            pre_messages.push(m);
        }
    }
    for m in pre_messages {
        program.update(m);
    }

    // 2. Build the UI tree from the (possibly updated) program state and feed
    //    it the events.
    let mut ui =
        UserInterface::build(program.view(), logical_size, std::mem::take(cache), renderer);
    let mut messages: Vec<P::Message> = Vec::new();
    let _ = ui.update(&events, cursor, renderer, clipboard, &mut messages);

    // 3. Only if the update produced messages does the program change, and
    //    only then is the tree rebuilt (B32: it used to be built twice every
    //    frame, for a redraw that changed nothing as much as for one that did).
    if !messages.is_empty() {
        let next_cache = ui.into_cache();
        for m in messages {
            program.update(m);
        }
        ui = UserInterface::build(program.view(), logical_size, next_cache, renderer);
    }

    let theme = program.theme();
    let style = RendererStyle {
        text_color: theme.base().text_color,
        icon_color: theme.base().text_color,
        scale_factor: viewport.scale_factor(),
    };
    let _interaction = ui.draw(renderer, &theme, &style, cursor);
    *cache = ui.into_cache();

    // 4. Rasterise straight into a free sysmem buffer (B32), at the row width
    //    sysmem allocated: a tiny-skia pixmap has no stride, so it must be as
    //    wide as the VMO's rows, and the extra columns sit in the padding the
    //    image never samples. The caller checked a buffer is free.
    let idx = surface
        .acquire_next()
        .ok_or_else(|| Error::SurfaceCreationFailed("no free buffer".into()))?;
    let (render_width, height) = (surface.render_width, surface.height);
    let damage = vec![iced_core::Rectangle::with_size(viewport.logical_size())];
    let bg = program.background_color();
    {
        let bytes = surface.pixels_mut(idx);
        let mut pixmap = tiny_skia::PixmapMut::from_bytes(bytes, render_width, height)
            .ok_or_else(|| Error::SurfaceCreationFailed("PixmapMut over the VMO".into()))?;
        renderer.draw(&mut pixmap, &mut compositor.clip_mask, viewport, &damage, bg);
    }
    // B14: make the CPU's writes visible to the device before Scenic samples
    // them (a no-op on x64).
    surface.clean_after_render(idx);

    // 5. Show it.
    compositor.present(window, surface, idx, release_tx)
}
