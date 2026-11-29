# D7 — Pointer-to-presentation-time resampling

Task: [ROADMAP_WM.md](../ROADMAP_WM.md) Epic D, **D7**. Depends: B4 (vsync
times); shares D1's clock once it exists (can land first with its own clock
read). Consumers: drag-move/resize grabs now; G4 cursor motion later.

## 1. Goals & Non-Goals

**Goals**

- Kill drag micro-jitter: pointer events arrive on the device cadence
  (uncorrelated with vsync), and today `Grab::update(px, py)` applies each
  event's position directly (verified grabs.rs:113 — per-event application).
  D7 interpolates the pointer position to the **predicted presentation
  time** of the frame being built (the Android/Flutter input-resampler
  pattern), so on-screen motion samples one uniform time base.
- Bounded, tunable, and disable-able (TOML), with measured jitter reduction
  as the acceptance.

**Non-Goals**

- No prediction beyond a short extrapolation clamp (aggressive prediction
  overshoots on direction change). No touch scrolling/fling (no such
  gesture in the WM). No client-side resampling (apps receive raw platform
  events; only WM-applied *visual* positions resample).

## 2. Architecture

```
pointer.rs pumps (mouse/touch — verified) ──► MessageInternal::Pointer*
        │ per event: push (t_event_ns, x, y) — RingBuffer<PointerSample, 8>
        ▼                                       per pointer, NEW render/resample.rs
grab active?  ── no ──► existing immediate paths (click, hover C7) unchanged
        │ yes: do NOT apply per event; mark drag dirty → queue_present()
        ▼
frame build (apply_present_decision, once per frame, B4-gated):
  t_sample = pick_present_time(...) − sample_latency_offset   (offset ≈ 5 ms,
             tunable: presentation minus device latency guess)
  (x, y) = resample(t_sample):
     bracketed → linear interpolation between the two samples
     ahead of newest → extrapolate along the last segment, clamped to
                       max_extrapolation_ns (½ frame default)
     stale (no sample within staleness window) → newest sample verbatim
  Grab::update(x, y, ws) + chrome/frame SetTranslation — one application
  per frame instead of N per frame
```

Grab begin/end anchor on raw event positions (press/release must be exact,
not resampled — off-by-a-few-px grabs feel wrong); only *motion during* the
grab resamples. The per-frame application also naturally coalesces multi-
event bursts (today N events → N model updates; after D7, N events → 1).

## 3. Design decisions

1. **Interpolation-first, clamped extrapolation** — matches Android's
   resampler; ½-frame clamp keeps direction changes honest.
2. **Apply-at-frame-build**, not a separate tick: rides B4's existing
   present pipeline, adds no wakeups, and is automatically correct under
   credit pressure (no frame → no application → nothing lost; latest state
   wins on the next frame, the B10.5 pattern).
3. **`t_event_ns` source:** the platform pointer event timestamp (verify the
   field on `MouseEvent`/`TouchEvent` pointer samples in the bindings before
   implementation — fall back to arrival `zx::MonotonicInstant` if the
   device timestamp proves unreliable on FEMU; the resampler is agnostic).
4. **TOML:** `[input] pointer_resample = true`, `resample_offset_us`,
   `max_extrapolation_us` — live-reloadable like all A4 config.
5. Fixed-size ring, `Copy` samples — **zero allocations** on the input path
   (DEVELOPMENT_RECIPE performance standard).

## 4. API & Protocol / 6. Security

No FIDL, no manifest changes. Security: none (WM-internal math on events it
already receives; apps' event streams are untouched).

## 5. Performance Impact Assessment

- Input path: O(1) ring push per event (allocation-free) — *cheaper* than
  today's per-event grab/model update under fast mice (1000 Hz mouse: 16
  pushes + 1 update per frame vs 16 full updates).
- Frame path: one interpolation (few ns).
- Latency: resampling to `t_present − offset` *reduces* perceived lag vs
  applying a stale earliest-event position, but adds up to one sample
  interval vs applying the newest raw event; the offset tunable trades
  smoothness against freshness — H0/FEMU A-B decides the default.

## 7. Automated testing instructions

Unit (pure, `--test-filter resample`):

1. Interpolation exactness: samples at (t=0,x=0) and (t=10,x=10) → query
   t=4 gives x=4 (and vectorially for y).
2. Extrapolation clamp: query beyond newest by > clamp returns the
   clamp-limited position, never further; direction-change series never
   overshoots the clamp.
3. Staleness: queries far past the last sample return it verbatim (a
   stationary pointer must not drift).
