// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! F8: `Launcher.EmbedApplet` -- an app's panel applet, started in the
//! logged-in account's user layer (`#applets`) with its app's grants, its
//! view handed to the panel's token. The channel the panel holds
//! (`AppletController`) is its lifetime. See
//! //src/camellia/documentation/f8_third_party_applets.md §3.

use camellia_apps::AppletEntry;
use fidl::endpoints::RequestStream as _;
use fidl_camellia_apps as fapps;
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_io as fio;
use futures::{StreamExt, TryStreamExt};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The user layer's collection for applets.
pub const COLLECTION: &str = "applets";

/// SEC3 §2: one generation per applet id. An embedding takes the next one
/// before it touches `#applets:<id>`; whatever later destroys that child by
/// name (its `hold`, or its own failure) does so only while its generation
/// is still the current one -- otherwise a newer embedding owns the name.
#[derive(Debug, Default)]
pub struct Generations(HashMap<String, u64>);

impl Generations {
    pub fn next(&mut self, id: &str) -> u64 {
        let g = self.0.entry(id.to_string()).or_insert(0);
        *g += 1;
        *g
    }

    pub fn is_current(&self, id: &str, generation: u64) -> bool {
        self.0.get(id) == Some(&generation)
    }
}

pub type SharedGenerations = Rc<RefCell<Generations>>;

/// Destroy `#applets:<id>` if `generation` still owns the name.
async fn destroy_if_current(
    realm: &fcomponent::RealmProxy,
    generations: &SharedGenerations,
    id: &str,
    generation: u64,
) {
    if generations.borrow().is_current(id, generation) {
        let _ = realm.destroy_child(&child_ref(id)).await;
    } else {
        log::info!("F8: applet {id}'s name has a newer embedding; not destroying it");
    }
}

/// What may start: the applet's URL, or why not. Pure.
pub fn decide(
    applet: Option<&AppletEntry>,
    granted: &[String],
) -> Result<String, fapps::AppletError> {
    let applet = applet.ok_or(fapps::AppletError::NotAnApplet)?;
    if !granted.iter().any(|g| g == camellia_apps::permissions::PANEL_APPLET) {
        return Err(fapps::AppletError::NotGranted);
    }
    Ok(applet.url.clone())
}

fn child_ref(id: &str) -> fdecl::ChildRef {
    fdecl::ChildRef { name: id.to_string(), collection: Some(COLLECTION.to_string()) }
}

/// Create `#applets:<id>` from `url` with `offers`, start it, and give its
/// view `token`. A previous instance (a run whose panel went) is destroyed
/// first. Returns its execution controller: its `OnStop` is the applet
/// gone. SEC3 §2: a failure after the child was created destroys it, if
/// `generation` still owns the name.
pub async fn start(
    realm: &fcomponent::RealmProxy,
    generations: &SharedGenerations,
    generation: u64,
    id: &str,
    url: &str,
    offers: Vec<fdecl::Offer>,
    token: fidl_fuchsia_ui_views::ViewCreationToken,
) -> Result<fcomponent::ExecutionControllerProxy, anyhow::Error> {
    use anyhow::{Context as _, anyhow};
    if !generations.borrow().is_current(id, generation) {
        return Err(anyhow!("superseded by a newer EmbedApplet for {id}"));
    }
    let _ = realm.destroy_child(&child_ref(id)).await;
    if !generations.borrow().is_current(id, generation) {
        return Err(anyhow!("superseded by a newer EmbedApplet for {id}"));
    }
    let child = fdecl::Child {
        name: Some(id.to_string()),
        url: Some(url.to_string()),
        startup: Some(fdecl::StartupMode::Lazy),
        ..Default::default()
    };
    let args = fcomponent::CreateChildArgs {
        dynamic_offers: (!offers.is_empty()).then_some(offers),
        ..Default::default()
    };
    realm
        .create_child(&fdecl::CollectionRef { name: COLLECTION.to_string() }, &child, args)
        .await
        .context("CreateChild")?
        .map_err(|e| anyhow!("CreateChild: {e:?}"))?;
    let started = run_created(realm, id, token).await;
    if started.is_err() {
        destroy_if_current(realm, generations, id, generation).await;
    }
    started
}

