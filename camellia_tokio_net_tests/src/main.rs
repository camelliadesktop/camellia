// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! DEBT22: does tokio's I/O driver work on Fuchsia?
//!
//! The F33 tree builds mio with `os-poll`, so on Fuchsia a tokio runtime with
//! the I/O driver waits in mio's `poll(2)` selector, over fdio's `poll`
//! emulation (DEBT19's layer), with an eventfd as its waker. These cases
//! measure it on device: traffic over the test netstack's loopback, the
//! wakeups readiness depends on, and that an idle runtime blocks. Each
//! traffic case runs on a current-thread runtime and on iced's shape, a
//! multi-thread runtime with one worker. Design:
//! `documentation/debt22_tokio_io_driver.md`.
//!
//! mio's own socket constructors (`TcpListener::bind`, `TcpStream::connect`,
//! `UdpSocket::bind`) make blocking sockets on Fuchsia, and its
//! `UnixStream::pair` is refused by fdio (the `known_defect_*` cases). The
//! other cases therefore make their sockets the way a port must, and the way
//! hyper-util already does: `TcpSocket` (socket2, non-blocking), or a std
//! socket set non-blocking and wrapped with `from_std`.

use std::future::Future;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::fd::{AsRawFd as _, RawFd};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UdpSocket, UnixStream};
use tokio::runtime::{Builder, Runtime};
use tokio::time::{sleep, timeout};
use zx::Task as _;

const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// A case that has not finished by then is hung, not slow.
const HUNG: Duration = Duration::from_secs(20);

/// The idle budget: the whole test process's CPU time over one second.
const IDLE_BUDGET: Duration = Duration::from_millis(2);

fn current_thread() -> Runtime {
    Builder::new_current_thread().enable_io().enable_time().build().unwrap()
}

fn one_worker() -> Runtime {
    Builder::new_multi_thread().worker_threads(1).enable_io().enable_time().build().unwrap()
}

/// Runs `case` as a spawned task (on the worker, for the multi-thread
/// runtime) on both runtime shapes.
fn on_both<F, Fut>(case: F)
where
    F: Fn() -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    for (name, rt) in [("current_thread", current_thread()), ("one_worker", one_worker())] {
        println!("runtime: {name}");
        rt.block_on(async {
            timeout(HUNG, tokio::spawn(case()))
                .await
                .unwrap_or_else(|_| panic!("{name}: hung"))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
        });
    }
}

/// A listener on loopback, non-blocking (`TcpSocket`, not mio's `bind`).
fn listen() -> TcpListener {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind(LOOPBACK).unwrap();
    socket.listen(16).unwrap()
}

/// A non-blocking connect (`TcpSocket`, not mio's `connect`).
async fn connect(addr: SocketAddr) -> std::io::Result<TcpStream> {
    TcpSocket::new_v4()?.connect(addr).await
}

/// Sets O_NONBLOCK with fcntl, as socket2 does. std's `set_nonblocking`
/// uses `ioctl(FIONBIO)`, which fdio refuses on sockets (`ENOTTY`; see
/// `known_defect_std_set_nonblocking_is_refused`).
fn nonblocking<T: std::os::fd::AsFd>(socket: T) -> T {
    socket2::SockRef::from(&socket).set_nonblocking(true).unwrap();
    socket
}

/// A UDP socket on loopback: std's, made non-blocking, then tokio's.
fn udp() -> UdpSocket {
    UdpSocket::from_std(nonblocking(std::net::UdpSocket::bind(LOOPBACK).unwrap())).unwrap()
}

/// A Unix stream pair: std's, made non-blocking, then tokio's.
fn unix_pair() -> (UnixStream, UnixStream) {
    let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
    (UnixStream::from_std(nonblocking(a)).unwrap(), UnixStream::from_std(nonblocking(b)).unwrap())
}

async fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = listen();
    let addr = listener.local_addr().unwrap();
    let (client, accepted) = tokio::join!(connect(addr), listener.accept());
    (client.unwrap(), accepted.unwrap().0)
}

