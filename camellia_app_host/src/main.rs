// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! `camellia_app_host` (P1a step 2): starts applications by app id.
//!
//! The one launch path (`camellia.apps.Launcher`): the dock, the launcher,
//! window-manager hotkeys and Open With (S2) all come here. A running app is
//! brought forward through the window manager (`camellia.window.AppActivator`);
//! otherwise it is proposed to `element_manager`, named with its app id so its
//! storage is the same on every launch. `element_manager` stays the only
//! component that creates and destroys elements; this one only opens their
//! exposed directories. See
//! //src/camellia/documentation/p1a_app_identity.md §9.
//!
//! U4: apps live in the logged-in user's layer (`user:session`), which
//! nothing can route out of; this component opens it at run time through
//! the session's Realm, for its `element_manager` and its own Realm, and
//! forwards the session's `fuchsia.element.Manager` (`ffx session add`)
//! there. With nobody logged in, launches fail `NOT_LOGGED_IN`.
//! //src/camellia/documentation/u4_user_layer.md §3.3.

mod applets;
mod coalesce;
mod grants;

use anyhow::{Context, Error};
use camellia_apps::Library;
use fidl::endpoints::create_proxy;
use fidl_camellia_apps as fapps;
use fidl_camellia_files as ffiles;
use fidl_camellia_settings as fsettings;
use fidl_camellia_window as fwin;
use fidl_fuchsia_component as fcomponent;
use fidl_fuchsia_component_decl as fdecl;
use fidl_fuchsia_element as felement;
use fidl_fuchsia_io as fio;
use fuchsia_component::client::connect_to_protocol;
use fuchsia_component::server::ServiceFs;
use futures::channel::oneshot;
use futures::future::{FutureExt, Shared};
use futures::{StreamExt, TryStreamExt};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::coalesce::Coalescer;

/// The collections `element_manager` launches into: `elements` for every
/// app (S0 §4.1: never renamed), `files_app` for the Files app (S3.2, by its
/// URL in element_manager's `url_to_collection`). An app id names a child in
/// exactly one of them.
const COLLECTIONS: [&str; 2] = ["elements", "files_app"];
/// U4: the user layer, in the session's `user` collection.
const USER_COLLECTION: &str = "user";
const USER_LAYER: &str = "session";

type LaunchResult = Result<(), fapps::LaunchError>;

/// The current library, and a signal for the first one.
struct LibraryCache {
    current: RefCell<Option<Library>>,
    ready: Shared<oneshot::Receiver<()>>,
}

