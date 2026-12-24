// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! T5: a libcosmic application built only for tests. It draws nothing that
//! captures input and records everything it receives under `root/puppet` in
//! its Inspect tree, so a test can assert what a client **got** -- not only
//! what the window manager did or what the screen shows.
//!
//! Inspect rather than the platform's `*InputListener` protocols: they carry
//! neither focus nor window state, `ReportTextInput` has no sender identity,
//! and the test already reads the WM's facts from Inspect (T2). Design:
//! documentation/t4_t5_hermetic_e2e.md section 2.

mod chooser;
mod commands;

use std::collections::{HashSet, VecDeque};

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::keyboard::{self, Key};
use cosmic::iced::{Event, Length, event, mouse, window};
use cosmic::widget::{container, mouse_area, text};
use cosmic::{Application, ApplicationExt as _, Element};
use fidl_camellia_test_puppet as fpuppet;
use fuchsia_inspect::{DoubleProperty, IntProperty, Node, Property, StringProperty, UintProperty};

/// How many key events `key_log` keeps, and how many bytes of `text`.
const KEY_LOG_LEN: usize = 64;
const TEXT_LEN: usize = 256;

/// `root/puppet`. Written on every event; this is a test fixture.
struct Report {
    _node: Node,
    keys_pressed_total: UintProperty,
    keys_released_total: UintProperty,
    text: StringProperty,
    key_log: StringProperty,
    modifiers: StringProperty,
    focused: UintProperty,
    focus_changes_total: UintProperty,
    pointer_x: IntProperty,
    pointer_y: IntProperty,
    presses_total: UintProperty,
    releases_total: UintProperty,
    scale: DoubleProperty,
    width: UintProperty,
    height: UintProperty,
    // T5a.
    commands_done_total: UintProperty,
    popup_open: UintProperty,
    popup_presses_total: UintProperty,
    popup_releases_total: UintProperty,
    popup_pointer_moves_total: UintProperty,
    // S3.3.
    transient_open: UintProperty,
    transient_focused: UintProperty,
    transient_presses_total: UintProperty,
    transient_keys_pressed_total: UintProperty,
    // What the string properties say, kept here because Inspect is
    // write-only.
    typed: String,
    log: VecDeque<String>,
    pressed: u64,
    released: u64,
    focus_changes: u64,
    presses: u64,
    releases: u64,
    commands_done: u64,
    popup_presses: u64,
    popup_releases: u64,
    popup_pointer_moves: u64,
    transient_presses: u64,
    transient_keys: u64,
}

impl Report {
    fn new() -> Self {
        let node = fuchsia_inspect::component::inspector().root().create_child("puppet");
        Self {
            keys_pressed_total: node.create_uint("keys_pressed_total", 0),
            keys_released_total: node.create_uint("keys_released_total", 0),
            text: node.create_string("text", ""),
            key_log: node.create_string("key_log", ""),
            modifiers: node.create_string("modifiers", ""),
            focused: node.create_uint("focused", 0),
            focus_changes_total: node.create_uint("focus_changes_total", 0),
            pointer_x: node.create_int("pointer_x", -1),
            pointer_y: node.create_int("pointer_y", -1),
            presses_total: node.create_uint("presses_total", 0),
            releases_total: node.create_uint("releases_total", 0),
            scale: node.create_double("scale", 0.0),
            width: node.create_uint("width", 0),
            height: node.create_uint("height", 0),
            commands_done_total: node.create_uint("commands_done_total", 0),
            popup_open: node.create_uint("popup_open", 0),
            popup_presses_total: node.create_uint("popup_presses_total", 0),
            popup_releases_total: node.create_uint("popup_releases_total", 0),
            popup_pointer_moves_total: node.create_uint("popup_pointer_moves_total", 0),
            transient_open: node.create_uint("transient_open", 0),
            transient_focused: node.create_uint("transient_focused", 0),
            transient_presses_total: node.create_uint("transient_presses_total", 0),
            transient_keys_pressed_total: node.create_uint("transient_keys_pressed_total", 0),
            _node: node,
            typed: String::new(),
            log: VecDeque::new(),
            pressed: 0,
            released: 0,
            focus_changes: 0,
            presses: 0,
            releases: 0,
            commands_done: 0,
            popup_presses: 0,
            popup_releases: 0,
            popup_pointer_moves: 0,
            transient_presses: 0,
            transient_keys: 0,
        }
    }

