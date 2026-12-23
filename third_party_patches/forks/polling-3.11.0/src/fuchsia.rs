//! Bindings to Zircon ports (Fuchsia).
//!
//! The waiter blocks in `zx_port_wait`. `notify()` queues a user packet. A file descriptor is
//! armed one-shot with `fdio_unsafe_wait_begin` (its handle and the Zircon signals for the
//! requested POSIX events) and `zx_object_wait_async`, under an internal token that is never the
//! caller's key: a caller may share a key between fds or change it on `modify`, and a token lets a
//! packet that raced a `modify` or a `delete` be recognized and dropped.
//!
//! This replaces the poll(2) backend on Fuchsia. fdio's `ppoll` emulation skips an fd whose
//! requested events map to no Zircon signal (the poll(2) backend's wake-up pipe asked for
//! `POLLRDNORM`, which fdio does not map), and with no waitable fd left it returns at once without
//! entering the kernel, so a waiter with nothing registered spun instead of sleeping.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::os::raw::c_int;
use std::os::unix::io::{AsRawFd, BorrowedFd, RawFd};
use std::sync::Mutex;
use std::time::Instant;

use crate::{Event, PollMode};

// Zircon and fdio ABI (zircon/types.h, zircon/errors.h, zircon/time.h,
// zircon/syscalls/port.h, lib/fdio/unsafe.h). Declared by hand so the crate needs no Fuchsia
// bindings crate; std already links libzircon and libfdio on Fuchsia.

#[allow(non_camel_case_types)]
type zx_handle_t = u32;
#[allow(non_camel_case_types)]
type zx_status_t = i32;
#[allow(non_camel_case_types)]
type zx_signals_t = u32;
#[allow(non_camel_case_types)]
type zx_time_t = i64;

const ZX_HANDLE_INVALID: zx_handle_t = 0;
const ZX_TIME_INFINITE: zx_time_t = i64::MAX;

const ZX_OK: zx_status_t = 0;
const ZX_ERR_NOT_SUPPORTED: zx_status_t = -2;
const ZX_ERR_NO_MEMORY: zx_status_t = -4;
const ZX_ERR_INVALID_ARGS: zx_status_t = -10;
const ZX_ERR_BAD_HANDLE: zx_status_t = -11;
const ZX_ERR_TIMED_OUT: zx_status_t = -21;
const ZX_ERR_SHOULD_WAIT: zx_status_t = -22;
const ZX_ERR_NOT_FOUND: zx_status_t = -25;
const ZX_ERR_ALREADY_EXISTS: zx_status_t = -26;
const ZX_ERR_ACCESS_DENIED: zx_status_t = -30;

const ZX_PKT_TYPE_USER: u32 = 0x00;
const ZX_PKT_TYPE_SIGNAL_ONE: u32 = 0x01;

// POSIX poll events, as fdio's wait_begin and wait_end take and give them (<poll.h>).
const POLLIN: u32 = 0x001;
const POLLPRI: u32 = 0x002;
const POLLOUT: u32 = 0x004;
const POLLERR: u32 = 0x008;
const POLLHUP: u32 = 0x010;
const POLLNVAL: u32 = 0x020;
const POLLRDHUP: u32 = 0x2000;

/// `zx_packet_signal_t`.
#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct PacketSignal {
    trigger: zx_signals_t,
    observed: zx_signals_t,
    count: u64,
    timestamp: zx_time_t,
    reserved1: u64,
}

/// The payload union of `zx_port_packet_t` (only the arms this backend reads or writes).
#[repr(C)]
#[derive(Clone, Copy)]
union PacketPayload {
    user: [u64; 4],
    signal: PacketSignal,
}

/// `zx_port_packet_t`.
#[repr(C)]
#[derive(Clone, Copy)]
struct PortPacket {
    key: u64,
    packet_type: u32,
    status: zx_status_t,
    payload: PacketPayload,
}

const _: () = assert!(std::mem::size_of::<PortPacket>() == 48);
const _: () = assert!(std::mem::size_of::<PacketSignal>() == 32);

