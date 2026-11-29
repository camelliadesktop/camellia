// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! Per-account Fxfs volumes: create, mount, lock, remove, sweep. The U0
//! probe's child-crypt path (u0_encrypted_volumes_spike.md §2.4, §7.2): each
//! mounted volume's keys live in its own `fxfs-crypt` child, never in this
//! process, and destroying the child is what drops them.

use crate::keys::FxfsKeys;
use anyhow::{Context, Error, anyhow};
use fidl::endpoints::{ClientEnd, DiscoverableProtocolMarker, create_endpoints, create_proxy};
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_fs::AdminMarker;
use fidl_fuchsia_fs_startup::{CreateOptions, MountOptions, VolumeMarker, VolumesMarker};
use fidl_fuchsia_fxfs::{CryptManagementMarker, CryptMarker, KeyPurpose};
use fidl_fuchsia_io as fio;
use fuchsia_component::client::{
    connect_to_protocol, connect_to_protocol_at_dir_root, connect_to_protocol_at_dir_svc,
    connect_to_protocol_at_path,
};

/// Every account volume's name starts with this; nothing else is ever
/// created, mounted or removed, so `blob`, `data` and `unencrypted` are out
/// of reach.
pub const PREFIX: &str = "camellia-user-";
const VOLUMES_DIR: &str = "/volumes";
const CRYPT_COLLECTION: &str = "crypt";
const CRYPT_URL: &str = "#meta/fxfs-crypt.cm";

/// Wrapping-key ids, one per purpose; Fxfs records them with each object,
/// so they never change.
const DATA_KEY_ID: u128 = 1;
const METADATA_KEY_ID: u128 = 2;

/// The top-level layout of a user volume (u0 §5).
const LAYOUT: &[&str] = &["files", "apps", "state"];

/// U6: one directory per system component that keeps state for the user,
/// served to it alone as `camellia.accounts.UserState.<name>`
/// (`main.rs::serve_user_state`, routed in `camellia_session.cml`). Made at
/// every login, before the session is announced.
pub const SYSTEM_STATE: &[&str] = &["settings", "wm", "fonts", "clock", "store"];

/// U6: a consumer's directory on the volume.
pub fn system_state_dir(name: &str) -> String {
    format!("state/system/{name}")
}

pub fn volume_name(account_id: &str) -> String {
    format!("{PREFIX}{account_id}")
}

/// An `fxfs-crypt` child holding one volume's keys.
struct Crypt {
    realm: fcomponent::RealmProxy,
    name: String,
    exposed: fio::DirectoryProxy,
}

impl Crypt {
    async fn start(account_id: &str, keys: &FxfsKeys) -> Result<Self, Error> {
        let realm = connect_to_protocol::<fcomponent::RealmMarker>()?;
        let name = format!("crypt-{account_id}");
        let child_ref =
            fdecl::ChildRef { name: name.clone(), collection: Some(CRYPT_COLLECTION.into()) };
        // A child left by a crash would make CreateChild fail forever.
        let _ = realm.destroy_child(&child_ref).await;
        realm
            .create_child(
                &fdecl::CollectionRef { name: CRYPT_COLLECTION.into() },
                &fdecl::Child {
                    name: Some(name.clone()),
                    url: Some(CRYPT_URL.into()),
                    startup: Some(fdecl::StartupMode::Lazy),
                    ..Default::default()
                },
                fcomponent::CreateChildArgs::default(),
            )
            .await
            .context("CreateChild transport")?
            .map_err(|e| anyhow!("CreateChild({name}): {e:?}"))?;
        let crypt = async {
            let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
            realm
                .open_exposed_dir(&child_ref, server)
                .await
                .context("OpenExposedDir transport")?
                .map_err(|e| anyhow!("OpenExposedDir({name}): {e:?}"))?;
            let management = connect_to_protocol_at_dir_root::<CryptManagementMarker>(&exposed)?;
            for (id, key) in [(DATA_KEY_ID, &keys.data), (METADATA_KEY_ID, &keys.metadata)] {
                management
                    .add_wrapping_key(&id.to_le_bytes(), key.as_ref())
                    .await?
                    .map_err(zx::Status::err_from_raw)
                    .context("AddWrappingKey")?;
            }
            for (purpose, id) in
                [(KeyPurpose::Data, DATA_KEY_ID), (KeyPurpose::Metadata, METADATA_KEY_ID)]
            {
                management
                    .set_active_key(purpose, &id.to_le_bytes())
                    .await?
                    .map_err(zx::Status::err_from_raw)
                    .with_context(|| format!("SetActiveKey({purpose:?})"))?;
            }
            Ok::<_, Error>(exposed)
        }
        .await;
        match crypt {
            Ok(exposed) => Ok(Crypt { realm, name, exposed }),
            Err(e) => {
                let _ = realm.destroy_child(&child_ref).await;
                Err(e)
            }
        }
    }