impl LibraryCache {
    /// Starts the `camellia.settings.Library` hanging get.
    fn start(scope: &fuchsia_async::Scope) -> Rc<Self> {
        let (tx, rx) = oneshot::channel();
        let cache = Rc::new(Self { current: RefCell::new(None), ready: rx.shared() });
        let this = cache.clone();
        scope.spawn_local(async move {
            let mut tx = Some(tx);
            let mut backoff = Duration::from_millis(500);
            loop {
                let proxy = match connect_to_protocol::<fsettings::LibraryMarker>() {
                    Ok(p) => p,
                    Err(e) => {
                        log::warn!("P1a: camellia.settings.Library is not routed ({e:?}); no apps");
                        if this.current.borrow().is_none() {
                            *this.current.borrow_mut() = Some(Library::default());
                        }
                        if let Some(tx) = tx.take() {
                            let _ = tx.send(());
                        }
                        return;
                    }
                };
                loop {
                    match proxy.watch().await {
                        Ok(snapshot) => {
                            backoff = Duration::from_millis(500);
                            match decode(snapshot) {
                                Ok(text) => {
                                    let (library, warnings) = camellia_apps::parse(&text);
                                    for w in warnings {
                                        log::warn!("P1a: library: {w}");
                                    }
                                    *this.current.borrow_mut() = Some(library);
                                    if let Some(tx) = tx.take() {
                                        let _ = tx.send(());
                                    }
                                }
                                Err(e) => {
                                    log::warn!("P1a: a library snapshot could not be read ({e})");
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("P1a: the library went away ({e:?}); reconnecting");
                            if this.current.borrow().is_none() {
                                *this.current.borrow_mut() = Some(Library::default());
                            }
                            if let Some(tx) = tx.take() {
                                let _ = tx.send(());
                            }
                            if matches!(e, fidl::Error::ClientChannelClosed { .. })
                                && format!("{e:?}").contains("NOT_FOUND")
                            {
                                return;
                            }
                            break;
                        }
                    }
                }
                fuchsia_async::Timer::new(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
        });
        cache
    }

    /// F8: `id`'s declared applet, once the first library is in.
    async fn applet(&self, id: &str) -> Option<camellia_apps::AppletEntry> {
        let _ = self.ready.clone().await;
        let current = self.current.borrow();
        current.as_ref()?.by_id(id)?.applet.clone()
    }

    /// The `(url, display name)` for `id`, once the first library is in.
    async fn lookup(&self, id: &str) -> Option<(String, String)> {
        let _ = self.ready.clone().await;
        let current = self.current.borrow();
        let entry = current.as_ref()?.by_id(id)?;
        (!entry.is_verb()).then(|| (entry.url.clone(), entry.name.clone()))
    }
}

fn decode(snapshot: fsettings::LibrarySnapshot) -> Result<String, String> {
    let buffer = snapshot.library.ok_or("snapshot carries no document")?;
    let mut bytes = vec![0u8; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0).map_err(|e| format!("read library vmo: {e:?}"))?;
    String::from_utf8(bytes).map_err(|e| format!("library is not UTF-8: {e}"))
}

struct Host {
    library: Rc<LibraryCache>,
    coalescer: RefCell<Coalescer<LaunchResult>>,
    epoch: Instant,
    /// P3b: app ids being uninstalled: not launched until done.
    removing: Rc<RefCell<HashSet<String>>>,
    /// SEC3 §2: each applet id's newest embedding.
    applet_generations: applets::SharedGenerations,
}

/// P3b: marks an app id as being removed for as long as it lives.
struct Removing {
    set: Rc<RefCell<HashSet<String>>>,
    id: String,
}

impl Removing {
    fn mark(set: &Rc<RefCell<HashSet<String>>>, id: &str) -> Self {
        set.borrow_mut().insert(id.to_string());
        Removing { set: set.clone(), id: id.to_string() }
    }
}

impl Drop for Removing {
    fn drop(&mut self) {
        self.set.borrow_mut().remove(&self.id);
    }
}

impl Host {
    async fn launch(self: &Rc<Self>, id: String) -> LaunchResult {
        let this = self.clone();
        let key = id.clone();
        let (launch, started) =
            self.coalescer.borrow_mut().launch(&key, self.epoch.elapsed(), move || {
                async move { this.launch_now(&id).await }.boxed_local()
            });
        if !started {
            log::info!("P1a: {key}: joined the launch already under way");
        }
        launch.await
    }

    /// Bring `id` forward if it is running, else propose it.
    async fn launch_now(&self, id: &str) -> LaunchResult {
        if self.removing.borrow().contains(id) {
            log::info!("P3b: launch of {id}: it is being uninstalled");
            return Err(fapps::LaunchError::Uninstalling);
        }
        let Some((url, title)) = self.library.lookup(id).await else {
            log::warn!("P1a: launch of {id}: not an app in the library");
            return Err(fapps::LaunchError::UnknownApp);
        };
        if user_layer().await.is_none() {
            log::info!("U4: launch of {id}: nobody is logged in");
            return Err(fapps::LaunchError::NotLoggedIn);
        }
        match child_state(id).await {
            Child::Running => {
                activate(id).await;
                return Ok(());
            }
            Child::Broken => remove_broken(id).await,
            Child::Absent => {}
        }
        if self.removing.borrow().contains(id) {
            log::info!("P3b: launch of {id} aborted: uninstall started mid-launch");
            return Err(fapps::LaunchError::Uninstalling);
        }
        match propose(id, &url, &title).await {
            Ok(()) => {
                log::info!("P1a: launched {id} ({url})");
                Ok(())
            }
            // A duplicate name fails like a bad URL (`NotFound`); tell them
            // apart by asking again: an app that started meanwhile (from
            // `ffx session add`, say) is brought forward.
            Err(e) => match child_state(id).await {
                Child::Running => {
                    log::info!("P1a: {id} started meanwhile ({e}); bringing it forward");
                    activate(id).await;
                    Ok(())
                }
                state => {
                    log::warn!("P1a: launching {id} ({url}) failed: {e}");
                    if state == Child::Broken {
                        remove_broken(id).await;
                    }
                    Err(fapps::LaunchError::Failed)
                }
            },
        }
    }
}

/// S2: Launch, then hand `documents` to the app's `DocumentHandler` and
/// bring it forward (s2_open_with.md §3.3).
async fn open(
    host: &Rc<Host>,
    id: String,
    documents: Vec<ffiles::Document>,
) -> Result<(), fapps::OpenError> {
    host.launch(id.clone()).await.map_err(|e| match e {
        fapps::LaunchError::UnknownApp => fapps::OpenError::UnknownApp,
        fapps::LaunchError::NotLoggedIn => fapps::OpenError::NotLoggedIn,
        fapps::LaunchError::Uninstalling => fapps::OpenError::Uninstalling,
        _ => fapps::OpenError::Failed,
    })?;
    let Some(realm) = realm().await else { return Err(fapps::OpenError::Failed) };
    let Some((collection, Child::Running)) = find_child(&realm, &id).await else {
        log::warn!("P1a: Open: {id} is not running after launching");
        return Err(fapps::OpenError::Failed);
    };
    let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
    match realm.open_exposed_dir(&child_ref(&id, collection), server).await {
        Ok(Ok(())) => {}
        other => {
            log::warn!("P1a: Open: {id} did not open after launching: {other:?}");
            return Err(fapps::OpenError::Failed);
        }
    }
    let handler_name = <ffiles::DocumentHandlerMarker as fidl::endpoints::DiscoverableProtocolMarker>::PROTOCOL_NAME;
    let serves = fuchsia_fs::directory::dir_contains(&exposed, handler_name).await.unwrap_or(false);
    if !serves {
        log::info!("P1a: Open: {id} exposes no {handler_name}");
        return Err(fapps::OpenError::NoHandler);
    }
    let handler = fuchsia_component::client::connect_to_protocol_at_dir_root::<
        ffiles::DocumentHandlerMarker,
    >(&exposed)
    .map_err(|e| {
        log::warn!("P1a: Open: connecting to {id}'s handler: {e:?}");
        fapps::OpenError::Failed
    })?;
    let count = documents.len();
    // A closed channel here is an app that was quitting: the user tries
    // again (§3.3; the documents went with the call).
    handler.open(documents).await.map_err(|e| {
        log::warn!("P1a: Open: {id} did not take the documents: {e:?}");
        fapps::OpenError::Failed
    })?;
    log::info!("P1a: gave {count} document(s) to {id}");
    activate(&id).await;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Child {
    /// `<collection>:<id>` exists and its exposed directory opens.
    Running,
    /// No such child.
    Absent,
    /// The child exists but cannot be opened (its URL does not resolve):
    /// what `element_manager` leaves behind after a failed launch.
    Broken,
}

fn child_ref(id: &str, collection: &str) -> fdecl::ChildRef {
    fdecl::ChildRef { name: id.to_string(), collection: Some(collection.to_string()) }
}

/// The collection holding `id`, if it is running (or broken) in one.
async fn find_child(realm: &fcomponent::RealmProxy, id: &str) -> Option<(&'static str, Child)> {
    for collection in COLLECTIONS {
        let (_dir, server) = create_proxy::<fio::DirectoryMarker>();
        match realm.open_exposed_dir(&child_ref(id, collection), server).await {
            Ok(Ok(())) => return Some((collection, Child::Running)),
            // A layer without the collection (a test realm with only
            // `elements`) simply does not hold the app there.
            Ok(Err(
                fcomponent::Error::InstanceNotFound | fcomponent::Error::CollectionNotFound,
            )) => {
                continue;
            }
            Ok(Err(e)) => {
                log::info!("P1a: {collection}:{id} exists but does not open ({e:?})");
                return Some((collection, Child::Broken));
            }
            Err(e) => {
                log::warn!("P1a: OpenExposedDir({collection}:{id}): {e:?}");
                continue;
            }
        }
    }
    None
}

/// U4: the logged-in user's layer's exposed directory, opened through the
/// session's Realm; `None` when nobody is logged in.
async fn user_layer() -> Option<fio::DirectoryProxy> {
    let session = connect_to_protocol::<fcomponent::RealmMarker>()
        .map_err(|e| log::warn!("P1a: no fuchsia.component.Realm ({e:?})"))
        .ok()?;
    let (exposed, server) = create_proxy::<fio::DirectoryMarker>();
    let layer =
        fdecl::ChildRef { name: USER_LAYER.into(), collection: Some(USER_COLLECTION.into()) };
    match session.open_exposed_dir(&layer, server).await {
        Ok(Ok(())) => Some(exposed),
        Ok(Err(fcomponent::Error::InstanceNotFound)) => None,
        other => {
            log::warn!("U4: opening the user layer: {other:?}");
            None
        }
    }
}

/// The user layer's own Realm: its `elements` collection.
async fn realm() -> Option<fcomponent::RealmProxy> {
    let layer = user_layer().await?;
    fuchsia_component::client::connect_to_protocol_at_dir_root::<fcomponent::RealmMarker>(&layer)
        .map_err(|e| log::warn!("U4: no Realm in the user layer ({e:?})"))
        .ok()
}

/// The logged-in user's `element_manager`.
async fn element_manager() -> Option<felement::ManagerProxy> {
    let layer = user_layer().await?;
    fuchsia_component::client::connect_to_protocol_at_dir_root::<felement::ManagerMarker>(&layer)
        .map_err(|e| log::warn!("U4: no element_manager in the user layer ({e:?})"))
        .ok()
}

async fn child_state(id: &str) -> Child {
    let Some(realm) = realm().await else { return Child::Absent };
    find_child(&realm, id).await.map_or(Child::Absent, |(_, state)| state)
}

/// Removes a child that cannot run, so the next launch starts clean. (P3:
/// `RemoveApp` also destroys an app's element, to uninstall it.)
async fn remove_broken(id: &str) {
    let Some(realm) = realm().await else { return };
    let Some((collection, Child::Broken)) = find_child(&realm, id).await else { return };
    match realm.destroy_child(&child_ref(id, collection)).await {
        Ok(Ok(())) => log::info!("P1a: removed the broken element {id}"),
        other => log::warn!("P1a: removing the broken element {id}: {other:?}"),
    }
}

/// `AppActivator.ActivateApp`. Not routed (a test realm without a window
/// manager) is logged, not an error: the app is running either way.
async fn activate(id: &str) {
    match connect_to_protocol::<fwin::AppActivatorMarker>() {
        Ok(p) => match p.activate_app(id).await {
            Ok(()) => log::info!("P1a: {id} is running; brought it forward"),
            Err(e) => log::warn!("P1a: ActivateApp({id}): {e:?}"),
        },
        Err(e) => log::warn!("P1a: no camellia.window.AppActivator ({e:?})"),
    }
}

/// `ProposeElement`, named with the app id (its storage key) and titled with
/// its display name until the window sets its own (P1a §3.2).
async fn propose(id: &str, url: &str, title: &str) -> Result<(), String> {
    let manager = element_manager().await.ok_or_else(|| "no user layer".to_string())?;
    let text = |namespace: &str, key: &str, value: &str| felement::Annotation {
        key: felement::AnnotationKey { namespace: namespace.to_string(), value: key.to_string() },
        value: felement::AnnotationValue::Text(value.to_string()),
    };
    let mut annotations = vec![
        text(felement::MANAGER_NAMESPACE, felement::ANNOTATION_KEY_NAME, id),
        text("camellia", "title", title),
    ];
    // P7: the app's grants, as dynamic offers on its creation.
    let offers = grants::offers(&granted_for(id).await);
    if !offers.is_empty() {
        annotations.push(grants::annotation(offers).map_err(|e| format!("{e:#}"))?);
    }
    let spec = felement::Spec {
        component_url: Some(url.to_string()),
        annotations: Some(annotations),
        ..Default::default()
    };
    match manager.propose_element(spec, None).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!("{e:?}")),
        Err(e) => Err(format!("{e:?}")),
    }
}

/// P7: what the store grants `id` for the logged-in account. Nothing if it
/// cannot say (fail closed), logged.
async fn granted_for(id: &str) -> Vec<String> {
    let result = async {
        connect_to_protocol::<fapps::GrantsMarker>()?.granted_for(id).await.map_err(Error::from)
    }
    .await;
    match result {
        Ok(granted) => {
            log::info!("P7: {id} starts with {granted:?}");
            granted
        }
        Err(e) => {
            log::warn!("P7: no grants for {id} ({e:#}); it starts with none");
            Vec::new()
        }
    }
}

/// U4: the session's `fuchsia.element.Manager`, forwarded to the logged-in
/// user's `element_manager`. Without a user: `NOT_FOUND` (the enum has
/// nothing closer).
async fn serve_manager(
    removing: Rc<RefCell<HashSet<String>>>,
    mut stream: felement::ManagerRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            felement::ManagerRequest::ProposeElement { mut spec, controller, responder } => {
                // P7: only the app host grants; a forwarded proposal's own
                // grants annotation is dropped.
                if grants::strip(&mut spec) {
                    log::warn!("P7: dropped a grants annotation from a forwarded ProposeElement");
                }
                // P3b: not an app being uninstalled (`ffx session add`).
                let name = spec.annotations.iter().flatten().find_map(|a| {
                    match (&a.key.namespace[..], &a.key.value[..], &a.value) {
                        (
                            felement::MANAGER_NAMESPACE,
                            felement::ANNOTATION_KEY_NAME,
                            felement::AnnotationValue::Text(n),
                        ) => Some(n.clone()),
                        _ => None,
                    }
                });
                if name.as_ref().is_some_and(|n| removing.borrow().contains(n)) {
                    log::info!("P3b: ProposeElement of {name:?}: it is being uninstalled");
                    let _ = responder.send(Err(felement::ManagerError::NotFound));
                    continue;
                }
                let result = match element_manager().await {
                    Some(m) => m.propose_element(spec, controller).await.unwrap_or_else(|e| {
                        log::warn!("U4: forwarding ProposeElement: {e:?}");
                        Err(felement::ManagerError::NotFound)
                    }),
                    None => {
                        log::info!("U4: ProposeElement with nobody logged in");
                        Err(felement::ManagerError::NotFound)
                    }
                };
                let _ = responder.send(result);
            }
            felement::ManagerRequest::RemoveElement { name, responder } => {
                let result = match element_manager().await {
                    Some(m) => m.remove_element(&name).await.unwrap_or_else(|e| {
                        log::warn!("U4: forwarding RemoveElement: {e:?}");
                        Err(felement::ManagerError::NotFound)
                    }),
                    None => Err(felement::ManagerError::NotFound),
                };
                let _ = responder.send(result);
            }
        }
    }
    Ok(())
}

/// The account the user layer is logged in to, as the accounts daemon says
/// now (`SessionObserver`'s first answer is the current state).
async fn logged_in_account() -> Option<String> {
    let observer = connect_to_protocol::<fidl_camellia_accounts::SessionObserverMarker>()
        .map_err(|e| log::warn!("P3b: no SessionObserver ({e:?})"))
        .ok()?;
    let status =
        observer.watch_state().await.map_err(|e| log::warn!("P3b: SessionObserver: {e:?}")).ok()?;
    camellia_session_client::account_of(&status)
}

/// P3/P3b (documentation/p3b_store_hardening.md): the store's uninstall,
/// in the user layer.
/// 1. Open the logged-in user's layer, then check it is `account`'s. Every
///    later call goes through that layer's exposed directory, which dies with
///    the layer: an account switch after the check fails, never touching the
///    next account's folders.
/// 2. No launch of `app_id` until this returns.
/// 3. A running app is asked to close (the title-bar path); if it declines,
///    stop here. Its element is then removed through `element_manager`.
/// 4. Its folders go through the files service.
async fn remove_app(
    host: &Host,
    account: &str,
    app_id: &str,
    name: &str,
    documents: ffiles::AppDocuments,
) -> Result<(), fapps::RemoveAppError> {
    let Some(layer) = user_layer().await else {
        return Err(fapps::RemoveAppError::NotLoggedIn);
    };
    match logged_in_account().await {
        Some(current) if current == account => {}
        other => {
            log::warn!(
                "P3b: RemoveApp for another account than the logged-in one ({other:?}); refused"
            );
            return Err(fapps::RemoveAppError::WrongAccount);
        }
    }
    let _removing = Removing::mark(&host.removing, app_id);
    if let Some(in_flight) = host.coalescer.borrow_mut().take(app_id) {
        let _ = in_flight.await;
    }

    match stop_app(&layer, &host.applet_generations, app_id, Ending::Ask).await {
        Ok(Stopped { app: true, .. }) => log::info!("P3b: stopped {app_id} to uninstall it"),
        Ok(Stopped { app: false, .. }) => {}
        Err(Stop::Declined) => {
            log::info!("P3b: {app_id} declined to close; not uninstalling");
            return Err(fapps::RemoveAppError::Declined);
        }
        Err(Stop::Failed) => return Err(fapps::RemoveAppError::StopFailed),
    }

    let storage = fuchsia_component::client::connect_to_protocol_at_dir_root::<
        ffiles::AppStorageMarker,
    >(&layer)
    .map_err(|e| {
        log::warn!("P3: no AppStorage in the user layer ({e:?})");
        fapps::RemoveAppError::StorageFailed
    })?;
    match storage.remove(app_id, name, documents).await {
        Ok(Ok(())) => Ok(()),
        other => {
            log::warn!("P3: removing {app_id}'s folders: {other:?}");
            Err(fapps::RemoveAppError::StorageFailed)
        }
    }
}

/// M1 (m1_system_monitor.md §5.6): what `app_id`'s folders hold for
/// `account`, through the files service of that account's user layer (the
/// same check as `remove_app`: a switch after it fails rather than measuring
/// the next account's folders). `AppStorageUsage` as the bindings flatten
/// it: (data, documents).
async fn storage_usage(account: &str, app_id: &str) -> Result<(u64, u64), fapps::RemoveAppError> {
    if !camellia_apps::is_app_id(app_id) {
        log::warn!("M1: StorageUsage for {app_id:?}, not an app id");
        return Err(fapps::RemoveAppError::StorageFailed);
    }
    let Some(layer) = user_layer().await else {
        return Err(fapps::RemoveAppError::NotLoggedIn);
    };
    match logged_in_account().await {
        Some(current) if current == account => {}
        other => {
            log::warn!("M1: StorageUsage for another account than the logged-in one ({other:?})");
            return Err(fapps::RemoveAppError::WrongAccount);
        }
    }
    let storage = fuchsia_component::client::connect_to_protocol_at_dir_root::<
        ffiles::AppStorageMarker,
    >(&layer)
    .map_err(|e| {
        log::warn!("M1: no AppStorage in the user layer ({e:?})");
        fapps::RemoveAppError::StorageFailed
    })?;
    match storage.usage(app_id).await {
        Ok(Ok(usage)) => Ok(usage),
        other => {
            log::warn!("M1: measuring {app_id}'s folders: {other:?}");
            Err(fapps::RemoveAppError::StorageFailed)
        }
    }
}

async fn serve_app_remover(
    host: Rc<Host>,
    mut stream: fapps::AppRemoverRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fapps::AppRemoverRequest::RemoveApp { account, app_id, name, documents, responder } => {
                let _ =
                    responder.send(remove_app(&host, &account, &app_id, &name, documents).await);
            }
            fapps::AppRemoverRequest::StorageUsage { account, app_id, responder } => {
                let _ = responder.send(storage_usage(&account, &app_id).await);
            }
            fapps::AppRemoverRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("P3: unknown camellia.apps.AppRemover method {ordinal}");
            }
        }
    }
    Ok(())
}

