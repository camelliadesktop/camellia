// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! S3.5: the file chooser on the app side (s3_file_chooser.md §4.13).
//!
//! libcosmic's `cosmic::dialog::file_chooser` on Fuchsia hands each request
//! to the function this module installs (`set_chooser`). It runs on the FIDL
//! worker: the asking window's `ViewRef` as the parent, the app's own folders
//! from its namespace as the places, a fresh `camellia.files.FileChooser`
//! connection per request, and the picks turned back into `file://` URLs in
//! this namespace. Nothing is granted: every URL names a file the app could
//! already open.

use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

use cosmic::dialog::file_chooser::fuchsia::{Answer, Kind, Request};
use cosmic::dialog::file_chooser::{DialogError, Error, FileFilter};
use fidl_camellia_files as ffiles;
use futures::channel::oneshot;
use url::Url;

/// One folder an app can reach, as its namespace has it (S1,
/// `user_files.shard.cml`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mount {
    id: &'static str,
    path: &'static str,
    label: &'static str,
    writable: bool,
}

/// The app's own folder first: the dialog opens in the first place.
const MOUNTS: [Mount; 4] = [
    Mount { id: ffiles::PLACE_DOCUMENTS, path: "/documents", label: "Documents", writable: true },
    Mount { id: ffiles::PLACE_MUSIC, path: "/media/Music", label: "Music", writable: false },
    Mount {
        id: ffiles::PLACE_PICTURES,
        path: "/media/Pictures",
        label: "Pictures",
        writable: false,
    },
    Mount { id: ffiles::PLACE_VIDEOS, path: "/media/Videos", label: "Videos", writable: false },
];

fn mount(id: &str) -> Option<&'static Mount> {
    MOUNTS.iter().find(|m| m.id == id)
}

/// The window that last reported focus (`WatchFocused`); 0 for none yet.
static FOCUSED: AtomicU64 = AtomicU64::new(0);

/// Called by the focus pump when a window gains focus.
pub(crate) fn note_focused(koid: u64) {
    FOCUSED.store(koid, Ordering::Relaxed);
}

/// B36: the window that last reported focus (0 for none yet).
pub(crate) fn focused_koid() -> u64 {
    FOCUSED.load(Ordering::Relaxed)
}

/// Which window a dialog belongs to: the focused one if it can have a
/// dialog, else the main window. Chosen by the worker's loop, which owns the
/// window table (`RuntimeMessage::DialogParent`).
pub(crate) fn parent_koid(can_parent: impl Fn(u64) -> bool, main: u64) -> Option<u64> {
    let focused = FOCUSED.load(Ordering::Relaxed);
    [focused, main].into_iter().find(|&koid| koid != 0 && can_parent(koid))
}

/// Install libcosmic's chooser. Once, at bootstrap.
pub(crate) fn install() {
    cosmic::dialog::file_chooser::fuchsia::set_chooser(Box::new(|request| -> Answer {
        Box::pin(ask(request))
    }));
}

/// From iced's executor: run the request on the worker and wait for it.
async fn ask(request: Request) -> Result<Vec<Url>, Error> {
    let (tx, rx) = oneshot::channel();
    crate::shell::run_on_worker(move || async move {
        let _ = tx.send(on_worker(request).await);
    })
    .map_err(|e| Error::Open(DialogError(e)))?;
    rx.await.unwrap_or_else(|_| Err(Error::Response(DialogError("the runtime went away".into()))))
}

fn open_error(why: impl Into<String>) -> Error {
    Error::Open(DialogError(why.into()))
}

