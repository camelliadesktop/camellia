# B12b — Client visibility parking + sysmem release

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B12b**.
Depends: B10.6 (configure path — done), WM-side **B12a**
([b12a_parked_window_detach.md](b12a_parked_window_detach.md)) which makes
the platform signal exist. B11 makes the rebuild-on-reconnect cheap-ish but
is not a hard dependency.

## 1. Goals & Non-Goals

**Goals**

- A hidden window (minimized / inactive workspace — WM-detached per B12a)
  drops to **0 presents/s and 0% raster CPU** even if its app keeps
  animating; after a ~1 s parked debounce it **releases its entire sysmem
  collection** (≈100 MB/window at 4K ×3 buffers) so memory scales with
  *visible* windows.
- Reconnect repaints within one frame, through already-tested machinery
  (surface rebuild + B10.6 configure), with no stale-content flash.

**Non-Goals**

- No occlusion inference (dropped — see B12a). No app-visible API: winit
  apps just observe normal occluded/redraw behavior. No WM protocol — the
  signal is Flatland's own status watcher.

## 2. Architecture

```
flatland.rs: parent_viewport_watcher (proxy EXISTS, used once for the
initial get_layout — verified :18/:70). NEW: a get_status() hanging-get
pump, modeled on the layout pump → Message::ViewportStatus(status)

run_runtime state: Visibility { Visible, Parked { since }, Released }

CONNECTED→DISCONNECTED (WM detached us):
  → Parked: stop injecting RedrawRequested (the :421 branch gains
    `visible` in its predicate); in-flight frame completes normally;
    redraws_owed (B16a) keeps accumulating — intent is retained, not lost;
    winit gets Occluded(true) → iced naturally stops animating
  → arm the release debounce (1 s): one fasync timer, armed ONLY in
    Parked (wake-free at rest otherwise, the B11 pattern)
  → debounce fires: Released — release Flatland images + buffer collection
    (the FuchsiaSurface teardown half of a resize rebuild), pool counters
    flushed via the existing carry_over/flush_on_rebuild funnel

DISCONNECTED→CONNECTED:
  Parked   → Visible: winit Occluded(false); if redraws_owed > 0 or
             surface_needs_present → render immediately (B16a machinery)
  Released → Visible: FuchsiaSurface::new (current size) + the B10.6
             configure (inject_resize) + surface_needs_present — byte-for-
             byte the resize-rebuild path, which B10.4/5/6 already guard
```

**Stale-content note:** B12a documents that Flatland retains the last
presented content for instant reappear. Once Released, that retained image
is gone — reconnect must present before the WM re-shows the window.
Ordering: the WM reattaches on restore and the client presents on
CONNECTED; one frame of last-retained… no — after release there is nothing
retained, so the window is blank for the ≤1 frame until the first present.
Mitigation (accepted, simple): the WM's restore already runs a layout +
present cycle; the client's rebuild-present races it and in practice lands
within the same vsync (the B10.6 path is exactly this race, already
verified painting immediately). If FEMU QA shows a visible blank flash,
fall back to Released-keeps-one-buffer (release 2 of 3) — decision recorded
after QA.

## 3. API & Protocol design

No FIDL. `get_status` verified against `ParentViewportWatcher`
(parent_viewport_watcher.fidl; hanging-get like get_layout — confirm the
generated Rust binding name before coding, per the never-guess rule).
Watchdog interplay: B23b's `dirty` input must exclude Parked/Released
(a parked app with owed redraws is *correctly* idle — extend the predicate:
violations require Visible).

## 4. Performance Impact Assessment

- Parked steady state: zero wakeups from us (no redraw injection, no
  presents; the app's own subscription timers are iced's business — winit
  `Occluded` is the standard signal apps/toolkits already respect).
- Release/rebuild: one collection teardown + one allocation per
  park/restore cycle — bounded by user workspace-switch rate; B11's
  envelope makes the rebuild a single right-sized allocation.
