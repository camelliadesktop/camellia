use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    layer_stack: VecDeque<Vec<Layer>>,
    background_color: Color,
    max_age: u8,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            layer_stack: VecDeque::new(),
            background_color: Color::TRANSPARENT,
            max_age: 0,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.layer_stack.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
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
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    let last_layers = {
        let age = buffer.age();

        surface.max_age = surface.max_age.max(age);
        surface.layer_stack.truncate(surface.max_age as usize);

        if age > 0 {
            surface.layer_stack.get(age as usize - 1)
        } else {
            None
        }
    };

    let damage = last_layers
        .and_then(|last_layers| {
            (surface.background_color == background_color).then(|| {
                damage::diff(
                    last_layers,
                    renderer.layers(),
                    |layer| vec![layer.bounds],
                    Layer::damage,
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    // Camellia B17: the damage this frame actually repainted, in *physical*
    // pixels, forwarded to the backend below. Upstream drops it on the floor
    // (`buffer.present()`), which is fine for backends that re-upload the whole
    // surface anyway; the Fuchsia backend uses it to bound its copy into the
    // sysmem VMO. Physical, not logical, because `Renderer::draw` scales each
    // rect by `viewport.scale_factor()` itself -- and on Camellia that factor is
    // routinely not 1.0 (desktop UI scaling).
    let mut presented_damage: Vec<softbuffer::Rect> = Vec::new();

    if damage.is_empty() {
        if let Some(last_layers) = last_layers {
            surface.layer_stack.push_front(last_layers.clone());
        }
    } else {
        surface.layer_stack.push_front(renderer.layers().to_vec());
        surface.background_color = background_color;

        let damage = damage::group(
            damage,
            Rectangle::with_size(viewport.logical_size()),
        );

        presented_damage = to_physical_damage(&damage, viewport);

        // Camellia B10.1: the buffer's rows may be wider than the window.
        //
        // A `PixmapMut` carries no stride and treats its data as tightly packed
        // at `width`, so the pixmap width must be the buffer's *row* width, not
        // the viewport's. On Camellia's Fuchsia backend the row width is the
        // sysmem VMO stride in pixels, which lets every window render straight
        // into the VMO instead of through a staging copy; the extra columns sit
        // in the image's stride padding and are never sampled.
        //
        // Read back from the slice length rather than through a new softbuffer
        // API, which keeps this backend-agnostic: with no padding it is exactly
        // `physical_size.width`, so every other backend is unaffected.
        //
        // Getting it wrong is silent -- `from_bytes` rejects a slice that is too
        // short and accepts one that is too long, so a mismatch shears the image
        // rather than erroring.
        let row_width = if physical_size.height > 0 {
            (buffer.len() / physical_size.height as usize) as u32
        } else {
            physical_size.width
        };
        let row_width = row_width.max(physical_size.width);

        // The clip mask has to match the pixmap: tiny-skia silently declines to
        // clip when the two differ in size ("Pixmap and Mask are expected to
        // have the same size"), which would leak paint outside layer bounds.
        // `configure_surface` sized it to the viewport, so correct it here.
        // The allocation happens whenever the pixmap's size changes: rarely
        // at rest, but on every frame of a live resize (B11), where the height
        // changes each frame. A mask must match its pixmap exactly, so the
        // allocation cannot be kept across sizes; it costs one byte per pixel.
        if surface.clip_mask.width() != row_width
            || surface.clip_mask.height() != physical_size.height
        {
            surface.clip_mask =
                tiny_skia::Mask::new(row_width, physical_size.height)
                    .expect("Create clip mask");
        }

        // Camellia S3.4: a buffer shorter than the viewport is a surface
        // configured for another size (seen on Fuchsia as a 1280x640 buffer
        // under a 1280x800 viewport, in the system file chooser's windows).
        // That is `Outdated`, which the caller answers by reconfiguring the
        // surface at the window's size and redrawing -- one frame skipped,
        // where `expect` ended the process and every window in it.
        let Some(mut pixels) = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut buffer),
            row_width,
            physical_size.height,
        ) else {
            log::warn!(
                "tiny-skia: a {} px buffer under a {}x{} viewport; reconfiguring",
                buffer.len(),
                physical_size.width,
                physical_size.height
            );
            return Err(compositor::SurfaceError::Outdated);
        };

        renderer.draw(
            &mut pixels,
            &mut surface.clip_mask,
            viewport,
            &damage,
            background_color,
        );
    }

    on_pre_present();
    buffer
        .present_with_damage(&presented_damage)
        .map_err(|_| compositor::SurfaceError::Lost)
}

/// Convert logical damage rectangles to physical `softbuffer::Rect`s
/// (Camellia B17).
///
/// Snapped **outward** -- floor the origin, ceil the far edge -- so the region
/// reported is always a superset of the region `Renderer::draw` rasterized;
/// a rect that under-covers the raster would leave stale pixels behind in a
/// backend that trusts it. Rects are clamped to the surface and empty ones are
/// dropped, since `softbuffer::Rect` cannot express a zero extent.
fn to_physical_damage(
    damage: &[Rectangle],
    viewport: &Viewport,
) -> Vec<softbuffer::Rect> {
    let scale = viewport.scale_factor() as f32;
    let size = viewport.physical_size();

    damage
        .iter()
        .filter_map(|region| {
            let region = *region * scale;

            let x = region.x.floor().max(0.0) as u32;
            let y = region.y.floor().max(0.0) as u32;
            let right =
                ((region.x + region.width).ceil().max(0.0) as u32).min(size.width);
            let bottom = ((region.y + region.height).ceil().max(0.0) as u32)
                .min(size.height);

            Some(softbuffer::Rect {
                x,
                y,
                width: NonZeroU32::new(right.checked_sub(x)?)?,
                height: NonZeroU32::new(bottom.checked_sub(y)?)?,
            })
        })
        .collect()
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}