fn is_nonblocking(fd: RawFd) -> bool {
    // SAFETY: F_GETFL reads the flags of an fd this test owns.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    assert!(flags >= 0, "F_GETFL: {}", std::io::Error::last_os_error());
    flags & libc::O_NONBLOCK != 0
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

#[test]
fn enable_all_builds_a_runtime_with_the_io_driver() {
    // A8 §14.2: this panicked when mio fell to its `shell` stub.
    for (name, rt) in [
        ("current_thread", Builder::new_current_thread().enable_all().build()),
        ("one_worker", Builder::new_multi_thread().worker_threads(1).enable_all().build()),
    ] {
        let rt = rt.unwrap_or_else(|e| panic!("{name}: {e}"));
        // A registration reaches the selector, not a stub.
        rt.block_on(async { listen() });
    }
}

#[test]
fn tcp_echoes_a_mebibyte_over_loopback() {
    on_both(|| async {
        let (client, server) = tcp_pair().await;
        // No half-close (see known_defect_a_half_closed_stream_loses_its_reads):
        // the echo stops at the peer's full close.
        let echo = tokio::spawn(async move {
            let (mut from, mut to) = server.into_split();
            tokio::io::copy(&mut from, &mut to).await.unwrap();
        });
        let data = pattern(1 << 20);
        let (mut from, mut to) = client.into_split();
        let sent = data.clone();
        let writer = tokio::spawn(async move {
            to.write_all(&sent).await.unwrap();
            to
        });
        let mut back = vec![0; data.len()];
        from.read_exact(&mut back).await.unwrap();
        drop((from, writer.await.unwrap()));
        echo.await.unwrap();
        assert!(back == data, "the echo differs");
    });
}

#[test]
fn a_writer_on_a_full_buffer_resumes_when_the_peer_reads() {
    on_both(|| async {
        let (client, mut server) = tcp_pair().await;
        // Fill the connection until the socket says WouldBlock.
        client.writable().await.unwrap();
        let chunk = vec![7u8; 64 * 1024];
        let mut filled = 0;
        loop {
            match client.try_write(&chunk) {
                Ok(n) => filled += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
            assert!(filled < 512 << 20, "never full after {filled} bytes");
        }
        assert!(filled > 0);
        println!("full after {filled} bytes");
        // The peer starts reading only later; the write must resume then.
        let more = 1 << 20;
        let reader = tokio::spawn(async move {
            sleep(Duration::from_millis(300)).await;
            let mut buf = vec![0; filled + more];
            server.read_exact(&mut buf).await.unwrap();
        });
        let mut client = client;
        client.write_all(&pattern(more)).await.unwrap();
        reader.await.unwrap();
    });
}

#[test]
fn a_peers_close_reads_as_end_of_stream() {
    on_both(|| async {
        let (mut client, server) = tcp_pair().await;
        // The reader waits first, so the close is an edge it must be woken by.
        let reader = tokio::spawn(async move {
            let mut buf = [0; 16];
            client.read(&mut buf).await.unwrap()
        });
        sleep(Duration::from_millis(100)).await;
        drop(server);
        let n = timeout(Duration::from_secs(1), reader)
            .await
            .expect("the close was not seen within 1 s")
            .unwrap();
        assert_eq!(n, 0);
    });
}

#[test]
fn connecting_to_a_closed_port_fails() {
    on_both(|| async {
        let listener = listen();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let result = timeout(Duration::from_secs(1), connect(addr))
            .await
            .expect("the refusal was not seen within 1 s");
        assert_eq!(result.unwrap_err().kind(), ErrorKind::ConnectionRefused);
    });
}

#[test]
fn udp_round_trip() {
    on_both(|| async {
        let (a, b) = (udp(), udp());
        let (a_addr, b_addr) = (a.local_addr().unwrap(), b.local_addr().unwrap());
        let receiver = tokio::spawn(async move {
            let mut buf = [0; 64];
            let (n, from) = b.recv_from(&mut buf).await.unwrap();
            b.send_to(&buf[..n], from).await.unwrap();
            (buf[..n].to_vec(), from)
        });
        sleep(Duration::from_millis(50)).await;
        a.send_to(b"ping", b_addr).await.unwrap();
        let mut buf = [0; 64];
        let (n, from) = a.recv_from(&mut buf).await.unwrap();
        assert_eq!((&buf[..n], from), (&b"ping"[..], b_addr));
        assert_eq!(receiver.await.unwrap(), (b"ping".to_vec(), a_addr));
    });
}

#[test]
fn unix_stream_pair_round_trip() {
    on_both(|| async {
        let (mut a, mut b) = unix_pair();
        let echo = tokio::spawn(async move {
            let mut buf = [0; 4];
            b.read_exact(&mut buf).await.unwrap();
            b.write_all(&buf).await.unwrap();
        });
        sleep(Duration::from_millis(50)).await;
        a.write_all(b"ping").await.unwrap();
        let mut buf = [0; 4];
        a.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");
        echo.await.unwrap();
    });
}

#[test]
fn a_task_woken_from_another_thread_runs_promptly() {
    on_both(|| async {
        let (tx, rx) = tokio::sync::oneshot::channel();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            tx.send(Instant::now()).unwrap();
        });
        let sent = rx.await.unwrap();
        let late = sent.elapsed();
        println!("woken {late:?} after the send");
        assert!(late < Duration::from_millis(100), "woken {late:?} late");
    });
}

