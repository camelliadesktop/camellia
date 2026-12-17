// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U2 hermetic tests: the real `camellia_accounts` against a real Fxfs on a
//! VMO-backed block device, served by this test and routed to the daemon as
//! the session routes fshost's (u2_accounts_daemon.md §7).

use anyhow::Error;
use fidl::endpoints::DiscoverableProtocolMarker;
use fidl_camellia_accounts as fa;
use fidl_camellia_window as fwin;
use fidl_fuchsia_fs_startup::{CreateOptions, MountOptions, VolumesMarker};
use fidl_fuchsia_hardware_power_statecontrol as fpower;
use fidl_fuchsia_io as fio;
use fidl_fuchsia_power_button as fpb;
use fs_management::filesystem::{Filesystem, ServingMultiVolumeFilesystem};
use fuchsia_component::server::ServiceFs;
use fuchsia_component_test::{
    Capability, ChildOptions, LocalComponentHandles, RealmBuilder, RealmInstance, Ref, Route,
};
use futures::StreamExt;
use std::sync::Arc;
use vmo_backed_block_server::{VmoBackedServer, VmoBackedServerConnector};

const ACCOUNTS_URL: &str = "#meta/camellia_accounts.cm";
const PREFIX: &str = "camellia-user-";
const BLOCK_SIZE: u32 = 4096;
const DISK_BYTES: u64 = 256 * 1024 * 1024;

const ANNA: &str = "correct horse battery staple";
const BOB: &str = "purple elephants dance at dawn";
/// U7: what an admin types for an account it adds.
const TEMPORARY: &str = "sunlit harbours hum quietly";

/// A formatted Fxfs on a VMO, kept alive for the test.
async fn fxfs() -> ServingMultiVolumeFilesystem {
    let vmo = zx::Vmo::create(DISK_BYTES).unwrap();
    let server = Arc::new(VmoBackedServer::from_vmo(BLOCK_SIZE, vmo).unwrap());
    let mut fs = Filesystem::new(
        VmoBackedServerConnector::new(server),
        fs_management::Fxfs::dynamic_child(),
    );
    fs.format().await.unwrap();
    fs.serve_multi_volume().await.unwrap()
}

/// The local child that stands in for fshost: `Volumes` and `volumes`
/// from the test's Fxfs.
async fn serve_volumes(
    exposed: fio::DirectoryProxy,
    handles: LocalComponentHandles,
) -> Result<(), Error> {
    let volumes = fuchsia_fs::directory::open_directory(
        &exposed,
        "volumes",
        fio::PERM_READABLE | fio::PERM_WRITABLE,
    )
    .await?;
    let mut fs = ServiceFs::new();
    fs.add_remote("volumes", volumes);
    fs.dir("svc").add_service_at(VolumesMarker::PROTOCOL_NAME, move |channel: zx::Channel| {
        let _ = exposed.open(
            VolumesMarker::PROTOCOL_NAME,
            fio::Flags::PROTOCOL_SERVICE,
            &fio::Options::default(),
            channel,
        );
        None::<()>
    });
    fs.serve_connection(handles.outgoing_dir)?;
    fs.collect::<()>().await;
    Ok(())
}

/// U4: a window manager whose `CloseApps` reports `declined`.
async fn serve_wm(
    declined: Arc<std::sync::Mutex<Vec<String>>>,
    handles: LocalComponentHandles,
) -> Result<(), Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|s: fwin::WindowManagerRequestStream| s);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |mut stream| {
        let declined = declined.clone();
        async move {
            while let Some(Ok(request)) = stream.next().await {
                if let fwin::WindowManagerRequest::CloseApps { responder } = request {
                    let list: Vec<fwin::WindowInfo> = declined
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|id| fwin::WindowInfo {
                            app_id: Some(id.clone()),
                            ..Default::default()
                        })
                        .collect();
                    let _ = responder.send(&list);
                }
            }
        }
    })
    .await;
    Ok(())
}

/// F7: what the fake device was asked, and whether it refuses.
#[derive(Default)]
struct Device {
    asked: std::sync::Mutex<Vec<fpower::ShutdownOptions>>,
    refuses: std::sync::atomic::AtomicBool,
}

/// F7: a `statecontrol.Admin` that records each `Shutdown` and stays up.
async fn serve_admin(device: Arc<Device>, handles: LocalComponentHandles) -> Result<(), Error> {
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|s: fpower::AdminRequestStream| s);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |mut stream| {
        let device = device.clone();
        async move {
            while let Some(Ok(request)) = stream.next().await {
                if let fpower::AdminRequest::Shutdown { options, responder } = request {
                    device.asked.lock().unwrap().push(options);
                    let refuses = device.refuses.load(std::sync::atomic::Ordering::SeqCst);
                    let _ = responder.send(if refuses {
                        Err(zx::Status::ACCESS_DENIED.into_raw())
                    } else {
                        Ok(())
                    });
                }
            }
        }
    })
    .await;
    Ok(())
}

/// F3: the platform's power button, faked: the actions the daemon sets, and
/// the connections a press is sent to.
#[derive(Default)]
struct Button {
    actions: std::sync::Mutex<Vec<fpb::Action>>,
    connections: std::sync::Mutex<Vec<fpb::MonitorControlHandle>>,
}

