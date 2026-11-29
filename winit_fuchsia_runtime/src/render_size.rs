// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The render-size seam (ROADMAP_LIBCOSMIC **B10.1**, shared with **B11**).
//!
//! Three sizes travel through the client present pipeline, and keeping them
//! apart is the whole of this task:
//!
//! ```text
//! logical   what the application, the layout, the input path, the window
//!           manager and every Camellia protocol believe. Never padded.
//! buffer    the sysmem VMO extent. The only policy knob:
//!             B10.1 -> whatever sysmem returned for the logical width
//!             B11   -> a grow-only envelope
//! render    what tiny-skia rasterizes into:
//!             render_w == buffer row bytes / 4   <- forced, not chosen
//!             render_h == logical_h              <- free
//! ```
//!
//! # Why the render width is forced
//!
//! `tiny_skia::PixmapMut` has no stride: `from_bytes(data, w, h)` treats `data`
//! as **tightly packed** at `w`. So the pixmap width *is* the buffer's row
//! width, and the only thing anyone gets to decide is how the buffer is sized.
//!
//! Worse, `from_bytes` rejects a slice that is too *short* and accepts one that
//! is too *long* (`if data.len() < data_len { return None }`,
//! `tiny-skia-0.11.4/src/pixmap.rs:458`). A mismatched width therefore does not
//! error — every row after the first lands progressively further left and the
//! image **shears silently**. That is why the invariants below are asserted
//! rather than assumed, and why B10.1's acceptance leans on a golden crop of
//! both window edges: a unit test cannot see a shear.
//!
//! # Why the stride is asked for, not computed
//!
//! The roadmap framed this as "round the render width up to the next multiple
//! of 16", which is the right arithmetic for FEMU's `bytes_per_row_divisor` of
//! 64 and the wrong *authority*. sysmem already reports what it allocated, so
//! [`render_width_for`] derives the width from that: our rounding then cannot
//! disagree with the allocator's, and a different divisor, a non-zero
//! `min_bytes_per_row` or a different board is followed without being told.
//!
//! It also makes the single-copy path's disappearance structural rather than
//! probabilistic. Before B10.1 the zero-copy branch was taken *when the stride
//! happened to be aligned*; now it is taken *because the render width is
//! defined from the stride*. The one honest guard is that the stride be a whole
//! number of pixels — see [`render_width_for`].

/// Bytes per pixel for the `B8G8R8A8` surfaces this runtime allocates.
pub const BYTES_PER_PIXEL: usize = 4;

/// The row stride sysmem will hand back for `logical_width`, given a
/// collection's negotiated constraints.
///
/// This mirrors what `FuchsiaSurface::new` has always computed; it lives here
/// so the arithmetic is testable off-device and so B11 can reuse it for an
/// envelope width.
pub fn stride_bytes_for(logical_width: u32, min_bytes_per_row: u32, divisor: u32) -> usize {
    let divisor = (divisor.max(1)) as u64;
    let raw = ((logical_width as u64).saturating_mul(BYTES_PER_PIXEL as u64))
        .max(min_bytes_per_row as u64);
    raw.div_ceil(divisor).saturating_mul(divisor) as usize
}

/// The width tiny-skia must rasterize at, given the row stride sysmem returned.
///
/// `None` means the stride cannot be expressed as a whole number of pixels, so
/// no packed pixmap can describe the VMO and the caller must fall back to the
/// single-copy path (B10.2, damage-bounded since B17). That is the only reason
/// the copy path still exists after B10.1, and it has never been observed —
/// but "never observed" is not "impossible", and the failure of guessing here
/// is a sheared window rather than an error.
pub fn render_width_for(stride_bytes: usize, logical_width: u32) -> Option<u32> {
    if stride_bytes % BYTES_PER_PIXEL != 0 {
        return None;
    }
    let render_width = (stride_bytes / BYTES_PER_PIXEL) as u32;
    // A stride narrower than the window would crop content, not pad it.
    if render_width < logical_width {
        return None;
    }
    Some(render_width)
}

/// The three sizes for one surface generation, with their invariants checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderSize {
    /// What everything outside this crate believes the window is.
    pub logical_width: u32,
    pub logical_height: u32,
    /// The VMO's row stride, in bytes, as reported by sysmem.
    pub stride_bytes: usize,
    /// The packed width tiny-skia rasterizes at. Equals `logical_width` when
    /// the stride happens to need no padding, and on the copy-path fallback.
    pub render_width: u32,
    /// Whether the zero-copy path is available for this generation.
    pub zero_copy: bool,
}

impl RenderSize {
    pub fn new(logical_width: u32, logical_height: u32, stride_bytes: usize) -> Self {
        match render_width_for(stride_bytes, logical_width) {
            Some(render_width) => {
                Self { logical_width, logical_height, stride_bytes, render_width, zero_copy: true }
            }
            // Fallback: iced renders tightly packed at the logical width into
            // softbuffer's own vector and the runtime copies it in, row by row,
            // at the real stride.
            None => Self {
                logical_width,
                logical_height,
                stride_bytes,
                render_width: logical_width,
                zero_copy: false,
            },
        }
    }

    /// Columns rasterized but never displayed. Zero once B10.1 is in effect on
    /// an already-aligned width; at most `divisor / 4 - 1` otherwise.
    pub fn pad_columns(&self) -> u32 {
        self.render_width.saturating_sub(self.logical_width)
    }

