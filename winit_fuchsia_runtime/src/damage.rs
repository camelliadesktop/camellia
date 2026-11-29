// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Buffer age and per-buffer damage accounting (ROADMAP_LIBCOSMIC B17).
//!
//! This module is **pure**: no FIDL, no Inspect, no VMOs. It answers two
//! questions for the present pipeline, and both are answered from one sequence
//! counter:
//!
//! * *What age should softbuffer report for the render target iced is about to
//!   draw into?* — which is what activates iced's partial repaint.
//! * *Which rows must be copied into a VMO buffer to bring it up to the current
//!   frame?* — which is what bounds the single-copy path's memcpy.
//!
//! # Why the sequence counts renders, not presents
//!
//! iced pushes one entry onto its `layer_stack` per **render** (including the
//! "damage is empty" branch, which pushes a clone rather than skipping), and it
//! reads `layer_stack[age - 1]` as the baseline the buffer's contents are
//! assumed to match. So `age` has to mean *renders ago*, not *screen presents
//! ago*. The two diverge every time the runtime supersedes or drops a frame,
//! which it does routinely — B10.5 pre-renders one frame ahead of its present
//! credits on purpose.
//!
//! [`BufferHistory::on_present`] is therefore called once per softbuffer
//! `present()`, **including for a frame the runtime throws away**
//! ([`RenderTarget::Dropped`]). That is not tolerance for an edge case: iced
//! pushed a layer stack for that render, so every buffer really did get one
//! render staler, and skipping the tick would under-report age.
//!
//! # Direction of error
//!
//! * Over-reporting age is safe — an older baseline repaints a superset.
//! * Under-reporting age **smears** — a newer baseline leaves stale pixels.
//! * Age `0` means "unknown", i.e. repaint everything, and is always safe.
//!
//! Every clamp in here therefore clamps towards `0`, never towards a smaller
//! non-zero age.

/// Largest age reported to softbuffer. Beyond this the answer is `0` (full
/// repaint): `Buffer::age()` is a `u8`, and iced retains `max_age` layer stacks
/// for the life of the surface, so an unbounded age is both an overflow and an
/// unbounded retention. Clamping *down* to the cap would smear, so the cap
/// reports "unknown" instead.
pub const MAX_REPORTED_AGE: u8 = 8;

/// Rect budget per [`DamageSet`]; beyond it the set collapses to its bounding
/// box. iced's `damage::group` already merges aggressively, so this is a guard
/// rather than a working limit.
pub const MAX_DAMAGE_RECTS: usize = 8;

/// A half-open rectangle in physical (device) pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DamageRect {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn area(&self) -> u64 {
        self.width as u64 * self.height as u64
    }

    /// Smallest rect containing both. Empty operands are ignored rather than
    /// dragging the union to the origin.
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = self.x.saturating_add(self.width).max(other.x.saturating_add(other.width));
        let bottom = self.y.saturating_add(self.height).max(other.y.saturating_add(other.height));
        Self { x, y, width: right - x, height: bottom - y }
    }

    /// Intersect with a `width x height` surface, or `None` if nothing is left.
    /// Every rect crossing the module boundary is clamped through here, so a
    /// bad rect can at worst under-copy our own buffer (design §5).
    pub fn clamp_to(self, width: u32, height: u32) -> Option<Self> {
        let x = self.x.min(width);
        let y = self.y.min(height);
        let right = self.x.saturating_add(self.width).min(width);
        let bottom = self.y.saturating_add(self.height).min(height);
        if right <= x || bottom <= y {
            return None;
        }
        Some(Self { x, y, width: right - x, height: bottom - y })
    }
}

/// A bounded set of damaged rectangles. Overlaps are permitted — a doubled
/// memcpy is cheaper than deduplicating them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DamageSet {
    rects: Vec<DamageRect>,
}

