// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The accounts and the session state machine (u1_accounts_design.md §6).
//! Every operation that changes state runs alone (main.rs holds the lock);
//! the daemon keeps no key between operations, only the crypt child of the
//! unlocked account does.

use crate::keys::{Kdf, Mvk, Slot, SlotKind, WrongKey, random};
use crate::policy::{self, Problem};
use crate::recovery::RecoveryKey;
use crate::secret::Secret;
use crate::store::{Record, Role, Store};
use crate::throttle::Attempts;
use crate::user_root::UserRoot;
use crate::{kdf, power, user_layer, volume};
use fidl_camellia_accounts as fa;
use fuchsia_async as fasync;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub type Result<T> = std::result::Result<T, fa::AccountError>;

const SALT_BYTES: usize = 32;

/// A credential, as given.
pub enum Credential {
    Passphrase(Secret<String>),
    Recovery(RecoveryKey),
}

/// A new account, as `NewAccount` carries it.
pub struct Created {
    pub id: String,
    /// Shown once; wiped when dropped.
    pub recovery_key: Secret<String>,
}

struct Unlocked {
    id: String,
    mounted: volume::Mounted,
    locked: bool,
}

/// What a watcher has seen; bumped by every change it should hear about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Generations {
    pub accounts: u64,
    pub state: u64,
    /// F3: one per power-button press.
    pub power_button: u64,
}

/// F3: the power button's presses, for `Session.WatchPowerButton`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerButton {
    /// Every press since the daemon started.
    pub presses: u64,
    /// The session's state at the latest (`LOGGED_OUT` before any).
    pub state: Option<fa::SessionState>,
}

pub struct Accounts {
    store: Store,
    kdf: kdf::Params,
    records: Vec<Record>,
    attempts: HashMap<String, Attempts>,
    session: Option<Unlocked>,
    user_root: Arc<UserRoot>,
    /// U4: the user layer created at login.
    layer: user_layer::Config,
    /// The store could not be read: serve nothing rather than start over.
    broken: bool,
    pub generations: Generations,
    /// F3: the power button's presses.
    pub power_button: PowerButton,
    /// U8: what the logout audit reads.
    inspect: crate::inspect::SessionInspect,
}

fn internal(context: &str, e: impl std::fmt::Debug) -> fa::AccountError {
    log::error!("U2: {context}: {e:?}");
    fa::AccountError::Internal
}

fn problem(p: Problem) -> fa::AccountError {
    match p {
        Problem::TooShort => fa::AccountError::PassphraseTooShort,
        Problem::Invalid => fa::AccountError::PassphraseInvalid,
        Problem::Guessable => fa::AccountError::PassphraseGuessable,
    }
}

fn new_id() -> String {
    random::<16>().iter().map(|b| format!("{b:02x}")).collect()
}

/// A passphrase being set: valid, and within the policy for `display_name`.
fn new_passphrase(display_name: &str, bytes: &[u8]) -> Result<Secret<String>> {
    let passphrase = policy::normalize(bytes).map_err(problem)?;
    policy::check(display_name, &passphrase).map_err(problem)?;
    Ok(passphrase)
}

/// A passphrase being tried. Bytes that could never have been set are a
/// wrong credential, and not an attempt.
fn given_passphrase(bytes: &[u8]) -> Result<Secret<String>> {
    policy::normalize(bytes).map_err(|_| fa::AccountError::WrongCredential)
}

fn display_name(name: &str) -> Result<String> {
    policy::display_name(name).ok_or(fa::AccountError::InvalidName)
}

/// The Argon2id KEK, on a thread: a second of work must not stall the
/// executor that answers watches.
async fn derive(
    passphrase: &Secret<String>,
    salt: &[u8],
    params: kdf::Params,
) -> Result<Secret<[u8; 32]>> {
    let passphrase = passphrase.clone();
    let salt = salt.to_vec();
    let start = zx::MonotonicInstant::get();
    let kek = fasync::unblock(move || kdf::derive(passphrase.as_bytes(), &salt, params))
        .await
        .map_err(|e| internal("Argon2id refused its parameters", e))?;
    // The login-latency budget (u1 §3.1) is this number.
    log::info!(
        "U2: Argon2id {} KiB took {} ms",
        params.m_kib,
        (zx::MonotonicInstant::get() - start).into_millis()
    );
    Ok(kek)
}

