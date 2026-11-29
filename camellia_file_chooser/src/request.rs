// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! The pure half of a request (s3_file_chooser.md section 4.12): what a
//! request may ask for, where its places are bound, and how a path the
//! dialog chose becomes an answer. No Fuchsia, no toolkit: unit-tested here.

use std::path::{Component, Path, PathBuf};

use fidl_camellia_files as ffiles;

/// The longest place id the protocol carries (`Place.id`, `string:32`).
const MAX_ID: usize = 32;

/// One place of a request, once checked: where it is bound in the picker's
/// namespace, and what the dialog calls it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bound {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    pub writable: bool,
}

/// A place as it arrived, before its directory is bound.
pub struct Offered<D> {
    pub id: Option<String>,
    pub label: Option<String>,
    pub writable: Option<bool>,
    pub directory: Option<D>,
}

/// Whether `id` can name a place: what a runtime sends ("documents",
/// "music") and nothing that could be a path.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Checks a request's places and decides where each is bound:
/// `/request/<n>/<id>`. `Save` keeps only writable places. Refused
/// (`INVALID`) when no place survives, or a place has no directory, a bad id
/// or the id of another.
pub fn places<D>(
    n: u64,
    offered: Vec<Offered<D>>,
    save: bool,
) -> Result<Vec<(Bound, D)>, ffiles::ChooserError> {
    let mut bound: Vec<(Bound, D)> = Vec::new();
    for place in offered {
        let (Some(id), Some(directory)) = (place.id, place.directory) else {
            log::info!("S3.4: a place without an id or a directory");
            return Err(ffiles::ChooserError::Invalid);
        };
        if !valid_id(&id) || bound.iter().any(|(b, _)| b.id == id) {
            log::info!("S3.4: a bad or repeated place id");
            return Err(ffiles::ChooserError::Invalid);
        }
        let writable = place.writable.unwrap_or(false);
        if save && !writable {
            continue;
        }
        let label = place.label.filter(|l| !l.trim().is_empty()).unwrap_or_else(|| id.clone());
        let path = PathBuf::from(format!("/request/{n}/{id}"));
        bound.push((Bound { id, label, path, writable }, directory));
    }
    if bound.is_empty() {
        log::info!("S3.4: no usable place (save: {save})");
        return Err(ffiles::ChooserError::Invalid);
    }
    Ok(bound)
}