impl DamageSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// The whole surface, as a single rect.
    pub fn full(width: u32, height: u32) -> Self {
        let mut set = Self::new();
        set.push(DamageRect::new(0, 0, width, height));
        set
    }

    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn rects(&self) -> &[DamageRect] {
        &self.rects
    }

    /// Sum of rect areas. Overlaps are double counted, so this is an upper
    /// bound on the pixels touched — which is what the Inspect counters want.
    pub fn area(&self) -> u64 {
        self.rects.iter().map(|r| r.area()).sum()
    }

    pub fn clear(&mut self) {
        self.rects.clear();
    }

    /// Add a rect, collapsing the whole set to its bounding box once the budget
    /// is exceeded.
    pub fn push(&mut self, rect: DamageRect) {
        if rect.is_empty() {
            return;
        }
        if self.rects.len() < MAX_DAMAGE_RECTS {
            self.rects.push(rect);
            return;
        }
        let mut bbox = rect;
        for r in self.rects.drain(..) {
            bbox = bbox.union(r);
        }
        self.rects.push(bbox);
    }

    pub fn extend(&mut self, other: &DamageSet) {
        for r in &other.rects {
            self.push(*r);
        }
    }

    /// Clamp every rect to the surface, dropping those that fall outside.
    pub fn clamped_to(&self, width: u32, height: u32) -> DamageSet {
        let mut out = DamageSet::new();
        for r in &self.rects {
            if let Some(c) = r.clamp_to(width, height) {
                out.push(c);
            }
        }
        out
    }
}

/// One contiguous byte run of a damage-bounded VMO copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopySegment {
    /// Byte offset into the tightly packed `width * height * 4` source.
    pub src: usize,
    /// Byte offset into the VMO, which has `stride_bytes` per row.
    pub dst: usize,
    pub len: usize,
}

/// The byte runs a damage-bounded copy must write.
///
/// `damage` is clamped to the surface first, so an out-of-range rect can at
/// worst under-copy our own buffer rather than run off either mapping
/// (design §5). `None` means the whole frame; on a surface whose stride equals
/// its row width that is one run, which is why the caller keeps a memcpy
/// fast path for it.
pub fn copy_segments(
    width: u32,
    height: u32,
    stride_bytes: usize,
    damage: Option<&DamageSet>,
) -> Vec<CopySegment> {
    let row_bytes = width as usize * 4;
    let mut out = Vec::new();
    match damage {
        None => {
            for r in 0..height as usize {
                out.push(CopySegment { src: r * row_bytes, dst: r * stride_bytes, len: row_bytes });
            }
        }
        Some(damage) => {
            for rect in damage.clamped_to(width, height).rects() {
                let x_bytes = rect.x as usize * 4;
                let len = rect.width as usize * 4;
                for r in rect.y as usize..(rect.y + rect.height) as usize {
                    out.push(CopySegment {
                        src: r * row_bytes + x_bytes,
                        dst: r * stride_bytes + x_bytes,
                        len,
                    });
                }
            }
        }
    }
    out
}

/// Where a render landed, from the present pipeline's point of view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderTarget {
    /// Zero-copy: iced rasterized straight into VMO buffer `index`.
    Direct { index: usize },
    /// Single-copy: iced rasterized into softbuffer's CPU vector, and the
    /// runtime copies it into VMO buffer `index`.
    Copied { index: usize },
    /// The render reached the CPU vector but no VMO buffer (pool exhausted, or
    /// a resize landed mid-frame). The frame is thrown away — but the render
    /// still happened, so the sequence still ticks.
    Dropped,
}

/// The slot a render target writes, and whose age softbuffer must report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// One of the pool's VMO buffers.
    Vmo(usize),
    /// softbuffer's own CPU vector (`FuchsiaImpl::pixels`), a single-buffered
    /// render target shared by every copy-path frame.
    Cpu,
}

/// Per-buffer age and copy-debt ledger for one surface generation.
///
/// A surface rebuild (resize) throws the whole collection away *and* softbuffer
/// clears its CPU vector, so a rebuilt surface simply gets a fresh
/// `BufferHistory` — which reports age `0` for everything, satisfying B10.4's
/// rule that rebuilt buffers must report `0`.
#[derive(Clone, Debug)]
pub struct BufferHistory {
    /// Renders completed on this generation.
    seq: u64,
    /// Sequence number at which each slot was last written. Index `pool_size`
    /// is [`Slot::Cpu`].
    written: Vec<Option<u64>>,
    /// What each VMO buffer owes to be brought up to the current frame.
    /// `None` = owes the whole surface.
    debt: Vec<Option<DamageSet>>,
}

