// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! Camellia: what cosmic-files needs on Fuchsia that its Linux build gets from
//! the platform. Kept in one file so the fork's patch stays small; upstream
//! files reach it through one-line `use` hooks.

use std::collections::HashMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock};

use cosmic::app::Settings;
use cosmic::cosmic_config::ConfigSet;
use cosmic::iced::Limits;

use crate::app::{App, Flags, Mode};
use crate::config::{Config, Favorite, State};
use crate::tab::{Location, SearchLocation};

/// No `xdg-open` on Fuchsia. Opening a file with an app is Open With
/// (`camellia.files.OpenWith`), which S4 wires into the menu.
pub mod open {
    pub fn that_detached<T: AsRef<std::ffi::OsStr>>(_path: T) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

/// No passwd or group database on Fuchsia: owners and groups have no names.
pub mod uzers {
    pub struct Named(std::ffi::OsString);

    impl Named {
        pub fn name(&self) -> &std::ffi::OsStr {
            &self.0
        }
    }

    pub fn get_user_by_uid(_uid: u32) -> Option<Named> {
        None
    }

    pub fn get_group_by_gid(_gid: u32) -> Option<Named> {
        None
    }
}

/// The Files app's entry point, called by `camellia_files` after the client
/// runtime's `bootstrap()`. Upstream's `main` minus what Fuchsia does
/// differently: logging is the component's (no `tracing_subscriber` global,
/// which would collide with it), there are no arguments to parse and no
/// daemonizing. It opens in Home, as upstream does when given a path; with
/// no location at all it would open the namespace root.
pub fn run() -> Result<(), Box<dyn Error>> {
    crate::localize::localize();
    prepare_dirs();

    let (config_handler, mut config) = Config::load();
    // Application Data in the sidebar, once: only while the favourites are
    // still upstream's defaults, so a user's own list is never replaced.
    if config.favorites == Config::default().favorites {
        let mut favorites = config.favorites.clone();
        favorites.push(Favorite::Named { path: app_data(), name: APP_DATA_NAME.to_string() });
        match &config_handler {
            Some(handler) => {
                if let Err(err) = config.set_favorites(handler, favorites) {
                    log::warn!("failed to add Application Data to the sidebar: {err}");
                }
            }
            None => config.favorites = favorites,
        }
    }
    // S6b: Recents, by location, in Files' own storage
    // (`$XDG_DATA_HOME/recently-used.xbel`, the recently-used-xbel fork).
    // Builds before S6b saved Recents off; it is turned back on once, so a
    // user who turns it off later keeps it off. Saved, not just set: the app
    // reloads its config from cosmic-config.
    if !config.show_recents && first_time(RECENTS_ON) {
        match &config_handler {
            Some(handler) => {
                if let Err(err) = config.set_show_recents(handler, true) {
                    log::warn!("failed to turn recents on: {err}");
                }
            }
            None => config.show_recents = true,
        }
    }
    let (state_handler, state) = State::load();

    let mut settings = Settings::default();
    settings = settings.theme(config.app_theme.theme());
    settings = settings.size(cosmic::iced::Size::new(960.0, 640.0));
    settings = settings.size_limits(Limits::NONE.min_width(360.0).min_height(180.0));
    settings = settings.exit_on_close(false);

    let flags = Flags {
        config_handler,
        config,
        state_handler,
        state,
        mode: Mode::App,
        locations: vec![Location::Path(crate::home_dir())],
        uris: Vec::new(),
    };
    cosmic::app::run::<App>(settings, flags)?;
    Ok(())
}

/// Linux desktops create `~/.cache` and friends at login; cosmic-files only
/// creates their last level (`thumbnail_cacher.rs` uses `create_dir`). Make
/// the parents under the component's own `/data` (the manifest points the
/// XDG variables there). Then name the media folders the way `dirs` reads
/// them on Linux, so cosmic-files' own Music, Pictures and Videos favourites
/// find S0's folders (Documents and Downloads stay unset: S0 has none).
fn prepare_dirs() {
    for var in ["XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME"] {
        if let Some(dir) = std::env::var_os(var) {
            let dir = std::path::PathBuf::from(dir);
            let dir = if var == "XDG_CACHE_HOME" { dir.join("thumbnails") } else { dir };
            if let Err(err) = std::fs::create_dir_all(&dir) {
                log::warn!("failed to create {}: {err}", dir.display());
            }
        }
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        let user_dirs = PathBuf::from(config).join("user-dirs.dirs");
        let text = "XDG_MUSIC_DIR=\"$HOME/Music\"\n\
                    XDG_PICTURES_DIR=\"$HOME/Pictures\"\n\
                    XDG_VIDEOS_DIR=\"$HOME/Videos\"\n";
        // Another instance (New Window) may be reading it: replaced whole,
        // and only if it differs.
        if std::fs::read_to_string(&user_dirs).ok().as_deref() != Some(text) {
            let new = user_dirs.with_extension(format!("{}.new", std::process::id()));
            let written =
                std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, &user_dirs));
            if let Err(err) = written {
                log::warn!("failed to write {}: {err}", user_dirs.display());
            }
        }
    }
    seed_recents();
}

