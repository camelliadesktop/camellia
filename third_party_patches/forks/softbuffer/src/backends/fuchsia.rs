// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Fuchsia backend for softbuffer. Added as part of Camellia's iced 0.14
// support. See //src/camellia/ICED_FUCHSIA_PLAN.md.
//
// Architecture:
//   - The window-side raw handle (`raw_window_handle::FuchsiaWindowHandle`)
//     carries only the `ViewRef` koid of a Flatland view that some other
//     component code has already created via `Flatland.CreateView2`.
//   - softbuffer cannot talk to Flatland directly (it would need a FIDL
//     proxy that raw-window-handle doesn't carry). So this backend
//     instead invokes a per-view `present` callback, registered by the
//     embedder via `register_view`, with the just-rendered pixel buffer.
//   - The embedder is responsible for copying the pixels into a sysmem
//     VMO and calling `Flatland.SetContent` / `Flatland.Present`.
//
// This keeps the softbuffer fork free of any Fuchsia FIDL deps — the
// backend is pure Rust.

use crate::backend_interface::*;
use crate::{InitError, Rect, SoftBufferError};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, OnceLock};

/// Callback invoked once per `Surface::present()`, with the just-rendered
/// frame in BGRA8888 layout (low byte = B, high byte = A).
///
/// The callback owns the work of pushing these pixels to Flatland (i.e.
/// memcpy into a sysmem VMO and call `Flatland.SetContent` +
/// `Flatland.Present`).
pub type PresentFn = Arc<dyn Fn(&[u32], u32, u32) + Send + Sync>;

struct RegisteredView {
    present: PresentFn,
}

fn registry() -> &'static Mutex<HashMap<u64, Arc<RegisteredView>>> {
    static R: OnceLock<Mutex<HashMap<u64, Arc<RegisteredView>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a Fuchsia view so that softbuffer surfaces created with a
/// `FuchsiaWindowHandle { view_ref_koid }` matching `view_ref_koid` know
/// where to send `present()` calls.
///
/// Must be called *before* `softbuffer::Surface::new` for the same view;
/// otherwise the surface construction fails with a `PlatformError`.
pub fn register_view(view_ref_koid: u64, present: PresentFn) {
    registry()
        .lock()
        .unwrap()
        .insert(view_ref_koid, Arc::new(RegisteredView { present }));
}

/// Remove a previously-registered view. Idempotent.
pub fn unregister_view(view_ref_koid: u64) {
    let _ = registry().lock().unwrap().remove(&view_ref_koid);
}

pub struct FuchsiaImpl<D, W> {
    view: Arc<RegisteredView>,
    window_handle: W,
    width: u32,
    height: u32,
    /// Owned BGRA8888 pixel buffer that softbuffer renders into.
    pixels: Vec<u32>,
    _display: PhantomData<D>,
}

impl<D: HasDisplayHandle, W: HasWindowHandle> SurfaceInterface<D, W> for FuchsiaImpl<D, W> {
    type Context = D;
    type Buffer<'a>
        = BufferImpl<'a, D, W>
    where
        Self: 'a;

    fn new(window: W, _ctx: &D) -> Result<Self, InitError<W>> {
        let raw = window.window_handle()?.as_raw();
        let handle = match raw {
            RawWindowHandle::Fuchsia(h) => h,
            _ => return Err(InitError::Unsupported(window)),
        };
        let view = match registry().lock().unwrap().get(&handle.view_ref_koid).cloned() {
            Some(v) => v,
            None => {
                return Err(InitError::Failure(SoftBufferError::PlatformError(
                    Some(format!(
                        "softbuffer: no Fuchsia view registered for ViewRef koid {}",
                        handle.view_ref_koid
                    )),
                    None,
                )));
            }
        };
        Ok(Self {
            view,
            window_handle: window,
            width: 0,
            height: 0,
            pixels: Vec::new(),
            _display: PhantomData,
        })
    }

    fn window(&self) -> &W {
        &self.window_handle
    }

    fn resize(&mut self, width: NonZeroU32, height: NonZeroU32) -> Result<(), SoftBufferError> {
        let w = width.get();
        let h = height.get();
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            self.pixels = vec![0; (w as usize) * (h as usize)];
        }
        Ok(())
    }

    fn buffer_mut(&mut self) -> Result<BufferImpl<'_, D, W>, SoftBufferError> {
        if self.pixels.is_empty() {
            return Err(SoftBufferError::PlatformError(
                Some("softbuffer: buffer_mut called before resize on Fuchsia".into()),
                None,
            ));
        }
        Ok(BufferImpl { imp: self })
    }
}

pub struct BufferImpl<'a, D, W> {
    imp: &'a mut FuchsiaImpl<D, W>,
}

impl<'a, D: HasDisplayHandle, W: HasWindowHandle> BufferInterface for BufferImpl<'a, D, W> {
    #[inline]
    fn pixels(&self) -> &[u32] {
        &self.imp.pixels
    }

    #[inline]
    fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.imp.pixels
    }

    fn age(&self) -> u8 {
        // We always hand back the same Vec, but the embedder is expected
        // to copy it into a fresh sysmem buffer on every `present`, so
        // from the caller's perspective each presented buffer is novel.
        // Returning 0 means iced will redraw the whole surface every
        // frame (correct, even if slightly wasteful).
        0
    }

    fn present(self) -> Result<(), SoftBufferError> {
        (self.imp.view.present)(&self.imp.pixels, self.imp.width, self.imp.height);
        Ok(())
    }

    fn present_with_damage(self, _damage: &[Rect]) -> Result<(), SoftBufferError> {
        self.present()
    }
}