    /// S3.3: an event on the transient window, kept apart from the main
    /// window's so a test can tell which of the two got a press or a key.
    fn record_transient(&mut self, event: &Event) {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                self.transient_presses += 1;
                self.transient_presses_total.set(self.transient_presses);
            }
            Event::Keyboard(keyboard::Event::KeyPressed { .. }) => {
                self.transient_keys += 1;
                self.transient_keys_pressed_total.set(self.transient_keys);
            }
            Event::Window(window::Event::Focused) => self.transient_focused.set(1),
            Event::Window(window::Event::Unfocused) => self.transient_focused.set(0),
            Event::Window(window::Event::Opened { .. }) => self.transient_open.set(1),
            Event::Window(window::Event::Closed) => {
                self.transient_open.set(0);
                self.transient_focused.set(0);
            }
            _ => {}
        }
    }

    fn log_key(&mut self, sign: char, key: &Key) {
        if self.log.len() == KEY_LOG_LEN {
            self.log.pop_front();
        }
        self.log.push_back(format!("{sign}{}", key_name(key)));
        let joined: Vec<&str> = self.log.iter().map(String::as_str).collect();
        self.key_log.set(&joined.join(" "));
    }

    /// An event on the popup surface: only its buttons and its lifetime are
    /// recorded, so a popup's `Opened` size or a focus event cannot be
    /// mistaken for the main window's.
    fn record_popup(&mut self, event: &Event) {
        match event {
            // The popup has been placed and is a pointer target: what a
            // test waits for before pressing on it.
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                self.popup_pointer_moves += 1;
                self.popup_pointer_moves_total.set(self.popup_pointer_moves);
            }
            Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                self.popup_presses += 1;
                self.popup_presses_total.set(self.popup_presses);
            }
            Event::Mouse(mouse::Event::ButtonReleased(_)) => {
                self.popup_releases += 1;
                self.popup_releases_total.set(self.popup_releases);
            }
            Event::Window(window::Event::Opened { .. }) => self.popup_open.set(1),
            Event::Window(window::Event::Closed) => self.popup_open.set(0),
            _ => {}
        }
    }

    fn command_done(&mut self) {
        self.commands_done += 1;
        self.commands_done_total.set(self.commands_done);
    }

    fn record(&mut self, event: &Event) {
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { key, text: typed, .. }) => {
                self.pressed += 1;
                self.keys_pressed_total.set(self.pressed);
                self.log_key('+', key);
                if let Some(t) = typed.as_deref().filter(|t| !t.chars().any(char::is_control)) {
                    self.typed.push_str(t);
                    if self.typed.len() > TEXT_LEN {
                        let cut = self.typed.len() - TEXT_LEN;
                        let cut = (cut..=self.typed.len())
                            .find(|i| self.typed.is_char_boundary(*i))
                            .unwrap_or(self.typed.len());
                        self.typed.drain(..cut);
                    }
                    self.text.set(&self.typed);
                }
            }
            Event::Keyboard(keyboard::Event::KeyReleased { key, .. }) => {
                self.released += 1;
                self.keys_released_total.set(self.released);
                self.log_key('-', key);
            }
            // What an iced app knows about held modifiers. A key held when
            // the window loses focus is released to it only as this: iced
            // drops winit's synthetic key events (`conversion.rs`), which is
            // how the runtime releases held keys on focus loss (B25).
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                let names = [
                    (m.shift(), "shift"),
                    (m.control(), "ctrl"),
                    (m.alt(), "alt"),
                    (m.logo(), "logo"),
                ];
                let held: Vec<&str> = names.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
                self.modifiers.set(&held.join(","));
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                self.pointer_x.set(position.x.round() as i64);
                self.pointer_y.set(position.y.round() as i64);
            }
            Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                self.presses += 1;
                self.presses_total.set(self.presses);
            }
            Event::Mouse(mouse::Event::ButtonReleased(_)) => {
                self.releases += 1;
                self.releases_total.set(self.releases);
            }
            Event::Window(window::Event::Focused) => self.set_focused(true),
            Event::Window(window::Event::Unfocused) => self.set_focused(false),
            Event::Window(window::Event::Opened { size, .. })
            | Event::Window(window::Event::Resized(size)) => {
                self.width.set(size.width.round() as u64);
                self.height.set(size.height.round() as u64);
            }
            Event::Window(window::Event::Rescaled(scale)) => self.scale.set(*scale as f64),
            _ => {}
        }
    }

    fn set_focused(&mut self, focused: bool) {
        self.focus_changes += 1;
        self.focus_changes_total.set(self.focus_changes);
        self.focused.set(focused as u64);
    }
}