- Observability (A10 tree): `visibility` enum gauge,
  `collections_released_total`, `parked_seconds_total`; `pool_size` drops
  to 0 while Released (the acceptance signal).

## 5. Security Threat Model & Sandboxing

None — consumes an already-connected watcher; no new capabilities; the WM
cannot force anything the client didn't already trust it for (it owns the
viewport).

## 6. Automated testing instructions

`fx test winit_fuchsia_runtime_tests --test-filter parking` — extend
`PresentLoopModel` with the Visibility dimension:

1. State machine table: all transitions (incl. rapid
   DISCONNECT→CONNECT inside the debounce → timer cancelled, no release)
   → expected {inject-stops, timer armed/cancelled, release, rebuild,
   configure} effects.
2. Intent retention: park with redraws_owed > 0 → no render while parked;
   on reconnect exactly one render observing the latest model (B16a
   composition).
3. Watchdog composition: parked+dirty+credits for any duration → B23b
   predicate silent; same state while Visible → trips (the pair pins the
   predicate change).
4. Pool funnel: release + rebuild through carry_over/flush_on_rebuild keeps
   `acquires − releases == in_use` and `in_use == 0` while Released
   (A10 invariants extended — fold into the 100k sweep with park/unpark
   ops).
5. Timer discipline: timer exists iff Parked (not Visible, not Released) —
   wake-free pin.

On-FEMU QA (with B12a landed): `cosmic_gallery_app` on workspace 2, switch
to 1 → within ~1 s its A10 tree shows `visibility: released`,
`pool_size: 0`, `presents_total` frozen; switch back → window painted
correctly (watch for the §2 blank-flash — record verdict), counters resume.
**The honest test (A11 finding): park the gallery with its `text_input`
focused** — a focused caret otherwise presents forever (~7.9k presents
measured on an idle window), so parked-caret → 0 presents/s is this task's
sharpest acceptance criterion (mirrored in the roadmap entry); on restore
the caret resumes blinking;
10× rapid A9 flips → no release churn (debounce), no leak
(`in_use_high_water` stable), no `liveness violation` logs; A10 soak PASS.

---

# 7. Build design (2026-08-31) — corrections to §2 and §3

## 7.1 The protocol, verified

`ParentViewportWatcher.GetStatus() -> (ParentViewportStatus status)`
(`flatland.fidl:174-176`), a hanging get with the same contract as `GetLayout`:
it fires only when the value **differs from the last one returned**, and calling
it while a previous call of *the same method* is pending closes the channel. The
two pumps are independent, so a `GetStatus` pump alongside the existing
`GetLayout` pump is legal — the layout pump already clones the proxy, and the
status pump clones it once more.

Because it only fires on a change, the pump reports nothing at all for a window
that is never parked: a visible app pays one outstanding FIDL read, forever.

## 7.2 The buffers were never actually released — the pre-existing leak this task had to fix first

`FuchsiaSurface::new` calls `CreateImage` once per buffer and **nothing anywhere
in the runtime calls `ReleaseImage`**. A surface rebuild drops the Rust
`FuchsiaSurface` — which unmaps the VMOs and closes the sysmem collection
client-side — but Scenic still holds three registered images against that
collection, so the memory is not reclaimed. That is why `next_content_id_base`
advances by 16 per rebuild: the ids were never reusable because they were never
released.

Invisible until now (a handful of rebuilds per session), and fatal to this task:
B12b's entire claim is that parking **returns memory**, and it would have
returned none. So `FuchsiaSurface::release_buffers` is the new teardown and it is
the whole of it:

```
SetContent(ROOT_TRANSFORM_ID, ContentId { value: 0 })   // drop the on-screen ref
ReleaseImage(content_id)  x3                            // Flatland's own GC rule
drop the mappings + the collection                      // sysmem frees
```

`flatland.fidl:1078-1088` states the rule this relies on: a released image is
collected "once it is no longer attached to any Transform", and `SetContent(id,
0)` is the documented way to drop that reference. The order therefore matters:
content first, images second.