#[test]
fn a_timer_ends_a_reactor_wait_on_time() {
    on_both(|| async {
        // Something registered, so the driver waits in the selector.
        let _listener = listen();
        let start = Instant::now();
        sleep(Duration::from_millis(100)).await;
        let took = start.elapsed();
        println!("sleep(100 ms) took {took:?}");
        assert!(
            took >= Duration::from_millis(100) && took < Duration::from_millis(300),
            "{took:?}"
        );
    });
}

/// The whole process's CPU time over one second while `idle`, spawned on
/// `rt` on a thread of its own, has set up and is waiting.
///
/// The whole process is this one test: Fuchsia's Rust test runner launches
/// every case as a process of its own (`__RUST_TEST_INVOKE`), so cases that
/// run in parallel never share a process's CPU time. Run the binary under
/// libtest's own harness, which runs cases as threads of one process, only
/// with `--test-threads=1`.
fn cpu_while_idle<F, Fut>(name: &str, rt: Runtime, idle: F) -> Duration
where
    F: FnOnce(mpsc::Sender<()>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let runner = thread::spawn(move || {
        rt.block_on(async move {
            let task = tokio::spawn(idle(ready_tx));
            let _ = stop_rx.await;
            task.abort();
        })
    });
    ready_rx.recv_timeout(HUNG).expect("never set up");
    // Let thread start-up and the first readiness events pass.
    thread::sleep(Duration::from_millis(300));
    let process = fuchsia_runtime::process_self();
    let before = process.get_runtime_info().unwrap().cpu_time;
    thread::sleep(Duration::from_secs(1));
    let used = Duration::from_nanos((process.get_runtime_info().unwrap().cpu_time - before) as u64);
    stop_tx.send(()).unwrap();
    runner.join().unwrap();
    println!("{name}: {used:?} of CPU in 1 s");
    used
}

#[test]
fn an_idle_runtime_with_nothing_registered_blocks() {
    for (name, rt) in [("current_thread", current_thread()), ("one_worker", one_worker())] {
        let used = cpu_while_idle(name, rt, |ready| async move {
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        assert!(used < IDLE_BUDGET, "{name}: {used:?} of CPU in 1 s");
    }
}

#[test]
fn an_idle_runtime_with_idle_sockets_blocks() {
    for (name, rt) in [("current_thread", current_thread()), ("one_worker", one_worker())] {
        let used = cpu_while_idle(name, rt, |ready| async move {
            // A listener waiting for a connection.
            let listener = listen();
            let accept = tokio::spawn(async move { listener.accept().await.map(|_| ()) });
            // A connected pair that has carried a byte each way, both ends
            // now waiting to read: writable, and nothing to write. An idle
            // writable socket must be reported once, not every wait.
            let (mut client, mut server) = tcp_pair().await;
            client.write_all(b"x").await.unwrap();
            server.write_all(b"y").await.unwrap();
            let mut byte = [0; 1];
            server.read_exact(&mut byte).await.unwrap();
            client.read_exact(&mut byte).await.unwrap();
            let read_client =
                tokio::spawn(async move { client.read(&mut [0; 1]).await.map(|_| ()) });
            let read_server =
                tokio::spawn(async move { server.read(&mut [0; 1]).await.map(|_| ()) });
            // A UDP socket and a Unix stream waiting too.
            let udp = udp();
            let recv_udp = tokio::spawn(async move { udp.recv(&mut [0; 1]).await.map(|_| ()) });
            let (mut unix, _unix_peer) = unix_pair();
            let read_unix = tokio::spawn(async move { unix.read(&mut [0; 1]).await.map(|_| ()) });
            ready.send(()).unwrap();
            let _keep = (accept, read_client, read_server, recv_udp, read_unix, _unix_peer);
            std::future::pending::<()>().await;
        });
        assert!(used < IDLE_BUDGET, "{name}: {used:?} of CPU in 1 s");
    }
}

#[test]
fn known_defect_mios_own_constructors_make_blocking_sockets() {
    // mio's `new_socket` adds neither SOCK_NONBLOCK nor O_NONBLOCK on Fuchsia
    // (`sys/unix/net.rs`); upstream declined the fix ("Fuchsia is not
    // supported", tokio-rs/mio#2042). A read or write that should return
    // WouldBlock blocks the runtime's thread instead. If this fails, mio
    // has been fixed: update DEBT22's close-out.
    current_thread().block_on(async {
        let listener = TcpListener::bind(LOOPBACK).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stream, accepted) = tokio::join!(TcpStream::connect(addr), listener.accept());
        let udp_socket = UdpSocket::bind(LOOPBACK).await.unwrap();
        assert!(!is_nonblocking(listener.as_raw_fd()), "TcpListener::bind");
        assert!(!is_nonblocking(stream.unwrap().as_raw_fd()), "TcpStream::connect");
        assert!(!is_nonblocking(udp_socket.as_raw_fd()), "UdpSocket::bind");
        // accept4's list includes Fuchsia: accepted sockets are fine.
        assert!(is_nonblocking(accepted.unwrap().0.as_raw_fd()), "accept");
        // The paths the other cases use are non-blocking.
        let listener = listen();
        let stream = connect(listener.local_addr().unwrap()).await.unwrap();
        let (a, _b) = unix_pair();
        assert!(is_nonblocking(listener.as_raw_fd()), "TcpSocket::listen");
        assert!(is_nonblocking(stream.as_raw_fd()), "TcpSocket::connect");
        assert!(is_nonblocking(udp().as_raw_fd()), "UdpSocket::from_std");
        assert!(is_nonblocking(a.as_raw_fd()), "UnixStream::from_std");
    });
}

#[test]
fn known_defect_unix_stream_pair_is_refused() {
    // mio passes SOCK_NONBLOCK in socketpair's type; fdio strips only
    // SOCK_CLOEXEC and refuses the rest (`sdk/lib/fdio/unistd.cc`). If this
    // fails, one of them has changed: update DEBT22's close-out.
    current_thread().block_on(async {
        let error = UnixStream::pair().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EPROTOTYPE), "{error}");
    });
}