/// F3: a `fuchsia.power.button.Monitor` that records each `SetAction` and
/// keeps each connection's control handle, to send presses on.
async fn serve_button(button: Arc<Button>, handles: LocalComponentHandles) -> Result<(), Error> {
    use fidl::endpoints::RequestStream as _;
    let mut fs = ServiceFs::new();
    fs.dir("svc").add_fidl_service(|s: fpb::MonitorRequestStream| s);
    fs.serve_connection(handles.outgoing_dir)?;
    fs.for_each_concurrent(None, |mut stream| {
        let button = button.clone();
        async move {
            button.connections.lock().unwrap().push(stream.control_handle());
            while let Some(Ok(request)) = stream.next().await {
                match request {
                    fpb::MonitorRequest::SetAction { action, responder } => {
                        button.actions.lock().unwrap().push(action);
                        let _ = responder.send();
                    }
                    fpb::MonitorRequest::GetAction { responder } => {
                        let last = button.actions.lock().unwrap().last().copied();
                        let _ = responder.send(last.unwrap_or(fpb::Action::Shutdown));
                    }
                }
            }
        }
    })
    .await;
    Ok(())
}

struct Env {
    fs: ServingMultiVolumeFilesystem,
    realm: RealmInstance,
    /// What the fake window manager's `CloseApps` declines.
    declined: Arc<std::sync::Mutex<Vec<String>>>,
    /// F7: the fake device.
    device: Arc<Device>,
    /// F3: the fake power button.
    button: Arc<Button>,
}

impl Env {
    async fn new() -> Env {
        Env::with_fs(fxfs().await).await
    }

