// Copyright 2026 The Camellia Contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

//! The window: the sums done, the one being written, and the keys.

use crate::config::Config;
use crate::entry::Entry;
use crate::fl;
use crate::sums::{self, Decimal, Problem};
use cosmic::app::context_drawer;
use cosmic::cosmic_config::{self, CosmicConfigEntry};
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::{Alignment, Event, Length, Subscription, event, window};
use cosmic::prelude::*;
use cosmic::widget::about::About;
use cosmic::widget::{self, icon, menu};
use std::collections::HashMap;
use std::sync::LazyLock;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const APP_ICON: &[u8] = include_bytes!("../icon.svg");
/// Older sums are dropped.
const HISTORY: usize = 100;

static ENTRY: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("entry"));
static SUMS: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("sums"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Writes this; shown as the first.
    Write(&'static str, &'static str),
    Decimal,
    /// The number e.
    E,
    Clear,
    Back,
    Equals,
}

const fn key(text: &'static str) -> Key {
    Key::Write(text, text)
}

const KEYS: [[Key; 4]; 5] = [
    [Key::Clear, Key::Back, key("%"), key("÷")],
    [key("7"), key("8"), key("9"), key("×")],
    [key("4"), key("5"), key("6"), key("−")],
    [key("1"), key("2"), key("3"), key("+")],
    [key("0"), Key::Decimal, key("^"), Key::Equals],
];

const SCIENTIFIC: [[Key; 5]; 4] = [
    [key("("), key(")"), Key::Write("x²", "²"), Key::Write("√", "√("), Key::Write("1/x", "⁻¹")],
    [
        Key::Write("sin", "sin("),
        Key::Write("cos", "cos("),
        Key::Write("tan", "tan("),
        key("°"),
        key("π"),
    ],
    [
        Key::Write("sin⁻¹", "asin("),
        Key::Write("cos⁻¹", "acos("),
        Key::Write("tan⁻¹", "atan("),
        Key::Write("mod", " mod "),
        Key::E,
    ],
    [
        Key::Write("ln", "ln("),
        Key::Write("log", "log("),
        Key::Write("10ˣ", "10^("),
        Key::Write("x!", "!"),
        Key::Write("x³", "³"),
    ],
];

struct Done {
    sum: String,
    answer: String,
    approximate: bool,
}

pub struct AppModel {
    core: cosmic::Core,
    context_page: ContextPage,
    about: About,
    key_binds: HashMap<menu::KeyBind, MenuAction>,
    config: Config,
    config_handler: Option<cosmic_config::Config>,
    decimal: Decimal,
    entry: Entry,
    /// The answer to the sum so far.
    answer: Option<sums::Answer>,
    /// Why `=` gave no answer, until the sum changes.
    problem: Option<Problem>,
    /// Oldest first.
    history: Vec<Done>,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// The window has the keyboard.
    Focused,
    Edit(String),
    Press(Key),
    /// Writes the answer of the sum with this place in the history.
    Reuse(usize),
    Copy,
    ClearHistory,
    ToggleScientific,
    ToggleContextPage(ContextPage),
    LaunchUrl(String),
    UpdateConfig(Config),
}

impl cosmic::Application for AppModel {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "org.camelliadesktop.Calculator";

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(
        core: cosmic::Core,
        _flags: Self::Flags,
    ) -> (Self, Task<cosmic::Action<Self::Message>>) {
        let about = About::default()
            .name(fl!("app-title"))
            .icon(icon::from_svg_bytes(APP_ICON))
            .version(env!("CARGO_PKG_VERSION"))
            .links([(fl!("repository"), REPOSITORY)])
            .license(env!("CARGO_PKG_LICENSE"));

        let config_handler = cosmic_config::Config::new(Self::APP_ID, Config::VERSION).ok();
        let config = config_handler
            .as_ref()
            .map(|c| Config::get_entry(c).unwrap_or_else(|(_, config)| config))
            .unwrap_or_default();

        // The region's, as every number in Camellia is written.
        let decimal = if camellia_l10n::format::figure(0.5, 1).contains(',') {
            Decimal::Comma
        } else {
            Decimal::Point
        };

        let mut app = AppModel {
            core,
            context_page: ContextPage::default(),
            about,
            key_binds: HashMap::new(),
            config,
            config_handler,
            decimal,
            entry: Entry::default(),
            answer: None,
            problem: None,
            history: Vec::new(),
        };
        let title = match app.core.main_window_id() {
            Some(id) => app.set_window_title(fl!("app-title"), id),
            None => Task::none(),
        };
        (app, title)
    }

