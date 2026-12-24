// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The FIDL bridge: `camellia.settings` from an iced application.
//!
//! E2a's rule -- tokio can await a channel, it cannot await a Zircon handle
//! -- so every proxy lives on the runtime's fasync worker
//! (`winit_fuchsia_runtime::shell::run_on_worker`) and only answers cross:
//! a `oneshot` per call, wrapped in an iced `Task`, and one `mpsc` the two
//! watch loops push into, drained by a `Subscription`. The watchers are
//! started once at init and run for the process's life; the subscription
//! borrows the receiver per poll (the runtime's own pattern) so iced
//! recreating it loses nothing.

use camellia_l10n::fl;
use cosmic::iced::Subscription;
use cosmic::iced::futures::channel::{mpsc, oneshot};
use cosmic::iced::futures::{Stream, StreamExt};
use fidl_camellia_settings as fsettings;
use fuchsia_component::client::connect_to_protocol;
use std::sync::{Mutex, OnceLock};

/// What a watch loop learned.
#[derive(Clone, Debug)]
pub enum Event {
    /// N4: the time, or how the desktop writes it, changed.
    Time,
    /// The effective configuration document (RON).
    Config(String),
    /// The active theme.
    Theme(Box<ThemeState>),
    /// The theme list, answered once at start-up and after every import.
    Themes(Vec<(String, bool)>),
    /// K4c: every family the font server lists, in its order.
    Families(Vec<crate::fonts::Family>),
    /// K4d: the installed (removable) fonts: file name and families.
    Installed(Vec<(String, Vec<String>)>),
    /// U6/U7: the logged-in account and whether it is an admin (only an
    /// admin changes the display settings and manages other accounts).
    Me(Option<camellia_session_client::Account>),
    /// U7: every account (`AccountManager.WatchAccounts`).
    AccountList(Vec<crate::accounts::Row>),
}

/// The theme snapshot, decoded.
#[derive(Clone, Debug)]
pub struct ThemeState {
    pub name: String,
    /// The theme selected for each mode, whichever is active.
    pub dark_name: String,
    pub light_name: String,
    pub is_dark: bool,
    /// G9: the mode follows `schedule`.
    pub auto_mode: bool,
    pub schedule: fsettings::ModeSchedule,
    pub customized: bool,
    /// The effective builder's RON.
    pub builder: String,
    pub chrome: fsettings::Chrome,
    /// K4c: the font choices.
    pub fonts: fsettings::Fonts,
    /// C16: the active mode's wallpaper hint.
    pub hint: fsettings::Hint,
}

// G7: one `ConfigManager` and one `ThemeManager` connection for the process,
// reused by every call. They were opened per call, and calls on separate
// channels have no ordering guarantee at the provider, so a burst of edits
// could land out of order. The calls all run on the runtime's single fasync
// worker thread, so a thread-local is the whole of the sharing; a closed
// channel (the provider restarted) is replaced on the next call.
thread_local! {
    static CONFIG_MANAGER: std::cell::RefCell<Option<fsettings::ConfigManagerProxy>> =
        const { std::cell::RefCell::new(None) };
    static THEME_MANAGER: std::cell::RefCell<Option<fsettings::ThemeManagerProxy>> =
        const { std::cell::RefCell::new(None) };
}

fn config_manager() -> Result<fsettings::ConfigManagerProxy, String> {
    use fidl::endpoints::Proxy as _;
    CONFIG_MANAGER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if let Some(p) = cell.as_ref().filter(|p| !p.is_closed()) {
            return Ok(p.clone());
        }
        let p = connect_to_protocol::<fsettings::ConfigManagerMarker>()
            .map_err(|e| format!("ConfigManager: {e:?}"))?;
        *cell = Some(p.clone());
        Ok(p)
    })
}

fn mode_manager() -> Result<fsettings::ModeManagerProxy, String> {
    connect_to_protocol::<fsettings::ModeManagerMarker>().map_err(|e| format!("ModeManager: {e:?}"))
}