    fn client(&self) -> Result<ClientEnd<CryptMarker>, Error> {
        let (client, server) = create_endpoints::<CryptMarker>();
        self.exposed
            .open(
                CryptMarker::PROTOCOL_NAME,
                fio::Flags::PROTOCOL_SERVICE,
                &fio::Options::default(),
                server.into_channel(),
            )
            .context("opening fuchsia.fxfs.Crypt in the crypt child")?;
        Ok(client)
    }

    /// Destroys the child, and its keys with it. Only after the volume it
    /// serves has shut down: Fxfs may unwrap keys while flushing.
    async fn stop(self) {
        let Crypt { realm, name, exposed } = self;
        drop(exposed);
        let child_ref =
            fdecl::ChildRef { name: name.clone(), collection: Some(CRYPT_COLLECTION.into()) };
        match realm.destroy_child(&child_ref).await {
            Ok(Ok(())) => {}
            other => log::error!("U2: destroying {name}: {other:?}"),
        }
    }
}

/// A mounted volume and the crypt that must outlive the mount.
pub struct Mounted {
    exposed: fio::DirectoryProxy,
    root: fio::DirectoryProxy,
    crypt: Crypt,
}

async fn shutdown_exposed(exposed: &fio::DirectoryProxy, crypt_name: &str) -> bool {
    let shutdown = async {
        connect_to_protocol_at_dir_svc::<AdminMarker>(exposed)?
            .shutdown()
            .await
            .context("Admin.Shutdown")
    };
    match shutdown.await {
        Ok(()) => true,
        Err(e) => {
            log::error!("U2: shutting down {crypt_name}: {e:#}");
            false
        }
    }
}

impl Mounted {
    pub fn root(&self) -> &fio::DirectoryProxy {
        &self.root
    }

    /// Shuts the volume down -- every connection into it closes -- and
    /// stops its crypt child. U8: whether the shutdown succeeded (a volume
    /// that did not may still be bound in Fxfs).
    pub async fn lock(self) -> bool {
        let Mounted { exposed, root, crypt } = self;
        drop(root);
        let ok = shutdown_exposed(&exposed, &crypt.name).await;
        crypt.stop().await;
        ok
    }
}

/// Why a mount failed: the volume, not the credential (that was checked
/// before), or the plumbing.
#[derive(Debug)]
pub struct MountFailed(pub Error);

async fn open_root(exposed: &fio::DirectoryProxy) -> Result<fio::DirectoryProxy, Error> {
    fuchsia_fs::directory::open_directory(exposed, "root", fio::PERM_READABLE | fio::PERM_WRITABLE)
        .await
        .context("opening the volume's root")
}