/// S6b: the marker of Recents having been turned back on, in Files' state.
const RECENTS_ON: &str = "s6b_recents_on";

/// Whether this is the first start to ask for `marker` (it is then made).
fn first_time(marker: &str) -> bool {
    let Some(state) = std::env::var_os("XDG_STATE_HOME") else { return false };
    let path = PathBuf::from(state).join(marker);
    if path.exists() {
        return false;
    }
    if let Err(err) = std::fs::write(&path, "") {
        log::warn!("failed to write {}: {err}", path.display());
        return false;
    }
    true
}

/// S6b: an empty recents list, so the first open has one to add to
/// (recently-used-xbel reads the file before it writes it; on Linux the
/// desktop makes it).
fn seed_recents() {
    let Some(path) = recently_used_xbel::dir() else { return };
    if path.exists() {
        return;
    }
    let empty = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
        <xbel version=\"1.0\" \
        xmlns:bookmark=\"http://www.freedesktop.org/standards/desktop-bookmarks\" \
        xmlns:mime=\"http://www.freedesktop.org/standards/shared-mime-info\"></xbel>\n";
    if let Err(err) = std::fs::write(&path, empty) {
        log::warn!("failed to write {}: {err}", path.display());
    }
}

/// Shown for `files/AppData` (S0 section 4.1). English until Epic N.
const APP_DATA_NAME: &str = "Application Data";

// --- S4: the app library, Open With and defaults ---------------------------
// (documentation/s4_file_associations.md section 4.5). `camellia_files` hands
// over every library snapshot and installs the two calls that leave the
// process; nothing here speaks FIDL.

/// The library in force, and a signal for each new one.
static LIBRARY: LazyLock<tokio::sync::watch::Sender<Arc<camellia_apps::Library>>> =
    LazyLock::new(|| tokio::sync::watch::Sender::new(Arc::default()));

/// The calls `camellia_files` installs: `open_with(app id, paths relative to
/// files/)`, `set_default(mime, app id)`, `new_window(place)`. They answer
/// later or not at all; failures are logged there.
pub struct Hooks {
    pub open_with: Box<dyn Fn(String, Vec<String>) + Send + Sync>,
    pub set_default: Box<dyn Fn(String, String) + Send + Sync>,
    pub new_window: Box<dyn Fn(String) + Send + Sync>,
}

static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// Called by `camellia_files` before `run()`.
pub fn set_hooks(hooks: Hooks) {
    let _ = HOOKS.set(hooks);
}

/// New Window: another instance of Files at `location` (upstream starts a
/// process with these as arguments). A search opens where it was made.
pub(crate) fn new_window(location: &Location) {
    let place = match location {
        Location::Desktop(path, ..)
        | Location::Path(path)
        | Location::Search(SearchLocation::Path(path), ..) => {
            url::Url::from_file_path(path).map(String::from).unwrap_or_default()
        }
        Location::Recents | Location::Search(SearchLocation::Recents, ..) => "recents:".into(),
        Location::Trash | Location::Search(SearchLocation::Trash, ..) => "trash:".into(),
        Location::Network(..) => String::new(),
    };
    match HOOKS.get() {
        Some(hooks) => (hooks.new_window)(place),
        None => log::warn!("no New Window"),
    }
}