impl PortPacket {
    fn user(key: u64, payload: [u64; 4]) -> PortPacket {
        PortPacket {
            key,
            packet_type: ZX_PKT_TYPE_USER,
            status: ZX_OK,
            payload: PacketPayload { user: payload },
        }
    }
}

/// An opaque `fdio_t`.
#[repr(C)]
struct Fdio {
    _private: [u8; 0],
}

// Plain `extern` (not `unsafe extern`, Rust 1.82) keeps the crate's minimum Rust version.
#[allow(unknown_lints, missing_unsafe_on_extern)]
extern "C" {
    fn zx_port_create(options: u32, out: *mut zx_handle_t) -> zx_status_t;
    fn zx_port_wait(
        handle: zx_handle_t,
        deadline: zx_time_t,
        packet: *mut PortPacket,
    ) -> zx_status_t;
    fn zx_port_queue(handle: zx_handle_t, packet: *const PortPacket) -> zx_status_t;
    fn zx_port_cancel_key(handle: zx_handle_t, options: u32, key: u64) -> zx_status_t;
    fn zx_object_wait_async(
        handle: zx_handle_t,
        port: zx_handle_t,
        key: u64,
        signals: zx_signals_t,
        options: u32,
    ) -> zx_status_t;
    fn zx_handle_close(handle: zx_handle_t) -> zx_status_t;
    fn zx_clock_get_monotonic() -> zx_time_t;

    fn fdio_unsafe_fd_to_io(fd: c_int) -> *mut Fdio;
    fn fdio_unsafe_release(io: *mut Fdio);
    fn fdio_unsafe_wait_begin(
        io: *mut Fdio,
        events: u32,
        handle_out: *mut zx_handle_t,
        signals_out: *mut zx_signals_t,
    );
    fn fdio_unsafe_wait_end(io: *mut Fdio, signals: zx_signals_t, events_out: *mut u32);
}

/// The port packet key of `notify()`. Wait tokens count up from 1 and never reach it.
const NOTIFY_PACKET_KEY: u64 = u64::MAX;

/// A reference on an `fdio_t`, taken by `fdio_unsafe_fd_to_io` and released on drop.
///
/// Holding it keeps the fd's object, and the handle `fdio_unsafe_wait_begin` borrows from it,
/// alive even if the fd is closed before it is deleted.
struct FdioRef(*mut Fdio);

// SAFETY: an fdio_t is reference-counted and its wait_begin/wait_end are safe to call from any
// thread that holds a reference; the backend only uses it under its state lock.
unsafe impl Send for FdioRef {}
unsafe impl Sync for FdioRef {}

impl Drop for FdioRef {
    fn drop(&mut self) {
        // SAFETY: the reference was taken by fdio_unsafe_fd_to_io and is released once.
        unsafe { fdio_unsafe_release(self.0) }
    }
}

/// One registered file descriptor.
struct Registration {
    io: FdioRef,
    /// The caller's key, reported in its events.
    user_key: usize,
    /// The POSIX events asked for; 0 is no interest (registered, never armed).
    interest: u32,
    /// The token of the armed wait; 0 is disarmed.
    token: u64,
}

struct State {
    by_fd: HashMap<RawFd, Registration>,
    by_token: HashMap<u64, RawFd>,
    next_token: u64,
}

/// Interface to a Zircon port.
pub struct Poller {
    port: zx_handle_t,
    state: Mutex<State>,
}

