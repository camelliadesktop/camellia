// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use std::iter;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use dpi::{PhysicalInsets, PhysicalPosition, PhysicalSize, Position, Size};
use winit_core::cursor::{Cursor, CursorIcon};
use winit_core::error::{NotSupportedError, RequestError};
use winit_core::monitor::{Fullscreen, MonitorHandle as CoreMonitorHandle};
use winit_core::window::{self, Window as CoreWindow, WindowId};

use crate::WindowState;
use crate::event_loop::ActiveEventLoop;

/// A Fuchsia Flatland window. There is exactly one per Camellia app view; it
/// carries the view's `ViewRef` koid as its raw-window-handle so the
/// softbuffer Fuchsia backend can look up the matching present callback.
pub struct Window {
    koid: u64,
    state: Arc<WindowState>,
    request_redraw: Arc<dyn Fn(WindowId) + Send + Sync>,
    set_title: Arc<dyn Fn(WindowId, &str) + Send + Sync>,
    start_move: Arc<dyn Fn(WindowId) + Send + Sync>,
    start_resize: Arc<dyn Fn(WindowId, window::ResizeDirection) + Send + Sync>,
    set_minimized: Arc<dyn Fn(WindowId, bool) + Send + Sync>,
    set_maximized: Arc<dyn Fn(WindowId, bool) + Send + Sync>,
    close_window: Arc<dyn Fn(WindowId) + Send + Sync>,
    request_size: Arc<dyn Fn(WindowId, dpi::LogicalSize<f32>) + Send + Sync>,
    set_cursor_icon: Arc<dyn Fn(WindowId, CursorIcon) + Send + Sync>,
    set_cursor_visible: Arc<dyn Fn(WindowId, bool) + Send + Sync>,
    /// Camellia C9: what the application asked for in
    /// `WindowAttributes::decorations`. Decorations are server-side here so
    /// the flag changes nothing on screen by itself, but it is the one signal
    /// that separates a toplevel (which libcosmic must round as the
    /// compositor cannot) from a popup, which paints its whole surface.
    decorated: bool,
}

/// Camellia A8 phase 2a: a closed window must actually go away.
///
/// Before this there was no `Drop` at all and `unregister_window` had no
/// caller, so `iced::window::close(id)` removed the window from iced's manager
/// and left the Flatland session, the view, the sysmem collection and the
/// runtime's per-window state alive -- the window manager kept showing a frozen
/// window. It never mattered because closing the only window calls
/// `iced::exit()` and process teardown collected the channels; multi-window
/// makes it reachable immediately.
///
/// This tells the runtime, which drops the window's `WindowRuntime`. That drops
/// its `fasync::Scope` (cancelling its pumps and release-fence watchers) and
/// its Flatland proxy, closing the session -- at which point the window manager
/// sees the view channel close and runs A5's existing `ClientDied` path, so no
/// window-manager code is involved.
impl Drop for Window {
    fn drop(&mut self) {
        (self.close_window)(self.id());
        crate::unregister_window(self.koid);
    }
}

impl std::fmt::Debug for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Window").field("koid", &self.koid).finish_non_exhaustive()
    }
}