impl Accounts {
    /// Loads the store and sweeps orphan volumes.
    pub async fn start(
        store: Store,
        configured: kdf::Params,
        user_root: Arc<UserRoot>,
        layer: user_layer::Config,
    ) -> Self {
        let (kdf, raised) = configured.at_least_floor();
        if raised {
            log::warn!("U2: KDF parameters {configured:?} are below the floor; using {kdf:?}");
        }
        let (records, broken) = match store.load_accounts() {
            Ok(records) => (records, false),
            Err(e) => {
                log::error!("U2: the account store cannot be read; refusing to serve: {e:#}");
                (Vec::new(), true)
            }
        };
        let now = zx::MonotonicInstant::get();
        let attempts = match store.load_attempts() {
            Ok(counts) => records
                .iter()
                .map(|r| {
                    (r.id.clone(), Attempts::loaded(counts.get(&r.id).copied().unwrap_or(0), now))
                })
                .collect(),
            Err(e) => {
                // Fail closed without locking anyone out for good: every
                // account starts at the first wait.
                log::error!(
                    "U2: attempts.json cannot be read; every account starts throttled: {e:#}"
                );
                records
                    .iter()
                    .map(|r| {
                        (r.id.clone(), Attempts::loaded(crate::throttle::FREE_FAILURES + 1, now))
                    })
                    .collect()
            }
        };
        let mut accounts = Accounts {
            store,
            kdf,
            records,
            attempts,
            session: None,
            user_root,
            layer,
            broken,
            generations: Generations::default(),
            power_button: PowerButton::default(),
            inspect: crate::inspect::SessionInspect::new(
                fuchsia_inspect::component::inspector().root(),
            ),
        };
        if !broken {
            accounts.sweep().await;
        }
        if accounts.layer.enabled() {
            // A layer left by a crashed daemon: its volume shut itself down
            // (U0 §7.3), so it is dead weight.
            if let Err(e) = user_layer::destroy().await {
                log::warn!("U4: clearing a leftover user layer: {e:#}");
            }
        }
        log::info!("U2: {} account(s); KDF {:?}", accounts.records.len(), accounts.kdf);
        accounts
    }

    /// Removes `camellia-user-*` volumes that no record names: left by a
    /// crash during create or remove (u1 §6.6).
    async fn sweep(&mut self) {
        let volumes = match volume::list().await {
            Ok(v) => v,
            Err(e) => {
                log::error!("U2: listing volumes: {e:#}");
                return;
            }
        };
        for id in volumes {
            if self.record(&id).is_none() {
                match volume::remove(&id).await {
                    Ok(()) => log::info!("U2: removed orphan volume of {id}"),
                    Err(e) => log::error!("U2: removing orphan volume of {id}: {e:#}"),
                }
            }
        }
        for record in &self.records {
            log::debug!("U2: account {} ({:?})", record.id, record.role);
        }
    }

    fn usable(&self) -> Result<()> {
        if self.broken { Err(fa::AccountError::Internal) } else { Ok(()) }
    }

    fn record(&self, id: &str) -> Option<&Record> {
        self.records.iter().find(|r| r.id == id)
    }

    fn record_mut(&mut self, id: &str) -> Option<&mut Record> {
        self.records.iter_mut().find(|r| r.id == id)
    }

    fn save_records(&self) -> Result<()> {
        self.store.save_accounts(&self.records).map_err(|e| internal("saving accounts.json", e))
    }

    fn save_attempts(&self) -> Result<()> {
        let counts: BTreeMap<String, u32> =
            self.attempts.iter().map(|(id, a)| (id.clone(), a.failures)).collect();
        self.store.save_attempts(&counts).map_err(|e| internal("saving attempts.json", e))
    }

    fn admins(&self) -> usize {
        self.records.iter().filter(|r| r.role == Role::Admin).count()
    }

    // ---- reading ----

    pub fn infos(&self) -> Vec<fa::AccountInfo> {
        self.records.iter().map(info).collect()
    }

    pub fn status(&self) -> fa::SessionStatus {
        let Some(session) = &self.session else {
            return fa::SessionStatus {
                state: Some(fa::SessionState::LoggedOut),
                ..Default::default()
            };
        };
        fa::SessionStatus {
            state: Some(if session.locked {
                fa::SessionState::Locked
            } else {
                fa::SessionState::Active
            }),
            account: self.record(&session.id).map(info),
            ..Default::default()
        }
    }