    fn header_start(&self) -> Vec<Element<'_, Self::Message>> {
        let menu_bar = menu::bar(vec![menu::Tree::with_children(
            menu::root(fl!("view")).apply(Element::from),
            menu::items(
                &self.key_binds,
                vec![
                    menu::Item::CheckBox(
                        fl!("scientific"),
                        None,
                        self.config.scientific,
                        MenuAction::Scientific,
                    ),
                    menu::Item::Button(fl!("clear-history"), None, MenuAction::ClearHistory),
                    menu::Item::Divider,
                    menu::Item::Button(fl!("about"), None, MenuAction::About),
                ],
            ),
        )])
        // Room for every language; COSMIC's own menus are 320 (Terminal) and
        // 360 (Files), but this window may be only 300 wide.
        .item_width(menu::ItemWidth::Uniform(280));
        vec![menu_bar.into()]
    }

    fn context_drawer(&self) -> Option<context_drawer::ContextDrawer<'_, Self::Message>> {
        if !self.core.window.show_context {
            return None;
        }
        Some(match self.context_page {
            ContextPage::About => context_drawer::about(
                &self.about,
                |url| Message::LaunchUrl(url.to_string()),
                Message::ToggleContextPage(ContextPage::About),
            ),
        })
    }

    fn view(&self) -> Element<'_, Self::Message> {
        let spacing = cosmic::theme::spacing();
        let entry = widget::text_input("0", self.entry.text.as_str())
            .id(ENTRY.clone())
            .size(24)
            .width(Length::Fill)
            .on_input(Message::Edit)
            .on_submit(|_| Message::Press(Key::Equals));

        let mut keys = widget::column::with_capacity(9).spacing(spacing.space_xxs);
        // With the scientific keys all are lower, to leave the history room.
        let height = if self.config.scientific { 40.0 } else { 48.0 };
        if self.config.scientific {
            for row in &SCIENTIFIC {
                keys = keys.push(self.keys(row, 32.0, 14.0));
            }
        }
        for row in &KEYS {
            keys = keys.push(self.keys(row, height, 20.0));
        }

        widget::column::with_capacity(4)
            .push(self.history())
            .push(entry)
            .push(self.answer_line())
            .push(keys)
            .spacing(spacing.space_xs)
            .padding([0, spacing.space_xs, spacing.space_xs, spacing.space_xs])
            .max_width(560)
            .apply(widget::container)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .into()
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        Subscription::batch([
            self.core()
                .watch_config::<Config>(Self::APP_ID)
                .map(|update| Message::UpdateConfig(update.config)),
            // The entry has the keyboard whenever the window has: there is no
            // window yet to give it in when `init` returns.
            event::listen_with(|event, _, _| match event {
                Event::Window(window::Event::Focused) => Some(Message::Focused),
                _ => None,
            }),
        ])
    }

    /// Escape clears the sum.
    fn on_escape(&mut self) -> Task<cosmic::Action<Self::Message>> {
        self.update(Message::Press(Key::Clear))
    }

    fn update(&mut self, message: Self::Message) -> Task<cosmic::Action<Self::Message>> {
        match message {
            Message::Focused => return to_entry(),
            Message::Edit(text) => {
                let replaced = self.entry.is_answer;
                self.entry.edit(text);
                self.changed();
                // The entry may now be shorter than what was typed.
                if replaced {
                    return widget::text_input::move_cursor_to_end(ENTRY.clone());
                }
            }
            Message::Press(key) => {
                match key {
                    Key::Write(_, text) => self.entry.write(text),
                    Key::Decimal => self.entry.write(self.decimal.mark().encode_utf8(&mut [0; 4])),
                    Key::E => self.entry.write_e(),
                    Key::Clear => self.entry = Entry::default(),
                    Key::Back => self.entry.back(),
                    Key::Equals => return self.equals(),
                }
                self.changed();
                return to_entry();
            }
            Message::Reuse(place) => {
                if let Some(done) = self.history.get(place) {
                    if self.entry.is_answer {
                        self.entry = Entry::default();
                    }
                    self.entry.write(&done.answer.clone());
                    self.changed();
                }
                return to_entry();
            }
            Message::Copy => {
                let text = match &self.answer {
                    Some(answer) => answer.text.clone(),
                    None => self.entry.text.clone(),
                };
                return cosmic::iced::clipboard::write(text);
            }
            Message::ClearHistory => {
                self.history.clear();
                return to_entry();
            }
            Message::ToggleScientific => {
                let scientific = !self.config.scientific;
                match &self.config_handler {
                    Some(handler) => {
                        if let Err(e) = self.config.set_scientific(handler, scientific) {
                            log::warn!("the scientific keys' setting was not saved: {e}");
                        }
                    }
                    None => self.config.scientific = scientific,
                }
                return to_entry();
            }
            Message::ToggleContextPage(page) => {
                if self.context_page == page {
                    self.core.window.show_context = !self.core.window.show_context;
                } else {
                    self.context_page = page;
                    self.core.window.show_context = true;
                }
            }
            // An app cannot open a link on Camellia yet.
            Message::LaunchUrl(url) => log::info!("not opened: {url}"),
            Message::UpdateConfig(config) => self.config = config,
        }
        Task::none()
    }
}

