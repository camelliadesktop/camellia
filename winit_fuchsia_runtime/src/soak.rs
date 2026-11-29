// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Hands-off liveness / buffer-leak soak driver (ROADMAP A10, step 4).
//!
//! This module is compiled **only** when the `liveness_soak` feature is enabled
//! (GN build arg `camellia_liveness_soak=true`), so it is entirely absent from
//! normal app builds. When present, `spawn` starts a background task that:
//!
//! 1. drives the app through a scripted **idle/burst** schedule for minutes by
//!    injecting real winit keyboard events on the same path a physical key takes
//!    (`inject_window_event` → cosmic's `event::listen()` subscription → model
//!    update → redraw → present) — faithful to the B10 failure mode, and needing
//!    **no host key synthesis** (so it sidesteps every FEMU input quirk); and
//! 2. after every phase snapshots the pure [`crate::metrics::PoolAccounting`]
//!    from the shared surface and asserts the A10 invariants, logging a per-cycle
//!    line and a final PASS/FAIL.
//!
//! Because every produced frame reserves exactly one buffer (`mark_acquired`),
//! the cumulative `acquires` counter is a faithful proxy for "frames presented":
//! it must **advance during a burst** (liveness), stay **flat during idle**
//! (idle → 0 fps), and `in_use` must stay bounded with `high_water <= pool_size`
//! throughout — settling to exactly `1` at idle (the on-screen frame, whose
//! release fence is only armed by the next present) rather than `0` (no leak).
//! All three A10 acceptance criteria are checked from the accounting alone, so
//! the driver needs only the shared surface.

use crate::surface::FuchsiaSurface;
use std::sync::{Arc, Mutex};

use winit_core::event::{ElementState, KeyEvent, WindowEvent};
use winit_core::keyboard::{Key, KeyLocation, NativeKeyCode, PhysicalKey};

// Soak schedule. Defaults to ~30 cycles * ~9 s ≈ 4.5 minutes.
const CYCLES: u32 = 30;
const BURST_KEYS: u32 = 40;
const BURST_INTERVAL_MS: i64 = 50; // ~2 s of keys per burst
const SETTLE_MS: i64 = 750; // let the last burst frame drain before sampling
const IDLE_SETTLE_MS: i64 = 2_000; // quiesce before the idle-flatness window
const IDLE_WINDOW_MS: i64 = 2_000; // window over which idle must show 0 new frames

#[derive(Clone, Copy, Debug)]
struct Snap {
    acquires: u64,
    releases: u64,
    in_use: usize,
    high_water: usize,
    pool_size: usize,
}

fn snapshot(surface: &Arc<Mutex<FuchsiaSurface>>) -> Snap {
    let s = surface.lock().unwrap();
    let a = &s.accounting;
    Snap {
        acquires: a.acquires,
        releases: a.releases,
        in_use: a.in_use,
        high_water: a.high_water,
        pool_size: a.pool_size,
    }
}

async fn sleep_ms(ms: i64) {
    fuchsia_async::Timer::new(fuchsia_async::MonotonicInstant::after(
        zx::MonotonicDuration::from_millis(ms),
    ))
    .await;
}

/// Inject a press+release of a single character key ("=" increments the counter,
/// "-" decrements it). Mirrors the real keyboard path in `input.rs`, including
/// `text` / `text_with_all_modifiers` so cosmic/iced inserts the character.
fn tap_char(koid: u64, ch: &str) {
    let key = Key::Character(smol_str::SmolStr::new(ch));
    for state in [ElementState::Pressed, ElementState::Released] {
        winit_fuchsia::inject_window_event(
            koid,
            WindowEvent::KeyboardInput {
                device_id: None,
                event: KeyEvent {
                    physical_key: PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
                    logical_key: key.clone(),
                    text: Some(smol_str::SmolStr::new(ch)),
                    location: KeyLocation::Standard,
                    state,
                    repeat: false,
                    text_with_all_modifiers: Some(smol_str::SmolStr::new(ch)),
                    key_without_modifiers: key.clone(),
                },
                is_synthetic: false,
            },
        );
    }
}