    async fn with_fs(fs: ServingMultiVolumeFilesystem) -> Env {
        let declined: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let exposed = Clone::clone(fs.exposed_dir());
        let builder = RealmBuilder::new().await.unwrap();
        let volumes = builder
            .add_local_child(
                "volumes",
                move |handles| Box::pin(serve_volumes(Clone::clone(&exposed), handles)),
                ChildOptions::new(),
            )
            .await
            .unwrap();
        let accounts =
            builder.add_child("accounts", ACCOUNTS_URL, ChildOptions::new()).await.unwrap();
        let wm_declined = declined.clone();
        let wm = builder
            .add_local_child(
                "wm",
                move |handles| Box::pin(serve_wm(wm_declined.clone(), handles)),
                ChildOptions::new(),
            )
            .await
            .unwrap();
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<fwin::WindowManagerMarker>())
                    .from(&wm)
                    .to(&accounts),
            )
            .await
            .unwrap();
        let device: Arc<Device> = Arc::default();
        let admin_device = device.clone();
        let admin = builder
            .add_local_child(
                "admin",
                move |handles| Box::pin(serve_admin(admin_device.clone(), handles)),
                ChildOptions::new(),
            )
            .await
            .unwrap();
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<fpower::AdminMarker>())
                    .from(&admin)
                    .to(&accounts),
            )
            .await
            .unwrap();
        let button: Arc<Button> = Arc::default();
        let monitor_button = button.clone();
        let monitor = builder
            .add_local_child(
                "button",
                move |handles| Box::pin(serve_button(monitor_button.clone(), handles)),
                ChildOptions::new(),
            )
            .await
            .unwrap();
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<fpb::MonitorMarker>())
                    .from(&monitor)
                    .to(&accounts),
            )
            .await
            .unwrap();
        // The floor, to keep the test quick; the daemon never goes below it.
        builder.init_mutable_config_from_package(&accounts).await.unwrap();
        builder.set_config_value(&accounts, "kdf_memory_kib", 65536u32.into()).await.unwrap();
        builder.set_config_value(&accounts, "kdf_parallelism", 1u32.into()).await.unwrap();
        // No session here, so no user layer (u4 §3.2); `user_layer.rs` is
        // exercised on the device.
        builder.set_config_value(&accounts, "user_layer_url", "".into()).await.unwrap();
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<VolumesMarker>())
                    .capability(
                        Capability::directory("volumes").path("/volumes").rights(fio::RW_STAR_DIR),
                    )
                    .from(&volumes)
                    .to(&accounts),
            )
            .await
            .unwrap();
        builder
            .add_route(
                Route::new()
                    .capability(Capability::storage("data"))
                    .capability(Capability::dictionary("diagnostics"))
                    .from(Ref::parent())
                    .to(&accounts),
            )
            .await
            .unwrap();
        builder
            .add_route(
                Route::new()
                    .capability(Capability::protocol::<fa::GreeterMarker>())
                    .capability(Capability::protocol::<fa::SessionMarker>())
                    .capability(Capability::protocol::<fa::PowerKeyMarker>())
                    .capability(Capability::protocol::<fa::AccountManagerMarker>())
                    .capability(Capability::protocol::<fa::SessionObserverMarker>())
                    .capability(Capability::protocol_by_name(
                        "camellia.accounts.UserState.settings",
                    ))
                    .capability(Capability::protocol_by_name("camellia.accounts.UserState.wm"))
                    .capability(Capability::directory("user_root"))
                    .from(&accounts)
                    .to(Ref::parent()),
            )
            .await
            .unwrap();
        let realm = builder.build().await.unwrap();
        Env { fs, realm, declined, device, button }
    }

    fn greeter(&self) -> fa::GreeterProxy {
        self.realm.root.connect_to_protocol_at_exposed_dir().unwrap()
    }

    fn session(&self) -> fa::SessionProxy {
        self.realm.root.connect_to_protocol_at_exposed_dir().unwrap()
    }

    fn power_key(&self) -> fa::PowerKeyProxy {
        self.realm.root.connect_to_protocol_at_exposed_dir().unwrap()
    }

    fn manager(&self) -> fa::AccountManagerProxy {
        self.realm.root.connect_to_protocol_at_exposed_dir().unwrap()
    }

    /// U6: `camellia.accounts.UserState.<name>`'s `Open`: the directory, or
    /// the daemon's refusal.
    async fn user_state(&self, name: &str) -> Result<fio::DirectoryProxy, fa::AccountError> {
        let state = fuchsia_component::client::connect_to_named_protocol_at_dir_root::<
            fa::UserStateMarker,
        >(
            self.realm.root.get_exposed_dir(),
            &format!("camellia.accounts.UserState.{name}"),
        )
        .unwrap();
        let (dir, server) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
        state.open(server).await.unwrap().map(|()| dir)
    }

    async fn user_root(&self) -> Result<fio::DirectoryProxy, fuchsia_fs::node::OpenError> {
        fuchsia_fs::directory::open_directory(
            self.realm.root.get_exposed_dir(),
            "user_root",
            fio::PERM_READABLE | fio::PERM_WRITABLE,
        )
        .await
    }

    /// The `camellia-user-*` volumes in the container, by account id.
    async fn volumes(&self) -> Vec<String> {
        let dir = fuchsia_fs::directory::open_directory(
            self.fs.exposed_dir(),
            "volumes",
            fio::PERM_READABLE,
        )
        .await
        .unwrap();
        let mut ids: Vec<String> = fuchsia_fs::directory::readdir(&dir)
            .await
            .unwrap()
            .into_iter()
            .filter_map(|e| e.name.strip_prefix(PREFIX).map(str::to_string))
            .collect();
        ids.sort();
        ids
    }

    /// F3: the daemon has taken the button (its action set), polled: it
    /// does so as it starts, beside serving.
    async fn button_taken(&self) {
        for _ in 0..200 {
            if !self.button.actions.lock().unwrap().is_empty() {
                return;
            }
            fuchsia_async::Timer::new(std::time::Duration::from_millis(25)).await;
        }
        panic!("the daemon never set the power button's action");
    }

    /// F3: press the fake button.
    fn press(&self) {
        for c in self.button.connections.lock().unwrap().iter() {
            let _ = c.send_on_button_event(fpb::PowerButtonEvent::Press);
        }
    }

    async fn state(&self) -> fa::SessionState {
        self.session().watch_state().await.unwrap().state.unwrap()
    }

    async fn create_first(&self, name: &str, passphrase: &str) -> (String, String) {
        let (id, key) = self
            .greeter()
            .create_first_account(name, passphrase.as_bytes())
            .await
            .unwrap()
            .unwrap();
        (id, String::from_utf8(key).unwrap())
    }

    /// U7: an account added by the admin whose passphrase is `admin`, with
    /// the temporary passphrase [`TEMPORARY`]. Its id.
    async fn add(&self, name: &str, role: fa::Role, admin: &str) -> String {
        self.manager()
            .create(name, role, TEMPORARY.as_bytes(), admin.as_bytes())
            .await
            .unwrap()
            .unwrap()
    }

    /// U7: an added account's first login: the temporary passphrase is
    /// refused for a session, the account chooses `passphrase`, logs in.
    async fn first_login(&self, id: &str, passphrase: &str) {
        assert_eq!(self.login(id, TEMPORARY).await, Err(fa::AccountError::MustChangePassphrase));
        self.greeter()
            .set_first_passphrase(id, TEMPORARY.as_bytes(), passphrase.as_bytes())
            .await
            .unwrap()
            .unwrap();
        self.login(id, passphrase).await.unwrap();
    }

    async fn login(&self, id: &str, passphrase: &str) -> Result<(), fa::AccountError> {
        self.greeter().login(id, passphrase.as_bytes()).await.unwrap()
    }

    /// F7: `Session.Shutdown`.
    async fn shutdown(
        &self,
        action: fa::PowerAction,
        reason: fa::PowerReason,
        force: bool,
    ) -> Result<(), fa::AccountError> {
        self.session().shutdown(action, reason, force).await.unwrap()
    }

    /// F7: what the device was asked, as (action, reasons), since the last
    /// call.
    fn asked(&self) -> Vec<(fpower::ShutdownAction, Vec<fpower::ShutdownReason>)> {
        self.device
            .asked
            .lock()
            .unwrap()
            .drain(..)
            .map(|o| (o.action.unwrap(), o.reasons.unwrap()))
            .collect()
    }

    async fn logout(&self) {
        self.session().logout(false).await.unwrap().unwrap();
    }

    async fn put(&self, name: &str, text: &str) {
        let root = self.user_root().await.unwrap();
        let files = fuchsia_fs::directory::open_directory(
            &root,
            "files",
            fio::PERM_READABLE | fio::PERM_WRITABLE,
        )
        .await
        .unwrap();
        let file = fuchsia_fs::directory::open_file(
            &files,
            name,
            fio::Flags::FLAG_MAYBE_CREATE | fio::Flags::FILE_TRUNCATE | fio::PERM_WRITABLE,
        )
        .await
        .unwrap();
        fuchsia_fs::file::write(&file, text).await.unwrap();
        file.close().await.unwrap().unwrap();
    }

    async fn files(&self) -> Vec<String> {
        let root = self.user_root().await.unwrap();
        let files = fuchsia_fs::directory::open_directory(&root, "files", fio::PERM_READABLE)
            .await
            .unwrap();
        let mut names: Vec<String> = fuchsia_fs::directory::readdir(&files)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        names.sort();
        names
    }
}

