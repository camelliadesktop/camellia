# DEBT22: tokio's I/O driver on Fuchsia

Status: done (2026-12-21); a measurement for future ports, close-out in section 6. Tracking: `tech_debt.md` DEBT22.

## 1. Context

On Fuchsia, iced's tokio runtime enables only the time driver
(`forks/libcosmic/iced/futures/src/backend/native/tokio.rs`), and
libcosmic's own `tokio` feature, whose executors call `enable_all()`
(`forks/libcosmic/src/executor/{single,multi}.rs`), is off. A8 §14.2 gives
the reason: mio "has no Fuchsia backend", falls to its `shell` stub, and
`enable_all()` panics at start-up. Nothing in Camellia needs `tokio::net`
today, so nobody has looked again.

### 1.1 Facts this spike rests on (checked 2026-12-20)

- **A8 §14.2's premise is stale.** The F33 tree builds mio 1.2.1 with
  `os-poll`, `net` and `os-ext` for every target
  (`//third_party/rust_crates/BUILD.gn`, `mio-v1_2_1`, unconditional
  rustflags). On Fuchsia mio selects `sys/unix/selector/poll.rs` (its
  `poll(2)` selector) and `waker/eventfd.rs`
  (`vendor/mio-1.2.1/src/sys/unix/mod.rs:17-110`). tokio is built with `net`
  on Fuchsia as well (the in-tree fork, `forks/tokio-1.53.1`, differs from
  upstream only in `net/unix/ucred.rs`). So a runtime with the I/O driver
  should now start; whether it then works has not been measured.
- **mio's `poll(2)` selector rests on fdio's `poll` emulation**, the layer
  DEBT19 mapped. What it asks for fits what fdio waits on: readable is
  `POLLIN | POLLRDHUP`, writable `POLLOUT` (`poll.rs:519-521`); fdio maps
  exactly these for sockets, and its eventfd maps `POLLIN` to a real signal
  (`sdk/lib/fdio/event.cc`, `fdio_event_wait_begin`). The waker's fd is
  always in the set, so a wait never has nothing to wait on (DEBT19's
  `ppoll` returning 0 at once).
- **mio emulates edge triggering**: an fd's reported events leave its
  interest until an operation on it returns `WouldBlock`
  (`IoSourceState::do_io` re-registers). An idle writable socket should be
  reported once, not every wait. This is the property most likely to fail,
  and an idle-CPU measurement is the only proof.
- **No device evidence upstream.** Upstream Fuchsia's HTTP and socket
  libraries use tokio on the host only (`src/lib/fuchsia-hyper`,
  `src/lib/fuchsia-async/src/net/portable`); on Fuchsia they use
  `fuchsia_async`.

## 2. Goal and non-goals

Goal: measure, on device, whether a tokio runtime with the I/O driver
starts, carries TCP, UDP and Unix-stream traffic correctly, wakes on time,
and blocks when idle; then correct A8 §14 and state the rule as a measured
fact.

