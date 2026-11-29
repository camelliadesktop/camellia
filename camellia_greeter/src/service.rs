// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The greeter's side of `camellia.accounts`: the account list and the
//! session state as hanging gets, and the commands the screens send. FIDL
//! runs on the runtime's worker (`run_on_worker`); iced reads [`events`].
//!
//! Passphrases cross here as bytes and are never logged.

use crate::flow::{Account, Session};
use cosmic::iced::futures::channel::mpsc;
use cosmic::iced::futures::{FutureExt, Stream, StreamExt};
use fidl_camellia_accounts as fa;
use fuchsia_async as fasync;
use fuchsia_component::client::connect_to_protocol;
use std::sync::{Mutex, OnceLock};

/// Overwrite a secret byte buffer in place before clearing it.
pub fn wipe_bytes(buf: &mut Vec<u8>) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned mutable reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    buf.clear();
}

/// Overwrite a secret `String`'s UTF-8 backing buffer in place before clearing.
pub fn wipe_string(s: &mut String) {
    // SAFETY: writing all-zero bytes preserves valid UTF-8 (NUL bytes).
    let bytes = unsafe { s.as_bytes_mut() };
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, aligned mutable reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    s.clear();
}

#[derive(Clone)]
pub enum Command {
    CreateFirst {
        name: String,
        passphrase: String,
    },
    Login {
        id: String,
        passphrase: String,
    },
    Unlock {
        passphrase: String,
    },
    Recover {
        id: String,
        key: String,
        passphrase: String,
    },
    /// U7: `temporary` is what the admin typed, `passphrase` the account's own.
    SetFirst {
        id: String,
        temporary: String,
        passphrase: String,
    },
    /// Live policy feedback; `seq` lets a late answer be ignored.
    Check {
        seq: u64,
        name: String,
        passphrase: String,
    },
    Attempts {
        id: String,
    },
    /// F7: restart (`true`) or power off, with nobody logged in.
    Power {
        restart: bool,
    },
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CreateFirst { name, .. } => f
                .debug_struct("CreateFirst")
                .field("name", name)
                .field("passphrase", &"<redacted>")
                .finish(),
            Self::Login { id, .. } => {
                f.debug_struct("Login").field("id", id).field("passphrase", &"<redacted>").finish()
            }
            Self::Unlock { .. } => {
                f.debug_struct("Unlock").field("passphrase", &"<redacted>").finish()
            }
            Self::Recover { id, .. } => f
                .debug_struct("Recover")
                .field("id", id)
                .field("key", &"<redacted>")
                .field("passphrase", &"<redacted>")
                .finish(),
            Self::SetFirst { id, .. } => f
                .debug_struct("SetFirst")
                .field("id", id)
                .field("temporary", &"<redacted>")
                .field("passphrase", &"<redacted>")
                .finish(),
            Self::Check { seq, name, .. } => f
                .debug_struct("Check")
                .field("seq", seq)
                .field("name", name)
                .field("passphrase", &"<redacted>")
                .finish(),
            Self::Attempts { id } => f.debug_struct("Attempts").field("id", id).finish(),
            Self::Power { restart } => f.debug_struct("Power").field("restart", restart).finish(),
        }
    }
}

