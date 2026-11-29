// Copyright 2026 The Camellia Contributors. All rights reserved.
// SPDX-License-Identifier: GPL-3.0-only

//! The picker's application: no window of its own, one cosmic-files dialog
//! per request (the shape of COSMIC's portal, `HashMap<window::Id, Dialog>`),
//! each a transient of the window that asked (s3_file_chooser.md section
//! 4.12).

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use cosmic::app::{Core, Task};
use cosmic::iced::{Event, Subscription, event, window};
use cosmic::{Application, Element};
use cosmic_files::dialog::{
    Dialog, DialogFilter, DialogFilterPattern, DialogKind, DialogMessage, DialogResult,
    DialogSettings,
};
use fidl_camellia_files as ffiles;
use futures::StreamExt as _;

use crate::request::{self, Bound};
use crate::service::{self, Job, Kind};

/// A job, carried through a `Clone` message once.
#[derive(Clone)]
pub struct JobSlot(Arc<Mutex<Option<Job>>>);

impl std::fmt::Debug for JobSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JobSlot")
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    Job(JobSlot),
    /// What `Dialog`'s mapper makes; re-tagged with its request before it
    /// arrives (its tasks, subscription and view), so never handled.
    Untagged(DialogMessage),
    Dialog(u64, DialogMessage),
    Result(u64, DialogResult),
    Opened(window::Id),
    Focused(window::Id),
    Unfocused(window::Id),
    /// The window manager wants a dialog's window closed: its parent is
    /// closing (S3.3), or the session is ending.
    CloseRequested(window::Id),
    /// A window has closed (logged only; see `update`).
    Closed(window::Id),
}

struct Open {
    dialog: Dialog<Message>,
    window: window::Id,
    places: Vec<Bound>,
    save: bool,
    reply: Option<futures::channel::oneshot::Sender<service::Answer>>,
    /// Its window has opened.
    shown: bool,
}

pub struct Picker {
    core: Core,
    /// Requests whose window has not been asked for yet. The runtime's
    /// "next window is this dialog" slot is one slot, so windows are opened
    /// one at a time (section 4.12).
    queue: VecDeque<Job>,
    /// The request whose window is opening.
    opening: Option<u64>,
    dialogs: HashMap<u64, Open>,
    /// The dialog that last had focus. Only its subscription runs: a
    /// dialog's keyboard subscription does not filter by window, so two at
    /// once would both act on one key.
    focused: Option<u64>,
}

/// Gives `n`'s dialog the messages its tasks produce.
fn tagged(n: u64, task: Task<Message>) -> Task<Message> {
    task.map(move |action| match action {
        cosmic::Action::App(Message::Untagged(m)) => cosmic::Action::App(Message::Dialog(n, m)),
        other => other,
    })
}

fn retag((n, message): (u64, Message)) -> Message {
    match message {
        Message::Untagged(m) => Message::Dialog(n, m),
        other => other,
    }
}

fn jobs() -> impl futures::Stream<Item = Message> {
    match service::take_jobs() {
        Some(rx) => rx.map(|job| Message::Job(JobSlot(Arc::new(Mutex::new(Some(job)))))).boxed(),
        None => futures::stream::pending().boxed(),
    }
}

fn dialog_kind(kind: &Kind) -> DialogKind {
    match kind {
        Kind::Open(ffiles::OpenKind::Files) => DialogKind::OpenMultipleFiles,
        Kind::Open(ffiles::OpenKind::Folder) => DialogKind::OpenFolder,
        Kind::Open(ffiles::OpenKind::Folders) => DialogKind::OpenMultipleFolders,
        Kind::Open(_) => DialogKind::OpenFile,
        Kind::Save { name } => DialogKind::SaveFile { filename: name.clone() },
    }
}

fn dialog_filters(filters: &[ffiles::FileFilter]) -> Vec<DialogFilter> {
    filters
        .iter()
        .map(|f| DialogFilter {
            label: f.name.clone().unwrap_or_default(),
            patterns: f
                .globs
                .iter()
                .flatten()
                .cloned()
                .map(DialogFilterPattern::Glob)
                .chain(f.mime_types.iter().flatten().cloned().map(DialogFilterPattern::Mime))
                .collect(),
        })
        .collect()
}

fn fork_places(places: &[Bound]) -> Vec<cosmic_files::fuchsia::Place> {
    places
        .iter()
        .map(|p| cosmic_files::fuchsia::Place { path: p.path.clone(), label: p.label.clone() })
        .collect()
}

