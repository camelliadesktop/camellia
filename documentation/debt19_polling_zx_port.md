# DEBT19 — A Zircon-port backend for `polling` (the Files app's idle spin)

Status: **design** (2026-12-20). Debt register:
[documentation/tech_debt.md](tech_debt.md) (DEBT19; it supersedes the
workaround of DEBT16). Related: DEBT10 (compio-runtime's `scoped-tls`),
S3.1 ([s3_file_chooser.md](s3_file_chooser.md), compio on Fuchsia).

---

## 1. Goals and non-goals

### Context

The System Monitor shows the Files app at **25% CPU** (one of FEMU's four
vCPUs at 100%) while it sits idle, presenting nothing. It does so from the
moment it starts, on every device, whatever the user does. Measured on
2026-12-20 (FEMU, `run_femu_gpu_host.sh`):

- `ps -T`: one thread of `camellia_files.cm` is `running` in every sample;
  every other thread of every Camellia process is `blocked`.
- Its stack (`threads <pid>`, symbolized, 9 samples) is always cosmic-files'
  compio thread (`forks/cosmic_files/src/app.rs:2409`, the thread every file
  operation is sent to) going round `compio_runtime::Runtime::block_on` ->
  `poll_with` -> `compio_driver::sys::poll::Driver::poll` ->
  `polling::Poller::wait` -> `ppoll`.
- The session's log shows no file operation: the thread has no task.
- A 2 s `kernel:syscall` trace records **no syscall at all** from that
  thread: an infinite `ppoll` returns at once without entering the kernel.

**Root cause.** `polling` 3.11's Fuchsia backend is its poll(2) backend. It
wakes its waiter through a pipe whose read end it registers with
`POLLRDNORM` only (`vendor/polling-3.11.0/src/poll.rs:715-719`). fdio's
`ppoll` maps `POLLIN`, `POLLPRI`, `POLLOUT`, `POLLERR`, `POLLHUP` and
`POLLRDHUP` to zxio signals, and not `POLLRDNORM`
(`sdk/lib/fdio/zxio.cc:248-270`); the pipe has no signal for `POLLERR`
(`sdk/lib/zxio/pipe.cc:101-126`). The pipe's fd therefore has no waitable
signal, and fdio **skips it** (`sdk/lib/fdio/unistd.cc:1949-1956`). With no
other fd registered (cosmic-files' operations are all blocking ops on
compio's thread pool) there is nothing to wait on: `zx_object_wait_many` is
never called, `ppoll` returns 0, compio takes it as a wake-up with no events,
and loops.

This is also DEBT16's root cause. Because the loop checks polling's
`notified` flag thousands of times a second, it often landed between
`notify()` setting the flag and writing the pipe byte, read an empty pipe and
got `EAGAIN`. DEBT16 made compio-driver take that `WouldBlock` as a wake-up.
Once the wait really blocks, that change becomes a lost wake-up: on `Err`,
polling's `wait_impl` returns before clearing its outer `notified` flag
(`vendor/polling-3.11.0/src/lib.rs:754-765`), and while that flag is set
every later `Poller::notify()` does nothing (`lib.rs:805-811`). A file
operation completing after such a race would never wake the runtime.

### Who is affected

Only `compio` depends on `polling` in the tree (`vendor/compio-0.18.0`,
`forks/compio-driver-0.11.4`), and only one process starts a compio runtime:
the **Files app** (`App::init`, `app.rs:2406`).

| Process | Links compio | Starts a runtime | Spins today |
|---|---|---|---|
| Files (`camellia_files`) | yes | **yes** | **yes** |
| File chooser (`camellia_file_chooser`) | yes (the `cosmic_files` build) | no: the dialog scans folders with tokio `spawn_blocking` and creates them with `std::fs` (`dialog.rs:809`, `:1467`) | no |
| Text Editor (`camellia_edit`) | yes (`cosmic_files_client`) | no: its dialog is a `FileChooser` client | no |
| Every other app and the shell | no (libcosmic on tokio) | no | no |

### Goals

1. **An idle Files app costs nothing**: its compio thread blocks in the
   kernel (`zx_port_wait`) with no fd registered: 0% CPU, no syscalls.
2. **Fix it at the reactor boundary, the Fuchsia-native way.** Add a Fuchsia
   backend to `polling`, `src/fuchsia.rs`, beside its `epoll`, `kqueue`,
   `port` (illumos) and `iocp` backends. It is built on a Zircon port, the
   primitive fuchsia-async's executor and the C++ async loop use. cosmic-files,
   compio-runtime and compio-driver's core logic stay upstream's.
3. **Remove DEBT16's race by design**, not by patching around it: a port
   packet is delivered whole, so there is no "flag set, byte not written yet"
   window. Revert DEBT16's change to compio-driver.
4. **Upstreamable**: the backend uses raw `extern "C"` declarations for the
   Zircon and fdio calls, so it does not depend on the tree's `zx` crate and
   can be offered to smol-rs/polling as is.
5. **A regression test for the spin**: a hermetic test that an idle compio
   runtime uses no CPU, and a scripted scenario for Files on the live desktop.

### Non-goals

- **Not fixing fdio here.** fdio's `ppoll` ignoring `POLLRDNORM` and
  `POLLWRNORM`, and returning 0 at once when no fd has a waitable signal even
  with a timeout, are real platform bugs. They are recorded for an upstream
  report (§9), not patched in the tree.
- **Not DEBT10.** compio-runtime's `scoped-tls` stays on DEBT10's own trigger
  (the first production product); its listed fix is independent of this one.
- **Not moving cosmic-files off compio**, which would mean carrying a large
  patch in the GPL fork through every cosmic-files update.
- **No change to compio-driver's S3.1 gate.** `impl AsRawFd for Driver` and
  `Proactor` stays gated off on Fuchsia: a Zircon port is not an fd either.
  compio-driver remains a fork; only DEBT16's hunk is reverted. The net fork
  count goes up by one (`polling-3.11.0`).
- No change to polling's poll(2) backend (`poll.rs`): Fuchsia stops using it.

---

## 2. Where it lives

```
cosmic-files (Files app, GPL fork)   unchanged
  compio-runtime (fork, S3.1)        unchanged
  compio-driver (fork, S3.1)         DEBT16's hunk reverted
    polling (new fork)               src/fuchsia.rs: the Zircon-port backend
      fdio                           only fd -> handle + signals (fdio_unsafe_*)
        Zircon                       zx_port_wait / zx_port_queue / zx_object_wait_async
```

| Path | Change |
|---|---|
| `third_party/rust_crates/forks/polling-3.11.0/` | New fork: `src/fuchsia.rs` (new, ~350 lines); `src/lib.rs`: a `target_os = "fuchsia"` arm ahead of the poll(2) arm, `fuchsia` dropped from that arm; `README.fuchsia` |
| `third_party/rust_crates/Cargo.toml` | `polling = { path = "forks/polling-3.11.0" }` next to the compio forks; `polling` as a direct dependency so a Camellia test can name it (§6) |
| `third_party/rust_crates/forks/compio-driver-0.11.4/src/sys/poll/mod.rs` | DEBT16's `WouldBlock` arm removed; `README.fuchsia`'s DEBT16 paragraph removed |
| `src/camellia/third_party_patches/` | Blessed copy `forks/polling-3.11.0`; `cargo-toml.patch`, `rust-crates-Cargo.lock` regenerated; `sync-submodules.sh` and `check-blessed.sh` lists; the README's fork table (polling row added, compio-driver row's DEBT16 note removed). No licence step: polling ships `LICENSE-APACHE` and `LICENSE-MIT`, and a licence a crate already ships is never replaced (`propagate-fork-licenses.sh` only fills subcrates that ship none) |
| `src/camellia/camellia_polling_tests/` | New test-only crate and `fuchsia_unittest_package` (§6), in `//src/camellia:tests` |
| `src/camellia/camellia_monitor_app/`, `testing/golden/` | Per-app CPU in Inspect and an `at_most` comparator for the `value` step (§6.2) |

The new file follows the crate's edition (2021) and conventions, not
Camellia's (forked third-party code keeps its own; DEVELOPMENT_RECIPE §2).
**Licence (decided 2026-12-20):** polling's own, Apache-2.0 OR MIT, with no
Camellia header, like the crate's other files, so it can be offered upstream
unchanged.

---

## 3. Protocols and platform APIs

No FIDL change, no new capability, no routing change.

Platform calls, each confirmed against its source:

| Call | Source | Note |
|---|---|---|
| `zx_port_create(0, &port)` | `zircon/vdso/port.fidl` | |
| `zx_port_wait(port, deadline, &packet)` | `port.fidl` | `deadline` is an **absolute** `ZX_CLOCK_MONOTONIC` time |
| `zx_port_queue(port, &packet)` | `port.fidl` | user packet, `ZX_PKT_TYPE_USER` |
| `zx_port_cancel_key(port, 0, key)` | `port.fidl:472-500`, `@available(added=20)` | cancels by key alone, removes queued packets of that key; `zx_port_cancel` would need the source handle |
| `zx_object_wait_async(handle, port, key, signals, 0)` | `port.fidl`; `syscalls/port.h:16-17` | options `0`: `ZX_WAIT_ASYNC_ONCE` is `0` and deprecated; every async wait is one-shot |
| `zx_clock_get_monotonic()` | vDSO | |
| `zx_handle_close(port)` | vDSO | on drop |
| `fdio_unsafe_fd_to_io(fd)` / `fdio_unsafe_release(io)` | `sdk/lib/fdio/include/lib/fdio/unsafe.h:20-36` | takes and drops a reference on the `fdio_t` |
| `fdio_unsafe_wait_begin(io, events, &h, &sigs)` | `unsafe.h:38-49` | `h` may be `ZX_HANDLE_INVALID`, `sigs` may be `0`, for an fd that cannot be waited on |
| `fdio_unsafe_wait_end(io, observed, &events)` | `unsafe.h:51-55` | only while holding the `io` reference |

`zx_port_packet_t` (`syscalls/port.h:162-176`) is 48 bytes: `key: u64`,
`type: u32`, `status: i32`, then a 32-byte union; the signal arm is
`trigger: u32, observed: u32, count: u64, timestamp: i64, reserved1: u64`.
The backend declares it `#[repr(C)]` with a compile-time size check.

std already links `libzircon` and `libfdio` on Fuchsia; the `extern` blocks
need no extra link directive (checked when it builds).

---

## 4. Design: `polling/src/fuchsia.rs`

polling's `lib.rs` wraps the backend (`sys::Poller`) with a lock that keeps
one waiter at a time and an outer `notified: AtomicBool` that coalesces
`notify()` calls. The backend implements what every backend implements:
`Poller::{new, supports_level, supports_edge, add, modify, delete,
wait_deadline, notify}`, `Events::{with_capacity, iter, clear, capacity}`
and `EventExtra` (the same surface as `port.rs`, which is the model).
compio uses `new`, `add`, `modify`, `delete`, `wait` and `notify`, always in
one-shot mode.

### 4.1 State

```rust
/// One port packet key for `notify()`. Wait tokens count up from 1 and never reach it.
const NOTIFY_PACKET_KEY: u64 = u64::MAX;

struct Registration {
    io: *mut fdio_t,   // reference held from add() until delete() or drop
    user_key: usize,   // the caller's Event::key, reported back
    token: u64,        // key of the armed wait; 0 = disarmed
}

struct State {
    by_fd: HashMap<RawFd, Registration>,
    by_token: HashMap<u64, RawFd>,
    next_token: u64,
}

pub struct Poller {
    port: zx_handle_t,
    state: Mutex<State>,
}
```

**The caller's `ev.key` is never the port key.** polling lets a caller
register two fds under one key, or change an fd's key on `modify`. Each armed
wait gets a fresh internal token instead, and the two maps let a dequeued
packet be checked against the fd's current token (§4.4). Tokens are
monotonic per poller (`u64`, never wrapping in practice) and never equal
`NOTIFY_PACKET_KEY`.

### 4.2 `add`, `modify`, `delete`

- **`add(fd, ev, mode)`**: only `PollMode::Oneshot` is supported (anything
  else is `unsupported_error`, as in `port.rs`); `supports_level()` and
  `supports_edge()` return `false`. An fd already registered is
  `AlreadyExists` (epoll's `EEXIST`). `fdio_unsafe_fd_to_io(fd)` takes a
  reference; `NULL` is `EBADF`. Then `arm` (below). If arming fails, the
  registration is rolled back and the reference released.
- **`modify(fd, ev, mode)`**: an unknown fd is `NotFound`. If armed,
  `zx_port_cancel_key(port, 0, token)` and remove the token from
  `by_token`; then record the new `user_key` and `arm`.
- **`delete(fd)`**: an unknown fd is `NotFound`. Cancel if armed, remove both
  entries, `fdio_unsafe_release(io)`.
- **`arm(reg, ev)`**, under the state lock:
  - **No interest**: `!ev.readable && !ev.writable && !ev.is_interrupt() &&
    !ev.is_priority()` (`Event::none(key)`, which compio-driver's
    `FdQueue::event()` produces when an fd's queues empty). Leave the fd
    registered and disarmed (`token = 0`). A later `modify` or `delete`
    succeeds, it does not return `NotFound`.
  - Otherwise, POSIX events: `readable` -> `POLLIN | POLLPRI | POLLRDHUP |
    POLLHUP`; `writable` -> `POLLOUT | POLLHUP`; and from the interest's
    `EventExtra`, `is_interrupt()` -> `POLLHUP | POLLRDHUP`, `is_priority()`
    -> `POLLPRI`, so `Event::none(k).with_interrupt()` and `.with_priority()`
    work as polling documents them (fdio adds `POLLERR` itself). This mapping
    is the backend's own, so fdio's missing `POLLRDNORM` never matters.
    *Found in implementation:* fdio's zxio types (pipes, sockets) map only
    `POLLIN`, `POLLOUT` and `POLLRDHUP`, and report a peer's close as
    `POLLIN | POLLRDHUP`, never `POLLHUP`
    (`sdk/lib/zxio/transitional.cc:88-121`). So on Fuchsia polling's
    "interrupt" is either flag, both when arming and when `is_interrupt()`
    reports. On a pipe, a priority-only interest maps to no signal at all and
    is refused as `Unsupported` (§4.2's rule), not silently never armed.
  - `fdio_unsafe_wait_begin(io, events, &h, &sigs)`.
  - **`h` valid and `sigs != 0`**: new token,
    `zx_object_wait_async(h, port, token, sigs, 0)`, record the token.
  - **`h == ZX_HANDLE_INVALID` or `sigs == 0`** (an fd that cannot be waited
    on): never pass the invalid handle on. Do what fdio's `ppoll` does for
    such an fd: compute its readiness with `fdio_unsafe_wait_end(io, 0)`. If
    that reports any requested event, deliver it at once by queuing a user
    packet with a fresh token and the events in its payload, through the same
    one-shot path. If it reports none, the fd can never become ready, and
    `add` or `modify` fails with `Unsupported` rather than hanging a waiter.
    compio never registers such an fd today (its file I/O is blocking ops);
    this keeps parity with what the poll(2) backend did.
  - **Cancelling such a user packet.** `modify` and `delete` call
    `zx_port_cancel_key` on its token too. The F33 kernel does remove queued
    user packets with a matching key
    (`zircon/kernel/object/port_dispatcher.cc:502-545`, `CancelKey` passes
    no handle, so any queued packet with the key matches), but the syscall's
    documentation only describes `zx_object_wait_async` waits. The backend
    therefore does **not** rely on it: a user packet that survives is
    dropped by the token check (§4.4), as is any stale signal packet.

### 4.3 `notify`

`zx_port_queue(port, {key: NOTIFY_PACKET_KEY, type: USER})`.
`ZX_ERR_SHOULD_WAIT` (the port's packet limit) is taken as success: a wake-up
is already queued. The outer `notified` flag in `lib.rs` keeps at most one or
two notify packets outstanding, and `wait_deadline` consumes every one it
sees (§4.4), so they cannot accumulate.

### 4.4 `wait_deadline(events, deadline)`

**New events are appended, never cleared.** `Poller::wait`'s contract
(`lib.rs:695-697`) is that new events are appended to `events` and the
caller clears it; `epoll.rs`, `port.rs` and `poll.rs` all append. The
backend keeps a local `added: usize` for step 6, and never calls
`events.clear()`.

1. **A full buffer returns at once.** If `events` already holds
   `events.capacity()` entries, return `Ok(())` without calling
   `zx_port_wait`. A one-shot packet is never dequeued with nowhere to put
   it; it stays on the port for the next wait.
2. **Convert the deadline.** `None` -> `ZX_TIME_INFINITE`. `Some(d)` with
   `d <= Instant::now()` -> `0` (any past time returns at once; no clock
   read). Otherwise `zx_clock_get_monotonic()` plus
   `d.saturating_duration_since(Instant::now())` in nanoseconds, saturating,
   clamped to `ZX_TIME_INFINITE` (`i64::MAX`).
3. **Block once**: `zx_port_wait(port, deadline, &packet)`.
   `ZX_ERR_TIMED_OUT` returns `Ok` with no events.
4. **Drain without blocking**: `zx_port_wait(port, 0, &packet)` until
   `ZX_ERR_TIMED_OUT` or until `events` is full (`len == capacity`).
5. **Each packet** (from steps 3 and 4):
   - `NOTIFY_PACKET_KEY` (user): note the wake-up and consume it; it takes
     no slot in `events`.
   - Any other key: under the state lock, look the token up in `by_token`.
     Unknown (cancelled by a racing `modify` or `delete`), or not the fd's
     current `token`: **drop it silently**. A packet whose `status` is not
     `ZX_OK` is dropped the same way and the fd disarmed. Otherwise:
     disarm (`token = 0`, one-shot); translate the signals with
     `fdio_unsafe_wait_end(io, packet.signal.observed)` **while still holding
     the lock**, so a concurrent `delete` cannot release `io` underneath; or,
     for a §4.2 user packet, take the events from its payload. Push
     `Event { key: user_key, readable, writable, extra }`, with `readable` =
     any of `IN | PRI | HUP | ERR | RDHUP` and `writable` = any of
     `OUT | HUP | ERR` (the masks `port.rs` and `poll.rs` use), and the POSIX
     flags in `extra`, so `is_interrupt()` and `is_priority()` report what
     happened. `added += 1`.
     *Found in implementation:* a signal packet's `observed` holds **every**
     signal asserted on the object, not only the requested ones, so the
     translated events are first masked to the interest plus
     `POLLERR | POLLHUP | POLLNVAL`, as fdio's own `ppoll` masks them.
     Otherwise a readable-only fd could report writable. If the mask leaves
     nothing, the fd is armed again instead of being left disarmed with no
     event delivered. That re-arm waits until the drain is over, and the wait
     then returns as a spurious wake-up (polling allows one). An fdio type
     whose `wait_begin` and `wait_end` disagreed would otherwise queue a
     packet the drain dequeues at once, a spin inside one call (review,
     2026-12-20).
6. **Stale packets only.** If the packets that woke step 3 were all stale
   (`added == 0` and no notify) and
   `deadline.map_or(true, |d| Instant::now() < d)`, go back to step 2. An
   expired or zero deadline never waits again. Stale packets are finite, so
   this cannot spin, and the caller never sees a wake-up that carried
   nothing.

The state lock is never held across `zx_port_wait`. `add`, `modify` and
`delete` from other threads are therefore never blocked by a waiter; the port
itself is thread-safe.

### 4.5 `Events`, `EventExtra`, `Drop`

- `Events` is a `Vec` of translated entries (key, readable, writable, POSIX
  flags), reused between waits; translation happens in `wait_deadline`
  because `fdio_unsafe_wait_end` needs the `io` reference.
- `EventExtra` keeps the POSIX flags and offers what `port.rs`'s does
  (`empty`, `set_hup`, `set_pri`, `is_hup`, `is_pri`, `is_connect_failed`,
  `is_err`), so polling's `Event` API is the same on every target.
- `Drop` closes the port (which cancels every wait and frees every queued
  packet), then releases every held `fdio_t` reference.
- `lib.rs`'s `raw_fd_impl` stays off on Fuchsia (its `cfg` lists the targets
  that have one fd for their poller), which is why compio-driver's S3.1 gate
  stays.

### 4.6 The fd lifetime contract

polling's `add` requires the fd to stay open until it is deleted. Two cases:

- **The peer closes** (the other end of a pipe or socket): the registered
  fd's handle gets `PEER_CLOSED`, which fdio reports as `POLLHUP`, so the
  waiter is woken with a readable event. This is a tested case (§6.1, 9).
- **The registered fd itself is closed before `delete`**: this breaks
  `add`'s contract, but it is still safe. The backend's `fdio_t` reference
  keeps the object and its handle alive, so a pending wait stays valid, and
  `delete(fd)` (by number) still cancels it and releases the reference: no
  use-after-free and no `ZX_ERR_BAD_HANDLE`. A new fd that reuses the number
  before `delete` is the caller's bug, as on every backend.

---

## 5. Performance and security

**Performance.**

- **Idle**: one thread blocked in `zx_port_wait`: no CPU and no syscalls,
  instead of one core at 100%.
- **Per wake-up**: one `zx_port_wait` plus one non-blocking drain call.
- **Per arm**: one `zx_object_wait_async`; `modify` adds one
  `zx_port_cancel_key`. fdio's `wait_begin` and `wait_end` make no syscall.
- **Allocations**: one map entry per registered fd; none per wait (`Events`
  is reused). Out of scope: compio-driver's `Driver::poll` makes a fresh
  `Events` on every call (`std::mem::take` in `with_events`), which is
  upstream's and costs an allocation only per wake-up once the loop blocks.

**Security.** No capability, route or protocol changes. The new `unsafe`
code is FFI with documented invariants: the `fdio_t` reference is held for as
long as its handle is used, the handle is borrowed and never closed, and the
packet layout is checked at compile time. polling is already in the image;
check whether the tree's crate review (the allowlist behind
`//build/validate:non_production_tag`, see DEBT10) needs an entry for a
forked crate with new `unsafe`, and record the answer in the close-out.

---

## 6. Test plan

### 6.1 `camellia_polling_tests` (hermetic, on device)

polling's own tests are not built for vendored crates, so a Camellia
test-only crate exercises the backend through polling's public API (polling
promoted to a direct dependency in `Cargo.toml`, §2). Cases:

1. `notify()` from another thread wakes an infinite `wait`.
2. `notify()` before `wait`: the next `wait` returns at once (no lost
   wake-up).
3. A deadline wait times out on time; a zero deadline returns at once.
4. **The regression**: an infinite `wait` with nothing registered stays
   blocked (still waiting after 500 ms), then a `notify()` releases it.
5. A pipe's read end reports readable after a write, with the caller's key.
6. A pipe's write end reports writable.
7. One-shot: after an event, nothing more until `modify` re-arms.
8. **compio-driver's lifecycle**: `add` with `Event::none(k)` reports
   nothing; `modify` to readable reports the event.
9. Peer close reports readable (`POLLHUP`).
10. **Stale packets**: `modify` that changes the key while a packet is
    already queued reports only the new key; `delete` while a packet is
    queued reports nothing.
11. **A `notify()` burst**: N threads x M calls while one waiter loops. The
    waiter is woken, and once the burst ends a zero-deadline `wait` returns
    nothing (no notify packets left behind, no `ZX_ERR_SHOULD_WAIT`).
12. Errors: `add` of a registered fd is `AlreadyExists`; `modify` or
    `delete` of an unknown fd is `NotFound`; a non-one-shot mode is
    unsupported.
13. An fd that cannot be waited on behaves as §4.2 says (ready at once, or
    `Unsupported`).
14. **Append, never clear**: events already in the buffer are kept. Assert
    on `events.len()` before and after: `Poller::wait` returns
    `events.len()`, the buffer's total after appending (`lib.rs:768`), not
    the number of new events its documentation describes.
15. **A full buffer**: `wait` on a full `Events` returns at once with no new
    events (`events.len()` unchanged), and the ready packet is still
    delivered by the next `wait` after a `clear()`.
16. **Interrupt and priority interests**: `Event::none(k).with_interrupt()`
    is woken by peer close and reports `is_interrupt()`; an interest of
    `Event::none(k).with_priority()` alone is armed (not treated as no
    interest).
17. **An expired deadline after stale packets**: with a stale packet queued
    (a `modify` racing it) and a zero deadline, `wait` returns at once and
    does not wait again.
18. **Through compio**: a compio runtime on its own thread runs a
    `spawn_blocking` round trip (it completes: the wake-up is not lost), then
    sits idle. Over 1 s the runtime thread's own `cpu_time`
    (`ZX_INFO_TASK_RUNTIME` of a duplicate of its thread handle, so tests
    running in parallel cannot skew it) grows by less than 5 ms. With the
    poll(2) backend it grows by about 1 s. This is the bug's own regression
    test.

The F33 kernel removes a key's queued packets on `zx_port_cancel_key`, so a
stale packet cannot be produced on purpose: tests 10 and 17 pin the
observable behaviour, and the token check (§4.4) is defence in depth.

### 6.2 T3 scenario `files_idle_cpu`

On the live desktop, following CLAUDE.md's evidence rule (a quiescence check
needs a liveness precondition):

1. Open Files through the launcher and wait for its window to present and
   its first folder scan (liveness).
2. Open the System Monitor (`Mod+Shift+Escape`).
3. Wait for at least three new samples (`monitor/samples_total`).
4. Assert that Files' CPU over that window is at most 2%.

(Mechanism decided 2026-12-20.) The measurement is the product's own: the monitor already computes each
app's CPU as the rate of `ZX_INFO_TASK_RUNTIME.cpu_time` over its sample
interval (`camellia_monitor/src/cpu.rs`). It is a window, not an
instantaneous reading, so it does not flake under host load. Two small
additions:

- the monitor app publishes each listed app's share as
  `ui/apps/<app id>/cpu_permille` in Inspect;
- the harness's `value` step gains an `at_most` comparator, beside `equals`
  and `contains`.

### 6.3 Acceptance

1. `fx test camellia_polling_tests`, `camellia_files_tests` and
   `cosmic_files_client_tests` pass.
2. **On FEMU, Files idle**: its compio thread is `blocked` in ten `ps -T`
   samples; a 2 s `kernel:syscall` trace shows no syscall from it; the
   System Monitor shows Files under 1%.
3. **The file chooser and the Text Editor**: no `running` thread while idle.
   Neither starts a compio runtime today (§1), so this guards against a
   future change that makes one start.
4. **DEBT16's loop**: `files_trash`, `files_trash_empty`, `files_drag` and
   `drag_file_to_editor`, 20 times each (80/80). No crash, and **no hang**:
   every scenario finishes within its usual time, which is the lost wake-up
   risk §1 names.
5. `files_idle_cpu` passes; a full `run_all` is GREEN.

---

## 7. Steps

1. This design and the DEBT19 entry in `tech_debt.md`.
2. Fork polling (`forks/polling-3.11.0`, `README.fuchsia`), point
   `Cargo.toml` at it, regenerate (`fx update-rustc-third-party`), and build
   with the poll(2) backend unchanged: proves the plumbing alone.
3. `src/fuchsia.rs` and the `lib.rs` arm; `camellia_polling_tests` (§6.1).
4. Revert DEBT16's compio-driver hunk and its `README.fuchsia` paragraph.
5. Monitor Inspect, the `at_most` comparator, `files_idle_cpu` (§6.2).
6. Bless everything in `third_party_patches/` (§2).
7. Acceptance (§6.3). Close-out here; DEBT19 moves to Done; DEBT16's row
   gets a line naming the real cause; one line in ROADMAP.md; and a platform
   gotcha in CLAUDE.md: *fdio's `poll` ignores `POLLRDNORM` and
   `POLLWRNORM`, and with no waitable fd it returns 0 at once, timeout or
   not.*

Commits: (a) the polling fork and backend with its tests and the DEBT16
revert, as one behaviour change; (b) the monitor Inspect property, the
harness comparator and the scenario. Each with a full `run_all`.

---

## 8. Risks

- **Upstream declines the backend.** mio once had a Fuchsia backend and
  dropped it for lack of a maintainer. Then we carry one self-contained file
  and a `cfg` arm, still the smallest fork on offer. A polling update means
  re-applying them; its backend interface rarely changes.
- **Raw FFI ABI.** The packet layout and the call signatures are written by
  hand. They are stable vDSO and fdio ABI, checked against the headers (§3)
  and by a compile-time size check.
- **One-shot semantics differ from epoll's at the edges** (a `modify` racing
  a packet already queued). The token check (§4.4) and tests 10, 11 and 17 cover
  it.
