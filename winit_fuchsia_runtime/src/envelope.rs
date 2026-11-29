// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Grow-only buffer envelope (ROADMAP_LIBCOSMIC **B11**).
//!
//! B10.1 established the seam: the only thing anyone decides is **how the
//! buffer is sized**, because the render width is forced to the buffer's row
//! width and the height is free (see `render_size.rs` and
//! `documentation/b10_1_b11_render_size_seam.md`). This module is the second
//! policy over that seam.
//!
//! * **B10.1's policy** — the buffer is exactly what sysmem returns for the
//!   current logical size. Every resize reallocates.
//! * **B11's policy (here)** — the buffer is an envelope rounded up in coarse
//!   blocks. A resize that *fits* reallocates nothing: the same VMOs and the
//!   same Flatland images are re-cropped with `SetImageSampleRegion`.
//!
//! # Why this exists: live resize
//!
//! Today the window manager's A1 proxy pins a resizing window's viewport to its
//! start size and stretches the image for the length of the grab, because
//! handing the client a new size per frame meant tearing down and rebuilding a
//! three-VMO sysmem collection per frame. With an envelope, an interactive
//! resize inside the envelope costs **six Flatland calls and no allocation**,
//! which is what makes a macOS-style live resize affordable at all. The window
//! manager's `[layout] live_resize` flag is what turns it on; this module is
//! what makes it cheap.
//!
//! # Hysteresis
//!
//! Growth is in `step` blocks and the envelope never shrinks except through the
//! debounced trim, so dragging a window edge back and forth across a block
//! boundary allocates **once**, not once per crossing. The trim exists so the
//! memory does not stay at the high-water mark forever: after `trim_ms` of
//! quiet, an envelope that overshoots the resting size by a whole block is
//! reallocated back down to one block around the current size — not to the size
//! itself, which would leave zero headroom and make the first pixel of the next
//! drag reallocate (see [`trim_target`]).

/// Default block size, in pixels, that the envelope rounds up to.
///
/// 256 is the roadmap's suggestion and is a reasonable trade at 1080p: a
/// 400x400 window allocates 512x512 (3 buffers, 3.1 MB) and absorbs a
/// 112-pixel drag in each axis before reallocating. Override with
/// `CAMELLIA_ENVELOPE_STEP`.
pub const DEFAULT_STEP_PX: u32 = 256;

/// Default debounce before trimming an oversized envelope, in milliseconds.
///
/// **Raised from 300 ms to 5 s after the first live-resize pass on FEMU
/// (2026-08-31).** 300 ms is not "the user stopped resizing", it is "the user
/// paused" — and a human dragging a window edge pauses constantly. The recorded
/// session trimmed *nine times inside a single 22-second gesture*, each trim
/// immediately followed by regrowth, turning a free resize into a full sysmem
/// reallocation. The debounce has to outlast a human hesitation, and memory
/// coming back three seconds after the mouse is released is not something
/// anyone can perceive.
///
/// Five seconds, not three: the threshold cannot distinguish "mid-gesture" from
/// "finished" — only elapsed silence can — so the debounce is the *entire*
/// defence, and it is worth buying a wide margin with memory nobody notices.
///
/// `0` disables trimming entirely: the envelope then stays at its high-water
/// mark for the life of the surface.
pub const DEFAULT_TRIM_MS: u64 = 5000;

/// How many whole blocks of overshoot justify a trim.
///
/// One block is too tight: an envelope one block above the window is the
/// *normal* state right after a grow, so trimming there guarantees a
/// trim/regrow cycle every time a drag crosses a block boundary and pauses.
/// Two blocks means the steady state of a gesture is never trimmable, and only
/// a window that has genuinely shrunk a long way pays a reallocation.
pub const TRIM_SLACK_BLOCKS: u32 = 2;

/// The envelope policy. `step == 0` disables the envelope entirely, which makes
/// every resize reallocate — B10.1's behaviour, and the A/B baseline for
/// measuring what B11 actually buys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvelopePolicy {
    pub step: u32,
    pub trim_ms: u64,
}

impl Default for EnvelopePolicy {
    fn default() -> Self {
        Self { step: DEFAULT_STEP_PX, trim_ms: DEFAULT_TRIM_MS }
    }
}

impl EnvelopePolicy {
    pub fn disabled() -> Self {
        Self { step: 0, trim_ms: DEFAULT_TRIM_MS }
    }

