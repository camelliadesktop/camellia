// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! U4: the user layer -- `user:session` in `camellia_session`, created at
//! login with the unlocked volume's root as a dynamic offer, destroyed at
//! logout before the volume locks (u4_user_layer.md §3.2). And the logout's
//! first step: asking the window manager to close the user's apps.

use anyhow::{Context, Error, anyhow};
use fidl_camellia_window as fwin;
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_io as fio;
use fuchsia_component::client::{connect_to_protocol, connect_to_protocol_at_path};

/// The session's `fuchsia.component.Realm`, under the name the session
/// offers it as (this component's own `Realm` serves its crypt collection).
const SESSION_REALM: &str = "/svc/camellia.session.Realm";
pub const COLLECTION: &str = "user";
pub const NAME: &str = "session";

/// Where the layer comes from, and this component's own name in the
/// session (the dynamic offer's source). An empty URL disables the layer
/// (a test realm without a session).
#[derive(Clone, Debug)]
pub struct Config {
    pub url: String,
    pub self_name: String,
}

impl Config {
    pub fn enabled(&self) -> bool {
        !self.url.is_empty()
    }
}

fn child_ref() -> fdecl::ChildRef {
    fdecl::ChildRef { name: NAME.into(), collection: Some(COLLECTION.into()) }
}

fn realm() -> Result<fcomponent::RealmProxy, Error> {
    connect_to_protocol_at_path::<fcomponent::RealmMarker>(SESSION_REALM)
        .context("the session's Realm is not routed")
}

/// Creates the layer, offering it the volume root this component exposes.
pub async fn create(config: &Config) -> Result<(), Error> {
    let realm = realm()?;
    // A layer left by a crash would make the create fail.
    let _ = realm.destroy_child(&child_ref()).await;
    let offer = fdecl::Offer::Directory(fdecl::OfferDirectory {
        source: Some(fdecl::Ref::Child(fdecl::ChildRef {
            name: config.self_name.clone(),
            collection: None,
        })),
        source_name: Some("user_root".into()),
        target_name: Some("user_root".into()),
        rights: Some(fio::RW_STAR_DIR),
        dependency_type: Some(fdecl::DependencyType::Strong),
        availability: Some(fdecl::Availability::Required),
        ..Default::default()
    });
    realm
        .create_child(
            &fdecl::CollectionRef { name: COLLECTION.into() },
            &fdecl::Child {
                name: Some(NAME.into()),
                url: Some(config.url.clone()),
                startup: Some(fdecl::StartupMode::Lazy),
                ..Default::default()
            },
            fcomponent::CreateChildArgs { dynamic_offers: Some(vec![offer]), ..Default::default() },
        )
        .await
        .context("CreateChild transport")?
        .map_err(|e| anyhow!("CreateChild(user:session): {e:?}"))?;
    // U6: start (and so resolve) the layer now. Created lazily, it stayed
    // unresolved until the first app launch: its children did not exist as
    // instances, so nothing could reach the files service or `files-ctl` by
    // moniker after a login that launched no app. The children stay lazy.
    let (controller, server) = fidl::endpoints::create_proxy::<fcomponent::ControllerMarker>();
    realm
        .open_controller(&child_ref(), server)
        .await
        .context("OpenController transport")?
        .map_err(|e| anyhow!("OpenController(user:session): {e:?}"))?;
    let (_execution, execution) =
        fidl::endpoints::create_proxy::<fcomponent::ExecutionControllerMarker>();
    match controller
        .start(fcomponent::StartChildArgs::default(), execution)
        .await
        .context("Controller.Start transport")?
    {
        Ok(()) | Err(fcomponent::Error::InstanceAlreadyStarted) => Ok(()),
        Err(e) => Err(anyhow!("Controller.Start(user:session): {e:?}")),
    }
}

/// Destroys the layer and everything in it: the user's apps,
/// element_manager, the files service. Absent is fine.
pub async fn destroy() -> Result<(), Error> {
    match realm()?.destroy_child(&child_ref()).await.context("DestroyChild transport")? {
        Ok(()) | Err(fcomponent::Error::InstanceNotFound) => Ok(()),
        Err(e) => Err(anyhow!("DestroyChild(user:session): {e:?}")),
    }
}

/// Asks every application window to close; returns the titles of those
/// whose application declined. No window manager (a test realm) is no
/// windows.
pub async fn close_apps() -> Vec<String> {
    let wm = match connect_to_protocol::<fwin::WindowManagerMarker>() {
        Ok(wm) => wm,
        Err(e) => {
            log::warn!("U4: no WindowManager to close apps with ({e:#})");
            return Vec::new();
        }
    };
    match wm.close_apps().await {
        Ok(declined) => declined
            .into_iter()
            .map(|w| w.app_id.or(w.title).unwrap_or_else(|| "?".into()))
            .collect(),
        Err(e) => {
            log::warn!("U4: CloseApps failed ({e:?}); treating it as no windows");
            Vec::new()
        }
    }
}