    pub fn attempts(&self, id: &str) -> Result<(u32, std::time::Duration)> {
        self.usable()?;
        self.record(id).ok_or(fa::AccountError::NoSuchAccount)?;
        let a = self.attempts.get(id).copied().unwrap_or_else(Attempts::new);
        Ok((a.failures, a.retry_after(zx::MonotonicInstant::get())))
    }

    pub fn check_passphrase(&self, name: &str, passphrase: &[u8]) -> Result<()> {
        let name = display_name(name)?;
        new_passphrase(&name, passphrase).map(drop)
    }

    // ---- credentials ----

    /// Checks `credential` against `id`'s slot and returns the master key.
    /// Throttled; the attempt is counted and persisted before it runs.
    async fn authenticate(&mut self, id: &str, credential: Credential) -> Result<Mvk> {
        let record = self.record(id).ok_or(fa::AccountError::NoSuchAccount)?.clone();
        let now = zx::MonotonicInstant::get();
        let attempts = self.attempts.entry(id.to_string()).or_insert_with(Attempts::new);
        if !attempts.retry_after(now).is_zero() {
            return Err(fa::AccountError::Throttled);
        }
        attempts.begin();
        self.save_attempts()?;

        let opened = match &credential {
            Credential::Passphrase(passphrase) => {
                let slot = record
                    .slot(SlotKind::Passphrase)
                    .ok_or_else(|| internal("no passphrase slot", id))?;
                let Kdf::Argon2id { params, salt, .. } = &slot.kdf else {
                    return Err(internal("the passphrase slot is not Argon2id", id));
                };
                let kek = derive(passphrase, salt, *params).await?;
                slot.open(id, &kek)
            }
            Credential::Recovery(key) => {
                let slot = record
                    .slot(SlotKind::Recovery)
                    .ok_or_else(|| internal("no recovery slot", id))?;
                let Kdf::HkdfSha256 { salt } = &slot.kdf else {
                    return Err(internal("the recovery slot is not HKDF", id));
                };
                slot.open(id, &key.kek(salt))
            }
        };
        let attempts = self.attempts.entry(id.to_string()).or_insert_with(Attempts::new);
        match opened {
            Err(WrongKey) => {
                attempts.failed(zx::MonotonicInstant::get());
                log::info!("U2: wrong credential for {id} ({} failure(s))", attempts.failures);
                // Already counted; a failed save loses nothing.
                let _ = self.save_attempts();
                Err(fa::AccountError::WrongCredential)
            }
            Ok(mvk) => {
                attempts.succeeded();
                self.save_attempts()?;
                if let Credential::Passphrase(passphrase) = &credential {
                    self.rewrap_if_stale(id, passphrase, &mvk).await;
                }
                Ok(mvk)
            }
        }
    }

    /// U1 §3.1: a slot made with other parameters than the configured ones
    /// is re-wrapped at login. A failure keeps the old slot.
    async fn rewrap_if_stale(&mut self, id: &str, passphrase: &Secret<String>, mvk: &Mvk) {
        let stale = self.record(id).and_then(|r| r.slot(SlotKind::Passphrase)).is_some_and(
            |s| !matches!(&s.kdf, Kdf::Argon2id { params, .. } if *params == self.kdf),
        );
        if !stale {
            return;
        }
        match self.passphrase_slot(id, passphrase, mvk).await {
            Ok(slot) => {
                let previous = self.record(id).cloned();
                self.record_mut(id).expect("checked above").set_slot(slot);
                if self.save_records().is_ok() {
                    log::info!("U2: re-wrapped {id} with KDF {:?}", self.kdf);
                } else if let Some(previous) = previous {
                    *self.record_mut(id).expect("checked above") = previous;
                }
            }
            Err(e) => log::error!("U2: re-wrapping {id}: {e:?}"),
        }
    }

    async fn passphrase_slot(
        &self,
        id: &str,
        passphrase: &Secret<String>,
        mvk: &Mvk,
    ) -> Result<Slot> {
        let salt = random::<SALT_BYTES>().to_vec();
        let kek = derive(passphrase, &salt, self.kdf).await?;
        let kdf = Kdf::Argon2id { v: kdf::VERSION, params: self.kdf, salt };
        Ok(Slot::wrap(id, SlotKind::Passphrase, kdf, &kek, mvk))
    }

