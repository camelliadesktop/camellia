# D1 — Animation framework (present-synced tween engine)

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D1**. Depends: B3, B4
(done), C0 (perceptual alpha). Consumers: D2/D4
([d2_d4_window_transitions.md](d2_d4_window_transitions.md)), D3, D5, C5's
crossfade, D6 (reduced motion), D7 (shared clock).

## 1. Goals & Non-Goals

**Goals**

- A reusable, unit-testable tween engine driving per-window Flatland
  transform ops (`SetTranslation` / `SetScale` / `SetOpacity`) — **clocked
  off the predicted presentation times in
  `OnNextFrameBegin.future_presentation_infos`, never `Instant::now()`** —
  so motion is frame-rate-independent and judder-free.
- Cancel/retarget cleanly mid-flight (a new target retargets from the
  *current animated value*, no snap); animations coalesce into B4's
  present pipeline (an active animation = a standing redraw source that
  self-terminates).
- **Reuse, don't port (decision 2026-07-26, verified):** easing and
  interpolation come from the **vendored `lilt 0.8.1`** crate — the same
  engine the cosmic iced fork's `iced_core::animation` wraps. lilt's
  `AnimationTime` trait is already implemented for **`f32`**
  (traits.rs:12, verified), so presentation-time-in-seconds drives it
  directly. cosmic-time (widget-layer) and cosmic-comp's animations (GPL)
  are not used — see the roadmap Q&A record.

**Non-Goals**

- No specific transitions (D2/D4/D5 define what animates). No client-side
  animation (apps animate via iced; this is compositor motion only). No
  new wakeup source — see §3.2, the frame loop is the clock.

## 2. Architecture

```
render/animate.rs (pure — lilt + camellia glue, no Fuchsia deps)

  AnimClock: presentation-ns → f32 seconds since an epoch captured at
    WM start (f64 ns → f32 s keeps precision for years of uptime; epoch-
    relative, unit-tested against drift)

  Property  = Translation(Vec2) | Scale(Vec2) | Opacity(f32/*perceptual*/)
  AnimId    = (TileId, PropertyKind)          // one live tween per property
  Tweener:
    animations: HashMap<AnimId, Animated<f32, f32>>   // lilt core, per axis
    start(id, from, to, style)   // style: easing + duration (+ delay)
    retarget(id, new_to, at)     // lilt `go`-semantics: continues from the
                                 // in-flight value — the no-snap guarantee
    cancel(id) / cancel_window(tile)
    tick(at: f32) -> Vec<(AnimId, f32 /*current*/, bool /*done*/)>
    is_idle() -> bool

wm.rs integration (thin adapter):
  1. sources call start/retarget (D2/D4/D5, C5 crossfade, D3) and
     queue_present() once
  2. in apply_present_decision (the B4 frame build):
       at = AnimClock::from(pick_present_time(...))   // THE clock rule
       for (id, value, done) in tweener.tick(at):
          emit the Flatland op via the existing no-op-guarded setters
          (chrome_tile set_position/set_opacity/set_scale — verified B5
          seams); Opacity values pass through C0's
          perceptual_to_linear_alpha at this single point
  3. after tick: if !tweener.is_idle() → queue_present() again
     (the standing-redraw property: animations ride the credit loop,
     one present per frame while animating, 0 when idle — B4/A10
     invariants preserved by construction)
```

**Reduced motion (D6 hook, built now):** a `MotionScale` config value
(1.0 normal, 0.0 = instant-jump) multiplies durations at `start()` — D6
becomes a TOML flag flip.

## 3. Design decisions

1. **lilt `Animated<f32, f32>` per scalar axis** (a Vec2 = two tweens
   sharing one style): keeps the lilt surface minimal and interpolation
   trivial; retarget semantics come free and are the hard part to hand-roll
   correctly.
2. **The clock is the *chosen present time*, not "now":** every frame of a
   tween is evaluated at the timestamp Scenic will display it —
   the judder-free macOS detail the roadmap demands. Under credit
   starvation frames are skipped, and the next frame evaluates at *its*
   display time — animations lose no wall-time accuracy, they just drop
   intermediate frames (correct behavior). **B4's frame gate (close-out
   §7.6, 2026-07-26) is the pacing guarantee this rides on:** the scheduler
   now enforces ≤1 present per `OnNextFrameBegin`, so a tween ticks exactly
   once per displayed frame by construction — banked credits can no longer
   cause double-ticks with identical presentation times (the pre-fix
   burst-of-5 behavior would have made animations evaluate 5× per refresh
   and discard 4).
