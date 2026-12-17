// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_accounts` (U2): local accounts on per-user encrypted Fxfs
//! volumes. Serves `camellia.accounts.{Greeter, Session, AccountManager}`
//! and exposes the unlocked account's volume root as `user_root`.
//! See //src/camellia/documentation/u1_accounts_design.md and
//! u2_accounts_daemon.md.

mod accounts;
mod inspect;
mod kdf;
mod keys;
mod policy;
mod power;
mod power_button;
mod recovery;
mod secret;
mod store;
mod throttle;
mod user_layer;
mod user_root;
mod volume;

use crate::accounts::{Accounts, Generations};
use crate::secret::Secret;
use crate::store::{Role, Store};
use crate::user_root::UserRoot;
use anyhow::{Context, Error};
use fidl_camellia_accounts as fa;
use fuchsia_component::server::{ServiceFs, ServiceObjLocal};
use futures::channel::oneshot;
use futures::lock::Mutex;
use futures::{StreamExt, TryStreamExt};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const STORE_DIR: &str = "/data";

enum Incoming {
    Greeter(fa::GreeterRequestStream),
    Session(fa::SessionRequestStream),
    Observer(fa::SessionObserverRequestStream),
    /// U6: `UserState`, served once per consumer under its own name.
    UserState(&'static str, fa::UserStateRequestStream),
    Manager(fa::AccountManagerRequestStream),
    /// F3b: the window manager's power key.
    PowerKey(fa::PowerKeyRequestStream),
}

struct Daemon {
    /// Held for the whole of every operation, so they run one at a time.
    accounts: Mutex<Accounts>,
    /// Parked watches, woken after every operation.
    waiting: RefCell<Vec<oneshot::Sender<()>>>,
    /// F3: the power button, while the daemon holds it.
    button: RefCell<Option<Rc<power_button::Button>>>,
}

impl Daemon {
    fn notify(&self) {
        for waiter in self.waiting.borrow_mut().drain(..) {
            let _ = waiter.send(());
        }
    }

    /// `Session.WatchState` and `SessionObserver.WatchState`, one hanging
    /// get: at once on a connection's first call, then when the state's
    /// generation moves past the one `seen` last answered.
    async fn watch_state(&self, seen: &Cell<Option<u64>>) -> fa::SessionStatus {
        if let Some(generation) = seen.get() {
            self.changed_since(generation, |g| g.state).await;
        }
        let accounts = self.accounts.lock().await;
        seen.set(Some(accounts.generations.state));
        accounts.status()
    }

    /// F3: `Session.WatchPowerButton`, a hanging get on the presses.
    async fn watch_power_button(&self, seen: &Cell<Option<u64>>) -> (u64, fa::SessionState) {
        if let Some(generation) = seen.get() {
            self.changed_since(generation, |g| g.power_button).await;
        }
        let accounts = self.accounts.lock().await;
        seen.set(Some(accounts.generations.power_button));
        let b = accounts.power_button;
        (b.presses, b.state.unwrap_or(fa::SessionState::LoggedOut))
    }

    /// `Greeter.WatchAccounts` and `AccountManager.WatchAccounts` (U7), one
    /// hanging get on the accounts' generation.
    async fn watch_accounts(&self, seen: &Cell<Option<u64>>) -> Vec<fa::AccountInfo> {
        if let Some(generation) = seen.get() {
            self.changed_since(generation, |g| g.accounts).await;
        }
        let accounts = self.accounts.lock().await;
        seen.set(Some(accounts.generations.accounts));
        accounts.infos()
    }