impl fmt::Debug for Poller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Poller")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Poller {
    /// Creates a new poller.
    pub fn new() -> io::Result<Poller> {
        let mut port = ZX_HANDLE_INVALID;
        // SAFETY: `port` is a valid out pointer.
        check("zx_port_create", unsafe { zx_port_create(0, &mut port) })?;

        #[cfg(feature = "tracing")]
        tracing::trace!(port, "new");

        Ok(Poller {
            port,
            state: Mutex::new(State {
                by_fd: HashMap::new(),
                by_token: HashMap::new(),
                next_token: 1,
            }),
        })
    }

    /// Whether this poller supports level-triggered events.
    pub fn supports_level(&self) -> bool {
        false
    }

    /// Whether this poller supports edge-triggered events.
    pub fn supports_edge(&self) -> bool {
        false
    }

    /// Adds a file descriptor.
    ///
    /// # Safety
    ///
    /// The `fd` must be a valid file descriptor and it must last until it is deleted.
    pub unsafe fn add(&self, fd: RawFd, ev: Event, mode: PollMode) -> io::Result<()> {
        #[cfg(feature = "tracing")]
        let span = tracing::trace_span!("add", port = ?self.port, ?fd, ?ev);
        #[cfg(feature = "tracing")]
        let _enter = span.enter();

        check_mode(mode)?;
        let mut state = self.state.lock().unwrap();
        if state.by_fd.contains_key(&fd) {
            return Err(io::Error::from(io::ErrorKind::AlreadyExists));
        }
        // SAFETY: plain lookup in fdio's fd table; a null result is handled.
        let io = unsafe { fdio_unsafe_fd_to_io(fd) };
        if io.is_null() {
            return Err(io::Error::from(rustix::io::Errno::BADF));
        }
        state.by_fd.insert(
            fd,
            Registration {
                io: FdioRef(io),
                user_key: ev.key,
                interest: interest_events(&ev),
                token: 0,
            },
        );
        if let Err(e) = self.arm(&mut state, fd) {
            // Dropping the registration releases its fdio reference.
            state.by_fd.remove(&fd);
            return Err(e);
        }
        Ok(())
    }

    /// Modifies an existing file descriptor.
    pub fn modify(&self, fd: BorrowedFd<'_>, ev: Event, mode: PollMode) -> io::Result<()> {
        #[cfg(feature = "tracing")]
        let span = tracing::trace_span!("modify", port = ?self.port, ?fd, ?ev);
        #[cfg(feature = "tracing")]
        let _enter = span.enter();

        check_mode(mode)?;
        let fd = fd.as_raw_fd();
        let mut state = self.state.lock().unwrap();
        if !state.by_fd.contains_key(&fd) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        self.disarm(&mut state, fd);
        let reg = state.by_fd.get_mut(&fd).expect("registered above");
        reg.user_key = ev.key;
        reg.interest = interest_events(&ev);
        self.arm(&mut state, fd)
    }

    /// Deletes a file descriptor.
    pub fn delete(&self, fd: BorrowedFd<'_>) -> io::Result<()> {
        #[cfg(feature = "tracing")]
        let span = tracing::trace_span!("delete", port = ?self.port, ?fd);
        #[cfg(feature = "tracing")]
        let _enter = span.enter();

        let fd = fd.as_raw_fd();
        let mut state = self.state.lock().unwrap();
        if !state.by_fd.contains_key(&fd) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        self.disarm(&mut state, fd);
        // Dropping the registration releases its fdio reference.
        state.by_fd.remove(&fd);
        Ok(())
    }

    /// Waits for I/O events with an optional deadline.
    ///
    /// New events are appended to `events`; it is never cleared here.
    pub fn wait_deadline(&self, events: &mut Events, deadline: Option<Instant>) -> io::Result<()> {
        #[cfg(feature = "tracing")]
        let span = tracing::trace_span!("wait", port = ?self.port, ?deadline);
        #[cfg(feature = "tracing")]
        let _enter = span.enter();

        loop {
            // A full buffer: leave every packet on the port for the next wait rather than
            // dequeue a one-shot packet with nowhere to put it.
            if events.is_full() {
                return Ok(());
            }

            let mut packet = PortPacket::user(0, [0; 4]);
            // SAFETY: `packet` is a valid out pointer.
            match unsafe { zx_port_wait(self.port, zx_deadline(deadline), &mut packet) } {
                ZX_OK => {}
                ZX_ERR_TIMED_OUT => return Ok(()),
                status => return Err(zx_error("zx_port_wait", status)),
            }

            let mut outcome = Outcome::default();
            self.handle_packet(&packet, events, &mut outcome);

            // Drain what is already queued, without blocking.
            while !events.is_full() {
                // SAFETY: `packet` is a valid out pointer.
                match unsafe { zx_port_wait(self.port, 0, &mut packet) } {
                    ZX_OK => self.handle_packet(&packet, events, &mut outcome),
                    ZX_ERR_TIMED_OUT => break,
                    status => return Err(zx_error("zx_port_wait", status)),
                }
            }

            #[cfg(feature = "tracing")]
            tracing::trace!(
                added = outcome.added,
                notified = outcome.notified,
                "new events"
            );

            if !outcome.rearm.is_empty() {
                let mut state = self.state.lock().unwrap();
                for fd in outcome.rearm.drain(..) {
                    // Deleted, or modified (and so armed afresh) since its packet came.
                    if state.by_fd.get(&fd).is_some_and(|reg| reg.token == 0) {
                        let _ = self.arm(&mut state, fd);
                    }
                }
                // A spurious wake-up, which polling allows: return rather than block again, so
                // an fd that keeps waking for nothing costs one round trip per call, not a spin
                // inside it.
                return Ok(());
            }
            if outcome.added > 0 || outcome.notified {
                return Ok(());
            }
            // Only stale packets: wait again, unless the deadline has passed.
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Ok(());
            }
        }
    }

    /// Sends a notification to wake up the current or next `wait()` call.
    pub fn notify(&self) -> io::Result<()> {
        #[cfg(feature = "tracing")]
        let span = tracing::trace_span!("notify", port = ?self.port);
        #[cfg(feature = "tracing")]
        let _enter = span.enter();

        let packet = PortPacket::user(NOTIFY_PACKET_KEY, [0; 4]);
        // SAFETY: `packet` is a valid packet.
        match unsafe { zx_port_queue(self.port, &packet) } {
            // SHOULD_WAIT: the port is full, so a wake-up is already queued.
            ZX_OK | ZX_ERR_SHOULD_WAIT => Ok(()),
            status => Err(zx_error("zx_port_queue", status)),
        }
    }

    /// Arms the registration of `fd` for its interest, if it has one.
    fn arm(&self, state: &mut State, fd: RawFd) -> io::Result<()> {
        let token = state.next_token;
        let reg = state.by_fd.get_mut(&fd).expect("arm: fd is registered");
        debug_assert_eq!(reg.token, 0, "arm: fd is already armed");
        if reg.interest == 0 {
            return Ok(());
        }

        let mut handle = ZX_HANDLE_INVALID;
        let mut signals: zx_signals_t = 0;
        // SAFETY: the registration holds a reference on `io`; the out pointers are valid.
        unsafe { fdio_unsafe_wait_begin(reg.io.0, reg.interest, &mut handle, &mut signals) };

        if handle != ZX_HANDLE_INVALID && signals != 0 {
            // SAFETY: `handle` is borrowed from `io`, which the registration keeps alive.
            check("zx_object_wait_async", unsafe {
                zx_object_wait_async(handle, self.port, token, signals, 0)
            })?;
        } else {
            // An fd that cannot be waited on: report what it is ready for now, as fdio's ppoll
            // does, through the same one-shot path. One that is ready for nothing never will be.
            let mut ready = 0;
            // SAFETY: as above.
            unsafe { fdio_unsafe_wait_end(reg.io.0, 0, &mut ready) };
            let ready = ready & report_mask(reg.interest);
            if ready == 0 {
                return Err(crate::unsupported_error(
                    "this file descriptor cannot be waited on",
                ));
            }
            let packet = PortPacket::user(token, [u64::from(ready), 0, 0, 0]);
            // SAFETY: `packet` is a valid packet.
            check("zx_port_queue", unsafe {
                zx_port_queue(self.port, &packet)
            })?;
        }

        reg.token = token;
        state.by_token.insert(token, fd);
        state.next_token += 1;
        debug_assert_ne!(state.next_token, NOTIFY_PACKET_KEY);
        Ok(())
    }

    /// Cancels the armed wait of `fd`, if any. A packet that is already queued and survives the
    /// cancel is dropped by `handle_packet`, because its token is gone.
    fn disarm(&self, state: &mut State, fd: RawFd) {
        let reg = state.by_fd.get_mut(&fd).expect("disarm: fd is registered");
        if reg.token == 0 {
            return;
        }
        let token = std::mem::replace(&mut reg.token, 0);
        // NOT_FOUND only means nothing was pending or queued under the token any more.
        // SAFETY: a plain syscall on our own port.
        let _ = unsafe { zx_port_cancel_key(self.port, 0, token) };
        state.by_token.remove(&token);
    }

    /// Turns one dequeued packet into an event, a wake-up, or nothing (a stale packet).
    fn handle_packet(&self, packet: &PortPacket, events: &mut Events, outcome: &mut Outcome) {
        if packet.key == NOTIFY_PACKET_KEY {
            outcome.notified = true;
            return;
        }

        let mut state = self.state.lock().unwrap();
        // A token that is no longer armed: the packet raced a modify or a delete.
        let Some(fd) = state.by_token.remove(&packet.key) else {
            return;
        };
        let reg = state
            .by_fd
            .get_mut(&fd)
            .expect("an armed token names a registered fd");
        debug_assert_eq!(reg.token, packet.key);
        reg.token = 0;

        let ready = match (packet.status, packet.packet_type) {
            (ZX_OK, ZX_PKT_TYPE_SIGNAL_ONE) => {
                let mut ready = 0;
                // SAFETY: a signal packet carries the signal arm; the registration holds a
                // reference on `io` for as long as the state lock is held.
                unsafe {
                    fdio_unsafe_wait_end(reg.io.0, packet.payload.signal.observed, &mut ready)
                };
                ready
            }
            // SAFETY: a user packet carries the user arm; arm() put the ready events in it.
            (ZX_OK, ZX_PKT_TYPE_USER) => (unsafe { packet.payload.user[0] }) as u32,
            _ => return,
        };
        // `observed` holds every asserted signal, not only the requested ones.
        let ready = ready & report_mask(reg.interest);
        if ready == 0 {
            // Woken for nothing the caller asked about: arm again rather than leave the fd
            // disarmed with no event delivered -- but after the drain, never inside it. A type
            // whose `wait_begin` and `wait_end` disagree would otherwise queue a packet the drain
            // dequeues at once, forever.
            outcome.rearm.push(fd);
            return;
        }

        events.list.push(Event {
            key: reg.user_key,
            readable: ready & read_events() != 0,
            writable: ready & write_events() != 0,
            extra: EventExtra { flags: ready },
        });
        outcome.added += 1;
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        // Closing the port cancels every wait and frees every queued packet; the registrations
        // (and their fdio references) are released when `state` drops after this.
        // SAFETY: the port is ours and closed once.
        unsafe { zx_handle_close(self.port) };
    }
}