fn theme_manager() -> Result<fsettings::ThemeManagerProxy, String> {
    use fidl::endpoints::Proxy as _;
    THEME_MANAGER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if let Some(p) = cell.as_ref().filter(|p| !p.is_closed()) {
            return Ok(p.clone());
        }
        let p = connect_to_protocol::<fsettings::ThemeManagerMarker>()
            .map_err(|e| format!("ThemeManager: {e:?}"))?;
        *cell = Some(p.clone());
        Ok(p)
    })
}

fn inbox() -> &'static Mutex<Option<mpsc::UnboundedReceiver<Event>>> {
    static RX: OnceLock<Mutex<Option<mpsc::UnboundedReceiver<Event>>>> = OnceLock::new();
    RX.get_or_init(|| Mutex::new(None))
}

fn outbox() -> &'static Mutex<Option<mpsc::UnboundedSender<Event>>> {
    static TX: OnceLock<Mutex<Option<mpsc::UnboundedSender<Event>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

fn emit(event: Event) {
    if let Ok(guard) = outbox().lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.unbounded_send(event);
        }
    }
}

/// The event stream, for `Subscription::run`.
fn events() -> impl Stream<Item = Event> + Send {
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

pub fn subscription() -> Subscription<Event> {
    Subscription::run(events)
}

fn read_buffer(buffer: &fidl_fuchsia_mem::Buffer) -> Option<String> {
    let mut bytes = vec![0u8; buffer.size as usize];
    buffer.vmo.read(&mut bytes, 0).ok()?;
    String::from_utf8(bytes).ok()
}

fn buffer(text: &str) -> Result<fidl_fuchsia_mem::Buffer, String> {
    let vmo = zx::Vmo::create(text.len() as u64).map_err(|e| e.to_string())?;
    vmo.write(text.as_bytes(), 0).map_err(|e| e.to_string())?;
    Ok(fidl_fuchsia_mem::Buffer { vmo, size: text.len() as u64 })
}

/// Whether a FIDL error means the capability is not routed at all (so
/// reconnecting would never succeed).
fn is_not_found(err: &fidl::Error) -> bool {
    matches!(err, fidl::Error::ClientChannelClosed { .. })
        && format!("{err:?}").contains("NOT_FOUND")
}

/// Start all watch loops (reconnecting with backoff if a daemon restarts) and
/// fetch initial lists. Called once from `init`; idempotent thereafter.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let (tx, rx) = mpsc::unbounded();
    *inbox().lock().unwrap() = Some(rx);
    *outbox().lock().unwrap() = Some(tx);

    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| {
        camellia_l10n::format::follow_time(|| emit(Event::Time))
    });
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let mut backoff = std::time::Duration::from_millis(500);
        loop {
            let proxy = match connect_to_protocol::<fsettings::ConfigMarker>() {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("G6: camellia.settings.Config is not routed: {e:?}");
                    return;
                }
            };
            loop {
                match proxy.watch().await {
                    Ok(snap) => {
                        backoff = std::time::Duration::from_millis(500);
                        if let Some(text) = snap.config.as_ref().and_then(read_buffer) {
                            emit(Event::Config(text));
                        }
                    }
                    Err(e) => {
                        log::warn!("G6: Config.Watch failed: {e:?}");
                        if is_not_found(&e) {
                            return;
                        }
                        break;
                    }
                }
            }
            winit_fuchsia_runtime::shell::delay(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
        }
    });
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let mut backoff = std::time::Duration::from_millis(500);
        loop {
            let proxy = match connect_to_protocol::<fsettings::ThemeMarker>() {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("G6: camellia.settings.Theme is not routed: {e:?}");
                    return;
                }
            };
            loop {
                match proxy.watch().await {
                    Ok(snap) => {
                        backoff = std::time::Duration::from_millis(500);
                        let builder = snap.builder.as_ref().and_then(read_buffer);
                        let (Some(chrome), Some(builder)) = (snap.chrome, builder) else {
                            continue;
                        };
                        emit(Event::Theme(Box::new(ThemeState {
                            name: snap.name.unwrap_or_default(),
                            dark_name: snap.dark_name.unwrap_or_default(),
                            light_name: snap.light_name.unwrap_or_default(),
                            is_dark: chrome.is_dark.unwrap_or(true),
                            auto_mode: snap.auto_mode.unwrap_or(false),
                            schedule: snap.schedule.unwrap_or(fsettings::ModeSchedule {
                                own_times: false,
                                light: 7 * 60,
                                dark: 19 * 60,
                            }),
                            customized: snap.customized.unwrap_or(false),
                            builder,
                            chrome,
                            fonts: snap.fonts.unwrap_or_default(),
                            hint: snap.hint.unwrap_or_default(),
                        })));
                    }
                    Err(e) => {
                        log::warn!("G6: Theme.Watch failed: {e:?}");
                        if is_not_found(&e) {
                            return;
                        }
                        break;
                    }
                }
            }
            winit_fuchsia_runtime::shell::delay(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
        }
    });
    // U6: the account's role, for the read-only display rows.
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let mut backoff = std::time::Duration::from_millis(500);
        loop {
            let proxy = match connect_to_protocol::<fidl_camellia_accounts::SessionObserverMarker>()
            {
                Ok(p) => p,
                Err(e) => {
                    log::warn!("U6: no SessionObserver ({e:?}); every row is editable");
                    return;
                }
            };
            loop {
                match proxy.watch_state().await {
                    Ok(status) => {
                        backoff = std::time::Duration::from_millis(500);
                        emit(Event::Me(camellia_session_client::Account::of(&status)));
                    }
                    Err(e) => {
                        log::warn!("U6: SessionObserver.WatchState failed: {e:?}");
                        if is_not_found(&e) {
                            return;
                        }
                        break;
                    }
                }
            }
            winit_fuchsia_runtime::shell::delay(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
        }
    });
    // U7: the account list.
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let mut backoff = std::time::Duration::from_millis(500);
        loop {
            let manager = match account_manager() {
                Ok(m) => m,
                Err(e) => {
                    log::warn!("U7: {e}; the Accounts page lists nobody");
                    return;
                }
            };
            loop {
                match manager.watch_accounts().await {
                    Ok(list) => {
                        backoff = std::time::Duration::from_millis(500);
                        let rows = list
                            .into_iter()
                            .filter_map(|a| {
                                Some(crate::accounts::Row {
                                    id: a.id?,
                                    name: a.display_name.unwrap_or_default(),
                                    admin: a.role == Some(fidl_camellia_accounts::Role::Admin),
                                    must_change: a.must_change_passphrase.unwrap_or(false),
                                })
                            })
                            .collect();
                        emit(Event::AccountList(rows));
                    }
                    Err(e) => {
                        log::warn!("U7: AccountManager.WatchAccounts failed: {e:?}");
                        if is_not_found(&e) {
                            return;
                        }
                        break;
                    }
                }
            }
            winit_fuchsia_runtime::shell::delay(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
        }
    });
    list_themes();
    list_families();
}