/// Creates the account's volume with the top-level layout, and locks it.
pub async fn create(account_id: &str, keys: &FxfsKeys) -> Result<(), Error> {
    let name = volume_name(account_id);
    let crypt = Crypt::start(account_id, keys).await?;
    let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
    let created = async {
        connect_to_protocol::<VolumesMarker>()?
            .create(
                &name,
                server,
                CreateOptions::default(),
                MountOptions { crypt: Some(crypt.client()?), ..Default::default() },
            )
            .await
            .context("Volumes.Create transport")?
            .map_err(zx::Status::err_from_raw)
            .with_context(|| format!("Volumes.Create({name})"))
    }
    .await;
    if let Err(e) = created {
        crypt.stop().await;
        return Err(e);
    }
    let populated = async {
        let root = open_root(&exposed).await?;
        for dir in LAYOUT {
            fuchsia_fs::directory::create_directory(
                &root,
                dir,
                fio::PERM_READABLE | fio::PERM_WRITABLE,
            )
            .await
            .with_context(|| format!("making {dir}/"))?;
        }
        Ok::<_, Error>(root)
    }
    .await;
    match populated {
        Ok(root) => {
            let _ = Mounted { exposed, root, crypt }.lock().await;
            Ok(())
        }
        Err(e) => {
            let _ = shutdown_exposed(&exposed, &crypt.name).await;
            crypt.stop().await;
            let _ = remove(account_id).await;
            Err(e)
        }
    }
}

/// Mounts the account's volume with its keys.
pub async fn mount(account_id: &str, keys: &FxfsKeys) -> Result<Mounted, MountFailed> {
    let name = volume_name(account_id);
    let crypt = Crypt::start(account_id, keys).await.map_err(MountFailed)?;
    let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
    let mounted = async {
        connect_to_protocol_at_path::<VolumeMarker>(&format!("{VOLUMES_DIR}/{name}"))?
            .mount(server, MountOptions { crypt: Some(crypt.client()?), ..Default::default() })
            .await
            .context("Volume.Mount transport")?
            .map_err(zx::Status::err_from_raw)
            .with_context(|| format!("Volume.Mount({name})"))
    }
    .await;
    if let Err(e) = mounted {
        crypt.stop().await;
        return Err(MountFailed(e));
    }
    let prepared = async {
        let root = open_root(&exposed).await?;
        for name in SYSTEM_STATE {
            let dir = system_state_dir(name);
            fuchsia_fs::directory::create_directory_recursive(
                &root,
                &dir,
                fio::PERM_READABLE | fio::PERM_WRITABLE,
            )
            .await
            .with_context(|| format!("making {dir}/"))?;
        }
        Ok::<_, Error>(root)
    }
    .await;
    match prepared {
        Ok(root) => Ok(Mounted { exposed, root, crypt }),
        Err(e) => {
            let _ = shutdown_exposed(&exposed, &crypt.name).await;
            crypt.stop().await;
            Err(MountFailed(e))
        }
    }
}

pub async fn remove(account_id: &str) -> Result<(), Error> {
    let name = volume_name(account_id);
    connect_to_protocol::<VolumesMarker>()?
        .remove(&name)
        .await
        .context("Volumes.Remove transport")?
        .map_err(zx::Status::err_from_raw)
        .with_context(|| format!("Volumes.Remove({name})"))
}

/// The account ids of every `camellia-user-*` volume in the container.
pub async fn list() -> Result<Vec<String>, Error> {
    let dir = fuchsia_fs::directory::open_in_namespace(VOLUMES_DIR, fio::PERM_READABLE)
        .context("/volumes is not routed to camellia_accounts")?;
    Ok(fuchsia_fs::directory::readdir(&dir)
        .await?
        .into_iter()
        .filter_map(|e| e.name.strip_prefix(PREFIX).map(str::to_string))
        .collect())
}

/// R2: `SYSTEM_STATE` is one of four lists that must agree -- the names this
/// daemon declares and exposes, the session's offers, and each consumer's
/// `use`. Drift is silent at run time (the consumer logs that its state will
/// not persist), so it is checked here, against the manifests themselves.
#[cfg(test)]
mod routing {
    //! P7c: read with `camellia_cml` (parsed manifests), not matched as
    //! strings.

    use super::SYSTEM_STATE;
    use camellia_cml::Manifest;

    fn manifest(text: &str) -> Manifest {
        Manifest::parse(text)
    }