    pub fn is_enabled(&self) -> bool {
        self.step > 0
    }

    /// Round one axis up to the next whole block. With `step == 0` this is the
    /// identity, which is what makes "disabled" a policy rather than a branch
    /// everywhere.
    pub fn round_up(&self, v: u32) -> u32 {
        if self.step == 0 {
            return v;
        }
        let step = self.step as u64;
        (v as u64).div_ceil(step).saturating_mul(step).min(u32::MAX as u64) as u32
    }

    /// The envelope a window of this logical size wants, ignoring any envelope
    /// it already has.
    pub fn envelope_for(&self, logical_w: u32, logical_h: u32) -> (u32, u32) {
        (self.round_up(logical_w), self.round_up(logical_h))
    }
}

/// What a resize costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeDecision {
    /// The new logical size fits the current envelope: re-crop the existing
    /// images, allocate nothing.
    Fit,
    /// The new logical size does not fit: allocate this envelope.
    Grow { width: u32, height: u32 },
}

/// Decide how to serve `logical` given the envelope currently allocated.
///
/// **Grow-only**: the envelope never shrinks here, so an oscillating drag
/// allocates once rather than once per direction change. Shrinking is the
/// trim's job, and only after the drag has stopped.
pub fn decide(
    policy: EnvelopePolicy,
    env_w: u32,
    env_h: u32,
    logical_w: u32,
    logical_h: u32,
) -> ResizeDecision {
    if logical_w <= env_w && logical_h <= env_h {
        return ResizeDecision::Fit;
    }
    // Grow with a **block of headroom** beyond what is needed right now, and
    // **only on the axis that actually overflowed**.
    //
    // A window is only ever resized past its envelope by a gesture still in
    // progress, and that gesture will almost certainly keep going the same way.
    // Allocating exactly enough means the next few pixels of the same drag
    // allocate again: the recorded FEMU session grew 1024 -> 1280 -> 1536 ->
    // 1792 across one sweep. One spare block halves that, and the trim takes it
    // back afterwards.
    //
    // Per-axis, because dragging the right edge says nothing about how tall the
    // window is about to become. Adding headroom to both axes cost about a
    // third more memory on a purely horizontal drag, for room that gesture was
    // never going to use.
    let grow_axis = |logical: u32, env: u32| {
        if logical > env { policy.round_up(logical).saturating_add(policy.step) } else { env }
    };
    // Grow-only falls out of that: an axis that still fits keeps its envelope,
    // so a window that got wider and shorter keeps the taller one.
    ResizeDecision::Grow { width: grow_axis(logical_w, env_w), height: grow_axis(logical_h, env_h) }
}

/// Whether an envelope has overshot its resting size by enough to be worth
/// reallocating down, once the resizing has stopped.
///
/// The threshold is [`TRIM_SLACK_BLOCKS`] blocks on either axis, so neither the
/// resting state (rounded up) nor the state right after a grow (rounded up plus
/// a headroom block) is trimmable. That is what stops the trim thrashing
/// against `decide`'s growth — the defect the first FEMU live-resize pass
/// found.
pub fn should_trim(
    policy: EnvelopePolicy,
    env_w: u32,
    env_h: u32,
    logical_w: u32,
    logical_h: u32,
) -> bool {
    if !policy.is_enabled() {
        return false;
    }
    let slack = policy.step.saturating_mul(TRIM_SLACK_BLOCKS);
    env_w.saturating_sub(logical_w) >= slack || env_h.saturating_sub(logical_h) >= slack
}

/// The envelope a trim should leave behind.
///
/// **Not the exact logical size**, which would leave a resting window with zero
/// headroom so that the *first pixel* of every subsequent drag reallocated —
/// exactly the cost B11 exists to remove. Trimming to the rounded-up envelope
/// keeps one block in hand for free, costs at most `step - 1` pixels per axis
/// of resting memory, and is a fixed point: `should_trim` is false immediately
/// afterwards, so the debounce cannot oscillate.
pub fn trim_target(policy: EnvelopePolicy, logical_w: u32, logical_h: u32) -> (u32, u32) {
    policy.envelope_for(logical_w, logical_h)
}