thread_local! {
    static ACCOUNT_MANAGER: std::cell::RefCell<Option<fidl_camellia_accounts::AccountManagerProxy>> =
        const { std::cell::RefCell::new(None) };
}

/// U7: one `AccountManager` connection, as for the settings managers.
fn account_manager() -> Result<fidl_camellia_accounts::AccountManagerProxy, String> {
    use fidl::endpoints::Proxy as _;
    ACCOUNT_MANAGER.with(|cell| {
        let mut cell = cell.borrow_mut();
        if let Some(p) = cell.as_ref().filter(|p| !p.is_closed()) {
            return Ok(p.clone());
        }
        let p = connect_to_protocol::<fidl_camellia_accounts::AccountManagerMarker>()
            .map_err(|e| format!("AccountManager: {e:?}"))?;
        *cell = Some(p.clone());
        Ok(p)
    })
}

/// P7/P7b: one Settings > Apps request; the answer comes back with it.
/// `Load` answers with the apps, M1's `Sizes` with their folders.
pub fn apps_request<M: Send + 'static>(
    request: crate::apps::Request,
    map: impl Fn(crate::apps::Request, Result<crate::apps::Answer, String>) -> M + Send + 'static,
) -> cosmic::app::Task<M> {
    let sent = request.clone();
    cosmic::app::Task::perform(
        winit_fuchsia_runtime::shell::call_on_worker(move || run_apps_request(sent)),
        move |r| cosmic::Action::App(map(request.clone(), r)),
    )
}

