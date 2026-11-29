# B15 — Raw-pointer row copy for the padded path

Task: [ROADMAP_LIBCOSMIC.md](../ROADMAP_LIBCOSMIC.md) Epic B, **B15**
(parked-adjacent: micro, fold into whichever of B17/B10.1 touches the copy
loop first — and note B10.1 may delete the copy path entirely, which closes
B15 for free; check that before starting).

## 1. Goals & Non-Goals

**Goals**

- Remove per-row overhead in the padded copy path: today `write_frame`
  issues `height` bounds-checked `mapping.write_at` calls (verified
  surface.rs:241, one per row at :239's `dest_offset` stepping) — replace
  with one `as_ptr_len()` fetch and raw per-row `copy_nonoverlapping`
  (or the existing single contiguous `write_at` when stride matches,
  :231-232, which stays).

**Non-Goals**

- No unsafe creep: the `unsafe` block is confined to one function with the
  safety contract documented; no other call sites change. No new fast paths
  (SIMD etc. — the memcpy is already memcpy).

## 2. Design

```
write_frame / its B17 damage-bounded variant, padded branch:
  let (dst, dst_len) = mapping.as_ptr_len();          // once per frame
  for each copied row r (all rows, or damage span):
    debug_assert bounds; then
    unsafe { ptr::copy_nonoverlapping(src_row_ptr, dst.add(r*stride), row_bytes) }
SAFETY contract (documented at the block):
  - dst..dst+dst_len is the live VMO mapping owned by this Buffer (mapping
    outlives the call; no aliasing — single-writer per frame is the B10
    invariant);
  - r*stride + row_bytes ≤ dst_len enforced by a real (non-debug) check
    once per frame (max row), not per row.
```

Coordinates with B17 (same loop) and B14 (flush after copy — ordering
unchanged). If implemented together with B17's bounded variant, do it as
one edit.

## 3. API / Protocol / Security

None / none / the one audited `unsafe` block (called out for review per the
project's review rubric).

## 4. Performance Impact Assessment

Removes `height` bounds-checks + call overhead per frame (µs-scale at
1080p, more at 4K) — worthwhile only because it rides along with B17's
rewrite of the same loop; never schedule it alone against the queue.

## 5. Automated testing instructions

`fx test winit_fuchsia_runtime_tests --test-filter write_frame`:

1. Equivalence: for random (w, h, stride, damage) — raw-copy output
   byte-identical to a safe reference implementation over a test buffer
   (property test; this is the entire correctness story).
2. Bounds: the once-per-frame guard rejects (does not UB) a
   deliberately-corrupted stride/height combination in a debug build.
3. Existing A10 pool invariants unaffected (sweep re-run — no behavioral
   change expected; this is a pure implementation swap).

On-FEMU QA: none beyond the B17/B10.1 QA it ships inside — visual
correctness is covered by those tasks' goldens and soak.
