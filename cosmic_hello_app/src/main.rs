// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

use cosmic::app::{Core, Settings, Task};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{button, column, container, row, text, text_editor};
use cosmic::{Application, ApplicationExt, Element};
use std::path::PathBuf;

pub struct Counter {
    core: Core,
    value: i32,
    /// S2: a file given with Open With, shown instead of the counter.
    document: Option<Document>,
}

/// An opened file: the editor's contents and where to save them.
struct Document {
    path: PathBuf,
    name: String,
    content: text_editor::Content,
    status: String,
}

impl Document {
    fn open(path: PathBuf) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (content, status) = match std::fs::read_to_string(&path) {
            Ok(text) => (text_editor::Content::with_text(&text), "Opened".to_string()),
            Err(e) => (text_editor::Content::new(), format!("Could not read: {e}")),
        };
        Self { path, name, content, status }
    }

    /// The safe save: a temporary file beside the original, renamed over it.
    /// Through a document the temporary lives in the files service's
    /// staging area and the rename replaces the user's file in one step
    /// (s0_files_design.md §4.5).
    fn save(&mut self) {
        let tmp = self.path.with_file_name(format!("{}.camellia-save", self.name));
        let result = std::fs::write(&tmp, self.content.text())
            .and_then(|()| std::fs::rename(&tmp, &self.path));
        self.status = match result {
            Ok(()) => "Saved".to_string(),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                format!("Could not save: {e}")
            }
        };
        log::info!("S2: {} {}: {}", self.status, self.name, self.path.display());
    }
}

/// The editor's keys, plus Ctrl+S. The editor inserts any character it has
/// no binding for, Ctrl held or not, so Save must be one of its bindings: a
/// key it handles never reaches the application's event subscription.
fn save_or_edit(press: text_editor::KeyPress) -> Option<text_editor::Binding<Message>> {
    if press.modifiers.control()
        && press.key.as_ref() == cosmic::iced::keyboard::Key::Character("s")
    {
        return Some(text_editor::Binding::Custom(Message::Save));
    }
    text_editor::Binding::from_key_press(press)
}

#[derive(Clone, Debug)]
pub enum Message {
    Increment,
    Decrement,
    Edit(text_editor::Action),
    Save,
    Event(cosmic::iced::Event),
}

impl Application for Counter {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "org.camelliadesktop.CosmicHello";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        (Counter { core, value: 0, document: None }, Task::none())
    }

    /// S2: Open With, exactly as on Linux: the last file wins.
    fn dbus_activation(&mut self, msg: cosmic::dbus_activation::Message) -> Task<Message> {
        if let cosmic::dbus_activation::Details::Open { url } = msg.msg {
            if let Some(path) = url.iter().rev().find_map(|u| u.to_file_path().ok()) {
                log::info!("S2: opening {}", path.display());
                let document = Document::open(path);
                let title = document.name.clone();
                self.document = Some(document);
                if let Some(id) = self.core.main_window_id() {
                    return self.set_window_title(title, id);
                }
            }
        }
        Task::none()
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Increment => self.value += 1,
            Message::Decrement => self.value -= 1,
            Message::Edit(action) => {
                if let Some(d) = &mut self.document {
                    d.content.perform(action);
                }
            }
            Message::Save => {
                if let Some(d) = &mut self.document {
                    d.save();
                }
            }
            Message::Event(cosmic::iced::Event::Keyboard(
                cosmic::iced::keyboard::Event::KeyPressed { key, modifiers, .. },
            )) => {
                if let Some(d) = &mut self.document {
                    // Ctrl+S with the editor unfocused (it reaches here only
                    // then); the counter's keys do nothing while a file is open.
                    if modifiers.control()
                        && key.as_ref() == cosmic::iced::keyboard::Key::Character("s")
                    {
                        d.save();
                    }
                    return Task::none();
                }
                match key.as_ref() {
                    cosmic::iced::keyboard::Key::Named(
                        cosmic::iced::keyboard::key::Named::ArrowUp,
                    )
                    | cosmic::iced::keyboard::Key::Character("+")
                    | cosmic::iced::keyboard::Key::Character("=") => {
                        self.value += 1;
                    }
                    cosmic::iced::keyboard::Key::Named(
                        cosmic::iced::keyboard::key::Named::ArrowDown,
                    )
                    | cosmic::iced::keyboard::Key::Character("-") => {
                        self.value -= 1;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self) -> cosmic::iced::Subscription<Self::Message> {
        cosmic::iced::event::listen().map(Message::Event)
    }

    fn view(&self) -> Element<'_, Message> {
        if let Some(d) = &self.document {
            return column![
                row![
                    text(&d.name).size(16).width(Length::Fill),
                    text(&d.status).size(12),
                    button::suggested("Save").on_press(Message::Save),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                text_editor::text_editor(&d.content)
                    .on_action(Message::Edit)
                    .key_binding(save_or_edit)
                    .height(Length::Fill),
            ]
            .spacing(8)
            .padding(12)
            .height(Length::Fill)
            .into();
        }
        container(
            column![
                text(self.value.to_string()).size(96),
                button::standard("+").on_press(Message::Increment),
                button::standard("-").on_press(Message::Decrement),
            ]
            .spacing(16)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }
}

#[fuchsia::main(logging_tags = ["camellia", "cosmic_hello_app"])]
async fn main() -> Result<(), anyhow::Error> {
    log::info!("cosmic_hello_app starting");
    winit_fuchsia_runtime::bootstrap().await?;

    // winit requires running on the main thread via EventLoop::run / cosmic::app::run,
    // which blocks the thread.
    let settings = Settings::default().size(cosmic::iced::Size::new(400.0, 400.0));
    cosmic::app::run::<Counter>(settings, ())?;
    Ok(())
}