#[test]
fn known_defect_std_set_nonblocking_is_refused() {
    // std's `set_nonblocking` is `ioctl(FIONBIO)`; fdio answers ENOTTY on a
    // socket. socket2 (and so hyper-util and tokio's `TcpSocket`) uses
    // fcntl, which works. If this fails, fdio or std has changed: update
    // DEBT22's close-out.
    let socket = std::net::UdpSocket::bind(LOOPBACK).unwrap();
    let error = socket.set_nonblocking(true).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ENOTTY), "{error}");
}

/// Fuchsia's `POLLRDHUP` (`poll.h`); the libc crate has none for Fuchsia,
/// so mio's selector never asks for it there.
const POLLRDHUP: libc::c_short = 0x2000;

/// poll(2)'s revents for `fd`, without waiting.
fn revents(fd: RawFd) -> libc::c_short {
    let mut pollfd =
        libc::pollfd { fd, events: libc::POLLIN | libc::POLLOUT | POLLRDHUP, revents: 0 };
    // SAFETY: one valid pollfd, no wait.
    let n = unsafe { libc::poll(&mut pollfd, 1, 0) };
    assert!(n >= 0, "poll: {}", std::io::Error::last_os_error());
    pollfd.revents
}

fn describe(revents: libc::c_short) -> String {
    [
        (libc::POLLIN, "IN"),
        (libc::POLLOUT, "OUT"),
        (POLLRDHUP, "RDHUP"),
        (libc::POLLHUP, "HUP"),
        (libc::POLLERR, "ERR"),
    ]
    .iter()
    .filter(|(bit, _)| revents & bit != 0)
    .map(|(_, name)| *name)
    .collect::<Vec<_>>()
    .join("|")
}

#[test]
fn known_defect_a_half_closed_stream_loses_its_reads() {
    // HTTP/1.0-style: the client sends, shuts down its write side, and
    // reads the answer. zxio reports a local write shutdown as POLLHUP
    // (`sdk/lib/zxio/socket.cc`, the stream socket's `wait_end`: WRITE_DISABLED
    // adds PEER_CLOSED); Linux sets POLLHUP only when both directions are
    // closed. mio's poll(2) selector stops watching an fd on POLLHUP, so the
    // first read that would block fails with NotFound instead of waiting. If
    // this fails, zxio or mio has changed: update DEBT22's close-out.
    on_both(|| async {
        let (mut client, mut server) = tcp_pair().await;
        client.write_all(b"request").await.unwrap();
        client.shutdown().await.unwrap();
        let mut request = Vec::new();
        server.read_to_end(&mut request).await.unwrap();
        assert_eq!(request, b"request");
        let client_flags = revents(client.as_raw_fd());
        println!("client after its shutdown(Write): {}", describe(client_flags));
        println!("server after reading EOF: {}", describe(revents(server.as_raw_fd())));
        assert_eq!(describe(client_flags), "OUT|HUP");
        let answer = tokio::spawn(async move {
            sleep(Duration::from_millis(200)).await;
            server.write_all(&pattern(256 * 1024)).await.unwrap();
            server.shutdown().await.unwrap();
        });
        let mut back = Vec::new();
        let result = client.read_to_end(&mut back).await;
        answer.await.unwrap();
        let error = result.expect_err("a half-closed stream read to the end");
        println!("read failed after {} bytes: {error:?}", back.len());
        assert_eq!(error.kind(), ErrorKind::NotFound);
    });
}