    fn recovery_slot(id: &str, mvk: &Mvk) -> (Slot, RecoveryKey) {
        let key = RecoveryKey::generate();
        let salt = random::<SALT_BYTES>().to_vec();
        let kek = key.kek(&salt);
        (Slot::wrap(id, SlotKind::Recovery, Kdf::HkdfSha256 { salt }, &kek, mvk), key)
    }

    // ---- lifecycle ----

    async fn create_account(
        &mut self,
        name: String,
        role: Role,
        passphrase: Secret<String>,
        must_change_passphrase: bool,
    ) -> Result<Created> {
        if self.records.len() >= fa::MAX_ACCOUNTS as usize {
            return Err(fa::AccountError::TooManyAccounts);
        }
        let id = new_id();
        let mvk = Mvk::generate();
        let passphrase_slot = self.passphrase_slot(&id, &passphrase, &mvk).await?;
        let (recovery_slot, key) = Self::recovery_slot(&id, &mvk);
        // The volume first: a crash now leaves an orphan for the sweep, never
        // a record without a volume.
        volume::create(&id, &mvk.fxfs_keys())
            .await
            .map_err(|e| internal("creating a volume", e))?;
        drop(mvk);
        self.records.push(Record {
            id: id.clone(),
            display_name: name,
            role,
            slots: vec![passphrase_slot, recovery_slot],
            must_change_passphrase,
        });
        if let Err(e) = self.save_records() {
            self.records.pop();
            if let Err(e) = volume::remove(&id).await {
                log::error!("U2: removing the volume of unsaved {id}: {e:#}");
            }
            return Err(e);
        }
        self.attempts.insert(id.clone(), Attempts::new());
        self.generations.accounts += 1;
        log::info!("U2: created {id} ({role:?})");
        Ok(Created { id, recovery_key: key.display() })
    }

    /// Mounts the account's volume and starts its session.
    async fn start_session(&mut self, id: &str, mvk: Mvk) -> Result<()> {
        let keys = mvk.fxfs_keys();
        drop(mvk);
        let mounted = volume::mount(id, &keys).await.map_err(|e| {
            log::error!("U2: the volume of {id} would not mount: {:#}", e.0);
            fa::AccountError::VolumeFailed
        })?;
        drop(keys);
        self.user_root.set(Some(Clone::clone(mounted.root())));
        if self.layer.enabled() {
            if let Err(e) = user_layer::create(&self.layer).await {
                log::error!("U4: the user layer of {id} could not be created: {e:#}");
                self.user_root.set(None);
                self.inspect.shut_down(mounted.lock().await);
                return Err(fa::AccountError::Internal);
            }
        }
        self.session = Some(Unlocked { id: id.to_string(), mounted, locked: false });
        self.inspect.mounted(true);
        self.generations.state += 1;
        log::info!("U2: {id} logged in");
        Ok(())
    }

    pub async fn create_first_account(&mut self, name: &str, passphrase: &[u8]) -> Result<Created> {
        self.usable()?;
        if !self.records.is_empty() || self.session.is_some() {
            return Err(fa::AccountError::BadState);
        }
        let name = display_name(name)?;
        let passphrase = new_passphrase(&name, passphrase)?;
        self.create_account(name, Role::Admin, passphrase, false).await
    }

    pub async fn login(&mut self, id: &str, passphrase: &[u8]) -> Result<()> {
        self.usable()?;
        if self.session.is_some() {
            return Err(fa::AccountError::BadState);
        }
        self.record(id).ok_or(fa::AccountError::NoSuchAccount)?;
        let mvk =
            self.authenticate(id, Credential::Passphrase(given_passphrase(passphrase)?)).await?;
        if self.record(id).is_some_and(|r| r.must_change_passphrase) {
            // U7: right, but the admin's temporary passphrase.
            drop(mvk);
            log::info!("U7: {id} must choose its own passphrase first");
            return Err(fa::AccountError::MustChangePassphrase);
        }
        self.start_session(id, mvk).await
    }

