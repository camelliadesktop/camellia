// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! Camellia S3.6: cosmic-files' dialog as a client of the system file chooser
//! (`documentation/s3_file_chooser.md` section 4.14).
//!
//! Built with `feature = "fuchsia-client"`, for apps that call
//! `cosmic_files::dialog::Dialog` in-process (cosmic-edit). The public API is
//! the in-process dialog's, but no window is opened: the request goes to
//! libcosmic's `file_chooser`, which `winit_fuchsia_runtime` answers through
//! the system picker, and that draws the real dialog. The result arrives as
//! the in-process dialog's does: a `DialogMessage` the app hands back to
//! `update`, which answers `on_result`.

use cosmic::app::Task;
use cosmic::dialog::file_chooser::{self, Error};
use cosmic::iced::{Subscription, window};
use cosmic::{Element, widget};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use url::Url;

use super::{
    DialogChoice, DialogFilter, DialogKind, DialogMessage, DialogResult, DialogSettings,
};

pub struct Dialog<M> {
    mapper: fn(DialogMessage) -> M,
    on_result: Box<dyn Fn(DialogResult) -> M>,
    result: Arc<Mutex<Option<DialogResult>>>,
    window_id: window::Id,
    choices: Vec<DialogChoice>,
    filters: Vec<DialogFilter>,
    filter_selected: Option<usize>,
}

impl<M: Send + 'static> Dialog<M> {
    pub fn new(
        dialog_settings: DialogSettings,
        mapper: fn(DialogMessage) -> M,
        on_result: impl Fn(DialogResult) -> M + 'static,
    ) -> (Self, Task<M>) {
        crate::localize::localize();

        let request = Request::new(&dialog_settings);
        let result = Arc::new(Mutex::new(None));
        let slot = result.clone();
        let task = Task::future(async move {
            let answer = dialog_result(request.ask().await);
            *slot.lock().unwrap() = Some(answer);
            cosmic::action::app(mapper(DialogMessage(cosmic::Action::None)))
        });
        (
            Self {
                mapper,
                on_result: Box::new(on_result),
                result,
                window_id: window::Id::unique(),
                choices: Vec::new(),
                filters: Vec::new(),
                filter_selected: None,
            },
            task,
        )
    }

    /// The request is sent by `new`; a later title, label, choice or filter
    /// cannot reach it.
    pub fn set_title(&mut self, _title: impl Into<String>) -> Task<M> {
        Task::none()
    }

    pub fn set_accept_label(&mut self, _accept_label: impl AsRef<str>) {}

    pub fn choices(&self) -> &[DialogChoice] {
        &self.choices
    }

    pub fn set_choices(&mut self, choices: impl Into<Vec<DialogChoice>>) {
        self.choices = choices.into();
    }

    pub fn filters(&self) -> (&[DialogFilter], Option<usize>) {
        (&self.filters, self.filter_selected)
    }

    pub fn set_filters(
        &mut self,
        filters: impl Into<Vec<DialogFilter>>,
        filter_selected: Option<usize>,
    ) -> Task<M> {
        self.filters = filters.into();
        self.filter_selected = filter_selected;
        Task::none()
    }

    pub fn subscription(&self) -> Subscription<M> {
        Subscription::none()
    }

    pub fn set_focused(&mut self, _focused: bool) -> Task<M> {
        Task::none()
    }

    pub fn update(&mut self, _message: DialogMessage) -> Task<M> {
        let _ = self.mapper;
        match self.result.lock().unwrap().take() {
            Some(result) => {
                let message = (self.on_result)(result);
                Task::future(async move { cosmic::action::app(message) })
            }
            None => Task::none(),
        }
    }

    pub fn view(&self, _window_id: window::Id) -> Element<'_, M> {
        widget::Space::new().into()
    }

    /// A window no window will ever have: the dialog is the picker's.
    pub const fn window_id(&self) -> window::Id {
        self.window_id
    }
}

/// What `new` asks the system file chooser.
#[derive(Debug, PartialEq)]
struct Request {
    kind: RequestKind,
    title: String,
    accept_label: String,
    directory: Option<PathBuf>,
}

#[derive(Debug, PartialEq)]
enum RequestKind {
    Open { folders: bool, multiple: bool },
    Save { file_name: String },
}

impl Request {
    fn new(settings: &DialogSettings) -> Self {
        let kind = &settings.kind;
        Self {
            kind: match kind {
                DialogKind::SaveFile { filename } => {
                    RequestKind::Save { file_name: filename.clone() }
                }
                _ => RequestKind::Open { folders: kind.is_dir(), multiple: kind.multiple() },
            },
            title: kind.title(),
            accept_label: kind.accept_label(),
            directory: settings.path_opt.clone(),
        }
    }