#[fuchsia::test]
async fn first_account_login_files_and_logout() {
    let env = Env::new().await;
    assert_eq!(env.greeter().watch_accounts().await.unwrap(), vec![]);
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);

    // A weak passphrase is refused before anything is made.
    assert_eq!(
        env.greeter().create_first_account("Anna", b"short").await.unwrap(),
        Err(fa::AccountError::PassphraseTooShort)
    );
    assert_eq!(
        env.greeter().create_first_account("Anna", b"anna is my name").await.unwrap(),
        Err(fa::AccountError::PassphraseGuessable)
    );
    assert_eq!(env.volumes().await, Vec::<String>::new());

    let (id, key) = env.create_first("Anna", ANNA).await;
    assert_eq!(id.len(), 32);
    assert_eq!(key.split('-').count(), 8, "{key}");
    assert_eq!(env.volumes().await, vec![id.clone()]);
    let accounts = env.greeter().watch_accounts().await.unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].display_name.as_deref(), Some("Anna"));
    assert_eq!(accounts[0].role, Some(fa::Role::Admin));
    // Not a back door: only when there are no accounts.
    assert_eq!(
        env.greeter().create_first_account("Mallory", BOB.as_bytes()).await.unwrap(),
        Err(fa::AccountError::BadState)
    );

    // Nothing is reachable before login.
    assert!(env.user_root().await.is_err());

    // A wrong passphrase is told apart from a broken volume, and counted.
    assert_eq!(
        env.login(&id, "wrong horse battery staple").await,
        Err(fa::AccountError::WrongCredential)
    );
    assert_eq!(env.greeter().get_attempts(&id).await.unwrap().unwrap().0, 1);
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);

    env.login(&id, ANNA).await.unwrap();
    assert_eq!(env.greeter().get_attempts(&id).await.unwrap().unwrap().0, 0);
    let status = env.session().watch_state().await.unwrap();
    assert_eq!(status.state, Some(fa::SessionState::Active));
    assert_eq!(status.account.unwrap().id.as_deref(), Some(id.as_str()));
    assert_eq!(env.login(&id, ANNA).await, Err(fa::AccountError::BadState));

    // The layout is there, and a file written now survives logout.
    let root = env.user_root().await.unwrap();
    let mut top: Vec<String> =
        fuchsia_fs::directory::readdir(&root).await.unwrap().into_iter().map(|e| e.name).collect();
    top.sort();
    assert_eq!(top, ["apps", "files", "state"]);
    env.put("hello.txt", "from Anna").await;

    // Lock keeps the session; unlock needs the passphrase.
    env.session().lock().await.unwrap().unwrap();
    assert_eq!(env.state().await, fa::SessionState::Locked);
    assert_eq!(
        env.manager().set_display_name("Anne").await.unwrap(),
        Err(fa::AccountError::BadState)
    );
    assert_eq!(
        env.greeter().unlock(b"not the passphrase").await.unwrap(),
        Err(fa::AccountError::WrongCredential)
    );
    env.greeter().unlock(ANNA.as_bytes()).await.unwrap().unwrap();
    assert_eq!(env.state().await, fa::SessionState::Active);

    env.logout().await;
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    // The connection made while logged in died with the volume.
    assert!(fuchsia_fs::directory::readdir(&root).await.is_err());
    assert!(env.user_root().await.is_err());

    env.login(&id, ANNA).await.unwrap();
    assert_eq!(env.files().await, ["hello.txt"]);
    env.logout().await;
}

#[fuchsia::test]
async fn two_accounts_each_see_only_their_own_files() {
    let env = Env::new().await;
    let (anna, _) = env.create_first("Anna", ANNA).await;
    env.login(&anna, ANNA).await.unwrap();
    // Re-confirmation: the admin's passphrase, not just a running session.
    assert_eq!(
        env.manager()
            .create("Bob", fa::Role::Standard, BOB.as_bytes(), b"not anna's passphrase")
            .await
            .unwrap(),
        Err(fa::AccountError::WrongCredential)
    );
    let bob = env.add("Bob", fa::Role::Standard, ANNA).await;
    env.put("anna.txt", "Anna's").await;
    env.logout().await;

    env.first_login(&bob, BOB).await;
    assert_eq!(env.files().await, Vec::<String>::new(), "Bob sees none of Anna's files");
    env.put("bob.txt", "Bob's").await;
    // A standard account manages nothing but itself.
    assert_eq!(
        env.manager()
            .create("Eve", fa::Role::Standard, b"quiet rivers run deep", BOB.as_bytes())
            .await
            .unwrap(),
        Err(fa::AccountError::NotPermitted)
    );
    assert_eq!(
        env.manager().remove(&anna, BOB.as_bytes()).await.unwrap(),
        Err(fa::AccountError::NotPermitted)
    );
    // Anna's passphrase does not open Bob's session's lock.
    env.session().lock().await.unwrap().unwrap();
    assert_eq!(
        env.greeter().unlock(ANNA.as_bytes()).await.unwrap(),
        Err(fa::AccountError::WrongCredential)
    );
    env.logout().await;

    env.login(&anna, ANNA).await.unwrap();
    assert_eq!(env.files().await, ["anna.txt"]);
    env.logout().await;
    // Bob's passphrase does not open Anna's account.
    assert_eq!(env.login(&anna, BOB).await, Err(fa::AccountError::WrongCredential));
}