/// A key as `key_log` writes it: a character as itself, a named key by its
/// `Named` variant (`ArrowUp`, `Shift`).
fn key_name(key: &Key) -> String {
    match key {
        Key::Character(c) => c.to_string(),
        Key::Named(named) => format!("{named:?}"),
        Key::Unidentified => "?".to_string(),
    }
}

/// The popup this puppet has open, if any.
struct OpenPopup {
    id: window::Id,
    close_on_press: bool,
}

struct Puppet {
    core: Core,
    report: Report,
    popup: Option<OpenPopup>,
    /// Every popup id ever opened. Events can still arrive for a popup after
    /// the puppet has closed it (its `Closed`, a straggling pointer event),
    /// and they are the popup's, never the main window's.
    popup_ids: HashSet<window::Id>,
    /// S3.3: the transient window open, and every one ever opened (as
    /// `popup_ids`).
    transient: Option<window::Id>,
    transient_ids: HashSet<window::Id>,
    /// G4b: the cursor the main window asks for (`Command::SetCursor`).
    cursor: mouse::Interaction,
}

#[derive(Clone, Debug)]
enum Message {
    Event(window::Id, Event),
    Command(commands::Command),
}

impl Puppet {
    /// Apply one command the way an application would: through libcosmic
    /// and the client runtime, never around them.
    fn apply(&mut self, command: commands::Command) -> Task<Message> {
        let Some(main) = self.core.main_window_id() else {
            log::warn!("T5a: a command before the main window exists: {command:?}");
            return Task::none();
        };
        self.report.command_done();
        match command {
            fpuppet::Command::SetTitle(title) => self.set_window_title(title, main),
            fpuppet::Command::SetState(state) => match state {
                fpuppet::State::Normal => Task::batch([
                    window::set_mode(main, window::Mode::Windowed),
                    window::maximize(main, false),
                ]),
                fpuppet::State::Maximized => window::maximize(main, true),
                fpuppet::State::Minimized => window::minimize(main, true),
                fpuppet::State::Fullscreen => window::set_mode(main, window::Mode::Fullscreen),
            },
            fpuppet::Command::OpenPopup(p) => {
                if self.popup.is_some() {
                    log::warn!("T5a: open_popup while one is open; ignored");
                    return Task::none();
                }
                use winit_fuchsia_runtime::popup::{
                    Anchor, Gravity, PopupSettings, Positioner, get_popup,
                };
                let id = window::Id::unique();
                self.popup = Some(OpenPopup { id, close_on_press: p.close_on_press });
                self.popup_ids.insert(id);
                get_popup(PopupSettings::new(
                    main,
                    id,
                    Positioner {
                        anchor_x: p.x,
                        anchor_y: p.y,
                        anchor_width: 1,
                        anchor_height: 1,
                        width: p.width,
                        height: p.height,
                        anchor: Anchor::TopLeft,
                        gravity: Gravity::BottomRight,
                        offset_x: 0,
                        offset_y: 0,
                        sticky: false,
                    },
                ))
            }
            fpuppet::Command::ClosePopup(_) => self.close_popup(),
            fpuppet::Command::OpenTransient(t) => {
                if self.transient.is_some() {
                    log::warn!("S3.3: open_transient while one is open; ignored");
                    return Task::none();
                }
                // What a system dialog does: name the parent, then open an
                // ordinary window, which the runtime turns into a dialog.
                winit_fuchsia_runtime::set_next_transient_parent(
                    winit_fuchsia_runtime::TransientParent::Main,
                );
                let (id, opened) = window::open(window::Settings {
                    size: cosmic::iced::Size::new(t.width as f32, t.height as f32),
                    ..Default::default()
                });
                self.transient = Some(id);
                self.transient_ids.insert(id);
                opened.discard()
            }
            fpuppet::Command::CloseTransient(_) => match self.transient.take() {
                Some(id) => window::close(id),
                None => Task::none(),
            },
            fpuppet::Command::OpenChooser(c) => chooser::open(c.save, c.name),
            fpuppet::Command::SetCursor(name) => {
                match interaction(&name) {
                    Some(i) => self.cursor = i,
                    None => log::warn!("G4b: unknown cursor {name:?}"),
                }
                Task::none()
            }
            fpuppet::Command::Hang(ms) => {
                log::info!("G4c: hanging for {ms} ms");
                std::thread::sleep(std::time::Duration::from_millis(ms.into()));
                Task::none()
            }
            fpuppet::Command::Exit(_) => {
                log::info!("T5a: exiting without closing a window");
                std::process::exit(0)
            }
            other => {
                log::warn!("T5a: unknown command {other:?}");
                Task::none()
            }
        }
    }