    async fn ask(self) -> Result<Vec<Url>, Error> {
        match self.kind {
            RequestKind::Open { folders, multiple } => {
                let mut dialog = file_chooser::open::Dialog::new()
                    .title(self.title)
                    .accept_label(self.accept_label);
                if let Some(directory) = self.directory {
                    dialog = dialog.directory(directory);
                }
                match (folders, multiple) {
                    (false, false) => dialog.open_file().await.map(|r| vec![r.url().clone()]),
                    (true, false) => dialog.open_folder().await.map(|r| vec![r.url().clone()]),
                    (false, true) => dialog.open_files().await.map(|r| r.urls().to_vec()),
                    (true, true) => dialog.open_folders().await.map(|r| r.urls().to_vec()),
                }
            }
            RequestKind::Save { file_name } => {
                let mut dialog = file_chooser::save::Dialog::new()
                    .title(self.title)
                    .accept_label(self.accept_label)
                    .file_name(file_name);
                if let Some(directory) = self.directory {
                    dialog = dialog.directory(directory);
                }
                dialog.save_file().await.map(|r| r.url().into_iter().cloned().collect())
            }
        }
    }
}

/// The chooser's answer as the in-process dialog's result. cosmic-files'
/// dialog has no error result: a failure is logged and is a cancel, after
/// which the app does what it does when the user cancels (nothing).
fn dialog_result(answer: Result<Vec<Url>, Error>) -> DialogResult {
    match answer {
        Ok(urls) => DialogResult::Open(
            urls.iter()
                .filter_map(|url| {
                    let path = url.to_file_path().ok();
                    if path.is_none() {
                        log::warn!("file chooser answered {url}, not a file");
                    }
                    path
                })
                .collect(),
        ),
        Err(Error::Cancelled) => DialogResult::Cancel,
        Err(error) => {
            log::warn!("file chooser failed: {error:?}");
            DialogResult::Cancel
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: DialogKind) -> Request {
        Request::new(&DialogSettings::new().kind(kind))
    }

    #[test]
    fn each_kind_asks_its_dialog() {
        assert_eq!(
            request(DialogKind::OpenFile).kind,
            RequestKind::Open { folders: false, multiple: false }
        );
        assert_eq!(
            request(DialogKind::OpenMultipleFiles).kind,
            RequestKind::Open { folders: false, multiple: true }
        );
        assert_eq!(
            request(DialogKind::OpenFolder).kind,
            RequestKind::Open { folders: true, multiple: false }
        );
        assert_eq!(
            request(DialogKind::OpenMultipleFolders).kind,
            RequestKind::Open { folders: true, multiple: true }
        );
        assert_eq!(
            request(DialogKind::SaveFile { filename: "notes.txt".into() }).kind,
            RequestKind::Save { file_name: "notes.txt".into() }
        );
    }

    #[test]
    fn the_dialog_keeps_cosmic_files_words() {
        let kind = DialogKind::SaveFile { filename: String::new() };
        let asked = request(kind.clone());
        assert_eq!(asked.title, kind.title());
        assert_eq!(asked.accept_label, kind.accept_label());
    }

    #[test]
    fn the_path_is_the_start_folder() {
        assert_eq!(request(DialogKind::OpenFile).directory, None);
        let settings = DialogSettings::new()
            .kind(DialogKind::SaveFile { filename: "a.txt".into() })
            .path(PathBuf::from("/documents/notes"));
        assert_eq!(Request::new(&settings).directory, Some(PathBuf::from("/documents/notes")));
    }

    #[test]
    fn picks_are_paths() {
        let urls = vec![
            Url::parse("file:///documents/a%20b.txt").unwrap(),
            Url::parse("file:///media/Music/c.ogg").unwrap(),
        ];
        let DialogResult::Open(paths) = dialog_result(Ok(urls)) else { panic!("not opened") };
        assert_eq!(
            paths,
            vec![PathBuf::from("/documents/a b.txt"), PathBuf::from("/media/Music/c.ogg")]
        );
    }

    #[test]
    fn a_pick_that_is_not_a_file_is_dropped() {
        let urls = vec![
            Url::parse("https://example.com/a.txt").unwrap(),
            Url::parse("file:///documents/b.txt").unwrap(),
        ];
        let DialogResult::Open(paths) = dialog_result(Ok(urls)) else { panic!("not opened") };
        assert_eq!(paths, vec![PathBuf::from("/documents/b.txt")]);
    }

    #[test]
    fn cancel_and_failure_are_cancel() {
        assert!(matches!(dialog_result(Err(Error::Cancelled)), DialogResult::Cancel));
        assert!(matches!(dialog_result(Err(Error::UrlAbsolute)), DialogResult::Cancel));
    }
}