async fn serve(
    host: Rc<Host>,
    scope: fuchsia_async::ScopeHandle,
    mut stream: fapps::LauncherRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fapps::LauncherRequest::Launch { app_id, responder } => {
                let host = host.clone();
                scope.spawn_local(async move {
                    let result = host.launch(app_id).await;
                    let _ = responder.send(result);
                });
            }
            fapps::LauncherRequest::Open { app_id, documents, responder } => {
                let host = host.clone();
                scope.spawn_local(async move {
                    let result = open(&host, app_id, documents).await;
                    let _ = responder.send(result);
                });
            }
            fapps::LauncherRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("P1a: unknown camellia.apps.Launcher method {ordinal}");
            }
        }
    }
    Ok(())
}

/// SEC3 §6: `camellia.apps.AppletHost`, the panel's alone (the window
/// manager offers it to the panel's child and nothing else).
async fn serve_applet_host(
    host: Rc<Host>,
    scope: fuchsia_async::ScopeHandle,
    mut stream: fapps::AppletHostRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fapps::AppletHostRequest::EmbedApplet {
                app_id,
                view_creation_token,
                applet,
                responder,
            } => {
                let host = host.clone();
                scope.spawn_local(async move {
                    let generation = host.applet_generations.borrow_mut().next(&app_id);
                    match embed_applet(&host, &app_id, generation, view_creation_token).await {
                        Ok((realm, execution)) => {
                            let _ = responder.send(Ok(()));
                            let generations = host.applet_generations.clone();
                            applets::hold(
                                realm,
                                generations,
                                generation,
                                app_id,
                                execution,
                                applet,
                            )
                            .await;
                        }
                        Err(e) => {
                            log::info!("F8: applet {app_id} refused: {e:?}");
                            let _ = responder.send(Err(e));
                        }
                    }
                });
            }
            fapps::AppletHostRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("SEC3: unknown camellia.apps.AppletHost method {ordinal}");
            }
        }
    }
    Ok(())
}