/// Start the soak in the background. Runs on the worker executor alongside the
/// present loop; both are cooperatively scheduled and the soak only holds the
/// surface lock for brief snapshots.
pub fn spawn(scope: &fuchsia_async::ScopeHandle, koid: u64, surface: Arc<Mutex<FuchsiaSurface>>) {
    // DEBT14: the window's scope -- the soak ends with the window it soaks.
    scope.spawn_local(async move {
        run(koid, surface).await;
    });
}

async fn run(koid: u64, surface: Arc<Mutex<FuchsiaSurface>>) {
    log::info!("A10 soak: starting ({} cycles, ~{} s)", CYCLES, CYCLES * 9);
    // Let the window reach its first painted frame before we start.
    sleep_ms(3_000).await;

    let mut failures: u32 = 0;
    let mut peak_high_water: usize = 0;

    for cycle in 0..CYCLES {
        let base = snapshot(&surface);

        // --- BURST: alternate +/- so the counter stays bounded. ---
        for i in 0..BURST_KEYS {
            tap_char(koid, if i % 2 == 0 { "=" } else { "-" });
            sleep_ms(BURST_INTERVAL_MS).await;
        }
        sleep_ms(SETTLE_MS).await;
        let after_burst = snapshot(&surface);
        peak_high_water = peak_high_water.max(after_burst.high_water);

        // (acceptance 1) input drove presents: acquires advanced.
        if after_burst.acquires <= base.acquires {
            failures += 1;
            log::error!(
                "A10 soak cycle {cycle}: LIVENESS FAIL — no frames during burst \
                 (acquires {} -> {})",
                base.acquires,
                after_burst.acquires
            );
        }
        // (acceptance 3) no leak: bounded pool and balanced accounting.
        if after_burst.high_water > after_burst.pool_size {
            failures += 1;
            log::error!(
                "A10 soak cycle {cycle}: BOUND FAIL — high_water {} > pool_size {}",
                after_burst.high_water,
                after_burst.pool_size
            );
        }
        if after_burst.acquires.wrapping_sub(after_burst.releases) != after_burst.in_use as u64 {
            failures += 1;
            log::error!(
                "A10 soak cycle {cycle}: BALANCE FAIL — acquires {} - releases {} != in_use {}",
                after_burst.acquires,
                after_burst.releases,
                after_burst.in_use
            );
        }

        // --- IDLE: no input; must fall to 0 fps and return the pool to baseline. ---
        sleep_ms(IDLE_SETTLE_MS).await;
        let idle_a = snapshot(&surface);
        sleep_ms(IDLE_WINDOW_MS).await;
        let idle_b = snapshot(&surface);

        // (acceptance 2) idle steady-state is 0 presents/s: no new frames.
        if idle_b.acquires != idle_a.acquires {
            failures += 1;
            log::error!(
                "A10 soak cycle {cycle}: IDLE FAIL — {} frames produced while idle \
                 (acquires {} -> {})",
                idle_b.acquires - idle_a.acquires,
                idle_a.acquires,
                idle_b.acquires
            );
        }
        // (acceptance 3) pool does not grow at idle. Note: at idle exactly ONE
        // buffer is legitimately retained — the on-screen frame. `present_direct`
        // arms a buffer's release fence on the *next* present (it passes the
        // *previous* buffer's fence), so the last-presented buffer is held until a
        // subsequent present that never comes at idle. So in_use == 1 is the
        // healthy resting state; a leak would be in_use climbing and staying > 1
        // with nothing in flight.
        if idle_b.in_use > 1 {
            failures += 1;
            log::error!(
                "A10 soak cycle {cycle}: IDLE LEAK — in_use {} > 1 at idle (only the \
                 on-screen frame should be retained)",
                idle_b.in_use
            );
        }

        log::info!(
            "A10 soak cycle {cycle}/{CYCLES}: OK burst_frames={} idle_frames={} \
             in_use={} high_water={}/{}",
            after_burst.acquires - base.acquires,
            idle_b.acquires - idle_a.acquires,
            idle_b.in_use,
            after_burst.high_water,
            after_burst.pool_size
        );
    }

    if failures == 0 {
        log::info!(
            "A10 soak: PASS — {} cycles, peak high_water {}/pool, no leak, idle to 0 fps",
            CYCLES,
            peak_high_water
        );
    } else {
        log::error!(
            "A10 soak: FAIL — {} invariant violation(s) across {} cycles",
            failures,
            CYCLES
        );
    }
}