The released surface is kept as an object rather than made an `Option` — it
reports `pool_size = 0`, `has_free_buffer() = false`, `envelope_fits() = false`
and `acquire_next() = None`, so every existing consumer already behaves
correctly against it without a single call site changing. The rebuild is then
byte-for-byte the resize-grow path (`FuchsiaSurface::new` + `carry_over` +
`inject_resize` + `surface_needs_present`), which is what §2 promised and is now
literally true.

## 7.3 Parking blocks the **present** branch too, so the watchdog needs a third input

§3 said B23b's `dirty` must exclude parked. That is the wrong shape: B16c §9
already settled it — *every way the loop can be legitimately blocked must be an
**input** to the watchdog, not a comment asserting it is fine.* `pool_starved`
is the precedent and `parked` is written the same way, with one difference:
`pool_starved` blocks only the render arm (a queued funded frame must still go
out, because presenting is what frees a buffer), whereas `parked` blocks
**both** — a parked window must not present at all, which is the acceptance.

## 7.4 `Occluded` is injected, and it is free

winit's `WindowEvent::Occluded(bool)` exists in the fork
(`winit-core/src/event.rs:422`) and **iced does not handle it at all** — no
match arm anywhere in `libcosmic/iced/winit`. So injecting it cannot provoke the
uninjected render B16c §10 warns about; it is the correct winit contract for any
future toolkit and costs nothing today. Parking is achieved entirely by the
runtime declining to inject `RedrawRequested`, which is the only path by which
this runtime ever renders.

## 7.5 Two environment knobs, on the B17/B11 pattern

- `CAMELLIA_PARK=0` — the kill switch. Never park; the status pump still runs
  and still reports, but nothing is gated and nothing is released.
- `CAMELLIA_PARK_RELEASE_MS` — the debounce, default **1000**. **`0` parks
  presents but never releases the collection**, which is exactly the fallback
  §2 reserved for the case where FEMU shows a blank flash on reconnect: it is a
  config change on the device rather than a code change.