/// F8: start `id`'s applet for the panel (`applets.rs`): declared, granted,
/// with its app's grants, in the logged-in account's `#applets`.
async fn embed_applet(
    host: &Host,
    id: &str,
    generation: u64,
    token: fidl_fuchsia_ui_views::ViewCreationToken,
) -> Result<(fcomponent::RealmProxy, fcomponent::ExecutionControllerProxy), fapps::AppletError> {
    if host.removing.borrow().contains(id) {
        return Err(fapps::AppletError::NotAnApplet);
    }
    let layer = user_layer().await.ok_or(fapps::AppletError::NotLoggedIn)?;
    let granted = granted_for(id).await;
    let url = applets::decide(host.library.applet(id).await.as_ref(), &granted)?;
    let realm =
        fuchsia_component::client::connect_to_protocol_at_dir_root::<fcomponent::RealmMarker>(
            &layer,
        )
        .map_err(|e| {
            log::warn!("F8: no Realm in the user layer ({e:?})");
            fapps::AppletError::Failed
        })?;
    if host.removing.borrow().contains(id) {
        return Err(fapps::AppletError::NotAnApplet);
    }
    let generations = &host.applet_generations;
    let execution =
        applets::start(&realm, generations, generation, id, &url, grants::offers(&granted), token)
            .await
            .map_err(|e| {
                log::warn!("F8: applet {id} could not start: {e:#}");
                fapps::AppletError::Failed
            })?;
    log::info!("F8: applet {id} started ({url})");
    Ok((realm, execution))
}

