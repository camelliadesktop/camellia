# B14 — Sysmem coherency domain + cache flush (ARM/VIM3 gate)

> **Status (2026-09-26): implemented and wired on every writer; unit-tested;
> x64 leg closed (FEMU negotiates the CPU domain for every observed writer);
> acceptance OPEN until a VIM3 target exists.** See §8 for what was built and
> §7 for the audit table, whose ARM rows and negative control are still to be
> filled. The clean is compiled on every architecture but runs only on ARM:
> on x64 it is a compile-time dead branch.

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B14**.
Gates the **VIM3 leg** of ROADMAP_WM.md H0 only (the NUC/x64 leg is
cache-coherent and runs without this). Applies to *both* CPU render paths:
`winit_fuchsia_runtime` and `iced_fuchsia`, plus the WM's chrome writes.

## 1. Goals & Non-Goals

**Goals**

- Artifact-free CPU rendering on non-coherent ARM (VIM3): every CPU write
  into a sysmem VMO is visible to the display controller before Scenic
  samples it, via a deliberate CoherencyDomain choice and — where required —
  an explicit cache clean.
- A written note (this doc §7) of the negotiated domain per path and who
  pays the coherency cost — the audit is half the task.

**Non-Goals**

- No GPU-path coherency (W2 owns Vulkan memory semantics). No performance
  optimization beyond bounding the flush by B17 damage — correctness task.

## 2. Verified platform facts

- `fuchsia.sysmem2.CoherencyDomain = { CPU, RAM, INACCESSIBLE }`
  (constraints.fidl:317). Semantics: **CPU domain** — participants may
  assume CPU caches are coherent; sysmem/consumers arrange coherency (on
  ARM this typically means the consumer does cache-invalidate/clean, or the
  memory is allocated uncached-for-device appropriately). **RAM domain** —
  producers must ensure data reaches RAM: CPU writers must **clean
  (flush)** the data cache after writing, before signaling the consumer.
- **Corrected 2026-09-26.** This bullet used to say our allocator wrapper
  already *requests* the CPU domain (`fuchsia-framebuffer/src/sysmem.rs:315`).
  That line is in the wrapper's **test fake**, which returns a canned
  allocation. The real `FrameUsage::Cpu` constraints (`sysmem.rs:41-43`)
  accept **both** RAM and CPU (`ram_domain_supported: true`,
  `cpu_domain_supported: true`, `inaccessible_domain_supported: false`), so
  the domain is sysmem's choice against Scenic's constraints on the board.
  **Audit, don't assume** — which is why the implementation records it.
- Flush binding: `zx::Vmo::op_range(VmoOp::CACHE_CLEAN, offset, size)`
  (verified vmo.rs:334/502; `CACHE_CLEAN_INVALIDATE` also available). This
  works on the VMO handle we already hold — no mapped-address syscall
  binding needed.

## 3. Design

```
Step 1 — AUDIT (on both x64/FEMU and VIM3):
  log the negotiated BufferCollectionInfo settings
  (buffer_settings.coherency_domain) at allocation time in
  FuchsiaSurface::new / iced_fuchsia surface.rs / WM chrome.rs —
  temporary INFO log + permanent A10/B7 Inspect string property
  `coherency_domain`. Record results in §7.

Step 2 — POLICY (decided now, applied per audit result):
  negotiated CPU domain  → no flush needed by us; DONE (system arranges it).
  negotiated RAM domain  → producer-side clean required:
     flush_range(vmo, damage rows) after the CPU finishes writing a frame,
     BEFORE present_direct hands the image to Flatland:
       zero-copy path: after iced's raster completes (present callback,
         before send-to-worker) — flush the B17 damage row-span
       copy path: inside write_frame, after the rows are written
       WM chrome: after copy_damage_to, same row-span rule
     flush is a no-op compile-time on x64? NO — keep it unconditional when
     RAM-negotiated (op_range is cheap relative to the copy; x64 will
     negotiate CPU domain anyway per the audit expectation).
  INACCESSIBLE → impossible for FrameUsage::Cpu (assert loudly).

Step 3 — constrain deliberately: pass CoherencyDomain preference through
  our allocation calls so the request is explicit in OUR code, not
  inherited silently from wrapper defaults (a one-line constraint we own
  and test against drift).
```

**Ordering guarantee:** the flush must complete before `Present()` releases
the frame — both paths are synchronous straight-line code between "last
pixel written" and "present sent" (verified: write_frame → present_direct
on the worker; zero-copy raster → present callback), so a blocking
`op_range` call at the seam is sufficient; no fences needed for the CPU
path.

## 4. API & Protocol / Security

No FIDL, no manifests. Internal: `FuchsiaSurface::flush_rows(range)` +
equivalents; Inspect string per §3. Security: none.

## 5. Performance Impact Assessment

- x64: expected negotiated CPU domain ⇒ zero change (audit confirms).
- VIM3/RAM: one cache-clean per presented frame, bounded to B17 damage rows
  (a cursor blink flushes KBs, not the 8 MB surface). `op_range` on the
  damage span only — this is why B14 sequences after B17.
- Budget check rides H0's VIM3 leg (which this gates).

## 6. Automated testing instructions

Coherency itself is only provable on non-coherent hardware, so tests split:

**Unit (off-device, `--test-filter coherency`):**

1. Flush-range math: damage rects → (offset, size) VMO ranges — stride-aware,
   clamped, merged for adjacent rows (pure fn shared with B17's copy-span
   math — one implementation, property test vs full-surface flush
   equivalence).