    fn accounts() -> Manifest {
        manifest(include_str!("../meta/camellia_accounts.cml"))
    }
    fn session() -> Manifest {
        manifest(include_str!("../../session/meta/camellia_session.cml"))
    }
    fn wm() -> Manifest {
        manifest(include_str!("../../camellia_wm/meta/camellia_wm.cml"))
    }
    fn panel() -> Manifest {
        manifest(include_str!("../../camellia_panel/meta/camellia_panel.cml"))
    }

    /// The name each consumer uses: the session renames it (`as`), or (the
    /// clock) the panel does one hop further down.
    const USED_AS: &str = "camellia.accounts.UserState";

    /// Each name's consumer: the session child it is offered to, whether
    /// the session renames it there, and the consumer's manifest.
    fn consumers() -> Vec<(&'static str, &'static str, bool, Manifest)> {
        vec![
            (
                "settings",
                "#camellia_settings",
                true,
                manifest(include_str!("../../camellia_settings/meta/camellia_settings.cml")),
            ),
            ("wm", "#camellia_wm", true, wm()),
            (
                "fonts",
                "#camellia_font_server",
                true,
                manifest(include_str!("../../camellia_font_server/meta/camellia_font_server.cml")),
            ),
            // Through the window manager and the panel, renamed at the last hop.
            (
                "clock",
                "#camellia_wm",
                false,
                manifest(include_str!(
                    "../../camellia_clock_applet/meta/camellia_clock_applet.cml"
                )),
            ),
            // P7c: the store's per-account permission decisions.
            (
                "store",
                "#camellia_store",
                true,
                manifest(include_str!("../../camellia_store/meta/camellia_store.cml")),
            ),
        ]
    }

    fn capability(name: &str) -> String {
        format!("{USED_AS}.{name}")
    }

    #[test]
    fn the_daemon_declares_and_exposes_every_name() {
        let a = accounts();
        for name in SYSTEM_STATE {
            assert!(
                a.declares(&capability(name)),
                "camellia_accounts.cml must declare {}",
                capability(name)
            );
            assert!(
                a.exposes(&capability(name)),
                "camellia_accounts.cml must expose {}",
                capability(name)
            );
        }
    }

    #[test]
    fn the_session_offers_each_name_once_to_its_consumer() {
        let consumers = consumers();
        assert_eq!(consumers.len(), SYSTEM_STATE.len());
        let s = session();
        for (name, target, renamed, _) in &consumers {
            assert!(SYSTEM_STATE.contains(name), "{name} is not in SYSTEM_STATE");
            let offers = s.offers_of(&capability(name));
            assert_eq!(offers.len(), 1, "the session offers {name} once");
            let offer = &offers[0];
            assert_eq!(offer.from, "#camellia_accounts", "{offer:?}");
            assert_eq!(offer.to, [target.to_string()], "{offer:?}");
            assert_eq!(
                offer.dependency.as_deref(),
                Some("weak"),
                "offers from the daemon are weak: {offer:?}"
            );
            assert_eq!(offer.renamed.as_deref() == Some(USED_AS), *renamed, "{offer:?}");
        }
        // And nothing it does not serve.
        for offer in s.offers() {
            for n in &offer.names {
                if let Some(name) = n.strip_prefix(&format!("{USED_AS}.")) {
                    assert!(
                        SYSTEM_STATE.contains(&name),
                        "the session offers unknown UserState.{name}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_consumer_uses_the_protocol() {
        for (who, _, _, m) in consumers() {
            assert!(m.use_of(USED_AS).is_some(), "{who} must `use` {USED_AS}");
        }
        // The clock's: the WM passes it to the shell, the panel renames it
        // for its applets.
        assert_eq!(wm().targets_of(&capability("clock")), ["#shell"]);
        let panel = panel().offers_of(&capability("clock"));
        assert_eq!(panel.len(), 1);
        assert_eq!(panel[0].renamed.as_deref(), Some(USED_AS));
        assert_eq!(panel[0].to, ["#clock"], "F0: the clock alone");
    }
}