#[fuchsia::test]
async fn passphrase_change_and_recovery() {
    let env = Env::new().await;
    let (id, key) = env.create_first("Anna", ANNA).await;
    env.login(&id, ANNA).await.unwrap();
    env.put("kept.txt", "still here").await;
    let second = "a second passphrase entirely";
    assert_eq!(
        env.manager().change_passphrase(ANNA.as_bytes(), b"too short").await.unwrap(),
        Err(fa::AccountError::PassphraseTooShort)
    );
    env.manager().change_passphrase(ANNA.as_bytes(), second.as_bytes()).await.unwrap().unwrap();
    env.logout().await;
    assert_eq!(env.login(&id, ANNA).await, Err(fa::AccountError::WrongCredential));
    env.login(&id, second).await.unwrap();
    assert_eq!(env.files().await, ["kept.txt"], "re-wrapping the key did not touch the volume");
    env.logout().await;

    // Forgotten: the recovery key, typed sloppily, sets a new passphrase and
    // is replaced.
    let third = "the third and final passphrase";
    let typed = key.to_lowercase().replace('-', " ");
    let new_key =
        env.greeter().recover(&id, typed.as_bytes(), third.as_bytes()).await.unwrap().unwrap();
    let new_key = String::from_utf8(new_key).unwrap();
    assert_ne!(new_key, key);
    // U5: recovery does not log in; the new passphrase does.
    assert_eq!(env.state().await, fa::SessionState::LoggedOut, "recovery does not log in");
    assert_eq!(env.login(&id, second).await, Err(fa::AccountError::WrongCredential));
    env.login(&id, third).await.unwrap();
    assert_eq!(env.files().await, ["kept.txt"]);
    env.logout().await;
    assert_eq!(
        env.greeter().recover(&id, key.as_bytes(), b"yet another passphrase").await.unwrap(),
        Err(fa::AccountError::WrongCredential),
        "the used recovery key is gone"
    );
    env.login(&id, third).await.unwrap();
    let regenerated =
        env.manager().regenerate_recovery_key(third.as_bytes()).await.unwrap().unwrap();
    env.logout().await;
    assert_eq!(
        env.greeter().recover(&id, new_key.as_bytes(), b"yet another passphrase").await.unwrap(),
        Err(fa::AccountError::WrongCredential)
    );
    env.greeter().recover(&id, &regenerated, b"yet another passphrase").await.unwrap().unwrap();
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
}

#[fuchsia::test]
async fn removal_shreds_and_the_sweep_clears_orphans() {
    // An orphan, as a crash between creating a volume and saving its record
    // would leave it.
    let fs = fxfs().await;
    let orphan = "00000000000000000000000000000000";
    drop(
        fs.create_volume(
            &format!("{PREFIX}{orphan}"),
            CreateOptions::default(),
            MountOptions::default(),
        )
        .await
        .unwrap(),
    );
    let env = Env::with_fs(fs).await;
    assert_eq!(env.greeter().watch_accounts().await.unwrap(), vec![], "the daemon has started");
    assert_eq!(env.volumes().await, Vec::<String>::new(), "the orphan is swept");

    let (anna, _) = env.create_first("Anna", ANNA).await;
    env.login(&anna, ANNA).await.unwrap();
    let bob = env.add("Bob", fa::Role::Standard, ANNA).await;
    let mut both = vec![anna.clone(), bob.clone()];
    both.sort();
    assert_eq!(env.volumes().await, both);

    // Not yourself, not the last admin.
    assert_eq!(
        env.manager().remove(&anna, ANNA.as_bytes()).await.unwrap(),
        Err(fa::AccountError::BadState)
    );
    assert_eq!(
        env.manager().set_role(&anna, fa::Role::Standard, ANNA.as_bytes()).await.unwrap(),
        Err(fa::AccountError::NotPermitted)
    );
    env.manager().remove(&bob, ANNA.as_bytes()).await.unwrap().unwrap();
    assert_eq!(env.volumes().await, vec![anna.clone()]);
    let accounts = env.greeter().watch_accounts().await.unwrap();
    assert_eq!(accounts.iter().map(|a| a.id.clone().unwrap()).collect::<Vec<_>>(), vec![anna]);
    assert_eq!(env.login(&bob, BOB).await, Err(fa::AccountError::BadState));
    env.logout().await;
    assert_eq!(env.login(&bob, BOB).await, Err(fa::AccountError::NoSuchAccount));
}

#[fuchsia::test]
async fn repeated_failures_are_throttled() {
    let env = Env::new().await;
    let (id, _) = env.create_first("Anna", ANNA).await;
    for n in 1..=6 {
        assert_eq!(
            env.login(&id, "wrong horse battery staple").await,
            Err(fa::AccountError::WrongCredential),
            "{n}"
        );
    }
    // The sixth failure starts a 30 s wait; even the right passphrase waits.
    assert_eq!(env.login(&id, ANNA).await, Err(fa::AccountError::Throttled));
    let (failures, retry_after) = env.greeter().get_attempts(&id).await.unwrap().unwrap();
    assert_eq!(failures, 6);
    assert!(retry_after > 20_000_000_000 && retry_after <= 30_000_000_000, "{retry_after}");
}

#[fuchsia::test]
async fn watchers_hear_changes() {
    let env = Env::new().await;
    let greeter = env.greeter();
    assert_eq!(greeter.watch_accounts().await.unwrap(), vec![]);
    let session = env.session();
    assert_eq!(session.watch_state().await.unwrap().state, Some(fa::SessionState::LoggedOut));
    let accounts = greeter.watch_accounts();
    let state = session.watch_state();
    let (id, _) = env.create_first("Anna", ANNA).await;
    assert_eq!(accounts.await.unwrap().len(), 1);
    env.login(&id, ANNA).await.unwrap();
    assert_eq!(state.await.unwrap().state, Some(fa::SessionState::Active));
    let renamed = greeter.watch_accounts();
    env.manager().set_display_name("Anne").await.unwrap().unwrap();
    assert_eq!(renamed.await.unwrap()[0].display_name.as_deref(), Some("Anne"));
    env.logout().await;
}