async fn run_apps_request(request: crate::apps::Request) -> Result<crate::apps::Answer, String> {
    use crate::apps::{Answer, App, Permission, Removal, Request, Storage};
    use fidl_camellia_apps as fapps;
    use fuchsia_component::client::connect_to_protocol;
    let transport = |e: fidl::Error| e.to_string();
    let refused = |e: fapps::AppsError| match e {
        fapps::AppsError::NotLoggedIn => fl!("error-log-in"),
        fapps::AppsError::Storage => fl!("error-not-saved"),
        other => {
            log::warn!("P7: an app change was refused: {other:?}");
            fl!("error-refused")
        }
    };
    let connect = |what: &str, e: anyhow::Error| {
        log::warn!("P7: cannot reach {what}: {e}");
        fl!("error-not-available")
    };
    match request {
        Request::Load => {
            let apps = connect_to_protocol::<fapps::AppsMarker>()
                .map_err(|e| connect("the app permissions", e))?
                .list()
                .await
                .map_err(transport)?
                .map_err(refused)?;
            Ok(Answer::Apps(
                apps.into_iter()
                    .map(|a| App {
                        package_bytes: a.package_bytes,
                        shared_bytes: a.shared_bytes,
                        id: a.app_id.unwrap_or_default(),
                        name: a.name.unwrap_or_default(),
                        version: a.version.unwrap_or_default(),
                        developer: a.developer.unwrap_or_default(),
                        package: a.package.unwrap_or_default(),
                        removal: match a.removal {
                            Some(fapps::AppRemoval::Uninstall) => Removal::Uninstall,
                            Some(fapps::AppRemoval::RemoveUpdate) => Removal::RemoveUpdate,
                            _ => Removal::None,
                        },
                        permissions: a
                            .permissions
                            .unwrap_or_default()
                            .into_iter()
                            .map(|p| Permission {
                                name: p.name.unwrap_or_default(),
                                title: p.title.unwrap_or_default(),
                                reason: p.reason.unwrap_or_default(),
                                granted: p.granted.unwrap_or(false),
                            })
                            .collect(),
                    })
                    .collect(),
            ))
        }
        // M1: every app measured at once (the store runs a few walks side by
        // side); the page shows them together, once the slowest is in or
        // has hit the files service's 10 s limit. One that fails is left out.
        Request::Sizes { ids, .. } => {
            let apps = connect_to_protocol::<fapps::AppsMarker>()
                .map_err(|e| connect("the app permissions", e))?;
            let measured = cosmic::iced::futures::future::join_all(ids.into_iter().map(|id| {
                let apps = &apps;
                async move {
                    let result = apps.get_storage(&id).await;
                    (id, result)
                }
            }))
            .await;
            let sizes = measured
                .into_iter()
                .filter_map(|(id, result)| match result {
                    Ok(Ok((data, documents))) => Some((id, Storage { data, documents })),
                    other => {
                        log::warn!("M1: measuring {id}'s folders: {other:?}");
                        None
                    }
                })
                .collect();
            Ok(Answer::Sizes(sizes))
        }
        Request::Set { app, permission, granted } => {
            connect_to_protocol::<fapps::AppsMarker>()
                .map_err(|e| connect("the app permissions", e))?
                .set_permission(&app, &permission, granted)
                .await
                .map_err(transport)?
                .map_err(refused)?;
            Ok(Answer::Done)
        }
        Request::SetDefault { mime, app } => {
            connect_to_protocol::<fidl_camellia_settings::AssociationsManagerMarker>()
                .map_err(|e| connect("the default apps", e))?
                .set_default(&mime, &app)
                .await
                .map_err(transport)?
                .map_err(|e| {
                    log::warn!("P7b: setting the default app: {e:?}");
                    fl!("error-default")
                })?;
            Ok(Answer::Done)
        }
        Request::Restart { app } => {
            connect_to_protocol::<fapps::AppRestarterMarker>()
                .map_err(|e| connect("the app host", e))?
                .restart(&app)
                .await
                .map_err(transport)?
                .map_err(|e| match e {
                    fapps::RestartError::AppBusy => {
                        fl!("error-app-busy")
                    }
                    other => {
                        log::warn!("P7: restarting {app}: {other:?}");
                        fl!("error-restart")
                    }
                })?;
            Ok(Answer::Done)
        }
        Request::Uninstall { package, keep } => {
            let documents = if keep {
                fidl_camellia_files::AppDocuments::Keep
            } else {
                fidl_camellia_files::AppDocuments::Delete
            };
            connect_to_protocol::<fapps::StoreInstallerMarker>()
                .map_err(|e| connect("the Store", e))?
                .uninstall(&package, documents)
                .await
                .map_err(transport)?
                .map_err(|e| match e {
                    fapps::InstallError::AppBusy => {
                        fl!("error-app-busy")
                    }
                    other => {
                        log::warn!("P7b: removing {package}: {other:?}");
                        fl!("error-remove")
                    }
                })?;
            Ok(Answer::Done)
        }
    }
}