/// Why `stop_app` did not stop an app.
enum Stop {
    /// It was asked to close and said no (unsaved work).
    Declined,
    Failed,
}

/// How `stop_app` ends an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    /// Asked to close first, as the title bar does; it may decline. Uninstall
    /// (P3b), restart (P7b) and Quit (M1).
    Ask,
    /// Ended without asking: Force Quit (M1). A hung app cannot delay it.
    Force,
}

/// What `stop_app` found running, and so ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stopped {
    /// The app itself (its element).
    app: bool,
    /// Its panel applet (F8), in the user layer's `#applets`.
    applet: bool,
}

/// P3b, shared with P7b's restart and M1's Quit and Force Quit. A running
/// app is first asked to close (the title-bar path) unless `ending` is
/// `Force`; if it declines, nothing more. Then [`end_app`]. The WM only ever
/// closes windows; ending the component is this function's alone.
async fn stop_app(
    layer: &fio::DirectoryProxy,
    applet_generations: &applets::SharedGenerations,
    app_id: &str,
    ending: Ending,
) -> Result<Stopped, Stop> {
    let realm =
        fuchsia_component::client::connect_to_protocol_at_dir_root::<fcomponent::RealmMarker>(
            layer,
        )
        .map_err(|e| {
            log::warn!("P3b: no Realm in the user layer ({e:?})");
            Stop::Failed
        })?;
    let app_running = find_child(&realm, app_id).await.is_some();
    if app_running && ending == Ending::Ask {
        ask_to_close(app_id).await?;
    }
    end_app(layer, &realm, applet_generations, app_id, app_running).await
}