#[fuchsia::test]
async fn a_failed_volume_is_not_a_wrong_passphrase_and_replaces_nothing() {
    let env = Env::new().await;
    let (id, key) = env.create_first("Anna", ANNA).await;
    // The volume goes behind the daemon's back.
    fuchsia_component::client::connect_to_protocol_at_dir_root::<VolumesMarker>(
        env.fs.exposed_dir(),
    )
    .unwrap()
    .remove(&format!("{PREFIX}{id}"))
    .await
    .unwrap()
    .unwrap();

    // The passphrase is right, so the answer is the volume's, not a guess.
    assert_eq!(env.login(&id, ANNA).await, Err(fa::AccountError::VolumeFailed));
    assert_eq!(env.login(&id, BOB).await, Err(fa::AccountError::WrongCredential));
    assert_eq!(
        env.greeter().get_attempts(&id).await.unwrap().unwrap().0,
        1,
        "only the wrong one counts"
    );

    // Recovery that cannot mount replaces neither the passphrase nor the key.
    assert_eq!(
        env.greeter().recover(&id, key.as_bytes(), b"a brand new passphrase").await.unwrap(),
        Err(fa::AccountError::VolumeFailed)
    );
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert_eq!(
        env.login(&id, ANNA).await,
        Err(fa::AccountError::VolumeFailed),
        "the old passphrase still opens the slot"
    );
    assert_eq!(
        env.greeter().recover(&id, key.as_bytes(), b"a brand new passphrase").await.unwrap(),
        Err(fa::AccountError::VolumeFailed),
        "the old recovery key still opens its slot"
    );
}

#[fuchsia::test]
async fn an_app_that_declines_to_close_stops_the_logout_unless_forced() {
    let env = Env::new().await;
    let (id, _) = env.create_first("Anna", ANNA).await;
    env.login(&id, ANNA).await.unwrap();
    env.put("draft.txt", "unsaved").await;

    *env.declined.lock().unwrap() = vec!["org.x.Editor".into()];
    assert_eq!(env.session().logout(false).await.unwrap(), Err(fa::AccountError::AppsStillOpen));
    assert_eq!(env.state().await, fa::SessionState::Active, "nothing else happened");
    assert_eq!(env.files().await, ["draft.txt"], "the volume is still open");

    env.session().logout(true).await.unwrap().unwrap();
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert!(env.user_root().await.is_err());

    env.declined.lock().unwrap().clear();
    env.login(&id, ANNA).await.unwrap();
    env.logout().await;
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
}

/// F7: a restart or power-off ends the session as a logout does -- the
/// volume locked -- and only then asks the device, once, with the reason.
#[fuchsia::test]
async fn shutdown_ends_the_session_then_asks_the_device() {
    use fa::PowerAction::{PowerOff, Restart};
    use fa::PowerReason::{SystemUpdate, UserRequest};
    use fpower::ShutdownAction::{Poweroff, Reboot};
    let env = Env::new().await;
    let (id, _) = env.create_first("Anna", ANNA).await;

    env.login(&id, ANNA).await.unwrap();
    env.put("notes.txt", "kept").await;
    env.shutdown(Restart, UserRequest, false).await.unwrap();
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert!(env.user_root().await.is_err(), "the volume is locked");
    assert_eq!(env.asked(), [(Reboot, vec![fpower::ShutdownReason::UserRequest])]);

    env.login(&id, ANNA).await.unwrap();
    assert_eq!(env.files().await, ["notes.txt"], "the logout lost nothing");
    env.shutdown(PowerOff, UserRequest, false).await.unwrap();
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert_eq!(env.asked(), [(Poweroff, vec![fpower::ShutdownReason::UserRequest])]);

    env.login(&id, ANNA).await.unwrap();
    env.shutdown(Restart, SystemUpdate, false).await.unwrap();
    assert_eq!(env.asked(), [(Reboot, vec![fpower::ShutdownReason::SystemUpdate])]);

    // Nobody logged in (the greeter's buttons): straight to the device.
    env.shutdown(PowerOff, UserRequest, false).await.unwrap();
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert_eq!(env.asked(), [(Poweroff, vec![fpower::ShutdownReason::UserRequest])]);
}

/// F7: an app with unsaved work stops a restart as it stops a logout; the
/// lock screen never powers off; an update never powers off; a device that
/// refuses leaves the session ended.
#[fuchsia::test]
async fn shutdown_is_refused_where_it_must_be() {
    use fa::PowerAction::{PowerOff, Restart};
    use fa::PowerReason::{SystemUpdate, UserRequest};
    let env = Env::new().await;
    let (id, _) = env.create_first("Anna", ANNA).await;
    env.login(&id, ANNA).await.unwrap();

    *env.declined.lock().unwrap() = vec!["org.x.Editor".into()];
    assert_eq!(
        env.shutdown(Restart, UserRequest, false).await,
        Err(fa::AccountError::AppsStillOpen)
    );
    assert_eq!(env.state().await, fa::SessionState::Active, "nothing else happened");
    assert!(env.asked().is_empty());
    env.shutdown(Restart, UserRequest, true).await.unwrap();
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert_eq!(env.asked().len(), 1, "forced: the device is asked");
    env.declined.lock().unwrap().clear();

    env.login(&id, ANNA).await.unwrap();
    env.session().lock().await.unwrap().unwrap();
    assert_eq!(env.shutdown(PowerOff, UserRequest, true).await, Err(fa::AccountError::BadState));
    assert_eq!(env.state().await, fa::SessionState::Locked, "still locked");
    assert!(env.asked().is_empty());
    env.greeter().unlock(ANNA.as_bytes()).await.unwrap().unwrap();

    assert_eq!(env.shutdown(PowerOff, SystemUpdate, false).await, Err(fa::AccountError::Internal));
    assert_eq!(env.state().await, fa::SessionState::Active, "refused before the logout");
    assert!(env.asked().is_empty());

    env.device.refuses.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(env.shutdown(Restart, UserRequest, false).await, Err(fa::AccountError::Internal));
    assert_eq!(env.state().await, fa::SessionState::LoggedOut, "the session had already ended");
    assert_eq!(env.asked().len(), 1);
}