/// Only normal components: no root, `.` or `..`.
fn relative(path: &Path) -> bool {
    path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Where the dialog opens: the request's `directory` when it names a folder
/// inside one of its places, else the first place.
pub fn start(places: &[Bound], directory: Option<&ffiles::Picked>) -> PathBuf {
    let inside = directory.and_then(|d| {
        let place = places.iter().find(|p| p.id == d.place)?;
        let rel = Path::new(&d.path);
        relative(rel).then(|| place.path.join(rel))
    });
    inside.unwrap_or_else(|| places[0].path.clone())
}

/// What the dialog chose, as the app will see it: a place and a path
/// relative to it. `None` for a path outside **this request's** places (the
/// dialog's confinement makes that a bug, not a user's choice), one that
/// leaves its place by name, or a save into a read-only place.
pub fn answer(places: &[Bound], chosen: &Path, save: bool) -> Option<ffiles::Picked> {
    let place = places.iter().find(|p| chosen.starts_with(&p.path))?;
    let rel = chosen.strip_prefix(&place.path).ok()?;
    if !relative(rel) || (save && !place.writable) || (save && rel.as_os_str().is_empty()) {
        return None;
    }
    Some(ffiles::Picked { place: place.id.clone(), path: rel.to_str()?.to_string() })
}

/// S3.5: label the app's own folder with the app's name, as Files does in
/// Application Data; the media folders keep theirs.
pub fn name_app_folder(places: &mut [Bound], name: &str) {
    for place in places.iter_mut().filter(|p| p.id == ffiles::PLACE_DOCUMENTS) {
        place.label = name.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(id: &str, writable: bool) -> Offered<()> {
        Offered {
            id: Some(id.into()),
            label: Some(format!("{id} label")),
            writable: Some(writable),
            directory: Some(()),
        }
    }

    fn bound(save: bool) -> Vec<Bound> {
        places(3, vec![offered("documents", true), offered("music", false)], save)
            .unwrap()
            .into_iter()
            .map(|(b, ())| b)
            .collect()
    }

    #[test]
    fn places_are_bound_per_request() {
        let b = bound(false);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].path, PathBuf::from("/request/3/documents"));
        assert_eq!(b[1].path, PathBuf::from("/request/3/music"));
        assert_eq!(b[0].label, "documents label");
    }

    #[test]
    fn save_offers_only_writable_places() {
        let b = bound(true);
        assert_eq!(b.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["documents"]);
        let read_only = places(1, vec![offered("music", false)], true);
        assert_eq!(read_only.err(), Some(ffiles::ChooserError::Invalid));
    }

    #[test]
    fn bad_places_are_refused() {
        let refused = |o: Vec<Offered<()>>| places(1, o, false).err();
        assert_eq!(refused(vec![]), Some(ffiles::ChooserError::Invalid), "none");
        for id in ["", "..", "a/b", "Documents", &"x".repeat(33)] {
            assert_eq!(
                refused(vec![offered(id, true)]),
                Some(ffiles::ChooserError::Invalid),
                "{id:?}"
            );
        }
        assert_eq!(
            refused(vec![offered("music", false), offered("music", false)]),
            Some(ffiles::ChooserError::Invalid),
            "repeated"
        );
        let mut no_dir = offered("documents", true);
        no_dir.directory = None;
        assert_eq!(refused(vec![no_dir]), Some(ffiles::ChooserError::Invalid));
    }

    #[test]
    fn a_missing_label_is_the_id() {
        let mut o = offered("documents", true);
        o.label = Some("  ".into());
        let b = places(1, vec![o], false).unwrap();
        assert_eq!(b[0].0.label, "documents");
    }

    #[test]
    fn the_dialog_opens_where_asked_if_inside() {
        let b = bound(false);
        let at = |place: &str, path: &str| {
            start(&b, Some(&ffiles::Picked { place: place.into(), path: path.into() }))
        };
        assert_eq!(at("music", "albums"), PathBuf::from("/request/3/music/albums"));
        assert_eq!(at("music", ""), PathBuf::from("/request/3/music"));
        assert_eq!(at("music", "../documents"), PathBuf::from("/request/3/documents"));
        assert_eq!(at("music", "/etc"), PathBuf::from("/request/3/documents"));
        assert_eq!(at("videos", "x"), PathBuf::from("/request/3/documents"));
        assert_eq!(start(&b, None), PathBuf::from("/request/3/documents"));
    }

    #[test]
    fn answers_stay_inside_this_requests_places() {
        let b = bound(false);
        let open = |p: &str| answer(&b, Path::new(p), false);
        assert_eq!(
            open("/request/3/documents/letters/june.txt"),
            Some(ffiles::Picked { place: "documents".into(), path: "letters/june.txt".into() })
        );
        assert_eq!(
            open("/request/3/music"),
            Some(ffiles::Picked { place: "music".into(), path: "".into() }),
            "a folder pick of the place itself"
        );
        assert_eq!(open("/request/4/documents/a"), None, "another request's place");
        assert_eq!(open("/request/3/documents/../music/a"), None, "out by name");
        assert_eq!(open("/data/config"), None, "the picker's own files");
        assert_eq!(open("/request/3/documents2/a"), None, "a sibling with the same prefix");
    }

    #[test]
    fn a_save_needs_a_name_in_a_writable_place() {
        let b = bound(false);
        let save = |p: &str| answer(&b, Path::new(p), true);
        assert_eq!(
            save("/request/3/documents/new.txt"),
            Some(ffiles::Picked { place: "documents".into(), path: "new.txt".into() })
        );
        assert_eq!(save("/request/3/music/new.txt"), None, "read-only");
        assert_eq!(save("/request/3/documents"), None, "no name");
    }

    #[test]
    fn the_app_folder_takes_the_apps_name() {
        let bound = |id: &str, label: &str| Bound {
            id: id.into(),
            label: label.into(),
            path: PathBuf::from(format!("/request/1/{id}")),
            writable: id == "documents",
        };
        let mut places = vec![bound("documents", "Documents"), bound("music", "Music")];
        name_app_folder(&mut places, "Text Editor");
        assert_eq!(places[0].label, "Text Editor");
        assert_eq!(places[1].label, "Music");
    }
}