Both read once via `OnceLock`, in `program.environ`, for the reasons B17 gives
(no new FIDL against the shell budget, no polling against B4's idle property).

## 7.6 Where the pure logic lives

`visibility.rs`: `Visibility { Visible, Parked { since_ns }, Released }` plus
`VisibilityPolicy`, with `on_status`, `on_deadline` and `deadline_ns` returning
an explicit `VisibilityEffect`. The loop does no state reasoning of its own — it
matches on the effect — so the state machine, the debounce arithmetic and the
"rapid flip cancels the release" rule are all testable off-device, which is
where §6's table lives.

## 7.7 Scope

The cosmic/winit path only, like B17. `iced_fuchsia` drives the vendored
`iced_tiny_skia` rather than a fork and has its own surface; it keeps presenting
into a detached view, which is harmless (Scenic simply does not render it) and
is a separate task if it ever matters.

## 7.8 A release that is never presented frees nothing

Found while building §7.2 and it is the second half of the same finding.
**Flatland commands take effect only on `Present()`**, and `ReleaseImage` is a
Flatland command. A parked window by definition stops presenting — so the
release would have queued three `ReleaseImage` calls that never reached Scenic,
freed the client's own mappings, and left every VMO exactly where it was. The
counter would have said `collections_released_total = 1` and the memory would
have said nothing had happened.

So a release is flushed with one **content-free present**
(`FuchsiaCompositor::present_bare`), which spends a credit, hands over the
pending release fence and carries nothing new. Note what that does to the
acceptance: `presents_total` steps by exactly **one** per park episode and is
frozen either side of it. That is still three orders of magnitude away from a
blinking caret, and it is the honest number rather than a hidden one.

Presenting without a credit closes the session, so when there is none the flush
is **deferred** (`release_flush_pending`) and retried on the next
`OnNextFrameBegin`. It cannot outlive the episode: the wake's rebuild presents a
real frame. A credit is very likely to be in hand — Scenic grants them in
batches of five (B4) and a parked window has stopped spending them — but "very
likely" is not a thing to build a session teardown on.

## 7.9 `pool_size` was published once, at construction

The first FEMU pass read `visibility/state = 2` (released) beside
`buffer_pool/pool_size = 3`, which reads as a release that did not happen. It
did: `PoolInspect::sync` mirrors six counters and `pool_size` was not among
them — it was written once in `PoolInspect::new` and retained only to keep the
subtree published. It could be a constant for as long as a pool's size was one,
because a rebuild allocated exactly `RENDER_BUFFER_COUNT` again; **releasing the
collection is the first thing in this runtime's life that changes it.** Now
synced like everything else, so the acceptance signal the design names
(`pool_size` drops to 0) is actually observable.

## 7.10 Two more from the third FEMU pass

**A window that has never been shown is not parked.** The first `GetStatus`
reply is normally `DISCONNECTED_FROM_DISPLAY`: the client asks the instant it
has a view, long before the window manager's `add_child` has been presented.
Treating that as a park meant *every* launch went park -> release -> wake ->
rebuild -> paint, which on FEMU looked exactly like what it was -- the frame's
outline arriving on time and the content a second later. `Visibility::Starting`
is now the initial state: it renders and presents like a visible window, and a
`DISCONNECTED` leaves it there. Only a window that has actually been attached
can be parked, which is also the honest reading of the word.

**While released, do not allocate.** The pass found `state = released` beside
`pool_size = 3`, and `FuchsiaSurface::new` is the only thing that sets that
counter -- so something had rebuilt a parked window's collection. Two paths
could: a `Message::Resize`, and B11's envelope trim, whose re-arm is computed
from envelope dimensions a release does not change. Either one strands the
buffers permanently, because **a `Released` window holds no release timer** and
nothing would ever hand them back. Both are now guarded, and a resize while
released merely records the size (`adopt_size_while_released`) for the wake's
rebuild to allocate against.

The two share a shape worth keeping: **B12b introduced a state in which the
surface has no buffers, and every path that assumed one always exists has to be
re-read against it** -- the same re-reading B11 forced when it decoupled the
logical size from the allocation (B16c §7).

---

# 8. Close-out (2026-08-31) — DONE, QA'd on FEMU

**Verified on device**, including the ten-flip debounce check and an extended
workspace-navigation soak (many switches in both directions, no crash, no
release churn): a window on an inactive workspace or minimized reports
`visibility/state = 1` within a frame and `2` after the debounce;
`buffer_pool/pool_size` drops to **0** and `collections_released_total`
increments; `present_pipeline/presents_total` freezes, stepping by exactly one
for the release flush; a wake rebuilds exactly one collection and repaints, with
no stale content; rapid flips inside the debounce release nothing; the caret
resumes blinking on return. `liveness_violations_total` stayed 0 throughout,
which is the `parked` watchdog input doing its job.

**Automated:** 121 tests in `winit_fuchsia_runtime_tests`, including the pure
state-machine table, the `PresentLoopModel` park/unpark ops folded into the
100k-op invariant sweep (`in_use == 0` while released; a parked window is never
asked to paint; a park is never reported as a wedge), and the watchdog pair that
pins the predicate change.

## 8.1 The blank-flash verdict

**No visible flash**, so `Released` keeps releasing all three buffers and §2's
fallback stays unused. The reason is structural rather than lucky: the WM
reattaches at the *start* of D5's 250 ms swipe or D2's restore transition, so the
client has the whole animation — most of which it spends off the edge of the
screen or scaled down — to rebuild and present. **The animation is the cover for
the reconnect**, which is the strongest argument for having done B12a and B12b
together. `CAMELLIA_PARK_RELEASE_MS=0` remains the one-line retreat if 4K on the
NUC changes the arithmetic.

## 8.2 What this task actually cost

Not the state machine — that was written once and never changed. The cost was
**three assumptions that had been true for as long as a surface always had
buffers**: that `ReleaseImage` was unnecessary (§7.2), that `Present()` was
someone else's problem (§7.8), and that `pool_size` was a constant (§7.9). Plus
one about who is hidden: that a window not yet attached is the same as a window
no longer attached (§7.10).

**The generalisation:** B12b adds a state in which the surface has *no buffers*,
exactly as B11 added one in which the logical size and the allocation are
different numbers. Both changes are small; both invalidate a scattered set of
predicates that were never wrong before. When a task introduces a genuinely new
state for a long-lived object, the work is not the state — it is the audit.

---

# 9. Leak audit (2026-08-31)

Parking releases and re-allocates a buffer collection on every workspace flip,
so a per-cycle leak that was invisible when a surface was built once and kept
for a session becomes a leak that grows with *use*. The audit below is what was
checked, and it found two real ones.

## 9.1 Fixed here: a retired generation's images were never released

`FuchsiaSurface::new` registers one Flatland image per buffer and **nothing in
the runtime called `ReleaseImage` before B12b**. A rebuilt surface is *retired
rather than dropped* (C6a §11.5: the winit thread may still hold a raw pointer
into its mapping) and cleared after the next successful present — and clearing
it dropped the Rust object, which unmaps the VMOs and closes **our** handles,
while leaving three images registered against the old collection. Scenic holds
those, so sysmem never freed anything.

§7.2 fixed it for the park path only. It is now fixed for the path that actually
runs most often: `release_images` gives a retired generation's images back
without touching the root's content (the root is showing the *new* generation by
then), and every resize-grow, envelope trim and wake-rebuild goes through it.
This leaked one generation — three buffers, ~100 MB at 4K — **per resize** from
B9 until now.