/// U6: each system component reaches its own directory on the logged-in
/// account's volume, only while one is logged in, and the directory is the
/// account's `state/system/<name>/` -- not another component's, not another
/// account's.
#[fuchsia::test]
async fn user_state_is_per_component_per_account_and_only_while_logged_in() {
    let env = Env::new().await;
    let observer: fa::SessionObserverProxy =
        env.realm.root.connect_to_protocol_at_exposed_dir().unwrap();
    assert_eq!(observer.watch_state().await.unwrap().state, Some(fa::SessionState::LoggedOut));
    assert_eq!(env.user_state("settings").await.err(), Some(fa::AccountError::BadState));

    let (anna, _) = env.create_first("Anna", ANNA).await;
    env.login(&anna, ANNA).await.unwrap();
    let status = observer.watch_state().await.unwrap();
    assert_eq!(status.state, Some(fa::SessionState::Active));
    assert_eq!(status.account.and_then(|a| a.id), Some(anna.clone()));

    // The settings service's directory: write a file through it ...
    let settings = env.user_state("settings").await.unwrap();
    let file = fuchsia_fs::directory::open_file(
        &settings,
        "config.ron",
        fio::Flags::FLAG_MAYBE_CREATE | fio::PERM_WRITABLE,
    )
    .await
    .unwrap();
    fuchsia_fs::file::write(&file, "(layout: (inner_gap: 3))").await.unwrap();
    file.close().await.unwrap().unwrap();
    // ... and it is the account's state/system/settings/config.ron ...
    let root = env.user_root().await.unwrap();
    let on_volume =
        fuchsia_fs::directory::read_file_to_string(&root, "state/system/settings/config.ron")
            .await
            .unwrap();
    assert_eq!(on_volume, "(layout: (inner_gap: 3))");
    // ... which the window manager's directory does not show.
    let wm = env.user_state("wm").await.unwrap();
    let names: Vec<String> =
        fuchsia_fs::directory::readdir(&wm).await.unwrap().into_iter().map(|e| e.name).collect();
    assert!(!names.contains(&"config.ron".to_string()), "{names:?}");

    // Logout closes what was open and refuses a new open.
    env.logout().await;
    assert!(
        fuchsia_fs::directory::readdir(&settings).await.is_err(),
        "the volume's shutdown closes it"
    );
    assert_eq!(env.user_state("settings").await.err(), Some(fa::AccountError::BadState));
}

/// U7: an account an admin adds is the person's from its first login: the
/// admin's temporary passphrase opens no session, the person chooses their
/// own (not the same one), only then is a recovery key made -- returned to
/// them, never to the admin -- and the temporary one stops working.
#[fuchsia::test]
async fn an_added_account_chooses_its_own_passphrase_at_first_login() {
    let env = Env::new().await;
    let (anna, _) = env.create_first("Anna", ANNA).await;
    env.login(&anna, ANNA).await.unwrap();
    let manager = env.manager();
    let listed = manager.watch_accounts().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].must_change_passphrase, Some(false), "the first account chose its own");

    let bob = env.add("Bob", fa::Role::Standard, ANNA).await;
    let listed = manager.watch_accounts().await.unwrap();
    let entry = listed.iter().find(|a| a.id.as_deref() == Some(bob.as_str())).unwrap();
    assert_eq!(entry.must_change_passphrase, Some(true));
    // Only an added account waits for this.
    assert_eq!(
        env.greeter().set_first_passphrase(&anna, ANNA.as_bytes(), BOB.as_bytes()).await.unwrap(),
        Err(fa::AccountError::BadState),
        "not while someone is logged in"
    );
    env.logout().await;
    assert_eq!(
        env.greeter().set_first_passphrase(&anna, ANNA.as_bytes(), BOB.as_bytes()).await.unwrap(),
        Err(fa::AccountError::BadState),
        "not for an account that chose its own"
    );

    // The temporary passphrase is right but opens nothing; a wrong one is wrong.
    assert_eq!(env.login(&bob, TEMPORARY).await, Err(fa::AccountError::MustChangePassphrase));
    assert_eq!(env.state().await, fa::SessionState::LoggedOut);
    assert_eq!(
        env.login(&bob, "a wrong passphrase for bob").await,
        Err(fa::AccountError::WrongCredential)
    );
    // The same passphrase again is refused: what the admin typed must go.
    assert_eq!(
        env.greeter()
            .set_first_passphrase(&bob, TEMPORARY.as_bytes(), TEMPORARY.as_bytes())
            .await
            .unwrap(),
        Err(fa::AccountError::PassphraseInvalid)
    );
    let key = env
        .greeter()
        .set_first_passphrase(&bob, TEMPORARY.as_bytes(), BOB.as_bytes())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(String::from_utf8(key).unwrap().split('-').count(), 8);
    assert_eq!(env.state().await, fa::SessionState::LoggedOut, "it does not log in");
    // Once only, and the temporary passphrase is gone.
    assert_eq!(
        env.greeter()
            .set_first_passphrase(&bob, BOB.as_bytes(), "yet another passphrase here".as_bytes())
            .await
            .unwrap(),
        Err(fa::AccountError::BadState)
    );
    assert_eq!(env.login(&bob, TEMPORARY).await, Err(fa::AccountError::WrongCredential));
    env.login(&bob, BOB).await.unwrap();
    let listed = env.manager().watch_accounts().await.unwrap();
    let entry = listed.iter().find(|a| a.id.as_deref() == Some(bob.as_str())).unwrap();
    assert_eq!(entry.must_change_passphrase, Some(false));
}

