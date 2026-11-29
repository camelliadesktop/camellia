# B27 — Runtime fault isolation

Status: **done 2026-09-25** -- unit tests + FEMU fault-injection drill green (see §6). Roadmap:
[ROADMAP.md](../ROADMAP.md) (Epic B, completed) B27. Small change; one doc.

## 1. The defect

`winit_fuchsia_runtime` runs two threads: the winit/iced loop on the main
thread, and `run_runtime` — one `fuchsia_async` loop that owns every window's
Flatland session — on a worker. The worker loop propagated errors with `?`:

```rust
w.handle(msg).await?;
w.pump().await?;
...
w.on_deadline(now).await?;
```

Every error those return belongs to **one** window: a `FuchsiaSurface::new`
failing on a resize, trim or wake (sysmem out of memory, the class A1 met at
4K), or a Flatland call on a session Scenic has closed (a popup's, after a
protocol error). The `?` turned it into the end of the whole loop, and then:

1. `run_runtime` returned; its `windows` map dropped, closing **every**
   Flatland session, so the window manager removed all of the app's windows.
2. The main thread was untouched. winit's loop blocks in `recv()` on an
   injection channel whose `Sender` is a `static` and never drops, so it waits
   forever — a live process with no windows, no error on screen and a single
   log line.

A panic is not this case: Fuchsia builds Rust with `-Cpanic=abort`
(`build/config/rust/BUILD.gn`), so a panic on the worker already ends the
process.

A second, smaller leak: `FuchsiaSurface::new` creates one Flatland image per
buffer inside its loop, and an error part-way through returned with the
earlier images still registered.

## 2. Design

### 2.1 A failing window is torn down alone

The loop no longer uses `?` on per-window work. A window's
`handle`+`pump` (or `on_deadline`+`pump`) runs as one fallible step, and an
error goes to `fail_window`:

- log at `error` with the window's koid and the cause (`B27: window ... failed`);
- remove its `WindowRuntime` — which drops its `fasync::Scope` (pumps, fence
  watchers) and its Flatland proxy, closing that session only — and its
  softbuffer registration, popup bookkeeping and any pending closing fade;
- inject `CloseRequested` for it, so the toolkit drops the window through the
  close handling it already has. For a main window with iced's default
  `exit_on_close_request` that ends the application, which is right: its only
  window is gone.

Every other window keeps running.

The teardown deliberately does **not** go through the closing fade
(`DismissSelf`): a failed window's session may be the thing that failed, and a
fade on a broken surface buys nothing.

If the application refuses the close (A8's close arbitration), the toolkit
keeps a window that has no runtime behind it. That is safe — the softbuffer
surface still holds its own `Arc` of the `FuchsiaSurface`, so nothing it
renders into is unmapped, and its presents go to an unknown koid and are
dropped — and the window manager has already removed the view. It is an
application's choice to keep a dead window, not a hang.

### 2.2 The runtime ending ends the process

If `run_runtime` ever returns after bootstrap completed, the worker logs why
and calls `std::process::exit(1)`. After 2.1 nothing per-window can end the
loop, so this is a backstop, but it is the difference between a hang and a
crash the component framework reports. Before bootstrap completes nothing
changes: the error travels back through the bootstrap `oneshot` to
`bootstrap()`'s caller as it does today.

### 2.3 `FuchsiaSurface::new` releases what it created

Images are recorded as they are created; if a later step of the same call
fails, every image created so far is released before the error returns.

### 2.4 Not done

Degrading a failed **grow** to the old surface (keep painting at the old size,
stretched) would be friendlier than a teardown, but the rebuild moves the pool
accounting and Inspect handles out of the old surface *before* allocating, so
a failure cannot simply be undone. B29 restructures exactly that code (build
the new surface first, unlocked, then swap); degradation belongs there.

## 3. Fault injection

A GN arg, `camellia_client_fault_injector`, compiles in a hook in the style of
B23b's `camellia_client_stall_injector`: a **popup's** `pump` returns an error
on its second visit. Popups are the fixture because a popup's failure must
leave its parent window alive, which is the whole property. Default off, absent
from normal builds.

## 4. Tests

- `window_loop.rs`: the injector's decision is a pure function
  (`fault_injection_fires`) with its own test.
- `surface.rs`: none new — the image clean-up needs a Flatland channel; it is
  covered by construction (one list, released on the one error path).
- The loop change is exercised on FEMU with the injector.

## 5. FEMU acceptance

With `camellia_client_fault_injector=true`:

1. Open a popup (a gallery dropdown). It disappears; the log shows
   `B27: window <koid> failed: fault_injector ...; tearing it down`.
2. The gallery window stays up, repaints on hover and opens the next popup
   (which fails the same way).

Without the injector: B8 goldens unchanged; the usual window life cycle (open,
resize, minimize/restore, close) behaves as before.

## 6. Close-out (2026-09-25)

- **Build:** clean; no fork or out-of-tree change.
- **Unit tests:** `window_loop::tests::the_fault_injector_fails_a_popup_once_after_it_is_up`;
  `fx test //src/camellia` 21/21.
- **FEMU drill (injector on):** gallery dropdowns, the notifications applet's
  popup and the panel's popups each failed as designed --
  `fault_injector: failing popup <koid> (B27 drill)` followed by
  `B27: window <koid> failed: fault_injector: injected popup failure; tearing it down`
  -- and in every case the parent window, panel or applet stayed up and kept
  working, including across repeated popups.
- **Injector off again:** the line was removed from `args.gn`, the build
  regenerated, and the rebuilt gallery binary carries no `fault_injector`
  string. A normal pass with the injector off was fine.

### 6.1 Also done here: no lock across the rebuild (B29 item 1)

The build's clippy pass (`-D clippy::await_holding_lock`) flagged the three
surface rebuilds -- resize grow, B12b wake, B11 trim -- for holding the surface
`std::sync::Mutex` across `FuchsiaSurface::new(...).await`. That is B29 item 1:
the winit thread takes the same lock in softbuffer's buffer provider and present
callback, so the UI thread stalled for the whole sysmem allocation on every
rebuild. Fixed rather than allowed, because the lint is right:

- One helper, `WindowRuntime::rebuild_surface`, replaces the three copies. It
  allocates **unlocked** and locks only to swap.
- The accounting/Inspect carry is taken **at the swap** (new
  `FuchsiaSurface::adopt_carry`, built with `PoolCarry::placeholder`), not
  before the allocation, so the still-live old surface keeps counting into its
  own handles meanwhile, and a failed allocation leaves it untouched -- which
  is also what makes §2.4's grow degradation possible later.
- A frame the winit thread renders into the old surface during the allocation
  is an old-generation frame and is dropped as obsolete, as a frame racing a
  rebuild always was.

Result: 0 clippy warnings on `winit_fuchsia_runtime` and its test target.

### 6.2 Regression pass for the lock change (2026-09-26)

§6.1 changed the three surface rebuilds after the fault-injection drill had
already run, so the operator re-ran B26's regression checklist on the final
build, with the injector off: grow a window well past its buffer size,
minimize / wait past the 1 s release / restore, switch workspaces away and
back, and resize then idle past the 5 s trim. All green: windows repainted
correctly throughout, with no `commit_render failed`, `out of range` or
`present-liveness` lines.
