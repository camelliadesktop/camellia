# B28 — Blocking buffer acquire (backpressure)

Status: **done 2026-09-26** -- unit tests + FEMU pass green (see §8). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B28. Supersedes the options in
[b16c_stale_frame_presentation.md](b16c_stale_frame_presentation.md) §10.3.

## 1. The problem

softbuffer's Fuchsia backend asks the runtime for a VMO buffer at the start of
every render (`buffer_mut` → the buffer provider in `lib.rs`). When all three
buffers are busy — one on screen, one waiting for its release fence, one
queued as `pending_frame` — the provider says no, and the backend silently
falls back to its own CPU vector:

1. it zero-fills `vec![0; w*h]` (8 MB at 1080p, 33 MB at 4K);
2. iced rasterizes a **whole** frame into it;
3. the runtime finds no reserved buffer, reports `FrameDropped`, and the frame
   is thrown away.

B16c §10 measured this at ~30% of renders on a heavy drag and traced it to
renders the loop's gate cannot see (iced redraws of its own accord). The
vector is also **never freed**: `resize` uses `clear()`, which keeps the
capacity, and the zero-copy path never touches it — so every window that has
fallen back once carries a full frame of private heap for the rest of its
life.

B16c §10.2 ruled out *refusing* in `buffer_mut` (iced maps any error to
`SurfaceError::Lost` and recreates the surface), and recommended living with
it or adding a 4th buffer (+33% image memory per window).

## 2. The fix: wait, briefly, like a swapchain

`vkAcquireNextImageKHR` blocks until an image is free. The provider now does
the same, bounded:

- If a buffer is free, take it (unchanged).
- Otherwise wait on a `Condvar` paired with the surface mutex for up to
  `acquire_wait` (default **33 ms**, two frames at 60 Hz), and try again. The
  wait ends early when a buffer is freed, or when the requested size no longer
  fits the envelope (the collection was released or replaced).
- Only if the wait times out does the provider refuse, and softbuffer falls
  back as before. That path is kept, as a bounded rarity rather than a routine.

**It cannot deadlock.** The waiter is the winit thread. Everything that frees a
buffer runs on the runtime's worker thread and needs nothing from the winit
thread: a release fence is signalled by Scenic and handled by the worker; a
superseded frame is released by the worker; a rebuild swaps in a fresh pool on
the worker. `Condvar::wait` releases the mutex while waiting, so the worker can
take it. And the wait is bounded regardless — the argument `FuchsiaSpawner`'s
docs already make, applied again.

**It is fair to other windows** only up to the bound: one process has one
winit thread, so a window waiting blocks every window of that application for
at most `acquire_wait`. That is the same trade every blocking swapchain makes
and is why the bound is short.

**Wake-ups.** A `Condvar` owned by the `WindowRuntime` (it outlives surface
rebuilds, which replace the `FuchsiaSurface` in place) is notified wherever the
worker frees a buffer or changes the pool: a release fence, a superseded
frame, an obsolete frame, a rebuild swap, and a B12b release. A missed
notification would cost at most one timeout, never a hang.

**Tuning.** `CAMELLIA_ACQUIRE_WAIT_MS` in an app manifest's `program.environ`
overrides the bound; `0` disables the wait and restores the B16c behaviour
exactly, for A/B.

## 3. The resident vector (fork change)

Independently, the `softbuffer_cosmic` backend now drops its fallback vector
(`Vec::new()`, not `clear()`) on a resize and as soon as the direct path
resumes, so a fallback costs memory only while it is being used. Blessed per
the fork rules.

## 4. Instrumentation

`buffer_pool/` gains `acquire_waits_total` (renders that had to wait) and
`acquire_wait_ns_total` (time spent waiting). Waits that time out still count in
`acquire_failures_total`. The acceptance ratio is B16c's: on a drag,
`acquire_failures_total` stays near 0 while `acquire_waits_total` absorbs
what used to be failures.

B23b's watchdog is unaffected: the wait happens inside a render, and the
worker's `pool_starved` input is computed on the worker, as before.

## 5. Not done

B16c's gate diagnostics (`gate_*`, `acquire_fail_seq`) stay. They explain the
residual timeouts, and removing them is cleanup for when the counters show
they are no longer needed.

## 6. Tests

- `acquire.rs` (pure, std-only): the wait returns at once when ready; wakes
  when another thread makes it ready and notifies; times out when nothing
  happens; `0` means no wait; the policy parser.
- `metrics.rs`: the new counters.
- softbuffer vector: covered by the build (the backend has no test harness).

## 7. FEMU acceptance

On the B16c live-resize scenario (drag a gallery window continuously for
~10 s), compare `buffer_pool/acquire_failures_total` against a run with
`CAMELLIA_ACQUIRE_WAIT_MS=0`: failures should drop to near zero with waits
taking their place, `renders : presents` towards 1.0, and no new stalls or
liveness warnings.

## 8. Close-out (2026-09-26)

- **Build:** clean, 0 clippy warnings. `softbuffer_cosmic` fork blessed
  (blessed copy synced, patch regenerated, `sync-submodules.sh --verify-only`
  OK for all four patched forks).
- **Unit tests:** `acquire.rs` 6, `metrics.rs` 1; `fx test //src/camellia`
  21/21.
- **FEMU:** live resize, idle and the liveness watchdog all behaved; the
  operator reported no issues.

### 8.1 Why the pool stays at three buffers

Three is what the pipeline needs at steady state: one buffer on screen, one
whose release fence has not fired yet (the frame it was replaced by is still
reaching the display), and one to render the next frame into. B10 established
that two starves, and nothing since has changed that arithmetic.

B16c §10.3 offered a **4th buffer** as the fix for renders that found no free
buffer. It would have worked, but by adding memory rather than by removing the
cause: +33% client image memory per window (at a 4K envelope, ~33 MB more per
window, on a system with a known sysmem-OOM history, A1), bought to absorb
collisions that last only until the next release fence fires.

B28 removes the cause instead. A collision now costs a short wait for that
fence rather than a thrown-away full raster, so a 4th buffer would buy only
the removal of a wait that is already bounded and rare. A 4th buffer is worth
reconsidering only if **both** of these appear on the NUC (H0):

1. `acquire_wait_ns_total` shows waits that are a large fraction of the frame
   budget, and
2. frames are measurably late because of them (the B7 `frame` trace flow).

Latency does not argue for four either: a deeper pool lets the renderer run
further ahead of the display, which *adds* input-to-photon latency. Three is
the lowest-latency depth that does not starve.