/// The title-bar close for every window of `app_id`, through the WM.
/// `Declined` if the app said no; a WM that cannot be asked is logged and
/// the app is stopped anyway (it would otherwise be unstoppable).
async fn ask_to_close(app_id: &str) -> Result<(), Stop> {
    match connect_to_protocol::<fwin::AppActivatorMarker>() {
        Ok(activator) => match activator.close_app(app_id).await {
            Ok(false) => log::info!("P3b: {app_id}'s windows closed"),
            Ok(true) => return Err(Stop::Declined),
            Err(e) => log::warn!("P3b: CloseApp({app_id}): {e:?}; stopping it anyway"),
        },
        Err(e) => log::warn!("P3b: no AppActivator ({e:?}); stopping {app_id} without asking"),
    }
    Ok(())
}

/// Ends `app_id`: its element is removed through `element_manager`, any
/// child left is destroyed, and its panel applet is retired. An app whose
/// windows all closed has usually ended already (element_manager removes an
/// element whose view goes), so `NotFound` is success.
async fn end_app(
    layer: &fio::DirectoryProxy,
    realm: &fcomponent::RealmProxy,
    applet_generations: &applets::SharedGenerations,
    app_id: &str,
    app_running: bool,
) -> Result<Stopped, Stop> {
    if app_running {
        let manager = fuchsia_component::client::connect_to_protocol_at_dir_root::<
            felement::ManagerMarker,
        >(layer)
        .map_err(|e| {
            log::warn!("P3b: no element_manager in the user layer ({e:?})");
            Stop::Failed
        })?;
        match manager.remove_element(app_id).await {
            Ok(Ok(())) | Ok(Err(felement::ManagerError::NotFound)) => {}
            other => log::warn!("P3b: RemoveElement({app_id}): {other:?}"),
        }
        // Whatever element_manager did not remove (a child it does not track)
        // goes now. `RemoveElement` answers while the child is still being
        // destroyed, so it may be found here and gone by the call: already
        // gone is success.
        if let Some((collection, _)) = find_child(realm, app_id).await {
            match realm.destroy_child(&child_ref(app_id, collection)).await {
                Ok(Ok(())) | Ok(Err(fcomponent::Error::InstanceNotFound)) => {}
                other => {
                    log::warn!("P3b: stopping {app_id}: {other:?}");
                    return Err(Stop::Failed);
                }
            }
        }
    }
    // Always retire any running panel applet for `app_id` too so uninstall and
    // permission-revocation restarts never leave a stale applet running.
    applet_generations.borrow_mut().next(app_id);
    // None running is not a failure; a destroy that fails is (M1 §10.7): the
    // applet would still be running, and the caller must not hear
    // "stopped" or "not running".
    let applet = match realm.destroy_child(&child_ref(app_id, applets::COLLECTION)).await {
        Ok(Ok(())) => true,
        Ok(Err(fcomponent::Error::InstanceNotFound)) => false,
        other => {
            log::warn!("P3b: stopping {app_id}'s applet: {other:?}");
            return Err(Stop::Failed);
        }
    };
    Ok(Stopped { app: app_running, applet })
}