3. **One tween per (window, property):** a second `start` on the same key
   is a retarget — this rule is what makes interruption (user grabs a
   window mid-open-animation) well-defined; D3's grab handler simply
   cancels Translation tweens for the grabbed window.
4. **Perceptual opacity at one point** (C0 decision 4): sources express
   opacity perceptually; the adapter converts at emission. Unit-pinned.
5. **Done-signal delivery:** `tick` reports completion; the adapter routes
   it back to the source (e.g. D2's close-animation → actually dismiss the
   viewport on done). Completion at `value == to` exactly — lilt clamps.

## 4. API & Protocol / 6. Security

No FIDL, no manifests. BUILD.gn: `camellia_wm` gains the (already-vendored)
`lilt` dep — no policy-gate work. TOML: `[animations] enabled`,
`duration_scale`, per-transition styles land with D2. Security: none.

## 5. Performance Impact Assessment

- Per animated frame: O(active tweens) f32 math + no-op-guarded Flatland
  setters; zero heap allocations in `tick` (pre-sized reusable output Vec).
- Idle cost zero (`is_idle` short-circuits; no timers — the credit loop is
  the only driver, so a WM with no animations behaves byte-identically to
  today, preserving 0 presents/s).
- Budget: with 10 windows animating (workspace switch), tick + emission
  must stay ≪ 1 ms (trace span `camellia:animate_tick`; H6 scenario).

## 7. Automated testing instructions

`fx test camellia_wm_tests --test-filter animate` (pure, off-device):

1. Clock: ns→f32 mapping is monotonic and drift-bounded (< 1 ms error
   after 30 days of simulated uptime — pins the f64 intermediate).
2. Determinism: identical (start, tick-times) sequences yield identical
   values — and tick times are *arbitrary* (jittered, skipped frames):
   value depends only on `at`, never on tick count (the
   frame-rate-independence property, tested with 60 Hz vs 22 Hz vs random
   tick trains hitting the same endpoints).
3. Retarget continuity: retarget mid-flight → value stream is continuous
   (no discontinuity > per-tick delta) and settles at the new target.
4. Cancel: cancel leaves the last emitted value (no snap-back);
   cancel_window clears all three properties.
5. Completion: exactly one `done=true` per tween, at exactly `to`;
   `is_idle` true afterwards (the standing-redraw termination guarantee —
   composed with a mock B4 loop: N-frame animation produces exactly N
   queue_present cycles then silence).
6. MotionScale 0.0: start → first tick reports done at `to` (reduced-motion
   contract).
7. Perceptual emission: an Opacity tween's emitted values equal
   `perceptual_to_linear_alpha(lilt value)` (C0 composition pin).

On-FEMU QA: lands with D2 (nothing visible until a transition uses it);
the D2 checklist covers visual *correctness*, and B7's `input_to_present`
histograms + the `animate_tick` trace span bound the cost. **Smoothness is
not judgeable on FEMU** (B4 §7.7: Scenic's frame signal runs at ~11 Hz for
full-screen scenes under software compositing — animations will be correct
but visibly steppy there); the smoothness acceptance runs on the NUC
(H0a). The frame-rate-independence tests (§7.2) are what guarantee the
same animation is fluid at 60 Hz without re-verification.

## 8. Close-out (2026-08-23) — built, unit-tested, QA deferred to D2

Landed as `camellia_wm/src/render/animate.rs` (pure engine, 16 tests) plus a
thin adapter in `wm.rs`. 280/280 `camellia_wm_tests` pass.

### 8.1 What is wired

- **`render/animate.rs`** — `Timestamp`, `PropertyKind`, `AnimId`, `Style`,
  `Tick`, `Tweener` (`start` / `retarget` / `cancel` / `cancel_window` /
  `tick` / `is_idle`). No Fuchsia types, no clock read.