impl BufferHistory {
    pub fn new(pool_size: usize) -> Self {
        Self { seq: 0, written: vec![None; pool_size + 1], debt: vec![None; pool_size] }
    }

    pub fn pool_size(&self) -> usize {
        self.debt.len()
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    fn slot_index(&self, slot: Slot) -> Option<usize> {
        match slot {
            Slot::Vmo(i) if i < self.pool_size() => Some(i),
            Slot::Vmo(_) => None,
            Slot::Cpu => Some(self.pool_size()),
        }
    }

    /// The age to report to softbuffer for `slot`, in EGL_EXT_buffer_age terms:
    /// the contents are what was rendered `age` renders ago, and `0` means the
    /// contents are unknown.
    pub fn age(&self, slot: Slot) -> u8 {
        let Some(i) = self.slot_index(slot) else { return 0 };
        let Some(written) = self.written[i] else { return 0 };
        let distance = self.seq.saturating_sub(written);
        if distance == 0 || distance > MAX_REPORTED_AGE as u64 { 0 } else { distance as u8 }
    }

    /// Commit one render. `damage` is this frame's damage in physical pixels,
    /// or `None` for "unknown — assume the whole surface changed".
    ///
    /// Returns the region that must be copied into the VMO buffer for a
    /// [`RenderTarget::Copied`] frame: `Some(set)` for a bounded copy,
    /// `None` for "copy everything". It is `None` for the other targets too,
    /// since neither performs a copy.
    pub fn on_present(
        &mut self,
        target: RenderTarget,
        damage: Option<&DamageSet>,
    ) -> Option<DamageSet> {
        let (written_slot, copied_vmo) = match target {
            RenderTarget::Direct { index } => (Slot::Vmo(index), None),
            RenderTarget::Copied { index } => (Slot::Cpu, Some(index)),
            RenderTarget::Dropped => (Slot::Cpu, None),
        };

        // What the destination VMO owes: its accumulated debt plus this frame.
        let copy = copied_vmo.and_then(|index| {
            let owed = self.debt.get(index)?;
            match (owed, damage) {
                // Either side unknown means the whole surface.
                (None, _) | (_, None) => None,
                (Some(owed), Some(frame)) => {
                    let mut union = owed.clone();
                    union.extend(frame);
                    Some(union)
                }
            }
        });

        // The buffer that just received the current frame owes nothing; every
        // other buffer owes this frame's damage on top of what it already owed.
        let settled = match target {
            RenderTarget::Direct { index } => Some(index),
            RenderTarget::Copied { index } => Some(index),
            RenderTarget::Dropped => None,
        };
        for i in 0..self.debt.len() {
            if Some(i) == settled {
                self.debt[i] = Some(DamageSet::new());
                continue;
            }
            match (&mut self.debt[i], damage) {
                (None, _) => {}
                (Some(_), None) => self.debt[i] = None,
                (Some(owed), Some(frame)) => owed.extend(frame),
            }
        }

        // Record the render, then tick. Recording first means the minimum age
        // this can ever report is 1, never 0.
        if let Some(i) = self.slot_index(written_slot) {
            self.written[i] = Some(self.seq);
        }
        // A direct render leaves the CPU vector untouched, so it keeps ageing
        // on its own -- there is deliberately nothing to record for it here.
        self.seq += 1;

        copy
    }

    /// Mark a VMO buffer as owing the whole surface again — used when a bounded
    /// copy fails part way, so the next frame repairs it rather than leaving a
    /// buffer the ledger believes is clean.
    pub fn invalidate(&mut self, index: usize) {
        if let Some(slot) = self.debt.get_mut(index) {
            *slot = None;
        }
    }
}

/// Pure counters mirrored into Inspect by [`crate::metrics::DamageInspect`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DamageStats {
    /// Frames whose copy (or raster baseline) covered the whole surface.
    pub full_frames: u64,
    /// Frames bounded to a damage region.
    pub partial_frames: u64,
    /// Bytes actually memcpy'd into VMOs by the single-copy path.
    pub bytes_copied: u64,
    /// Upper bound on pixels iced was asked to repaint (overlaps double count).
    pub damaged_pixels: u64,
    /// Age reported for the most recent render.
    pub last_age: u8,
    /// B16c: frames presented at a size they were not rendered at, because a
    /// resize landed while the rasterizer was working. Stretched for one frame
    /// rather than binned.
    pub stretched_frames: u64,
}