Non-goals (the user's decision, 2026-12-20): no product change and no
opt-in knob. Camellia builds its networked apps natively (a weather client
included, section 5), so the spike is a measurement for future ports only:
DEBT22 closes when it is recorded, whatever it finds. A knob, or a mio fix
should the spike fail, waits for a port that needs `tokio::net`.

## 3. Design

A hermetic test package, `camellia_tokio_net_tests`, laid out like
upstream's `fuchsia-async-tests`: the test component has a `netstack3`
child and uses its `fuchsia.posix.socket.Provider`, so `127.0.0.1` exists
with no network. The test uses tokio exactly as the tree builds it for
Fuchsia (`//third_party/rust_crates:tokio`).

Every traffic case runs on both runtime shapes an app would use: a
current-thread runtime and iced's shape, multi-thread with one worker,
each with `enable_io()` and `enable_time()`.

| # | Case | What it proves |
|---|---|---|
| 1 | `enable_all()` builds, both shapes | A8 §14.2's panic is gone |
| 2 | TCP echo of 1 MiB over loopback | readiness both ways, `WouldBlock` re-arms |
| 3 | A writer blocked on a full buffer resumes when the peer reads 300 ms later | `POLLOUT` comes back after a full buffer |
| 4 | A peer's close reads as end of stream, within 1 s | fdio's `POLLIN \| POLLRDHUP` |
| 5 | Connecting to a closed port fails, within 1 s | the non-blocking connect's error path |
| 6 | UDP round trip | datagram sockets |
| 7 | Unix stream pair round trip | `socketpair` over Zircon sockets |
| 8 | A task woken from another thread runs within 100 ms | the eventfd waker |
| 9 | `sleep(100 ms)` with the I/O driver ends in [100, 300) ms | timers through the reactor's timeout |
| 10 | Idle, nothing registered: under 2 ms of CPU per second | the waker alone does not spin |
| 11 | Idle with a listener, an idle connected pair, a UDP socket and a Unix stream all waiting: under 2 ms per second | an idle writable socket does not spin |

Added during the spike (section 6), each asserting a defect so that it
fails, and the close-out is revisited, when the defect goes away:

| # | Case | What it pins |
|---|---|---|
| 12 | `known_defect_mios_own_constructors_make_blocking_sockets` | mio's `TcpListener::bind`, `TcpStream::connect`, `UdpSocket::bind` are blocking; accepted sockets, `TcpSocket` and `from_std` are not |
| 13 | `known_defect_unix_stream_pair_is_refused` | `UnixStream::pair` fails `EPROTOTYPE` |
| 14 | `known_defect_std_set_nonblocking_is_refused` | std's `set_nonblocking` fails `ENOTTY` on a socket |
| 15 | `known_defect_a_half_closed_stream_loses_its_reads` | after `shutdown(Write)` the socket polls `OUT\|HUP`, and the next read that would block fails `NotFound` |

Cases 2-11 make their sockets the way a port must (row 12): `TcpSocket`,
or a std socket made non-blocking with socket2 and wrapped with
`from_std`.

The idle cases measure the whole test process's CPU time
(`zx::Process::get_runtime_info`), as `camellia_fs_watch_tests` does; the
netstack is another component and is not counted.

## 4. Outcomes

Planned: if all pass, record the rule as measured; if any fail, record what
and how, and leave the fix to the port that needs it. The result was
mixed (section 6): the reactor works, four socket paths do not.

## 5. The app that would need it (survey, 2026-12-20)

Checked each repository's `Cargo.toml` for an HTTP client, websocket or
tokio `net`:

- **pop-os apps**: only cosmic-store (reqwest: Flathub metadata and
  images). Camellia has its own store; not a port candidate. cosmic-player's
  network streams go through GStreamer, not tokio. cosmic-applets' `full`
  serves D-Bus (zbus), which has no Fuchsia counterpart.
- **Community apps**:
  - **Forecast** (`cosmic-utils/forecast`, GPL-3.0, ~2,000 lines): a weather
    app. Async reqwest to api.met.no (no key) and geocode.maps.co (a free
    key the user supplies), plus `public-ip-address` (blocking) for an
    automatic location; libcosmic with its `tokio` feature. The best
    candidate: useful, small, and exactly the trigger case.
  - cosmic-ext-applet-weather (a panel applet, reqwest): the same use as a
    panel applet (F8 installs those).
  - Tasks and Tweaks (reqwest; for sync and theme downloads, not core),
    StarryDex (a Pokedex over PokeAPI), the Ollama applet (HTTP to a local
    server): less useful here.
- **Decision (2026-12-20): build natively, do not port.** A Camellia weather
  client makes its requests the way Camellia Play does
  (`camellia_play/src/main.rs`, `download_url`): `fuchsia_hyper`'s HTTPS
  client (hyper and rustls over `fuchsia_async` sockets, the stack
  pkg-resolver uses) on the runtime's worker through
  `shell::run_on_worker`, under the P7b network grant. That needs neither
  tokio's I/O driver nor reqwest.
- **What a port of Forecast would have needed**: reqwest is not in the tree
  (hyper 1, hyper-util, hyper-rustls and rustls are), so either reqwest is
  added with rustls (no OpenSSL) or Forecast's two requests are patched onto
  hyper-rustls; DNS through `getaddrinfo` (fdio's
  `fuchsia.net.name.Lookup`); and the per-app network grant (P7b).

## 6. Close-out

Measured 2026-12-21 on FEMU (`workbench_eng.x64`), `camellia_tokio_net_tests`,
15 of 15 passing on both runtime shapes.

### 6.1 What works: the reactor

With sockets made non-blocking, tokio's I/O driver over mio's `poll(2)`
selector and fdio behaves:

| Measurement | current-thread | one worker |
|---|---|---|
| Wake from another thread (eventfd waker) | 77-148 us | 84-206 us |
| `sleep(100 ms)` with the driver waiting | 100.5-101.3 ms | 100.2-101.2 ms |
| Idle, nothing registered (process CPU per second) | 30-49 us | 29-88 us |
| Idle with sockets of every kind waiting | 27-29 us | 28-38 us |
| A full send buffer on loopback | 264-395 KB | 264-657 KB |

1 MiB echoes intact, a writer on a full buffer resumes when the peer reads,
a peer's close and a refused connect are seen at once, and UDP and Unix
streams round-trip. mio's edge-trigger emulation holds: an idle writable
socket is reported once, not every wait, so nothing spins (DEBT19's failure
class does not apply).

### 6.2 What does not

1. **The I/O driver could not start at all.** The tree's libc (0.2.190)
   gave Fuchsia Linux's `EFD_CLOEXEC` (0x80000) instead of `O_CLOEXEC`
   (0x100); fdio's `eventfd` refuses the unknown bit with `EINVAL`, and
   mio's waker is an eventfd. `Builder::build()` returned the error (A8's
   panic is gone; mio no longer falls to its stub). **Fixed**: backported
   rust-lang/libc `e43b467f8e` (released in 0.2.192) into the tree's libc
   fork, blessed as `third_party_patches/libc-efd-cloexec.patch`; drop it
   at libc 0.2.192. This also fixes `eventfd(EFD_CLOEXEC)` for any Rust
   code on Fuchsia.