impl Picker {
    /// Opens the next queued dialog, unless one is still opening.
    fn start_next(&mut self) -> Task<Message> {
        if self.opening.is_some() {
            return Task::none();
        }
        let Some(job) = self.queue.pop_front() else { return Task::none() };
        let n = job.n;
        let places = fork_places(&job.places);
        cosmic_files::fuchsia::register_places(&places);
        winit_fuchsia_runtime::set_next_transient_parent(
            winit_fuchsia_runtime::TransientParent::Created(job.token),
        );
        let settings =
            DialogSettings::new().kind(dialog_kind(&job.kind)).path(job.start).places(places).size(
                cosmic::iced::Size::new(
                    service::DIALOG_SIZE.0 as f32,
                    service::DIALOG_SIZE.1 as f32,
                ),
            );
        let (mut dialog, task) =
            Dialog::new(settings, Message::Untagged, move |result| Message::Result(n, result));
        let mut tasks = vec![tagged(n, task)];
        if let Some(title) = job.title {
            tasks.push(tagged(n, dialog.set_title(title)));
        }
        if let Some(label) = job.accept_label {
            dialog.set_accept_label(label);
        }
        if !job.filters.is_empty() {
            let current = job
                .current_filter
                .map(|c| c as usize)
                .filter(|c| *c < job.filters.len())
                .or(Some(0));
            tasks.push(tagged(n, dialog.set_filters(dialog_filters(&job.filters), current)));
        }
        let window = dialog.window_id();
        log::info!("S3.4: request {n}: opening its dialog");
        self.dialogs.insert(
            n,
            Open {
                dialog,
                window,
                places: job.places,
                save: matches!(job.kind, Kind::Save { .. }),
                reply: Some(job.reply),
                shown: false,
            },
        );
        self.opening = Some(n);
        Task::batch(tasks)
    }

    /// `root/file_chooser/shown_dialogs`: the dialogs whose window is up.
    fn publish_shown(&self) {
        service::set_shown_dialogs(self.dialogs.values().filter(|o| o.shown).count());
    }

    /// S3.5: tell `n`'s dialog whether its window has focus.
    fn set_focused(&mut self, n: u64, focused: bool) -> Task<Message> {
        match self.dialogs.get_mut(&n) {
            Some(open) => tagged(n, open.dialog.set_focused(focused)),
            None => Task::none(),
        }
    }

    fn by_window(&self, id: window::Id) -> Option<u64> {
        self.dialogs.iter().find(|(_, o)| o.window == id).map(|(n, _)| *n)
    }

    /// Ends request `n` with `answer`; its window is closing or closed.
    fn finish(&mut self, n: u64, answer: service::Answer) -> Task<Message> {
        let Some(mut open) = self.dialogs.remove(&n) else { return Task::none() };
        cosmic_files::fuchsia::forget_places(&fork_places(&open.places));
        if let Some(reply) = open.reply.take() {
            let _ = reply.send(answer);
        }
        self.publish_shown();
        if self.focused == Some(n) {
            self.focused = None;
        }
        if self.opening == Some(n) {
            // Closed before it opened; the next one may go.
            self.opening = None;
            return self.start_next();
        }
        Task::none()
    }
}