/// What one wait collected.
#[derive(Default)]
struct Outcome {
    added: usize,
    notified: bool,
    /// fds woken for nothing their interest reports, to arm again once the drain is over.
    rearm: Vec<RawFd>,
}

fn check_mode(mode: PollMode) -> io::Result<()> {
    if mode != PollMode::Oneshot {
        return Err(crate::unsupported_error(
            "this kind of event is not supported with Zircon ports",
        ));
    }
    Ok(())
}

/// The POSIX events to ask fdio for, for an interest.
fn interest_events(ev: &Event) -> u32 {
    let mut events = 0;
    if ev.readable {
        events |= POLLIN | POLLPRI | POLLRDHUP | POLLHUP;
    }
    if ev.writable {
        events |= POLLOUT | POLLHUP;
    }
    if ev.is_interrupt() {
        events |= HANG_UP;
    }
    if ev.is_priority() {
        events |= POLLPRI;
    }
    events
}

/// A hang-up. fdio's zxio types (pipes, sockets) report a peer's close as `POLLRDHUP` (with
/// `POLLIN`), never `POLLHUP` (zxio's `zxio_wait_end_inner`), so polling's "interrupt" is either.
const HANG_UP: u32 = POLLHUP | POLLRDHUP;

/// What may be reported for an interest: what was asked, plus the conditions poll(2) always
/// reports.
fn report_mask(interest: u32) -> u32 {
    interest | POLLERR | POLLHUP | POLLNVAL
}