/// The location `new_window` wrote, in the new instance.
pub(crate) fn place(url: &url::Url) -> Option<Location> {
    match url.scheme() {
        "recents" => Some(Location::Recents),
        "trash" => Some(Location::Trash),
        _ => url.to_file_path().ok().filter(|p| p.is_dir()).map(Location::Path),
    }
}

/// Called by `camellia_files` with every library snapshot (the first before
/// `run()`): app names for Application Data, apps, their types and the
/// user's defaults for Open With.
pub fn set_library(library: camellia_apps::Library) {
    LIBRARY.send_replace(Arc::new(library));
}

pub(crate) fn library() -> Arc<camellia_apps::Library> {
    LIBRARY.borrow().clone()
}

/// Reloads the mime-app cache whenever a new library arrives (on Linux:
/// `mime_app::watch` on the `.desktop` directories).
pub fn library_subscription() -> cosmic::iced::Subscription<crate::app::Message> {
    use cosmic::iced::futures::SinkExt;
    struct LibraryWatch;
    cosmic::iced::Subscription::run_with(std::any::TypeId::of::<LibraryWatch>(), |_| {
        cosmic::iced::stream::channel(1, |mut output: cosmic::iced::futures::channel::mpsc::Sender<crate::app::Message>| async move {
            let mut changes = LIBRARY.subscribe();
            while changes.changed().await.is_ok() {
                let _ = output.send(crate::app::Message::ReloadMimeAppCache).await;
            }
        })
    })
}

/// The program an app's Open With "command" names: `spawn` hands it to the
/// files service instead of starting a process.
const OPEN_WITH: &str = "camellia-open-with";

/// An app's `Exec` line: its id, then every selected path (`%F`).
pub(crate) fn open_with_exec(app_id: &str) -> String {
    format!("{OPEN_WITH} {app_id} %F")
}