impl Window {
    pub(crate) fn new(
        _el: &ActiveEventLoop,
        attrs: window::WindowAttributes,
    ) -> Result<Self, RequestError> {
        // The bootstrap window's view is already registered, so claim it.
        // Anything after that is the application asking for a *new* toplevel
        // (Camellia A8): go and get one, then claim it by the same path -- the
        // claim is deliberately unchanged, which is what keeps the first
        // window's behaviour identical to before multi-window existed.
        let claimed = match crate::claim_window() {
            Some(c) => Some(c),
            None => match crate::spawner() {
                Some(spawner) => {
                    let koid = (spawner.spawn_toplevel)(&attrs).map_err(|e| {
                        os_error!(format!("could not spawn a Fuchsia toplevel: {e}"))
                    })?;
                    let claimed = crate::claim_window();
                    if claimed.is_none() {
                        return Err(os_error!(format!(
                            "the runtime reported toplevel koid {koid} but registered no view"
                        ))
                        .into());
                    }
                    claimed
                }
                None => None,
            },
        };
        let (koid, callbacks, state) = claimed.ok_or_else(|| {
            os_error!(
                "no Fuchsia view registered; the runtime must call \
                 winit_fuchsia::register_window before the event loop runs"
                    .to_string()
            )
        })?;

        // Camellia G1a: a requested size is in the application's **logical**
        // units, and the window's size is **physical** -- the desktop scale
        // between them. This used to convert with a scale of 1.0, which stored
        // the logical number as the physical size: every first frame was laid
        // out `1/scale` too small, and the runtime then reported that same
        // number as the preferred geometry, which the window manager (rightly)
        // read as logical and scaled up -- two errors cancelling into a
        // correct final size, with a wrong first frame in between and every
        // popup forced to ask in device pixels to dodge it.
        let scale = *state.scale.lock().unwrap();
        let (size, logical) = if let Some(size) = attrs.surface_size {
            let physical = size.to_physical::<u32>(scale);
            *state.size.lock().unwrap() = physical;
            (physical, size.to_logical::<u32>(scale))
        } else {
            let physical = *state.size.lock().unwrap();
            (physical, physical.to_logical::<u32>(scale))
        };
        *state.title.lock().unwrap() = attrs.title.clone();

        let window = Self {
            koid,
            state,
            request_redraw: callbacks.request_redraw,
            set_title: callbacks.set_title,
            start_move: callbacks.start_move,
            start_resize: callbacks.start_resize,
            set_minimized: callbacks.set_minimized,
            set_maximized: callbacks.set_maximized,
            close_window: callbacks.close_window,
            request_size: callbacks.request_size,
            set_cursor_icon: callbacks.set_cursor_icon,
            set_cursor_visible: callbacks.set_cursor_visible,
            decorated: attrs.decorations,
        };
        // The preferred geometry the runtime registers is the *logical*
        // request: the window manager applies the desktop scale once, on its
        // side (G1's rule -- a client asks in its own units).
        let _ = size;
        (callbacks.on_window_created)(window.id(), logical);
        // Publish a title the app set through the window attributes. A title
        // set later goes through `set_title` -- which is what iced does, from
        // `synchronize`.
        if !attrs.title.is_empty() {
            (window.set_title)(window.id(), &attrs.title);
        }
        Ok(window)
    }
}

impl CoreWindow for Window {
    fn id(&self) -> WindowId {
        WindowId::from_raw(self.koid as usize)
    }

    fn ime_capabilities(&self) -> Option<window::ImeCapabilities> {
        None
    }

    #[inline]
    fn primary_monitor(&self) -> Option<CoreMonitorHandle> {
        None
    }

    #[inline]
    fn available_monitors(&self) -> Box<dyn Iterator<Item = CoreMonitorHandle>> {
        Box::new(iter::empty())
    }

    #[inline]
    fn current_monitor(&self) -> Option<CoreMonitorHandle> {
        None
    }

    #[inline]
    fn scale_factor(&self) -> f64 {
        // Camellia G1: the desktop's UI scale, fetched once at runtime
        // bootstrap. iced multiplies this into its viewport itself, so a
        // libcosmic application scales with no change of its own.
        *self.state.scale.lock().unwrap()
    }

    #[inline]
    fn request_redraw(&self) {
        (self.request_redraw)(self.id());
    }

    #[inline]
    fn pre_present_notify(&self) {}

    #[inline]
    fn reset_dead_keys(&self) {}

    #[inline]
    fn surface_position(&self) -> PhysicalPosition<i32> {
        (0, 0).into()
    }

    #[inline]
    fn outer_position(&self) -> Result<PhysicalPosition<i32>, RequestError> {
        Ok((0, 0).into())
    }

    #[inline]
    fn set_outer_position(&self, _position: Position) {}

    #[inline]
    fn surface_size(&self) -> PhysicalSize<u32> {
        *self.state.size.lock().unwrap()
    }