/// U8: logout leaves no connection into the volume. Whatever was held -- the
/// user root, a component's `UserState` directory, a file open in it -- is
/// closed by the volume's shutdown; and nothing keeps the volume bound, so
/// the same account's next login mounts it again and finds its data.
#[fuchsia::test]
async fn logout_closes_every_connection_into_the_volume() {
    let env = Env::new().await;
    let (anna, _) = env.create_first("Anna", ANNA).await;
    env.login(&anna, ANNA).await.unwrap();

    let root = env.user_root().await.unwrap();
    let settings = env.user_state("settings").await.unwrap();
    let wm = env.user_state("wm").await.unwrap();
    let held = fuchsia_fs::directory::open_file(
        &settings,
        "held.txt",
        fio::Flags::FLAG_MAYBE_CREATE | fio::PERM_READABLE | fio::PERM_WRITABLE,
    )
    .await
    .unwrap();
    fuchsia_fs::file::write(&held, "kept").await.unwrap();
    held.sync().await.unwrap().unwrap();
    // Everything works while logged in.
    assert!(fuchsia_fs::directory::readdir(&root).await.is_ok());
    assert!(fuchsia_fs::directory::readdir(&wm).await.is_ok());

    // The file is still open, mid-use, when the session ends.
    env.logout().await;
    assert!(fuchsia_fs::directory::readdir(&root).await.is_err(), "the user root is closed");
    assert!(
        fuchsia_fs::directory::readdir(&settings).await.is_err(),
        "settings' directory is closed"
    );
    assert!(fuchsia_fs::directory::readdir(&wm).await.is_err(), "the WM's directory is closed");
    assert!(fuchsia_fs::file::read(&held).await.is_err(), "the open file is closed");
    assert!(env.user_root().await.is_err(), "and nothing new opens");

    // Not left bound: the volume mounts again, and the file is there with
    // its contents. Reading them is the first use of the file's key on the
    // new mount, unwrapped through the new `fxfs-crypt` child (DEBT9).
    env.login(&anna, ANNA).await.unwrap();
    let root = env.user_root().await.unwrap();
    let settings_dir =
        fuchsia_fs::directory::open_directory(&root, "state/system/settings", fio::PERM_READABLE)
            .await
            .unwrap();
    let names: Vec<String> = fuchsia_fs::directory::readdir(&settings_dir)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert!(names.contains(&"held.txt".to_string()), "{names:?}");
    let held = fuchsia_fs::directory::open_file(&settings_dir, "held.txt", fio::PERM_READABLE)
        .await
        .unwrap();
    assert_eq!(fuchsia_fs::file::read(&held).await.unwrap(), b"kept");
    env.logout().await;
}

/// F3: the daemon takes the power button (its action IGNORE, so a press
/// asks instead of powering off) and publishes every press on
/// `Session.WatchPowerButton` with the session's state then -- which says
/// who answers it: the greeter logged out, the panel active, nobody locked.
#[fuchsia::test]
async fn the_power_button_asks_and_says_who_answers() {
    let env = Env::new().await;
    let session = env.session();
    assert_eq!(
        session.watch_power_button().await.unwrap(),
        (0, fa::SessionState::LoggedOut),
        "at once on the first call: no presses yet"
    );
    env.button_taken().await;
    assert_eq!(*env.button.actions.lock().unwrap(), [fpb::Action::Ignore]);

    env.press();
    assert_eq!(session.watch_power_button().await.unwrap(), (1, fa::SessionState::LoggedOut));

    let (id, _) = env.create_first("Anna", ANNA).await;
    env.login(&id, ANNA).await.unwrap();
    env.press();
    assert_eq!(session.watch_power_button().await.unwrap(), (2, fa::SessionState::Active));

    session.lock().await.unwrap().unwrap();
    env.press();
    assert_eq!(session.watch_power_button().await.unwrap(), (3, fa::SessionState::Locked));
    assert!(env.asked().is_empty(), "a press never powers off by itself");
}

/// F3b: the window manager's power key (`PowerKey.Pressed`) is one more
/// press of the power button: counted with the platform's own and
/// published with the session's state, which says who answers.
#[fuchsia::test]
async fn the_power_key_is_a_power_button_press() {
    let env = Env::new().await;
    let session = env.session();
    assert_eq!(session.watch_power_button().await.unwrap(), (0, fa::SessionState::LoggedOut));
    env.button_taken().await;

    env.power_key().pressed().await.unwrap();
    assert_eq!(session.watch_power_button().await.unwrap(), (1, fa::SessionState::LoggedOut));

    env.press();
    assert_eq!(
        session.watch_power_button().await.unwrap(),
        (2, fa::SessionState::LoggedOut),
        "one counter for the platform's button and the key"
    );

    let (id, _) = env.create_first("Anna", ANNA).await;
    env.login(&id, ANNA).await.unwrap();
    env.power_key().pressed().await.unwrap();
    assert_eq!(session.watch_power_button().await.unwrap(), (3, fa::SessionState::Active));

    session.lock().await.unwrap().unwrap();
    env.power_key().pressed().await.unwrap();
    assert_eq!(session.watch_power_button().await.unwrap(), (4, fa::SessionState::Locked));
    assert!(env.asked().is_empty(), "a press never powers off by itself");
}