#[derive(Clone)]
pub enum Event {
    Accounts(Vec<Account>),
    Session(Session),
    Created(Result<(String, String), fa::AccountError>),
    LoggedIn(Result<(), fa::AccountError>),
    Unlocked(Result<(), fa::AccountError>),
    Recovered(Result<String, fa::AccountError>),
    /// U7: the account's recovery key, made now.
    FirstSet(Result<String, fa::AccountError>),
    Checked {
        seq: u64,
        result: Result<(), fa::AccountError>,
    },
    /// Seconds until the next attempt is allowed.
    Attempts(u64),
    /// F7: the device was asked (`Ok`, and it may already be going down),
    /// or refused.
    Power(Result<(), fa::AccountError>),
    /// F3: the power button was pressed with nobody logged in: the
    /// greeter's to answer (the panel answers an active session's).
    PowerButton,
    /// The accounts daemon is not reachable.
    Unavailable(String),
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Accounts(a) => f.debug_tuple("Accounts").field(a).finish(),
            Self::Session(s) => f.debug_tuple("Session").field(s).finish(),
            Self::Created(Ok((id, _))) => f
                .debug_tuple("Created")
                .field(&Ok::<_, fa::AccountError>((id, "<redacted>")))
                .finish(),
            Self::Created(Err(e)) => f.debug_tuple("Created").field(&Err::<(), _>(e)).finish(),
            Self::LoggedIn(r) => f.debug_tuple("LoggedIn").field(r).finish(),
            Self::Unlocked(r) => f.debug_tuple("Unlocked").field(r).finish(),
            Self::Recovered(Ok(_)) => {
                f.debug_tuple("Recovered").field(&Ok::<_, fa::AccountError>("<redacted>")).finish()
            }
            Self::Recovered(Err(e)) => f.debug_tuple("Recovered").field(&Err::<(), _>(e)).finish(),
            Self::FirstSet(Ok(_)) => {
                f.debug_tuple("FirstSet").field(&Ok::<_, fa::AccountError>("<redacted>")).finish()
            }
            Self::FirstSet(Err(e)) => f.debug_tuple("FirstSet").field(&Err::<(), _>(e)).finish(),
            Self::Checked { seq, result } => {
                f.debug_struct("Checked").field("seq", seq).field("result", result).finish()
            }
            Self::Attempts(s) => f.debug_tuple("Attempts").field(s).finish(),
            Self::Power(r) => f.debug_tuple("Power").field(r).finish(),
            Self::PowerButton => f.write_str("PowerButton"),
            Self::Unavailable(msg) => f.debug_tuple("Unavailable").field(msg).finish(),
        }
    }
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Event>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Event>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn commands() -> &'static Mutex<Option<mpsc::UnboundedSender<Command>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<Command>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

/// The events, for `iced::Subscription::run`.
pub fn events() -> impl Stream<Item = Event> + Send {
    cosmic::iced::futures::stream::poll_fn(|cx| {
        let mut guard = match inbox().lock() {
            Ok(g) => g,
            Err(_) => return std::task::Poll::Ready(None),
        };
        match guard.as_mut() {
            Some(rx) => rx.poll_next_unpin(cx),
            None => std::task::Poll::Pending,
        }
    })
}

pub fn send(command: Command) {
    if let Some(tx) = commands().lock().unwrap().as_ref() {
        let _ = tx.unbounded_send(command);
    }
}

fn account(info: fa::AccountInfo) -> Option<Account> {
    Some(Account { id: info.id?, name: info.display_name.unwrap_or_default() })
}

fn session(status: fa::SessionStatus) -> Session {
    match status.state {
        Some(fa::SessionState::LoggedOut) => Session::LoggedOut,
        Some(fa::SessionState::Active) => Session::Active,
        Some(fa::SessionState::Locked) => {
            status.account.and_then(account).map(Session::Locked).unwrap_or(Session::LoggedOut)
        }
        _ => Session::Unknown,
    }
}