/// Returned events that make an fd readable.
fn read_events() -> u32 {
    POLLIN | POLLPRI | POLLHUP | POLLERR | POLLRDHUP
}

/// Returned events that make an fd writable.
fn write_events() -> u32 {
    POLLOUT | POLLHUP | POLLERR
}

/// A deadline as `zx_port_wait` takes it: an absolute `ZX_CLOCK_MONOTONIC` time.
fn zx_deadline(deadline: Option<Instant>) -> zx_time_t {
    let Some(deadline) = deadline else {
        return ZX_TIME_INFINITE;
    };
    let now = Instant::now();
    if deadline <= now {
        // Any past time: return at once.
        return 0;
    }
    let remaining = i64::try_from((deadline - now).as_nanos()).unwrap_or(ZX_TIME_INFINITE);
    // SAFETY: a vDSO call with no arguments.
    unsafe { zx_clock_get_monotonic() }.saturating_add(remaining)
}

fn check(call: &str, status: zx_status_t) -> io::Result<()> {
    if status == ZX_OK {
        Ok(())
    } else {
        Err(zx_error(call, status))
    }
}

fn zx_error(call: &str, status: zx_status_t) -> io::Error {
    let kind = match status {
        ZX_ERR_NOT_SUPPORTED => io::ErrorKind::Unsupported,
        ZX_ERR_NO_MEMORY => io::ErrorKind::OutOfMemory,
        ZX_ERR_INVALID_ARGS | ZX_ERR_BAD_HANDLE => io::ErrorKind::InvalidInput,
        ZX_ERR_NOT_FOUND => io::ErrorKind::NotFound,
        ZX_ERR_ALREADY_EXISTS => io::ErrorKind::AlreadyExists,
        ZX_ERR_ACCESS_DENIED => io::ErrorKind::PermissionDenied,
        ZX_ERR_TIMED_OUT => io::ErrorKind::TimedOut,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("{call} failed: zx_status_t {status}"))
}