2. Seam ordering: extend `PresentLoopModel` with a `flushed` flag per
   frame — model asserts no present of an un-flushed frame when
   RAM-domain policy is active (and no flush calls at all under CPU
   policy).
3. Policy selection: negotiated-domain enum → expected policy (table,
   includes the INACCESSIBLE assert).

**On-device:**

4. FEMU: audit log shows the negotiated domain (record in §7); behavior
   byte-identical (goldens/B8 unaffected); A10 soak PASS with the flush
   seam compiled in.
5. VIM3 (the actual acceptance, with H0's bring-up): render the B8-style
   test scenes + 2 min of drag/typing — zero corruption/stale-tile
   artifacts with the policy active; as a *negative control*, a debug
   toggle disabling the flush under RAM domain must reproduce artifacts
   (proving the flush is load-bearing, not incidental) — run once,
   documented here, toggle removed.

## 7. Audit results

Read from the log (`B14: <writer>: coherency domain <d> (clean after writes:
<bool>)`) or, for a client, from Inspect
(`ffx inspect show <app> | grep coherency_domain`).

| Writer | FEMU / x64 (2026-09-26) | NUC / x64 | VIM3 / ARM |
|---|---|---|---|
| client surface (`winit_fuchsia_runtime`): gallery, dock, clock and notifications applets | **cpu** | — | **open** |
| `iced_fuchsia` surface (hello_world_app) | **cpu** | — | **open** |
| WM chrome surface | **cpu** | — | **open** |
| WM chrome tiles | not captured (logged at `debug`; same constraints as the chrome surface) | — | **open** |
| WM cursor atlas, shadow textures (2), ring texture, control chip texture | **cpu** | — | **open** |

Every captured line read `clean after writes: false`, as the policy requires
on x64. `iced_fuchsia` logged the same line once per allocation through a
drag-resize (about every 150 ms), because that path has no resize envelope and
reallocates its collection on every size change (B11 exists only on the
libcosmic path). The domain never varied across those allocations. **x64 close-out (2026-09-26):** sysmem negotiates the **CPU** domain
for every writer observed on FEMU, so even without the architecture gate no
clean would be owed there; with the gate, none is compiled. Rendering was
unchanged on the operator's pass. The NUC is the same x64 product and is
expected to match, but was not measured.

On x64 the value is informational only: whatever it is, nothing is cleaned.

**Negative control (VIM3, open):** with the clean disabled under a RAM
domain, stale-tile or torn artifacts must appear; with it enabled, none. The
simplest disable is a one-line local edit making `CLEAN_ON_THIS_ARCH` false,
run once and documented here -- no toggle is shipped.

## 8. What was built (2026-09-26)

**One policy, one crate.** `//src/camellia/camellia_coherency` (pure apart from
one `zx` call; 6 unit tests, `camellia_coherency_tests`):

- `Domain` from the FIDL primitive (`domain_of!(settings)` reads
  `buffer_settings.coherency_domain.into_primitive()`, so no writer takes a
  direct `fuchsia.sysmem2` dependency).
- `policy(domain, arch)`: clean only for (**ARM**, **RAM**) — and for an
  unknown future domain on ARM, conservatively; never on x86, whose devices
  snoop the CPU caches (a clean there would be `clflush` per line for
  nothing). Every row is tested on x64 because the architecture is a
  parameter.
- `CLEAN_ON_THIS_ARCH = cfg!(target_arch = "aarch64")`: the gate. A `cfg!`
  constant, not an `#[cfg]`, so the ARM path is type-checked in every x64
  build and folded away at compile time — no instruction runs on Intel.
- `Cleaner { vmo, domain }::clean(offset, len)` →
  `zx::Vmo::op_range(VmoOp::CACHE_CLEAN, ..)`, and `row_range` /
  `covering_range` (one clean over all the rows a frame wrote: a cache op is
  per line, and the gaps between damage rects cost less than a syscall each).
  Writers now keep each buffer's VMO handle, which they used to drop once
  mapped.

**Wired on every CPU writer, after the last write and before the present:**

| Writer | Seam | Range |
|---|---|---|
| `winit_fuchsia_runtime`, zero-copy | `present_direct_frame`, after the render, before `PresentFrame` | the rows of the frame's B17 damage (`None` → the rendered height) |
| `winit_fuchsia_runtime`, copy path | `write_frame`, after the segments | the span of the segments written |
| `iced_fuchsia` | `render_one_frame`, after `renderer.draw`, before `present` | the whole buffer (full repaint every frame) |
| WM shared chrome surface | `copy_damage_to` / `copy_pixmap_to` | the damaged rows / the whole surface |
| WM chrome tiles (headers) | `copy_columns` | every atlas row |
| WM ring, shadow, chip textures | `raster` | the whole texture |
| WM cursor atlas | the one bring-up raster | the whole atlas |

**Recorded:** every writer logs its negotiated domain at allocation (`info`,
`debug` for the per-window chrome tiles); client runtimes also publish it as
`root/windows/<koid>/buffer_pool/coherency_domain`.

**Ordering** holds by construction: each seam is straight-line code on the
thread that wrote the pixels, and the present follows it (§3).

**Not done here:** nothing that needs the board — §7's ARM rows, the negative
control, and a measured cost of the clean at VIM3 resolution (H0's VIM3 leg).
Known limitation, unchanged by B14: the WM's one-shot textures (ring, shadow,
chip) are single-buffered and re-rastered in place on a theme change, which is
a (theme-change-only) race on any architecture.