    /// Pixels in the render target — the length, in `u32`s, of the slice
    /// softbuffer hands to tiny-skia.
    pub fn render_pixels(&self) -> usize {
        self.render_width as usize * self.logical_height as usize
    }

    /// Bytes of VMO this generation maps.
    pub fn vmo_bytes(&self) -> usize {
        self.stride_bytes * self.logical_height as usize
    }

    /// The seam's invariants (design §2.3). Checked in debug builds at the one
    /// place the sizes are constructed, because the failure they guard against
    /// is silent.
    pub fn invariants_hold(&self) -> bool {
        self.render_width >= self.logical_width
            && (!self.zero_copy
                || self.render_width as usize * BYTES_PER_PIXEL == self.stride_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FEMU's negotiated value for `B8G8R8A8`, and the number the roadmap's
    /// "round up to a multiple of 16" arithmetic was derived from.
    const FEMU_DIVISOR: u32 = 64;

    #[test]
    fn the_stride_table_matches_the_roadmaps_arithmetic() {
        // Where the roadmap said "round the render width up to the next
        // multiple of 16", the stride is the next multiple of 64 bytes. Same
        // answer, different authority -- this test pins that they agree so the
        // change of authority is provably not a change of behaviour.
        for w in [1u32, 15, 16, 17, 388, 1920, 3839, 3840] {
            let stride = stride_bytes_for(w, 0, FEMU_DIVISOR);
            let render = render_width_for(stride, w).expect("whole pixels");
            assert_eq!(render, w.div_ceil(16) * 16, "width {w}");
            assert!(render >= w);
            assert!(render - w < 16, "pad is bounded by the divisor: width {w}");
            assert_eq!(stride % FEMU_DIVISOR as usize, 0);
        }
    }

    #[test]
    fn an_already_aligned_width_is_not_padded_at_all() {
        // The B10.1 no-op case: behaviour must be byte-identical to today.
        for w in [16u32, 64, 320, 1920, 3840] {
            let s = RenderSize::new(w, 100, stride_bytes_for(w, 0, FEMU_DIVISOR));
            assert_eq!(s.pad_columns(), 0, "width {w}");
            assert_eq!(s.render_width, w);
            assert!(s.zero_copy);
        }
    }

    #[test]
    fn the_recorded_repro_width_now_takes_the_zero_copy_path() {
        // 388 is the width in the roadmap's finding: 388*4 = 1552 pads to 1600,
        // which is why it took the copy path before B10.1.
        let stride = stride_bytes_for(388, 0, FEMU_DIVISOR);
        assert_eq!(stride, 1600);
        let s = RenderSize::new(388, 300, stride);
        assert!(s.zero_copy, "the whole point of B10.1");
        assert_eq!(s.render_width, 400);
        assert_eq!(s.pad_columns(), 12);
        assert!(s.invariants_hold());
    }

    #[test]
    fn invariants_hold_across_the_constraint_space() {
        for divisor in [1u32, 4, 8, 64, 256, 1024] {
            for min_row in [0u32, 7, 4096] {
                for w in [1u32, 2, 15, 16, 17, 100, 388, 1920, 3840] {
                    let stride = stride_bytes_for(w, min_row, divisor);
                    let s = RenderSize::new(w, 64, stride);
                    assert!(s.invariants_hold(), "w={w} divisor={divisor} min={min_row}");
                    assert!(s.render_width >= w);
                    if s.zero_copy {
                        // The shear guard: the packed pixmap width must be
                        // exactly the VMO's row width.
                        assert_eq!(s.render_width as usize * 4, s.stride_bytes);
                        assert_eq!(s.render_pixels() * 4, s.vmo_bytes());
                    }
                }
            }
        }
    }

    #[test]
    fn a_divisor_that_is_not_a_whole_pixel_falls_back_rather_than_shearing() {
        // Not observed on any board we run, but the failure of guessing here is
        // a silently sheared window, so it is a fallback and not an assumption.
        assert_eq!(render_width_for(1553, 388), None);
        let s = RenderSize::new(388, 300, 1553);
        assert!(!s.zero_copy);
        assert_eq!(s.render_width, 388, "the copy path renders packed at logical width");
        assert!(s.invariants_hold());
    }

    #[test]
    fn a_stride_narrower_than_the_window_is_refused() {
        // Would crop content rather than pad it. sysmem cannot return this, but
        // the check costs nothing and the consequence would be invisible.
        assert_eq!(render_width_for(1024, 388), None);
    }

    #[test]
    fn height_is_never_padded() {
        // Rows are independent and `from_bytes` accepts a longer slice, so a
        // pixmap may be shorter than its buffer. B11 relies on this to grow an
        // envelope vertically for free; B10.1 relies on it to leave height
        // completely alone.
        let s = RenderSize::new(388, 300, stride_bytes_for(388, 0, FEMU_DIVISOR));
        assert_eq!(s.logical_height, 300);
        assert_eq!(s.render_pixels(), 400 * 300);
    }

    #[test]
    fn a_padded_generation_maps_more_vmo_than_a_naive_calculation() {
        // The regression this guards: mapping `logical_w * 4 * h` instead of
        // `stride * h` would leave the last rows off the end of the mapping,
        // which on the zero-copy path is a write past the mapped range.
        let s = RenderSize::new(388, 300, stride_bytes_for(388, 0, FEMU_DIVISOR));
        assert_eq!(s.vmo_bytes(), 1600 * 300);
        assert!(s.vmo_bytes() > 388 * 4 * 300);
    }
}
