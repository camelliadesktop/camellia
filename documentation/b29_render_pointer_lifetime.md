# B29 item 2 — The render pointer keeps its mapping alive

Status: **done 2026-09-26** -- unit test + FEMU regression pass green (see §5). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B29. Item 1 (no lock across
the rebuild) landed with B27 (`b27_runtime_fault_isolation.md` §6.1).

## 1. The defect

On the zero-copy path the buffer provider hands softbuffer a raw
`*mut u32` into a VMO `Mapping` (`FuchsiaBufferInfo.ptr`). The provider takes
the surface lock, takes the pointer and returns; tiny-skia then rasterizes into
that pointer for milliseconds with **nothing** keeping the mapping mapped. The
only protection has been a protocol:

- a rebuilt surface is **retired**, not dropped, until a frame has been
  presented into its successor, which proves the winit thread finished any
  render into the old one (the 2026-08-27 use-after-unmap fix);
- B12b's release (`release_buffers` → `release_images` → `buffers.clear()`)
  follows no such protocol: it unmaps immediately.

Renders the runtime did not ask for exist (B16c §10.1: iced redraws of its own
accord), and B28 added one more way for a render to be in flight at an
arbitrary moment (a render that waited for a buffer). So a render running at
the instant a parked window's collection is released writes into unmapped
pages: a page fault in `tiny_skia::pipeline`, which reads like a renderer bug.
Narrow, crash-class, and the second defect of this shape — which is the argument
for making the lifetime a property of the types rather than of a protocol.

## 2. The fix

Ownership travels with the pointer.

- `surface::Buffer.mapping` becomes `Arc<Mapping>` (`Mapping` is `Send + Sync`:
  its `SharedBuffer` says so).
- softbuffer's `FuchsiaBufferInfo` gains `keep_alive: Option<KeepAlive>`, where
  `KeepAlive = Arc<dyn Any + Send + Sync>` — type-erased, so the fork still has
  no dependency on `mapped-vmo` or any FIDL crate (its standing rule).
- The provider fills it with a clone of the buffer's `Arc<Mapping>`.
- The pointer itself comes from a new `Buffer.base_addr`, taken once when the
  `Mapping` is created: `SharedBuffer::as_ptr_len` needs `&mut self`, which an
  `Arc` cannot give, and a mapping never moves. It is stored as a `usize` so
  the surface stays `Send`.
- The backend stores the keep-alive for as long as the pointer it came with can be used:
  from `buffer_mut` until the frame is presented, and it is dropped on the next
  `buffer_mut`, on a resize, and after `present`.

A pool that lets go of a buffer while a render is using it now only drops its
own reference; the mapping is unmapped when the render's reference goes, on the
winit thread, after the render is finished. The retired-surface protocol stays,
because it also decides **when the images are released to Scenic**, but memory
safety no longer depends on it.

Cost: one `Arc` clone and drop per frame.

## 3. Tests

- `surface.rs`: a buffer's mapping stays writable through a render's keep-alive
  after the pool drops its own reference (a write into an unmapped page would
  fault the test), and the mapping is released when the keep-alive goes.
- The fork is covered by the build; it has no test harness.

## 4. FEMU acceptance

Nothing is visible when it works. Regression checks: a park → release →
restore cycle (minimize, wait more than 1 s, restore), a grow, and ordinary
rendering, with no page faults or warnings in the log.

## 5. Close-out (2026-09-26)

- **Build:** clean, 0 clippy warnings. `softbuffer_cosmic` fork blessed
  (blessed copy synced, patch regenerated, `sync-submodules.sh --verify-only`
  OK for all four patched forks).
- **Unit test:** `surface::keep_alive_tests::a_render_keeps_its_mapping_after_the_pool_lets_go`;
  `fx test //src/camellia` 21/21.
- **FEMU regression:** repeated minimize -> release (> 1 s) -> restore cycles,
  including with content animating as the window was hidden; grow then idle
  past the trim; workspace switch; popups. No page faults, no restarts, no
  warnings.

With item 1 landed in B27 (§6.1 there), **B29 is complete**: the surface
rebuild holds no lock across its allocation, and a render's pointer can no
longer outlive its mapping.