2. **mio's own constructors make blocking sockets** (row 12). mio's
   `new_socket` (`sys/unix/net.rs`) adds `SOCK_NONBLOCK` on Linux and the
   BSDs and `fcntl(O_NONBLOCK)` on Darwin; Fuchsia is in neither list. A
   read or write that should return `WouldBlock` blocks the runtime's
   thread: a 1 MiB echo hung the runtime past its own timeout. Accepted
   sockets are fine (`accept4`'s list includes Fuchsia). Upstream declined
   the one-line fix: tokio-rs/mio#2042, closed 2026-11-26, "Fuchsia is not
   supported". **Workaround**: `tokio::net::TcpSocket` (socket2,
   non-blocking on Fuchsia) instead of `TcpListener::bind` and
   `TcpStream::connect`, and std sockets made non-blocking with socket2
   then `from_std`. hyper-util's HTTP connector already does this
   (`socket2` + `set_nonblocking` + `TcpSocket::from_std_stream`), so a
   hyper or reqwest client avoids it; a server or UDP code must be patched.
3. **`UnixStream::pair` is refused** (row 13): mio passes `SOCK_NONBLOCK`
   in `socketpair`'s type, and fdio strips only `SOCK_CLOEXEC`
   (`sdk/lib/fdio/unistd.cc`), answering `EPROTOTYPE`. **Workaround**: std's
   pair, made non-blocking with socket2, then `from_std`.
4. **std's `set_nonblocking` fails `ENOTTY` on a socket** (row 14): std
   uses `ioctl(FIONBIO)`, which fdio does not serve for sockets. socket2
   uses `fcntl` and works. **Workaround**: socket2's `set_nonblocking`.
5. **A half-closed stream loses its reads** (row 15). zxio reports a local
   write shutdown as `POLLHUP` (`sdk/lib/zxio/socket.cc`, the stream
   socket's `wait_end`: `WRITE_DISABLED` adds `PEER_CLOSED`); on Linux
   `POLLHUP` means both directions are closed. mio's `poll(2)` selector
   stops watching an fd on `POLLHUP`, so the client of an HTTP/1.0-style
   exchange (send, `shutdown(Write)`, read the answer) gets `NotFound` from
   its first read that would block. **No workaround** but not to
   half-close; HTTP/1.1 clients (hyper) do not. A fix is a mio change
   (keep watching on `POLLHUP` while the read side is open) or a zxio one,
   neither Camellia's to carry today. Also: the libc crate has no
   `POLLRDHUP` for Fuchsia, so mio never asks for it there.

### 6.3 The rule (CLAUDE.md, platform facts)

- Camellia's own networking stays on `fuchsia_async` (Camellia Play's
  `fuchsia_hyper`; a native weather client the same way, section 5).
- A port that needs `tokio::net` turns on the I/O driver alone (never
  `enable_all()` for every libcosmic app), makes its sockets through
  `TcpSocket` or socket2 + `from_std`, never half-closes, and is held by
  the idle check (DEBT21). An HTTP client through hyper-util is fine as it
  is.
- No opt-in knob was built (section 2); a port that needs one adds it to
  the libcosmic fork's executor.

### 6.4 Departures from the design

- Four `known_defect_*` cases were added (rows 12-15) and cases 2-11 moved
  to non-blocking socket paths, so that they measure the reactor rather
  than mio's socket creation.
- A8 §14.2 and §14.4 carry a dated correction pointing here.