async fn on_worker(request: Request) -> Result<Vec<Url>, Error> {
    let save = matches!(request.kind, Kind::Save { .. });
    let parent =
        dialog_parent().await.ok_or_else(|| open_error("no window to attach a dialog to"))?;
    let places = places(save);
    if places.is_empty() {
        return Err(open_error("this app has no folder to offer"));
    }
    let sent: Vec<&'static Mount> =
        places.iter().filter_map(|p| p.id.as_deref().and_then(mount)).collect();
    let directory = request.directory.as_deref().and_then(|d| picked_for(d, &sent));
    let filters = request.filters.iter().map(filter).collect::<Vec<_>>();
    let current_filter = request.current_filter.and_then(|i| u32::try_from(i).ok());
    let title = Some(request.title).filter(|t| !t.is_empty());

    let chooser = fuchsia_component::client::connect_to_protocol::<ffiles::FileChooserMarker>()
        .map_err(|e| open_error(format!("no file chooser: {e}")))?;
    let picked = match request.kind {
        Kind::Open { folders, multiple } => chooser
            .open(ffiles::FileChooserOpenRequest {
                parent: Some(parent),
                places: Some(places),
                kind: Some(open_kind(folders, multiple)),
                title,
                accept_label: request.accept_label,
                filters: Some(filters),
                current_filter,
                directory,
                ..Default::default()
            })
            .await
            .map_err(lost)?,
        Kind::Save { file_name } => chooser
            .save(ffiles::FileChooserSaveRequest {
                parent: Some(parent),
                places: Some(places),
                title,
                accept_label: request.accept_label,
                suggested_name: file_name,
                filters: Some(filters),
                current_filter,
                directory,
                ..Default::default()
            })
            .await
            .map_err(lost)?
            .map(|picked| vec![picked]),
    }
    .map_err(chooser_error)?;
    log::info!("S3.5: the chooser answered {} pick(s)", picked.len());
    picked.iter().map(|p| url_for(p, &sent)).collect()
}

/// The picker went away mid-request (§4.9: not a cancel, not a hang).
fn lost(e: fidl::Error) -> Error {
    log::warn!("S3.5: the file chooser went away: {e}");
    Error::Response(DialogError(format!("the file chooser went away: {e}")))
}

fn chooser_error(e: ffiles::ChooserError) -> Error {
    match e {
        ffiles::ChooserError::Cancelled => Error::Cancelled,
        other => {
            log::info!("S3.5: the chooser refused: {other:?}");
            open_error(format!("the file chooser refused: {other:?}"))
        }
    }
}

fn open_kind(folders: bool, multiple: bool) -> ffiles::OpenKind {
    match (folders, multiple) {
        (false, false) => ffiles::OpenKind::File,
        (false, true) => ffiles::OpenKind::Files,
        (true, false) => ffiles::OpenKind::Folder,
        (true, true) => ffiles::OpenKind::Folders,
    }
}

fn filter(f: &FileFilter) -> ffiles::FileFilter {
    ffiles::FileFilter {
        name: Some(f.label().to_owned()),
        globs: Some(f.globs().to_vec()),
        mime_types: Some(f.mimetypes().to_vec()),
        ..Default::default()
    }
}

async fn dialog_parent() -> Option<fidl_fuchsia_ui_views::ViewRef> {
    let (reply, answer) = oneshot::channel();
    crate::shell::send(crate::window_loop::RuntimeMessage::DialogParent { reply }).ok()?;
    answer.await.ok().flatten()
}

/// The app's folders, opened from its namespace. A media folder the app was
/// not given (an optional route) is left out; `Save` sends only writable
/// ones.
fn places(save: bool) -> Vec<ffiles::Place> {
    MOUNTS
        .iter()
        .filter(|m| m.writable || !save)
        .filter(|m| Path::new(m.path).is_dir())
        .filter_map(|m| {
            let rights = if m.writable {
                fuchsia_fs::PERM_READABLE | fuchsia_fs::PERM_WRITABLE
            } else {
                fuchsia_fs::PERM_READABLE
            };
            let directory = fuchsia_fs::directory::open_in_namespace(m.path, rights)
                .map_err(|e| log::warn!("S3.5: opening {}: {e:?}", m.path))
                .ok()?;
            Some(ffiles::Place {
                id: Some(m.id.into()),
                label: Some(m.label.into()),
                directory: Some(fidl::endpoints::Proxy::into_client_end(directory).ok()?),
                writable: Some(m.writable),
                ..Default::default()
            })
        })
        .collect()
}