/// U7: one account request; a recovery key when it makes one.
pub fn accounts_request<M: Send + 'static>(
    request: crate::accounts::Request,
    map: fn(Result<Option<String>, String>) -> M,
) -> cosmic::app::Task<M> {
    use crate::accounts::{Request, error_text};
    use fidl_camellia_accounts::Role;
    call(
        move |tx| async move {
            let r = async {
                let m = account_manager()?;
                let transport = |e: fidl::Error| e.to_string();
                let refused = |e| error_text(e);
                let role = |admin: bool| if admin { Role::Admin } else { Role::Standard };
                match request {
                    Request::SetName(name) => {
                        m.set_display_name(&name).await.map_err(transport)?.map_err(refused)?;
                        Ok(None)
                    }
                    Request::ChangePassphrase { old, new } => {
                        m.change_passphrase(old.as_bytes(), new.as_bytes())
                            .await
                            .map_err(transport)?
                            .map_err(refused)?;
                        Ok(None)
                    }
                    Request::NewRecoveryKey { passphrase } => {
                        let key = m
                            .regenerate_recovery_key(passphrase.as_bytes())
                            .await
                            .map_err(transport)?
                            .map_err(refused)?;
                        Ok(Some(String::from_utf8_lossy(&key).into_owned()))
                    }
                    Request::Create { name, admin, temporary, admin_passphrase } => {
                        m.create(
                            &name,
                            role(admin),
                            temporary.as_bytes(),
                            admin_passphrase.as_bytes(),
                        )
                        .await
                        .map_err(transport)?
                        .map_err(refused)?;
                        Ok(None)
                    }
                    Request::Remove { id, admin_passphrase } => {
                        m.remove(&id, admin_passphrase.as_bytes())
                            .await
                            .map_err(transport)?
                            .map_err(refused)?;
                        Ok(None)
                    }
                    Request::SetRole { id, admin, admin_passphrase } => {
                        m.set_role(&id, role(admin), admin_passphrase.as_bytes())
                            .await
                            .map_err(transport)?
                            .map_err(refused)?;
                        Ok(None)
                    }
                }
            }
            .await;
            let _ = tx.send(r);
        },
        map,
    )
}

