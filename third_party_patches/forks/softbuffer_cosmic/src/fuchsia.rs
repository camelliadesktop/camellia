// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.
//
// Fuchsia backend for softbuffer (pop-os/softbuffer cosmic-4.0 fork =
// upstream softbuffer 0.4.1). Companion to
// `//third_party/rust_crates/forks/softbuffer/src/backends/fuchsia.rs`
// which targets upstream softbuffer 0.4.6. Added as part of Camellia's
// libcosmic support. See `//src/camellia/LIBCOSMIC_FUCHSIA_PLAN.md`.
//
// Architecture (identical to the 0.4.6 fork):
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

use crate::error::InitError;
use crate::{Rect, SoftBufferError};
use raw_window_handle::{FuchsiaWindowHandle, HasDisplayHandle, HasWindowHandle, RawWindowHandle};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, OnceLock};

/// Where a presented frame's pixels are (Camellia B26).
///
/// This used to be one `&[u32]` whose meaning depended on its length: a
/// one-element slice held a VMO index, anything else held pixels. A 1x1 frame
/// on the copy path was therefore read as an index. The two cases are now
/// distinct in the type.
#[derive(Clone, Copy, Debug)]
pub enum PresentedFrame<'a> {
    /// Rendered straight into the embedder's VMO buffer `index`, the one its
    /// buffer provider handed out for this frame.
    Direct { index: usize },
    /// Rendered into this backend's own vector, packed at the frame's width,
    /// in BGRA8888 layout (low byte = B, high byte = A). The embedder copies it.
    Copied(&'a [u32]),
}