    pub async fn unlock(&mut self, passphrase: &[u8]) -> Result<()> {
        self.usable()?;
        let id = match &self.session {
            Some(s) if s.locked => s.id.clone(),
            _ => return Err(fa::AccountError::BadState),
        };
        drop(self.authenticate(&id, Credential::Passphrase(given_passphrase(passphrase)?)).await?);
        self.session.as_mut().expect("checked above").locked = false;
        self.generations.state += 1;
        Ok(())
    }

    pub async fn recover(&mut self, id: &str, key: &[u8], new: &[u8]) -> Result<Secret<String>> {
        self.usable()?;
        if self.session.is_some() {
            return Err(fa::AccountError::BadState);
        }
        let name = self.record(id).ok_or(fa::AccountError::NoSuchAccount)?.display_name.clone();
        let new = new_passphrase(&name, new)?;
        let key = RecoveryKey::parse(key).map_err(|_| fa::AccountError::WrongCredential)?;
        let mvk = self.authenticate(id, Credential::Recovery(key)).await?;
        // The typed key may have been seen: it is replaced.
        let key = self.replace_passphrase_and_key(id, &new, mvk).await?;
        log::info!("U2: {id} recovered; new passphrase and recovery key");
        Ok(key)
    }

    /// U7: an account an admin added chooses its own passphrase at first
    /// login, and only now is given a recovery key -- the admin saw neither.
    pub async fn set_first_passphrase(
        &mut self,
        id: &str,
        temporary: &[u8],
        new: &[u8],
    ) -> Result<Secret<String>> {
        self.usable()?;
        if self.session.is_some() {
            return Err(fa::AccountError::BadState);
        }
        let record = self.record(id).ok_or(fa::AccountError::NoSuchAccount)?;
        if !record.must_change_passphrase {
            return Err(fa::AccountError::BadState);
        }
        let name = record.display_name.clone();
        let temp_norm = given_passphrase(temporary)?;
        let new = new_passphrase(&name, new)?;
        if temp_norm.as_str() == new.as_str() {
            // What the admin typed must stop working (compared after NFC
            // normalization so an equivalent Unicode form cannot bypass it).
            return Err(fa::AccountError::PassphraseInvalid);
        }
        let mvk = self.authenticate(id, Credential::Passphrase(temp_norm)).await?;
        let key = self.replace_passphrase_and_key(id, &new, mvk).await?;
        log::info!("U7: {id} chose its own passphrase; recovery key made");
        Ok(key)
    }

    /// U2/U5/U7: a new passphrase slot and a new recovery slot for `id`,
    /// once its volume is proven to open with `mvk` (then locked again: this
    /// never logs in, so the caller can show the key before the session
    /// moves). Clears `must_change_passphrase`. The new recovery key.
    async fn replace_passphrase_and_key(
        &mut self,
        id: &str,
        new: &Secret<String>,
        mvk: Mvk,
    ) -> Result<Secret<String>> {
        let passphrase_slot = self.passphrase_slot(id, new, &mvk).await?;
        let (recovery_slot, key) = Self::recovery_slot(id, &mvk);
        // The volume must open before anything is replaced: one that cannot
        // mount leaves the old passphrase and key working.
        {
            let keys = mvk.fxfs_keys();
            drop(mvk);
            let mounted = volume::mount(id, &keys).await.map_err(|e| {
                log::error!("U2: the volume of {id} would not mount: {:#}", e.0);
                fa::AccountError::VolumeFailed
            })?;
            self.inspect.shut_down(mounted.lock().await);
        }
        let previous = self.record(id).cloned().expect("the caller checked");
        let record = self.record_mut(id).expect("the caller checked");
        record.set_slot(passphrase_slot);
        record.set_slot(recovery_slot);
        record.must_change_passphrase = false;
        if let Err(e) = self.save_records() {
            *self.record_mut(id).expect("the caller checked") = previous;
            return Err(e);
        }
        self.generations.accounts += 1;
        Ok(key.display())
    }

    pub fn lock(&mut self) -> Result<()> {
        self.usable()?;
        let session = self.session.as_mut().ok_or(fa::AccountError::BadState)?;
        if !session.locked {
            session.locked = true;
            self.generations.state += 1;
            log::info!("U2: locked");
        }
        Ok(())
    }