/// A start folder, if it lies inside one of the places sent.
fn picked_for(directory: &Path, sent: &[&Mount]) -> Option<ffiles::Picked> {
    sent.iter().find_map(|m| {
        let rest = directory.strip_prefix(m.path).ok()?;
        if !rest.components().all(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
        Some(ffiles::Picked { place: m.id.into(), path: rest.to_str()?.to_owned() })
    })
}

/// `file:///<mount>/<path>`, each segment percent-encoded. A place this
/// request did not send, or a path that is not plain, is the picker's error.
fn url_for(picked: &ffiles::Picked, sent: &[&Mount]) -> Result<Url, Error> {
    let bad =
        || Error::Response(DialogError(format!("an answer outside this request: {picked:?}")));
    let m = sent.iter().find(|m| m.id == picked.place).ok_or_else(bad)?;
    let rest = Path::new(&picked.path);
    if !rest.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(bad());
    }
    let mut url = Url::parse("file:///").map_err(|_| bad())?;
    {
        let mut segments = url.path_segments_mut().map_err(|_| bad())?;
        segments.pop_if_empty();
        segments.extend(m.path.trim_start_matches('/').split('/'));
        for c in rest.components() {
            segments.push(c.as_os_str().to_str().ok_or_else(bad)?);
        }
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(place: &str, path: &str) -> ffiles::Picked {
        ffiles::Picked { place: place.into(), path: path.into() }
    }

    fn all() -> Vec<&'static Mount> {
        MOUNTS.iter().collect()
    }

    #[test]
    fn picks_become_urls_in_this_namespace() {
        let url = url_for(&picked("documents", "letters/june 1.txt"), &all()).unwrap();
        assert_eq!(url.as_str(), "file:///documents/letters/june%201.txt");
        assert_eq!(url.to_file_path().unwrap(), Path::new("/documents/letters/june 1.txt"));
        let url = url_for(&picked("music", "a#b.ogg"), &all()).unwrap();
        assert_eq!(url.as_str(), "file:///media/Music/a%23b.ogg");
        // The place itself.
        assert_eq!(
            url_for(&picked("pictures", ""), &all()).unwrap().as_str(),
            "file:///media/Pictures"
        );
    }

    #[test]
    fn an_answer_outside_the_request_is_refused() {
        let documents_only = vec![mount("documents").unwrap()];
        assert!(matches!(
            url_for(&picked("music", "a.ogg"), &documents_only),
            Err(Error::Response(_))
        ));
        assert!(url_for(&picked("elsewhere", "a"), &all()).is_err());
        assert!(url_for(&picked("documents", "../data/secret"), &all()).is_err());
        assert!(url_for(&picked("documents", "/etc/passwd"), &all()).is_err());
    }

    #[test]
    fn a_start_folder_is_sent_only_inside_a_place() {
        let start = picked_for(Path::new("/documents/letters"), &all()).unwrap();
        assert_eq!((start.place.as_str(), start.path.as_str()), ("documents", "letters"));
        let start = picked_for(Path::new("/media/Videos"), &all()).unwrap();
        assert_eq!((start.place.as_str(), start.path.as_str()), ("videos", ""));
        assert!(picked_for(Path::new("/data"), &all()).is_none());
        assert!(picked_for(Path::new("/documents/../data"), &all()).is_none());
        assert!(picked_for(Path::new("/media/Music"), &[mount("documents").unwrap()]).is_none());
    }

    #[test]
    fn errors_map_onto_libcosmics() {
        assert!(matches!(chooser_error(ffiles::ChooserError::Cancelled), Error::Cancelled));
        assert!(matches!(chooser_error(ffiles::ChooserError::Busy), Error::Open(_)));
        assert!(matches!(chooser_error(ffiles::ChooserError::Invalid), Error::Open(_)));
        assert!(matches!(lost(fidl::Error::InvalidHeader), Error::Response(_)));
    }

    #[test]
    fn kinds_and_filters_map_to_fidl() {
        assert_eq!(open_kind(false, false), ffiles::OpenKind::File);
        assert_eq!(open_kind(true, true), ffiles::OpenKind::Folders);
        let f = filter(&FileFilter::new("Text").glob("*.txt").mimetype("text/plain"));
        assert_eq!(f.name.as_deref(), Some("Text"));
        assert_eq!(f.globs, Some(vec!["*.txt".to_string()]));
        assert_eq!(f.mime_types, Some(vec!["text/plain".to_string()]));
    }

    #[test]
    fn the_parent_is_the_focused_window_else_the_main_one() {
        FOCUSED.store(0, Ordering::Relaxed);
        assert_eq!(parent_koid(|_| true, 7), Some(7));
        note_focused(9);
        assert_eq!(parent_koid(|_| true, 7), Some(9));
        // A focused popup or dialog cannot have one: the main window does.
        assert_eq!(parent_koid(|k| k == 7, 7), Some(7));
        // A windowless process with nothing focused has no parent.
        FOCUSED.store(0, Ordering::Relaxed);
        assert_eq!(parent_koid(|_| true, 0), None);
    }
}