/// P7b: `AppRestarter.Restart`: stop a running `app_id` as uninstall does
/// (it may decline), then launch it again, with the grants it has now. One
/// that is not running is left alone.
async fn restart(host: &Host, app_id: &str) -> Result<(), fapps::RestartError> {
    let Some(layer) = user_layer().await else { return Err(fapps::RestartError::NotLoggedIn) };
    match stop_app(&layer, &host.applet_generations, app_id, Ending::Ask).await {
        Ok(Stopped { app: true, .. }) => {}
        // Not running: its next start has the new grants anyway.
        Ok(Stopped { app: false, .. }) => return Ok(()),
        Err(Stop::Declined) => {
            log::info!("P7b: {app_id} declined to close; not restarting");
            return Err(fapps::RestartError::AppBusy);
        }
        Err(Stop::Failed) => return Err(fapps::RestartError::Failed),
    }
    log::info!("P7b: restarting {app_id}");
    host.launch_now(app_id).await.map_err(|e| match e {
        fapps::LaunchError::NotLoggedIn => fapps::RestartError::NotLoggedIn,
        _ => fapps::RestartError::Failed,
    })
}

/// P7b: `camellia.apps.AppRestarter`, for Settings > Apps.
async fn serve_app_restarter(
    host: Rc<Host>,
    mut stream: fapps::AppRestarterRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fapps::AppRestarterRequest::Restart { app_id, responder } => {
                let _ = responder.send(restart(&host, &app_id).await);
            }
            fapps::AppRestarterRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("P7b: unknown AppRestarter method {ordinal}");
            }
        }
    }
    Ok(())
}

/// M1: what an `AppControl` call answers, from what `stop_app` did. Pure,
/// so every outcome is unit-tested.
fn app_control_outcome(result: Result<Stopped, Stop>) -> Result<bool, fapps::AppControlError> {
    match result {
        Ok(Stopped { app: false, applet: false }) => Err(fapps::AppControlError::NotRunning),
        Ok(_) => Ok(false),
        Err(Stop::Declined) => Ok(true),
        Err(Stop::Failed) => Err(fapps::AppControlError::Failed),
    }
}

/// M1: `AppControl.Quit` (`Ending::Ask`) and `ForceQuit` (`Ending::Force`)
/// on the logged-in user's layer. Answers `Ok(declined)`. A launch of the app
/// already under way finishes first, so it cannot bring the app back after
/// it was ended. Not marked as being removed: the app may be started again at
/// once (Force Quit, then relaunch, is the normal way out of a hang).
async fn app_control(
    host: &Host,
    app_id: &str,
    ending: Ending,
) -> Result<bool, fapps::AppControlError> {
    if !camellia_apps::is_app_id(app_id) {
        log::warn!("M1: AppControl for a malformed app id; refused");
        return Err(fapps::AppControlError::NotRunning);
    }
    let Some(layer) = user_layer().await else {
        return Err(fapps::AppControlError::NotLoggedIn);
    };
    if let Some(in_flight) = host.coalescer.borrow_mut().take(app_id) {
        let _ = in_flight.await;
    }
    let outcome =
        app_control_outcome(stop_app(&layer, &host.applet_generations, app_id, ending).await);
    log::info!("M1: {ending:?} {app_id}: {outcome:?}");
    outcome
}