/// Start the child `start` created and give it its view.
async fn run_created(
    realm: &fcomponent::RealmProxy,
    id: &str,
    token: fidl_fuchsia_ui_views::ViewCreationToken,
) -> Result<fcomponent::ExecutionControllerProxy, anyhow::Error> {
    use anyhow::{Context as _, anyhow};
    let (controller, server) = fidl::endpoints::create_proxy::<fcomponent::ControllerMarker>();
    realm
        .open_controller(&child_ref(id), server)
        .await
        .context("OpenController")?
        .map_err(|e| anyhow!("OpenController: {e:?}"))?;
    let (execution, execution_server) =
        fidl::endpoints::create_proxy::<fcomponent::ExecutionControllerMarker>();
    controller
        .start(fcomponent::StartChildArgs::default(), execution_server)
        .await
        .context("Start")?
        .map_err(|e| anyhow!("Start: {e:?}"))?;
    let (exposed, exposed_server) = fidl::endpoints::create_proxy::<fio::DirectoryMarker>();
    controller
        .open_exposed_dir(exposed_server)
        .await
        .context("OpenExposedDir")?
        .map_err(|e| anyhow!("OpenExposedDir: {e:?}"))?;
    let provider = fuchsia_component::client::connect_to_protocol_at_dir_root::<
        fidl_fuchsia_ui_app::ViewProviderMarker,
    >(&exposed)?;
    provider
        .create_view2(fidl_fuchsia_ui_app::CreateView2Args {
            view_creation_token: Some(token),
            ..Default::default()
        })
        .context("CreateView2")?;
    Ok(execution)
}

/// Hold the applet for as long as both sides live: the panel dropping its
/// controller destroys the child; the child stopping closes the panel's
/// channel (epitaph `PEER_CLOSED`) and removes the child -- unless a newer
/// embedding has taken its name (SEC3 §2).
pub async fn hold(
    realm: fcomponent::RealmProxy,
    generations: SharedGenerations,
    generation: u64,
    id: String,
    execution: fcomponent::ExecutionControllerProxy,
    applet: fidl::endpoints::ServerEnd<fapps::AppletControllerMarker>,
) {
    let mut requests = applet.into_stream();
    let control = requests.control_handle();
    let mut stopped = execution.take_event_stream();
    let panel_gone = async {
        // No methods: the stream only ends.
        while let Ok(Some(_)) = requests.try_next().await {}
    };
    futures::pin_mut!(panel_gone);
    futures::select! {
        () = panel_gone.fuse() => log::info!("F8: the panel let go of applet {id}"),
        event = stopped.next().fuse() => {
            log::info!("F8: applet {id} stopped ({event:?})");
            control.shutdown_with_epitaph(zx::Status::PEER_CLOSED);
        }
    }
    destroy_if_current(&realm, &generations, &id, generation).await;
}

use futures::FutureExt as _;

#[cfg(test)]
mod tests {
    use super::*;

    fn applet() -> AppletEntry {
        AppletEntry {
            url: "fuchsia-pkg://camelliadesktop.org/w#meta/w_applet.cm".into(),
            width: 96,
        }
    }

    #[test]
    fn an_applet_starts_only_declared_and_granted() {
        let granted = vec!["network".to_string(), "panel.applet".to_string()];
        assert_eq!(decide(Some(&applet()), &granted), Ok(applet().url));
        assert_eq!(decide(None, &granted), Err(fapps::AppletError::NotAnApplet));
        assert_eq!(
            decide(Some(&applet()), &["network".to_string()]),
            Err(fapps::AppletError::NotGranted)
        );
        assert_eq!(decide(Some(&applet()), &[]), Err(fapps::AppletError::NotGranted));
    }

    /// SEC3 §2: only the newest embedding of an id may destroy its child.
    #[test]
    fn only_the_newest_embedding_owns_the_name() {
        let mut g = Generations::default();
        let first = g.next("org.example.Weather");
        assert!(g.is_current("org.example.Weather", first));
        let second = g.next("org.example.Weather");
        assert!(
            !g.is_current("org.example.Weather", first),
            "the old hold leaves the new child alone"
        );
        assert!(g.is_current("org.example.Weather", second));
        let other = g.next("org.example.Cpu");
        assert_eq!(other, 1, "per id");
        assert!(!g.is_current("org.example.Gone", 1));
    }
}