/// Callback invoked once per `Surface::present()`, with the just-rendered
/// frame and its size.
///
/// The last argument is the frame's damage in **physical pixels**, or `None`
/// when the caller presented without damage information (treat as "the whole
/// surface changed"). Camellia B17 uses it to bound the embedder's VMO copy.
pub type PresentFn =
    Arc<dyn Fn(PresentedFrame<'_>, u32, u32, Option<&[Rect]>) + Send + Sync>;

/// Stride-aware VMO buffer details returned by the provider.
///
/// `age` / `cpu_age` carry EGL_EXT_buffer_age semantics for the two possible
/// render targets (Camellia B17): the VMO buffer this call reserved, and the
/// embedder-visible age of *this backend's* CPU fallback vector. Only the one
/// actually rendered into is reported to the caller by [`BufferImpl::age`].
/// `0` always means "contents unknown, repaint everything".
/// Whatever keeps a direct buffer's memory mapped (Camellia B29). Type-erased
/// so this backend needs no dependency on the embedder's mapping type.
pub type KeepAlive = Arc<dyn std::any::Any + Send + Sync>;

#[derive(Clone, Debug)]
pub struct FuchsiaBufferInfo {
    pub ptr: *mut u32,
    pub stride_bytes: usize,
    pub index: usize,
    pub age: u8,
    pub cpu_age: u8,
    /// Camellia B29: a reference to the mapping `ptr` points into, held by
    /// this backend for as long as `ptr` can be used (until the frame is
    /// presented). Without it the pointer's validity rested on the embedder
    /// never unmapping a buffer while a render was in flight, which it once
    /// did (a parked window's release). `None` if the embedder vouches for
    /// the lifetime itself.
    pub keep_alive: Option<KeepAlive>,
}

unsafe impl Send for FuchsiaBufferInfo {}
unsafe impl Sync for FuchsiaBufferInfo {}

/// Callback invoked in `buffer_mut` to retrieve the next available VMO mapped pointer.
pub type BufferProviderFn = Arc<dyn Fn(u32, u32) -> Result<FuchsiaBufferInfo, String> + Send + Sync>;

struct RegisteredView {
    present: PresentFn,
    get_buffer: Option<BufferProviderFn>,
}

fn registry() -> &'static Mutex<HashMap<u64, Arc<RegisteredView>>> {
    static R: OnceLock<Mutex<HashMap<u64, Arc<RegisteredView>>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a Fuchsia view.
pub fn register_view(view_ref_koid: u64, present: PresentFn) {
    registry()
        .lock()
        .unwrap()
        .insert(view_ref_koid, Arc::new(RegisteredView { present, get_buffer: None }));
}

/// Register a Fuchsia view with a direct VMO buffer provider.
pub fn register_view_with_provider(
    view_ref_koid: u64,
    present: PresentFn,
    get_buffer: BufferProviderFn,
) {
    registry()
        .lock()
        .unwrap()
        .insert(view_ref_koid, Arc::new(RegisteredView { present, get_buffer: Some(get_buffer) }));
}

/// Remove a previously-registered view. Idempotent.
pub fn unregister_view(view_ref_koid: u64) {
    registry().lock().unwrap().remove(&view_ref_koid);
}

fn lookup(view_ref_koid: u64) -> Option<Arc<RegisteredView>> {
    registry().lock().unwrap().get(&view_ref_koid).cloned()
}

/// Per-surface state: the Fuchsia handle, current size, and the
/// registered view's present callback (looked up at surface construction).
pub struct FuchsiaImpl<D, W> {
    handle: FuchsiaWindowHandle,
    view: Arc<RegisteredView>,
    width: u32,
    height: u32,
    window_handle: W,
    pixels: Vec<u32>,
    vmo_ptr: Option<*mut u32>,
    /// Camellia B29: keeps `vmo_ptr`'s mapping alive; see
    /// [`FuchsiaBufferInfo::keep_alive`].
    vmo_keep_alive: Option<KeepAlive>,
    is_direct: bool,
    active_index: Option<usize>,
    /// Age of the render target handed out by the most recent `buffer_mut`
    /// (Camellia B17). Reset to 0 -- "unknown" -- whenever the provider could
    /// not be consulted, which is the conservative answer.
    active_age: u8,
    /// Packed row width of the render target handed out by the most recent
    /// `buffer_mut` (Camellia B10.1).
    ///
    /// tiny-skia pixmaps carry no stride, so the width the caller rasterizes at
    /// **must** equal the buffer's row width. On the zero-copy path that is the
    /// VMO's stride in pixels, which can exceed the window; on the CPU fallback
    /// it is the window width. The caller reads it back as `buffer.len() /
    /// height` rather than through a new cross-backend API.
    row_width: u32,
    _display: PhantomData<D>,
}

impl<D: HasDisplayHandle, W: HasWindowHandle> FuchsiaImpl<D, W> {
    pub(crate) fn new(window: W) -> Result<Self, InitError<W>> {
        let raw = match window.window_handle() {
            Ok(handle) => handle.as_raw(),
            Err(_) => return Err(InitError::Unsupported(window)),
        };
        let handle = match raw {
            RawWindowHandle::Fuchsia(handle) => handle,
            _ => return Err(InitError::Unsupported(window)),
        };
        let view = match lookup(handle.view_ref_koid) {
            Some(v) => v,
            None => {
                return Err(InitError::Failure(SoftBufferError::PlatformError(
                    Some(format!(
                        "no Fuchsia view registered for view_ref_koid {}",
                        handle.view_ref_koid
                    )),
                    None,
                )));
            }
        };
        Ok(Self {
            handle,
            view,
            width: 0,
            height: 0,
            window_handle: window,
            pixels: Vec::new(),
            vmo_ptr: None,
            vmo_keep_alive: None,
            is_direct: false,
            active_index: None,
            active_age: 0,
            row_width: 0,
            _display: PhantomData,
        })
    }

    /// Get the inner window handle.
    #[inline]
    pub fn window(&self) -> &W {
        &self.window_handle
    }

    pub fn resize(
        &mut self,
        width: NonZeroU32,
        height: NonZeroU32,
    ) -> Result<(), SoftBufferError> {
        let w = width.get();
        let h = height.get();
        if w != self.width || h != self.height {
            self.width = w;
            self.height = h;
            // Camellia B28: drop the allocation, not just the contents.
            // `clear()` kept a full frame of capacity alive for the life of
            // the window after a single fallback.
            self.pixels = Vec::new();
            self.vmo_ptr = None;
            self.vmo_keep_alive = None;
            self.is_direct = false;
            self.active_index = None;
            self.active_age = 0;
            self.row_width = w;
        }
        Ok(())
    }

    pub fn buffer_mut(&mut self) -> Result<BufferImpl<'_, D, W>, SoftBufferError> {
        let mut is_direct = false;
        let mut vmo_ptr = None;
        let mut active_index = None;
        // 0 = "contents unknown", the safe answer when the provider is absent
        // or failed. Over-reporting age is safe; under-reporting smears.
        let mut active_age = 0u8;
        let mut keep_alive = None;

        // Camellia B10.1: the render width is not a choice. A tiny-skia pixmap
        // is tightly packed, so the width the caller rasterizes at must equal
        // the VMO's row width -- and the authority on that is sysmem, which has
        // already told us in `stride_bytes`. Deriving the width from the stride
        // rather than computing a pad and hoping the allocator agrees is what
        // makes the copy path's disappearance structural: before B10.1 the
        // zero-copy branch was taken when the stride *happened* to be aligned.
        let mut row_width = self.width;

        if let Some(ref get_buffer) = self.view.get_buffer {
            match get_buffer(self.width, self.height) {
                Ok(info) => {
                    // The stride must be a whole number of pixels and must not
                    // be narrower than the window (which would crop content
                    // rather than pad it). Neither has been observed to fail;
                    // both are checked because the consequence of guessing is a
                    // silently sheared image, not an error.
                    let stride_px = info.stride_bytes / 4;
                    if info.stride_bytes % 4 == 0 && stride_px >= self.width as usize {
                        row_width = stride_px as u32;
                        vmo_ptr = Some(info.ptr);
                        keep_alive = info.keep_alive;
                        is_direct = true;
                        active_index = Some(info.index);
                        active_age = info.age;
                    } else {
                        // Fallback: render into `self.pixels` packed at the
                        // window width, and let the embedder copy it in row by
                        // row at the real stride. The age that matters is then
                        // that vector's, not the VMO's.
                        active_age = info.cpu_age;
                    }
                }
                Err(_) => {}
            }
        }

        self.is_direct = is_direct;
        self.vmo_ptr = vmo_ptr;
        self.vmo_keep_alive = keep_alive;
        self.active_index = active_index;
        self.active_age = active_age;
        self.row_width = if is_direct { row_width } else { self.width };

        if is_direct {
            // Camellia B28: the fallback vector is only for the frame that
            // needs it. Once the direct path resumes, hand the memory back --
            // otherwise one fallback costs a full frame of private heap (8 MB
            // at 1080p, 33 MB at 4K) for the rest of the window's life.
            if self.pixels.capacity() != 0 {
                self.pixels = Vec::new();
            }
        } else {
            if self.pixels.len() != (self.width as usize) * (self.height as usize) {
                self.pixels = vec![0; (self.width as usize) * (self.height as usize)];
                // Freshly zeroed: whatever the embedder thinks, this holds no
                // previous frame.
                self.active_age = 0;
            }
        }

        Ok(BufferImpl { imp: self })
    }

    /// Fetch is not supported — we don't keep a copy of the most recently
    /// presented buffer (the embedder may have committed it to a sysmem
    /// VMO whose contents we can't read back generically).
    pub fn fetch(&mut self) -> Result<Vec<u32>, SoftBufferError> {
        Err(SoftBufferError::Unimplemented)
    }
}