- **Behaviour change for a non-waitable fd** if §4.2's parity rule is wrong
  for some fdio type. compio does not register one today; test 13 pins it.

---

## 9. Upstream follow-ups (after close-out, not part of this task)

Decided 2026-12-20: at close-out, the PR description and the bug report are
written out here, ready to send; the maintainer decides whether and when to
file them.

- **smol-rs/polling**: offer the Fuchsia backend (9.1).
- **Fuchsia fdio**: `ppoll`'s two faults (9.2).
- **compio**: nothing now that DEBT16 is reverted. The S3.1 gate is a Fuchsia
  `cfg` that could be offered too.

### 9.1 Pull request to smol-rs/polling

**Title:** Add a Zircon port backend for Fuchsia

> On Fuchsia, polling uses its poll(2) backend over fdio's POSIX emulation.
> That backend registers its notify pipe with `POLLRDNORM`, which fdio does
> not map to a Zircon signal; fdio then skips the fd and, with nothing else
> registered, `ppoll` returns 0 at once without entering the kernel. Any
> `Poller::wait` with no ready source returns immediately, so an event loop
> built on it (compio's, for one) spins a core forever.
>
> This adds `src/fuchsia.rs`, selected ahead of the poll(2) backend on
> `target_os = "fuchsia"`. It waits on a Zircon port (`zx_port_wait`);
> `notify()` queues a user packet; file descriptors are armed one-shot through
> `fdio_unsafe_wait_begin` + `zx_object_wait_async` under internal tokens,
> cancelled with `zx_port_cancel_key` on `modify`/`delete`, and a packet whose
> token is no longer current is dropped. Oneshot mode only: `supports_level`
> and `supports_edge` are false (the poll(2) backend offers level mode; a
> caller that needs it checks `supports_level`, as polling documents, and
> compio does not). Events are appended to the caller's buffer, never cleared; a
> full buffer returns at once; a passed deadline returns `Ok` with nothing
> new. fdio reports a pipe or socket's peer close as `POLLRDHUP`, so
> `is_interrupt()` means `POLLHUP` or `POLLRDHUP` here. An fd fdio cannot wait
> on is reported ready at once if it already is, else refused with
> `Unsupported`. Raw `extern "C"` declarations, no new dependency; MSRV
> unchanged. No new unsafe outside FFI calls, each with a `SAFETY` comment.
>
> Tested on Fuchsia (x64 emulator) with an 18-case suite: readiness and keys,
> one-shot re-arm, `modify`/`delete` racing a queued packet, notify bursts and
> cross-thread wake-ups, deadlines (zero, past, infinite), a full buffer,
> peer close, non-waitable fds, and an idle compio runtime, which now uses 0 ns
> of CPU per second instead of a whole core.

### 9.2 Bug report to Fuchsia (component: fdio)

**Title:** `ppoll` returns 0 immediately when no fd has a waitable signal,
and ignores `POLLRDNORM`/`POLLWRNORM`

> **What happens.** `ppoll` (`sdk/lib/fdio/unistd.cc`, around lines
> 1949-1956) skips an fd whose `wait_begin` yields no signals. If every fd is
> skipped (`nitems == 0`), it returns 0 at once, without waiting out the
> timeout and without a syscall. Separately, `POLLRDNORM` and `POLLWRNORM`
> map to nothing: neither in `remote::wait_begin` (`sdk/lib/fdio/zxio.cc`,
> around lines 248-270) nor in zxio's `zxio_wait_begin_inner`
> (`sdk/lib/zxio/transitional.cc`, lines 88-121), which maps only `POLLIN`,
> `POLLOUT` and `POLLRDHUP` (so `POLLHUP` and `POLLPRI` alone wait on nothing
> either).
>
> **Effect.** polling 3.x (smol-rs) registers its wake-up pipe with
> `POLLRDNORM` only. Every wait with no other ready fd returns 0
> immediately, and an event loop on it (compio) spins a core indefinitely.
>
> **Expected.** As on Linux: `POLLRDNORM` treated as `POLLIN` and
> `POLLWRNORM` as `POLLOUT` for pipes and sockets; and when no fd can be
> waited on, `ppoll` waits out its timeout (or reports `POLLNVAL` for the
> fds it cannot wait on) instead of returning 0 at once.
>
> **Repro.** `pipe2(O_NONBLOCK)`; `struct pollfd p = {fd[0], POLLRDNORM}`;
> `poll(&p, 1, 1000)` returns 0 at once instead of after 1 s.

---

## 10. Close-out

Landed 2026-12-20 in two commits on `dev`: the polling fork, its backend,
`camellia_polling_tests` and DEBT16's revert; then the System Monitor's
`ui/apps/<id>/cpu_permille`, the harness's `at_most` and `files_idle_cpu`.

**What was built.** §4 as designed, with four changes that implementation
or review found:
- *Hang-ups* (§4.2): fdio's zxio types report a peer's close as `POLLRDHUP`,
  never `POLLHUP`, and map `POLLHUP`, `POLLPRI` and `POLLERR` alone to no
  signal, so polling's interrupt is either flag on Fuchsia. Test 16 failed on
  the first device run with `with_interrupt()` on a pipe refused as not
  waitable; that is how it was found.
- *Masking* (§4.4 step 5): a signal packet's `observed` is every asserted
  signal, so events are masked to the interest, as fdio's own `ppoll` does.
- *Deferred re-arm* (§4.4 step 5, review): a packet the mask empties re-arms
  its fd after the drain, and the wait returns as a spurious wake-up, so an
  fdio type whose `wait_begin` and `wait_end` disagreed costs a round trip
  per call instead of a spin inside one.
- *Tests* (§6.1): test 6 uses a pipe's write end; test 18 measures the
  compio thread's own CPU time, not the process's; the stale-packet tests
  (10, 17) pin observable behaviour, since the F33 kernel removes cancelled
  packets.

**Measured.**
- `camellia_polling_tests`: 18/18 on FEMU. Test 18, an idle compio
  runtime: **0 ns of CPU in 1 s** (the poll(2) backend: about 1 s). Test 13:
  a package file is refused as not waitable.
- Files on FEMU, idle: five `ps -T` samples, every thread `blocked` (before:
  the compio thread `running` in every sample). A 2 s `kernel:syscall`
  trace: the compio thread made none (parked in `zx_port_wait`); Files' only
  syscalls were 32 `nanosleep`s by notify's two debouncer threads (polled
  folder watching, now DEBT20).
