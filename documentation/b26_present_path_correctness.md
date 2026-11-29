# B26 — Present-path correctness (three small defects)

Status: **done 2026-09-25** -- unit tests + FEMU regression pass green. Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B26. Three independent fixes
in one area of `winit_fuchsia_runtime`; one doc.

## 1. A bare present releases the buffer still on screen

### 1.1 The defect

Every present hands Flatland a release fence, and the runtime remembers which
buffer that fence frees: `hand_over_release_fence` (`surface.rs`) takes the
event created at present *N* and the content id presented at *N*, arms a
watcher that marks that buffer free when the event fires, and passes the event
as present *N+1*'s `release_fences`.

That pairing is right for a present that changes the content, and wrong for a
**bare** present (`present_bare`) that does not. `flatland.fidl:306` scopes a
release fence to "resources which no longer appear in the local scene graph at
the time of the current `Present`". A bare present over unchanged content still
shows buffer *N*, but its fence fires anyway and the watcher frees *N*.

There are two bare-present call sites, and only one is affected:

| call site | content at the bare present | effect |
|---|---|---|
| B12b release (`on_deadline`) | cleared first (`SetContent(root, 0)` in `release_buffers`) | correct; the buffers are gone anyway |
| retired-image flush (`release_flush_pending` after a rebuild, flushed on the next `OnNextFrameBegin`) | **unchanged** — buffer *N* of the new collection | *N* marked free while it is the root's content |

The retired flush follows every surface rebuild (B11 grow, trim, B12b wake).
With B10.5's render-ahead, a later render can then be handed *N* while Scenic is
still compositing it: a torn or mixed frame, at most once per rebuild. It needs
two further acquisitions before *N* comes round again, which is why nothing has
been seen, but it is a data race on shared memory by construction.

### 1.2 The fix

`FuchsiaCompositor` records whether the root still shows the last presented
buffer (`content_shown`). `present_direct` sets it; a new `content_cleared()`,
called where `release_buffers` clears the root, unsets it.

`present_bare` then asks one pure question, `take_fence(bare)`:

- **content present** (`present_direct`), or **bare with content cleared**:
  hand over as before.
- **bare with content shown**: hand over **nothing**. The previous event and
  content id stay pending, and the next content present hands them over —
  which is exactly the present at which *N* stops appearing. The bare present
  carries no release fence.

Nothing new is allocated and no present is added. The bookkeeping that decides
it is split out of `hand_over_release_fence` so it is unit-testable without a
Flatland channel.

## 2. The zero-copy path is flagged in-band

### 2.1 The defect

softbuffer's `PresentFn` is `Fn(&[u32], w, h, damage)`. On the zero-copy path
the fork passes a one-element slice holding the VMO **index**; on the copy path
it passes the pixels. The runtime tells them apart with `pixels.len() == 1`
(`lib.rs`). A 1x1 copy-path frame — autosize clamps sizes to `max(1.)` — is read
as index = its pixel value, and fails `present_direct`'s range check, whose
error ends the runtime loop (B27).

### 2.2 The fix

A typed frame, in the `softbuffer_cosmic` fork:

```rust
pub enum PresentedFrame<'a> {
    /// Rendered straight into VMO buffer `index` (the provider's).
    Direct { index: usize },
    /// Rendered into softbuffer's own vector; the embedder copies it.
    Copied(&'a [u32]),
}
pub type PresentFn = Arc<dyn Fn(PresentedFrame<'_>, u32, u32, Option<&[Rect]>) + Send + Sync>;
```

The runtime matches on it. This is a fork change, so it is blessed (live copy,
blessed copy, regenerated `softbuffer-cosmic-fuchsia.patch`,
`sync-submodules.sh --verify-only`). The `iced_fuchsia` path uses the other
softbuffer fork, and does not use softbuffer at all at run time, so it is
untouched.

## 3. The obsolete-frame redraw bypasses the gate and the ledger

### 3.1 The defect

When a queued frame belongs to a replaced collection, `pump` drops it and
injects `RedrawRequested` directly. Every other redraw goes through the inject
branch, which checks B16c's free-buffer gate and records the request in
B16a's `RedrawLedger` (`injected()`), which is what B23b's `awaiting_render`
reads. This one did neither: it could start a render with nowhere to put it,
and the watchdog could not see it.

### 3.2 The fix

The inject branch becomes a method, `request_render_if_owed`. The obsolete-frame
path keeps its `inject_resize` (the configure for the new collection), sets
`surface_needs_present` (the new collection has never been painted) and calls
that method, so the redraw is gated and ledgered like any other. The call site
that used to hold the branch calls the same method, so there is one inject
path.

## 4. Tests

- `surface.rs`: `take_fence` — a content present hands over; a bare present
  over shown content hands over nothing and keeps the pending pair, which the
  next content present then hands over; a bare present after
  `content_cleared()` hands over; the first present has nothing to hand over.
- The enum and the refactor are covered by the build and the existing suite;
  B8's goldens must be unchanged.

## 5. FEMU acceptance

None of the three is visible when it works, so the checks are "nothing
regressed" plus log/Inspect signals:

- A grow (resize a libcosmic window larger than its envelope) and a
  minimize/restore (B12b) keep presenting; no `commit_render failed` /
  `out of range` warnings.
- `present_pipeline/redraws_injected_total` still tracks `presents_total`
  (B16c's ratio) through a live resize.
- B8 goldens pass.

## 6. Regression re-run (2026-09-26)

B27 §6.1 then changed the surface-rebuild code these checks exercise (the
rebuild now allocates outside the surface lock), so this checklist was re-run
on the final build: grow, park/release/restore, workspace switch, and trim.
All green.
