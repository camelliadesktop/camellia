// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! DEBT19: the Zircon-port backend of the `polling` fork
//! (`//third_party/rust_crates/forks/polling-3.11.0/src/fuchsia.rs`), through
//! polling's public API, on device. The case numbers are the design's
//! (`documentation/debt19_polling_zx_port.md`, section 6.1).
//!
//! `Poller::wait` returns `events.len()`, the buffer's total after appending,
//! so the cases assert on `events.len()`.

#![cfg(test)]

mod current_runtime;

use std::num::NonZeroUsize;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use polling::{Event, Events, PollMode, Poller};

/// Long enough that a wait which should block is seen to block.
const BLOCKED: Duration = Duration::from_millis(500);
/// Generous: a wait which should return does so well within it.
const PROMPT: Duration = Duration::from_secs(5);

/// A non-blocking pipe: (read end, write end).
fn pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // SAFETY: `fds` is a valid two-element array.
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) };
    assert_eq!(rc, 0, "pipe2: {}", std::io::Error::last_os_error());
    // SAFETY: pipe2 returned two fresh fds that nothing else owns.
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

fn write_byte(fd: &OwnedFd) {
    // SAFETY: a one-byte write from a valid buffer to an open fd.
    let n = unsafe { libc::write(fd.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    assert_eq!(n, 1, "write: {}", std::io::Error::last_os_error());
}

fn add(poller: &Poller, fd: &OwnedFd, ev: Event) {
    // SAFETY: every fd added here outlives its registration (deleted or the
    // poller dropped first, both at the end of the case).
    unsafe { poller.add(fd.as_raw_fd(), ev) }.expect("add");
}

/// Waits up to `timeout` and returns the events appended by this wait.
fn wait_new(poller: &Poller, events: &mut Events, timeout: Duration) -> Vec<Event> {
    let before = events.len();
    let returned = poller.wait(events, Some(timeout)).expect("wait");
    assert_eq!(returned, events.len(), "wait returns the buffer's length");
    events.iter().skip(before).collect()
}

fn events() -> Events {
    Events::new()
}

// 1.
#[test]
fn notify_from_another_thread_wakes_an_infinite_wait() {
    let poller = Arc::new(Poller::new().unwrap());
    let (tx, rx) = mpsc::channel();
    let waiter = {
        let poller = poller.clone();
        thread::spawn(move || {
            let mut events = events();
            poller.wait(&mut events, None).unwrap();
            tx.send(events.len()).unwrap();
        })
    };
    assert!(rx.recv_timeout(BLOCKED).is_err(), "the wait returned before notify()");
    poller.notify().unwrap();
    assert_eq!(rx.recv_timeout(PROMPT).expect("notify() did not wake the wait"), 0);
    waiter.join().unwrap();
}

// 2.
#[test]
fn notify_before_wait_is_not_lost() {
    let poller = Poller::new().unwrap();
    poller.notify().unwrap();
    let start = Instant::now();
    poller.wait(&mut events(), None).unwrap();
    assert!(start.elapsed() < PROMPT);
}

// 3.
#[test]
fn deadlines_are_kept() {
    let poller = Poller::new().unwrap();
    let start = Instant::now();
    poller.wait(&mut events(), Some(Duration::from_millis(100))).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_millis(100), "returned early: {elapsed:?}");
    assert!(elapsed < PROMPT, "returned late: {elapsed:?}");

    let start = Instant::now();
    poller.wait(&mut events(), Some(Duration::ZERO)).unwrap();
    assert!(start.elapsed() < Duration::from_millis(200), "a zero deadline waited");
}

// 4. The regression: with nothing registered the waiter must sleep, not spin.
#[test]
fn an_infinite_wait_with_nothing_registered_blocks() {
    let poller = Arc::new(Poller::new().unwrap());
    let (tx, rx) = mpsc::channel();
    let waiter = {
        let poller = poller.clone();
        thread::spawn(move || {
            poller.wait(&mut events(), None).unwrap();
            tx.send(()).unwrap();
        })
    };
    assert!(rx.recv_timeout(BLOCKED).is_err(), "an idle wait returned");
    poller.notify().unwrap();
    rx.recv_timeout(PROMPT).expect("notify() did not release the idle wait");
    waiter.join().unwrap();
}

// 5.
#[test]
fn a_pipe_read_end_reports_readable_with_the_callers_key() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::readable(7));
    let mut events = events();
    assert!(wait_new(&poller, &mut events, Duration::from_millis(100)).is_empty());
    write_byte(&w);
    let new = wait_new(&poller, &mut events, PROMPT);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].key, 7);
    assert!(new[0].readable);
    assert!(!new[0].writable, "a readable-only interest reported writable");
    poller.delete(&r).unwrap();
}