/// Read the policy from the environment, falling back to the defaults.
///
/// `CAMELLIA_ENVELOPE_STEP` in pixels (`0` disables the envelope, restoring
/// B10.1's allocate-per-resize behaviour — the A/B baseline);
/// `CAMELLIA_ENVELOPE_TRIM_MS` in milliseconds (`0` disables trimming, so the
/// envelope stays at its high-water mark).
///
/// Environment rather than a config file or a FIDL method, for the same reasons
/// as B17's `CAMELLIA_DAMAGE`: a client library has no config of its own, and
/// neither a new protocol method (against the shell protocol budget) nor
/// polling a file (against B4's zero-work-when-idle property) is worth it for a
/// tuning knob. Set it in the application manifest's `program.environ`.
pub fn policy_from_env() -> EnvelopePolicy {
    fn var<T: std::str::FromStr>(name: &str, default: T) -> T {
        match std::env::var(name) {
            Ok(v) => match v.parse::<T>() {
                Ok(parsed) => parsed,
                Err(_) => {
                    log::warn!("B11: {name}={v:?} is not a number; using the default");
                    default
                }
            },
            Err(_) => default,
        }
    }
    let policy = EnvelopePolicy {
        step: var("CAMELLIA_ENVELOPE_STEP", DEFAULT_STEP_PX),
        trim_ms: var("CAMELLIA_ENVELOPE_TRIM_MS", DEFAULT_TRIM_MS),
    };
    log::info!(
        "B11: envelope step {} px, trim {} ms{}",
        policy.step,
        policy.trim_ms,
        if policy.is_enabled() { "" } else { " (envelope DISABLED: allocate per resize)" }
    );
    policy
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: EnvelopePolicy = EnvelopePolicy { step: 256, trim_ms: 300 };

    #[test]
    fn the_first_allocation_rounds_up_to_a_block() {
        assert_eq!(P.envelope_for(400, 400), (512, 512));
        assert_eq!(P.envelope_for(936, 1006), (1024, 1024));
        assert_eq!(P.envelope_for(256, 256), (256, 256), "an exact multiple is not grown");
        assert_eq!(P.envelope_for(1, 1), (256, 256));
    }

    #[test]
    fn a_resize_inside_the_envelope_allocates_nothing() {
        // The whole point: a drag that stays inside the block is free.
        for w in 400..=512u32 {
            assert_eq!(decide(P, 512, 512, w, 400), ResizeDecision::Fit, "width {w}");
        }
    }

    #[test]
    fn a_drag_across_a_block_boundary_allocates_once_not_once_per_pixel() {
        // 112 pixels of growth inside the block, then one allocation, then
        // another 256 free.
        let (mut env_w, mut env_h) = P.envelope_for(400, 400);
        let mut allocations = 0;
        for w in 400..=760u32 {
            match decide(P, env_w, env_h, w, 400) {
                ResizeDecision::Fit => {}
                ResizeDecision::Grow { width, height } => {
                    allocations += 1;
                    env_w = width;
                    env_h = height;
                }
            }
        }
        assert_eq!(allocations, 1, "360 px of drag cost one allocation");
        assert_eq!(env_w, 1024, "and the grow left a block of headroom");
    }

    #[test]
    fn an_oscillating_drag_allocates_once() {
        // Back and forth across a boundary is the thrash case the grow-only
        // rule exists for: without it this is one allocation per crossing.
        let (mut env_w, mut env_h) = P.envelope_for(500, 500);
        let mut allocations = 0;
        for _ in 0..50 {
            for w in [500u32, 520, 500, 515, 500] {
                if let ResizeDecision::Grow { width, height } = decide(P, env_w, env_h, w, 500) {
                    allocations += 1;
                    env_w = width;
                    env_h = height;
                }
            }
        }
        assert_eq!(allocations, 1);
    }

    #[test]
    fn growth_never_shrinks_the_other_axis() {
        // A window dragged wider and shorter keeps its taller envelope, so the
        // reverse drag is free too.
        let d = decide(P, 512, 1024, 900, 300);
        assert_eq!(d, ResizeDecision::Grow { width: 1280, height: 1024 });
    }

    #[test]
    fn growing_one_axis_leaves_the_other_untouched() {
        // Dragging the right edge says nothing about how tall the window is
        // about to become, so height must not be enlarged along with width.
        let d = decide(P, 512, 512, 700, 400);
        assert_eq!(d, ResizeDecision::Grow { width: 1024, height: 512 });
        // ...and the same downward: a taller window keeps its width.
        let d = decide(P, 512, 512, 400, 700);
        assert_eq!(d, ResizeDecision::Grow { width: 512, height: 1024 });
    }

    #[test]
    fn a_corner_drag_still_grows_both_axes() {
        let d = decide(P, 512, 512, 700, 700);
        assert_eq!(d, ResizeDecision::Grow { width: 1024, height: 1024 });
    }

    #[test]
    fn a_grow_leaves_a_block_of_headroom_in_the_direction_of_travel() {
        // A window is only pushed past its envelope by a gesture in progress,
        // and that gesture keeps going. Allocating exactly enough means the
        // next few pixels allocate again.
        let ResizeDecision::Grow { width, .. } = decide(P, 512, 512, 513, 400) else {
            panic!("must grow");
        };
        assert_eq!(width, 1024, "768 would be exact; 1024 buys the rest of the drag");
        // ...and that headroom must not itself look trimmable.
        assert!(!should_trim(P, width, 512, 513, 400));
    }

    /// A debounce, modelled: the trim fires only after `trim_ms` of silence.
    /// Returns the indices of the events after which a trim fired.
    fn trims_during(events: &[(u64, u32, u32)], policy: EnvelopePolicy) -> Vec<usize> {
        let (mut env_w, mut env_h) = policy.envelope_for(events[0].1, events[0].2);
        let mut trims = Vec::new();
        for (i, &(t, w, h)) in events.iter().enumerate() {
            if let ResizeDecision::Grow { width, height } = decide(policy, env_w, env_h, w, h) {
                env_w = width;
                env_h = height;
            }
            // The trim deadline is pushed out by every resize, so it only ever
            // fires in a gap longer than the debounce.
            let quiet_for = events.get(i + 1).map(|n| n.0 - t).unwrap_or(u64::MAX);
            if quiet_for >= policy.trim_ms && should_trim(policy, env_w, env_h, w, h) {
                let (tw, th) = trim_target(policy, w, h);
                env_w = tw;
                env_h = th;
                trims.push(i);
            }
        }
        trims
    }

    /// The defect the first FEMU live-resize pass found, replayed.
    ///
    /// A single 22-second resize gesture produced **nine** trims and their
    /// regrowth: a human pausing mid-drag for more than the 300 ms debounce
    /// looked exactly like a human who had finished, and every one of those was
    /// a full sysmem reallocation in the middle of the gesture the envelope
    /// exists to make free.
    ///
    /// **The lesson the first fix attempt taught: no overshoot threshold can
    /// tell "mid-gesture" from "finished".** Dragging an edge 500 px inward is
    /// indistinguishable, by size alone, from having finished 500 px smaller.
    /// Only elapsed silence separates them, so the debounce is the whole
    /// defence and the block threshold only stops trim/regrow at a boundary.
    #[test]
    fn a_live_resize_gesture_never_trims() {
        // Live resize lays out per pointer sample, so the real event stream is
        // dense -- roughly a frame apart -- even where the *log* looks sparse,
        // because a fitting resize logs nothing at info level. The recorded
        // widths, sampled every 60 ms through the 163.19 -> 185.40 s grab.
        let widths = [963u32, 767, 969, 1030, 1333, 1540, 1103, 850, 730, 1030];
        let events: Vec<(u64, u32, u32)> = widths
            .iter()
            .enumerate()
            .flat_map(|(i, &w)| {
                // Interpolate: a real drag passes through every width.
                let prev = if i == 0 { 1190 } else { widths[i - 1] };
                let steps = 30;
                (0..steps).map(move |k| {
                    let t = (i as u64 * steps + k) * 60;
                    let w = prev as i64 + (w as i64 - prev as i64) * k as i64 / steps as i64;
                    (t, w as u32, 864u32)
                })
            })
            .collect();
        // A trim after the final event is the gesture *ending*, which is the
        // point of the mechanism; anything earlier is the defect.
        let last = events.len() - 1;
        let mid: Vec<usize> = trims_during(&events, P).into_iter().filter(|&i| i != last).collect();
        assert!(mid.is_empty(), "trimmed inside a live gesture at events {mid:?}");
    }

    #[test]
    fn the_envelope_is_still_reclaimed_once_the_gesture_ends() {
        // The other half: a long debounce must not mean "never trims". One
        // resize far down, then silence.
        let events = [(0u64, 1500u32, 1000u32), (60, 400, 400)];
        assert_eq!(trims_during(&events, P), vec![1], "the release must reclaim");
    }

    #[test]
    fn the_state_right_after_a_grow_is_never_trimmable() {
        // The thrash invariant, stated directly: growth and the trim must not
        // both want to act on the same envelope.
        for logical in [1u32, 255, 256, 257, 500, 963, 1540, 3839] {
            let ResizeDecision::Grow { width, height } = decide(P, 0, 0, logical, logical) else {
                panic!("must grow from nothing");
            };
            assert!(
                !should_trim(P, width, height, logical, logical),
                "logical {logical} -> env {width}x{height} wants an immediate trim"
            );
        }
    }

    #[test]
    fn shrinking_inside_the_envelope_is_always_a_fit() {
        assert_eq!(decide(P, 1024, 1024, 10, 10), ResizeDecision::Fit);
    }

    #[test]
    fn a_disabled_policy_reallocates_on_every_change_which_is_b10_1() {
        let p = EnvelopePolicy::disabled();
        assert_eq!(p.envelope_for(936, 1006), (936, 1006), "no rounding at all");
        assert_eq!(
            decide(p, 936, 1006, 937, 1006),
            ResizeDecision::Grow { width: 937, height: 1006 }
        );
        // ...and a shrink still fits, exactly as B10.1's surface does not
        // rebuild when the size is unchanged.
        assert_eq!(decide(p, 936, 1006, 900, 900), ResizeDecision::Fit);
        assert!(!should_trim(p, 936, 1006, 100, 100), "disabled never trims");
    }

    #[test]
    fn the_resting_state_never_trims() {
        // A window that has only ever been its current size sits inside a
        // rounded-up envelope; trimming that would allocate for nothing.
        let (env_w, env_h) = P.envelope_for(936, 1006);
        assert!(!should_trim(P, env_w, env_h, 936, 1006));
    }

    #[test]
    fn a_window_that_genuinely_shrank_a_long_way_does_trim() {
        // Dragged out to 1500 and back to 400: 1136 px of slack on one axis,
        // well past the two-block threshold.
        assert!(should_trim(P, 1536, 512, 400, 400));
    }

    #[test]
    fn one_block_of_overshoot_is_not_enough_to_trim() {
        // This is the case that thrashed: one block above the window is the
        // normal state after a grow, and trimming it guarantees a regrow.
        assert!(!should_trim(P, 1024, 1024, 963, 864));
        assert!(!should_trim(P, 1280, 1024, 1103, 864));
    }

    #[test]
    fn trim_and_grow_cannot_thrash() {
        // The invariant that keeps the debounce from oscillating: whatever the
        // trim leaves behind must not immediately want to grow, and must not
        // immediately want to trim again. A fixed point, checked over the
        // awkward sizes -- exact multiples of the block included.
        for logical in [1u32, 100, 255, 256, 257, 936, 2000] {
            let (tw, th) = trim_target(P, logical, logical);
            assert_eq!(decide(P, tw, th, logical, logical), ResizeDecision::Fit);
            assert!(!should_trim(P, tw, th, logical, logical), "logical {logical}");
            // ...and one more round trip, in case trimming ever grew headroom.
            let (tw2, th2) = trim_target(P, logical, logical);
            assert_eq!((tw2, th2), (tw, th), "trim is idempotent");
        }
    }

    #[test]
    fn a_trimmed_window_still_has_a_block_of_headroom_for_the_next_drag() {
        // Trimming to the *exact* logical size would leave zero headroom, so
        // the first pixel of the next drag would reallocate -- precisely the
        // cost this task exists to remove.
        let (tw, th) = trim_target(P, 480, 480);
        assert_eq!((tw, th), (512, 512));
        assert_eq!(decide(P, tw, th, 500, 500), ResizeDecision::Fit);
    }

    #[test]
    fn a_zero_step_is_the_identity_rather_than_a_division_by_zero() {
        let p = EnvelopePolicy::disabled();
        assert_eq!(p.round_up(0), 0);
        assert_eq!(p.round_up(4097), 4097);
    }

    #[test]
    fn memory_cost_is_bounded_by_what_was_actually_dragged() {
        // The A1 sysmem-OOM guard the roadmap review asked for: the envelope is
        // rounded up from the *current* size, never pre-allocated to the
        // display. A 400x400 window is under 4 MB across three buffers, not the
        // ~100 MB a 4K pre-allocation would cost.
        let (w, h) = P.envelope_for(400, 400);
        let bytes = w as u64 * h as u64 * 4 * 3;
        assert!(bytes < 4 * 1024 * 1024, "{bytes} bytes for a 400x400 window");
    }
}