/// K4c: ask the font server for every family; answered as [`Event::Families`].
pub fn list_families() {
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        emit_families().await;
        emit_installed().await;
        // K4d: and again whenever a font is installed or removed, here or by
        // `settings-ctl`.
        camellia_fonts::watch_font_set(|_| async {
            emit_families().await;
            emit_installed().await;
        })
        .await;
    });
}

async fn emit_families() {
    // K7b: grouped, with scripts and the default stars, from the Manager
    // this app already holds; the plain listing only if that fails.
    if let Ok(m) = connect_to_protocol::<fidl_camellia_fonts::ManagerMarker>() {
        match m.list_families().await {
            Ok(groups) => return emit(Event::Families(crate::fonts::families_from_groups(groups))),
            Err(e) => log::warn!("K7b: ListFamilies failed, listing families instead: {e:?}"),
        }
    }
    let provider = match connect_to_protocol::<fidl_fuchsia_fonts_experimental::ProviderMarker>() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("K4c: fuchsia.fonts.experimental.Provider is not routed: {e:?}");
            return;
        }
    };
    match camellia_fonts::library::list_all(&provider).await {
        Ok(faces) => emit(Event::Families(crate::fonts::families_from(&faces))),
        Err(e) => log::warn!("K4c: listing the fonts failed: {e}"),
    }
}

async fn emit_installed() {
    let Ok(m) = connect_to_protocol::<fidl_camellia_fonts::ManagerMarker>() else { return };
    match m.list_installed().await {
        Ok(fonts) => {
            emit(Event::Installed(fonts.into_iter().map(|f| (f.file_name, f.families)).collect()))
        }
        Err(e) => log::warn!("K4d: ListInstalled failed: {e:?}"),
    }
}

/// K4d: `camellia.fonts.Manager.Remove`. The page refreshes from the font-set
/// change the server announces, not from this answer.
pub fn font_remove<M: Send + 'static>(
    file_name: String,
    map: fn(Outcome) -> M,
) -> cosmic::app::Task<M> {
    call(
        move |tx| async move {
            let r = async {
                let m = connect_to_protocol::<fidl_camellia_fonts::ManagerMarker>()
                    .map_err(|e| e.to_string())?;
                m.remove(&file_name).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:?}"))
            }
            .await;
            let _ = tx.send(r);
        },
        map,
    )
}

/// Ask for the theme list; answered as [`Event::Themes`].
pub fn list_themes() {
    let _ = winit_fuchsia_runtime::shell::run_on_worker(|| async {
        let Ok(m) = theme_manager() else { return };
        match m.list_themes().await {
            Ok(list) => {
                emit(Event::Themes(list.into_iter().map(|t| (t.name, t.is_dark)).collect()))
            }
            Err(e) => log::warn!("G6: ListThemes failed: {e:?}"),
        }
    });
}

/// A manager call's answer.
pub type Outcome = Result<(), String>;

/// Run `f` on the worker and deliver its answer as the application message
/// `map` makes of it.
fn call<T, M, F, Fut>(f: F, map: fn(Result<T, String>) -> M) -> cosmic::app::Task<M>
where
    T: Send + 'static,
    M: Send + 'static,
    F: FnOnce(oneshot::Sender<Result<T, String>>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    // P7c: the runtime's one helper; `f` still answers through its sender.
    cosmic::app::Task::perform(
        winit_fuchsia_runtime::shell::call_on_worker(move || async move {
            let (tx, rx) = oneshot::channel::<Result<T, String>>();
            f(tx).await;
            rx.await.unwrap_or_else(|_| Err("the call ended without an answer".into()))
        }),
        move |r| cosmic::Action::App(map(r)),
    )
}

/// `ConfigManager.Set`.
pub fn config_set<M: Send + 'static>(
    fragment: String,
    map: fn(Outcome) -> M,
) -> cosmic::app::Task<M> {
    call(
        move |tx| async move {
            let r = async {
                let m = config_manager()?;
                m.set(buffer(&fragment)?).await.map_err(|e| e.to_string())?.map_err(|e| match e {
                    fsettings::SetError::NotAdmin => {
                        fl!("error-admin-display")
                    }
                    e => format!("{e:?}"),
                })
            }
            .await;
            let _ = tx.send(r);
        },
        map,
    )
}