- **`wm.rs::build_frame`** — the frame-build hook, called at the top of
  `apply_present_decision`'s `PresentNow` arm with
  `requested_presentation_time`. It runs D7's deferred drag first, then
  `tick_animations`. Placed *before* the release-fence sweep, because a tween
  can swap a chrome tile's buffer.
- **`wm.rs::emit_animated_property`** — the single emission point, through B5's
  no-op-guarded `chrome_tile` setters. Opacity passes through
  `perceptual_to_linear_alpha` here and nowhere else (C0 decision 4).
- **`wm.rs::animate_property`** — the source-facing seam D2/D4/D5 call.
- **`[animations] duration_scale`** in `camellia.toml`, live-reloadable.
  `enabled = false` is exactly `duration_scale = 0.0`.

### 8.2 Four deviations from §2/§3, all deliberate

1. **The clock is `Timestamp(i64 ns)`, not `f32` seconds since an epoch.**
   §2 sketched "f64 ns -> f32 s, epoch-relative, unit-tested against drift",
   and §7.1 asked for < 1 ms of error after 30 days of uptime. Those two are
   not simultaneously satisfiable: an `f32` holding 30 days of seconds
   (2.6e6) has a quantum of ~0.25 s, so every animation would freeze. lilt's
   `AnimationTime` only ever needs *differences*, so the newtype does the
   subtraction in `i64` and narrows only the delta — exact at any uptime.
   `clock_is_drift_free_after_long_uptime` pins it out to ten years. The unit
   handed to lilt is **milliseconds**, matching its `duration_ms` settings
   rather than the doc's seconds.
2. **`tick` fills a caller-owned `&mut Vec<Tick>`** instead of returning one.
   §5 promises zero heap allocations per animated frame, which a returned
   `Vec` cannot deliver; `wm.rs` owns the buffer across frames and
   `tick_reuses_the_output_buffer` pins that it never regrows.
3. **`PropertyKind` is per-axis** (`TranslateX`/`TranslateY`/`ScaleX`/`ScaleY`/
   `Opacity`) rather than `Translation(Vec2)`. §3.1 already decided a Vec2 is
   two tweens sharing a style; naming the axes directly removes the
   intermediate type and makes "animate X but not Y" expressible.
4. **lilt is 0.8.2, not 0.8.1** — the version already vendored as a libcosmic
   transitive dep, so no new vendoring. It needed promoting to a direct
   `Cargo.toml` dep to get a public `group("lilt")` GN target;
   `fx update-rustc-third-party` was run to confirm that, and it emitted the
   two group stanzas plus a single `Cargo.lock` line and nothing else. See the
   worked example in `third_party_patches/README.md`.

### 8.3 What is deliberately not here

**No consumer.** As §7 anticipated, nothing animates yet: the transitions are
D2 (open/close/minimize), D4 (focus), D5 (workspaces) and C5's crossfade, and
each is now a call to `animate_property` and nothing more. `animate_property`
carries `#[allow(dead_code)]` until the first of them lands.

Consequently there is **no FEMU QA for D1 on its own** — there is nothing to
look at. The visual acceptance runs with D2, and the smoothness acceptance on
the NUC (H0a), because FEMU's ~11 Hz frame signal makes any animation
correct-but-steppy there (B4 close-out §7.7). The frame-rate-independence test
(`value_depends_only_on_time_not_tick_count`, exercising 60 Hz / 22 Hz /
jittered tick trains against the same endpoint) is what makes that deferral
safe: the same tween is fluid at 60 Hz without re-verification.

### 8.4 The invariants the tests pin

`is_idle` gating in `tick_animations` is what preserves A10's "0 presents/s
when idle": a live tween re-arms the present pipeline, the last frame of an
animation does not, and `animation_drives_a_bounded_number_of_frames_then_stops`
pins that a 100 ms tween produces ~7 frames at 60 Hz and then silence.
`completion_reports_once_at_the_target_then_idles` pins exactly one `done`,
landing exactly on the target rather than wherever the easing curve evaluates
a hair past 1.0. `restart_on_a_live_tween_does_not_snap_to_from` and
`retarget_is_continuous_and_settles_on_the_new_target` pin the no-snap
guarantee that makes interruption well-defined — including the harshest case,
a mid-flight reversal.