/// M1: `camellia.apps.AppControl`, for the System Monitor alone.
async fn serve_app_control(
    host: Rc<Host>,
    mut stream: fapps::AppControlRequestStream,
) -> Result<(), Error> {
    while let Some(request) = stream.try_next().await? {
        match request {
            fapps::AppControlRequest::Quit { app_id, responder } => {
                let _ = responder.send(app_control(&host, &app_id, Ending::Ask).await);
            }
            fapps::AppControlRequest::ForceQuit { app_id, responder } => {
                let result = app_control(&host, &app_id, Ending::Force).await;
                let _ = responder.send(result.map(|_declined| ()));
            }
            fapps::AppControlRequest::_UnknownMethod { ordinal, .. } => {
                log::warn!("M1: unknown AppControl method {ordinal}");
            }
        }
    }
    Ok(())
}

#[fuchsia::main(logging_tags = ["camellia_app_host"])]
async fn main() -> Result<(), Error> {
    let config = app_host_config::Config::take_from_startup_handle();
    let window = Duration::from_millis(config.launch_coalesce_ms.into());
    log::info!("P1a: app host up; launches coalesce within {window:?}");
    let scope = fuchsia_async::Scope::new_with_name("camellia_app_host");
    let host = Rc::new(Host {
        library: LibraryCache::start(&scope),
        coalescer: RefCell::new(Coalescer::new(window)),
        epoch: Instant::now(),
        removing: Rc::new(RefCell::new(HashSet::new())),
        applet_generations: Default::default(),
    });

    enum Incoming {
        Launcher(fapps::LauncherRequestStream),
        AppletHost(fapps::AppletHostRequestStream),
        Manager(felement::ManagerRequestStream),
        AppRemover(fapps::AppRemoverRequestStream),
        AppRestarter(fapps::AppRestarterRequestStream),
        AppControl(fapps::AppControlRequestStream),
    }
    let mut fs = ServiceFs::new_local();
    fs.dir("svc")
        .add_fidl_service(Incoming::Launcher)
        .add_fidl_service(Incoming::AppletHost)
        .add_fidl_service(Incoming::Manager)
        .add_fidl_service(Incoming::AppRemover)
        .add_fidl_service(Incoming::AppRestarter)
        .add_fidl_service(Incoming::AppControl);
    fs.take_and_serve_directory_handle().context("serving the outgoing directory")?;
    let scope_handle = scope.to_handle();
    fs.for_each_concurrent(None, |incoming| {
        let host = host.clone();
        let scope_handle = scope_handle.clone();
        async move {
            let result = match incoming {
                Incoming::Launcher(stream) => serve(host, scope_handle, stream).await,
                Incoming::AppletHost(stream) => serve_applet_host(host, scope_handle, stream).await,
                Incoming::Manager(stream) => serve_manager(host.removing.clone(), stream).await,
                Incoming::AppRemover(stream) => serve_app_remover(host, stream).await,
                Incoming::AppRestarter(stream) => serve_app_restarter(host, stream).await,
                Incoming::AppControl(stream) => serve_app_control(host, stream).await,
            };
            if let Err(e) = result {
                log::warn!("P1a: a connection failed: {e:?}");
            }
        }
    })
    .await;
    Ok(())
}

#[cfg(test)]
mod app_control_tests {
    use super::*;

    /// M1: what Quit and Force Quit answer for each thing `stop_app` can do.
    #[test]
    fn every_stop_outcome_has_one_answer() {
        let ran = |app, applet| app_control_outcome(Ok(Stopped { app, applet }));
        assert_eq!(ran(false, false), Err(fapps::AppControlError::NotRunning));
        assert_eq!(ran(true, false), Ok(false), "the app ended");
        assert_eq!(ran(false, true), Ok(false), "only its applet was running, and ended");
        assert_eq!(ran(true, true), Ok(false));
        assert_eq!(app_control_outcome(Err(Stop::Declined)), Ok(true), "declined: still running");
        assert_eq!(app_control_outcome(Err(Stop::Failed)), Err(fapps::AppControlError::Failed));
    }
}

#[cfg(test)]
mod removing_tests {
    use super::*;

    /// P3b: an app id is refused launches exactly while its removal runs,
    /// whatever way the removal ends (an early return drops the guard).
    #[test]
    fn an_app_is_unlaunchable_only_while_it_is_removed() {
        let set = Rc::new(RefCell::new(HashSet::new()));
        {
            let _a = Removing::mark(&set, "org.camelliadesktop.Sample");
            let _b = Removing::mark(&set, "org.camelliadesktop.Other");
            assert!(set.borrow().contains("org.camelliadesktop.Sample"));
            assert_eq!(set.borrow().len(), 2);
        }
        assert!(set.borrow().is_empty());
    }
}
