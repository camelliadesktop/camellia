// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Camellia W3: iced_wgpu on Fuchsia (//src/camellia/documentation/
// w0_w3a_wgpu_backend.md §4.2). Fuchsia has no wgpu `Surface`: windows are
// Flatland views, and their images are sysmem collections shared with the
// compositor. As softbuffer_cosmic's Fuchsia backend does for the CPU path,
// this module holds no FIDL: the embedder (Camellia's winit_fuchsia_runtime)
// installs the process's device with `set_context` and registers one
// `FrameSource` per view, keyed by the view's `ViewRef` koid, which is all a
// `FuchsiaWindowHandle` carries.

use crate::core::{Color, Size};
use crate::graphics::compositor;
use crate::graphics::error;
use crate::graphics::{self, Shell, Viewport};
use crate::settings::Settings;
use crate::{Engine, Renderer};

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// The process's wgpu device, opened by the embedder with the platform's
/// extensions. One per process, installed before the first window.
#[derive(Clone, Debug)]
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The format of every image a `FrameSource` hands out.
    pub format: wgpu::TextureFormat,
}

/// An image to render one frame into.
pub struct AcquiredFrame {
    /// The embedder's index for the image.
    pub index: usize,
    pub view: wgpu::TextureView,
    /// Buffer age (EGL semantics; 0 = undefined contents).
    pub age: u8,
    /// W4: the image's size in physical pixels, at least the render's: the
    /// embedder may hand out a larger image (an envelope) and crop it.
    pub width: u32,
    pub height: u32,
}

/// Why no frame was acquired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquireError {
    /// The images are not the window's size: iced reconfigures and redraws.
    Outdated,
    /// No image now. The embedder has noted the dropped render and will ask
    /// for another; iced treats the frame as done.
    Skipped,
}

/// One view's images, implemented by the embedder.
pub trait FrameSource: Send + Sync {
    /// Reserves an image for a render of `width` x `height` physical pixels;
    /// it may be larger (W4: the content is drawn at its top left).
    fn acquire(&self, width: u32, height: u32) -> Result<AcquiredFrame, AcquireError>;
    /// The render into `frame` was submitted: hand it to the compositor.
    fn present(&self, frame: AcquiredFrame);
}

fn context_slot() -> &'static Mutex<Option<GpuContext>> {
    static C: OnceLock<Mutex<Option<GpuContext>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

fn registry() -> &'static Mutex<HashMap<u64, Arc<dyn FrameSource>>> {
    static R: OnceLock<Mutex<HashMap<u64, Arc<dyn FrameSource>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Installs the process's device. Without one, `Compositor::request` fails
/// with `GraphicsAdapterNotFound`, which is what makes iced_renderer's
/// fallback compositor use tiny-skia in a `cpu+gpu` build.
pub fn set_context(context: GpuContext) {
    *context_slot().lock().unwrap() = Some(context);
}

/// The installed device, if any.
pub fn context() -> Option<GpuContext> {
    context_slot().lock().unwrap().clone()
}

/// Registers the images of the view whose `ViewRef` koid is `koid`.
pub fn register_view(koid: u64, source: Arc<dyn FrameSource>) {
    let _ = registry().lock().unwrap().insert(koid, source);
}

/// Forgets a view. Idempotent.
pub fn unregister_view(koid: u64) {
    let _ = registry().lock().unwrap().remove(&koid);
}

fn lookup(koid: u64) -> Option<Arc<dyn FrameSource>> {
    registry().lock().unwrap().get(&koid).cloned()
}

/// A window's surface: its view's frame source and the size iced configured.
pub struct Surface {
    koid: u64,
    source: Option<Arc<dyn FrameSource>>,
    width: u32,
    height: u32,
}

impl std::fmt::Debug for Surface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Surface")
            .field("koid", &self.koid)
            .field("registered", &self.source.is_some())
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// A window graphics backend for iced on Fuchsia, over the embedder's device.
pub struct Compositor {
    context: GpuContext,
    engine: Engine,
    settings: Settings,
}

/// A compositor error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The embedder installed no device (no Vulkan, or a `cpu` choice).
    #[error("no GPU context installed")]
    NoContext,
}

impl From<Error> for graphics::Error {
    fn from(error: Error) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

impl Compositor {
    /// Builds a compositor over the installed [`GpuContext`].
    pub async fn request(settings: Settings, shell: Shell) -> Result<Self, Error> {
        let context = context().ok_or(Error::NoContext)?;
        let engine = Engine::new(
            &context.adapter,
            context.device.clone(),
            context.queue.clone(),
            context.format,
            settings.antialiasing,
            shell,
        );
        log::info!(
            "iced_wgpu (Fuchsia): {} ({:?}), format {:?}",
            context.adapter.get_info().name,
            context.adapter.get_info().device_type,
            context.format
        );
        Ok(Compositor { context, engine, settings })
    }
}

fn view_koid<W: compositor::Window>(window: &W) -> Option<u64> {
    match window.window_handle().ok()?.as_raw() {
        wgpu::rwh::RawWindowHandle::Fuchsia(handle) => Some(handle.view_ref_koid),
        _ => None,
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        _compatible_window: impl compositor::Window + Clone,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu") => Ok(Compositor::request(Settings::from(settings), shell).await?),
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch { preferred_backend: backend.to_owned() },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(self.engine.clone(), self.settings.default_font, self.settings.default_text_size)
    }

    fn create_surface<W: compositor::Window>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let koid = view_koid(&window).unwrap_or(0);
        let source = lookup(koid);
        if source.is_none() {
            // The embedder registers before iced creates the window; a miss is
            // a bug there, and presents of this surface do nothing but log.
            log::error!("iced_wgpu (Fuchsia): no frame source for view koid {koid}");
        }
        Surface { koid, source, width, height }
    }

    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32) {
        surface.width = width;
        surface.height = height;
        // A view re-registered (its swapchain rebuilt by the embedder) is
        // picked up here, at the reconfigure an Outdated present asks for.
        if let Some(source) = lookup(surface.koid) {
            surface.source = Some(source);
        }
    }

    fn information(&self) -> compositor::Information {
        let information = self.context.adapter.get_info();
        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let Some(source) = surface.source.clone() else {
            return Err(compositor::SurfaceError::Lost);
        };
        let frame = match source.acquire(viewport.physical_width(), viewport.physical_height()) {
            Ok(frame) => frame,
            Err(AcquireError::Outdated) => return Err(compositor::SurfaceError::Outdated),
            Err(AcquireError::Skipped) => return Ok(()),
        };
        // W4: iced projects onto the whole target, so a larger image is drawn
        // with a viewport of its own size (and the window's scale): the
        // window's content lands 1:1 at the top left, and the embedder crops.
        let image = Size::new(frame.width, frame.height);
        let envelope;
        let target = if image == viewport.physical_size() {
            viewport
        } else {
            envelope = Viewport::with_physical_size(image, viewport.scale_factor());
            &envelope
        };
        let _submission =
            renderer.present(Some(background_color), self.context.format, &frame.view, target);
        on_pre_present();
        source.present(frame);
        Ok(())
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        renderer.screenshot(viewport, background_color)
    }
}