/// `spawn_detached` on Fuchsia: there are no processes to start. Open With
/// goes to the files service; anything else (a terminal, an executable) is
/// unsupported.
pub fn spawn(command: &std::process::Command) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    if command.get_program() != OPEN_WITH {
        return Err(Error::new(ErrorKind::Unsupported, "no processes on Fuchsia"));
    }
    let mut args = command.get_args().map(|a| a.to_string_lossy().into_owned());
    let app_id = args.next().ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
    let paths = args
        .map(|a| {
            files_relative(Path::new(&a)).ok_or_else(|| {
                Error::new(ErrorKind::InvalidInput, format!("{a} is not in the user's files"))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let hooks = HOOKS.get().ok_or_else(|| Error::new(ErrorKind::NotConnected, "no Open With"))?;
    log::info!("S4: open {paths:?} with {app_id}");
    (hooks.open_with)(app_id, paths);
    Ok(())
}

/// S6d: the apps that open every one of these files (their types by
/// `camellia_mime`, the apps from the library, as Open With lists them): a
/// drag's hint, so a window of one of them shows the drag as accepted.
pub fn apps_opening(paths: &[String]) -> Vec<String> {
    let library = library();
    let mut common: Option<Vec<String>> = None;
    for path in paths {
        let mime = mime_for_path(Path::new(path), None, false);
        let parents = camellia_mime::parents(&mime);
        let parents: Vec<&str> = parents.iter().map(|m| m.essence_str()).collect();
        let ids: Vec<String> =
            library.handlers_for(mime.essence_str(), &parents).iter().map(|a| a.id.clone()).collect();
        common = Some(match common {
            None => ids,
            Some(prev) => prev.into_iter().filter(|id| ids.contains(id)).collect(),
        });
    }
    common.unwrap_or_default()
}

/// `MimeAppCache::set_default` on Fuchsia: the user's settings, not a
/// `mimeapps.list`.
pub fn set_default(mime: mime_guess::Mime, app_id: String) {
    match HOOKS.get() {
        Some(hooks) => (hooks.set_default)(mime.essence_str().to_string(), app_id),
        None => log::warn!("S4: no AssociationsManager; default for {mime} not set"),
    }
}

/// A path in Files (`/files/...`) as `OpenWith` takes it: relative to the
/// user's `files/`, normal components only.
pub(crate) fn files_relative(path: &Path) -> Option<String> {
    relative_to(&crate::home_dir(), path)
}

fn relative_to(files: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(files).ok()?;
    let mut out = Vec::new();
    for c in rest.components() {
        match c {
            std::path::Component::Normal(s) => out.push(s.to_str()?),
            _ => return None,
        }
    }
    (!out.is_empty()).then(|| out.join("/"))
}

/// `mime_icon::mime_for_path` on Fuchsia: a directory is one; a remote name
/// is judged by its name only (reading it would fetch it); a local file by
/// its name, then its content (`camellia_mime`).
pub fn mime_for_path(path: &Path, metadata: Option<&std::fs::Metadata>, remote: bool) -> mime_guess::Mime {
    if metadata.is_some_and(|m| m.is_dir()) || (metadata.is_none() && !remote && path.is_dir()) {
        return "inode/directory".parse().expect("a well-formed constant");
    }
    if remote {
        return mime_guess::from_path(path).first_or_octet_stream();
    }
    camellia_mime::detect(path)
}

/// `files/AppData`, where each app's visible folder is `<app id>` (S3.2a).
fn app_data() -> PathBuf {
    crate::home_dir().join("AppData")
}

/// What the user sees instead of an on-disk name: "Application Data", and an
/// app's name for its folder (its app id on disk). A folder whose app is not
/// in the library shows its app id.
pub fn display_name(path: &Path) -> Option<String> {
    if path == app_data() {
        return Some(APP_DATA_NAME.to_string());
    }
    if path.parent()? != app_data() {
        return None;
    }
    let id = path.file_name()?.to_str()?;
    library().by_id(id).map(|app| app.name.clone()).filter(|n| !n.is_empty())
}

// S3.2b: Application Data and the app folders in it are protected
// (s3_file_chooser.md section 4.11). An app finds its folder by name, so a
// renamed, moved or deleted app folder looks empty to the app; and a new entry
// directly in Application Data is a folder no app sees (or, named like an app
// id, the folder of an app installed later). Everything inside an app's
// folder stays editable. Enforced where every file operation starts
// (`refused`), and shown in the menus and shortcuts (`grey_out`, `refuses`).

/// Application Data itself or an app's folder in it.
pub fn protected(path: &Path) -> bool {
    path == app_data() || path.parent() == Some(app_data().as_path())
}

/// Whether nothing may be created in or moved into `dir`.
fn closed(dir: &Path) -> bool {
    dir == app_data()
}

/// Why `operation` is refused, if it is: the one check every file operation
/// passes (`App::operation`), whatever gesture asked for it.
pub fn refused(operation: &crate::operation::Operation) -> Option<&'static str> {
    use crate::operation::Operation;
    const MOVES: &str = "Application Data and app folders cannot be renamed, moved or deleted";
    const CLOSED: &str = "Nothing can be added to Application Data itself, only to an app's folder";
    let any = |paths: &[PathBuf]| paths.iter().any(|p| protected(p));
    match operation {
        Operation::Delete { paths } | Operation::Move { paths, .. } if any(paths) => Some(MOVES),
        Operation::PermanentlyDelete { paths } if any(paths) => Some(MOVES),
        Operation::Rename { from, .. } if protected(from) => Some(MOVES),
        Operation::SetPermissions { path, .. } if protected(path) => Some(MOVES),
        Operation::Move { to, .. }
        | Operation::Copy { to, .. }
        | Operation::Extract { to, .. }
            if closed(to) =>
        {
            Some(CLOSED)
        }
        Operation::NewFile { path } | Operation::NewFolder { path }
            if path.parent().is_some_and(closed) =>
        {
            Some(CLOSED)
        }
        Operation::Compress { to, .. } if to.parent().is_some_and(closed) => Some(CLOSED),
        _ => None,
    }
}

/// The selection would be renamed, moved or deleted.
fn moves(action: crate::app::Action) -> bool {
    use crate::app::Action;
    matches!(
        action,
        Action::Rename | Action::Cut | Action::MoveTo | Action::Delete | Action::PermanentlyDelete
    )
}

/// Something would be added to the current folder.
fn adds(action: crate::app::Action) -> bool {
    use crate::app::Action;
    matches!(
        action,
        Action::NewFolder | Action::NewFile | Action::Paste | Action::Compress | Action::ExtractHere
    )
}

fn selection_protected(tab: &crate::tab::Tab) -> bool {
    tab.selected_locations()
        .into_iter()
        .filter_map(Location::into_path_opt)
        .any(|p| protected(&p))
}

fn in_closed(tab: &crate::tab::Tab) -> bool {
    tab.location.path_opt().is_some_and(|p| closed(p))
}

fn disallowed(action: crate::app::Action, tab: &crate::tab::Tab) -> bool {
    (moves(action) && selection_protected(tab)) || (adds(action) && in_closed(tab))
}

/// Greys the entries a protected selection or Application Data refuses.
pub fn grey_out<A: cosmic::widget::menu::action::MenuAction>(
    items: &mut [cosmic::widget::menu::Item<A, String>],
    tab: &crate::tab::Tab,
    action_of: impl Fn(&A) -> crate::app::Action,
) {
    use cosmic::widget::menu::Item;
    for item in items.iter_mut() {
        if let Item::Button(_, _, action) = item
            && disallowed(action_of(action), tab)
            && let Item::Button(label, icon, action) = std::mem::replace(item, Item::Divider)
        {
            *item = Item::ButtonDisabled(label, icon, action);
        }
    }
}

/// `grey_out` for the menu bar, over the active tab.
pub fn grey_out_bar(
    tab_opt: Option<&crate::tab::Tab>,
    mut menus: Vec<(String, Vec<cosmic::widget::menu::Item<crate::app::Action, String>>)>,
) -> Vec<(String, Vec<cosmic::widget::menu::Item<crate::app::Action, String>>)> {
    if let Some(tab) = tab_opt {
        for (_, items) in &mut menus {
            grey_out(items, tab, |action| *action);
        }
    }
    menus
}

/// The tab a shortcut or menu message acts on, for the messages a protected
/// selection or Application Data refuses; `None` for any other message.
pub fn guarded(message: &crate::app::Message) -> Option<Option<cosmic::widget::segmented_button::Entity>> {
    use crate::app::Message;
    match message {
        Message::Cut(entity)
        | Message::Delete(entity)
        | Message::MoveTo(entity)
        | Message::PermanentlyDelete(entity)
        | Message::Rename(entity)
        | Message::NewItem(entity, _)
        | Message::Paste(entity) => Some(*entity),
        _ => None,
    }
}

/// Whether `message`, acting on `tab`, is refused: a shortcut does nothing
/// where its menu entry is greyed.
pub fn refuses(message: &crate::app::Message, tab: &crate::tab::Tab) -> bool {
    use crate::app::{Action, Message};
    let action = match message {
        Message::Cut(_) => Action::Cut,
        Message::Delete(_) => Action::Delete,
        Message::MoveTo(_) => Action::MoveTo,
        Message::PermanentlyDelete(_) => Action::PermanentlyDelete,
        Message::Rename(_) => Action::Rename,
        Message::NewItem(_, true) => Action::NewFolder,
        Message::NewItem(_, false) => Action::NewFile,
        Message::Paste(_) => Action::Paste,
        _ => return false,
    };
    let refused = disallowed(action, tab);
    if refused {
        log::info!("S3.2b: {action:?} refused in Application Data");
    }
    refused
}

// S3.4: the picker's dialog shows only the folders its request brought
// (s3_file_chooser.md section 4.12). Each place is bound at its own path in
// the picker's namespace; a dialog's tab is confined to its own places
// (`Tab::roots`, checked in `Tab::change_location`), so two dialogs in one
// picker never see each other's.

/// One folder a picker dialog may show: where it is bound, and its name in
/// the sidebar and the path bar.
#[derive(Clone, Debug)]
pub struct Place {
    pub path: PathBuf,
    pub label: String,
}

fn place_labels() -> &'static std::sync::Mutex<HashMap<PathBuf, String>> {
    static LABELS: OnceLock<std::sync::Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    LABELS.get_or_init(Default::default)
}

/// Names `places` in the path bar, which stops at a place as it stops at Home.
/// The picker calls it before opening a dialog over them.
pub fn register_places(places: &[Place]) {
    let mut labels = place_labels().lock().unwrap();
    for place in places {
        labels.insert(place.path.clone(), place.label.clone());
    }
}

/// Undoes `register_places` once the dialog is gone.
pub fn forget_places(places: &[Place]) {
    let mut labels = place_labels().lock().unwrap();
    for place in places {
        labels.remove(&place.path);
    }
}

/// A place's label, for the path bar.
pub fn place_label(path: &Path) -> Option<String> {
    let path = path.components().collect::<PathBuf>();
    place_labels().lock().unwrap().get(&path).cloned()
}

/// Whether a tab confined to `roots` may show `location`: anything, with no
/// roots; else a path inside one of them, with no `.` or `..` (fdio resolves
/// those by name, so a path that starts inside a place could leave it).
pub fn within(roots: &[PathBuf], location: &Location) -> bool {
    if roots.is_empty() {
        return true;
    }
    let Some(path) = location.path_opt() else {
        log::info!("S3.4: refused a location outside the request's places: {location:?}");
        return false;
    };
    let lexical = path.components().all(|c| {
        matches!(c, std::path::Component::RootDir | std::path::Component::Normal(_))
    });
    let inside = lexical && roots.iter().any(|root| path.starts_with(root));
    if !inside {
        log::info!("S3.4: refused a location outside the request's places");
        log::debug!("S3.4: refused {}", path.display());
    }
    inside
}

/// The sidebar of a picker dialog: its places, in the request's order.
pub fn places_nav(places: &[Place]) -> Option<cosmic::widget::segmented_button::SingleSelectModel> {
    if places.is_empty() {
        return None;
    }
    let mut model = cosmic::widget::segmented_button::ModelBuilder::default();
    for place in places {
        let path = place.path.clone();
        let label = place.label.clone();
        model = model.insert(move |b| {
            b.text(label)
                .icon(
                    cosmic::widget::icon::icon(crate::tab::folder_icon_symbolic(&path, 16))
                        .size(16),
                )
                .data(Location::Path(path))
        });
    }
    Some(model.build())
}

#[cfg(test)]
mod picker_tests {
    use super::*;

    fn roots() -> Vec<PathBuf> {
        vec![PathBuf::from("/request/1/documents"), PathBuf::from("/request/1/music")]
    }

    #[test]
    fn a_tab_stays_inside_its_places() {
        let ok = |p: &str| within(&roots(), &Location::Path(PathBuf::from(p)));
        assert!(ok("/request/1/documents"));
        assert!(ok("/request/1/documents/letters/"));
        assert!(ok("/request/1/music/a"));
        assert!(!ok("/request/1"), "above the places");
        assert!(!ok("/request/2/documents"), "another request's place");
        assert!(!ok("/request/1/documents/../../2/documents"), "out by name");
        assert!(!ok("/request/1/documents2"), "a sibling with the same prefix");
        assert!(!within(&roots(), &Location::Recents));
        assert!(within(&[], &Location::Path(PathBuf::from("/files"))), "no roots: Files");
    }

    #[test]
    fn a_place_names_itself_in_the_path_bar() {
        let places = vec![Place { path: "/request/7/documents".into(), label: "Hello".into() }];
        register_places(&places);
        assert_eq!(place_label(Path::new("/request/7/documents/")).as_deref(), Some("Hello"));
        assert_eq!(place_label(Path::new("/request/7")), None);
        forget_places(&places);
        assert_eq!(place_label(Path::new("/request/7/documents")), None);
    }
}

#[cfg(test)]
mod open_with_tests {
    use super::*;

    #[test]
    fn a_path_in_files_is_relative_to_files() {
        // Files' home is the user's files (`HOME=/files` in its manifest).
        let files = Path::new("/files");
        let rel = |p: &str| relative_to(files, Path::new(p));
        assert_eq!(rel("/files/Notes/hello.txt").as_deref(), Some("Notes/hello.txt"));
        assert_eq!(
            rel("/files/AppData/org.camelliadesktop.Edit/a.txt").as_deref(),
            Some("AppData/org.camelliadesktop.Edit/a.txt")
        );
        assert_eq!(rel("/files"), None);
        assert_eq!(rel("/documents/a.txt"), None);
        assert_eq!(rel("/files/Notes/../../etc"), None);
    }

    #[test]
    fn only_open_with_runs() {
        let mut other = std::process::Command::new("cosmic-term");
        other.arg("x");
        assert_eq!(spawn(&other).unwrap_err().kind(), std::io::ErrorKind::Unsupported);
        // Open With names an app.
        let nobody = std::process::Command::new(OPEN_WITH);
        assert_eq!(spawn(&nobody).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn the_exec_line_names_the_app_and_takes_every_path() {
        let commands = crate::mime_app::exec_to_command(
            &open_with_exec("org.camelliadesktop.Edit"),
            "Text Editor",
            None,
            &["/files/a.txt", "/files/b.txt"],
        )
        .unwrap();
        assert_eq!(commands.len(), 1);
        let args: Vec<_> = commands[0].get_args().collect();
        assert_eq!(commands[0].get_program(), OPEN_WITH);
        assert_eq!(args, ["org.camelliadesktop.Edit", "/files/a.txt", "/files/b.txt"]);
    }

    #[test]
    fn the_cache_follows_the_library() {
        let (library, _) = camellia_apps::parse(
            r#"(apps: [
                (id: "org.camelliadesktop.Edit", name: "Text Editor", url: "x#meta/e.cm",
                 mime_types: ["text/plain", "text/*"]),
                (id: "org.camelliadesktop.CosmicHello", name: "Hello", url: "x#meta/h.cm",
                 mime_types: ["text/plain"]),
                (id: "org.camelliadesktop.Hidden", url: "x#meta/x.cm", hidden: true,
                 mime_types: ["text/plain"]),
                (id: "org.camelliadesktop.Files", name: "Files", url: "x#meta/f.cm"),
            ], default_apps: {"text/plain": "org.camelliadesktop.CosmicHello"})"#,
        );
        set_library(library);
        let cache = crate::mime_app::MimeAppCache::new();
        let ids = |m: &str| -> Vec<String> {
            cache.get(&m.parse().unwrap()).iter().map(|a| a.id.clone()).collect()
        };
        // The user's default first; hidden apps never.
        assert_eq!(ids("text/plain"), ["org.camelliadesktop.CosmicHello", "org.camelliadesktop.Edit"]);
        assert!(cache.get(&"text/plain".parse().unwrap())[0].is_default(&"text/plain".parse().unwrap()));
        // A family declaration answers for its family.
        assert_eq!(ids("text/x-rust"), ["org.camelliadesktop.Edit"]);
        assert!(ids("image/png").is_empty());
        assert_eq!(cache.apps().len(), 3);
        // An app that takes no documents is never offered, even among the
        // other apps.
        let offered: Vec<String> = cache
            .get_apps_for_mime(&"image/png".parse().unwrap(), true)
            .into_iter()
            .map(|(a, _)| a.id.clone())
            .collect();
        assert_eq!(offered, ["org.camelliadesktop.CosmicHello", "org.camelliadesktop.Edit"]);
    }
}