    #[inline]
    fn request_surface_size(&self, size: Size) -> Option<PhysicalSize<u32>> {
        // The compositor owns sizing: the request is forwarded (a popup's
        // becomes `Popup.Reposition`) and applied asynchronously -- the
        // window manager's resize comes back as a `SurfaceResized`, which is
        // what updates `surface_size`. Nothing is recorded here: a size the
        // window manager has not granted must not be reported as the
        // window's, or the next request would compare equal to it and never
        // be sent.
        let logical = size.to_logical::<f32>(self.scale_factor());
        (self.request_size)(self.id(), logical);
        None
    }

    #[inline]
    fn outer_size(&self) -> PhysicalSize<u32> {
        self.surface_size()
    }

    fn safe_area(&self) -> PhysicalInsets<u32> {
        PhysicalInsets::new(0, 0, 0, 0)
    }

    #[inline]
    fn set_min_surface_size(&self, _: Option<Size>) {}

    #[inline]
    fn set_max_surface_size(&self, _: Option<Size>) {}

    #[inline]
    fn title(&self) -> String {
        self.state.title.lock().unwrap().clone()
    }

    #[inline]
    fn set_title(&self, title: &str) {
        *self.state.title.lock().unwrap() = title.to_string();
        // Camellia draws window chrome server-side, so a title is only visible
        // once the window manager has it (C1b).
        (self.set_title)(self.id(), title);
    }

    #[inline]
    fn set_transparent(&self, _transparent: bool) {}

    #[inline]
    fn set_blur(&self, _blur: bool) {}

    #[inline]
    fn set_visible(&self, _visible: bool) {}

    #[inline]
    fn is_visible(&self) -> Option<bool> {
        Some(true)
    }

    #[inline]
    fn surface_resize_increments(&self) -> Option<PhysicalSize<u32>> {
        None
    }

    #[inline]
    fn set_surface_resize_increments(&self, _increments: Option<Size>) {}

    #[inline]
    fn set_resizable(&self, _resizeable: bool) {}

    #[inline]
    fn is_resizable(&self) -> bool {
        true
    }

    #[inline]
    /// Camellia C6c. The window manager owns window state, so this is a
    /// request; the result comes back through `inject_window_state` and is what
    /// `is_minimized`/`is_maximized` report.
    fn set_minimized(&self, minimized: bool) {
        (self.set_minimized)(self.id(), minimized);
    }

    #[inline]
    fn is_minimized(&self) -> Option<bool> {
        Some(self.state.minimized.load(Ordering::Relaxed))
    }

    #[inline]
    fn set_maximized(&self, maximized: bool) {
        (self.set_maximized)(self.id(), maximized);
    }

    /// True for any state that is not the window's natural size -- maximized,
    /// snapped or fullscreen. iced turns this into "toggle maximize" as
    /// `set_maximized(!is_maximized())`, so reporting a constant `false` (as
    /// this did before C6c) makes the headerbar's maximize button one-way.
    #[inline]
    fn is_maximized(&self) -> bool {
        self.state.maximized.load(Ordering::Relaxed)
    }

    fn set_fullscreen(&self, _fullscreen: Option<Fullscreen>) {}

    /// Camellia C9: the window manager's FULLSCREEN state, delivered by
    /// `WatchState`. iced's `window::mode(id)` reads it, and libcosmic squares
    /// a window's corners on it -- and on nothing else.
    fn fullscreen(&self) -> Option<Fullscreen> {
        if self.state.fullscreen.load(Ordering::Relaxed) {
            Some(Fullscreen::Borderless(None))
        } else {
            None
        }
    }

    #[inline]
    fn set_decorations(&self, _decorations: bool) {}

    #[inline]
    fn is_decorated(&self) -> bool {
        self.decorated
    }

    #[inline]
    fn set_window_level(&self, _level: window::WindowLevel) {}

    #[inline]
    fn set_window_icon(&self, _window_icon: Option<winit_core::icon::Icon>) {}