    /// F7: the session's state, as `Session.Shutdown` decides by it.
    pub fn power_state(&self) -> Result<power::State> {
        self.usable()?;
        Ok(match &self.session {
            None => power::State::LoggedOut,
            Some(s) if s.locked => power::State::Locked,
            Some(_) => power::State::Active,
        })
    }

    /// F3: the power button was pressed: counted with the session's state
    /// now, which says who answers it (`Session.WatchPowerButton`).
    pub fn power_button_pressed(&mut self) {
        let state = self.status().state;
        self.power_button = PowerButton { presses: self.power_button.presses + 1, state };
        self.generations.power_button += 1;
        log::info!("F3: the power button, press {} while {state:?}", self.power_button.presses);
    }

    /// F7: the device was asked to restart or power off.
    pub fn power_asked(&self) {
        self.inspect.power_asked();
    }

    /// F7: ... and refused.
    pub fn power_failed(&self) {
        self.inspect.power_failed();
    }

    pub async fn logout(&mut self, force: bool) -> Result<()> {
        self.usable()?;
        if self.session.is_none() {
            return Err(fa::AccountError::BadState);
        }
        // U4: the apps first, as their close buttons would: one that
        // declines (unsaved work) stops the logout unless it is forced.
        let declined = user_layer::close_apps().await;
        if !declined.is_empty() {
            if !force {
                log::info!("U4: logout cancelled; still open: {}", declined.join(", "));
                return Err(fa::AccountError::AppsStillOpen);
            }
            log::info!("U4: forced logout; closing anyway: {}", declined.join(", "));
        }
        if self.layer.enabled() {
            if let Err(e) = user_layer::destroy().await {
                log::error!("U4: destroying the user layer: {e:#}");
            }
        }
        let session = self.session.take().ok_or(fa::AccountError::BadState)?;
        self.user_root.set(None);
        let ok = session.mounted.lock().await;
        self.inspect.shut_down(ok);
        self.inspect.mounted(false);
        self.inspect.logged_out();
        self.generations.state += 1;
        log::info!(
            "U2: {} logged out; volume locked ({})",
            session.id,
            if ok { "shut down" } else { "SHUTDOWN FAILED" }
        );
        Ok(())
    }

    /// U4: the component is stopping (a session restart or shutdown). The
    /// user layer has already been stopped (it depends on this component);
    /// lock the volume while its crypt child is still running (this
    /// component uses its `CryptService`, so it stops after us). Without
    /// this the volume stays bound in Fxfs and cannot be mounted again until
    /// a reboot (u4_user_layer.md §7).
    pub async fn on_stop(&mut self) {
        if let Some(session) = self.session.take() {
            self.user_root.set(None);
            let ok = session.mounted.lock().await;
            self.inspect.shut_down(ok);
            self.inspect.mounted(false);
            log::info!("U4: stopping; {} locked", session.id);
        }
    }

    // ---- AccountManager: acting as the unlocked account ----

    /// The unlocked, unlocked-screen account.
    fn current(&self) -> Result<String> {
        self.usable()?;
        match &self.session {
            Some(s) if !s.locked => Ok(s.id.clone()),
            _ => Err(fa::AccountError::BadState),
        }
    }

    fn current_admin(&self) -> Result<String> {
        let id = self.current()?;
        if self.record(&id).map(|r| r.role) != Some(Role::Admin) {
            return Err(fa::AccountError::NotPermitted);
        }
        Ok(id)
    }

    /// Re-confirms the admin, as `sudo` does (u1 §6.6).
    async fn confirm(&mut self, id: &str, passphrase: &[u8]) -> Result<()> {
        drop(self.authenticate(id, Credential::Passphrase(given_passphrase(passphrase)?)).await?);
        Ok(())
    }

    pub async fn create(
        &mut self,
        name: &str,
        role: Role,
        passphrase: &[u8],
        admin_passphrase: &[u8],
    ) -> Result<Created> {
        let admin = self.current_admin()?;
        if self.records.len() >= fa::MAX_ACCOUNTS as usize {
            return Err(fa::AccountError::TooManyAccounts);
        }
        let name = display_name(name)?;
        let passphrase = new_passphrase(&name, passphrase)?;
        self.confirm(&admin, admin_passphrase).await?;
        // U7: the passphrase is the admin's temporary one, and the recovery
        // key made with it is never shown: both are replaced at first login.
        self.create_account(name, role, passphrase, true).await
    }