/// A list of reported I/O events.
pub struct Events {
    list: Vec<Event>,
    /// The capacity asked for; `list` never grows past it.
    cap: usize,
}

impl Events {
    /// Creates an empty list.
    pub fn with_capacity(cap: usize) -> Events {
        Events {
            list: Vec::with_capacity(cap),
            cap,
        }
    }

    /// Iterates over I/O events.
    pub fn iter(&self) -> impl Iterator<Item = Event> + '_ {
        self.list.iter().copied()
    }

    /// Clear the list.
    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// Get the capacity of the list.
    pub fn capacity(&self) -> usize {
        self.cap
    }

    fn is_full(&self) -> bool {
        self.list.len() >= self.cap
    }
}

/// Extra information associated with an event.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct EventExtra {
    /// POSIX poll events.
    flags: u32,
}

impl EventExtra {
    /// Create a new, empty version of this struct.
    #[inline]
    pub const fn empty() -> EventExtra {
        EventExtra { flags: 0 }
    }

    /// Set the interrupt flag.
    #[inline]
    pub fn set_hup(&mut self, value: bool) {
        self.set(HANG_UP, value);
    }

    /// Set the priority flag.
    #[inline]
    pub fn set_pri(&mut self, value: bool) {
        self.set(POLLPRI, value);
    }

    /// Is this an interrupt event?
    #[inline]
    pub fn is_hup(&self) -> bool {
        self.flags & HANG_UP != 0
    }

    /// Is this a priority event?
    #[inline]
    pub fn is_pri(&self) -> bool {
        self.flags & POLLPRI != 0
    }

    /// Is this a connection failure (an error together with a hang-up)?
    #[inline]
    pub fn is_connect_failed(&self) -> Option<bool> {
        Some(self.flags & POLLERR != 0 && self.flags & HANG_UP != 0)
    }

    /// Is this an error event?
    #[inline]
    pub fn is_err(&self) -> Option<bool> {
        Some(self.flags & POLLERR != 0)
    }

    #[inline]
    fn set(&mut self, flag: u32, value: bool) {
        if value {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }
}