/// Starts the watches and the command loop. Called once from `init`.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded::<Command>();
    *commands().lock().unwrap() = Some(cmd_tx);

    let spawned = winit_fuchsia_runtime::shell::run_on_worker(move || async move {
        let (power_tx, mut power_rx) = mpsc::unbounded::<bool>();
        let mut backoff = std::time::Duration::from_millis(500);
        let mut seen_power_presses: Option<u64> = None;

        loop {
            let (greeter, session_proxy) = match (
                connect_to_protocol::<fa::GreeterMarker>(),
                connect_to_protocol::<fa::SessionMarker>(),
            ) {
                (Ok(g), Ok(s)) => (g, s),
                (g, s) => {
                    if tx
                        .unbounded_send(Event::Unavailable(format!("{:?} {:?}", g.err(), s.err())))
                        .is_err()
                    {
                        return;
                    }
                    fasync::Timer::new(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
                    continue;
                }
            };

            let watch_accounts = {
                let (greeter, tx) = (greeter.clone(), tx.clone());
                async move {
                    let mut got_one = false;
                    while let Ok(list) = greeter.watch_accounts().await {
                        got_one = true;
                        let accounts = list.into_iter().filter_map(account).collect();
                        if tx.unbounded_send(Event::Accounts(accounts)).is_err() {
                            return false;
                        }
                    }
                    let _ = tx.unbounded_send(Event::Unavailable("WatchAccounts ended".into()));
                    got_one
                }
            }
            .fuse();

            // F7: power requests run in their own loop, never in the command
            // queue: a `Shutdown` that never replies (the device going down
            // slowly, or a hung platform) must not hold up a login behind it.
            let run_power = {
                let (power, tx) = (session_proxy.clone(), tx.clone());
                let power_rx = &mut power_rx;
                async move {
                    while let Some(restart) = power_rx.next().await {
                        let action = if restart {
                            fa::PowerAction::Restart
                        } else {
                            fa::PowerAction::PowerOff
                        };
                        log::info!("F7: {action:?} from the greeter");
                        let result =
                            match power.shutdown(action, fa::PowerReason::UserRequest, false).await
                            {
                                Ok(result) => result,
                                // The device going down closes the channel first.
                                Err(e) if e.is_closed() => Ok(()),
                                Err(_) => Err(fa::AccountError::Internal),
                            };
                        if tx.unbounded_send(Event::Power(result)).is_err() {
                            return;
                        }
                    }
                }
            }
            .fuse();

            // F3: the power button's presses (the daemon holds the platform's
            // button). The first answer is the count so far; a later one while
            // nobody is logged in is ours.
            let watch_button = {
                let (session, tx) = (session_proxy.clone(), tx.clone());
                let seen = &mut seen_power_presses;
                async move {
                    while let Ok((presses, state)) = session.watch_power_button().await {
                        let ours = seen.is_some_and(|s| presses > s)
                            && state == fa::SessionState::LoggedOut;
                        *seen = Some(presses);
                        if ours && tx.unbounded_send(Event::PowerButton).is_err() {
                            return;
                        }
                    }
                }
            }
            .fuse();

            let watch_session = {
                let tx = tx.clone();
                async move {
                    let mut got_one = false;
                    while let Ok(status) = session_proxy.watch_state().await {
                        got_one = true;
                        if tx.unbounded_send(Event::Session(session(status))).is_err() {
                            return false;
                        }
                    }
                    let _ = tx.unbounded_send(Event::Unavailable("WatchState ended".into()));
                    got_one
                }
            }
            .fuse();

            let run_commands = {
                let (greeter, tx, power_tx) = (greeter.clone(), tx.clone(), power_tx.clone());
                let cmd_rx = &mut cmd_rx;
                async move {
                    while let Some(command) = cmd_rx.next().await {
                        let mut channel_closed = false;
                        let event = match command {
                            Command::CreateFirst { name, mut passphrase } => {
                                let res = greeter
                                    .create_first_account(&name, passphrase.as_bytes())
                                    .await;
                                wipe_string(&mut passphrase);
                                Event::Created(match res {
                                    Ok(Ok((id, mut key))) => {
                                        let key_str = String::from_utf8_lossy(&key).into_owned();
                                        wipe_bytes(&mut key);
                                        Ok((id, key_str))
                                    }
                                    Ok(Err(e)) => Err(e),
                                    Err(e) => {
                                        channel_closed = e.is_closed();
                                        Err(fa::AccountError::Internal)
                                    }
                                })
                            }
                            Command::Login { id, mut passphrase } => {
                                let res = greeter.login(&id, passphrase.as_bytes()).await;
                                wipe_string(&mut passphrase);
                                Event::LoggedIn(match res {
                                    Ok(r) => r,
                                    Err(e) => {
                                        channel_closed = e.is_closed();
                                        Err(fa::AccountError::Internal)
                                    }
                                })
                            }
                            Command::Unlock { mut passphrase } => {
                                let res = greeter.unlock(passphrase.as_bytes()).await;
                                wipe_string(&mut passphrase);
                                Event::Unlocked(match res {
                                    Ok(r) => r,
                                    Err(e) => {
                                        channel_closed = e.is_closed();
                                        Err(fa::AccountError::Internal)
                                    }
                                })
                            }
                            Command::Recover { id, mut key, mut passphrase } => {
                                let res = greeter
                                    .recover(&id, key.as_bytes(), passphrase.as_bytes())
                                    .await;
                                wipe_string(&mut key);
                                wipe_string(&mut passphrase);
                                Event::Recovered(match res {
                                    Ok(Ok(mut key)) => {
                                        let key_str = String::from_utf8_lossy(&key).into_owned();
                                        wipe_bytes(&mut key);
                                        Ok(key_str)
                                    }
                                    Ok(Err(e)) => Err(e),
                                    Err(e) => {
                                        channel_closed = e.is_closed();
                                        Err(fa::AccountError::Internal)
                                    }
                                })
                            }
                            Command::SetFirst { id, mut temporary, mut passphrase } => {
                                let res = greeter
                                    .set_first_passphrase(
                                        &id,
                                        temporary.as_bytes(),
                                        passphrase.as_bytes(),
                                    )
                                    .await;
                                wipe_string(&mut temporary);
                                wipe_string(&mut passphrase);
                                Event::FirstSet(match res {
                                    Ok(Ok(mut key)) => {
                                        let key_str = String::from_utf8_lossy(&key).into_owned();
                                        wipe_bytes(&mut key);
                                        Ok(key_str)
                                    }
                                    Ok(Err(e)) => Err(e),
                                    Err(e) => {
                                        channel_closed = e.is_closed();
                                        Err(fa::AccountError::Internal)
                                    }
                                })
                            }
                            Command::Check { seq, name, mut passphrase } => {
                                let res =
                                    greeter.check_passphrase(&name, passphrase.as_bytes()).await;
                                wipe_string(&mut passphrase);
                                Event::Checked {
                                    seq,
                                    result: match res {
                                        Ok(r) => r,
                                        Err(e) => {
                                            channel_closed = e.is_closed();
                                            Err(fa::AccountError::Internal)
                                        }
                                    },
                                }
                            }
                            Command::Attempts { id } => match greeter.get_attempts(&id).await {
                                Ok(Ok((_, wait_ns))) => {
                                    Event::Attempts((wait_ns.max(0) as u64).div_ceil(1_000_000_000))
                                }
                                Err(e) => {
                                    channel_closed = e.is_closed();
                                    Event::Attempts(0)
                                }
                                _ => Event::Attempts(0),
                            },
                            Command::Power { restart } => {
                                let _ = power_tx.unbounded_send(restart);
                                continue;
                            }
                        };
                        if tx.unbounded_send(event).is_err() {
                            return false;
                        }
                        if channel_closed {
                            return true;
                        }
                    }
                    false
                }
            }
            .fuse();

            futures::pin_mut!(watch_accounts, watch_session, watch_button, run_commands, run_power);
            let mut healthy = false;
            let mut should_reconnect = true;
            futures::select_biased! {
                got_one = watch_accounts => { healthy = got_one; }
                got_one = watch_session => { healthy = got_one; }
                reconnect = run_commands => { should_reconnect = reconnect; }
                _ = run_power => { should_reconnect = false; }
                _ = watch_button => {}
            }
            if !should_reconnect || tx.is_closed() {
                return;
            }
            if healthy {
                backoff = std::time::Duration::from_millis(500);
            }
            log::warn!("U5: accounts daemon disconnected; reconnecting in {backoff:?}");
            fasync::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(5));
        }
    });
    if let Err(e) = spawned {
        log::warn!("U5: could not start the accounts service: {e}");
    }
}