// 6.
#[test]
fn a_pipe_write_end_reports_writable() {
    let poller = Poller::new().unwrap();
    let (_r, w) = pipe();
    add(&poller, &w, Event::writable(3));
    let new = wait_new(&poller, &mut events(), PROMPT);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].key, 3);
    assert!(new[0].writable);
    assert!(!new[0].readable);
    poller.delete(&w).unwrap();
}

// 7.
#[test]
fn an_interest_is_one_shot_until_modified() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::readable(1));
    write_byte(&w);
    let mut events = events();
    assert_eq!(wait_new(&poller, &mut events, PROMPT).len(), 1);
    // The byte is still unread, but the interest was used up.
    assert!(wait_new(&poller, &mut events, Duration::from_millis(200)).is_empty());
    poller.modify(&r, Event::readable(1)).unwrap();
    assert_eq!(wait_new(&poller, &mut events, PROMPT).len(), 1);
    poller.delete(&r).unwrap();
}

// 8. compio-driver's lifecycle: `Event::none` when an fd's queues empty.
#[test]
fn no_interest_stays_registered_and_can_be_armed_later() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::none(5));
    write_byte(&w);
    let mut events = events();
    assert!(wait_new(&poller, &mut events, Duration::from_millis(200)).is_empty());
    poller.modify(&r, Event::readable(5)).unwrap();
    let new = wait_new(&poller, &mut events, PROMPT);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].key, 5);
    poller.delete(&r).unwrap();
}

// 9.
#[test]
fn peer_close_reports_readable() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::readable(9));
    drop(w);
    let new = wait_new(&poller, &mut events(), PROMPT);
    assert_eq!(new.len(), 1);
    assert!(new[0].readable);
    // zxio reports a peer's close as POLLRDHUP, which polling calls an interrupt.
    assert!(new[0].is_interrupt());
    poller.delete(&r).unwrap();
}

// 10.
#[test]
fn a_packet_queued_before_modify_or_delete_is_not_reported() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::readable(1));
    write_byte(&w);
    // The signal is asserted, so a packet is queued for key 1 now.
    poller.modify(&r, Event::readable(2)).unwrap();
    let new = wait_new(&poller, &mut events(), PROMPT);
    assert_eq!(new.len(), 1, "{new:?}");
    assert_eq!(new[0].key, 2, "a packet for the old key was reported");

    poller.modify(&r, Event::readable(3)).unwrap();
    poller.delete(&r).unwrap();
    assert!(
        wait_new(&poller, &mut events(), Duration::from_millis(200)).is_empty(),
        "a packet for a deleted fd was reported"
    );
}