4. Monotonic robustness: out-of-order/duplicate timestamps are rejected or
   normalized (no panic, no time travel — property test with shuffled
   input).
5. **Jitter metric test (the acceptance in miniature):** synthesize a
   constant-velocity pointer sampled at 83 Hz with ±3 ms timing noise,
   query at exact 60 Hz frame times: the variance of frame-to-frame deltas
   after resampling must be < 25% of the variance of naive
   latest-event-per-frame application (deterministic seeded noise).
6. Grab integration: begin/end use raw positions (pin with a sequence test);
   N motion events between frames produce exactly one `Grab::update`.

On-FEMU QA: drag-move with the mouse-device caveat noted (touch drag on
FEMU exercises the same path); A/B via TOML flag: with H6's scripted-drag
scenario, frame-to-frame position variance (derivable from a `camellia`
trace of the SetTranslation values, or a temporary counter) strictly lower
with resampling on; no perceptible rubber-band lag at the default offset;
`Grab` begin/release positions pixel-exact (window edge lands where
released).

## 8. Close-out (2026-08-23) — built, unit-tested, on-device A/B still owed

Landed as `camellia_wm/src/render/resample.rs` (pure, 15 tests) plus the
frame-build integration in `wm.rs`. 280/280 `camellia_wm_tests` pass.

### 8.1 What is wired

- **`render/resample.rs`** — `PointerSample`, `SampleRing` (8 slots, `Copy`,
  allocation-free), `ResampleConfig`, `resample()`.
- **Input path.** `handle_mouse_sample` pushes every sample into the ring
  using the platform event timestamp; the touch pump pushes with arrival time
  (design decision 3's documented fallback — `MessageInternal::PointerMove`
  carries no device timestamp). `on_pointer_move` no longer applies the
  position while a grab is active: it sets `drag_dirty` and requests a
  present.
- **Frame path.** `wm.rs::apply_deferred_drag`, called from `build_frame` at
  the top of `apply_present_decision`'s `PresentNow` arm, resamples to
  `requested_presentation_time - offset` and makes **one** call to the new
  `apply_grab_motion` (snap preview + `Grab::update` + `layout_tiles`).
- **`[input]`** in `camellia.toml`: `pointer_resample`,
  `resample_offset_us` (5000), `max_extrapolation_us` (8333). All three are
  live-reloadable, so the A/B below is a file save, not a rebuild.

### 8.2 Findings and deviations

1. **The platform timestamp exists and is used.** §3.3 asked for it to be
   verified before implementation: `MouseSample.timestamp` (already decoded by
   the G4 pump) carries it, and it is what the injector re-injects with, so
   the WM and its clients resample against the same clock. Only touch falls
   back to arrival time.
2. **A pause in the history is not a velocity.** §2 specified staleness only
   as a property of the *query* ("no sample within the staleness window").
   That is not sufficient: two samples a second apart are a pause with a jump
   at the end, and extrapolating from that segment flings the window on the
   first frame after the user resumes. `resample` therefore also rejects a
   *segment* longer than the staleness window
   (`a_gap_in_the_history_is_not_treated_as_velocity`).
3. **Press and release are explicit anchors.** §2's "begin/end anchor on raw
   event positions" needed a concrete mechanism, because the last thing the
   frame path applied is a *predicted* position. Both button edges now clear
   `drag_dirty`, and the release additionally applies `apply_grab_motion` at
   the raw event position before ending the grab — so the window lands where
   the button actually came up.
4. **Duplicate timestamps replace rather than stack**, and backwards ones are
   dropped. §7.4 allowed either "rejected or normalized"; replacing keeps the
   newest position for a given instant without ever letting the ring go
   non-monotonic, which is what makes the zero-span division impossible.

### 8.3 The raster-storm side effect (the bigger half of the payoff)

The roadmap's measured case — `chrome_redraws_total = 2164` against
`presents_total = 190` over a 20 s FEMU drag, ~91% of rasterized chrome
discarded — came from `on_pointer_move` calling `layout_tiles()` per event,
with `layout_tiles` re-rasterizing chrome at its tail. That call is now inside
the deferred, once-per-frame `apply_grab_motion`, so the storm is removed by
construction. **The ratio itself is unverified** until the on-device run
below; the unit suite pins the "N events -> 1 model update" property
(`a_drag_updates_the_grab_once_per_frame_and_anchors_on_raw_events`) but
cannot observe `chrome_redraws_total`.

The residual §"Residual not covered by D7" is **untouched**: `layout_tiles`
still rasterizes chrome for a pure move, where B5 says a moved window should
need only `SetTranslation`. It is now once per frame rather than once per
event, which is the ~11x, but the remaining ~1x is still there. Left for the
C2/C3 chrome work as the roadmap directs.