/// Typing goes on where the keypad left off.
fn to_entry() -> Task<cosmic::Action<Message>> {
    Task::batch([
        widget::text_input::focus(ENTRY.clone()),
        widget::text_input::move_cursor_to_end(ENTRY.clone()),
    ])
}

impl AppModel {
    /// The sum changed: work it out as far as it goes.
    fn changed(&mut self) {
        self.problem = None;
        self.answer = sums::preview(&self.entry.text, self.decimal);
    }

    fn equals(&mut self) -> Task<cosmic::Action<Message>> {
        match sums::work_out(&self.entry.text, self.decimal) {
            // Nothing written, or `=` again on an answer.
            None => return to_entry(),
            Some(Ok(_)) if self.entry.is_answer => return to_entry(),
            Some(Ok(answer)) => {
                if self.history.len() == HISTORY {
                    self.history.remove(0);
                }
                self.history.push(Done {
                    sum: std::mem::take(&mut self.entry.text),
                    answer: answer.text.clone(),
                    approximate: answer.approximate,
                });
                self.entry.answer(answer.text);
                self.answer = None;
                self.problem = None;
            }
            Some(Err(problem)) => {
                self.answer = None;
                self.problem = Some(problem);
            }
        }
        let end = cosmic::iced::widget::scrollable::RelativeOffset { x: None, y: Some(1.0) };
        Task::batch([to_entry(), cosmic::iced::widget::scrollable::snap_to(SUMS.clone(), end)])
    }

    fn history(&self) -> Element<'_, Message> {
        let mut rows = widget::column::with_capacity(self.history.len()).width(Length::Fill);
        for (place, done) in self.history.iter().enumerate() {
            let row = widget::column::with_capacity(2)
                .push(widget::text::caption(done.sum.as_str()))
                .push(widget::text::body(equal(&done.answer, done.approximate)))
                .align_x(Alignment::End)
                .width(Length::Fill);
            rows = rows.push(
                widget::button::custom(row)
                    .class(cosmic::theme::Button::MenuItem)
                    .width(Length::Fill)
                    .on_press(Message::Reuse(place)),
            );
        }
        widget::container(widget::scrollable(rows).id(SUMS.clone()).width(Length::Fill))
            .height(Length::Fill)
            .align_y(Alignment::End)
            .into()
    }

    /// The answer so far, or why there is none, and a button to copy it.
    fn answer_line(&self) -> Element<'_, Message> {
        let text = match (&self.answer, self.problem) {
            (_, Some(Problem::Unreadable)) => fl!("unreadable"),
            (_, Some(Problem::DivisionByZero)) => fl!("division-by-zero"),
            (_, Some(Problem::TooLarge)) => fl!("too-large"),
            (Some(answer), None) => equal(&answer.text, answer.approximate),
            (None, None) => String::new(),
        };
        let can_copy = self.answer.is_some() || self.entry.is_answer;
        widget::row::with_capacity(2)
            .push(
                widget::text::title4(text)
                    .wrapping(cosmic::iced::widget::text::Wrapping::Glyph)
                    .align_x(Alignment::End)
                    .width(Length::Fill),
            )
            .push(widget::tooltip(
                widget::button::icon(icon::from_name("edit-copy-symbolic"))
                    .on_press_maybe(can_copy.then_some(Message::Copy)),
                widget::text::body(fl!("copy")),
                widget::tooltip::Position::Top,
            ))
            .align_y(Alignment::Center)
            .into()
    }

    fn keys(&self, keys: &[Key], height: f32, text_size: f32) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing().space_xxs;
        let mut row = widget::row::with_capacity(keys.len()).spacing(spacing);
        for key in keys {
            let label = match key {
                Key::Write(label, _) => label.to_string(),
                Key::Decimal => self.decimal.mark().to_string(),
                Key::E => "e".into(),
                Key::Clear => "C".into(),
                Key::Back => "⌫".into(),
                Key::Equals => "=".into(),
            };
            let class = match key {
                Key::Equals => cosmic::theme::Button::Suggested,
                _ => cosmic::theme::Button::Standard,
            };
            row = row.push(
                widget::button::custom(widget::text::body(label).size(text_size).center())
                    .class(class)
                    .padding(0)
                    .width(Length::Fill)
                    .height(height)
                    .on_press(Message::Press(*key)),
            );
        }
        row.into()
    }
}

/// An answer as it is shown: `≈` for a rounded one.
fn equal(answer: &str, approximate: bool) -> String {
    format!("{} {answer}", if approximate { "≈" } else { "=" })
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum ContextPage {
    #[default]
    About,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuAction {
    Scientific,
    ClearHistory,
    About,
}

impl menu::action::MenuAction for MenuAction {
    type Message = Message;

    fn message(&self) -> Self::Message {
        match self {
            MenuAction::Scientific => Message::ToggleScientific,
            MenuAction::ClearHistory => Message::ClearHistory,
            MenuAction::About => Message::ToggleContextPage(ContextPage::About),
        }
    }
}