    /// Returns once `which` of the generations differs from `seen`.
    async fn changed_since(&self, seen: u64, which: fn(&Generations) -> u64) {
        loop {
            let woken = {
                let accounts = self.accounts.lock().await;
                if which(&accounts.generations) != seen {
                    return;
                }
                let (tx, rx) = oneshot::channel();
                let mut waiting = self.waiting.borrow_mut();
                // Prune cancelled receivers from disconnected clients so
                // connect/watch/disconnect loops cannot grow `waiting` unbounded.
                waiting.retain(|w| !w.is_canceled());
                waiting.push(tx);
                rx
            };
            let _ = woken.await;
        }
    }
}

/// Maximum concurrent in-flight requests per FIDL connection.
const MAX_CONCURRENT_REQUESTS: usize = 16;

/// RAII guard enforcing at-most-one in-flight hanging-get `Watch*` per
/// connection.
struct WatchGuard(Rc<Cell<bool>>);

impl WatchGuard {
    fn acquire(flag: &Rc<Cell<bool>>) -> Result<Self, Error> {
        if flag.replace(true) {
            return Err(anyhow::anyhow!("duplicate hanging-get Watch already pending"));
        }
        Ok(Self(flag.clone()))
    }
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

fn role(role: fa::Role) -> Option<Role> {
    match role {
        fa::Role::Admin => Some(Role::Admin),
        fa::Role::Standard => Some(Role::Standard),
        _ => None,
    }
}

fn duration(d: std::time::Duration) -> i64 {
    i64::try_from(d.as_nanos()).unwrap_or(i64::MAX)
}

async fn serve_greeter(daemon: Rc<Daemon>, stream: fa::GreeterRequestStream) -> Result<(), Error> {
    let seen = Rc::new(Cell::new(None::<u64>));
    let watch_pending = Rc::new(Cell::new(false));
    stream
        .map_err(Error::from)
        .try_for_each_concurrent(Some(MAX_CONCURRENT_REQUESTS), |request| {
            let daemon = daemon.clone();
            let seen = seen.clone();
            let watch_pending = watch_pending.clone();
            async move {
                match request {
                    fa::GreeterRequest::WatchAccounts { responder } => {
                        let _guard = WatchGuard::acquire(&watch_pending)?;
                        responder.send(&daemon.watch_accounts(&seen).await)?;
                    }
                    fa::GreeterRequest::CreateFirstAccount {
                        display_name,
                        passphrase,
                        responder,
                    } => {
                        let passphrase = Secret::new(passphrase);
                        let result = daemon
                            .accounts
                            .lock()
                            .await
                            .create_first_account(&display_name, &passphrase)
                            .await;
                        daemon.notify();
                        responder.send(
                            result
                                .as_ref()
                                .map(|c| (c.id.as_str(), c.recovery_key.as_bytes()))
                                .map_err(|e| *e),
                        )?;
                    }
                    fa::GreeterRequest::Login { id, passphrase, responder } => {
                        let passphrase = Secret::new(passphrase);
                        let result = daemon.accounts.lock().await.login(&id, &passphrase).await;
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::GreeterRequest::Unlock { passphrase, responder } => {
                        let passphrase = Secret::new(passphrase);
                        let result = daemon.accounts.lock().await.unlock(&passphrase).await;
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::GreeterRequest::Recover { id, recovery_key, new_passphrase, responder } => {
                        let (recovery_key, new_passphrase) =
                            (Secret::new(recovery_key), Secret::new(new_passphrase));
                        let result = daemon
                            .accounts
                            .lock()
                            .await
                            .recover(&id, &recovery_key, &new_passphrase)
                            .await;
                        daemon.notify();
                        responder.send(result.as_ref().map(|k| k.as_bytes()).map_err(|e| *e))?;
                    }
                    fa::GreeterRequest::SetFirstPassphrase {
                        id,
                        passphrase,
                        new_passphrase,
                        responder,
                    } => {
                        let (passphrase, new_passphrase) =
                            (Secret::new(passphrase), Secret::new(new_passphrase));
                        let result = daemon
                            .accounts
                            .lock()
                            .await
                            .set_first_passphrase(&id, &passphrase, &new_passphrase)
                            .await;
                        daemon.notify();
                        responder.send(result.as_ref().map(|k| k.as_bytes()).map_err(|e| *e))?;
                    }
                    fa::GreeterRequest::GetAttempts { id, responder } => {
                        let result = daemon.accounts.lock().await.attempts(&id);
                        responder
                            .send(result.map(|(failures, wait)| (failures, duration(wait))))?;
                    }
                    fa::GreeterRequest::CheckPassphrase { display_name, passphrase, responder } => {
                        let passphrase = Secret::new(passphrase);
                        responder.send(
                            daemon
                                .accounts
                                .lock()
                                .await
                                .check_passphrase(&display_name, &passphrase),
                        )?;
                    }
                    fa::GreeterRequest::_UnknownMethod { ordinal, .. } => {
                        log::warn!("U2: unknown Greeter method {ordinal}");
                    }
                }
                Ok(())
            }
        })
        .await
}

async fn serve_session(daemon: Rc<Daemon>, stream: fa::SessionRequestStream) -> Result<(), Error> {
    let seen = Rc::new(Cell::new(None::<u64>));
    let seen_button = Rc::new(Cell::new(None::<u64>));
    let watch_state_pending = Rc::new(Cell::new(false));
    let watch_button_pending = Rc::new(Cell::new(false));
    stream
        .map_err(Error::from)
        .try_for_each_concurrent(Some(MAX_CONCURRENT_REQUESTS), |request| {
            let daemon = daemon.clone();
            let seen = seen.clone();
            let seen_button = seen_button.clone();
            let watch_state_pending = watch_state_pending.clone();
            let watch_button_pending = watch_button_pending.clone();
            async move {
                match request {
                    fa::SessionRequest::WatchState { responder } => {
                        let _guard = WatchGuard::acquire(&watch_state_pending)?;
                        responder.send(&daemon.watch_state(&seen).await)?;
                    }
                    fa::SessionRequest::WatchPowerButton { responder } => {
                        let _guard = WatchGuard::acquire(&watch_button_pending)?;
                        let (presses, state) = daemon.watch_power_button(&seen_button).await;
                        responder.send(presses, state)?;
                    }
                    fa::SessionRequest::Lock { responder } => {
                        let result = daemon.accounts.lock().await.lock();
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::SessionRequest::Logout { force, responder } => {
                        let result = daemon.accounts.lock().await.logout(force).await;
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::SessionRequest::Shutdown { action, reason, force, responder } => {
                        responder.send(shutdown(&daemon, action, reason, force).await)?;
                    }
                    fa::SessionRequest::_UnknownMethod { ordinal, .. } => {
                        log::warn!("U2: unknown Session method {ordinal}");
                    }
                }
                Ok(())
            }
        })
        .await
}

/// F7: `Session.Shutdown`. The session ends under the lock, as `Logout`;
/// the device is asked after it is released, so the framework's orderly
/// shutdown (which stops this component, `on_stop`) never waits on it.
async fn shutdown(
    daemon: &Daemon,
    action: fa::PowerAction,
    reason: fa::PowerReason,
    force: bool,
) -> Result<(), fa::AccountError> {
    let options = {
        let mut accounts = daemon.accounts.lock().await;
        let state = accounts.power_state()?;
        let plan = power::plan(state, action, reason).inspect_err(|e| {
            log::warn!("F7: {action:?} ({reason:?}) refused while {state:?}: {e:?}");
        })?;
        if plan.end_session_first {
            let ended = accounts.logout(force).await;
            drop(accounts);
            daemon.notify();
            ended.inspect_err(|e| log::info!("F7: {action:?} stopped: {e:?}"))?;
        }
        plan.options
    };
    log::info!("F7: asking the device to {action:?} ({reason:?})");
    daemon.accounts.lock().await.power_asked();
    match power::ask_device(options).await {
        Ok(()) => Ok(()),
        // The session has already ended: the user is at the greeter with
        // no word of why. Counted for Inspect (`session/power_failures_total`).
        Err(e) => {
            log::error!("F7: the device refused to {action:?}: {e:#}");
            daemon.accounts.lock().await.power_failed();
            Err(fa::AccountError::Internal)
        }
    }
}

/// U6: `Session.WatchState` without the verbs.
async fn serve_observer(
    daemon: Rc<Daemon>,
    stream: fa::SessionObserverRequestStream,
) -> Result<(), Error> {
    let seen = Rc::new(Cell::new(None::<u64>));
    let watch_pending = Rc::new(Cell::new(false));
    stream
        .map_err(Error::from)
        .try_for_each_concurrent(Some(MAX_CONCURRENT_REQUESTS), |request| {
            let daemon = daemon.clone();
            let seen = seen.clone();
            let watch_pending = watch_pending.clone();
            async move {
                match request {
                    fa::SessionObserverRequest::WatchState { responder } => {
                        let _guard = WatchGuard::acquire(&watch_pending)?;
                        responder.send(&daemon.watch_state(&seen).await)?;
                    }
                    fa::SessionObserverRequest::_UnknownMethod { ordinal, .. } => {
                        log::warn!("U6: unknown SessionObserver method {ordinal}");
                    }
                }
                Ok(())
            }
        })
        .await
}

/// U6: open `name`'s directory on the current account's volume, per call.
async fn serve_user_state(
    user_root: std::sync::Arc<UserRoot>,
    name: &'static str,
    mut stream: fa::UserStateRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fa::UserStateRequest::Open { directory, responder } => {
                let result = user_root.open_dir(&volume::system_state_dir(name), directory);
                if let Err(status) = result {
                    log::info!("U6: UserState.{name}.Open: {status} (nobody logged in?)");
                }
                responder.send(result.map_err(|_| fa::AccountError::BadState))?;
            }
            fa::UserStateRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("U6: unknown UserState method {ordinal}");
            }
        }
    }
    Ok(())
}

async fn serve_manager(
    daemon: Rc<Daemon>,
    stream: fa::AccountManagerRequestStream,
) -> Result<(), Error> {
    // Concurrent, as the greeter's: a parked `WatchAccounts` must not hold up
    // the connection's other calls (U7).
    let seen = Rc::new(Cell::new(None::<u64>));
    let watch_pending = Rc::new(Cell::new(false));
    stream
        .map_err(Error::from)
        .try_for_each_concurrent(Some(MAX_CONCURRENT_REQUESTS), |request| {
            let daemon = daemon.clone();
            let seen = seen.clone();
            let watch_pending = watch_pending.clone();
            async move {
                match request {
                    fa::AccountManagerRequest::WatchAccounts { responder } => {
                        let _guard = WatchGuard::acquire(&watch_pending)?;
                        responder.send(&daemon.watch_accounts(&seen).await)?;
                    }
                    fa::AccountManagerRequest::Create {
                        display_name,
                        role: r,
                        passphrase,
                        admin_passphrase,
                        responder,
                    } => {
                        let (passphrase, admin) =
                            (Secret::new(passphrase), Secret::new(admin_passphrase));
                        let result = match role(r) {
                            Some(r) => {
                                daemon
                                    .accounts
                                    .lock()
                                    .await
                                    .create(&display_name, r, &passphrase, &admin)
                                    .await
                            }
                            None => Err(fa::AccountError::Internal),
                        };
                        daemon.notify();
                        // U7: the id only; the account's recovery key is made and
                        // shown to it at its first login.
                        responder.send(result.as_ref().map(|c| c.id.as_str()).map_err(|e| *e))?;
                    }
                    fa::AccountManagerRequest::Remove { id, admin_passphrase, responder } => {
                        let admin = Secret::new(admin_passphrase);
                        let result = daemon.accounts.lock().await.remove(&id, &admin).await;
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::AccountManagerRequest::SetRole {
                        id,
                        role: r,
                        admin_passphrase,
                        responder,
                    } => {
                        let admin = Secret::new(admin_passphrase);
                        let result = match role(r) {
                            Some(r) => daemon.accounts.lock().await.set_role(&id, r, &admin).await,
                            None => Err(fa::AccountError::Internal),
                        };
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::AccountManagerRequest::SetDisplayName { display_name, responder } => {
                        let result = daemon.accounts.lock().await.set_display_name(&display_name);
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::AccountManagerRequest::ChangePassphrase {
                        old_passphrase,
                        new_passphrase,
                        responder,
                    } => {
                        let (old, new) = (Secret::new(old_passphrase), Secret::new(new_passphrase));
                        let result =
                            daemon.accounts.lock().await.change_passphrase(&old, &new).await;
                        daemon.notify();
                        responder.send(result)?;
                    }
                    fa::AccountManagerRequest::RegenerateRecoveryKey { passphrase, responder } => {
                        let passphrase = Secret::new(passphrase);
                        let result =
                            daemon.accounts.lock().await.regenerate_recovery_key(&passphrase).await;
                        daemon.notify();
                        responder.send(result.as_ref().map(|k| k.as_bytes()).map_err(|e| *e))?;
                    }
                    fa::AccountManagerRequest::CheckPassphrase {
                        display_name,
                        passphrase,
                        responder,
                    } => {
                        let passphrase = Secret::new(passphrase);
                        responder.send(
                            daemon
                                .accounts
                                .lock()
                                .await
                                .check_passphrase(&display_name, &passphrase),
                        )?;
                    }
                    fa::AccountManagerRequest::_UnknownMethod { ordinal, .. } => {
                        log::warn!("U2: unknown AccountManager method {ordinal}");
                    }
                }
                Ok(())
            }
        })
        .await
}

/// F3b: `PowerKey`, the window manager's power key: each press counts as
/// one of the platform button's (`Session.WatchPowerButton`).
async fn serve_power_key(
    daemon: Rc<Daemon>,
    stream: fa::PowerKeyRequestStream,
) -> Result<(), Error> {
    stream
        .map_err(Error::from)
        .try_for_each(|request| {
            let daemon = daemon.clone();
            async move {
                match request {
                    fa::PowerKeyRequest::Pressed { responder } => {
                        daemon.accounts.lock().await.power_button_pressed();
                        daemon.notify();
                        responder.send()?;
                    }
                    fa::PowerKeyRequest::_UnknownMethod { ordinal, .. } => {
                        log::warn!("F3b: unknown PowerKey method {ordinal}");
                    }
                }
                Ok(())
            }
        })
        .await
}

/// F3: take the power button and publish its presses (`power_button.rs`),
/// reconnecting with backoff if the monitor restarts.
fn watch_power_button(daemon: Rc<Daemon>, scope: &fuchsia_async::Scope) {
    scope.spawn_local(async move {
        let mut backoff = std::time::Duration::from_millis(500);
        loop {
            let Some(button) = power_button::Button::take().await else {
                // First-time unrouted or unavailable monitor: stop quietly if
                // we never connected before.
                if backoff == std::time::Duration::from_millis(500) {
                    return;
                }
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
                continue;
            };
            backoff = std::time::Duration::from_millis(500);
            let button = Rc::new(button);
            let mut presses = button.presses();
            *daemon.button.borrow_mut() = Some(button);
            while presses.next().await.is_some() {
                daemon.accounts.lock().await.power_button_pressed();
                daemon.notify();
            }
            *daemon.button.borrow_mut() = None;
            log::warn!("F3: the power button's connection ended; reconnecting");
            fuchsia_async::Timer::new(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
        }
    });
}

/// U4: on `Lifecycle.Stop`, lock the unlocked volume before exiting.
fn watch_lifecycle(daemon: Rc<Daemon>, scope: &fuchsia_async::Scope) {
    use fidl::endpoints::{ControlHandle, RequestStream};
    use fidl_fuchsia_process_lifecycle::{LifecycleRequest, LifecycleRequestStream};
    use fuchsia_runtime::{HandleInfo, HandleType};
    let Some(handle) =
        fuchsia_runtime::take_startup_handle(HandleInfo::new(HandleType::Lifecycle, 0))
    else {
        log::warn!("U4: no Lifecycle channel; a stop will not lock the volume first");
        return;
    };
    let channel = fuchsia_async::Channel::from_channel(zx::Channel::from(handle));
    let mut requests = LifecycleRequestStream::from_channel(channel.into());
    scope.spawn_local(async move {
        if let Ok(Some(LifecycleRequest::Stop { control_handle })) = requests.try_next().await {
            // F3: the platform's button powers off again once we are gone.
            let button = daemon.button.borrow().clone();
            if let Some(button) = button {
                button.release().await;
            }
            daemon.accounts.lock().await.on_stop().await;
            control_handle.shutdown();
            std::process::exit(0);
        }
    });
}

#[fuchsia::main(logging_tags = ["camellia_accounts"])]
async fn main() -> Result<(), Error> {
    // U8: `root/session`, read by the logout audit.
    let _inspect = inspect_runtime::publish(
        fuchsia_inspect::component::inspector(),
        inspect_runtime::PublishOptions::default(),
    );
    let config = accounts_config::Config::take_from_startup_handle();
    let params = kdf::Params {
        m_kib: config.kdf_memory_kib,
        t: config.kdf_iterations,
        p: config.kdf_parallelism,
    };
    let user_root = UserRoot::new();
    let layer = user_layer::Config {
        url: config.user_layer_url.clone(),
        self_name: config.self_name.clone(),
    };
    let accounts = Accounts::start(Store::new(STORE_DIR), params, user_root.clone(), layer).await;
    let daemon = Rc::new(Daemon {
        accounts: Mutex::new(accounts),
        waiting: RefCell::new(Vec::new()),
        button: RefCell::new(None),
    });

    let mut fs: ServiceFs<ServiceObjLocal<'_, Incoming>> = ServiceFs::new_local();
    fs.dir("svc")
        .add_fidl_service(Incoming::Greeter)
        .add_fidl_service(Incoming::Session)
        .add_fidl_service(Incoming::Observer)
        .add_fidl_service(Incoming::Manager)
        .add_fidl_service(Incoming::PowerKey);
    for name in volume::SYSTEM_STATE {
        fs.dir("svc")
            .add_fidl_service_at(format!("camellia.accounts.UserState.{name}"), move |s| {
                Incoming::UserState(name, s)
            });
    }
    fs.add_entry_at("user_root", user_root.clone());
    fs.take_and_serve_directory_handle().context("serving the outgoing directory")?;
    let scope = fuchsia_async::Scope::new_with_name("camellia_accounts");
    watch_lifecycle(daemon.clone(), &scope);
    watch_power_button(daemon.clone(), &scope);
    fs.for_each_concurrent(None, |incoming| {
        let daemon = daemon.clone();
        let user_root = user_root.clone();
        async move {
            let result = match incoming {
                Incoming::Greeter(stream) => serve_greeter(daemon, stream).await,
                Incoming::Session(stream) => serve_session(daemon, stream).await,
                Incoming::Observer(stream) => serve_observer(daemon, stream).await,
                Incoming::Manager(stream) => serve_manager(daemon, stream).await,
                Incoming::PowerKey(stream) => serve_power_key(daemon, stream).await,
                Incoming::UserState(name, stream) => {
                    serve_user_state(user_root, name, stream).await
                }
            };
            if let Err(e) = result {
                log::info!("U2: a connection ended: {e:#}");
            }
        }
    })
    .await;
    Ok(())
}