    fn close_popup(&mut self) -> Task<Message> {
        match self.popup.take() {
            Some(p) => {
                self.report.popup_open.set(0);
                winit_fuchsia_runtime::popup::destroy_popup(p.id)
            }
            None => Task::none(),
        }
    }
}

impl Application for Puppet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.TestPuppet";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        commands::start();
        (
            Puppet {
                core,
                report: Report::new(),
                popup: None,
                popup_ids: HashSet::new(),
                transient: None,
                transient_ids: HashSet::new(),
                cursor: mouse::Interaction::None,
            },
            Task::none(),
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Event(id, event) => {
                if self.transient_ids.contains(&id) {
                    self.report.record_transient(&event);
                    if self.transient == Some(id)
                        && matches!(event, Event::Window(window::Event::Closed))
                    {
                        // Closed by the window manager (its parent closed).
                        self.transient = None;
                    }
                    return Task::none();
                }
                if !self.popup_ids.contains(&id) {
                    self.report.record(&event);
                    return Task::none();
                }
                // The popup still open, as opposed to one already closed.
                let current = self.popup.as_ref().filter(|p| p.id == id);
                let close = current.is_some_and(|p| p.close_on_press)
                    && matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)));
                self.report.record_popup(&event);
                if current.is_some() && matches!(event, Event::Window(window::Event::Closed)) {
                    self.popup = None;
                }
                if close {
                    // Dismissed mid-press: the release that follows must not
                    // reach the window under the popup (E5 section 3).
                    return self.close_popup();
                }
                Task::none()
            }
            Message::Command(command) => self.apply(command),
        }
    }

    fn subscription(&self) -> cosmic::iced::Subscription<Message> {
        cosmic::iced::Subscription::batch([
            // Every event, captured or not: window events included, and
            // nothing here captures input anyway.
            event::listen_with(|event, _status, id| Some(Message::Event(id, event))),
            commands::subscription().map(Message::Command),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        // G4b: the whole window asks for `cursor`, as a widget would over its
        // own area; iced hands it to winit, the runtime to the WM.
        mouse_area(
            container(text("puppet"))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .interaction(self.cursor)
        .into()
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.transient == Some(id) {
            return container(text("dialog"))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into();
        }
        if self.popup.as_ref().is_some_and(|p| p.id == id) {
            return container(text("popup"))
                .width(Length::Fill)
                .height(Length::Fill)
                .class(cosmic::style::Container::Card)
                .into();
        }
        self.view()
    }
}

/// G4b: a cursor name (`Command::SetCursor`) as iced's interaction.
fn interaction(name: &str) -> Option<mouse::Interaction> {
    use mouse::Interaction as I;
    Some(match name {
        "default" => I::None,
        "hidden" => I::Hidden,
        "text" => I::Text,
        "pointer" => I::Pointer,
        "wait" => I::Wait,
        "progress" => I::Progress,
        "crosshair" => I::Crosshair,
        "grab" => I::Grab,
        "grabbing" => I::Grabbing,
        "not-allowed" => I::NotAllowed,
        "zoom-in" => I::ZoomIn,
        _ => return None,
    })
}

#[fuchsia::main(logging_tags = ["camellia", "camellia_test_puppet"])]
async fn main() -> Result<(), anyhow::Error> {
    winit_fuchsia_runtime::bootstrap().await?;
    let settings = Settings::default().size(cosmic::iced::Size::new(400.0, 300.0));
    cosmic::app::run::<Puppet>(settings, ())?;
    Ok(())
}