impl DamageStats {
    pub fn record_full(&mut self, bytes: u64, pixels: u64) {
        self.full_frames += 1;
        self.bytes_copied += bytes;
        self.damaged_pixels += pixels;
    }

    pub fn record_partial(&mut self, bytes: u64, pixels: u64) {
        self.partial_frames += 1;
        self.bytes_copied += bytes;
        self.damaged_pixels += pixels;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POOL: usize = 3; // matches crate::surface::RENDER_BUFFER_COUNT

    fn full(w: u32, h: u32) -> DamageSet {
        DamageSet::full(w, h)
    }

    fn r(x: u32, y: u32, w: u32, h: u32) -> DamageSet {
        let mut s = DamageSet::new();
        s.push(DamageRect::new(x, y, w, h));
        s
    }

    // -- the EGL semantics table: this test IS the spec (design §6.1) --------

    #[test]
    fn fresh_pool_reports_age_zero_everywhere() {
        let h = BufferHistory::new(POOL);
        for i in 0..POOL {
            assert_eq!(h.age(Slot::Vmo(i)), 0);
        }
        assert_eq!(h.age(Slot::Cpu), 0);
    }

    #[test]
    fn three_buffer_rotation_table() {
        let mut h = BufferHistory::new(POOL);
        let d = full(100, 100);
        // Renders 0,1,2 fill buffers 0,1,2; each was blank when acquired.
        for i in 0..POOL {
            assert_eq!(h.age(Slot::Vmo(i)), 0, "buffer {i} before first write");
            h.on_present(RenderTarget::Direct { index: i }, Some(&d));
        }
        // Render 3 comes back round to buffer 0, which holds render 0.
        assert_eq!(h.age(Slot::Vmo(0)), 3);
        assert_eq!(h.age(Slot::Vmo(1)), 2);
        assert_eq!(h.age(Slot::Vmo(2)), 1);
        h.on_present(RenderTarget::Direct { index: 0 }, Some(&d));
        assert_eq!(h.age(Slot::Vmo(0)), 1);
        assert_eq!(h.age(Slot::Vmo(1)), 3);
    }

    #[test]
    fn two_buffer_rotation_table() {
        let mut h = BufferHistory::new(2);
        let d = full(10, 10);
        h.on_present(RenderTarget::Direct { index: 0 }, Some(&d));
        h.on_present(RenderTarget::Direct { index: 1 }, Some(&d));
        assert_eq!(h.age(Slot::Vmo(0)), 2);
        assert_eq!(h.age(Slot::Vmo(1)), 1);
    }

    #[test]
    fn age_is_never_zero_immediately_after_a_write() {
        // The minimum meaningful age is 1: "the frame before this one".
        let mut h = BufferHistory::new(POOL);
        h.on_present(RenderTarget::Direct { index: 1 }, Some(&full(4, 4)));
        assert_eq!(h.age(Slot::Vmo(1)), 1);
    }

    #[test]
    fn age_beyond_the_cap_reports_unknown_not_the_cap() {
        // Clamping *down* to MAX_REPORTED_AGE would tell iced to diff against a
        // baseline newer than the buffer's real contents, which smears.
        let mut h = BufferHistory::new(POOL);
        let d = full(4, 4);
        h.on_present(RenderTarget::Direct { index: 0 }, Some(&d));
        for _ in 0..MAX_REPORTED_AGE {
            h.on_present(RenderTarget::Direct { index: 1 }, Some(&d));
        }
        assert_eq!(h.age(Slot::Vmo(0)), 0);
    }

    #[test]
    fn cpu_vector_is_one_render_behind_itself_on_the_copy_path() {
        let mut h = BufferHistory::new(POOL);
        let d = r(0, 0, 8, 8);
        assert_eq!(h.age(Slot::Cpu), 0, "never rendered yet");
        h.on_present(RenderTarget::Copied { index: 0 }, Some(&d));
        assert_eq!(h.age(Slot::Cpu), 1);
        h.on_present(RenderTarget::Copied { index: 1 }, Some(&d));
        assert_eq!(h.age(Slot::Cpu), 1);
    }

    #[test]
    fn cpu_vector_ages_while_the_surface_renders_zero_copy() {
        // A direct-path surface that later falls back to the CPU vector must not
        // be told the vector holds last frame's pixels; it holds nothing.
        let mut h = BufferHistory::new(POOL);
        let d = full(4, 4);
        for i in 0..POOL {
            h.on_present(RenderTarget::Direct { index: i }, Some(&d));
        }
        assert_eq!(h.age(Slot::Cpu), 0);
    }

    #[test]
    fn a_dropped_frame_still_ages_every_buffer() {
        // The render happened and iced pushed a layer stack for it, so skipping
        // the tick here would under-report age by one and smear.
        let mut h = BufferHistory::new(POOL);
        let d = full(4, 4);
        h.on_present(RenderTarget::Direct { index: 0 }, Some(&d));
        let before = h.age(Slot::Vmo(0));
        h.on_present(RenderTarget::Dropped, Some(&d));
        assert_eq!(h.age(Slot::Vmo(0)), before + 1);
    }

    #[test]
    fn a_superseded_frame_is_not_a_special_case() {
        // Buffer 0 holds a complete frame that never reached the screen. What
        // has to be copied over it is still "everything since it was written".
        let mut h = BufferHistory::new(POOL);
        h.on_present(RenderTarget::Copied { index: 0 }, Some(&full(100, 100)));
        let copy = h.on_present(RenderTarget::Copied { index: 1 }, Some(&r(10, 10, 5, 5)));
        assert!(copy.is_none(), "buffer 1 was never written, so it owes everything");
        let copy = h
            .on_present(RenderTarget::Copied { index: 0 }, Some(&r(20, 20, 5, 5)))
            .expect("buffer 0 has a bounded debt");
        // Buffer 0 missed the (10,10) frame and must also take the (20,20) one.
        assert_eq!(copy.area(), 50);
    }

    // -- rebuild rule (B10.4 pin) -------------------------------------------

    #[test]
    fn a_rebuilt_generation_reports_age_zero() {
        let mut h = BufferHistory::new(POOL);
        let d = full(4, 4);
        for i in 0..POOL {
            h.on_present(RenderTarget::Direct { index: i }, Some(&d));
        }
        // A resize replaces the surface, and with it the history.
        let h = BufferHistory::new(POOL);
        for i in 0..POOL {
            assert_eq!(h.age(Slot::Vmo(i)), 0);
        }
        assert_eq!(h.age(Slot::Cpu), 0);
        let _ = h;
    }

    // -- copy debt -----------------------------------------------------------

    #[test]
    fn a_never_written_buffer_owes_the_whole_surface() {
        let mut h = BufferHistory::new(POOL);
        assert!(h.on_present(RenderTarget::Copied { index: 0 }, Some(&r(1, 1, 2, 2))).is_none());
    }

    #[test]
    fn unknown_frame_damage_poisons_every_buffers_debt() {
        let mut h = BufferHistory::new(POOL);
        let d = r(0, 0, 4, 4);
        for i in 0..POOL {
            h.on_present(RenderTarget::Copied { index: i }, Some(&d));
        }
        // A frame with unknown damage: every other buffer now owes everything.
        h.on_present(RenderTarget::Copied { index: 0 }, None);
        assert!(h.on_present(RenderTarget::Copied { index: 1 }, Some(&d)).is_none());
        // ...but the one that just received it is clean again.
        assert!(h.on_present(RenderTarget::Copied { index: 0 }, Some(&d)).is_some());
    }

    #[test]
    fn empty_frame_damage_still_pays_off_accumulated_debt() {
        // iced renders nothing when its diff is empty, but the VMO it presents
        // may still be behind, and that debt has to be copied.
        let mut h = BufferHistory::new(POOL);
        let big = r(0, 0, 40, 40);
        h.on_present(RenderTarget::Copied { index: 0 }, Some(&big));
        h.on_present(RenderTarget::Copied { index: 1 }, Some(&big));
        let copy = h
            .on_present(RenderTarget::Copied { index: 0 }, Some(&DamageSet::new()))
            .expect("bounded");
        assert_eq!(copy.area(), big.area(), "buffer 0 owed the frame it missed");
    }

    #[test]
    fn invalidate_forces_the_next_copy_to_be_full() {
        let mut h = BufferHistory::new(POOL);
        let d = r(0, 0, 4, 4);
        h.on_present(RenderTarget::Copied { index: 0 }, Some(&d));
        h.invalidate(0);
        assert!(h.on_present(RenderTarget::Copied { index: 0 }, Some(&d)).is_none());
    }

    // -- DamageSet / DamageRect ---------------------------------------------

    #[test]
    fn union_ignores_empty_operands() {
        let a = DamageRect::new(10, 10, 5, 5);
        let empty = DamageRect::new(0, 0, 0, 0);
        assert_eq!(a.union(empty), a);
        assert_eq!(empty.union(a), a);
    }

    #[test]
    fn clamp_drops_rects_outside_the_surface() {
        let r = DamageRect::new(200, 0, 10, 10);
        assert_eq!(r.clamp_to(100, 100), None);
        let r = DamageRect::new(95, 95, 20, 20);
        assert_eq!(r.clamp_to(100, 100), Some(DamageRect::new(95, 95, 5, 5)));
    }

    #[test]
    fn damage_set_stays_bounded_and_never_loses_coverage() {
        // The guarantee is not "collapses to exactly one rect" — the set
        // collapses at the budget and is then free to grow again — it is that
        // the rect count is bounded and nothing pushed is ever dropped.
        let mut s = DamageSet::new();
        let pushed: Vec<DamageRect> =
            (0..(MAX_DAMAGE_RECTS as u32 * 3)).map(|i| DamageRect::new(i, i, 1, 1)).collect();
        for r in &pushed {
            s.push(*r);
            assert!(s.rects().len() <= MAX_DAMAGE_RECTS, "budget exceeded: {s:?}");
        }
        // Coverage: every pushed rect lies inside the set's own bounding box,
        // and the collapse widened rather than discarded.
        let mut bbox = DamageRect::new(0, 0, 0, 0);
        for r in s.rects() {
            bbox = bbox.union(*r);
        }
        for r in &pushed {
            assert!(
                r.x >= bbox.x
                    && r.y >= bbox.y
                    && r.x + r.width <= bbox.x + bbox.width
                    && r.y + r.height <= bbox.y + bbox.height,
                "{r:?} escaped {bbox:?}"
            );
        }
    }

    #[test]
    fn damage_set_collapses_at_the_budget() {
        let mut s = DamageSet::new();
        for i in 0..MAX_DAMAGE_RECTS as u32 {
            s.push(DamageRect::new(i, i, 1, 1));
        }
        assert_eq!(s.rects().len(), MAX_DAMAGE_RECTS);
        s.push(DamageRect::new(100, 100, 1, 1));
        assert_eq!(s.rects().len(), 1, "the budget-exceeding push collapses the set");
        assert_eq!(s.rects()[0], DamageRect::new(0, 0, 101, 101));
    }

    #[test]
    fn empty_rects_are_never_stored() {
        let mut s = DamageSet::new();
        s.push(DamageRect::new(3, 3, 0, 9));
        assert!(s.is_empty());
    }

    // -- randomized sweep: the invariant that catches smearing ---------------

    /// A modelled framebuffer: each cell holds the render number that last
    /// wrote it. A partial repaint driven by the reported age must leave every
    /// cell equal to a full repaint's reference — that is exactly "no smear".
    #[test]
    fn randomized_partial_repaint_matches_a_full_repaint() {
        const W: u32 = 16;
        const H: u32 = 12;

        let mut state: u64 = 0x243f_6a88_85a3_08d3;
        let mut next = |n: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % n
        };

        // `truth[t]` is the reference framebuffer content after render t: every
        // cell holds the last render that touched it.
        let mut truth: Vec<Vec<u64>> = vec![vec![u64::MAX; (W * H) as usize]];
        // The modelled VMO buffers, and softbuffer's CPU vector.
        let mut vmo: Vec<Vec<u64>> = vec![vec![u64::MAX; (W * H) as usize]; POOL];
        let mut cpu: Vec<u64> = vec![u64::MAX; (W * H) as usize];

        let mut h = BufferHistory::new(POOL);

        for render in 0..2_000u64 {
            // Random damage for this frame, in physical pixels.
            let mut frame = DamageSet::new();
            let count = next(3) + 1;
            for _ in 0..count {
                let x = next(W as u64) as u32;
                let y = next(H as u64) as u32;
                let w = (next(4) + 1) as u32;
                let hgt = (next(4) + 1) as u32;
                if let Some(c) = DamageRect::new(x, y, w, hgt).clamp_to(W, H) {
                    frame.push(c);
                }
            }

            // Reference: apply this frame's damage on top of the last truth.
            let mut current = truth.last().unwrap().clone();
            for r in frame.rects() {
                for yy in r.y..r.y + r.height {
                    for xx in r.x..r.x + r.width {
                        current[(yy * W + xx) as usize] = render;
                    }
                }
            }
            truth.push(current);

            // Pick a target the way the runtime would.
            let index = (next(POOL as u64)) as usize;
            let target = match next(6) {
                0 => RenderTarget::Dropped,
                1..=3 => RenderTarget::Direct { index },
                _ => RenderTarget::Copied { index },
            };

            // -- the render itself, driven by the age we report --------------
            let render_slot = match target {
                RenderTarget::Direct { index } => Slot::Vmo(index),
                _ => Slot::Cpu,
            };
            let age = h.age(render_slot);
            let dst: &mut Vec<u64> = match render_slot {
                Slot::Vmo(i) => &mut vmo[i],
                Slot::Cpu => &mut cpu,
            };
            // iced repaints the cells that differ between the baseline it is
            // told the buffer holds and the current frame; age 0 means it has
            // no baseline and repaints everything.
            if age == 0 {
                dst.copy_from_slice(&truth[(render + 1) as usize]);
            } else {
                let baseline = &truth[(render + 1 - age as u64) as usize];
                let now = &truth[(render + 1) as usize];
                for i in 0..dst.len() {
                    if baseline[i] != now[i] {
                        dst[i] = now[i];
                    }
                }
            }

            // -- commit, and perform the bounded copy ------------------------
            let copy = h.on_present(target, Some(&frame));
            if let RenderTarget::Copied { index } = target {
                let src = cpu.clone();
                match copy {
                    None => vmo[index].copy_from_slice(&src),
                    Some(set) => {
                        for r in set.rects() {
                            for yy in r.y..r.y + r.height {
                                for xx in r.x..r.x + r.width {
                                    let i = (yy * W + xx) as usize;
                                    vmo[index][i] = src[i];
                                }
                            }
                        }
                    }
                }
                // A copied frame is what reaches the screen: it must be exact.
                assert_eq!(
                    vmo[index],
                    truth[(render + 1) as usize],
                    "smear on copy path at render {render}"
                );
            }
            if let RenderTarget::Direct { index } = target {
                assert_eq!(
                    vmo[index],
                    truth[(render + 1) as usize],
                    "smear on zero-copy path at render {render}"
                );
            }
        }
    }