The ops are queued, so `release_flush_pending` carries them to the next present.
That is guaranteed to arrive: a present always yields an `OnNextFrameBegin`.

## 9.2 Fixed here: `present_bare` stranded a pool buffer

The content-free present §7.8 introduced took the pending release fence and
dropped the content id that goes with it, so the buffer from the previous real
present was never returned to the pool — `in_use` one higher, permanently, per
call. Harmless where it was first used (the pool is zeroed at a release moments
later) and a real leak the moment §9.1 started calling it on a live window.
The fence handover is now one function that both presents use, which is the
point: **every present must hand the fence over, including one that carries no
content.**

## 9.3 Checked and clean

- **VMO handles and mappings.** `Mapping::create_from_vmo` borrows the VMO, which
  is dropped (closed) at the end of the loop iteration; the `Mapping` unmaps on
  drop. `release_buffers`/`release_images` clear the vector, so both happen.
- **The sysmem collection.** `BufferCollectionAllocator` is a local in
  `FuchsiaSurface::new` and its channel closes at construction — the images were
  always the only client-side reference keeping the VMOs alive, which is why
  §9.1 mattered.
- **`retired_surfaces`.** Bounded: pushed on a rebuild, drained on the next
  successful present. A window parked immediately after a rebuild can hold one
  or two across the park; the wake's first present drains them.
- **Pool accounting across release/rebuild.** The 100k-op randomized sweep
  includes park/unpark/release/realloc and asserts `acquires - releases ==
  in_use`, `in_use <= pool_size`, and `in_use == 0` while released.
- **The release timer.** Exists only while `Parked` — never while `Visible`,
  `Starting` or `Released` — pinned by a unit test, so a parked window holds one
  timer and an idle one holds none.
- **The visibility state machine** allocates nothing.
- **`window_self` and the FIDL pumps** are per-process and unchanged.

## 9.4 The pattern

Both leaks are the same shape as the task itself: **a resource whose release
path had never been exercised.** A surface used to be built once and kept, so
"we drop the Rust object" was indistinguishable from "we gave the memory back",
and a present always carried content, so "hand the fence over" lived inside the
content path. B12b is the first thing that releases and re-acquires repeatedly,
and repetition is what turns an unexercised path into a measurable one.