// 11.
#[test]
fn a_notify_burst_wakes_the_waiter_and_leaves_nothing_behind() {
    const THREADS: usize = 8;
    const CALLS: usize = 1000;
    let poller = Arc::new(Poller::new().unwrap());
    let done = Arc::new(AtomicBool::new(false));
    let wakes = {
        let (poller, done) = (poller.clone(), done.clone());
        thread::spawn(move || {
            let mut wakes = 0usize;
            while !done.load(Ordering::SeqCst) {
                poller.wait(&mut events(), Some(Duration::from_millis(100))).unwrap();
                wakes += 1;
            }
            wakes
        })
    };
    let senders: Vec<_> = (0..THREADS)
        .map(|_| {
            let poller = poller.clone();
            thread::spawn(move || {
                for _ in 0..CALLS {
                    poller.notify().expect("notify() failed during the burst");
                }
            })
        })
        .collect();
    for sender in senders {
        sender.join().unwrap();
    }
    done.store(true, Ordering::SeqCst);
    poller.notify().unwrap();
    assert!(wakes.join().unwrap() > 0);

    // At most a coalesced notification or two may remain; then a wait blocks
    // for its whole timeout.
    let quiet = (0..4).any(|_| {
        let start = Instant::now();
        poller.wait(&mut events(), Some(Duration::from_millis(200))).unwrap();
        start.elapsed() >= Duration::from_millis(150)
    });
    assert!(quiet, "notify packets were left queued after the burst");
}

// 12.
#[test]
fn registration_errors() {
    let poller = Poller::new().unwrap();
    let (r, _w) = pipe();
    add(&poller, &r, Event::readable(1));
    // SAFETY: `r` outlives the registration.
    let again = unsafe { poller.add(r.as_raw_fd(), Event::readable(1)) };
    assert_eq!(again.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    poller.delete(&r).unwrap();

    assert_eq!(poller.delete(&r).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    assert_eq!(
        poller.modify(&r, Event::readable(1)).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );

    assert!(!poller.supports_level());
    assert!(!poller.supports_edge());
    // SAFETY: as above.
    let level = unsafe { poller.add_with_mode(r.as_raw_fd(), Event::readable(1), PollMode::Level) };
    assert_eq!(level.unwrap_err().kind(), std::io::ErrorKind::Unsupported);
}

// 13. An fd that cannot be waited on: ready at once, or refused; never a hang.
#[test]
fn a_non_waitable_fd_is_ready_or_refused() {
    let poller = Poller::new().unwrap();
    let file = std::fs::File::open("/pkg/meta/package").expect("open a package file");
    let fd = OwnedFd::from(file);
    // SAFETY: `fd` outlives the registration.
    match unsafe { poller.add(fd.as_raw_fd(), Event::readable(4)) } {
        Ok(()) => {
            let new = wait_new(&poller, &mut events(), PROMPT);
            assert_eq!(new.len(), 1, "a registered file never became ready");
            assert!(new[0].readable);
            println!("a package file: registered, ready at once");
            poller.delete(&fd).unwrap();
        }
        Err(e) => {
            assert_eq!(e.kind(), std::io::ErrorKind::Unsupported, "{e}");
            println!("a package file: refused as not waitable");
        }
    }
}

// 14.
#[test]
fn events_are_appended_never_cleared() {
    let poller = Poller::new().unwrap();
    let (r1, w1) = pipe();
    let (r2, w2) = pipe();
    add(&poller, &r1, Event::readable(1));
    add(&poller, &r2, Event::readable(2));
    let mut events = events();
    write_byte(&w1);
    assert_eq!(wait_new(&poller, &mut events, PROMPT).len(), 1);
    write_byte(&w2);
    let new = wait_new(&poller, &mut events, PROMPT);
    assert_eq!(new.len(), 1);
    assert_eq!(events.len(), 2, "the first event was cleared");
    let keys: Vec<_> = events.iter().map(|e| e.key).collect();
    assert_eq!(keys, [1, 2]);
    poller.delete(&r1).unwrap();
    poller.delete(&r2).unwrap();
}

// 15.
#[test]
fn a_full_buffer_leaves_the_packet_for_the_next_wait() {
    let poller = Poller::new().unwrap();
    let (r1, w1) = pipe();
    let (r2, w2) = pipe();
    add(&poller, &r1, Event::readable(1));
    add(&poller, &r2, Event::readable(2));
    let mut events = Events::with_capacity(NonZeroUsize::new(1).unwrap());
    write_byte(&w1);
    assert_eq!(wait_new(&poller, &mut events, PROMPT).len(), 1);
    write_byte(&w2);
    let start = Instant::now();
    assert!(wait_new(&poller, &mut events, PROMPT).is_empty());
    assert!(start.elapsed() < Duration::from_millis(200), "a full buffer waited");
    assert_eq!(events.len(), 1);

    events.clear();
    let new = wait_new(&poller, &mut events, PROMPT);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].key, 2, "the packet was dropped while the buffer was full");
    poller.delete(&r1).unwrap();
    poller.delete(&r2).unwrap();
}