pub struct BufferImpl<'a, D, W> {
    imp: &'a mut FuchsiaImpl<D, W>,
}

impl<'a, D: HasDisplayHandle, W: HasWindowHandle> BufferImpl<'a, D, W> {
    #[inline]
    pub fn pixels(&self) -> &[u32] {
        if self.imp.is_direct {
            unsafe {
                std::slice::from_raw_parts(
                    self.imp.vmo_ptr.unwrap(),
                    (self.imp.row_width as usize) * (self.imp.height as usize),
                )
            }
        } else {
            &self.imp.pixels
        }
    }

    #[inline]
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        if self.imp.is_direct {
            unsafe {
                std::slice::from_raw_parts_mut(
                    self.imp.vmo_ptr.unwrap(),
                    (self.imp.row_width as usize) * (self.imp.height as usize),
                )
            }
        } else {
            &mut self.imp.pixels
        }
    }

    /// EGL_EXT_buffer_age semantics for the render target this buffer wraps
    /// (Camellia B17): the contents are what was rendered `age` renders ago,
    /// and `0` means the contents are unknown and must be fully repainted.
    ///
    /// The embedder computes it, because it -- not softbuffer -- owns the
    /// rotating VMO pool. Note that on the padded-stride path the render target
    /// is this backend's own `pixels` vector, which is single-buffered, so the
    /// age reported there is that vector's and is normally 1.
    pub fn age(&self) -> u8 {
        self.imp.active_age
    }

    pub fn present(self) -> Result<(), SoftBufferError> {
        self.present_inner(None)
    }

    /// Present with the caller's damage rectangles, in physical pixels. Flatland
    /// itself takes no damage argument, but the embedder uses these to bound the
    /// copy into the sysmem VMO (Camellia B17).
    pub fn present_with_damage(self, damage: &[Rect]) -> Result<(), SoftBufferError> {
        self.present_inner(Some(damage))
    }

    fn present_inner(self, damage: Option<&[Rect]>) -> Result<(), SoftBufferError> {
        let frame = match (self.imp.is_direct, self.imp.active_index) {
            (true, Some(index)) => PresentedFrame::Direct { index },
            _ => PresentedFrame::Copied(&self.imp.pixels),
        };
        (self.imp.view.present)(frame, self.imp.width, self.imp.height, damage);
        // B29: the render is finished, so the mapping may go if the embedder
        // has let go of it too -- and the pointer into it goes with it.
        self.imp.vmo_keep_alive = None;
        self.imp.vmo_ptr = None;
        Ok(())
    }
}