impl Application for Picker {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.FileChooser";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        let picker = Self {
            core,
            queue: VecDeque::new(),
            opening: None,
            dialogs: HashMap::new(),
            focused: None,
        };
        (picker, Task::none())
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            Subscription::run(jobs),
            event::listen_with(|event, _status, id| match event {
                Event::Window(window::Event::Opened { .. }) => Some(Message::Opened(id)),
                Event::Window(window::Event::Focused) => Some(Message::Focused(id)),
                Event::Window(window::Event::Unfocused) => Some(Message::Unfocused(id)),
                Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested(id)),
                Event::Window(window::Event::Closed) => Some(Message::Closed(id)),
                _ => None,
            }),
        ];
        if let Some(open) = self.focused.and_then(|n| Some((n, self.dialogs.get(&n)?))) {
            subscriptions.push(open.1.dialog.subscription().with(open.0).map(retag));
        }
        Subscription::batch(subscriptions)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Job(slot) => {
                if let Some(job) = slot.0.lock().unwrap().take() {
                    self.queue.push_back(job);
                }
                self.start_next()
            }
            Message::Untagged(_) => {
                log::warn!("S3.4: a dialog message without its request");
                Task::none()
            }
            Message::Dialog(n, m) => match self.dialogs.get_mut(&n) {
                Some(open) => tagged(n, open.dialog.update(m)),
                None => Task::none(),
            },
            Message::Result(n, result) => {
                let answer = match (result, self.dialogs.get(&n)) {
                    (_, None) => return Task::none(),
                    (DialogResult::Cancel, _) => Err(ffiles::ChooserError::Cancelled),
                    (DialogResult::Open(paths), Some(open)) => paths
                        .iter()
                        .map(|p| request::answer(&open.places, p, open.save))
                        .collect::<Option<Vec<_>>>()
                        .filter(|picked| !picked.is_empty())
                        .ok_or_else(|| {
                            log::warn!("S3.4: request {n}: the dialog chose outside its places");
                            ffiles::ChooserError::Failed
                        }),
                };
                self.finish(n, answer)
            }
            Message::Opened(id) => {
                let Some(n) = self.by_window(id) else { return Task::none() };
                log::info!("S3.4: request {n}: dialog open");
                self.focused = Some(n);
                if let Some(open) = self.dialogs.get_mut(&n) {
                    open.shown = true;
                }
                self.publish_shown();
                // cosmic-files focuses the name field when the folder listing
                // arrives, which can be before the window exists; then the
                // focus finds no widget and Enter reaches whatever has focus.
                // Focus it again now the window is up (its widget id is
                // upstream's).
                let save = self.dialogs.get(&n).is_some_and(|o| o.save);
                let focus = match save {
                    true => cosmic::widget::text_input::focus(cosmic::widget::Id::new(
                        "Dialog Filename",
                    )),
                    false => Task::none(),
                };
                // S3.5: the window manager focused the dialog as it made it,
                // before this dialog's subscription could see it.
                let focus = Task::batch([focus, self.set_focused(n, true)]);
                if self.opening == Some(n) {
                    self.opening = None;
                    return Task::batch([focus, self.start_next()]);
                }
                focus
            }
            Message::Focused(id) => match self.by_window(id) {
                Some(n) => {
                    self.focused = Some(n);
                    self.set_focused(n, true)
                }
                None => Task::none(),
            },
            // S3.5: and a dialog that is no longer focused stops running its
            // subscription, so it would not hear this either.
            Message::Unfocused(id) => match self.by_window(id) {
                Some(n) => self.set_focused(n, false),
                None => Task::none(),
            },
            Message::CloseRequested(id) => match self.by_window(id) {
                Some(n) => {
                    log::info!("S3.4: request {n}: its window is closing; cancelled");
                    Task::batch([
                        self.finish(n, Err(ffiles::ChooserError::Cancelled)),
                        window::close(id),
                    ])
                }
                None => Task::none(),
            },
            // Not an answer: a dialog that finishes closes its own window and
            // sends its result in the same batch, the result as a future, so
            // `Closed` can arrive first and would turn a pick into a cancel.
            // Every close the dialog did not choose arrives as a
            // `CloseRequested` (the window manager's request, or the runtime's
            // when the dialog's viewport goes).
            Message::Closed(id) => {
                if let Some(n) = self.by_window(id) {
                    log::debug!("S3.4: request {n}: window closed; its result follows");
                }
                Task::none()
            }
        }
    }

    /// No main window (`no_main_window`).
    fn view(&self) -> Element<'_, Message> {
        cosmic::widget::Space::new().into()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        match self.by_window(id).and_then(|n| Some((n, self.dialogs.get(&n)?))) {
            Some((n, open)) => open.dialog.view(id).map(move |m| retag((n, m))),
            None => cosmic::widget::Space::new().into(),
        }
    }
}

/// Folders cosmic-files expects under its XDG homes, which the manifest
/// points at the picker's own `/tmp` (sort order, view).
pub fn prepare_dirs() {
    for var in ["XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME"] {
        if let Some(dir) = std::env::var_os(var) {
            let dir = PathBuf::from(dir);
            // The thumbnail cache's size folders too (the freedesktop
            // thumbnail spec's names, cosmic-files' `subdirectory_name`):
            // its cacher logs an ERROR whenever it has to make one, though
            // the make then succeeds, and `/tmp` starts empty every time.
            let dirs: Vec<PathBuf> = match var {
                "XDG_CACHE_HOME" => ["normal", "large", "x-large", "xx-large"]
                    .iter()
                    .map(|size| dir.join("thumbnails").join(size))
                    .collect(),
                _ => vec![dir],
            };
            for dir in dirs {
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    log::warn!("S3.4: creating {}: {e}", dir.display());
                }
            }
        }
    }
}