    pub async fn remove(&mut self, id: &str, admin_passphrase: &[u8]) -> Result<()> {
        let admin = self.current_admin()?;
        let target = self.record(id).ok_or(fa::AccountError::NoSuchAccount)?;
        if id == admin {
            return Err(fa::AccountError::BadState);
        }
        if target.role == Role::Admin && self.admins() <= 1 {
            return Err(fa::AccountError::NotPermitted);
        }
        self.confirm(&admin, admin_passphrase).await?;
        // The record first: with its wrapped keys gone, the volume is
        // ciphertext to everyone even if removing it fails (crypto-shred).
        let index = self.records.iter().position(|r| r.id == id).expect("checked above");
        let removed = self.records.remove(index);
        if let Err(e) = self.save_records() {
            self.records.insert(index, removed);
            return Err(e);
        }
        self.attempts.remove(id);
        let _ = self.save_attempts();
        self.generations.accounts += 1;
        match volume::remove(id).await {
            Ok(()) => log::info!("U2: removed {id}"),
            Err(e) => log::error!("U2: removed {id}; its volume is left for the sweep: {e:#}"),
        }
        Ok(())
    }

    pub async fn set_role(&mut self, id: &str, role: Role, admin_passphrase: &[u8]) -> Result<()> {
        let admin = self.current_admin()?;
        let target = self.record(id).ok_or(fa::AccountError::NoSuchAccount)?;
        if target.role == role {
            return Ok(());
        }
        if target.role == Role::Admin && self.admins() <= 1 {
            return Err(fa::AccountError::NotPermitted);
        }
        self.confirm(&admin, admin_passphrase).await?;
        let previous = self.record(id).expect("checked above").role;
        self.record_mut(id).expect("checked above").role = role;
        if let Err(e) = self.save_records() {
            self.record_mut(id).expect("checked above").role = previous;
            return Err(e);
        }
        self.generations.accounts += 1;
        self.generations.state += 1;
        log::info!("U2: {id} is now {role:?}");
        Ok(())
    }

    pub fn set_display_name(&mut self, name: &str) -> Result<()> {
        let id = self.current()?;
        let name = display_name(name)?;
        let previous =
            std::mem::replace(&mut self.record_mut(&id).expect("current").display_name, name);
        if let Err(e) = self.save_records() {
            self.record_mut(&id).expect("current").display_name = previous;
            return Err(e);
        }
        self.generations.accounts += 1;
        self.generations.state += 1;
        Ok(())
    }

    pub async fn change_passphrase(&mut self, old: &[u8], new: &[u8]) -> Result<()> {
        let id = self.current()?;
        let name = self.record(&id).expect("current").display_name.clone();
        let new = new_passphrase(&name, new)?;
        let mvk = self.authenticate(&id, Credential::Passphrase(given_passphrase(old)?)).await?;
        let slot = self.passphrase_slot(&id, &new, &mvk).await?;
        let previous = self.record(&id).cloned().expect("current");
        self.record_mut(&id).expect("current").set_slot(slot);
        if let Err(e) = self.save_records() {
            *self.record_mut(&id).expect("current") = previous;
            return Err(e);
        }
        log::info!("U2: {id} changed passphrase");
        Ok(())
    }

    pub async fn regenerate_recovery_key(&mut self, passphrase: &[u8]) -> Result<Secret<String>> {
        let id = self.current()?;
        let mvk =
            self.authenticate(&id, Credential::Passphrase(given_passphrase(passphrase)?)).await?;
        let (slot, key) = Self::recovery_slot(&id, &mvk);
        let previous = self.record(&id).cloned().expect("current");
        self.record_mut(&id).expect("current").set_slot(slot);
        if let Err(e) = self.save_records() {
            *self.record_mut(&id).expect("current") = previous;
            return Err(e);
        }
        log::info!("U2: {id} has a new recovery key");
        Ok(key.display())
    }
}

fn info(r: &Record) -> fa::AccountInfo {
    fa::AccountInfo {
        id: Some(r.id.clone()),
        display_name: Some(r.display_name.clone()),
        role: Some(match r.role {
            Role::Admin => fa::Role::Admin,
            Role::Standard => fa::Role::Standard,
        }),
        must_change_passphrase: Some(r.must_change_passphrase),
        ..Default::default()
    }
}