    fn request_ime_update(&self, _: window::ImeRequest) -> Result<(), window::ImeRequestError> {
        Err(window::ImeRequestError::NotSupported)
    }

    #[inline]
    fn focus_window(&self) {}

    #[inline]
    fn request_user_attention(&self, _request_type: Option<window::UserAttentionType>) {}

    /// Camellia G4b. A named shape is forwarded to the window manager, which
    /// draws it from its own theme (Wayland's cursor-shape-v1 model); a
    /// custom image is not supported and keeps the shape the window had.
    #[inline]
    fn set_cursor(&self, cursor: Cursor) {
        if let Cursor::Icon(icon) = cursor {
            (self.set_cursor_icon)(self.id(), icon);
        }
    }

    #[inline]
    fn set_cursor_position(&self, _: Position) -> Result<(), RequestError> {
        Err(NotSupportedError::new("set_cursor_position is not supported").into())
    }

    #[inline]
    fn set_cursor_grab(&self, _mode: window::CursorGrabMode) -> Result<(), RequestError> {
        Err(NotSupportedError::new("set_cursor_grab is not supported").into())
    }

    /// Camellia G4b: hiding is `SetCursor(hidden)`; showing again restores
    /// the icon the application last set.
    #[inline]
    fn set_cursor_visible(&self, visible: bool) {
        (self.set_cursor_visible)(self.id(), visible);
    }

    /// Camellia C6a. The window manager runs the grab; this only asks for it,
    /// and the ask is honoured only while a press the window manager itself
    /// delivered is still held on this window. `Ok` therefore means the
    /// request was sent, not that a drag began -- the protocol is one-way and
    /// advisory by design, and a client has no useful fallback to run.
    #[inline]
    fn drag_window(&self) -> Result<(), RequestError> {
        (self.start_move)(self.id());
        Ok(())
    }

    #[inline]
    fn drag_resize_window(&self, direction: window::ResizeDirection) -> Result<(), RequestError> {
        (self.start_resize)(self.id(), direction);
        Ok(())
    }

    #[inline]
    fn show_window_menu(&self, _position: Position) {}

    #[inline]
    fn set_cursor_hittest(&self, _hittest: bool) -> Result<(), RequestError> {
        Err(NotSupportedError::new("set_cursor_hittest is not supported").into())
    }

    #[inline]
    fn set_enabled_buttons(&self, _buttons: window::WindowButtons) {}

    #[inline]
    fn enabled_buttons(&self) -> window::WindowButtons {
        window::WindowButtons::all()
    }

    #[inline]
    fn theme(&self) -> Option<window::Theme> {
        None
    }

    #[inline]
    fn has_focus(&self) -> bool {
        self.state.focused.load(Ordering::Relaxed)
    }

    #[inline]
    fn set_theme(&self, _theme: Option<window::Theme>) {}

    fn set_content_protected(&self, _protected: bool) {}

    fn rwh_06_window_handle(&self) -> &dyn rwh_06::HasWindowHandle {
        self
    }

    fn rwh_06_display_handle(&self) -> &dyn rwh_06::HasDisplayHandle {
        self
    }
}

impl rwh_06::HasWindowHandle for Window {
    fn window_handle(&self) -> Result<rwh_06::WindowHandle<'_>, rwh_06::HandleError> {
        let raw =
            rwh_06::RawWindowHandle::Fuchsia(rwh_06::FuchsiaWindowHandle::new(self.koid));
        unsafe { Ok(rwh_06::WindowHandle::borrow_raw(raw)) }
    }
}

impl rwh_06::HasDisplayHandle for Window {
    fn display_handle(&self) -> Result<rwh_06::DisplayHandle<'_>, rwh_06::HandleError> {
        let raw = rwh_06::RawDisplayHandle::Fuchsia(rwh_06::FuchsiaDisplayHandle::new());
        unsafe { Ok(rwh_06::DisplayHandle::borrow_raw(raw)) }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlatformSpecificWindowAttributes;
