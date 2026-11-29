// Camellia (S6a, //src/camellia/documentation/s6_trash_recents_dnd.md
// section 4.1): the Trash on Fuchsia. The files service keeps it, outside
// the user's files; `camellia_files` installs a `Backend` that speaks
// `camellia.files.Trash`, and this file maps it onto the `trash` crate's
// types the rest of the app already uses. A trashed item's id is its path
// in the service's read-only view, `/trash/<id>`, so opening a trashed
// folder or previewing a file works as upstream's paths do.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};

/// Where Files sees the Trash's items (read-only).
pub const VIEW: &str = "/trash";
/// Where Files sees the user's files.
const FILES: &str = "/files";

/// One item, as the files service describes it. `original` is relative to
/// the user's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub original: String,
    pub deleted_at: i64,
    pub is_dir: bool,
    pub size: u64,
}

/// `camellia.files.Trash`, installed by `camellia_files`. Called from
/// operations' blocking tasks, never the UI thread. Paths are relative to
/// the user's files; each multi-item call answers per item.
pub trait Backend: Send + Sync {
    fn trash(&self, paths: Vec<String>) -> Result<Vec<Result<String, String>>, String>;
    fn list(&self) -> Result<Vec<Record>, String>;
    fn restore(&self, ids: Vec<String>) -> Result<Vec<Result<(), String>>, String>;
    fn delete(&self, ids: Vec<String>) -> Result<Vec<Result<(), String>>, String>;
    fn empty(&self) -> Result<(), String>;
}

static BACKEND: OnceLock<Box<dyn Backend>> = OnceLock::new();

/// Called by `camellia_files` before `run()`.
pub fn set_backend(backend: Box<dyn Backend>) {
    let _ = BACKEND.set(backend);
}

fn backend() -> Result<&'static dyn Backend, trash::Error> {
    BACKEND.get().map(|b| b.as_ref()).ok_or_else(|| unknown("the Trash is not available"))
}

fn unknown(description: impl Into<String>) -> trash::Error {
    trash::Error::Unknown { description: description.into() }
}

/// The number of items, kept by `camellia_files` from the service's
/// `WatchCount`, and a signal for each change (the sidebar's icon and an
/// open Trash tab follow it).
static COUNT: LazyLock<tokio::sync::watch::Sender<u64>> =
    LazyLock::new(|| tokio::sync::watch::Sender::new(0));

/// Called by `camellia_files` with every count.
pub fn set_count(count: u64) {
    COUNT.send_replace(count);
}

pub fn count() -> u64 {
    *COUNT.borrow()
}

/// Rescans the Trash whenever its count changes (on Linux: a `notify`
/// watcher on the trash folders).
pub fn subscription() -> cosmic::iced::Subscription<crate::app::Message> {
    use cosmic::iced::futures::SinkExt;
    struct TrashWatch;
    cosmic::iced::Subscription::run_with(std::any::TypeId::of::<TrashWatch>(), |_| {
        cosmic::iced::stream::channel(
            1,
            |mut output: cosmic::iced::futures::channel::mpsc::Sender<crate::app::Message>| async move {
                let mut changes = COUNT.subscribe();
                while changes.changed().await.is_ok() {
                    let _ = output.send(crate::app::Message::RescanTrash).await;
                }
            },
        )
    })
}

/// Each listed item's original path, by its id, for the items inside a
/// trashed folder (upstream reads them from the `.trashinfo`).
static ORIGINALS: LazyLock<Mutex<HashMap<String, PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn files_path(relative: &str) -> PathBuf {
    Path::new(FILES).join(relative)
}

/// A path under `/files` as the service takes it.
fn relative(path: &Path) -> Option<String> {
    crate::fuchsia::files_relative(path)
}

/// The service's id of an item, from its path in the view; `None` for
/// anything that is not a top-level item (something inside a trashed
/// folder).
fn id_of(path: &Path) -> Option<String> {
    let rest = path.strip_prefix(VIEW).ok()?;
    let mut parts = rest.components();
    let id = parts.next()?.as_os_str().to_str()?.to_string();
    parts.next().is_none().then_some(id)
}

/// The `trash` crate's item for a record.
pub fn item(record: &Record) -> trash::TrashItem {
    let original = files_path(&record.original);
    trash::TrashItem {
        id: OsString::from(format!("{VIEW}/{}", record.id)),
        name: OsString::from(&record.name),
        original_parent: original.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(FILES)),
        time_deleted: record.deleted_at,
    }
}

pub fn metadata(record: &Record) -> trash::TrashItemMetadata {
    trash::TrashItemMetadata {
        size: if record.is_dir {
            trash::TrashItemSize::Entries(record.size as usize)
        } else {
            trash::TrashItemSize::Bytes(record.size)
        },
    }
}

/// Every item, newest first; remembers their original paths.
pub fn list() -> Result<Vec<Record>, trash::Error> {
    let records = backend()?.list().map_err(unknown)?;
    let mut originals = ORIGINALS.lock().unwrap();
    originals.clear();
    for r in &records {
        originals.insert(r.id.clone(), files_path(&r.original));
    }
    Ok(records)
}

/// Whether `path` is in the Trash's view.
pub fn is_trash_path(path: &Path) -> bool {
    path.starts_with(VIEW)
}

/// Where something inside a trashed folder came from.
pub fn original_path_for_trash_child(path: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(VIEW).ok()?;
    let mut parts = rest.components();
    let id = parts.next()?.as_os_str().to_str()?;
    let original = ORIGINALS.lock().unwrap().get(id)?.clone();
    Some(original.join(parts.as_path()))
}

/// Upstream's `trash::delete`: one item into the Trash.
pub fn delete(path: &Path) -> Result<(), trash::Error> {
    let relative = relative(path).ok_or_else(|| unknown(format!("{} is not in your files", path.display())))?;
    match backend()?.trash(vec![relative]).map_err(unknown)?.pop() {
        Some(Ok(_)) => Ok(()),
        Some(Err(e)) => Err(unknown(format!("{}: {e}", path.display()))),
        None => Err(unknown("the Trash did not answer")),
    }
}

/// The ids of top-level items; an item inside a trashed folder cannot be
/// handled on its own.
fn ids(items: &[trash::TrashItem], what: &str) -> Result<Vec<String>, trash::Error> {
    items
        .iter()
        .map(|item| {
            id_of(Path::new(&item.id)).ok_or_else(|| {
                unknown(format!(
                    "{} is inside a folder in the Trash: {what} the folder",
                    item.name.to_string_lossy()
                ))
            })
        })
        .collect()
}

fn first_error(results: Vec<Result<(), String>>) -> Result<(), trash::Error> {
    results.into_iter().collect::<Result<Vec<()>, String>>().map(|_| ()).map_err(unknown)
}

/// Upstream's `trash::os_limited::restore_all`.
pub fn restore_all(items: Vec<trash::TrashItem>) -> Result<(), trash::Error> {
    let ids = ids(&items, "restore")?;
    first_error(backend()?.restore(ids).map_err(unknown)?)
}

/// Upstream's `trash::os_limited::purge_all`.
pub fn purge_all(items: Vec<trash::TrashItem>) -> Result<(), trash::Error> {
    let ids = ids(&items, "delete")?;
    first_error(backend()?.delete(ids).map_err(unknown)?)
}

pub fn empty() -> Result<(), trash::Error> {
    backend()?.empty().map_err(unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            id: "0001-1".into(),
            name: "a song.mp3".into(),
            original: "Music/Albums/a song.mp3".into(),
            deleted_at: 1_800_000_000,
            is_dir: false,
            size: 42,
        }
    }

    #[test]
    fn a_record_becomes_an_item_at_its_view_path() {
        let item = item(&record());
        assert_eq!(item.id, OsString::from("/trash/0001-1"));
        assert_eq!(item.original_path(), PathBuf::from("/files/Music/Albums/a song.mp3"));
        assert_eq!(crate::trash::trash_item_path(&item), Some(PathBuf::from("/trash/0001-1")));
        assert!(matches!(metadata(&record()).size, trash::TrashItemSize::Bytes(42)));
        let dir = Record { is_dir: true, size: 3, ..record() };
        assert!(matches!(metadata(&dir).size, trash::TrashItemSize::Entries(3)));
    }

    #[test]
    fn only_top_level_items_have_ids() {
        assert_eq!(id_of(Path::new("/trash/0001-1")).as_deref(), Some("0001-1"));
        assert_eq!(id_of(Path::new("/trash/0001-1/inside.txt")), None);
        assert_eq!(id_of(Path::new("/files/Music")), None);
        assert_eq!(id_of(Path::new("/trash")), None);
    }

    #[test]
    fn a_child_of_a_trashed_folder_knows_where_it_came_from() {
        ORIGINALS.lock().unwrap().insert("0002-1".into(), PathBuf::from("/files/Notes"));
        assert_eq!(
            original_path_for_trash_child(Path::new("/trash/0002-1/sub/x.txt")),
            Some(PathBuf::from("/files/Notes/sub/x.txt"))
        );
        assert!(is_trash_path(Path::new("/trash/0002-1/sub")));
        assert!(!is_trash_path(Path::new("/files/trash")));
    }
}