- `files_idle_cpu` passes: it waits directly on
  `ui/apps/org.camelliadesktop.Files/cpu_permille` `at_most` 20. Instead of
  first counting `samples_total` as §6.2 planned, it relies on the Monitor
  publishing an app's value only once the app has a CPU rate, so a
  pre-sample 0 never satisfies it.
- DEBT16's loop: `files_trash`, `files_trash_empty`, `files_drag`,
  `drag_file_to_editor` 20 times each, **80/80**, no panic or `WouldBlock` in
  the device log.
- `run_all.py`: GREEN (host; build; unit 70/70; golden 118 scenarios).
- `check-blessed.sh` and `tools/format.py --check` pass; the backend builds
  with `-D warnings -D unsafe_op_in_unsafe_fn` and no clippy warning.

**Not measured.** The file chooser and the Text Editor start no compio
runtime (§1), so they were not re-measured; DEBT21 covers every app.

**Follow-ups.** Upstream texts in §9, for the maintainer to file. Recorded in
`tech_debt.md`: DEBT20 (folder watching over `fuchsia.io/Directory.Watch`),
DEBT21 (an idle-CPU check for every app), DEBT22 (whether tokio's I/O driver
works on F33's mio).

**Lesson.** fdio's `poll` is a translation layer, not Linux: an unmapped
flag waits on nothing and an all-unmapped `ppoll` returns at once. A spin
that costs a core shows in no counter Camellia had; it took a screenshot of
the System Monitor. Measure idle cost per app (DEBT21), and give anything
resting on `poll` semantics a device test (CLAUDE.md).