/// `ConfigManager.Reset`.
pub fn config_reset<M: Send + 'static>(map: fn(Outcome) -> M) -> cosmic::app::Task<M> {
    call(
        |tx| async move {
            let r = async {
                let m = config_manager()?;
                m.reset().await.map_err(|e| e.to_string())
            }
            .await;
            let _ = tx.send(r);
        },
        map,
    )
}

/// One `ThemeManager` verb.
#[derive(Clone, Debug)]
pub enum ThemeCall {
    SelectDark(String),
    SelectLight(String),
    SetMode {
        prefer_dark: bool,
    },
    /// G9: `None` keeps the last schedule.
    SetAutoMode(Option<fsettings::ModeSchedule>),
    Customize {
        prefer_dark: bool,
        fragment: String,
    },
    ResetCustomizations {
        prefer_dark: bool,
    },
    /// C13: one mode's shadow and desktop colour.
    SetShadow {
        prefer_dark: bool,
        shadow: fsettings::Shadow,
    },
    SetBarMenuGap(i32),
    SetDesktopBackground {
        prefer_dark: bool,
        color: Option<fsettings::Color>,
    },
    /// C16: one mode's wallpaper hint; `colour: None` is the calculated one.
    SetHint {
        prefer_dark: bool,
        enabled: bool,
        strength: f32,
        colour: Option<fsettings::Color>,
    },
    /// K4c: replace all three font settings.
    SetFonts(fsettings::Fonts),
}

pub fn theme<M: Send + 'static>(callv: ThemeCall, map: fn(Outcome) -> M) -> cosmic::app::Task<M> {
    call(
        move |tx| async move {
            let r = async {
                let m = theme_manager()?;
                let t = |e: fidl::Error| e.to_string();
                match callv {
                    ThemeCall::SelectDark(name) => {
                        m.select_dark(&name).await.map_err(t)?.map_err(|e| format!("{e:?}"))
                    }
                    ThemeCall::SelectLight(name) => {
                        m.select_light(&name).await.map_err(t)?.map_err(|e| format!("{e:?}"))
                    }
                    ThemeCall::SetMode { prefer_dark } => {
                        mode_manager()?.set_mode(prefer_dark).await.map_err(t)
                    }
                    ThemeCall::SetAutoMode(schedule) => mode_manager()?
                        .set_auto_mode(schedule.as_ref())
                        .await
                        .map_err(t)?
                        .map_err(|e| format!("{e:?}")),
                    ThemeCall::Customize { prefer_dark, fragment } => m
                        .customize(prefer_dark, buffer(&fragment)?)
                        .await
                        .map_err(t)?
                        .map_err(|e| format!("{e:?}")),
                    ThemeCall::ResetCustomizations { prefer_dark } => {
                        m.reset_customizations(prefer_dark).await.map_err(t)
                    }
                    ThemeCall::SetShadow { prefer_dark, shadow } => {
                        m.set_shadow(prefer_dark, &shadow).await.map_err(t)
                    }
                    ThemeCall::SetBarMenuGap(gap) => m.set_bar_menu_gap(gap).await.map_err(t),
                    ThemeCall::SetDesktopBackground { prefer_dark, color } => {
                        m.set_desktop_background(prefer_dark, color.as_ref()).await.map_err(t)
                    }
                    ThemeCall::SetHint { prefer_dark, enabled, strength, colour } => {
                        m.set_hint(prefer_dark, enabled, strength, colour.as_ref()).await.map_err(t)
                    }
                    ThemeCall::SetFonts(fonts) => m.set_fonts(&fonts).await.map_err(t),
                }
            }
            .await;
            let _ = tx.send(r);
        },
        map,
    )
}