### 8.4 FEMU QA (2026-08-23) — passed, with a same-session A/B

Run on FEMU against one `hello_world_app` window, two 30 s continuous
title-bar drags in the same session, counters read from
`ffx inspect .../camellia_wm` (`root/render/*`, `root/present_pipeline/*`) and
differenced against a baseline taken immediately before each pass. Between
passes, `pointer_resample` was flipped in
`/data/camellia.toml` and the live reload confirmed in the log
(`Detected modification in /data/camellia.toml, reloading...`).

| 30 s drag | resampling **on** | resampling **off** |
|---|---|---|
| `chrome_redraws_total` | 658 | 10 023 |
| `layout_passes_total` | 658 | 10 022 |
| `presents_total` | 708 | 395 |
| **redraws per present** | **0.93x** | **25.4x** |
| `chrome_bytes_written_total` | 2.09 GB | 3.99 GB |
| `present_requests_total` | 28 875 | 49 521 |
| `present_stalls_total` | 0 | 0 |
| `liveness_violations_total` | 0 | 0 |

**The acceptance (~1.1x) is met at 0.93x**, against 11.4x recorded at the B4
close-out and 25.4x measured here with the flag off. It lands *below* 1.0
because a frame that only moves the cursor presents without re-rasterizing
chrome.

Three secondary results are worth as much as the headline:

- **`layout_passes_total` equals `chrome_redraws_total` and both track
  `presents_total`** — exactly one layout pass per displayed frame. That is
  the "N events -> 1 model update" property, confirmed on device rather than
  only in the unit suite.
- **28 875 present requests coalesced into 708 presents (41:1)** with **zero
  stalls and zero liveness violations**, so the drag storm rides B4's pipeline
  without starving or wedging it.
- **Release is pixel-exact.** A drag parked against a screen edge and released
  without moving showed no jump, pinning §8.2 finding 3 on device.

Note the third row of the table: with resampling off the WM delivered **44%
fewer frames while doing 15x the rasterization**. More work, less shown. That
is the whole argument for the feature in one line, and it is why the flag
defaults on.

**Smoothness itself remains unmeasured**, as §7 warned — FEMU's ~11 Hz frame
signal caps delivered frame rate, so this run is a CPU result. The variance
acceptance still belongs to the NUC (H0).

### 8.5 QA finding — resampling also fixes snap-zone thrash

Unprompted operator report from the flag-off pass: the drag *"felt stuck on
the edges which have snap to maximise or snap to left/right — definitely
buggier."* With resampling on, the same edges felt normal.

This is not a new defect; it is pre-D7 behaviour that D7 removes, and the
mechanism is worth recording because it is an amplifier nobody had costed:

1. `detect_snap_zone` runs inside the grab-motion path. With resampling off
   that is **once per pointer event**.
2. Near a zone boundary the pointer oscillates in and out of the zone many
   times per frame, so `chrome_surface.snap_preview` toggles many times per
   frame.
3. Every toggle pushes the preview rect into the frame damage
   (`chrome.rs`, the `prev_preview != snap_preview` branch) — and a snap-zone
   rect is **half the screen** for left/right, the **whole work area** for
   maximize. Each toggle therefore marks a huge damage region and drives a
   correspondingly huge VMO memcpy, on top of the full-pixmap repaint every
   event already costs.

With resampling on, `detect_snap_zone` sees one interpolated position per
frame, so the preview can toggle at most once per frame and the damage is
marked once. The stickiness is the frame-rate collapse in the table above
localised to exactly where the work is heaviest.

### 8.6 What is still owed

- **NUC (H0a):** the frame-to-frame position variance measurement, which FEMU
  cannot provide.
- **The residual, now quantified.** The redraw *count* is one per frame, but
  each redraw still fully rasterizes chrome for what is a pure *move* —
  measured here at **~3.17 MB per redraw** (2.09 GB / 658). D7 removed the
  ~11x; this is the remaining ~1x, and it is the roadmap's noted residual
  ("a moved window's title tile should only need `SetTranslation`", against
  B5's transform-only claim). It belongs to the C2/C3 chrome work, which now
  has a number to beat.
- **`Cursor::set_position`** should be fed from the resampler too, so cursor
  motion tracks presentation time like the dragged window already does.
  **Done — G4a, 2026-08-23** ([g4_wm_cursor.md](g4_wm_cursor.md) §9). It needed
  one thing D7 did not: the resampler now reports *whether* an answer was
  predicted, because a cursor left parked on an extrapolated frame has no
  release event to anchor it the way a drag does.