    // -- bounded copy geometry (design §6.5) --------------------------------

    /// Model a VMO with `stride` bytes per row and run the segments into it.
    fn apply(segments: &[CopySegment], src: &[u8], dst: &mut [u8]) {
        for seg in segments {
            dst[seg.dst..seg.dst + seg.len].copy_from_slice(&src[seg.src..seg.src + seg.len]);
        }
    }

    fn checkerboard(width: u32, height: u32) -> Vec<u8> {
        (0..(width * height * 4)).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn full_damage_matches_a_full_copy_at_any_stride() {
        for stride_pad in [0usize, 4, 60] {
            let (w, h) = (7u32, 5u32);
            let stride = (w as usize * 4) + stride_pad;
            let src = checkerboard(w, h);
            let mut a = vec![0u8; stride * h as usize];
            let mut b = vec![0u8; stride * h as usize];
            apply(&copy_segments(w, h, stride, None), &src, &mut a);
            apply(&copy_segments(w, h, stride, Some(&DamageSet::full(w, h))), &src, &mut b);
            assert_eq!(a, b, "stride pad {stride_pad}");
        }
    }

    #[test]
    fn empty_damage_copies_nothing() {
        let (w, h) = (7u32, 5u32);
        let stride = w as usize * 4 + 12;
        assert!(copy_segments(w, h, stride, Some(&DamageSet::new())).is_empty());
    }

    #[test]
    fn a_damaged_rect_copies_exactly_its_own_rows_and_columns() {
        let (w, h) = (8u32, 6u32);
        let stride = w as usize * 4 + 8;
        let src = checkerboard(w, h);
        let mut dst = vec![0xAAu8; stride * h as usize];
        let mut damage = DamageSet::new();
        damage.push(DamageRect::new(2, 1, 3, 2));
        apply(&copy_segments(w, h, stride, Some(&damage)), &src, &mut dst);

        for y in 0..h as usize {
            for x in 0..w as usize {
                let off = y * stride + x * 4;
                let inside = (1..3).contains(&y) && (2..5).contains(&x);
                let expected: &[u8] =
                    if inside { &src[y * w as usize * 4 + x * 4..][..4] } else { &[0xAA; 4] };
                assert_eq!(&dst[off..off + 4], expected, "pixel ({x},{y})");
            }
        }
    }

    #[test]
    fn out_of_range_damage_is_clamped_not_trusted() {
        let (w, h) = (4u32, 4u32);
        let stride = w as usize * 4;
        let mut damage = DamageSet::new();
        damage.push(DamageRect::new(3, 3, 1000, 1000));
        damage.push(DamageRect::new(99, 0, 4, 4));
        let segs = copy_segments(w, h, stride, Some(&damage));
        let limit = stride * h as usize;
        for seg in &segs {
            assert!(seg.src + seg.len <= limit, "{seg:?} escapes the source");
            assert!(seg.dst + seg.len <= limit, "{seg:?} escapes the VMO");
        }
        assert_eq!(segs.len(), 1, "the wholly out-of-range rect is dropped");
    }

    #[test]
    fn a_frame_rendered_at_an_older_size_copies_at_its_own_row_width() {
        // The B16c defect the operator's second live-resize pass found: the
        // copy path took its source row width from the surface's *current*
        // logical size, but the frame in hand was rendered at whatever the size
        // was when the rasterizer started. Every frame that raced a resize
        // failed with `pixel count != expected` and was thrown away -- the log
        // showed hundreds, and the blank strips were them.
        //
        // The source is packed at the size it was rendered at; only the
        // destination stride belongs to the surface.
        let (rendered_w, rendered_h) = (6u32, 4u32);
        let stride = 10 * 4; // an envelope wider than this frame
        let src = checkerboard(rendered_w, rendered_h);
        let mut dst = vec![0u8; stride * rendered_h as usize];
        apply(&copy_segments(rendered_w, rendered_h, stride, None), &src, &mut dst);

        for y in 0..rendered_h as usize {
            for x in 0..rendered_w as usize {
                let got = &dst[y * stride + x * 4..][..4];
                let want = &src[(y * rendered_w as usize + x) * 4..][..4];
                assert_eq!(got, want, "pixel ({x},{y}) sheared");
            }
        }
    }

    #[test]
    fn overlapping_rects_are_allowed_and_idempotent() {
        let (w, h) = (6u32, 4u32);
        let stride = w as usize * 4;
        let src = checkerboard(w, h);
        let mut once = vec![0u8; stride * h as usize];
        let mut twice = vec![0u8; stride * h as usize];
        let mut a = DamageSet::new();
        a.push(DamageRect::new(1, 1, 3, 2));
        let mut b = a.clone();
        b.push(DamageRect::new(2, 1, 3, 2));
        apply(&copy_segments(w, h, stride, Some(&a)), &src, &mut once);
        apply(&copy_segments(w, h, stride, Some(&b)), &src, &mut twice);
        // The overlap is copied twice; a memcpy is idempotent, so the only
        // difference is the extra column b covers.
        assert_ne!(once, twice);
        apply(&copy_segments(w, h, stride, Some(&b)), &src, &mut twice);
        let mut reference = vec![0u8; stride * h as usize];
        apply(&copy_segments(w, h, stride, Some(&b)), &src, &mut reference);
        assert_eq!(twice, reference);
    }

    #[test]
    fn stats_split_full_from_partial() {
        let mut s = DamageStats::default();
        s.record_full(1000, 100);
        s.record_partial(10, 5);
        s.record_partial(10, 5);
        assert_eq!(s.full_frames, 1);
        assert_eq!(s.partial_frames, 2);
        assert_eq!(s.bytes_copied, 1020);
        assert_eq!(s.damaged_pixels, 110);
    }
}