// 16.
#[test]
fn interrupt_and_priority_interests() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::none(6).with_interrupt());
    write_byte(&w);
    let mut events = events();
    // Interest in the hang-up only: data alone does not wake it.
    assert!(wait_new(&poller, &mut events, Duration::from_millis(200)).is_empty());
    drop(w);
    let new = wait_new(&poller, &mut events, PROMPT);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].key, 6);
    assert!(new[0].is_interrupt());
    poller.delete(&r).unwrap();

    // Priority alone is an interest, not none: a pipe has no out-of-band
    // signal, so it is refused rather than silently never armed.
    let (r, _w) = pipe();
    // SAFETY: `r` outlives the registration attempt.
    let pri = unsafe { poller.add(r.as_raw_fd(), Event::none(8).with_priority()) };
    assert_eq!(pri.unwrap_err().kind(), std::io::ErrorKind::Unsupported);
}

// 17.
#[test]
fn an_expired_deadline_never_waits_after_churn() {
    let poller = Poller::new().unwrap();
    let (r, w) = pipe();
    add(&poller, &r, Event::readable(1));
    write_byte(&w);
    for key in 2..10 {
        poller.modify(&r, Event::readable(key)).unwrap();
    }
    poller.delete(&r).unwrap();
    let start = Instant::now();
    assert!(wait_new(&poller, &mut events(), Duration::ZERO).is_empty());
    assert!(start.elapsed() < Duration::from_millis(200), "an expired deadline waited");
}

// 18. The bug itself: an idle compio runtime thread uses no CPU, and a
// blocking op's completion still wakes it.
#[test]
fn an_idle_compio_runtime_uses_no_cpu() {
    use zx::Task as _;

    let (handle_tx, handle_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = futures::channel::oneshot::channel::<()>();
    let (round_trip_tx, round_trip_rx) = mpsc::channel();
    let runtime_thread = thread::spawn(move || {
        let me = fuchsia_runtime::with_thread_self(|t| t.duplicate_handle(zx::Rights::SAME_RIGHTS))
            .expect("duplicate the thread handle");
        handle_tx.send(me).unwrap();
        compio::runtime::RuntimeBuilder::new().build().unwrap().block_on(async move {
            let answer = compio::runtime::spawn_blocking(|| 6 * 7).await.unwrap();
            round_trip_tx.send(answer).unwrap();
            let _ = stop_rx.await;
        });
    });
    let thread_handle = handle_rx.recv_timeout(PROMPT).unwrap();
    assert_eq!(
        round_trip_rx.recv_timeout(PROMPT).expect("the blocking op never woke the runtime"),
        42
    );

    let before = thread_handle.get_runtime_info().unwrap().cpu_time;
    thread::sleep(Duration::from_secs(1));
    let used =
        Duration::from_nanos((thread_handle.get_runtime_info().unwrap().cpu_time - before) as u64);
    println!("idle compio runtime thread: {used:?} of CPU in 1 s");

    stop_tx.send(()).unwrap();
    runtime_thread.join().unwrap();
    assert!(used < Duration::from_millis(5), "the idle runtime thread used {used:?} of CPU in 1 s");
}
